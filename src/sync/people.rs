//! Reading each person's own Plex profile and `AniList` list, every night and on demand.
//!
//! A read is done first and stored after, in one go, by `db::connections`. One person's
//! failure is noted on their connection and stops nobody else.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use sqlx::SqlitePool;

use super::anilist::load_map;
use super::anilist_ratings::{unexpected, AniList};
use super::note_failure;
use super::plex_home::{PlexHome, Profile};
use crate::auth::token_hash;
use crate::db::connections::{
    self, ConnectError, Connection, ListRead, PlexRead, Problem, Source, LOST,
};
use crate::db::motn_meta::now_unix;
use crate::db::users::UserId;
use crate::services::embeddings::{backfill_rated, Embedder};

/// How long somebody waits for a read they asked for. Reverse proxies commonly give up
/// after 60 s, and then nobody would see what went wrong.
const PATIENCE: Duration = Duration::from_secs(45);

/// Why somebody was not connected. Nothing has changed then.
#[derive(Debug, thiserror::Error)]
pub enum Refused {
    #[error("the read failed: {}", .0.code())]
    Problem(Problem),
    #[error("another account has that profile")]
    Taken,
    #[error("there is no such account")]
    NoSuchUser,
    #[error("the connection was changed meanwhile")]
    Changed,
    #[error("there is nothing to read again")]
    NotConnected,
    #[error("Plex is not set up on this server")]
    NotSetUp,
    #[error(transparent)]
    Db(#[from] anyhow::Error),
}

impl From<Problem> for Refused {
    fn from(p: Problem) -> Self {
        Self::Problem(p)
    }
}

impl From<ConnectError> for Refused {
    fn from(e: ConnectError) -> Self {
        match e {
            ConnectError::Taken => Self::Taken,
            ConnectError::NoSuchUser => Self::NoSuchUser,
            ConnectError::Changed => Self::Changed,
            ConnectError::Db(e) => Self::Db(e),
        }
    }
}

/// What a new Plex connection brought.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Played {
    pub films: usize,
    pub shows: usize,
}

impl Played {
    fn of(read: &PlexRead) -> Self {
        let count = |film| {
            let played = read
                .records
                .iter()
                .filter(|r| r.film == film && r.played > 0);
            played
                .map(|r| r.key.as_str())
                .collect::<BTreeSet<_>>()
                .len()
        };
        Self {
            films: count(true),
            shows: count(false),
        }
    }
}

/// What a new `AniList` connection brought.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Listed {
    pub titles: usize,
    pub scores: usize,
}

impl Listed {
    fn of(read: &ListRead) -> Self {
        let scored = read.ratings.iter().map(|r| r.key.as_str());
        let titles: BTreeSet<&str> = read
            .states
            .iter()
            .map(|(key, _, _)| key.as_str())
            .chain(scored)
            .collect();
        Self {
            titles: titles.len(),
            scores: read.ratings.len(),
        }
    }
}

pub struct People {
    pool: SqlitePool,
    data_dir: PathBuf,
    plex: Option<PlexHome>,
    anilist: AniList,
    embedder: Option<Arc<dyn Embedder>>,
    patience: Duration,
}

impl People {
    #[must_use]
    pub fn new(
        pool: SqlitePool,
        data_dir: PathBuf,
        plex: Option<PlexHome>,
        embedder: Option<Arc<dyn Embedder>>,
    ) -> Self {
        Self {
            pool,
            data_dir,
            plex,
            anilist: AniList::default(),
            embedder,
            patience: PATIENCE,
        }
    }

    /// Whether this server has a Plex to read.
    #[must_use]
    pub const fn has_plex(&self) -> bool {
        self.plex.is_some()
    }

    /// Make sure cue knows whose the server's own Plex token is. A token that was asked
    /// about before is not asked about again, so this needs plex.tv only for a new one.
    ///
    /// While it is not known whose a new token is, its plays are stored for nobody.
    ///
    /// # Errors
    /// `NotSetUp`, a `Problem` if plex.tv would not say, or an error if a query fails.
    pub async fn check_token(&self) -> Result<(), Refused> {
        let plex = self.plex.as_ref().ok_or(Refused::NotSetUp)?;
        let hash = token_hash(plex.token());
        let known = connections::token_owner(&self.pool).await?;
        // A replaced token needs no note: its hash is not the known one, and until it is,
        // `main_person` is nobody.
        let same = known.as_ref().is_none_or(|k| k.hash == hash);
        let id = known.as_ref().and_then(|k| k.id.as_deref());
        if same && id.is_some() {
            return Ok(());
        }
        if known.is_none() {
            connections::assume_token(&self.pool, &hash).await?;
        }
        let owner = plex.token_owner().await?;
        if !same && id != Some(owner.id.as_str()) {
            // plex.tv knows this token, but an open server might not, and answer as its owner.
            plex.refuses_strangers().await?;
        }
        let owner = (owner.id.as_str(), owner.name.as_str());
        connections::set_token_owner(&self.pool, &hash, owner, same).await?;
        Ok(())
    }

