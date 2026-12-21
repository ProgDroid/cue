//! Catalogue sync subsystem: external clients behind `CatalogueSource`,
//! pure merge logic, DB reconciliation, and the run orchestrator.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use async_trait::async_trait;
use sqlx::SqlitePool;

use crate::db::connections::{self, Connection, PlexRead, Problem};
use crate::db::motn_meta::now_unix;
use crate::db::sync_runs;
use crate::models::{Service, TitleKind};
use crate::services::embeddings::{backfill, Embedder};
use crate::services::for_you::ForYouService;
use people::People;
use plex_home::owner_problem;

pub mod anilist;
pub mod anilist_ratings;
#[cfg(test)]
pub(crate) mod fake_anilist;
#[cfg(test)]
pub(crate) mod fake_plex;
pub mod merge;
pub mod motn;
pub mod people;
pub mod plex;
pub mod plex_home;
pub mod store;

/// One artwork reference plus how the proxy endpoint must serve it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageRef {
    /// Public absolute URL (when `remote`) or a relative Plex path (when not).
    pub value: String,
    /// `true` => public CDN URL (302 redirect); `false` => Plex path (token proxy).
    pub remote: bool,
}

/// What Plex knows about one title's plays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchRecord {
    /// The user-data key (an `imdb_id`, per D6).
    pub key: String,
    /// Episodes played, or plays of a film.
    pub played: i64,
    /// How many episodes a show has; `None` for a film, or when Plex did not say.
    pub episodes: Option<i64>,
    /// Last play in unix seconds, 0 when unknown.
    pub played_at: i64,
    /// A film, which is finished once played.
    pub film: bool,
}

impl WatchRecord {
    /// Everything there is has been played.
    #[must_use]
    pub fn finished(&self) -> bool {
        self.played > 0 && (self.film || self.episodes.is_some_and(|n| self.played >= n))
    }

    /// Orders copies of one title from least to most played.
    pub(crate) fn rank(&self) -> (bool, i64, i64) {
        (self.finished(), self.played, self.played_at)
    }
}

/// A source-agnostic catalogue row emitted by every `CatalogueSource`.
#[derive(Debug, Clone, PartialEq)]
pub struct FetchedTitle {
    pub imdb_id: Option<String>,
    pub tmdb_id: Option<String>,
    pub plex_guid: Option<String>,
    pub title: String,
    pub year: Option<i64>,
    pub kind: TitleKind,
    pub score: Option<f64>,
    pub length: Option<String>,
    pub description: Option<String>,
    pub genres: Vec<String>,
    pub cast: Vec<String>,
    pub services: Vec<Service>,
    /// Plex per-item ratingKey (Plex source only); used to build a Plex web link.
    pub plex_rating_key: Option<String>,
    /// Per-service "watch here" web links (MOTN `link`); empty for Plex.
    pub links: Vec<(Service, String)>,
    pub poster: Option<ImageRef>,
    pub backdrop: Option<ImageRef>,
}

/// What one fetch of a source returned.
#[derive(Debug, Clone, Default)]
pub struct Fetched {
    pub titles: Vec<FetchedTitle>,
    /// What the owner of the source's token has played. `None` means this source does
    /// not know, which leaves the stored plays alone; `Some` replaces them.
    pub plays: Option<PlexRead>,
}

impl From<Vec<FetchedTitle>> for Fetched {
    fn from(titles: Vec<FetchedTitle>) -> Self {
        Self {
            titles,
            plays: None,
        }
    }
}

/// An external catalogue client. A *client* is the unit of fetching and failure;
/// the *services* it owns are the unit of membership reconciliation.
#[allow(clippy::double_must_use)] // async_trait expansion marks the boxed future #[must_use]
#[async_trait]
pub trait CatalogueSource: Send + Sync {
    /// Client name, used for logging/orchestration (e.g. "plex", "motn").
    fn name(&self) -> &'static str;
    /// The `title_services` membership(s) this client owns
    /// (Plex → `[Plex]`; MOTN → `[Disney, Crunchyroll]`).
    fn services(&self) -> &'static [Service];
    /// Hash of the token this client uses, if whose plays it returns depends on that.
    fn token_hash(&self) -> Option<String> {
        None
    }
    /// Fetch the client's current catalogue, and the plays if it knows them.
    ///
    /// # Errors
    /// Returns an error if the upstream request fails or a body cannot be parsed.
    async fn fetch(&self) -> anyhow::Result<Fetched>;

