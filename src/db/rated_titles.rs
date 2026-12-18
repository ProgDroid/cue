//! Titles known from an `IMDb` ratings export (`rated_titles`): what they are and
//! their embedding. For you learns from them; they are never recommended.

use sqlx::SqlitePool;

use super::embeddings::{decode, encode};
use crate::import::imdb_ratings::RatedTitle;

/// A rated title that still needs an embedding.
#[derive(sqlx::FromRow)]
pub struct Pending {
    pub id: i64,
    pub title: String,
    pub year: i64,
    pub kind: String,
    pub genres: String,
}

/// Insert or update one title. A changed title drops its old vector.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn upsert(
    conn: &mut sqlx::SqliteConnection,
    imdb_id: &str,
    t: &RatedTitle,
) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO rated_titles (imdb_id, title, year, type, genres) VALUES (?, ?, ?, ?, ?)
         ON CONFLICT(imdb_id) DO UPDATE SET title = excluded.title, year = excluded.year,
             type = excluded.type, genres = excluded.genres, model = NULL, vector = NULL
         WHERE (title, year, type, genres)
             IS NOT (excluded.title, excluded.year, excluded.type, excluded.genres)",
    )
    .bind(imdb_id)
    .bind(&t.title)
    .bind(t.year)
    .bind(t.kind.as_str())
    .bind(&t.genres)
    .execute(conn)
    .await?;
    Ok(())
}

/// Insert one title unless it is already known, so that a source with a thinner
/// description never replaces (and re-embeds) what the `IMDb` export said.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn insert_if_absent(
    conn: &mut sqlx::SqliteConnection,
    key: &str,
    t: &RatedTitle,
) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO rated_titles (imdb_id, title, year, type, genres) VALUES (?, ?, ?, ?, ?)
         ON CONFLICT(imdb_id) DO NOTHING",
    )
    .bind(key)
    .bind(&t.title)
    .bind(t.year)
    .bind(t.kind.as_str())
    .bind(&t.genres)
    .execute(conn)
    .await?;
    Ok(())
}

/// Rated titles outside the catalogue with no vector for `model`.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn missing_for_model(pool: &SqlitePool, model: &str) -> anyhow::Result<Vec<Pending>> {
    let rows = sqlx::query_as(
        "SELECT id, title, year, type AS kind, genres FROM rated_titles r
         WHERE model IS NOT ?
           AND NOT EXISTS (SELECT 1 FROM titles t WHERE t.imdb_id = r.imdb_id)
         ORDER BY id",
    )
    .bind(model)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// Store a title's vector.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn set_vector(
    pool: &SqlitePool,
    id: i64,
    vector: &[f32],
    model: &str,
) -> anyhow::Result<()> {
    sqlx::query("UPDATE rated_titles SET vector = ?, model = ? WHERE id = ?")
        .bind(encode(vector))
        .bind(model)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// Every `(id, vector)` stored for `model`.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn load_all(pool: &SqlitePool, model: &str) -> anyhow::Result<Vec<(i64, Vec<f32>)>> {
    let rows: Vec<(i64, Vec<u8>)> =
        sqlx::query_as("SELECT id, vector FROM rated_titles WHERE model = ? ORDER BY id")
            .bind(model)
            .fetch_all(pool)
            .await?;
    Ok(rows.into_iter().map(|(id, b)| (id, decode(&b))).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_pool;
    use crate::models::TitleKind;

    async fn fresh_pool() -> (SqlitePool, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("test.db");
        let url = format!("sqlite:{}", db.to_string_lossy().replace('\\', "/"));
        (init_pool(&url).await.unwrap(), dir)
    }

    fn heat(genres: &str) -> RatedTitle {
        RatedTitle {
            title: "Heat".into(),
            year: 1995,
            kind: TitleKind::Movie,
            genres: genres.into(),
        }
    }

    async fn put(pool: &SqlitePool, imdb_id: &str, t: &RatedTitle) {
        let mut conn = pool.acquire().await.unwrap();
        upsert(&mut conn, imdb_id, t).await.unwrap();
    }

    #[tokio::test]
    async fn only_titles_outside_the_catalogue_need_a_vector() {
        let (pool, _dir) = fresh_pool().await;
        // The NULL id matters: a plain `NOT IN` over it would match nothing.
        sqlx::query(
            "INSERT INTO titles (imdb_id, title, year, type)
             VALUES ('tt1', 'In', 2000, 'movie'), (NULL, 'No id', 2000, 'movie')",
        )
        .execute(&pool)
        .await
        .unwrap();
        put(&pool, "tt1", &heat("Crime")).await;
        put(&pool, "tt2", &heat("Crime, Drama")).await;

        let missing = missing_for_model(&pool, "m").await.unwrap();
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].title, "Heat");
        assert_eq!(missing[0].year, 1995);
        assert_eq!(missing[0].kind, "movie");
        assert_eq!(missing[0].genres, "Crime, Drama");

        set_vector(&pool, missing[0].id, &[0.5, 1.0], "m")
            .await
            .unwrap();
        assert!(missing_for_model(&pool, "m").await.unwrap().is_empty());
        assert_eq!(missing_for_model(&pool, "newer").await.unwrap().len(), 1);
        assert_eq!(
            load_all(&pool, "m").await.unwrap(),
            vec![(missing[0].id, vec![0.5, 1.0])]
        );
    }

    #[tokio::test]
    async fn re_import_keeps_the_vector_unless_the_title_changed() {
        let (pool, _dir) = fresh_pool().await;
        put(&pool, "tt2", &heat("Crime")).await;
        let id = missing_for_model(&pool, "m").await.unwrap()[0].id;
        set_vector(&pool, id, &[1.0], "m").await.unwrap();

        put(&pool, "tt2", &heat("Crime")).await;
        assert!(missing_for_model(&pool, "m").await.unwrap().is_empty());

        put(&pool, "tt2", &heat("Crime, Thriller")).await;
        assert_eq!(missing_for_model(&pool, "m").await.unwrap()[0].id, id);
    }
}
