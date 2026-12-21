//! The people who use cue, and the devices they are signed in on.

use sqlx::{Sqlite, SqlitePool, Transaction};

use crate::auth::{name_key, SESSION_SECS};

/// A session's last visit is written down at most this often.
const TOUCH_SECS: i64 = 86_400;

/// Whose data a row is. Every function that reads or writes personal data takes one, so
/// forgetting it does not compile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, sqlx::Type)]
#[sqlx(transparent)]
pub struct UserId(pub i64);

impl UserId {
    /// The first account. It always exists, owned everything before there were accounts,
    /// and is the one the server's own Plex token and `AniList` name feed.
    pub const OWNER: Self = Self(1);
}

/// One account, without its password. `name` is empty until the first account is claimed.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Account {
    pub id: UserId,
    pub name: String,
    pub is_admin: bool,
    /// Somebody else chose the password, so its owner has to replace it first.
    pub must_change: bool,
}

/// Why an account could not be changed.
#[derive(Debug, thiserror::Error)]
pub enum AccountError {
    #[error("that name is taken")]
    NameTaken,
    #[error("there has to be an admin")]
    LastAdmin,
    #[error("this account receives the server's Plex and AniList data")]
    FeedsAccount,
    #[error("there is no such account")]
    NotFound,
    #[error("the first account already exists")]
    AlreadySetUp,
    #[error(transparent)]
    Db(anyhow::Error),
}

impl From<sqlx::Error> for AccountError {
    fn from(e: sqlx::Error) -> Self {
        // `name_key` is the only unique column an account write can collide on.
        if e.as_database_error()
            .is_some_and(sqlx::error::DatabaseError::is_unique_violation)
        {
            Self::NameTaken
        } else {
            Self::Db(e.into())
        }
    }
}

/// Every account id, oldest first.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn ids(pool: &SqlitePool) -> anyhow::Result<Vec<UserId>> {
    Ok(sqlx::query_scalar("SELECT id FROM users ORDER BY id")
        .fetch_all(pool)
        .await?)
}

/// Every account, oldest first.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn list(pool: &SqlitePool) -> anyhow::Result<Vec<Account>> {
    Ok(sqlx::query_as(
        "SELECT id, COALESCE(name, '') AS name, is_admin, must_change FROM users ORDER BY id",
    )
    .fetch_all(pool)
    .await?)
}

/// Whether nobody has made the first account yet.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn needs_setup(pool: &SqlitePool) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM users WHERE id = ? AND password_hash IS NULL)",
    )
    .bind(UserId::OWNER)
    .fetch_one(pool)
    .await?)
}

/// Make the first account, which gets everything stored so far. One statement, so of two
/// people doing it at once only one succeeds.
///
/// # Errors
/// `AlreadySetUp` if somebody was first, or an error if the query fails.
pub async fn claim_first(
    pool: &SqlitePool,
    name: &str,
    hash: &str,
) -> Result<UserId, AccountError> {
    let done = sqlx::query(
        "UPDATE users SET name = ?, name_key = ?, password_hash = ?, is_admin = 1, must_change = 0
         WHERE id = ? AND password_hash IS NULL",
    )
    .bind(name)
    .bind(name_key(name))
    .bind(hash)
    .bind(UserId::OWNER)
    .execute(pool)
    .await?;
    if done.rows_affected() == 0 {
        return Err(AccountError::AlreadySetUp);
    }
    Ok(UserId::OWNER)
}

/// Add a person, whose first password somebody else chose.
///
/// # Errors
/// `NameTaken`, or an error if the query fails.
pub async fn create(pool: &SqlitePool, name: &str, hash: &str) -> Result<UserId, AccountError> {
    Ok(sqlx::query_scalar(
        "INSERT INTO users (name, name_key, password_hash, is_admin, must_change)
         VALUES (?, ?, ?, 0, 1) RETURNING id",
    )
    .bind(name)
    .bind(name_key(name))
    .bind(hash)
    .fetch_one(pool)
    .await?)
}

/// The account and password hash behind a name.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn credentials(
    pool: &SqlitePool,
    name: &str,
) -> anyhow::Result<Option<(UserId, String)>> {
    Ok(sqlx::query_as(
        "SELECT id, password_hash FROM users WHERE name_key = ? AND password_hash IS NOT NULL",
    )
    .bind(name_key(name))
    .fetch_optional(pool)
    .await?)
}