    /// Note the episodes that arrived since the last call; returns how many.
    ///
    /// # Errors
    /// Returns an error if a request, a body or a write fails. Never fatal to a sync.
    async fn sync_episodes(&self) -> anyhow::Result<usize> {
        Ok(0)
    }

    /// Server-global metadata to persist after a successful fetch (e.g. the Plex
    /// `machineIdentifier`, used to build watch deep links). Default: none.
    ///
    /// # Errors
    /// Returns an error if the upstream request fails or the body cannot be parsed.
    async fn server_meta(&self) -> anyhow::Result<Vec<(String, String)>> {
        Ok(Vec::new())
    }
}

/// A source whose fetch succeeded, with the plays it returned.
type Answered<'a> = (&'a Arc<dyn CatalogueSource>, Option<PlexRead>);

/// Run one full sync: fetch every source, merge, reconcile each successfully
/// fetched service, prune orphans, embed new titles, and record `sync_runs`.
///
/// Never returns `Err` for a single source failure — a failed source is recorded
/// and its services are left untouched (scoped prune).
///
/// # Errors
/// Returns an error only if a DB write fails irrecoverably.
pub async fn run_sync(
    pool: &SqlitePool,
    sources: &[Arc<dyn CatalogueSource>],
    embedder: Option<&dyn Embedder>,
) -> anyhow::Result<()> {
    let mut fetched: Vec<FetchedTitle> = Vec::new();
    let mut ok_services: Vec<Service> = Vec::new();
    let mut ok_sources: Vec<Answered> = Vec::new();
    let mut failures: Vec<(Service, String)> = Vec::new();
    // Before the reading starts, so that a change made meanwhile wins.
    let token = sources.iter().find_map(|s| s.token_hash());
    let main = connections::main_person(pool, token.as_deref())
        .await
        .unwrap_or_else(|e| {
            tracing::error!("who has the main Plex profile could not be read: {e:#}");
            None
        });

    for src in sources {
        match src.fetch().await {
            Ok(Fetched { titles, plays }) => {
                tracing::info!("sync source {} fetched {} rows", src.name(), titles.len());
                fetched.extend(titles);
                ok_services.extend_from_slice(src.services());
                ok_sources.push((src, plays));
            }
            Err(e) => {
                tracing::error!("sync source {} failed: {e:#}", src.name());
                for s in src.services() {
                    failures.push((*s, format!("{e:#}")));
                }
                if let (Some(main), true) = (&main, src.services().contains(&Service::Plex)) {
                    note_failure(pool, main, owner_problem(&e)).await;
                }
            }
        }
    }

    if let Err(e) = store_catalogue(pool, fetched, ok_services, &failures).await {
        // The plays come after it and are not stored either.
        if let Some(main) = main.filter(|_| ok_sources.iter().any(|(_, plays)| plays.is_some())) {
            note_failure(pool, &main, Problem::NotStored).await;
        }
        return Err(e);
    }

    sync_watch_data(pool, &ok_sources, main.as_ref()).await;

    // Persist server-global metadata (e.g. Plex machineIdentifier) from each
    // successful source. Non-fatal: a failure logs and leaves the prior value,
    // so a stale-but-present machine id still builds working links.
    for (src, _) in &ok_sources {
        match src.server_meta().await {
            Ok(pairs) => {
                for (k, v) in pairs {
                    if let Err(e) = crate::db::app_meta::set(pool, &k, &v).await {
                        tracing::error!("app_meta set {k} failed: {e:#}");
                    }
                }
            }
            Err(e) => tracing::error!("server_meta fetch failed for {}: {e:#}", src.name()),
        }
    }

    if let Some(emb) = embedder {
        match backfill(pool, emb).await {
            Ok(n) => tracing::info!("sync embedded {n} titles"),
            Err(e) => tracing::error!("sync embedding backfill failed: {e:#}"),
        }
    } else {
        tracing::warn!("OPENAI_API_KEY unset — synced titles left unembedded");
    }

    // Bound sync_runs growth: keep the newest 100 rows per source. Non-fatal.
    match sync_runs::prune_old_runs(pool, 100).await {
        Ok(n) if n > 0 => tracing::info!("pruned {n} old sync_runs rows"),
        Ok(_) => {}
        Err(e) => tracing::warn!("sync_runs prune failed: {e:#}"),
    }
    Ok(())
}

