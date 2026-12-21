//! The catalogue's embeddings, kept in memory and shared by For you and Ask.
//!
//! Reading them from disk with a cold page cache took 35 s on the live server, so
//! nothing that answers a request should call `embeddings::load_all` itself.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use sqlx::SqlitePool;
use tokio::sync::Mutex;

use crate::db::embeddings;
use crate::services::embeddings::EMBED_MODEL;

/// `(title_id, vector)` for every embedded catalogue title, in id order.
pub type Vectors = Arc<Vec<(i64, Vec<f32>)>>;

/// Number of embeddings, highest embedded title id, last sync. The sync is there
/// because a pruned title's id can be reused by a new one.
type Key = (i64, i64, i64);

/// Run before every use of the vectors, so it must stay answerable from an index: see
/// `db::embeddings::tests::embedding_queries_never_read_the_vector_rows`.
pub(crate) const KEY_SQL: &str = "SELECT
            (SELECT COUNT(*) FROM title_embeddings WHERE model = ?1),
            (SELECT COALESCE(MAX(title_id), 0) FROM title_embeddings WHERE model = ?1),
            (SELECT COALESCE(MAX(id), 0) FROM sync_runs)";

#[derive(Default)]
pub struct VectorStore {
    cache: Mutex<Option<(Key, Vectors)>>,
    loads: AtomicUsize,
}

impl VectorStore {
    /// The current vectors, read from the database only if they may have changed.
    ///
    /// # Errors
    /// Returns an error if a query fails.
    pub async fn get(&self, pool: &SqlitePool) -> anyhow::Result<Vectors> {
        // Held while loading, so that concurrent requests share one read.
        let mut cache = self.cache.lock().await;
        let key: Key = sqlx::query_as(KEY_SQL)
            .bind(EMBED_MODEL)
            .fetch_one(pool)
            .await?;
        if let Some((k, vectors)) = &*cache {
            if *k == key {
                return Ok(Arc::clone(vectors));
            }
        }
        let vectors = Arc::new(embeddings::load_all(pool, EMBED_MODEL).await?);
        self.loads.fetch_add(1, Ordering::Relaxed);
        *cache = Some((key, Arc::clone(&vectors)));
        drop(cache);
        Ok(vectors)
    }

    /// Number of reads from the database (test hook).
    #[cfg(test)]
    pub fn loads(&self) -> usize {
        self.loads.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{init_pool, seed::seed_if_empty, sync_runs};
    use crate::services::ask_engine::AskEngine;
    use crate::services::for_you::ForYouService;

    async fn seeded() -> (SqlitePool, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("test.db");
        let url = format!("sqlite:{}", db.to_string_lossy().replace('\\', "/"));
        let pool = init_pool(&url).await.unwrap();
        seed_if_empty(&pool).await.unwrap();
        for (id, v) in [(1, [1.0, 0.0]), (2, [0.9, 0.1]), (3, [0.0, 1.0])] {
            embeddings::upsert(&pool, id, &v, EMBED_MODEL)
                .await
                .unwrap();
        }
        (pool, dir)
    }

    #[tokio::test]
    async fn reads_once_until_an_embedding_or_a_sync_is_added() {
        let (pool, _dir) = seeded().await;
        let store = VectorStore::default();
        let first = store.get(&pool).await.unwrap();
        assert_eq!(
            *first,
            embeddings::load_all(&pool, EMBED_MODEL).await.unwrap()
        );
        store.get(&pool).await.unwrap();
        assert_eq!(store.loads(), 1);

        embeddings::upsert(&pool, 4, &[0.5, 0.5], EMBED_MODEL)
            .await
            .unwrap();
        assert_eq!(store.get(&pool).await.unwrap().len(), 4);
        assert_eq!(store.loads(), 2);

        sync_runs::record(&pool, "plex", "ok", 1, None)
            .await
            .unwrap();
        store.get(&pool).await.unwrap();
        assert_eq!(store.loads(), 3);
    }

    #[tokio::test]
    async fn for_you_and_ask_share_one_read() {
        let (pool, _dir) = seeded().await;
        let store = Arc::new(VectorStore::default());
        let for_you = ForYouService::new(Arc::clone(&store));
        let ask = AskEngine::new(pool.clone(), None, None, Some(vec![1.0, 0.0]))
            .with_vectors(Arc::clone(&store));

        for_you
            .get(&pool, crate::db::users::UserId::OWNER)
            .await
            .unwrap();
        assert_eq!(store.loads(), 1);
        let similar = ask.similar(1, None).await.unwrap();
        assert_eq!(similar.ids, vec![2, 3], "answered from the vectors");
        ask.refine("lighter", &[1, 2, 3]).await.unwrap();
        ask.refine("surprise", &[1, 2, 3]).await.unwrap();
        assert_eq!(store.loads(), 1);

        // Ask goes through the store too, not just For you.
        sync_runs::record(&pool, "plex", "ok", 1, None)
            .await
            .unwrap();
        ask.similar(1, None).await.unwrap();
        assert_eq!(store.loads(), 2);
    }
}
