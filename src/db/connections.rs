//! Which Plex profile and `AniList` list feed each person, and storing what they say.
//!
//! Reading an outside service takes seconds, and the person may disconnect or change it
//! meanwhile. So whatever a read brings, its failure included, is stored in the same
//! transaction that finds the connection as it was when the read began, or not at all.

use sqlx::{Sqlite, SqliteConnection, SqlitePool, Transaction};

use super::app_meta;
use super::user_data::replace_anilist_ratings_in;
use super::users::UserId;
use super::watch_state::{replace_anilist_in, replace_plex_in, Mark};
use crate::sync::anilist_ratings::SyncedRating;
use crate::sync::WatchRecord;

#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[sqlx(rename_all = "lowercase")]
pub enum Source {
    Plex,
    Anilist,
}

impl Source {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Plex => "plex",
            Self::Anilist => "anilist",
        }
    }
}

/// One person's link to one source. See migration 0016 for the columns.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Connection {
    #[sqlx(rename = "user_id")]
    pub user: UserId,
    pub source: Source,
    pub account: String,
    pub label: String,
    pub checked_id: Option<i64>,
    pub libraries: Option<String>,
    pub read_at: Option<i64>,
    pub error: Option<String>,
    pub failing_since: Option<i64>,
}

/// Why a read stored nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    /// The server's own Plex token no longer works.
    TokenRefused,
    /// plex.tv did not answer, or not in a way cue understands.
    PlexTv,
    /// The Plex server did not.
    PlexServer,
    /// The Plex server lets anybody in, so cue could not tell whose plays it reads.
    OpenServer,
    /// The answer was somebody else's.
    WrongPerson,
    /// The profile is no longer in the Plex Home.
    ProfileGone,
    HasPin,
    /// The profile has no access to this server.
    NotShared,
    NoLibraries,
    /// A library that the last read saw is not there.
    LibraryMissing,
    AnilistDown,
    /// The list that says which anime is which `IMDb` title could not be fetched.
    IdMapDown,
    /// No such `AniList` user, or a private one.
    NoSuchList,
    /// The list had entries and now has none.
    EmptyList,
    /// The list had scores and now has none.
    NoScores,
    TooSlow,
    /// The read was fine, but could not be stored.
    NotStored,
    /// The token was replaced before cue knew whose profile this was: see `LOST`.
    ProfileLost,
    /// The server's own token may not switch to other profiles.
    SwitchRefused,
}

impl Problem {
    /// The name the database and the frontend know it by.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::TokenRefused => "token_refused",
            Self::PlexTv => "plex_tv",
            Self::PlexServer => "plex_server",
            Self::OpenServer => "open_server",
            Self::WrongPerson => "wrong_person",
            Self::ProfileGone => "profile_gone",
            Self::HasPin => "has_pin",
            Self::NotShared => "not_shared",
            Self::NoLibraries => "no_libraries",
            Self::LibraryMissing => "library_missing",
            Self::AnilistDown => "anilist_down",
            Self::IdMapDown => "id_map_down",
            Self::NoSuchList => "no_such_list",
            Self::EmptyList => "empty_list",
            Self::NoScores => "no_scores",
            Self::TooSlow => "too_slow",
            Self::NotStored => "not_stored",
            Self::ProfileLost => "profile_lost",
            Self::SwitchRefused => "switch_refused",
        }
    }
}

/// What one read of a Plex profile brought.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlexRead {
    pub records: Vec<WatchRecord>,
    /// The keys of the film and show libraries it saw, sorted and joined with commas.
    pub libraries: String,
}

#[cfg(test)]
impl From<Vec<WatchRecord>> for PlexRead {
    fn from(records: Vec<WatchRecord>) -> Self {
        Self {
            records,
            libraries: "1".into(),
        }
    }
}

/// What one read of an `AniList` list brought.
#[derive(Debug, PartialEq, Eq)]
pub struct ListRead {
    /// `AniList`'s id of the person whose list it is.
    pub owner: i64,
    pub states: Vec<(String, Mark, i64)>,
    pub ratings: Vec<SyncedRating>,
}

/// Why somebody could not be connected.
#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    #[error("another account has that profile")]
    Taken,
    #[error("there is no such account")]
    NoSuchUser,
    #[error("the connection was changed meanwhile")]
    Changed,
    #[error(transparent)]
    Db(anyhow::Error),
}

impl From<sqlx::Error> for ConnectError {
    fn from(e: sqlx::Error) -> Self {
        let kind = e.as_database_error().map(sqlx::error::DatabaseError::kind);
        match kind {
            Some(sqlx::error::ErrorKind::UniqueViolation) => Self::Taken,
            Some(sqlx::error::ErrorKind::ForeignKeyViolation) => Self::NoSuchUser,
            _ => Self::Db(e.into()),
        }
    }
}

const COLUMNS: &str = "SELECT user_id, source, account, label, checked_id, libraries,
                              read_at, error, failing_since FROM connections";

