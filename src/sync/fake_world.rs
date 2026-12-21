//! Three accounts, a Plex and an `AniList`, for tests.

use super::*;
use crate::db::{init_pool, users};
use crate::sync::fake_anilist::FakeAniList;
use crate::sync::fake_plex::{FakePlex, Trouble, ANA};
use crate::sync::plex::PlexClient;
use crate::sync::{CatalogueSource, SyncRunner};

/// Accounts A, B and C, a Plex whose token is Ana's, and `AniList`.
pub struct World {
    pub pool: SqlitePool,
    pub dir: tempfile::TempDir,
    pub plex: FakePlex,
    pub lists: FakeAniList,
}

impl World {
    pub async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("test.db");
        let url = format!("sqlite:{}", db.to_string_lossy().replace('\\', "/"));
        let pool = init_pool(&url).await.unwrap();
        for name in ["Bo", "Cy"] {
            users::create(&pool, name, "h").await.unwrap();
        }
        // Fresh, so nobody fetches the real one.
        std::fs::write(
            dir.path().join("anime-list-full.json"),
            r#"[{"anilist_id":1,"imdb_id":["tt21"]},{"anilist_id":2,"imdb_id":["tt22"]}]"#,
        )
        .unwrap();
        Self {
            pool,
            dir,
            plex: FakePlex::start(),
            lists: FakeAniList::start(),
        }
    }

    /// cue as it runs with this `PLEX_TOKEN`.
    pub fn people(&self, token: &str) -> People {
        let url = self.plex.url.clone();
        let plex = PlexHome::new(url.clone(), token.into()).with_cloud(url);
        let data_dir = self.dir.path().to_path_buf();
        People {
            anilist: AniList::at(self.lists.url.clone()),
            ..People::new(self.pool.clone(), data_dir, Some(plex), None)
        }
    }

    /// cue without a Plex.
    pub fn people_without_plex(&self) -> People {
        People::new(self.pool.clone(), self.dir.path().into(), None, None)
    }

    /// One nightly sync, as the server does it.
    pub async fn night(&self, token: &str) {
        let plex = PlexClient::new(self.plex.url.clone(), token.into());
        let runner = SyncRunner::new(
            self.pool.clone(),
            vec![Arc::new(plex) as Arc<dyn CatalogueSource>],
            None,
            None,
            Some(Arc::new(self.people(token))),
            None,
        );
        assert!(runner.try_start());
        while runner.is_running() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// What one person has from outside, in short.
    pub async fn rows(&self, user: UserId) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT source || ' ' || imdb_id || ' ' || status
                 FROM watch_state WHERE user_id = ?1
             UNION ALL SELECT 'rating ' || imdb_id || ' ' || rating || ' ' || source
                 FROM user_ratings WHERE user_id = ?1
             ORDER BY 1",
        )
        .bind(user)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    pub async fn link(&self, user: UserId, source: Source) -> Connection {
        let link = connections::of(&self.pool, user, source).await.unwrap();
        link.unwrap()
    }

    pub async fn error(&self, user: UserId, source: Source) -> Option<String> {
        self.link(user, source).await.error
    }

    /// Account 1 as an older version left it: a watched film that is no longer on Plex,
    /// and a finished show that has gained an episode.
    pub async fn history(&self) {
        for sql in [
            "INSERT INTO watch_state VALUES (1, 'tt90', 'plex', 'watched', 5)",
            "INSERT INTO watch_state VALUES (1, 'tt2', 'plex', 'watched', 60)",
            "INSERT INTO plex_shows VALUES (1, 'tt2', 70, 11, 10)",
        ] {
            sqlx::query(sql).execute(&self.pool).await.unwrap();
        }
        self.plex
            .set(|f| f.person(ANA).shows = vec![("tt2", 10, 11)]);
    }

    /// Make plex.tv unreachable, and leave the Plex server alone.
    pub fn plex_tv_down(&self) {
        self.plex.set(|f| {
            for step in ["users", "switch", "owner", "whoami", "resources"] {
                f.trouble(step, Trouble::Status(503));
            }
        });
    }
}