async fn end_sessions_except(
    tx: &mut Transaction<'_, Sqlite>,
    id: UserId,
    keep: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM sessions WHERE user_id = ? AND token_hash IS NOT ?")
        .bind(id)
        .bind(keep)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Give somebody else a password they have to replace, and sign them out everywhere.
///
/// # Errors
/// `NotFound`, or an error if a query fails (nothing changes then).
pub async fn reset_password(pool: &SqlitePool, id: UserId, hash: &str) -> Result<(), AccountError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let done = sqlx::query("UPDATE users SET password_hash = ?, must_change = 1 WHERE id = ?")
        .bind(hash)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    if done.rows_affected() == 0 {
        return Err(AccountError::NotFound);
    }
    end_sessions_except(&mut tx, id, None).await?;
    tx.commit().await?;
    Ok(())
}

/// Change one's own password, which was checked against `old_hash`. The other devices are
/// signed out. If the password was reset in the meantime the reset stands, and the
/// answer is no.
///
/// # Errors
/// Returns an error if a query fails (nothing changes then).
pub async fn replace_password(
    pool: &SqlitePool,
    id: UserId,
    old_hash: &str,
    new_hash: &str,
    keep: &str,
) -> anyhow::Result<bool> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let done = sqlx::query(
        "UPDATE users SET password_hash = ?, must_change = 0 WHERE id = ? AND password_hash = ?",
    )
    .bind(new_hash)
    .bind(id)
    .bind(old_hash)
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    end_sessions_except(&mut tx, id, Some(keep)).await?;
    tx.commit().await?;
    Ok(true)
}

/// Give an account a new name and password, make it an admin, and sign it out everywhere.
/// For the `reset-account` command; an account nobody has claimed becomes claimed.
///
/// # Errors
/// `NotFound`, `NameTaken`, or an error if a query fails (nothing changes then).
pub async fn take_over(
    pool: &SqlitePool,
    id: UserId,
    name: &str,
    hash: &str,
) -> Result<(), AccountError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let done = sqlx::query(
        "UPDATE users SET name = ?, name_key = ?, password_hash = ?, is_admin = 1, must_change = 1
         WHERE id = ?",
    )
    .bind(name)
    .bind(name_key(name))
    .bind(hash)
    .bind(id)
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
        return Err(AccountError::NotFound);
    }
    end_sessions_except(&mut tx, id, None).await?;
    tx.commit().await?;
    Ok(())
}

/// Fails unless `id` exists and an admin remains without it.
async fn admin_remains_without(
    tx: &mut Transaction<'_, Sqlite>,
    id: UserId,
) -> Result<(), AccountError> {
    let (exists, others): (bool, bool) = sqlx::query_as(
        "SELECT EXISTS(SELECT 1 FROM users WHERE id = ?1),
                EXISTS(SELECT 1 FROM users WHERE id <> ?1 AND is_admin = 1)",
    )
    .bind(id)
    .fetch_one(&mut **tx)
    .await?;
    match (exists, others) {
        (false, _) => Err(AccountError::NotFound),
        (_, false) => Err(AccountError::LastAdmin),
        _ => Ok(()),
    }
}

/// Make somebody an admin, or not.
///
/// # Errors
/// `NotFound`, `LastAdmin`, or an error if a query fails.
pub async fn set_admin(pool: &SqlitePool, id: UserId, admin: bool) -> Result<(), AccountError> {
    // Take the write lock first, so two admins cannot demote each other at once.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    if !admin {
        admin_remains_without(&mut tx, id).await?;
    }
    let done = sqlx::query("UPDATE users SET is_admin = ? WHERE id = ?")
        .bind(admin)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    if done.rows_affected() == 0 {
        return Err(AccountError::NotFound);
    }
    tx.commit().await?;
    Ok(())
}