/// Store the titles of the sources that answered (`ok_services`), and record how each did.
async fn store_catalogue(
    pool: &SqlitePool,
    fetched: Vec<FetchedTitle>,
    ok_services: Vec<Service>,
    failures: &[(Service, String)],
) -> anyhow::Result<()> {
    let merged = merge::merge(fetched);
    #[allow(clippy::type_complexity)] // three-tuple (id, services, links) is self-documenting here
    let mut id_services: Vec<(i64, Vec<Service>, Vec<(Service, String)>)> =
        Vec::with_capacity(merged.len());
    for m in &merged {
        let id = store::upsert_title(pool, m).await?;
        id_services.push((id, m.services.clone(), m.links.clone()));
    }

    // Reconcile + record only the services whose client succeeded.
    let mut unique_ok = ok_services;
    unique_ok.sort_by_key(|s| s.as_str());
    unique_ok.dedup();
    for svc in &unique_ok {
        let desired: Vec<(i64, Option<String>)> = id_services
            .iter()
            .filter(|(_, services, _)| services.contains(svc))
            .map(|(id, _, links)| {
                let link = links.iter().find(|(s, _)| s == svc).map(|(_, l)| l.clone());
                (*id, link)
            })
            .collect();
        let count = i64::try_from(desired.len()).unwrap_or(i64::MAX);
        store::reconcile_service(pool, *svc, &desired).await?;
        sync_runs::record(pool, svc.as_str(), "ok", count, None).await?;
    }
    for (svc, err) in failures {
        sync_runs::record(pool, svc.as_str(), "error", 0, Some(err)).await?;
    }

    // Prune titles that have no membership in any service touched this run
    // (either successfully reconciled or explicitly failed/protected).
    // This preserves titles exclusively owned by failed sources (scoped prune)
    // while removing stale seed/previous data from unrelated services.
    // Prune only when at least one source succeeded. If every source failed
    // (a total outage), skip pruning entirely so a transient outage never
    // empties the catalogue. `all_touched` includes failed sources' services
    // so their existing titles are never pruned when another source did sync.
    if !unique_ok.is_empty() {
        let all_touched: Vec<&str> = unique_ok
            .iter()
            .map(|s| s.as_str())
            .chain(failures.iter().map(|(s, _)| s.as_str()))
            .collect();
        let pruned = store::prune_orphans_scoped(pool, &all_touched).await?;
        tracing::info!("sync pruned {pruned} orphaned titles");
    }
    Ok(())
}

