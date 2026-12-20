//! Read/write `title_embeddings`. Vectors are stored as little-endian f32 bytes.

use sqlx::SqlitePool;

/// Serialize a vector to little-endian f32 bytes for a BLOB column.
#[must_use]
pub fn encode(v: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len() * 4);
    for f in v {
        out.extend_from_slice(&f.to_le_bytes());
    }
    out
}

/// Deserialize little-endian f32 bytes back to a vector. Trailing partial
/// chunks (should never happen) are ignored.
#[must_use]
pub fn decode(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect()
}

/// Insert or replace the embedding for a title under a given model.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn upsert(
    pool: &SqlitePool,
    title_id: i64,
    vector: &[f32],
    model: &str,
) -> anyhow::Result<()> {
    let dims = i64::try_from(vector.len()).unwrap_or(0);
    sqlx::query(
        "INSERT INTO title_embeddings (title_id, vector, model, dims)
         VALUES (?, ?, ?, ?)
         ON CONFLICT(title_id) DO UPDATE SET vector = excluded.vector,
             model = excluded.model, dims = excluded.dims",
    )
    .bind(title_id)
    .bind(encode(vector))
    .bind(model)
    .bind(dims)
    .execute(pool)
    .await?;
    Ok(())
}

/// Titles lacking an embedding for `?`; run by every sync's embedding backfill.
///
/// `NOT IN` rather than a `LEFT JOIN`: for the join SQLite picks a rowid lookup,
/// which reads `model` from the row and so walks the vector's overflow pages; the
/// subquery is answered from `idx_title_embeddings_model` alone. `title_id` is the
/// primary key, so it is never NULL and `NOT IN` matches the join's semantics.
pub(crate) const MISSING_FOR_MODEL_SQL: &str = "SELECT t.id FROM titles t
         WHERE t.id NOT IN (SELECT title_id FROM title_embeddings WHERE model = ?)
         ORDER BY t.id";

/// Title ids that have no embedding row for `model`.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn missing_for_model(pool: &SqlitePool, model: &str) -> anyhow::Result<Vec<i64>> {
    let ids: Vec<i64> = sqlx::query_scalar(MISSING_FOR_MODEL_SQL)
        .bind(model)
        .fetch_all(pool)
        .await?;
    Ok(ids)
}

/// Every `(title_id, vector)` stored for `model`.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn load_all(pool: &SqlitePool, model: &str) -> anyhow::Result<Vec<(i64, Vec<f32>)>> {
    let rows: Vec<(i64, Vec<u8>)> = sqlx::query_as(
        "SELECT title_id, vector FROM title_embeddings WHERE model = ? ORDER BY title_id",
    )
    .bind(model)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|(id, b)| (id, decode(&b))).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{init_pool, seed::seed_if_empty};

    fn round_trip(v: &[f32]) -> Vec<f32> {
        decode(&encode(v))
    }

    #[test]
    fn encode_decode_round_trips() {
        let v = vec![0.0, -1.5, 3.25, 1024.0];
        assert_eq!(round_trip(&v), v);
    }

    async fn seeded() -> (SqlitePool, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("test.db");
        let url = format!("sqlite:{}", db.to_string_lossy().replace('\\', "/"));
        let pool = init_pool(&url).await.unwrap();
        seed_if_empty(&pool).await.unwrap();
        (pool, dir)
    }

    #[tokio::test]
    async fn missing_then_upsert_then_load() {
        let (pool, _dir) = seeded().await;
        let model = "test-model";

        let missing = missing_for_model(&pool, model).await.unwrap();
        assert_eq!(missing.len(), 28, "all seed titles start unembedded");

        upsert(&pool, missing[0], &[0.1, 0.2, 0.3], model)
            .await
            .unwrap();

        let still_missing = missing_for_model(&pool, model).await.unwrap();
        assert_eq!(still_missing.len(), 27);

        let loaded = load_all(&pool, model).await.unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].0, missing[0]);
        assert_eq!(loaded[0].1, vec![0.1, 0.2, 0.3]);
    }

    #[tokio::test]
    async fn for_you_key_counts_rated_titles_from_an_index() {
        let (pool, _dir) = seeded().await;
        let sql = crate::services::for_you::RESULT_KEY_SQL;
        let rows: Vec<(i64, i64, i64, String)> =
            sqlx::query_as(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
                .bind("m")
                .fetch_all(&pool)
                .await
                .unwrap();
        let lines: Vec<String> = rows
            .into_iter()
            .map(|r| r.3)
            .filter(|d| d.contains("rated_titles"))
            .collect();
        assert_eq!(lines.len(), 2, "count and max id: {lines:?}");
        assert!(
            lines.iter().all(|l| l.contains("COVERING INDEX")),
            "{lines:?}"
        );
    }

    /// Plan lines that read `title_embeddings` (by name or as alias `e`).
    async fn embedding_plan_lines(pool: &SqlitePool, sql: &str) -> Vec<String> {
        let rows: Vec<(i64, i64, i64, String)> =
            sqlx::query_as(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
                .bind("m")
                .fetch_all(pool)
                .await
                .unwrap();
        rows.into_iter()
            .map(|(_, _, _, detail)| detail)
            .filter(|d| {
                d.contains("title_embeddings")
                    || d.starts_with("SEARCH e ")
                    || d.starts_with("SCAN e")
            })
            .collect()
    }

    /// `model` sits after the 6 KB `vector` blob, so any read of the table row
    /// walks its overflow pages: on a cold cache the live server took 7-71 s per
    /// query (2026-12-17). These queries only need ids, counts and the model, so
    /// each must be answered from a covering index and never touch a row.
    #[tokio::test]
    async fn embedding_queries_never_read_the_vector_rows() {
        let (pool, _dir) = seeded().await;
        let queries = [
            ("missing_for_model", MISSING_FOR_MODEL_SQL),
            (
                "for_you result key",
                crate::services::for_you::RESULT_KEY_SQL,
            ),
            ("vector store key", crate::services::vector_store::KEY_SQL),
            (
                "status embedded count",
                crate::db::sync_runs::EMBEDDED_COUNT_SQL,
            ),
        ];
        let mut failures = Vec::new();
        for (name, sql) in queries {
            let lines = embedding_plan_lines(&pool, sql).await;
            assert!(
                !lines.is_empty(),
                "{name}: no plan line touches title_embeddings; the probe is broken"
            );
            for line in lines {
                if !line.contains("COVERING INDEX") {
                    failures.push(format!("{name}: {line}"));
                }
            }
        }
        assert!(
            failures.is_empty(),
            "plans read title_embeddings rows:\n{}",
            failures.join("\n")
        );
    }

    #[tokio::test]
    async fn upsert_replaces_existing() {
        let (pool, _dir) = seeded().await;
        let id = missing_for_model(&pool, "m").await.unwrap()[0];
        upsert(&pool, id, &[1.0], "m").await.unwrap();
        upsert(&pool, id, &[2.0, 2.0], "m").await.unwrap();
        let loaded = load_all(&pool, "m").await.unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].1, vec![2.0, 2.0]);
    }
}