/// Every connection, by account.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn all(pool: &SqlitePool) -> anyhow::Result<Vec<Connection>> {
    let sql = sqlx::AssertSqlSafe(format!("{COLUMNS} ORDER BY user_id, source"));
    Ok(sqlx::query_as(sql).fetch_all(pool).await?)
}

/// `user`'s connection to `source`.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn of(
    pool: &SqlitePool,
    user: UserId,
    source: Source,
) -> anyhow::Result<Option<Connection>> {
    let sql = sqlx::AssertSqlSafe(format!("{COLUMNS} WHERE user_id = ? AND source = ?"));
    Ok(sqlx::query_as(sql)
        .bind(user)
        .bind(source)
        .fetch_optional(pool)
        .await?)
}

/// Whose the server's own Plex token was found to be. A token is recognised by its hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenOwner {
    /// Of the last token cue was sure about.
    pub hash: String,
    /// Its owner's id at plex.tv, once plex.tv has said. Until then the token is the one
    /// that has fed account 1 since before anybody could connect.
    pub id: Option<String>,
}

const TOKEN_HASH: &str = "plex.token_hash";
const TOKEN_ID: &str = "plex.token_id";
/// The account of somebody who had "the main profile" when the token was replaced, before
/// plex.tv had said whose it was. Nobody can tell any more; they have to choose again.
pub const LOST: &str = "lost";

/// Whose the server's own Plex token was found to be, if cue ever had one.
///
/// # Errors
/// Returns an error if a query fails.
pub async fn token_owner(pool: &SqlitePool) -> anyhow::Result<Option<TokenOwner>> {
    let id = app_meta::get(pool, TOKEN_ID).await?;
    let hash = app_meta::get(pool, TOKEN_HASH).await?;
    Ok(hash.map(|hash| TokenOwner { hash, id }))
}

/// Remember the token that feeds account 1, though not yet whose it is, so that another
/// one is noticed.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn assume_token(pool: &SqlitePool, hash: &str) -> anyhow::Result<()> {
    app_meta::set(pool, TOKEN_HASH, hash).await
}

/// Remember whose the server's token is. If it is the token that fed "the main profile"
/// all along (`same`), whoever has that gets its id. Otherwise theirs is lost.
///
/// # Errors
/// Returns an error if a query fails (nothing changes then).
pub async fn set_token_owner(
    pool: &SqlitePool,
    hash: &str,
    (id, name): (&str, &str),
    same: bool,
) -> anyhow::Result<()> {
    let mut tx = begin(pool).await?;
    for (key, value) in [(TOKEN_HASH, hash), (TOKEN_ID, id)] {
        app_meta::set_in(&mut tx, key, value).await?;
    }
    if same {
        sqlx::query(
            "UPDATE connections SET account = ?, label = ?
             WHERE source = 'plex' AND account = ''",
        )
        .bind(id)
        .bind(name)
    } else {
        sqlx::query(
            "UPDATE connections SET account = ?, label = 'unknown profile', error = ?,
                    failing_since = COALESCE(failing_since, unixepoch())
             WHERE source = 'plex' AND account = ''",
        )
        .bind(LOST)
        .bind(Problem::ProfileLost.code())
    }
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Whoever is fed by the server's own Plex token, whose plays come with the catalogue.
///
/// `hash` is that token's. If it is not the one cue is sure about, nobody is: its plays
/// could be anybody's.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn main_person(
    pool: &SqlitePool,
    hash: Option<&str>,
) -> anyhow::Result<Option<Connection>> {
    let known = token_owner(pool).await?;
    let id = match (known, hash) {
        (Some(known), Some(hash)) if known.hash != hash => return Ok(None),
        (Some(known), _) => known.id.unwrap_or_default(),
        (None, _) => String::new(),
    };
    let sql = sqlx::AssertSqlSafe(format!("{COLUMNS} WHERE source = 'plex' AND account = ?"));
    Ok(sqlx::query_as(sql).bind(id).fetch_optional(pool).await?)
}

/// Whether something of `user`'s has failed for so long that they should be told outside
/// Settings too.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn needs_attention(pool: &SqlitePool, user: UserId, now: i64) -> anyhow::Result<bool> {
    const PATIENCE_SECS: i64 = 3 * 86_400;
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM connections WHERE user_id = ? AND failing_since <= ?)",
    )
    .bind(user)
    .bind(now - PATIENCE_SECS)
    .fetch_one(pool)
    .await?)
}

/// Whether `AniList` has given `user` any statuses, and any scores.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn anilist_rows(pool: &SqlitePool, user: UserId) -> anyhow::Result<(bool, bool)> {
    Ok(sqlx::query_as(
        "SELECT EXISTS(SELECT 1 FROM watch_state WHERE user_id = ?1 AND source = 'anilist'),
                EXISTS(SELECT 1 FROM user_ratings WHERE user_id = ?1 AND source = 'anilist')",
    )
    .bind(user)
    .fetch_one(pool)
    .await?)
}

