use std::collections::HashSet;

use sqlx::SqlitePool;

use crate::db::rated_titles;
use crate::import::imdb_ratings::RatingImport;
use crate::sync::anilist_ratings::SyncedRating;
use crate::sync::WatchRecord;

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

/// Upsert the user's 1-10 rating for a title key.
///
/// # Errors
/// Returns an error if the database query fails.
pub async fn set_rating(pool: &SqlitePool, key: &str, rating: i64) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO user_ratings (imdb_id, rating) VALUES (?, ?)
         ON CONFLICT(imdb_id) DO UPDATE SET rating = excluded.rating, rated_at = datetime('now'),
             source = 'user'",
    )
    .bind(key)
    .bind(rating)
    .execute(pool)
    .await?;
    Ok(())
}

/// Remove the user's rating for a title key (no-op if absent).
///
/// # Errors
/// Returns an error if the database query fails.
pub async fn clear_rating(pool: &SqlitePool, key: &str) -> anyhow::Result<()> {
    sqlx::query("DELETE FROM user_ratings WHERE imdb_id = ?")
        .bind(key)
        .execute(pool)
        .await?;
    Ok(())
}

/// Set watched state via a single `manual` `watch_history` row.
///
/// Watching is idempotent (at most one manual row); un-watching deletes only
/// `source = 'manual'` rows, leaving any imported `plex` history intact (D5.2).
///
/// # Errors
/// Returns an error if the database query fails.
pub async fn set_watched(pool: &SqlitePool, key: &str, watched: bool) -> anyhow::Result<()> {
    if watched {
        sqlx::query(
            "INSERT INTO watch_history (imdb_id, source)
             SELECT ?, 'manual'
             WHERE NOT EXISTS (
                 SELECT 1 FROM watch_history WHERE imdb_id = ? AND source = 'manual'
             )",
        )
        .bind(key)
        .bind(key)
        .execute(pool)
        .await?;
    } else {
        sqlx::query("DELETE FROM watch_history WHERE imdb_id = ? AND source = 'manual'")
            .bind(key)
            .execute(pool)
            .await?;
    }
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
    rows: &[RatingImport],
) -> anyhow::Result<ImportOutcome> {
    let mut tx = pool.begin().await?;
    for row in rows {
        sqlx::query(
            "INSERT INTO user_ratings (imdb_id, rating, rated_at)
             VALUES (?, ?, COALESCE(?, datetime('now')))
             ON CONFLICT(imdb_id) DO UPDATE SET
                 rating = excluded.rating,
                 rated_at = excluded.rated_at,
                 source = 'user'",
        )
        .bind(&row.imdb_id)
        .bind(row.rating)
        .bind(row.rated_at.as_deref())
        .execute(&mut *tx)
        .await?;
        if let Some(title) = &row.title {
            rated_titles::upsert(&mut tx, &row.imdb_id, title).await?;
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

/// Replace the ratings that came from the user's `AniList` list with `rows`, in one
/// transaction. A rating made in cue or imported from `IMDb` always wins. Returns how
/// many ratings now come from `AniList`.
///
/// # Errors
/// Returns an error if any query or the transaction fails.
pub async fn replace_anilist_ratings(
    pool: &SqlitePool,
    rows: &[SyncedRating],
) -> anyhow::Result<usize> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM user_ratings WHERE source = 'anilist'")
        .execute(&mut *tx)
        .await?;
    let mut stored = 0;
    for r in rows {
        let done = sqlx::query(
            "INSERT INTO user_ratings (imdb_id, rating, rated_at, source)
             VALUES (?, ?, datetime(?, 'unixepoch'), 'anilist')
             ON CONFLICT(imdb_id) DO NOTHING",
        )
        .bind(&r.key)
        .bind(r.rating)
        .bind(r.updated_at)
        .execute(&mut *tx)
        .await?;
        stored += usize::try_from(done.rows_affected())?;
        rated_titles::insert_if_absent(&mut tx, &r.key, &r.title).await?;
    }
    tx.commit().await?;
    Ok(stored)
}

/// Replace all `watch_history` rows of a given `source` with `records`,
/// in one transaction. Rows of other sources (including `'manual'`) are
/// untouched (D5.2). Returns the number of rows written.
///
/// `watched_at` is taken from each record's unix-epoch `watched_at` via
/// `datetime(?, 'unixepoch')`, falling back to `datetime('now')` when absent.
///
/// # Errors
/// Returns an error if any query or the transaction fails (rolls back; no
/// partial replace).
pub async fn replace_watch_history(
    pool: &SqlitePool,
    source: &str,
    records: &[WatchRecord],
) -> anyhow::Result<usize> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM watch_history WHERE source = ?")
        .bind(source)
        .execute(&mut *tx)
        .await?;
    for r in records {
        sqlx::query(
            "INSERT INTO watch_history (imdb_id, watched_at, source)
             VALUES (?, COALESCE(datetime(?, 'unixepoch'), datetime('now')), ?)",
        )
        .bind(&r.key)
        .bind(r.watched_at)
        .bind(source)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(records.len())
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
        set_rating(&pool, "tt100", 7).await.unwrap();
        set_rating(&pool, "tt100", 9).await.unwrap();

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
        set_rating(&pool, "tt100", 5).await.unwrap();
        clear_rating(&pool, "tt100").await.unwrap();
        clear_rating(&pool, "tt100").await.unwrap(); // no-op, no error

        let rows: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM user_ratings WHERE imdb_id = 'tt100'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(rows, 0);
    }

    #[tokio::test]
    async fn set_watched_is_idempotent_and_manual_only() {
        let (pool, _dir) = fresh_pool().await;
        // A pre-existing imported plex row must survive an un-watch.
        sqlx::query("INSERT INTO watch_history (imdb_id, source) VALUES ('tt100', 'plex')")
            .execute(&pool)
            .await
            .unwrap();

        set_watched(&pool, "tt100", true).await.unwrap();
        set_watched(&pool, "tt100", true).await.unwrap(); // idempotent: no second manual row

        let manual: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM watch_history WHERE imdb_id = 'tt100' AND source = 'manual'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(manual, 1);

        set_watched(&pool, "tt100", false).await.unwrap();
        let manual_after: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM watch_history WHERE imdb_id = 'tt100' AND source = 'manual'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let plex_after: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM watch_history WHERE imdb_id = 'tt100' AND source = 'plex'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!((manual_after, plex_after), (0, 1));
    }

    #[tokio::test]
    async fn manual_watch_unique_index_rejects_duplicate() {
        let (pool, _dir) = fresh_pool().await;
        sqlx::query("INSERT INTO watch_history (imdb_id, source) VALUES ('tt100', 'manual')")
            .execute(&pool)
            .await
            .unwrap();

        // A second manual row for the same title must be rejected: manual-watch
        // idempotency is a hard invariant (partial UNIQUE INDEX), not just a
        // guard in `set_watched`.
        let dup =
            sqlx::query("INSERT INTO watch_history (imdb_id, source) VALUES ('tt100', 'manual')")
                .execute(&pool)
                .await;
        assert!(
            dup.is_err(),
            "duplicate manual row should violate the partial unique index"
        );

        // Plex rows are outside the partial index, so multiple plex rows for the
        // same title remain allowed (Plex history can have repeat views).
        for _ in 0..2 {
            sqlx::query("INSERT INTO watch_history (imdb_id, source) VALUES ('tt100', 'plex')")
                .execute(&pool)
                .await
                .unwrap();
        }
    }

    #[tokio::test]
    async fn replace_watch_history_replaces_plex_and_preserves_manual() {
        use crate::sync::WatchRecord;
        let (pool, _dir) = fresh_pool().await;

        // Pre-existing state: a stale plex row + a manual row that must survive.
        sqlx::query("INSERT INTO watch_history (imdb_id, source) VALUES ('ttOLD', 'plex')")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO watch_history (imdb_id, source) VALUES ('ttMAN', 'manual')")
            .execute(&pool)
            .await
            .unwrap();

        let records = vec![
            WatchRecord {
                key: "ttNEW".into(),
                watched_at: Some(1_600_000_000),
            },
            WatchRecord {
                key: "ttNODATE".into(),
                watched_at: None,
            },
        ];
        let written = replace_watch_history(&pool, "plex", &records)
            .await
            .unwrap();
        assert_eq!(written, 2);

        // Stale plex row gone; both new plex rows present; manual row preserved.
        let plex: Vec<String> = sqlx::query_scalar(
            "SELECT imdb_id FROM watch_history WHERE source = 'plex' ORDER BY imdb_id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(plex, vec!["ttNEW".to_string(), "ttNODATE".to_string()]);

        let manual: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM watch_history WHERE source = 'manual' AND imdb_id = 'ttMAN'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(manual, 1);

        // Epoch converted to ISO; None fell back to a non-empty now() timestamp.
        let dated: String =
            sqlx::query_scalar("SELECT watched_at FROM watch_history WHERE imdb_id = 'ttNEW'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(dated, "2020-09-13 12:26:40"); // datetime(1600000000,'unixepoch')
        let nodate: String =
            sqlx::query_scalar("SELECT watched_at FROM watch_history WHERE imdb_id = 'ttNODATE'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_ne!(nodate, "");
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
        set_rating(&pool, "tt1", 4).await.unwrap();
        let n = replace_anilist_ratings(
            &pool,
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
        replace_anilist_ratings(&pool, &[synced("tt1", 9), synced("tt2", 6)])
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
        replace_anilist_ratings(&pool, &[synced("tt1", 9), synced("tt2", 9)])
            .await
            .unwrap();
        set_rating(&pool, "tt1", 5).await.unwrap();
        let import = RatingImport {
            imdb_id: "tt2".into(),
            rating: 6,
            rated_at: None,
            title: None,
        };
        import_ratings(&pool, &[import]).await.unwrap();
        replace_anilist_ratings(&pool, &[synced("tt1", 9), synced("tt2", 9)])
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
        replace_anilist_ratings(&pool, &rows).await.unwrap();
        let missing = missing_for_model(&pool, "m").await.unwrap();
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].title, "anilist:4");

        // The next night must not embed it again, nor replace what IMDb said of it.
        set_vector(&pool, missing[0].id, &[1.0], "m").await.unwrap();
        let mut renamed = synced("anilist:4", 9);
        renamed.title.title = "Other".into();
        replace_anilist_ratings(&pool, &[renamed]).await.unwrap();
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
        let out = import_ratings(&pool, &[row(5), row(6)]).await.unwrap();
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
        let out = import_ratings(&pool, &first).await.unwrap();
        assert_eq!((out.imported, out.matched), (2, 1)); // only tt100 is a catalogue title

        // Re-import overwrites tt100 -> 9 and updates its date.
        let second = vec![RatingImport {
            imdb_id: "tt100".into(),
            rating: 9,
            rated_at: Some("2020-02-02".into()),
            title: None,
        }];
        import_ratings(&pool, &second).await.unwrap();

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
