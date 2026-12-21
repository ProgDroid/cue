use std::collections::HashSet;

use sqlx::{SqliteConnection, SqlitePool};

use crate::db::rated_titles;
use crate::db::users::UserId;
use crate::import::imdb_ratings::RatingImport;
use crate::sync::anilist_ratings::SyncedRating;

/// Outcome of resolving a numeric title id to its `imdb_id` write key (D6).
pub enum KeyLookup {
    Key(String),
    NoImdbId,
    NotFound,
}

/// Resolve a numeric title id to the `imdb_id` used as the user-data key (D6).
///
/// # Errors
/// Returns an error if the database query fails.
pub async fn resolve_key(pool: &SqlitePool, title_id: i64) -> anyhow::Result<KeyLookup> {
    let row: Option<(Option<String>,)> = sqlx::query_as("SELECT imdb_id FROM titles WHERE id = ?")
        .bind(title_id)
        .fetch_optional(pool)
        .await?;
    Ok(match row {
        None => KeyLookup::NotFound,
        Some((None,)) => KeyLookup::NoImdbId,
        Some((Some(key),)) => KeyLookup::Key(key),
    })
}

/// Upsert `user`'s 1-10 rating for a title key.
///
/// # Errors
/// Returns an error if the database query fails.
pub async fn set_rating(
    pool: &SqlitePool,
    user: UserId,
    key: &str,
    rating: i64,
) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO user_ratings (user_id, imdb_id, rating) VALUES (?, ?, ?)
         ON CONFLICT(user_id, imdb_id) DO UPDATE SET rating = excluded.rating, rated_at = datetime('now'),
             source = 'user'",
    )
    .bind(user)
    .bind(key)
    .bind(rating)
    .execute(pool)
    .await?;
    Ok(())
}

/// Remove `user`'s rating for a title key (no-op if absent).
///
/// # Errors
/// Returns an error if the database query fails.
pub async fn clear_rating(pool: &SqlitePool, user: UserId, key: &str) -> anyhow::Result<()> {
    sqlx::query("DELETE FROM user_ratings WHERE user_id = ? AND imdb_id = ?")
        .bind(user)
        .bind(key)
        .execute(pool)
        .await?;
    Ok(())
}

/// Summary of an import: rows written and how many resolve to a catalogue title.
pub struct ImportOutcome {
    pub imported: usize,
    pub matched: usize,
}

/// Bulk-upsert imported ratings, returning counts of written rows and catalogue matches.
///
/// Runs in a single transaction; import overwrites on conflict, preserving
/// `rated_at` when supplied. `matched` is how many imported `imdb_id`s exist
/// in `titles`.
///
/// # Errors
/// Returns an error if any query or the transaction fails.
pub async fn import_ratings(
    pool: &SqlitePool,
    user: UserId,
    rows: &[RatingImport],
) -> anyhow::Result<ImportOutcome> {
    let mut tx = pool.begin().await?;
    for row in rows {
        sqlx::query(
            "INSERT INTO user_ratings (user_id, imdb_id, rating, rated_at)
             VALUES (?, ?, ?, COALESCE(?, datetime('now')))
             ON CONFLICT(user_id, imdb_id) DO UPDATE SET
                 rating = excluded.rating,
                 rated_at = excluded.rated_at,
                 source = 'user'",
        )
        .bind(user)
        .bind(&row.imdb_id)
        .bind(row.rating)
        .bind(row.rated_at.as_deref())
        .execute(&mut *tx)
        .await?;
        if let Some(title) = &row.title {
            // What a title is, is shared: do not change what somebody else's For you
            // learns from because this export words it differently.
            let shared: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM users u JOIN user_ratings r
                    ON r.user_id = u.id AND r.imdb_id = ?1 WHERE u.id <> ?2)",
            )
            .bind(&row.imdb_id)
            .bind(user)
            .fetch_one(&mut *tx)
            .await?;
            if shared {
                rated_titles::insert_if_absent(&mut tx, &row.imdb_id, title).await?;
            } else {
                rated_titles::upsert(&mut tx, &row.imdb_id, title).await?;
            }
        }
    }
    tx.commit().await?;

    // `matched` = distinct imported ids that exist in the catalogue. One indexed
    // lookup per distinct id (imdb_id is UNIQUE), so the cost scales with the
    // import, not the catalogue.
    let imported_ids: HashSet<&str> = rows.iter().map(|r| r.imdb_id.as_str()).collect();
    let mut matched = 0;
    for id in imported_ids {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM titles WHERE imdb_id = ?)")
                .bind(id)
                .fetch_one(pool)
                .await?;
        matched += usize::from(exists);
    }

    Ok(ImportOutcome {
        imported: rows.len(),
        matched,
    })
}