/// Remove a person with everything they own: ratings, marks, plays and sessions.
///
/// The first account stays, because the server's Plex token and `AniList` name feed it
/// and its id is never given to anyone else: without it both would stop, unnoticed.
///
/// # Errors
/// `FeedsAccount`, `NotFound`, `LastAdmin`, or an error if a query fails.
pub async fn remove(pool: &SqlitePool, id: UserId) -> Result<(), AccountError> {
    if id == UserId::OWNER {
        return Err(AccountError::FeedsAccount);
    }
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    admin_remains_without(&mut tx, id).await?;
    sqlx::query("DELETE FROM users WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Sign a device in.
///
/// `password_hash` is the one the password was checked against: if it has changed since,
/// or the person is gone, nobody is signed in and the answer is no.
///
/// # Errors
/// Returns an error if a query fails.
pub async fn start_session(
    pool: &SqlitePool,
    id: UserId,
    password_hash: &str,
    token_hash: &str,
    now: i64,
) -> anyhow::Result<bool> {
    sqlx::query("DELETE FROM sessions WHERE last_used < ?")
        .bind(now - SESSION_SECS)
        .execute(pool)
        .await?;
    let done = sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, last_used)
         SELECT ?, id, ? FROM users WHERE id = ? AND password_hash = ?",
    )
    .bind(token_hash)
    .bind(now)
    .bind(id)
    .bind(password_hash)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Who a token belongs to, and whether this visit was written down (so the cookie should
/// be renewed too). A session unused for 90 days is over.
///
/// # Errors
/// Returns an error if a query fails.
pub async fn find_session(
    pool: &SqlitePool,
    token_hash: &str,
    now: i64,
) -> anyhow::Result<Option<(Account, bool)>> {
    #[derive(sqlx::FromRow)]
    struct Found {
        last_used: i64,
        #[sqlx(flatten)]
        account: Account,
    }
    let found: Option<Found> = sqlx::query_as(
        "SELECT s.last_used, u.id, COALESCE(u.name, '') AS name, u.is_admin, u.must_change
         FROM sessions s JOIN users u ON u.id = s.user_id WHERE s.token_hash = ?",
    )
    .bind(token_hash)
    .fetch_optional(pool)
    .await?;
    let Some(Found { last_used, account }) = found else {
        return Ok(None);
    };
    let idle = now - last_used;
    if idle > SESSION_SECS {
        if let Err(e) = end_session(pool, token_hash).await {
            tracing::warn!("clearing an expired session failed: {e:#}");
        }
        return Ok(None);
    }
    let mut touched = idle >= TOUCH_SECS;
    if touched {
        let written = sqlx::query("UPDATE sessions SET last_used = ? WHERE token_hash = ?")
            .bind(now)
            .bind(token_hash)
            .execute(pool)
            .await;
        // A sync may be holding the database. The next visit writes it instead.
        if let Err(e) = written {
            tracing::warn!("noting a visit failed: {e:#}");
            touched = false;
        }
    }
    Ok(Some((account, touched)))
}

/// Sign one device out.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn end_session(pool: &SqlitePool, token_hash: &str) -> anyhow::Result<()> {
    sqlx::query("DELETE FROM sessions WHERE token_hash = ?")
        .bind(token_hash)
        .execute(pool)
        .await?;
    Ok(())
}

/// Sign a person out on every device.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn end_all_sessions(pool: &SqlitePool, id: UserId) -> anyhow::Result<()> {
    sqlx::query("DELETE FROM sessions WHERE user_id = ?")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_pool;

    const DAY: i64 = 86_400;
    const NOW: i64 = 1_800_000_000;

    async fn fresh_pool() -> (SqlitePool, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("test.db");
        let url = format!("sqlite:{}", db.to_string_lossy().replace('\\', "/"));
        (init_pool(&url).await.unwrap(), dir)
    }

    /// Ana, the first account, and Bo.
    async fn ana_and_bo() -> (SqlitePool, tempfile::TempDir, UserId, UserId) {
        let (pool, dir) = fresh_pool().await;
        let ana = claim_first(&pool, "Ana", "h1").await.unwrap();
        let bo = create(&pool, "Bo", "h2").await.unwrap();
        (pool, dir, ana, bo)
    }

    async fn signed_in(pool: &SqlitePool, token: &str) -> Option<String> {
        find_session(pool, token, NOW)
            .await
            .unwrap()
            .map(|(a, _)| a.name)
    }

    #[tokio::test]
    async fn the_first_account_is_claimed_once_even_by_two_at_the_same_time() {
        let (pool, _dir) = fresh_pool().await;
        assert!(needs_setup(&pool).await.unwrap());
        let (a, b) = tokio::join!(
            claim_first(&pool, "Ana", "h1"),
            claim_first(&pool, "Bo", "h2")
        );
        assert!(a.is_ok() != b.is_ok(), "{a:?} {b:?}");
        let loser = a.and(b).unwrap_err();
        assert!(matches!(loser, AccountError::AlreadySetUp), "{loser:?}");
        assert!(!needs_setup(&pool).await.unwrap());
        let everyone = list(&pool).await.unwrap();
        assert_eq!(everyone.len(), 1);
        assert!(everyone[0].is_admin && !everyone[0].must_change);
    }

    #[tokio::test]
    async fn names_clash_whatever_the_case() {
        let (pool, _dir, ..) = ana_and_bo().await;
        create(&pool, "Ána", "h").await.unwrap();
        for name in ["ana", "ANA", "ÁNA", "ána", "bO"] {
            let err = create(&pool, name, "h").await.unwrap_err();
            assert!(matches!(err, AccountError::NameTaken), "{name}: {err:?}");
        }
        assert_eq!(
            credentials(&pool, " aNa").await.unwrap(),
            Some((UserId::OWNER, "h1".into()))
        );
        assert_eq!(credentials(&pool, "Eve").await.unwrap(), None);
    }

    #[tokio::test]
    async fn an_unclaimed_account_has_no_credentials() {
        let (pool, _dir) = fresh_pool().await;
        assert_eq!(credentials(&pool, "").await.unwrap(), None);
    }

    #[tokio::test]
    async fn a_session_lasts_90_days_from_the_last_visit() {
        let (pool, _dir, ana, _) = ana_and_bo().await;
        let find = |now| find_session(&pool, "t", now);
        assert!(start_session(&pool, ana, "h1", "t", NOW).await.unwrap());
        let (account, touched) = find(NOW + DAY - 1).await.unwrap().unwrap();
        assert_eq!((account.id, touched), (ana, false));
        // The visit on day 89 counts; the one before it was too soon to write down.
        assert!(find(NOW + 89 * DAY).await.unwrap().unwrap().1);
        assert!(!find(NOW + 89 * DAY + 5).await.unwrap().unwrap().1);
        let last = NOW + (89 + 89) * DAY;
        assert!(find(last).await.unwrap().is_some());
        assert!(find(last + 91 * DAY).await.unwrap().is_none());
        // It is gone, not only refused.
        assert!(find(last).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn signing_in_clears_out_the_expired_sessions() {
        let (pool, _dir, ana, bo) = ana_and_bo().await;
        for (id, hash, token, at) in [
            (bo, "h2", "old", NOW - 91 * DAY),
            (bo, "h2", "recent", NOW - 89 * DAY),
            (ana, "h1", "new", NOW),
        ] {
            start_session(&pool, id, hash, token, at).await.unwrap();
        }
        let left: Vec<String> =
            sqlx::query_scalar("SELECT token_hash FROM sessions ORDER BY token_hash")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(left, ["new", "recent"]);
    }

    #[tokio::test]
    async fn a_password_changed_while_it_was_being_checked_signs_nobody_in() {
        let (pool, _dir, _, bo) = ana_and_bo().await;
        reset_password(&pool, bo, "h3").await.unwrap();
        for id in [bo, UserId(99)] {
            assert!(!start_session(&pool, id, "h2", "t", NOW).await.unwrap());
        }
        assert_eq!(signed_in(&pool, "t").await, None);
    }

    #[tokio::test]
    async fn a_password_change_ends_the_other_sessions_of_that_person_only() {
        let (pool, _dir, ana, bo) = ana_and_bo().await;
        for (id, hash, token) in [(ana, "h1", "a1"), (ana, "h1", "a2"), (bo, "h2", "b1")] {
            assert!(start_session(&pool, id, hash, token, NOW).await.unwrap());
        }
        assert!(replace_password(&pool, ana, "h1", "h9", "a1")
            .await
            .unwrap());
        assert_eq!(signed_in(&pool, "a1").await.as_deref(), Some("Ana"));
        assert_eq!(signed_in(&pool, "a2").await, None);
        assert_eq!(signed_in(&pool, "b1").await.as_deref(), Some("Bo"));

        // A reset by an admin keeps none, and asks for a new password.
        reset_password(&pool, ana, "h8").await.unwrap();
        assert_eq!(signed_in(&pool, "a1").await, None);
        assert!(list(&pool).await.unwrap()[0].must_change);
        let err = reset_password(&pool, UserId(99), "h").await;
        assert!(matches!(err, Err(AccountError::NotFound)));

        start_session(&pool, ana, "h8", "a3", NOW).await.unwrap();
        end_all_sessions(&pool, bo).await.unwrap();
        assert_eq!(signed_in(&pool, "b1").await, None);
        assert_eq!(signed_in(&pool, "a3").await.as_deref(), Some("Ana"));
    }

    #[tokio::test]
    async fn a_reset_is_not_undone_by_a_change_that_was_under_way() {
        let (pool, _dir, _, bo) = ana_and_bo().await;
        start_session(&pool, bo, "h2", "b1", NOW).await.unwrap();
        // The change checked "h2"; the reset lands before it writes.
        reset_password(&pool, bo, "reset").await.unwrap();
        assert!(!replace_password(&pool, bo, "h2", "mine", "b1")
            .await
            .unwrap());
        let (_, hash) = credentials(&pool, "Bo").await.unwrap().unwrap();
        assert_eq!(hash, "reset");
        assert!(list(&pool).await.unwrap()[1].must_change);
        assert!(replace_password(&pool, bo, "reset", "mine", "b1")
            .await
            .unwrap());
        assert!(!list(&pool).await.unwrap()[1].must_change);
    }

    #[tokio::test]
    async fn a_visit_counts_even_when_it_cannot_be_written_down() {
        let (pool, _dir, ana, _) = ana_and_bo().await;
        start_session(&pool, ana, "h1", "t", NOW).await.unwrap();
        // Stands in for a sync that holds the database for longer than the wait.
        for write in ["UPDATE", "DELETE"] {
            let sql = format!(
                "CREATE TRIGGER no_{write} BEFORE {write} ON sessions
                 BEGIN SELECT RAISE(ABORT, 'busy'); END"
            );
            sqlx::query(sqlx::AssertSqlSafe(sql))
                .execute(&pool)
                .await
                .unwrap();
        }
        let (account, touched) = find_session(&pool, "t", NOW + 2 * DAY)
            .await
            .unwrap()
            .unwrap();
        assert_eq!((account.id, touched), (ana, false));
        let expired = find_session(&pool, "t", NOW + 91 * DAY).await.unwrap();
        assert_eq!(expired, None);
    }

    #[tokio::test]
    async fn removing_a_person_removes_what_is_theirs_and_nothing_else() {
        let (pool, _dir, ana, bo) = ana_and_bo().await;
        for (id, hash, token) in [(ana, "h1", "a1"), (bo, "h2", "b1")] {
            start_session(&pool, id, hash, token, NOW).await.unwrap();
            for sql in [
                "INSERT INTO user_ratings (user_id, imdb_id, rating) VALUES (?, 'tt1', 5)",
                "INSERT INTO watch_state (user_id, imdb_id, source, status, at)
                 VALUES (?, 'tt1', 'plex', 'watched', 1)",
                "INSERT INTO plex_shows (user_id, imdb_id, episodes, played)
                 VALUES (?, 'tt1', 1, 1)",
                "INSERT INTO connections (user_id, source, account, label)
                 VALUES (?, 'anilist', 'x', 'x')",
            ] {
                sqlx::query(sql).bind(id).execute(&pool).await.unwrap();
            }
        }
        remove(&pool, bo).await.unwrap();
        for table in [
            "sessions",
            "user_ratings",
            "watch_state",
            "plex_shows",
            "connections",
        ] {
            let sql = sqlx::AssertSqlSafe(format!("SELECT DISTINCT user_id FROM {table}"));
            let owners: Vec<UserId> = sqlx::query_scalar(sql).fetch_all(&pool).await.unwrap();
            assert_eq!(owners, [ana], "{table}");
        }
        // The next person must not inherit anything through a reused id.
        assert!(create(&pool, "Cy", "h3").await.unwrap() > bo);
        let gone = remove(&pool, bo).await;
        assert!(matches!(gone, Err(AccountError::NotFound)), "{gone:?}");
    }

    #[tokio::test]
    async fn an_admin_and_the_account_the_server_feeds_always_remain() {
        let (pool, _dir, ana, bo) = ana_and_bo().await;
        let demoted = set_admin(&pool, ana, false).await;
        assert!(matches!(demoted, Err(AccountError::LastAdmin)));
        set_admin(&pool, bo, true).await.unwrap();
        set_admin(&pool, ana, false).await.unwrap();
        let removed = remove(&pool, ana).await;
        assert!(
            matches!(removed, Err(AccountError::FeedsAccount)),
            "{removed:?}"
        );
        let removed = remove(&pool, bo).await;
        assert!(
            matches!(removed, Err(AccountError::LastAdmin)),
            "{removed:?}"
        );
        for admin in [true, false] {
            let missing = set_admin(&pool, UserId(99), admin).await;
            assert!(matches!(missing, Err(AccountError::NotFound)));
        }
    }

    #[tokio::test]
    async fn two_admins_cannot_demote_each_other_at_once() {
        for _ in 0..10 {
            let (pool, _dir, ana, bo) = ana_and_bo().await;
            set_admin(&pool, bo, true).await.unwrap();
            let (a, b) = tokio::join!(set_admin(&pool, ana, false), set_admin(&pool, bo, false));
            assert!(a.is_ok() != b.is_ok(), "{a:?} {b:?}");
            let everyone = list(&pool).await.unwrap();
            assert_eq!(everyone.iter().filter(|a| a.is_admin).count(), 1);
        }
    }
}