/// Store the plays and new episodes of each source that answered.
///
/// Secondary enrichment: an error is logged, never fatal. A source that failed, or that
/// does not know plays (MOTN), replaces nothing, so an outage cannot wipe Plex's rows.
/// The plays are those of whoever owns the server's Plex token, `main`. If nobody here
/// has that profile, or it is not known whose the token is, they are nobody's.
async fn sync_watch_data(pool: &SqlitePool, sources: &[Answered<'_>], main: Option<&Connection>) {
    for (src, plays) in sources {
        if let (Some(read), Some(main)) = (plays, main) {
            match connections::refresh_plex(pool, main, read, now_unix()).await {
                Ok(Some(n)) => tracing::info!("sync: {n} titles played on {}", src.name()),
                Ok(None) => tracing::info!("sync: the main profile changed meanwhile"),
                Err(e) => {
                    tracing::error!("storing plays from {} failed: {e:#}", src.name());
                    note_failure(pool, main, Problem::NotStored).await;
                }
            }
        }
        match src.sync_episodes().await {
            Ok(0) => {}
            Ok(n) => tracing::info!("sync: {n} episode arrivals from {}", src.name()),
            Err(e) => tracing::error!("episode check on {} failed: {e:#}", src.name()),
        }
    }
}

/// Note on `c` why a read of it brought nothing. Never fatal: at worst it is only logged.
async fn note_failure(pool: &SqlitePool, c: &Connection, problem: Problem) {
    let (who, source) = (c.user.0, c.source.as_str());
    tracing::warn!("account {who}: {source}: {}", problem.code());
    if let Err(e) = connections::note_failure(pool, c, problem, now_unix()).await {
        tracing::error!("noting a failure for account {who} failed: {e:#}");
    }
}

/// Owns the sources + embedder and guards against concurrent runs.
pub struct SyncRunner {
    pool: SqlitePool,
    sources: Vec<Arc<dyn CatalogueSource>>,
    embedder: Option<Arc<dyn Embedder>>,
    anilist_dir: Option<std::path::PathBuf>,
    people: Option<Arc<People>>,
    for_you: Option<Arc<ForYouService>>,
    running: AtomicBool,
}

impl SyncRunner {
    #[must_use]
    pub fn new(
        pool: SqlitePool,
        sources: Vec<Arc<dyn CatalogueSource>>,
        embedder: Option<Arc<dyn Embedder>>,
        anilist_dir: Option<std::path::PathBuf>,
        people: Option<Arc<People>>,
        for_you: Option<Arc<ForYouService>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            pool,
            sources,
            embedder,
            anilist_dir,
            people,
            for_you,
            running: AtomicBool::new(false),
        })
    }

    /// Whether a source with this client name (e.g. `"motn"`) is configured.
    #[must_use]
    pub fn has_source(&self, name: &str) -> bool {
        self.sources.iter().any(|s| s.name() == name)
    }

    #[must_use]
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Relaxed)
    }

    /// Spawn a sync if none is in flight. Returns `false` if one is already running.
    pub fn try_start(self: &Arc<Self>) -> bool {
        if self
            .running
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            return false;
        }
        let me = Arc::clone(self);
        tokio::spawn(async move {
            let embedder = me.embedder.as_deref();
            let plex = me.people.as_ref().filter(|p| p.has_plex());
            if let Some(people) = plex {
                if let Err(e) = people.check_token().await {
                    tracing::warn!("whose the server's Plex token is could not be checked: {e}");
                }
            }
            if let Err(e) = run_sync(&me.pool, &me.sources, embedder).await {
                tracing::error!("sync run failed: {e:#}");
            }
            if let Some(dir) = me.anilist_dir.clone() {
                if let Err(e) = anilist::enrich(&me.pool, &dir).await {
                    tracing::error!("anilist enrich failed: {e:#}");
                }
            }
            if let Some(people) = &me.people {
                people.sync_all().await;
            }
            me.running.store(false, Ordering::Release);
            // Every sync invalidates what For you and Ask keep in memory. Reload it
            // now, not when the user next opens either.
            if let Some(for_you) = &me.for_you {
                for_you.warm(&me.pool).await;
            }
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fetched_title_constructs() {
        let t = FetchedTitle {
            imdb_id: Some("tt1".into()),
            tmdb_id: None,
            plex_guid: None,
            title: "X".into(),
            year: Some(2020),
            kind: TitleKind::Movie,
            score: None,
            length: None,
            description: None,
            genres: vec![],
            cast: vec![],
            services: vec![Service::Plex],
            plex_rating_key: None,
            links: vec![],
            poster: None,
            backdrop: None,
        };
        assert_eq!(t.services, vec![Service::Plex]);
    }
}

#[cfg(test)]
mod orchestrator_tests {
    use super::*;
    use crate::db::{init_pool, seed::seed_if_empty};
    use crate::models::{Service, TitleKind};
    use std::sync::atomic::AtomicUsize;
    use std::sync::Arc;

    struct FakeSource {
        name: &'static str,
        services: Vec<Service>,
        result: anyhow::Result<Vec<FetchedTitle>>,
    }
    #[async_trait]
    impl CatalogueSource for FakeSource {
        fn name(&self) -> &'static str {
            self.name
        }
        fn services(&self) -> &'static [Service] {
            // leak a 'static slice for the test
            Box::leak(self.services.clone().into_boxed_slice())
        }
        async fn fetch(&self) -> anyhow::Result<Fetched> {
            match &self.result {
                Ok(v) => Ok(v.clone().into()),
                Err(e) => Err(anyhow::anyhow!("{e}")),
            }
        }
    }

    fn title(imdb: &str, services: Vec<Service>) -> FetchedTitle {
        FetchedTitle {
            imdb_id: Some(imdb.into()),
            tmdb_id: None,
            plex_guid: None,
            title: imdb.into(),
            year: Some(2020),
            kind: TitleKind::Movie,
            score: None,
            length: None,
            description: None,
            genres: vec!["action".into()],
            cast: vec![],
            services,
            plex_rating_key: None,
            links: vec![],
            poster: None,
            backdrop: None,
        }
    }

    async fn pool() -> (sqlx::SqlitePool, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("t.db");
        let url = format!("sqlite:{}", db.to_string_lossy().replace('\\', "/"));
        (init_pool(&url).await.unwrap(), dir)
    }

    #[tokio::test]
    async fn run_sync_replaces_seed_with_fetched_titles() {
        let (p, _dir) = pool().await;
        seed_if_empty(&p).await.unwrap();
        let plex = Arc::new(FakeSource {
            name: "plex",
            services: vec![Service::Plex],
            result: Ok(vec![title("tt100", vec![Service::Plex])]),
        }) as Arc<dyn CatalogueSource>;
        run_sync(&p, &[plex], None).await.unwrap();
        let imdbs: Vec<String> = sqlx::query_scalar("SELECT imdb_id FROM titles")
            .fetch_all(&p)
            .await
            .unwrap();
        assert_eq!(
            imdbs,
            vec!["tt100".to_string()],
            "seed pruned, fetched title remains"
        );
    }

    #[tokio::test]
    async fn run_sync_with_empty_ok_source_completes() {
        let (p, _dir) = pool().await;
        let empty = Arc::new(FakeSource {
            name: "plex",
            services: vec![Service::Plex],
            result: Ok(vec![]),
        }) as Arc<dyn CatalogueSource>;
        // Must return Ok (not hang/panic) when an ok source yields zero titles.
        run_sync(&p, &[empty], None).await.unwrap();
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM titles")
            .fetch_one(&p)
            .await
            .unwrap();
        assert_eq!(n, 0);
    }

    #[tokio::test]
    async fn failed_source_does_not_prune_its_services() {
        let (p, _dir) = pool().await;
        // Pre-populate a crunchyroll title via a successful MOTN-like run.
        let motn_ok = Arc::new(FakeSource {
            name: "motn",
            services: vec![Service::Disney, Service::Crunchyroll],
            result: Ok(vec![title("ttC", vec![Service::Crunchyroll])]),
        }) as Arc<dyn CatalogueSource>;
        run_sync(&p, &[motn_ok], None).await.unwrap();
        // Now run with a Plex success + MOTN failure.
        let plex = Arc::new(FakeSource {
            name: "plex",
            services: vec![Service::Plex],
            result: Ok(vec![title("ttP", vec![Service::Plex])]),
        }) as Arc<dyn CatalogueSource>;
        let motn_fail = Arc::new(FakeSource {
            name: "motn",
            services: vec![Service::Disney, Service::Crunchyroll],
            result: Err(anyhow::anyhow!("down")),
        }) as Arc<dyn CatalogueSource>;
        run_sync(&p, &[plex, motn_fail], None).await.unwrap();
        let imdbs: Vec<String> = sqlx::query_scalar("SELECT imdb_id FROM titles ORDER BY imdb_id")
            .fetch_all(&p)
            .await
            .unwrap();
        assert_eq!(
            imdbs,
            vec!["ttC".to_string(), "ttP".to_string()],
            "crunchyroll title survives MOTN outage"
        );
        // sync_runs records an error for the failed services.
        let errs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sync_runs WHERE status = 'error'")
            .fetch_one(&p)
            .await
            .unwrap();
        assert!(errs >= 1);
    }

    struct WatchFake {
        name: &'static str,
        services: Vec<Service>,
        fetch: anyhow::Result<Vec<FetchedTitle>>,
        plays: Option<PlexRead>,
        episode_checks: AtomicUsize,
    }
    #[async_trait]
    impl CatalogueSource for WatchFake {
        fn name(&self) -> &'static str {
            self.name
        }
        fn services(&self) -> &'static [Service] {
            Box::leak(self.services.clone().into_boxed_slice())
        }
        async fn fetch(&self) -> anyhow::Result<Fetched> {
            match &self.fetch {
                Ok(v) => Ok(Fetched {
                    titles: v.clone(),
                    plays: self.plays.clone(),
                }),
                Err(e) => Err(anyhow::anyhow!("{e}")),
            }
        }
        async fn sync_episodes(&self) -> anyhow::Result<usize> {
            self.episode_checks.fetch_add(1, Ordering::SeqCst);
            anyhow::bail!("episode check down")
        }
    }

    async fn plex_watch_count(pool: &sqlx::SqlitePool) -> i64 {
        sqlx::query_scalar("SELECT COUNT(*) FROM watch_state WHERE source = 'plex'")
            .fetch_one(pool)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn successful_source_replaces_plays() {
        let (p, _dir) = pool().await;
        // A stale plex row should be replaced by the new scan.
        sqlx::query("INSERT INTO watch_state VALUES (1,'ttSTALE','plex','in_progress',1)")
            .execute(&p)
            .await
            .unwrap();
        let plex = Arc::new(WatchFake {
            name: "plex",
            services: vec![Service::Plex],
            fetch: Ok(vec![title("ttP", vec![Service::Plex])]),
            plays: Some(
                vec![WatchRecord {
                    key: "ttW".into(),
                    played: 1,
                    episodes: None,
                    played_at: 1_600_000_000,
                    film: true,
                }]
                .into(),
            ),
            episode_checks: AtomicUsize::new(0),
        }) as Arc<dyn CatalogueSource>;
        run_sync(&p, &[plex], None).await.unwrap();

        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT imdb_id FROM watch_state WHERE source = 'plex' ORDER BY imdb_id",
        )
        .fetch_all(&p)
        .await
        .unwrap();
        assert_eq!(rows, vec!["ttW".to_string()]); // stale replaced
    }

    #[tokio::test]
    async fn failed_source_does_not_wipe_plays() {
        let (p, _dir) = pool().await;
        sqlx::query("INSERT INTO watch_state VALUES (1,'ttOLD','plex','watched',1)")
            .execute(&p)
            .await
            .unwrap();
        // Plex fetch fails -> source not "successful" -> apply skipped.
        let plex_fail = Arc::new(WatchFake {
            name: "plex",
            services: vec![Service::Plex],
            fetch: Err(anyhow::anyhow!("down")),
            plays: Some(PlexRead::default()),
            episode_checks: AtomicUsize::new(0),
        }) as Arc<dyn CatalogueSource>;
        // A MOTN success so the run still does real work.
        let motn = Arc::new(WatchFake {
            name: "motn",
            services: vec![Service::Disney, Service::Crunchyroll],
            fetch: Ok(vec![title("ttC", vec![Service::Crunchyroll])]),
            plays: None,
            episode_checks: AtomicUsize::new(0),
        }) as Arc<dyn CatalogueSource>;
        let sources = [plex_fail, motn];
        run_sync(&p, &sources, None).await.unwrap();
        assert_eq!(plex_watch_count(&p).await, 1); // ttOLD survives the outage

        // What went wrong with Plex stays what is shown if MOTN's titles cannot be stored.
        sqlx::query(
            "CREATE TRIGGER full BEFORE UPDATE ON titles
             BEGIN SELECT RAISE(ABORT, 'disk full'); END",
        )
        .execute(&p)
        .await
        .unwrap();
        run_sync(&p, &sources, None).await.unwrap_err();
        let main = connections::main_person(&p, None).await.unwrap().unwrap();
        assert_eq!(main.error.as_deref(), Some("plex_server"));
    }

    #[tokio::test]
    async fn only_a_failure_of_plex_is_noted_on_the_main_profile() {
        let (p, _dir) = pool().await;
        for (name, service, noted) in [
            ("motn", Service::Disney, None),
            ("plex", Service::Plex, Some("plex_server")),
        ] {
            let down = Arc::new(WatchFake {
                name,
                services: vec![service],
                fetch: Err(anyhow::anyhow!("down")),
                plays: None,
                episode_checks: AtomicUsize::new(0),
            }) as Arc<dyn CatalogueSource>;
            run_sync(&p, &[down], None).await.unwrap();
            let main = connections::main_person(&p, None).await.unwrap().unwrap();
            assert_eq!(main.error.as_deref(), noted, "{name}");
        }
    }

    #[tokio::test]
    async fn source_without_plays_does_not_touch_them() {
        let (p, _dir) = pool().await;
        sqlx::query("INSERT INTO watch_state VALUES (1,'ttOLD','plex','watched',1)")
            .execute(&p)
            .await
            .unwrap();
        // A successful source with no watch tag must not run a replace.
        let motn = Arc::new(WatchFake {
            name: "motn",
            services: vec![Service::Disney, Service::Crunchyroll],
            fetch: Ok(vec![title("ttC", vec![Service::Crunchyroll])]),
            plays: None,
            episode_checks: AtomicUsize::new(0),
        }) as Arc<dyn CatalogueSource>;
        run_sync(&p, &[motn], None).await.unwrap();
        assert_eq!(plex_watch_count(&p).await, 1); // ttOLD untouched (wipe-guard)
    }

    #[tokio::test]
    async fn a_failing_episode_check_runs_and_does_not_fail_the_sync() {
        let (p, _dir) = pool().await;
        let motn = Arc::new(WatchFake {
            name: "motn",
            services: vec![Service::Disney],
            fetch: Ok(vec![title("ttD", vec![Service::Disney])]),
            plays: None,
            episode_checks: AtomicUsize::new(0),
        });
        run_sync(&p, &[motn.clone() as Arc<dyn CatalogueSource>], None)
            .await
            .unwrap();
        assert_eq!(motn.episode_checks.load(Ordering::SeqCst), 1);
        let titles: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM titles")
            .fetch_one(&p)
            .await
            .unwrap();
        assert_eq!(titles, 1);
    }

    /// A fake source that returns links on fetch and key/value pairs from `server_meta`.
    struct MetaFake {
        name: &'static str,
        services: Vec<Service>,
        titles: Vec<FetchedTitle>,
        meta: anyhow::Result<Vec<(String, String)>>,
    }
    #[async_trait]
    impl CatalogueSource for MetaFake {
        fn name(&self) -> &'static str {
            self.name
        }
        fn services(&self) -> &'static [Service] {
            Box::leak(self.services.clone().into_boxed_slice())
        }
        async fn fetch(&self) -> anyhow::Result<Fetched> {
            Ok(self.titles.clone().into())
        }
        async fn server_meta(&self) -> anyhow::Result<Vec<(String, String)>> {
            match &self.meta {
                Ok(v) => Ok(v.clone()),
                Err(e) => Err(anyhow::anyhow!("{e}")),
            }
        }
    }

    #[tokio::test]
    async fn run_sync_persists_service_link_end_to_end() {
        let (p, _dir) = pool().await;
        // A MOTN-like source that emits a Crunchyroll link for one title.
        let motn = Arc::new(MetaFake {
            name: "motn",
            services: vec![Service::Disney, Service::Crunchyroll],
            titles: vec![{
                let mut t = title("ttCR", vec![Service::Crunchyroll]);
                t.links = vec![(
                    Service::Crunchyroll,
                    "https://crunchyroll.com/watch/ttCR".into(),
                )];
                t
            }],
            meta: Ok(vec![]),
        }) as Arc<dyn CatalogueSource>;
        run_sync(&p, &[motn], None).await.unwrap();

        // The link must be persisted in title_services.link for Crunchyroll.
        let link: Option<String> = sqlx::query_scalar(
            "SELECT ts.link FROM title_services ts
             JOIN titles t ON t.id = ts.title_id
             WHERE t.imdb_id = 'ttCR' AND ts.service = 'crunchyroll'",
        )
        .fetch_one(&p)
        .await
        .unwrap();
        assert_eq!(
            link.as_deref(),
            Some("https://crunchyroll.com/watch/ttCR"),
            "Crunchyroll link must be persisted after sync"
        );
    }

    #[tokio::test]
    async fn run_sync_persists_server_meta() {
        let (p, _dir) = pool().await;
        // A source that returns a server_meta pair (simulates Plex machineIdentifier).
        let src = Arc::new(MetaFake {
            name: "plex",
            services: vec![Service::Plex],
            titles: vec![title("ttP2", vec![Service::Plex])],
            meta: Ok(vec![("plex_machine_id".into(), "ABC123".into())]),
        }) as Arc<dyn CatalogueSource>;
        run_sync(&p, &[src], None).await.unwrap();

        let val: Option<String> =
            sqlx::query_scalar("SELECT value FROM app_meta WHERE key = 'plex_machine_id'")
                .fetch_optional(&p)
                .await
                .unwrap();
        assert_eq!(
            val.as_deref(),
            Some("ABC123"),
            "server_meta pair must land in app_meta"
        );
    }

    #[tokio::test]
    async fn run_sync_server_meta_error_is_non_fatal() {
        let (p, _dir) = pool().await;
        // A source whose server_meta() fails — sync must still return Ok.
        let src = Arc::new(MetaFake {
            name: "plex",
            services: vec![Service::Plex],
            titles: vec![title("ttP3", vec![Service::Plex])],
            meta: Err(anyhow::anyhow!("identity endpoint down")),
        }) as Arc<dyn CatalogueSource>;
        // Must not propagate the server_meta error.
        run_sync(&p, &[src], None).await.unwrap();
        // Title still persisted — sync core was unaffected.
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM titles WHERE imdb_id = 'ttP3'")
            .fetch_one(&p)
            .await
            .unwrap();
        assert_eq!(n, 1, "title persisted despite server_meta failure");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn runner_guard_rejects_concurrent_start() {
        use std::sync::atomic::{AtomicBool, Ordering};

        // A source whose fetch() blocks until released, so the first run is
        // GUARANTEED in flight when we attempt the second start. An empty-source
        // run can finish before the second `try_start` on a fast multi-thread
        // runtime (which made a timing-based version flaky in CI), so gate it.
        struct BlockingSource {
            gate: Arc<AtomicBool>,
        }
        #[async_trait]
        impl CatalogueSource for BlockingSource {
            fn name(&self) -> &'static str {
                "block"
            }
            fn services(&self) -> &'static [Service] {
                &[Service::Plex]
            }
            async fn fetch(&self) -> anyhow::Result<Fetched> {
                while !self.gate.load(Ordering::Acquire) {
                    tokio::task::yield_now().await;
                }
                Ok(Fetched::default())
            }
        }

        let (p, _dir) = pool().await;
        let gate = Arc::new(AtomicBool::new(false));
        let src = Arc::new(BlockingSource { gate: gate.clone() }) as Arc<dyn CatalogueSource>;
        let runner = SyncRunner::new(p, vec![src], None, None, None, None);

        // First start is accepted; its fetch() now blocks on the gate.
        assert!(runner.try_start(), "first start accepted");
        // A second start is rejected while the first run is in flight —
        // deterministic, since the first run cannot finish until we release.
        assert!(
            !runner.try_start(),
            "second start rejected while a run is in flight"
        );
        // Release the gate; the guard must clear once the run completes. Wait in
        // real time (not a yield-spin, which finishes far faster than the spawned
        // run's actual DB I/O) up to a generous bound.
        gate.store(true, Ordering::Release);
        for _ in 0..5_000 {
            if !runner.is_running() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
        assert!(!runner.is_running(), "guard resets after the run completes");
    }

    #[tokio::test]
    async fn a_sync_leaves_for_you_ready() {
        let (p, _dir) = pool().await;
        let plex = Arc::new(FakeSource {
            name: "plex",
            services: vec![Service::Plex],
            result: Ok(vec![title("tt100", vec![Service::Plex])]),
        }) as Arc<dyn CatalogueSource>;
        let for_you = Arc::new(ForYouService::default());
        let runner = SyncRunner::new(
            p.clone(),
            vec![plex],
            None,
            None,
            None,
            Some(Arc::clone(&for_you)),
        );
        assert!(runner.try_start());
        for _ in 0..5_000 {
            if for_you.computations() > 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
        assert_eq!(for_you.computations(), 1, "computed with no request");
        for_you
            .get(&p, crate::db::users::UserId::OWNER)
            .await
            .unwrap();
        assert_eq!(for_you.computations(), 1, "the request reuses it");
    }
}
