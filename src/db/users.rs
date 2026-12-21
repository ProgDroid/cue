//! The people who use cue.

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