    /// The Plex profiles there are to choose from, and who has each.
    ///
    /// # Errors
    /// `NotSetUp`, a `Problem`, or an error if a query fails.
    pub async fn profiles(&self) -> Result<Vec<(Profile, Option<UserId>)>, Refused> {
        let plex = self.plex.as_ref().ok_or(Refused::NotSetUp)?;
        self.within_patience(async {
            // Before this, account 1 may have the main profile without cue knowing it.
            self.check_token().await?;
            let links = connections::all(&self.pool).await?;
            let taken_by = |id: &str| {
                let has = |c: &&Connection| c.source == Source::Plex && c.account == id;
                links.iter().find(has).map(|c| c.user)
            };
            let all = plex.profiles().await?;
            Ok(all
                .into_iter()
                .map(|p| {
                    let user = taken_by(&p.id);
                    (p, user)
                })
                .collect())
        })
        .await
    }

    async fn within_patience<T>(
        &self,
        reading: impl std::future::Future<Output = Result<T, Refused>> + Send,
    ) -> Result<T, Refused> {
        tokio::time::timeout(self.patience, reading)
            .await
            .unwrap_or(Err(Refused::Problem(Problem::TooSlow)))
    }

    /// Feed `user` from a Plex profile, or read the one they have again, starting now.
    /// Whatever the profile holds is accepted, libraries that are gone included.
    ///
    /// # Errors
    /// Why nothing has changed.
    pub async fn connect_plex(
        &self,
        user: UserId,
        profile: Option<&str>,
    ) -> Result<Played, Refused> {
        // Only the reading is limited: once it is being stored, it is stored.
        let (before, profile, read) = self.within_patience(self.read_for(user, profile)).await?;
        let to = (profile.id.as_str(), profile.name.as_str());
        connections::connect_plex(&self.pool, user, before.as_deref(), to, &read, now_unix())
            .await?;
        tracing::info!("account {} is connected to a Plex profile", user.0);
        Ok(Played::of(&read))
    }

    /// Read a profile for `user`, and say which one they had when the reading began.
    async fn read_for(
        &self,
        user: UserId,
        profile: Option<&str>,
    ) -> Result<(Option<String>, Profile, PlexRead), Refused> {
        let plex = self.plex.as_ref().ok_or(Refused::NotSetUp)?;
        // First of all: until then account 1's profile has no id, and reading it again
        // would look like changing it and remove what cannot be read back.
        self.check_token().await?;
        let before = connections::of(&self.pool, user, Source::Plex).await?;
        let before = before.map(|c| c.account);
        let id = match (profile, &before) {
            (Some(id), _) => id.to_string(),
            (None, Some(id)) if id == LOST => return Err(Problem::ProfileLost.into()),
            (None, Some(id)) => id.clone(),
            (None, None) => return Err(Refused::NotConnected),
        };
        let mut all = plex.profiles().await?;
        let at = all.iter().position(|p| p.id == id);
        let profile = all.swap_remove(at.ok_or(Problem::ProfileGone)?);
        let read = if profile.main {
            if before.as_deref() != Some(profile.id.as_str()) {
                plex.refuses_strangers().await?;
            }
            plex.read_main().await?
        } else {
            plex.read(&id, None).await?
        };
        Ok((before, profile, read))
    }

    /// Feed `user` from the `AniList` list of `name`, starting now. An empty list is
    /// accepted.
    ///
    /// # Errors
    /// Why nothing has changed.
    pub async fn connect_anilist(&self, user: UserId, name: &str) -> Result<Listed, Refused> {
        let before = connections::of(&self.pool, user, Source::Anilist).await?;
        let before = before.map(|c| c.account);
        let read = self
            .within_patience(async {
                let map = self.anime_ids().await?;
                Ok(self.anilist.read(name, &map).await?)
            })
            .await?;
        let before = before.as_deref();
        connections::connect_anilist(&self.pool, user, before, name, &read, now_unix()).await?;
        tracing::info!("account {} is connected to an AniList list", user.0);
        if let Some(embedder) = self.embedder.clone() {
            // For you learns from titles outside the catalogue once they are embedded.
            let pool = self.pool.clone();
            tokio::spawn(async move { embed(&pool, embedder.as_ref()).await });
        }
        Ok(Listed::of(&read))
    }

    /// Stop feeding `user` from `source`, and remove what it said.
    ///
    /// # Errors
    /// Returns an error if a query fails (nothing changes then).
    pub async fn disconnect(&self, user: UserId, source: Source) -> anyhow::Result<()> {
        if connections::disconnect(&self.pool, user, source).await? {
            tracing::info!(
                "account {} is disconnected from {}",
                user.0,
                source.as_str()
            );
        }
        Ok(())
    }

