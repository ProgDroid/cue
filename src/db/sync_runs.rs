//! Read/write helpers for the `sync_runs` table + catalogue stats.

use serde::Serialize;
use sqlx::SqlitePool;

/// Embedded-title count for the status card. Must stay answerable from an index:
/// see `db::embeddings::tests::embedding_queries_never_read_the_vector_rows`.
pub(crate) const EMBEDDED_COUNT_SQL: &str = "SELECT COUNT(*) FROM title_embeddings";

/// Latest run for one source, for `/api/sync/status`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceRun {
    pub source: String,
    pub last_run: Option<String>,
    pub status: String,
    pub item_count: i64,
}

/// Aggregate catalogue counts for `/api/sync/status`.
#[derive(Debug, Clone, Serialize)]
pub struct CatalogueStats {
    pub titles: i64,
    pub movies: i64,
    pub series: i64,
    pub embedded: i64,
}

/// Write one completed run row for a source.
///
/// # Errors
/// Returns an error if the insert fails.
pub async fn record(
    pool: &SqlitePool,
    source: &str,
    status: &str,
    item_count: i64,
    error: Option<&str>,
) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO sync_runs (source, finished_at, status, item_count, error)
         VALUES (?, datetime('now'), ?, ?, ?)",
    )
    .bind(source)
    .bind(status)
    .bind(item_count)
    .bind(error)
    .execute(pool)
    .await?;
    Ok(())
}

/// The newest run per source (by row id).
///
/// # Errors
/// Returns an error if the query fails.
pub async fn latest_per_source(pool: &SqlitePool) -> anyhow::Result<Vec<SourceRun>> {
    let rows = sqlx::query_as::<_, (String, Option<String>, String, i64)>(
        "SELECT source, finished_at, status, item_count FROM sync_runs
         WHERE id IN (SELECT MAX(id) FROM sync_runs GROUP BY source)
         ORDER BY source",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(source, last_run, status, item_count)| SourceRun {
            source,
            last_run,
            status,
            item_count,
        })
        .collect())
}

/// Catalogue counts: total titles, movies, series, and how many are embedded.
///
/// # Errors
/// Returns an error if a query fails.
pub async fn catalogue_stats(pool: &SqlitePool) -> anyhow::Result<CatalogueStats> {
    // One aggregate over `titles` (SUM of a boolean predicate counts each kind;
    // COALESCE handles the empty-table NULL); `embedded` is a separate table.
    let (titles, movies, series): (i64, i64, i64) = sqlx::query_as(
        "SELECT
             COUNT(*),
             COALESCE(SUM(type = 'movie'), 0),
             COALESCE(SUM(type = 'series'), 0)
         FROM titles",
    )
    .fetch_one(pool)
    .await?;
    let embedded: i64 = sqlx::query_scalar(EMBEDDED_COUNT_SQL)
        .fetch_one(pool)
        .await?;
    Ok(CatalogueStats {
        titles,
        movies,
        series,
        embedded,
    })
}

/// Unix-seconds timestamp of the newest successful MOTN-owned run
/// (`disney`/`crunchyroll`), or `None` if none has succeeded. Drives the
/// `/changes` `from` parameter.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn last_ok_unix(pool: &SqlitePool) -> anyhow::Result<Option<i64>> {
    let ts = sqlx::query_scalar::<_, Option<i64>>(
        "SELECT CAST(strftime('%s', MAX(finished_at)) AS INTEGER)
         FROM sync_runs
         WHERE source IN ('disney', 'crunchyroll') AND status = 'ok'",
    )
    .fetch_one(pool)
    .await?;
    Ok(ts)
}

/// Keep only the newest `keep` runs per source, deleting older rows so the table
/// stays bounded. Returns the number of rows deleted.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn prune_old_runs(pool: &SqlitePool, keep: i64) -> anyhow::Result<u64> {
    let res = sqlx::query(
        "DELETE FROM sync_runs WHERE id IN (
             SELECT id FROM (
                 SELECT id, ROW_NUMBER() OVER (PARTITION BY source ORDER BY id DESC) AS rn
                 FROM sync_runs
             ) WHERE rn > ?
         )",
    )
    .bind(keep)
    .execute(pool)
    .await?;
    Ok(res.rows_affected())
}