/// Replace the ratings that came from `user`'s `AniList` list with `rows`, in one
/// transaction. A rating made in cue or imported from `IMDb` always wins. Returns how
/// many ratings now come from `AniList`.
///
/// # Errors
/// Returns an error if any query or the transaction fails.
#[cfg(test)]
pub async fn replace_anilist_ratings(
    pool: &SqlitePool,
    user: UserId,
    rows: &[SyncedRating],
) -> anyhow::Result<usize> {
    let mut tx = pool.begin().await?;
    let stored = replace_anilist_ratings_in(&mut tx, user, rows).await?;
    tx.commit().await?;
    Ok(stored)
}

/// The same inside a transaction.
///
/// # Errors
/// Returns an error if any query fails.
pub(super) async fn replace_anilist_ratings_in(
    tx: &mut SqliteConnection,
    user: UserId,
    rows: &[SyncedRating],
) -> anyhow::Result<usize> {
    sqlx::query("DELETE FROM user_ratings WHERE user_id = ? AND source = 'anilist'")
        .bind(user)
        .execute(&mut *tx)
        .await?;
    let mut stored = 0;
    for r in rows {
        let done = sqlx::query(
            "INSERT INTO user_ratings (user_id, imdb_id, rating, rated_at, source)
             VALUES (?, ?, ?, datetime(?, 'unixepoch'), 'anilist')
             ON CONFLICT(user_id, imdb_id) DO NOTHING",
        )
        .bind(user)
        .bind(&r.key)
        .bind(r.rating)
        .bind(r.updated_at)
        .execute(&mut *tx)
        .await?;
        stored += usize::try_from(done.rows_affected())?;
        rated_titles::insert_if_absent(&mut *tx, &r.key, &r.title).await?;
    }
    Ok(stored)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_pool;

    async fn fresh_pool() -> (SqlitePool, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("test.db");
        let url = format!("sqlite:{}", db.to_string_lossy().replace('\\', "/"));
        let pool = init_pool(&url).await.unwrap();
        (pool, dir)
    }

    async fn insert_title(pool: &SqlitePool, imdb: Option<&str>) -> i64 {
        sqlx::query_scalar(
            "INSERT INTO titles (imdb_id, title, year, type) VALUES (?, 'T', 2020, 'movie') RETURNING id",
        )
        .bind(imdb)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn resolve_key_distinguishes_missing_null_and_present() {
        let (pool, _dir) = fresh_pool().await;
        let with = insert_title(&pool, Some("tt100")).await;
        let without = insert_title(&pool, None).await;

        assert!(
            matches!(resolve_key(&pool, with).await.unwrap(), KeyLookup::Key(k) if k == "tt100")
        );
        assert!(matches!(
            resolve_key(&pool, without).await.unwrap(),
            KeyLookup::NoImdbId
        ));
        assert!(matches!(
            resolve_key(&pool, 99999).await.unwrap(),
            KeyLookup::NotFound
        ));
    }

    #[tokio::test]
    async fn set_rating_upserts() {
        let (pool, _dir) = fresh_pool().await;
        set_rating(&pool, UserId::OWNER, "tt100", 7).await.unwrap();
        set_rating(&pool, UserId::OWNER, "tt100", 9).await.unwrap();

        let rows: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM user_ratings WHERE imdb_id = 'tt100'")
                .fetch_one(&pool)
                .await
                .unwrap();
        let val: i64 =
            sqlx::query_scalar("SELECT rating FROM user_ratings WHERE imdb_id = 'tt100'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!((rows, val), (1, 9));
    }

    #[tokio::test]
    async fn clear_rating_removes_and_is_noop_when_absent() {
        let (pool, _dir) = fresh_pool().await;
        set_rating(&pool, UserId::OWNER, "tt100", 5).await.unwrap();
        clear_rating(&pool, UserId::OWNER, "tt100").await.unwrap();
        clear_rating(&pool, UserId::OWNER, "tt100").await.unwrap(); // no-op, no error

        let rows: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM user_ratings WHERE imdb_id = 'tt100'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(rows, 0);
    }

    fn synced(key: &str, rating: i64) -> SyncedRating {
        SyncedRating {
            key: key.into(),
            rating,
            updated_at: 1_600_000_000,
            title: crate::import::imdb_ratings::RatedTitle {
                title: key.into(),
                year: 2012,
                kind: crate::models::TitleKind::Series,
                genres: "Action".into(),
            },
        }
    }

    async fn ratings(pool: &SqlitePool) -> Vec<(String, i64, String)> {
        sqlx::query_as("SELECT imdb_id, rating, source FROM user_ratings ORDER BY imdb_id")
            .fetch_all(pool)
            .await
            .unwrap()
    }

    fn row(key: &str, rating: i64, source: &str) -> (String, i64, String) {
        (key.into(), rating, source.into())
    }

    #[tokio::test]
    async fn anilist_ratings_are_replaced_but_never_override_the_users_own() {
        let (pool, _dir) = fresh_pool().await;
        set_rating(&pool, UserId::OWNER, "tt1", 4).await.unwrap();
        let n = replace_anilist_ratings(
            &pool,
            UserId::OWNER,
            &[synced("tt1", 9), synced("tt2", 8), synced("tt3", 7)],
        )
        .await
        .unwrap();
        assert_eq!(n, 2);
        assert_eq!(
            ratings(&pool).await,
            vec![
                row("tt1", 4, "user"),
                row("tt2", 8, "anilist"),
                row("tt3", 7, "anilist")
            ]
        );

        // tt3 left the list and tt2 was rescored.
        replace_anilist_ratings(&pool, UserId::OWNER, &[synced("tt1", 9), synced("tt2", 6)])
            .await
            .unwrap();
        assert_eq!(
            ratings(&pool).await,
            vec![row("tt1", 4, "user"), row("tt2", 6, "anilist")]
        );
    }

    #[tokio::test]
    async fn rating_or_importing_takes_over_an_anilist_rating() {
        use crate::import::imdb_ratings::RatingImport;
        let (pool, _dir) = fresh_pool().await;
        replace_anilist_ratings(&pool, UserId::OWNER, &[synced("tt1", 9), synced("tt2", 9)])
            .await
            .unwrap();
        set_rating(&pool, UserId::OWNER, "tt1", 5).await.unwrap();
        let import = RatingImport {
            imdb_id: "tt2".into(),
            rating: 6,
            rated_at: None,
            title: None,
        };
        import_ratings(&pool, UserId::OWNER, &[import])
            .await
            .unwrap();
        replace_anilist_ratings(&pool, UserId::OWNER, &[synced("tt1", 9), synced("tt2", 9)])
            .await
            .unwrap();
        assert_eq!(
            ratings(&pool).await,
            vec![row("tt1", 5, "user"), row("tt2", 6, "user")]
        );
    }

    #[tokio::test]
    async fn anilist_titles_outside_the_catalogue_are_described_for_for_you() {
        use crate::db::rated_titles::{missing_for_model, set_vector};
        let (pool, _dir) = fresh_pool().await;
        insert_title(&pool, Some("tt1")).await;
        let rows = [synced("tt1", 9), synced("anilist:4", 9)];
        replace_anilist_ratings(&pool, UserId::OWNER, &rows)
            .await
            .unwrap();
        let missing = missing_for_model(&pool, "m").await.unwrap();
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].title, "anilist:4");

        // The next night must not embed it again, nor replace what IMDb said of it.
        set_vector(&pool, missing[0].id, &[1.0], "m").await.unwrap();
        let mut renamed = synced("anilist:4", 9);
        renamed.title.title = "Other".into();
        replace_anilist_ratings(&pool, UserId::OWNER, &[renamed])
            .await
            .unwrap();
        assert!(missing_for_model(&pool, "m").await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn import_ratings_counts_a_duplicated_match_once() {
        use crate::import::imdb_ratings::RatingImport;
        let (pool, _dir) = fresh_pool().await;
        insert_title(&pool, Some("tt100")).await;
        let row = |r| RatingImport {
            imdb_id: "tt100".into(),
            rating: r,
            rated_at: None,
            title: None,
        };
        let out = import_ratings(&pool, UserId::OWNER, &[row(5), row(6)])
            .await
            .unwrap();
        assert_eq!((out.imported, out.matched), (2, 1));
    }

    #[tokio::test]
    async fn import_ratings_upserts_overwrites_and_counts_matched() {
        use crate::import::imdb_ratings::RatingImport;
        let (pool, _dir) = fresh_pool().await;
        // tt100 is in the catalogue; tt900 is not.
        insert_title(&pool, Some("tt100")).await;

        // First import sets tt100 -> 5 (with a date) and tt900 -> 7 (no date).
        let first = vec![
            RatingImport {
                imdb_id: "tt100".into(),
                rating: 5,
                rated_at: Some("2018-01-01".into()),
                title: None,
            },
            RatingImport {
                imdb_id: "tt900".into(),
                rating: 7,
                rated_at: None,
                title: None,
            },
        ];
        let out = import_ratings(&pool, UserId::OWNER, &first).await.unwrap();
        assert_eq!((out.imported, out.matched), (2, 1)); // only tt100 is a catalogue title

        // Re-import overwrites tt100 -> 9 and updates its date.
        let second = vec![RatingImport {
            imdb_id: "tt100".into(),
            rating: 9,
            rated_at: Some("2020-02-02".into()),
            title: None,
        }];
        import_ratings(&pool, UserId::OWNER, &second).await.unwrap();

        let (rating, rated_at): (i64, String) =
            sqlx::query_as("SELECT rating, rated_at FROM user_ratings WHERE imdb_id = 'tt100'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(rating, 9);
        assert_eq!(rated_at, "2020-02-02");

        // tt900 (no date) got the now() default — a non-empty timestamp.
        let t900: String =
            sqlx::query_scalar("SELECT rated_at FROM user_ratings WHERE imdb_id = 'tt900'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_ne!(t900, "");
    }
}