    async fn anime_ids(&self) -> Result<super::anilist::AnimeIdMap, Problem> {
        let load = async {
            std::fs::create_dir_all(&self.data_dir)?;
            let client = crate::http::client(crate::http::SYNC_TIMEOUT);
            load_map(&client, &self.data_dir.join("anime-list-full.json")).await
        };
        load.await.map_err(|e: anyhow::Error| {
            tracing::warn!("the anime id list could not be loaded: {e:#}");
            Problem::IdMapDown
        })
    }

    /// Read everybody's profiles and lists, except the main Plex profile, whose plays
    /// came with the catalogue.
    pub async fn sync_all(&self) {
        let (links, main) = match self.links().await {
            Ok(both) => both,
            Err(e) => {
                tracing::error!("reading who is connected failed: {e:#}");
                return;
            }
        };
        let main = main.map(|c| c.user);
        let is = |source| move |c: &&Connection| c.source == source;
        if let Some(plex) = &self.plex {
            for c in links.iter().filter(is(Source::Plex)) {
                if Some(c.user) != main {
                    let read = match c.account.as_str() {
                        LOST => Err(Problem::ProfileLost),
                        // The main profile, and the token has just been replaced.
                        "" => Err(self.token_problem().await),
                        id => plex.read(id, c.libraries.as_deref()).await,
                    };
                    let stored = match read {
                        Ok(read) => {
                            Ok(connections::refresh_plex(&self.pool, c, &read, now_unix()).await)
                        }
                        Err(p) => Err(p),
                    };
                    self.report(c, stored).await;
                }
            }
        }
        let lists: Vec<&Connection> = links.iter().filter(is(Source::Anilist)).collect();
        if lists.is_empty() {
            return;
        }
        let map = self.anime_ids().await;
        for c in lists {
            let stored = match &map {
                Ok(map) => self.refresh_list(c, map).await,
                Err(p) => Err(*p),
            };
            self.report(c, stored).await;
        }
        if let Some(embedder) = &self.embedder {
            embed(&self.pool, embedder.as_ref()).await;
        }
    }

    async fn links(&self) -> anyhow::Result<(Vec<Connection>, Option<Connection>)> {
        let links = connections::all(&self.pool).await?;
        let hash = self.plex.as_ref().map(|p| token_hash(p.token()));
        let main = connections::main_person(&self.pool, hash.as_deref()).await?;
        Ok((links, main))
    }

    /// Why it is not known whose the server's token is.
    async fn token_problem(&self) -> Problem {
        match self.check_token().await {
            Err(Refused::Problem(p)) => p,
            _ => Problem::PlexTv,
        }
    }

    async fn refresh_list(
        &self,
        c: &Connection,
        map: &super::anilist::AnimeIdMap,
    ) -> Result<anyhow::Result<Option<usize>>, Problem> {
        let read = self.anilist.read(&c.account, map).await?;
        let had = match connections::anilist_rows(&self.pool, c.user).await {
            Ok(had) => had,
            Err(e) => return Ok(Err(e)),
        };
        if let Some(problem) = unexpected(&read, c, had) {
            return Err(problem);
        }
        Ok(connections::refresh_anilist(&self.pool, c, &read, now_unix()).await)
    }

    /// Log how a nightly read of `c` went, and note a failure where people see it.
    async fn report(&self, c: &Connection, stored: Result<anyhow::Result<Option<usize>>, Problem>) {
        let (who, source) = (c.user.0, c.source.as_str());
        match stored {
            Ok(Ok(Some(n))) => tracing::info!("account {who}: {source}: {n} titles"),
            Ok(Ok(None)) => tracing::info!("account {who}: {source}: changed meanwhile"),
            Ok(Err(e)) => {
                tracing::error!("account {who}: {source}: storing failed: {e:#}");
                note_failure(&self.pool, c, Problem::NotStored).await;
            }
            Err(p) => note_failure(&self.pool, c, p).await,
        }
    }

    /// Give account 1 the `AniList` name in the server's settings, once. After that the
    /// name lives in the database, and the setting does nothing.
    pub async fn move_anilist_name(&self, name: Option<&str>) {
        let Some(name) = name else { return };
        match connections::adopt_anilist_name(&self.pool, name).await {
            Ok(true) => tracing::info!("ANILIST_USERNAME now belongs to the first account"),
            Ok(false) => tracing::info!(
                "ANILIST_USERNAME is no longer used: everybody sets their own under Settings"
            ),
            Err(e) => tracing::error!("moving ANILIST_USERNAME failed: {e:#}"),
        }
    }
}

async fn embed(pool: &SqlitePool, embedder: &dyn Embedder) {
    match backfill_rated(pool, embedder).await {
        Ok(0) => {}
        Ok(n) => tracing::info!("embedded {n} rated titles"),
        Err(e) => tracing::error!("embedding rated titles failed: {e:#}"),
    }
}

#[cfg(test)]
#[path = "fake_world.rs"]
pub(crate) mod testing;

#[cfg(test)]
#[path = "people_tests.rs"]
mod tests;