/// Connect account 1 to the `AniList` name from the server's settings, once per database
/// and only if it has none. Returns whether it did.
///
/// # Errors
/// Returns an error if a query fails (nothing changes then).
pub async fn adopt_anilist_name(pool: &SqlitePool, name: &str) -> anyhow::Result<bool> {
    const MOVED: &str = "anilist.moved";
    if app_meta::get(pool, MOVED).await?.is_some() {
        return Ok(false);
    }
    let mut tx = begin(pool).await?;
    let done = sqlx::query(
        "INSERT INTO connections (user_id, source, account, label)
         SELECT id, 'anilist', ?1, ?1 FROM users WHERE id = ?2
         ON CONFLICT(user_id, source) DO NOTHING",
    )
    .bind(name)
    .bind(UserId::OWNER)
    .execute(&mut *tx)
    .await?;
    app_meta::set_in(&mut tx, MOVED, "1").await?;
    tx.commit().await?;
    Ok(done.rows_affected() > 0)
}

/// Note a good read, if `c` is still as it was when the read began.
async fn still_current(
    conn: &mut SqliteConnection,
    c: &Connection,
    checked_id: Option<i64>,
    libraries: Option<&str>,
    now: i64,
) -> sqlx::Result<bool> {
    // `read_at` too: a slow nightly read must not undo a newer one made by hand. The main
    // profile getting its id ('' until plex.tv has said it) is no change.
    let done = sqlx::query(
        "UPDATE connections
         SET read_at = ?, checked_id = ?, libraries = ?, error = NULL, failing_since = NULL
         WHERE user_id = ? AND source = ? AND read_at IS ?
           AND (account = ? OR (? AND account = (SELECT value FROM app_meta WHERE key = ?)))",
    )
    .bind(now)
    .bind(checked_id)
    .bind(libraries)
    .bind(c.user)
    .bind(c.source)
    .bind(c.read_at)
    .bind(&c.account)
    .bind(c.source == Source::Plex && c.account.is_empty())
    .bind(TOKEN_ID)
    .execute(conn)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// Take the write lock first: a transaction that reads and then writes fails at once,
/// without waiting, if anything else wrote in between.
async fn begin(pool: &SqlitePool) -> sqlx::Result<Transaction<'static, Sqlite>> {
    pool.begin_with("BEGIN IMMEDIATE").await
}

/// Store a new read of a Plex profile. Returns how many titles have been played, or
/// `None`, having stored nothing, if the connection has changed or been read since.
///
/// # Errors
/// Returns an error if a query fails (nothing is stored then).
pub async fn refresh_plex(
    pool: &SqlitePool,
    c: &Connection,
    read: &PlexRead,
    now: i64,
) -> anyhow::Result<Option<usize>> {
    let mut tx = begin(pool).await?;
    if !still_current(&mut tx, c, None, Some(&read.libraries), now).await? {
        return Ok(None);
    }
    let played = replace_plex_in(&mut tx, c.user, &read.records, now).await?;
    tx.commit().await?;
    Ok(Some(played))
}

/// Store a new read of an `AniList` list. Returns how many scores are stored, or `None`,
/// having stored nothing, if the connection has changed or been read since.
///
/// # Errors
/// Returns an error if a query fails (nothing is stored then).
pub async fn refresh_anilist(
    pool: &SqlitePool,
    c: &Connection,
    read: &ListRead,
    now: i64,
) -> anyhow::Result<Option<usize>> {
    let mut tx = begin(pool).await?;
    if !still_current(&mut tx, c, Some(read.owner), None, now).await? {
        return Ok(None);
    }
    replace_anilist_in(&mut tx, c.user, &read.states).await?;
    let scores = replace_anilist_ratings_in(&mut tx, c.user, &read.ratings).await?;
    tx.commit().await?;
    Ok(Some(scores))
}

/// Remove what `source` said about `user`. What was set in cue or imported stays.
async fn forget(conn: &mut SqliteConnection, user: UserId, source: Source) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM watch_state WHERE user_id = ? AND source = ?")
        .bind(user)
        .bind(source)
        .execute(&mut *conn)
        .await?;
    let sql = match source {
        Source::Plex => "DELETE FROM plex_shows WHERE user_id = ?",
        Source::Anilist => "DELETE FROM user_ratings WHERE user_id = ? AND source = 'anilist'",
    };
    sqlx::query(sql).bind(user).execute(conn).await?;
    Ok(())
}

/// Write the connection as it is after a good read.
async fn link(
    conn: &mut SqliteConnection,
    user: UserId,
    source: Source,
    (account, label): (&str, &str),
    (checked_id, libraries): (Option<i64>, Option<&str>),
    now: i64,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO connections (user_id, source, account, label, checked_id, libraries, read_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(user_id, source) DO UPDATE SET
             account = excluded.account, label = excluded.label,
             checked_id = excluded.checked_id, libraries = excluded.libraries,
             read_at = excluded.read_at, error = NULL, failing_since = NULL",
    )
    .bind(user)
    .bind(source)
    .bind(account)
    .bind(label)
    .bind(checked_id)
    .bind(libraries)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(())
}