/// Whether any source has ever completed a successful run.
///
/// Drives the one-off startup sync (fresh DB / seed-only catalogue) without
/// hard-coding the seed size: once any sync has succeeded, a reboot does not
/// re-sync.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn any_sync_ok(pool: &SqlitePool) -> anyhow::Result<bool> {
    let ok =
        sqlx::query_scalar::<_, i64>("SELECT EXISTS(SELECT 1 FROM sync_runs WHERE status = 'ok')")
            .fetch_one(pool)
            .await?;
    Ok(ok != 0)
}

/// Whether a successful MOTN-owned run finished within the last 25 days — under
/// MOTN's 31-day `/changes` window, so a delta sync would not miss changes.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn motn_recent_ok(pool: &SqlitePool) -> anyhow::Result<bool> {
    let recent = sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS(
            SELECT 1 FROM sync_runs
            WHERE source IN ('disney', 'crunchyroll')
              AND status = 'ok'
              AND finished_at >= datetime('now', '-25 days')
        )",
    )
    .fetch_one(pool)
    .await?;
    Ok(recent != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{init_pool, seed::seed_if_empty};

    async fn pool() -> (sqlx::SqlitePool, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("t.db");
        let url = format!("sqlite:{}", db.to_string_lossy().replace('\\', "/"));
        (init_pool(&url).await.unwrap(), dir)
    }

    #[tokio::test]
    async fn record_then_latest_per_source_returns_newest_row() {
        let (p, _dir) = pool().await;
        record(&p, "plex", "ok", 10, None).await.unwrap();
        record(&p, "plex", "error", 0, Some("boom")).await.unwrap();
        record(&p, "disney", "ok", 5, None).await.unwrap();
        let rows = latest_per_source(&p).await.unwrap();
        let plex = rows.iter().find(|r| r.source == "plex").unwrap();
        assert_eq!(plex.status, "error");
        assert_eq!(
            rows.iter()
                .find(|r| r.source == "disney")
                .unwrap()
                .item_count,
            5
        );
    }

    #[tokio::test]
    async fn catalogue_stats_counts_seed() {
        let (p, _dir) = pool().await;
        seed_if_empty(&p).await.unwrap();
        let s = catalogue_stats(&p).await.unwrap();
        assert_eq!(s.titles, 28);
        assert_eq!(s.movies + s.series, 28);
        assert_eq!(s.embedded, 0);
    }

    #[tokio::test]
    async fn prune_old_runs_keeps_newest_n_per_source() {
        let (p, _dir) = pool().await;
        for _ in 0..5 {
            record(&p, "plex", "ok", 1, None).await.unwrap();
        }
        for _ in 0..2 {
            record(&p, "disney", "ok", 1, None).await.unwrap();
        }
        let deleted = prune_old_runs(&p, 3).await.unwrap();
        assert_eq!(
            deleted, 2,
            "plex had 5 -> keep 3 -> delete 2; disney 2 -> 0"
        );
        let plex: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sync_runs WHERE source = 'plex'")
            .fetch_one(&p)
            .await
            .unwrap();
        let disney: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM sync_runs WHERE source = 'disney'")
                .fetch_one(&p)
                .await
                .unwrap();
        assert_eq!(plex, 3);
        assert_eq!(disney, 2);
    }

    #[tokio::test]
    async fn any_sync_ok_is_false_until_a_successful_run() {
        let (p, _dir) = pool().await;
        assert!(!any_sync_ok(&p).await.unwrap(), "fresh DB has no ok runs");
        record(&p, "plex", "error", 0, Some("boom")).await.unwrap();
        assert!(
            !any_sync_ok(&p).await.unwrap(),
            "a failed run does not count"
        );
        record(&p, "plex", "ok", 3, None).await.unwrap();
        assert!(any_sync_ok(&p).await.unwrap(), "an ok run flips it true");
    }

    #[tokio::test]
    async fn last_ok_and_recent_reflect_recorded_runs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let url = format!("sqlite:{}", path.to_string_lossy().replace('\\', "/"));
        let pool = crate::db::init_pool(&url).await.unwrap();

        // No runs yet.
        assert_eq!(last_ok_unix(&pool).await.unwrap(), None);
        assert!(!motn_recent_ok(&pool).await.unwrap());

        // A failed run does not count.
        record(&pool, "disney", "error", 0, Some("boom"))
            .await
            .unwrap();
        assert_eq!(last_ok_unix(&pool).await.unwrap(), None);
        assert!(!motn_recent_ok(&pool).await.unwrap());

        // A successful run counts and is recent.
        record(&pool, "crunchyroll", "ok", 10, None).await.unwrap();
        assert!(last_ok_unix(&pool).await.unwrap().is_some());
        assert!(motn_recent_ok(&pool).await.unwrap());
    }
}
