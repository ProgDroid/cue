//! The people who use cue.

use sqlx::SqlitePool;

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

/// Every account, oldest first.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn ids(pool: &SqlitePool) -> anyhow::Result<Vec<UserId>> {
    Ok(sqlx::query_scalar("SELECT id FROM users ORDER BY id")
        .fetch_all(pool)
        .await?)
}