/// Fail if `user`'s connection is no longer to `before`, the account it was to when the
/// reading began (`None` for no connection). Somebody has decided otherwise since.
async fn unchanged(
    conn: &mut SqliteConnection,
    user: UserId,
    source: Source,
    before: Option<&str>,
) -> Result<(), ConnectError> {
    let now: Option<String> =
        sqlx::query_scalar("SELECT account FROM connections WHERE user_id = ? AND source = ?")
            .bind(user)
            .bind(source)
            .fetch_optional(conn)
            .await?;
    if now.as_deref() == before {
        Ok(())
    } else {
        Err(ConnectError::Changed)
    }
}

/// Feed `user` from the Plex profile `account`, starting with what was just read of it.
///
/// What another profile said before is removed. Returns how many titles have been played.
/// `before` is the account they were connected to when the reading began.
///
/// # Errors
/// `Changed`, `Taken`, `NoSuchUser`, or an error if a query fails. Nothing changes then.
pub async fn connect_plex(
    pool: &SqlitePool,
    user: UserId,
    before: Option<&str>,
    (account, label): (&str, &str),
    read: &PlexRead,
    now: i64,
) -> Result<usize, ConnectError> {
    let mut tx = begin(pool).await?;
    unchanged(&mut tx, user, Source::Plex, before).await?;
    match before {
        // It may be the very same profile, whose rows could not all be read again.
        Some("") => {
            let e = anyhow::anyhow!("whose profile this account has is not known yet");
            return Err(ConnectError::Db(e));
        }
        // What is stored is their own, from a profile nobody can name any more.
        Some(LOST) => {}
        Some(same) if same == account => {}
        _ => forget(&mut tx, user, Source::Plex).await?,
    }
    let facts = (None, Some(read.libraries.as_str()));
    link(&mut tx, user, Source::Plex, (account, label), facts, now).await?;
    let played = replace_plex_in(&mut tx, user, &read.records, now)
        .await
        .map_err(ConnectError::Db)?;
    tx.commit().await?;
    Ok(played)
}

/// Feed `user` from the `AniList` list of `name`, starting with what was just read of it.
///
/// What another list said before is replaced. Returns how many scores are stored.
/// `before` is the name they were connected to when the reading began.
///
/// # Errors
/// `Changed`, `NoSuchUser`, or an error if a query fails. Nothing changes then.
pub async fn connect_anilist(
    pool: &SqlitePool,
    user: UserId,
    before: Option<&str>,
    name: &str,
    read: &ListRead,
    now: i64,
) -> Result<usize, ConnectError> {
    let mut tx = begin(pool).await?;
    unchanged(&mut tx, user, Source::Anilist, before).await?;
    let facts = (Some(read.owner), None);
    link(&mut tx, user, Source::Anilist, (name, name), facts, now).await?;
    // Unlike Plex, a list is always replaced as a whole, whoever's it was before.
    replace_anilist_in(&mut tx, user, &read.states)
        .await
        .map_err(ConnectError::Db)?;
    let scores = replace_anilist_ratings_in(&mut tx, user, &read.ratings)
        .await
        .map_err(ConnectError::Db)?;
    tx.commit().await?;
    Ok(scores)
}

/// Stop feeding `user` from `source`, and remove what it said. Returns whether they were
/// connected.
///
/// # Errors
/// Returns an error if a query fails (nothing changes then).
pub async fn disconnect(pool: &SqlitePool, user: UserId, source: Source) -> anyhow::Result<bool> {
    let mut tx = begin(pool).await?;
    let done = sqlx::query("DELETE FROM connections WHERE user_id = ? AND source = ?")
        .bind(user)
        .bind(source)
        .execute(&mut *tx)
        .await?;
    forget(&mut tx, user, source).await?;
    tx.commit().await?;
    Ok(done.rows_affected() > 0)
}

/// Note that a read of `c` failed, if the connection is still the one that was read.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn note_failure(
    pool: &SqlitePool,
    c: &Connection,
    problem: Problem,
    now: i64,
) -> anyhow::Result<()> {
    sqlx::query(
        "UPDATE connections SET error = ?, failing_since = COALESCE(failing_since, ?)
         WHERE user_id = ? AND source = ? AND account = ? AND read_at IS ?",
    )
    .bind(problem.code())
    .bind(now)
    .bind(c.user)
    .bind(c.source)
    .bind(&c.account)
    .bind(c.read_at)
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::user_data::set_rating;
    use crate::db::watch_state::set_manual;
    use crate::db::{init_pool, users};
    use crate::import::imdb_ratings::RatedTitle;
    use crate::models::{TitleKind, WatchStatus};

    const A: UserId = UserId::OWNER;
    const B: UserId = UserId(2);

    async fn two_people() -> (SqlitePool, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("test.db");
        let url = format!("sqlite:{}", db.to_string_lossy().replace('\\', "/"));
        let pool = init_pool(&url).await.unwrap();
        assert_eq!(users::create(&pool, "Bo", "h").await.unwrap(), B);
        disconnect(&pool, A, Source::Plex).await.unwrap();
        (pool, dir)
    }

    fn film(key: &str) -> WatchRecord {
        WatchRecord {
            key: key.into(),
            played: 1,
            episodes: None,
            played_at: 60,
            film: true,
        }
    }

    fn show(key: &str, played: i64, episodes: i64) -> WatchRecord {
        WatchRecord {
            episodes: Some(episodes),
            film: false,
            played,
            ..film(key)
        }
    }

    fn plays(records: &[WatchRecord]) -> PlexRead {
        PlexRead {
            records: records.to_vec(),
            libraries: "1,2".into(),
        }
    }

    fn list(owner: i64, titles: &[(&str, i64)]) -> ListRead {
        ListRead {
            owner,
            states: titles
                .iter()
                .map(|(k, _)| ((*k).to_string(), Mark::Watched, 5))
                .collect(),
            ratings: titles
                .iter()
                .map(|(k, rating)| SyncedRating {
                    key: (*k).into(),
                    rating: *rating,
                    updated_at: 5,
                    title: RatedTitle {
                        title: (*k).into(),
                        year: 2000,
                        kind: TitleKind::Series,
                        genres: String::new(),
                    },
                })
                .collect(),
        }
    }

    /// Connect somebody whose connection has not changed since the reading began.
    async fn connect_plex(
        pool: &SqlitePool,
        user: UserId,
        to: (&str, &str),
        read: &PlexRead,
        now: i64,
    ) -> Result<usize, ConnectError> {
        let before = of(pool, user, Source::Plex)
            .await
            .unwrap()
            .map(|c| c.account);
        super::connect_plex(pool, user, before.as_deref(), to, read, now).await
    }

    async fn connect_anilist(
        pool: &SqlitePool,
        user: UserId,
        name: &str,
        read: &ListRead,
        now: i64,
    ) -> Result<usize, ConnectError> {
        let before = of(pool, user, Source::Anilist)
            .await
            .unwrap()
            .map(|c| c.account);
        super::connect_anilist(pool, user, before.as_deref(), name, read, now).await
    }

    /// Marks, ratings and episode counts of one person, in short.
    async fn rows(pool: &SqlitePool, user: UserId) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT source || ' ' || imdb_id || ' ' || status FROM watch_state WHERE user_id = ?1
             UNION ALL SELECT 'rating ' || imdb_id || ' ' || rating || ' ' || source
                 FROM user_ratings WHERE user_id = ?1
             UNION ALL SELECT 'show ' || imdb_id || ' ' || played || '/' || episodes
                 FROM plex_shows WHERE user_id = ?1
             ORDER BY 1",
        )
        .bind(user)
        .fetch_all(pool)
        .await
        .unwrap()
    }

    async fn plex(pool: &SqlitePool, user: UserId) -> Connection {
        of(pool, user, Source::Plex).await.unwrap().unwrap()
    }

    async fn anilist(pool: &SqlitePool, user: UserId) -> Connection {
        of(pool, user, Source::Anilist).await.unwrap().unwrap()
    }

    #[tokio::test]
    async fn a_new_database_feeds_account_1_from_the_servers_token() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("test.db");
        let url = format!("sqlite:{}", db.to_string_lossy().replace('\\', "/"));
        let pool = init_pool(&url).await.unwrap();
        let only = Connection {
            user: A,
            source: Source::Plex,
            account: String::new(),
            label: String::new(),
            checked_id: None,
            libraries: None,
            read_at: None,
            error: None,
            failing_since: None,
        };
        assert_eq!(all(&pool).await.unwrap(), [only]);
    }

    #[tokio::test]
    async fn connecting_and_refreshing_store_what_was_read() {
        let (pool, _dir) = two_people().await;
        let read = plays(&[film("tt1"), show("tt2", 1, 5)]);
        let n = connect_plex(&pool, B, ("7", "Bo's"), &read, 100).await;
        assert_eq!(n.unwrap(), 2);
        let c = plex(&pool, B).await;
        assert_eq!((c.account.as_str(), c.label.as_str()), ("7", "Bo's"));
        assert_eq!(
            (c.read_at, c.libraries.as_deref()),
            (Some(100), Some("1,2"))
        );

        let read = PlexRead {
            libraries: "1".into(),
            ..plays(&[film("tt3")])
        };
        let n = refresh_plex(&pool, &c, &read, 200).await.unwrap();
        assert_eq!(n, Some(1));
        let c = plex(&pool, B).await;
        assert_eq!((c.read_at, c.libraries.as_deref()), (Some(200), Some("1")));
        assert_eq!(
            rows(&pool, B).await,
            ["plex tt1 watched", "plex tt3 watched"]
        );

        connect_anilist(&pool, A, "ana", &list(9, &[("tt1", 8)]), 100)
            .await
            .unwrap();
        let c = anilist(&pool, A).await;
        assert_eq!((c.account.as_str(), c.checked_id), ("ana", Some(9)));
        let n = refresh_anilist(&pool, &c, &list(9, &[("tt1", 7), ("tt4", 6)]), 200)
            .await
            .unwrap();
        assert_eq!(n, Some(2));
        assert_eq!(anilist(&pool, A).await.read_at, Some(200));
        assert_eq!(
            rows(&pool, A).await,
            [
                "anilist tt1 watched",
                "anilist tt4 watched",
                "rating tt1 7 anilist",
                "rating tt4 6 anilist"
            ]
        );
    }

    #[tokio::test]
    async fn the_first_read_of_a_name_notes_whose_list_it_is() {
        let (pool, _dir) = two_people().await;
        sqlx::query(
            "INSERT INTO connections (user_id, source, account, label)
             VALUES (1, 'anilist', 'ana', 'ana')",
        )
        .execute(&pool)
        .await
        .unwrap();
        let c = anilist(&pool, A).await;
        refresh_anilist(&pool, &c, &list(9, &[("tt1", 8)]), 100)
            .await
            .unwrap();
        assert_eq!(anilist(&pool, A).await.checked_id, Some(9));
    }

    /// Everything that can happen to a connection while an old read of it is under way.
    #[tokio::test]
    async fn a_read_that_is_out_of_date_stores_nothing() {
        for meanwhile in ["disconnected", "changed", "read again"] {
            let (pool, _dir) = two_people().await;
            let (old_plays, old_list) = (plays(&[film("tt1")]), list(9, &[("tt2", 8)]));
            connect_plex(&pool, B, ("7", "x"), &old_plays, 100)
                .await
                .unwrap();
            connect_anilist(&pool, B, "bo", &old_list, 100)
                .await
                .unwrap();
            let (p, l) = (plex(&pool, B).await, anilist(&pool, B).await);
            let (new_plays, new_list) = (plays(&[film("tt3")]), list(10, &[("tt4", 6)]));
            if meanwhile == "disconnected" {
                assert!(disconnect(&pool, B, Source::Plex).await.unwrap());
                assert!(disconnect(&pool, B, Source::Anilist).await.unwrap());
            } else {
                let changed = meanwhile == "changed";
                // Changed within the same second, so that the time alone does not tell.
                let (id, name, now) = if changed {
                    ("8", "bob", 100)
                } else {
                    ("7", "bo", 150)
                };
                connect_plex(&pool, B, (id, "y"), &new_plays, now)
                    .await
                    .unwrap();
                connect_anilist(&pool, B, name, &new_list, now)
                    .await
                    .unwrap();
            }
            let before = (rows(&pool, B).await, all(&pool).await.unwrap());
            let n = refresh_plex(&pool, &p, &old_plays, 200).await.unwrap();
            assert_eq!(n, None, "{meanwhile}");
            let n = refresh_anilist(&pool, &l, &old_list, 200).await.unwrap();
            assert_eq!(n, None, "{meanwhile}");
            for c in [&p, &l] {
                note_failure(&pool, c, Problem::TooSlow, 200).await.unwrap();
            }
            let after = (rows(&pool, B).await, all(&pool).await.unwrap());
            assert_eq!(after, before, "{meanwhile}");
        }
    }

    /// The same for a read somebody asked for: a later decision wins.
    #[tokio::test]
    async fn a_connect_does_not_overrule_a_later_decision() {
        let (pool, _dir) = two_people().await;
        // Somebody else's connections are not what it is about.
        connect_plex(&pool, A, ("6", "z"), &plays(&[]), 100)
            .await
            .unwrap();
        connect_anilist(&pool, A, "ana", &list(6, &[]), 100)
            .await
            .unwrap();
        let (old_plays, old_list) = (plays(&[film("tt1")]), list(9, &[("tt2", 8)]));
        for (before, meanwhile) in [(Some("7"), None), (Some("7"), Some("8")), (None, Some("8"))] {
            for source in [Source::Plex, Source::Anilist] {
                disconnect(&pool, B, source).await.unwrap();
            }
            if let Some(now) = meanwhile {
                connect_plex(&pool, B, (now, "y"), &plays(&[film("tt3")]), 100)
                    .await
                    .unwrap();
                connect_anilist(&pool, B, now, &list(10, &[("tt4", 6)]), 100)
                    .await
                    .unwrap();
            }
            let state = (rows(&pool, B).await, all(&pool).await.unwrap());
            for to in ["7", "9"] {
                let late = super::connect_plex(&pool, B, before, (to, "x"), &old_plays, 100).await;
                assert!(matches!(late, Err(ConnectError::Changed)), "{late:?}");
                let late = super::connect_anilist(&pool, B, before, to, &old_list, 100).await;
                assert!(matches!(late, Err(ConnectError::Changed)), "{late:?}");
            }
            assert_eq!((rows(&pool, B).await, all(&pool).await.unwrap()), state);
        }
    }

    /// Everything alike but the person or the source.
    #[tokio::test]
    async fn a_read_touches_its_own_connection_only() {
        let (pool, _dir) = two_people().await;
        for (user, id) in [(A, "6"), (B, "7")] {
            connect_plex(&pool, user, (id, "x"), &plays(&[]), 100)
                .await
                .unwrap();
            connect_anilist(&pool, user, "7", &list(9, &[]), 100)
                .await
                .unwrap();
        }
        let (p, l) = (plex(&pool, B).await, anilist(&pool, B).await);
        for (step, c) in [(0, &p), (1, &l), (2, &p), (3, &l)] {
            let others = |links: Vec<Connection>| -> Vec<Connection> {
                let mine = |o: &Connection| (o.user, o.source) == (c.user, c.source);
                links.into_iter().filter(|o| !mine(o)).collect()
            };
            let before = others(all(&pool).await.unwrap());
            match step {
                0 | 1 => note_failure(&pool, c, Problem::TooSlow, 200).await.unwrap(),
                2 => assert_eq!(
                    refresh_plex(&pool, c, &plays(&[]), 200).await.unwrap(),
                    Some(0)
                ),
                _ => assert_eq!(
                    refresh_anilist(&pool, c, &list(9, &[]), 200).await.unwrap(),
                    Some(0)
                ),
            }
            assert_eq!(others(all(&pool).await.unwrap()), before, "step {step}");
        }
    }

    #[tokio::test]
    async fn changing_replaces_what_the_old_source_said_and_only_that() {
        let (pool, _dir) = two_people().await;
        connect_plex(&pool, A, ("6", "z"), &plays(&[]), 100)
            .await
            .unwrap();
        let old = plays(&[film("tt1"), show("tt2", 1, 5)]);
        connect_plex(&pool, B, ("7", "x"), &old, 100).await.unwrap();
        connect_anilist(&pool, B, "bo", &list(9, &[("tt3", 8)]), 100)
            .await
            .unwrap();
        set_manual(&pool, B, "tt1", WatchStatus::Watched)
            .await
            .unwrap();
        set_rating(&pool, B, "tt2", 9).await.unwrap();

        // The same profile again: a film no longer on Plex stays watched.
        connect_plex(&pool, B, ("7", "x"), &plays(&[]), 150)
            .await
            .unwrap();
        assert!(rows(&pool, B).await.contains(&"plex tt1 watched".into()));
        // Another profile: it goes.
        connect_plex(&pool, B, ("8", "y"), &plays(&[film("tt5")]), 200)
            .await
            .unwrap();
        connect_anilist(&pool, B, "bob", &list(10, &[("tt6", 4)]), 200)
            .await
            .unwrap();
        assert_eq!(
            rows(&pool, B).await,
            [
                "anilist tt6 watched",
                "manual tt1 watched",
                "plex tt5 watched",
                "rating tt2 9 user",
                "rating tt6 4 anilist",
            ]
        );
    }

    #[tokio::test]
    async fn nothing_is_removed_while_it_is_not_known_whose_profile_it_is() {
        let (pool, _dir) = two_people().await;
        sqlx::query(
            "INSERT INTO connections (user_id, source, account, label) VALUES (2, 'plex', '', '')",
        )
        .execute(&pool)
        .await
        .unwrap();
        let c = plex(&pool, B).await;
        refresh_plex(&pool, &c, &plays(&[film("tt1")]), 100)
            .await
            .unwrap();
        let before = (rows(&pool, B).await, all(&pool).await.unwrap());
        let refused = connect_plex(&pool, B, ("7", "x"), &plays(&[]), 200).await;
        assert!(matches!(refused, Err(ConnectError::Db(_))), "{refused:?}");
        assert_eq!((rows(&pool, B).await, all(&pool).await.unwrap()), before);
    }

    #[tokio::test]
    async fn disconnecting_removes_that_source_of_that_person() {
        for (source, left) in [
            (
                Source::Plex,
                [
                    "anilist tt3 watched",
                    "manual tt9 watched",
                    "rating tt3 8 anilist",
                    "rating tt9 9 user",
                ]
                .as_slice(),
            ),
            (
                Source::Anilist,
                &[
                    "manual tt9 watched",
                    "plex tt1 watched",
                    "plex tt2 in_progress",
                    "rating tt9 9 user",
                    "show tt2 1/5",
                ],
            ),
        ] {
            let (pool, _dir) = two_people().await;
            for (user, id, name) in [(A, "6", "ana"), (B, "7", "bo")] {
                let read = plays(&[film("tt1"), show("tt2", 1, 5)]);
                connect_plex(&pool, user, (id, "x"), &read, 100)
                    .await
                    .unwrap();
                connect_anilist(&pool, user, name, &list(9, &[("tt3", 8)]), 100)
                    .await
                    .unwrap();
                set_manual(&pool, user, "tt9", WatchStatus::Watched)
                    .await
                    .unwrap();
                set_rating(&pool, user, "tt9", 9).await.unwrap();
            }
            let a = rows(&pool, A).await;
            assert!(disconnect(&pool, B, source).await.unwrap());
            assert_eq!(rows(&pool, B).await, left);
            assert_eq!(rows(&pool, A).await, a);
            assert_eq!(all(&pool).await.unwrap().len(), 3);
            assert!(!disconnect(&pool, B, source).await.unwrap(), "already gone");
        }
    }

    #[tokio::test]
    async fn one_profile_feeds_one_person() {
        let (pool, _dir) = two_people().await;
        connect_plex(&pool, A, ("7", "x"), &plays(&[film("tt1")]), 100)
            .await
            .unwrap();
        connect_plex(&pool, B, ("8", "y"), &plays(&[film("tt2")]), 100)
            .await
            .unwrap();
        let before = (rows(&pool, B).await, all(&pool).await.unwrap());
        let refused = connect_plex(&pool, B, ("7", "x"), &plays(&[film("tt1")]), 200).await;
        assert!(matches!(refused, Err(ConnectError::Taken)), "{refused:?}");
        assert_eq!((rows(&pool, B).await, all(&pool).await.unwrap()), before);

        // A list is public, so two people may follow the same one.
        for user in [A, B] {
            connect_anilist(&pool, user, "both", &list(9, &[]), 100)
                .await
                .unwrap();
        }
        let nobody = UserId(99);
        let refused = connect_plex(&pool, nobody, ("9", "z"), &plays(&[]), 100).await;
        assert!(matches!(refused, Err(ConnectError::NoSuchUser)));
        let refused = connect_anilist(&pool, nobody, "z", &list(9, &[]), 100).await;
        assert!(matches!(refused, Err(ConnectError::NoSuchUser)));
    }

    #[tokio::test]
    async fn what_a_list_has_given_is_told_apart() {
        let (pool, _dir) = two_people().await;
        // What is not from B's list: A's list, and B's other rows.
        connect_anilist(&pool, A, "ana", &list(9, &[("tt1", 8)]), 100)
            .await
            .unwrap();
        set_manual(&pool, B, "tt1", WatchStatus::Watched)
            .await
            .unwrap();
        set_rating(&pool, B, "tt1", 9).await.unwrap();
        assert_eq!(anilist_rows(&pool, B).await.unwrap(), (false, false));
        assert_eq!(anilist_rows(&pool, A).await.unwrap(), (true, true));
        let mut unscored = list(9, &[("tt2", 8)]);
        unscored.ratings.clear();
        connect_anilist(&pool, B, "bo", &unscored, 100)
            .await
            .unwrap();
        assert_eq!(anilist_rows(&pool, B).await.unwrap(), (true, false));
    }

    #[tokio::test]
    async fn a_list_is_stored_whole_or_not_at_all() {
        let (pool, _dir) = two_people().await;
        connect_anilist(&pool, B, "bo", &list(9, &[("tt1", 8)]), 100)
            .await
            .unwrap();
        let before = (rows(&pool, B).await, all(&pool).await.unwrap());
        sqlx::query(
            "CREATE TRIGGER broken BEFORE INSERT ON user_ratings
             BEGIN SELECT RAISE(ABORT, 'no'); END",
        )
        .execute(&pool)
        .await
        .unwrap();
        let new = list(9, &[("tt2", 3)]);
        let c = anilist(&pool, B).await;
        refresh_anilist(&pool, &c, &new, 200).await.unwrap_err();
        connect_anilist(&pool, B, "bob", &new, 200)
            .await
            .unwrap_err();
        assert_eq!((rows(&pool, B).await, all(&pool).await.unwrap()), before);
    }

    #[tokio::test]
    async fn a_failure_is_noted_from_its_first_day_and_cleared_by_a_good_read() {
        let (pool, _dir) = two_people().await;
        connect_plex(&pool, A, ("6", "x"), &plays(&[film("tt1")]), 100)
            .await
            .unwrap();
        connect_plex(&pool, B, ("7", "y"), &plays(&[film("tt1")]), 100)
            .await
            .unwrap();
        let (a, stored) = (plex(&pool, A).await, rows(&pool, B).await);
        for (problem, now) in [(Problem::PlexTv, 200), (Problem::NotShared, 300)] {
            let c = plex(&pool, B).await;
            note_failure(&pool, &c, problem, now).await.unwrap();
        }
        let c = plex(&pool, B).await;
        assert_eq!(c.error.as_deref(), Some("not_shared"));
        assert_eq!((c.read_at, c.failing_since), (Some(100), Some(200)));
        assert_eq!(rows(&pool, B).await, stored);
        assert_eq!(plex(&pool, A).await, a, "only the one that failed");

        refresh_plex(&pool, &c, &plays(&[film("tt1")]), 400)
            .await
            .unwrap();
        let c = plex(&pool, B).await;
        assert_eq!((c.error, c.failing_since), (None, None));
    }
}
