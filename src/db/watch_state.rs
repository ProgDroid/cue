//! What each person has seen.
//!
//! One row per title and source, resolved into a status and a "new episodes" flag when
//! read. The catalogue, the detail view and For you all read it through [`load`], so
//! they cannot disagree.

use std::collections::HashMap;

use sqlx::{SqliteConnection, SqlitePool};

use crate::db::users::UserId;
use crate::models::WatchStatus;
use crate::sync::WatchRecord;

/// A title rated this or lower never comes back for new episodes.
pub const DISLIKED_MAX: i64 = 4;
/// The streaming service may notice an episode late, so one that turns up this soon
/// after the user last touched the show is taken as already seen.
const STREAMING_GRACE_SECS: i64 = 2 * 86_400;

/// What one source says about a title. Only `AniList` says `Dropped`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Unseen,
    InProgress,
    Watched,
    Dropped,
}

impl Mark {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Unseen => "unseen",
            Self::InProgress => "in_progress",
            Self::Watched => "watched",
            Self::Dropped => "dropped",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "unseen" => Some(Self::Unseen),
            "in_progress" => Some(Self::InProgress),
            "watched" => Some(Self::Watched),
            "dropped" => Some(Self::Dropped),
            _ => None,
        }
    }
}

impl From<WatchStatus> for Mark {
    fn from(s: WatchStatus) -> Self {
        match s {
            WatchStatus::Unseen => Self::Unseen,
            WatchStatus::InProgress => Self::InProgress,
            WatchStatus::Watched => Self::Watched,
        }
    }
}

/// A title's status as shown to the user.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WatchState {
    pub status: WatchStatus,
    /// Watched, and an episode has arrived since.
    pub new_episodes: bool,
}

impl WatchState {
    /// There is something left to watch.
    #[must_use]
    pub fn to_watch(self) -> bool {
        self.status != WatchStatus::Watched || self.new_episodes
    }
}

/// Everything known about one title. Times are unix seconds.
#[derive(Debug, Clone, Copy, Default)]
struct Evidence {
    manual: Option<(Mark, i64)>,
    plex: Option<(Mark, i64)>,
    anilist: Option<(Mark, i64)>,
    rating: Option<(i64, i64)>,
    streaming_at: Option<i64>,
    plex_at: Option<i64>,
}

impl Evidence {
    /// The rules, as in the design doc: the newest mark decides, then a rating.
    fn resolve(&self) -> WatchState {
        let rated_at = self.rating.map(|(_, at)| at);
        // `max_by_key` keeps the last of equals, so a tie goes to the choice in cue.
        let newest = [self.anilist, self.plex, self.manual]
            .into_iter()
            .flatten()
            .max_by_key(|(_, at)| *at);
        let status = match newest {
            Some((Mark::InProgress, _)) => WatchStatus::InProgress,
            Some((Mark::Watched | Mark::Dropped, _)) => WatchStatus::Watched,
            // A rating says it was seen, unless "Not seen" was chosen after it.
            Some((Mark::Unseen, at)) if rated_at.is_some_and(|r| r > at) => WatchStatus::Watched,
            None if rated_at.is_some() => WatchStatus::Watched,
            Some((Mark::Unseen, _)) | None => WatchStatus::Unseen,
        };

        let disliked = self.rating.is_some_and(|(r, _)| r <= DISLIKED_MAX);
        let dropped = matches!(self.anilist, Some((Mark::Dropped, _)));
        let seen_at = newest.map(|(_, at)| at).max(rated_at).unwrap_or(0);
        let arrived = self.plex_at.is_some_and(|at| at > seen_at)
            || self
                .streaming_at
                .is_some_and(|at| at > seen_at + STREAMING_GRACE_SECS);
        WatchState {
            status,
            new_episodes: status == WatchStatus::Watched && arrived && !disliked && !dropped,
        }
    }
}

/// The state for `user` of every title anything is known about, or of `key` alone. A
/// title that is missing is Not seen.
///
/// # Errors
/// Returns an error if a query fails.
pub async fn load(
    pool: &SqlitePool,
    user: UserId,
    key: Option<&str>,
) -> anyhow::Result<HashMap<String, WatchState>> {
    let mut all: HashMap<String, Evidence> = HashMap::new();

    let marks: Vec<(String, String, String, i64)> = sqlx::query_as(
        "SELECT imdb_id, source, status, at FROM watch_state
         WHERE user_id = ?1 AND (?2 IS NULL OR imdb_id = ?2)",
    )
    .bind(user)
    .bind(key)
    .fetch_all(pool)
    .await?;
    for (id, source, status, at) in marks {
        let Some(mark) = Mark::parse(&status) else {
            continue;
        };
        let e = all.entry(id).or_default();
        match source.as_str() {
            "manual" => e.manual = Some((mark, at)),
            "plex" => e.plex = Some((mark, at)),
            _ => e.anilist = Some((mark, at)),
        }
    }

    // An import's `rated_at` is whatever the file said; an unreadable one counts as old.
    let ratings: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT imdb_id, rating, COALESCE(CAST(strftime('%s', rated_at) AS INTEGER), 0)
         FROM user_ratings WHERE user_id = ?1 AND (?2 IS NULL OR imdb_id = ?2)",
    )
    .bind(user)
    .bind(key)
    .fetch_all(pool)
    .await?;
    for (id, rating, at) in ratings {
        all.entry(id).or_default().rating = Some((rating, at));
    }

    // Without a mark or a rating the title is Not seen, whatever has arrived, so neither
    // kind of arrival adds a title.
    let streaming: Vec<(String, i64)> = sqlx::query_as(
        "SELECT imdb_id, streaming_at FROM show_episodes WHERE ?1 IS NULL OR imdb_id = ?1",
    )
    .bind(key)
    .fetch_all(pool)
    .await?;
    for (id, at) in streaming {
        if let Some(e) = all.get_mut(&id) {
            e.streaming_at = Some(at);
        }
    }
    let plex: Vec<(String, i64)> = sqlx::query_as(
        "SELECT imdb_id, arrived_at FROM plex_shows
         WHERE user_id = ?1 AND (?2 IS NULL OR imdb_id = ?2) AND arrived_at IS NOT NULL",
    )
    .bind(user)
    .bind(key)
    .fetch_all(pool)
    .await?;
    for (id, at) in plex {
        if let Some(e) = all.get_mut(&id) {
            e.plex_at = Some(at);
        }
    }

    Ok(all.into_iter().map(|(id, e)| (id, e.resolve())).collect())
}

/// Record `user`'s own choice, as of now.
///
/// # Errors
/// Returns an error if the query fails.
pub async fn set_manual(
    pool: &SqlitePool,
    user: UserId,
    key: &str,
    status: WatchStatus,
) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO watch_state (user_id, imdb_id, source, status, at)
         VALUES (?, ?, 'manual', ?, CAST(strftime('%s', 'now') AS INTEGER))
         ON CONFLICT(user_id, imdb_id, source)
             DO UPDATE SET status = excluded.status, at = excluded.at",
    )
    .bind(user)
    .bind(key)
    .bind(Mark::from(status).as_str())
    .execute(pool)
    .await?;
    Ok(())
}

/// What the last sync stored about a Plex show.
#[derive(sqlx::FromRow)]
struct Before {
    imdb_id: String,
    arrived_at: Option<i64>,
    episodes: i64,
    played: i64,
    /// When it was last played, if it was Watched.
    watched_at: Option<i64>,
}

/// Replace what Plex says about `user` with a fresh scan, noting the shows that gained
/// an episode.
///
/// Returns how many titles have been played. A title that was Watched and is gone from
/// Plex stays Watched: deleting it does not unsee it.
///
/// # Errors
/// Returns an error if any query fails (nothing is replaced then).
#[cfg(test)]
pub async fn replace_plex(
    pool: &SqlitePool,
    user: UserId,
    records: &[WatchRecord],
    now: i64,
) -> anyhow::Result<usize> {
    // Take the write lock first: a transaction that reads and then writes fails at once,
    // without waiting, if anything else wrote in between.
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let played = replace_plex_in(&mut tx, user, records, now).await?;
    tx.commit().await?;
    Ok(played)
}

/// The same inside a transaction, which has to have the write lock already.
///
/// # Errors
/// Returns an error if any query fails.
pub(super) async fn replace_plex_in(
    tx: &mut SqliteConnection,
    user: UserId,
    records: &[WatchRecord],
    now: i64,
) -> anyhow::Result<usize> {
    // A title can sit in two libraries: keep the copy that was played the most.
    let mut best: HashMap<&str, &WatchRecord> = HashMap::new();
    for r in records {
        let slot = best.entry(r.key.as_str()).or_insert(r);
        if r.rank() > slot.rank() {
            *slot = r;
        }
    }

    let before: HashMap<String, Before> = sqlx::query_as::<_, Before>(
        "SELECT p.imdb_id, p.arrived_at, p.episodes, p.played, w.at AS watched_at
         FROM plex_shows p
         LEFT JOIN watch_state w
           ON w.user_id = p.user_id AND w.imdb_id = p.imdb_id
              AND w.source = 'plex' AND w.status = 'watched'
         WHERE p.user_id = ?",
    )
    .bind(user)
    .fetch_all(&mut *tx)
    .await?
    .into_iter()
    .map(|b| (b.imdb_id.clone(), b))
    .collect();

    sqlx::query(
        "DELETE FROM watch_state WHERE user_id = ? AND source = 'plex' AND status <> 'watched'",
    )
    .bind(user)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM plex_shows WHERE user_id = ?")
        .bind(user)
        .execute(&mut *tx)
        .await?;
    let mut played = 0;
    for (key, r) in best {
        let prev = before.get(key);
        sqlx::query(
            "DELETE FROM watch_state WHERE user_id = ? AND source = 'plex' AND imdb_id = ?",
        )
        .bind(user)
        .bind(key)
        .execute(&mut *tx)
        .await?;
        if let Some(mark) = plex_mark(r, prev) {
            played += 1;
            sqlx::query(
                "INSERT INTO watch_state (user_id, imdb_id, source, status, at)
                 VALUES (?, ?, 'plex', ?, ?)",
            )
            .bind(user)
            .bind(key)
            .bind(mark.as_str())
            .bind(r.played_at)
            .execute(&mut *tx)
            .await?;
        }
        let Some(total) = r.episodes else {
            continue;
        };
        // More episodes, and more of them unplayed: one that was played before this sync
        // is not new, even when others (specials, say) were never played.
        let grew =
            prev.is_some_and(|p| total > p.episodes && total - r.played > p.episodes - p.played);
        let arrived_at = if r.played >= total {
            None
        } else if grew {
            Some(now)
        } else {
            prev.and_then(|p| p.arrived_at)
        };
        sqlx::query(
            "INSERT INTO plex_shows (user_id, imdb_id, arrived_at, episodes, played)
             VALUES (?, ?, ?, ?, ?)",
        )
        .bind(user)
        .bind(key)
        .bind(arrived_at)
        .bind(total)
        .bind(r.played)
        .execute(&mut *tx)
        .await?;
    }
    Ok(played)
}

/// `None` for a title Plex has never played: that says nothing about the user.
fn plex_mark(r: &WatchRecord, prev: Option<&Before>) -> Option<Mark> {
    if r.played == 0 {
        return None;
    }
    if r.finished() {
        return Some(Mark::Watched);
    }
    // Fully played before, and only gained episodes since: still Watched.
    let untouched = prev
        .is_some_and(|p| p.watched_at.is_some_and(|at| r.played_at <= at) && r.played >= p.played);
    Some(if untouched {
        Mark::Watched
    } else {
        Mark::InProgress
    })
}

/// Replace what `user`'s `AniList` list says.
///
/// # Errors
/// Returns an error if any query fails (nothing is replaced then).
#[cfg(test)]
pub async fn replace_anilist(
    pool: &SqlitePool,
    user: UserId,
    rows: &[(String, Mark, i64)],
) -> anyhow::Result<()> {
    let mut tx = pool.begin().await?;
    replace_anilist_in(&mut tx, user, rows).await?;
    tx.commit().await?;
    Ok(())
}

/// The same inside a transaction.
///
/// # Errors
/// Returns an error if any query fails.
pub(super) async fn replace_anilist_in(
    tx: &mut SqliteConnection,
    user: UserId,
    rows: &[(String, Mark, i64)],
) -> anyhow::Result<()> {
    sqlx::query("DELETE FROM watch_state WHERE user_id = ? AND source = 'anilist'")
        .bind(user)
        .execute(&mut *tx)
        .await?;
    for (key, mark, at) in rows {
        sqlx::query(
            "INSERT INTO watch_state (user_id, imdb_id, source, status, at)
             VALUES (?, ?, 'anilist', ?, ?)",
        )
        .bind(user)
        .bind(key)
        .bind(mark.as_str())
        .bind(at)
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}

/// Note `(imdb_id, unix time)` episode arrivals on the streaming services, keeping the
/// latest per show. What a service carries is the same for everybody.
///
/// # Errors
/// Returns an error if any query fails.
pub async fn record_streaming(pool: &SqlitePool, arrivals: &[(String, i64)]) -> anyhow::Result<()> {
    let mut tx = pool.begin().await?;
    for (key, at) in arrivals {
        sqlx::query(
            "INSERT INTO show_episodes (imdb_id, streaming_at) VALUES (?, ?)
             ON CONFLICT(imdb_id) DO UPDATE SET
                 streaming_at = MAX(streaming_at, excluded.streaming_at)",
        )
        .bind(key)
        .bind(at)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod rule_tests {
    use super::{Evidence, Mark, WatchState};
    use crate::models::WatchStatus;
    use crate::models::WatchStatus::{InProgress, Unseen, Watched};

    const DAY: i64 = 86_400;

    fn status(e: Evidence) -> WatchStatus {
        e.resolve().status
    }

    #[test]
    fn nothing_known_is_not_seen_and_a_rating_is_watched() {
        assert_eq!(status(Evidence::default()), Unseen);
        let rated = Evidence {
            rating: Some((8, 100)),
            ..Default::default()
        };
        assert_eq!(status(rated), Watched);
    }

    #[test]
    fn the_newest_mark_decides_and_ties_go_to_the_choice_in_cue() {
        let with = |manual, plex, anilist| Evidence {
            manual,
            plex,
            anilist,
            ..Default::default()
        };
        for (e, want) in [
            // Plex played after the choice, and before it.
            (
                with(
                    Some((Mark::Watched, 10)),
                    Some((Mark::InProgress, 11)),
                    None,
                ),
                InProgress,
            ),
            (
                with(Some((Mark::Watched, 10)), Some((Mark::InProgress, 9)), None),
                Watched,
            ),
            (
                with(
                    Some((Mark::Watched, 10)),
                    Some((Mark::InProgress, 10)),
                    None,
                ),
                Watched,
            ),
            // AniList changed after the choice, both ways, and before it.
            (
                with(
                    Some((Mark::Watched, 10)),
                    None,
                    Some((Mark::InProgress, 11)),
                ),
                InProgress,
            ),
            (
                with(
                    Some((Mark::InProgress, 10)),
                    None,
                    Some((Mark::Watched, 11)),
                ),
                Watched,
            ),
            (
                with(Some((Mark::InProgress, 10)), None, Some((Mark::Watched, 9))),
                InProgress,
            ),
            // Plex against AniList.
            (
                with(None, Some((Mark::InProgress, 5)), Some((Mark::Watched, 6))),
                Watched,
            ),
            (with(None, None, Some((Mark::Dropped, 6))), Watched),
        ] {
            assert_eq!(status(e), want, "{e:?}");
        }
    }

    #[test]
    fn a_rating_does_not_finish_a_show_in_progress_but_beats_an_older_not_seen() {
        let with = |mark, rated_at| Evidence {
            manual: Some((mark, 10)),
            rating: Some((8, rated_at)),
            ..Default::default()
        };
        assert_eq!(status(with(Mark::InProgress, 99)), InProgress);
        assert_eq!(status(with(Mark::Unseen, 9)), Unseen);
        assert_eq!(status(with(Mark::Unseen, 11)), Watched);
    }

    fn watched_then(streaming_at: Option<i64>, plex_at: Option<i64>) -> Evidence {
        Evidence {
            manual: Some((Mark::Watched, 100 * DAY)),
            streaming_at,
            plex_at,
            ..Default::default()
        }
    }

    #[test]
    fn an_arrival_after_the_mark_is_new_with_two_days_of_grace_for_streaming() {
        let new = |s, p| watched_then(s, p).resolve().new_episodes;
        assert!(!new(None, None));
        assert!(!new(Some(99 * DAY), None));
        assert!(!new(Some(102 * DAY), None));
        assert!(new(Some(102 * DAY + 1), None));
        assert!(!new(None, Some(100 * DAY)));
        assert!(new(None, Some(100 * DAY + 1)));
    }

    #[test]
    fn a_later_rating_play_or_list_change_clears_the_badge() {
        let arrived = watched_then(Some(110 * DAY), None);
        assert!(arrived.resolve().new_episodes);
        for e in [
            Evidence {
                rating: Some((9, 111 * DAY)),
                ..arrived
            },
            Evidence {
                plex: Some((Mark::Watched, 111 * DAY)),
                ..arrived
            },
            Evidence {
                anilist: Some((Mark::Watched, 111 * DAY)),
                ..arrived
            },
        ] {
            assert!(!e.resolve().new_episodes, "{e:?}");
        }
    }

    #[test]
    fn disliked_or_dropped_shows_never_come_back() {
        let arrived = watched_then(Some(110 * DAY), None);
        let rated = |r| Evidence {
            rating: Some((r, 1)),
            ..arrived
        };
        assert!(!rated(4).resolve().new_episodes);
        assert!(rated(5).resolve().new_episodes);
        let dropped = Evidence {
            anilist: Some((Mark::Dropped, 1)),
            rating: Some((9, 1)),
            ..arrived
        };
        assert!(!dropped.resolve().new_episodes);
    }

    #[test]
    fn only_a_watched_title_gets_the_badge_and_it_is_to_watch_again() {
        let mut e = watched_then(Some(110 * DAY), None);
        assert!(e.resolve().to_watch());
        e.streaming_at = None;
        assert!(!e.resolve().to_watch());
        e.streaming_at = Some(110 * DAY);
        e.manual = Some((Mark::InProgress, 100 * DAY));
        let s = e.resolve();
        assert_eq!(
            s,
            WatchState {
                status: InProgress,
                new_episodes: false
            }
        );
        assert!(s.to_watch());
    }
}

#[cfg(test)]
mod store_tests {
    use super::*;
    use crate::db::{init_pool, user_data};
    use WatchStatus::{InProgress, Unseen, Watched};

    async fn fresh_pool() -> (SqlitePool, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("test.db");
        let url = format!("sqlite:{}", db.to_string_lossy().replace('\\', "/"));
        (init_pool(&url).await.unwrap(), dir)
    }

    fn show(played: i64, episodes: i64, played_at: i64) -> WatchRecord {
        WatchRecord {
            key: "tt1".into(),
            played,
            episodes: Some(episodes),
            played_at,
            film: false,
        }
    }

    async fn state(pool: &SqlitePool) -> (WatchStatus, bool) {
        let s = load(pool, UserId::OWNER, Some("tt1"))
            .await
            .unwrap()
            .get("tt1")
            .copied()
            .unwrap_or_default();
        (s.status, s.new_episodes)
    }

    /// Sync one Plex scan at `now` and read the state back.
    async fn sync(pool: &SqlitePool, r: WatchRecord, now: i64) -> (WatchStatus, bool) {
        replace_plex(pool, UserId::OWNER, &[r], now).await.unwrap();
        state(pool).await
    }

    #[tokio::test]
    async fn plex_progress_becomes_a_status() {
        let (pool, _dir) = fresh_pool().await;
        assert_eq!(sync(&pool, show(0, 10, 0), 50).await, (Unseen, false));
        assert_eq!(sync(&pool, show(1, 10, 60), 100).await, (InProgress, false));
        // The same scan again must not promote it.
        assert_eq!(sync(&pool, show(1, 10, 60), 150).await, (InProgress, false));
        assert_eq!(sync(&pool, show(10, 10, 160), 200).await, (Watched, false));
    }

    #[tokio::test]
    async fn a_finished_show_stays_watched_until_a_new_episode_is_played() {
        let (pool, _dir) = fresh_pool().await;
        sync(&pool, show(10, 10, 60), 100).await;
        assert_eq!(sync(&pool, show(10, 11, 60), 200).await, (Watched, true));
        // The count no longer grows; nothing else has changed.
        assert_eq!(sync(&pool, show(10, 11, 60), 300).await, (Watched, true));
        assert_eq!(
            sync(&pool, show(11, 12, 350), 400).await,
            (InProgress, false)
        );
        assert_eq!(sync(&pool, show(12, 12, 450), 500).await, (Watched, false));
    }

    #[tokio::test]
    async fn an_episode_played_before_the_sync_noticed_it_is_not_new() {
        let (pool, _dir) = fresh_pool().await;
        sync(&pool, show(10, 10, 60), 100).await;
        assert_eq!(sync(&pool, show(11, 11, 150), 200).await, (Watched, false));
    }

    #[tokio::test]
    async fn unplayed_specials_do_not_make_a_played_finale_new() {
        let (pool, _dir) = fresh_pool().await;
        let later = i64::MAX / 4; // after the press below, whenever this test runs
        sync(&pool, show(9, 11, 60), 100).await;
        set_manual(&pool, UserId::OWNER, "tt1", Watched)
            .await
            .unwrap();
        assert_eq!(
            sync(&pool, show(10, 12, 150), later).await,
            (Watched, false)
        );
        assert_eq!(sync(&pool, show(10, 13, 150), later).await, (Watched, true));
    }

    #[tokio::test]
    async fn a_watched_show_deleted_from_plex_stays_watched() {
        let (pool, _dir) = fresh_pool().await;
        sync(&pool, show(10, 10, 60), 100).await;
        assert_eq!(sync(&pool, show(10, 11, 60), 200).await, (Watched, true));
        replace_plex(&pool, UserId::OWNER, &[], 300).await.unwrap();
        assert_eq!(state(&pool).await, (Watched, false), "nothing left to play");
        // Back in the library with more episodes: a first sight, not an arrival.
        assert_eq!(sync(&pool, show(0, 20, 0), 400).await, (Unseen, false));
        // One only started does go.
        sync(&pool, show(1, 20, 450), 500).await;
        replace_plex(&pool, UserId::OWNER, &[], 600).await.unwrap();
        assert_eq!(state(&pool).await, (Unseen, false));
    }

    #[tokio::test]
    async fn marking_episodes_unplayed_in_plex_reopens_the_show() {
        let (pool, _dir) = fresh_pool().await;
        sync(&pool, show(10, 10, 60), 100).await;
        assert_eq!(sync(&pool, show(3, 10, 60), 200).await, (InProgress, false));
    }

    #[tokio::test]
    async fn an_unplayed_plex_copy_leaves_a_rated_show_watched() {
        let (pool, _dir) = fresh_pool().await;
        user_data::set_rating(&pool, UserId::OWNER, "tt1", 8)
            .await
            .unwrap();
        let later = i64::MAX / 4; // after the rating, whenever this test runs
                                  // First sight is not an arrival; a new episode is.
        assert_eq!(sync(&pool, show(0, 10, 0), later).await, (Watched, false));
        assert_eq!(
            sync(&pool, show(0, 11, 0), later + 1).await,
            (Watched, true)
        );
    }

    #[tokio::test]
    async fn a_title_in_two_libraries_keeps_the_most_played_copy() {
        let (pool, _dir) = fresh_pool().await;
        for records in [
            [show(0, 10, 0), show(10, 10, 60)],
            [show(10, 10, 60), show(0, 10, 0)],
        ] {
            assert_eq!(
                replace_plex(&pool, UserId::OWNER, &records, 100)
                    .await
                    .unwrap(),
                1
            );
            assert_eq!(state(&pool).await, (Watched, false));
        }
    }

    #[tokio::test]
    async fn a_scan_replaces_only_plex_rows() {
        let (pool, _dir) = fresh_pool().await;
        sync(&pool, show(1, 10, 60), 100).await;
        set_manual(&pool, UserId::OWNER, "tt2", Watched)
            .await
            .unwrap();
        replace_anilist(&pool, UserId::OWNER, &[("tt3".into(), Mark::InProgress, 5)])
            .await
            .unwrap();
        replace_plex(&pool, UserId::OWNER, &[], 200).await.unwrap();
        let all = load(&pool, UserId::OWNER, None).await.unwrap();
        assert!(!all.contains_key("tt1"));
        assert_eq!(all["tt2"].status, Watched);
        assert_eq!(all["tt3"].status, InProgress);
    }

    #[tokio::test]
    async fn pressing_watched_again_clears_the_badge() {
        let (pool, _dir) = fresh_pool().await;
        set_manual(&pool, UserId::OWNER, "tt1", Watched)
            .await
            .unwrap();
        sqlx::query("UPDATE watch_state SET at = 1000")
            .execute(&pool)
            .await
            .unwrap();
        record_streaming(&pool, &[("tt1".into(), 900_000), ("tt1".into(), 5)])
            .await
            .unwrap();
        assert_eq!(state(&pool).await, (Watched, true));
        set_manual(&pool, UserId::OWNER, "tt1", Watched)
            .await
            .unwrap();
        assert_eq!(state(&pool).await, (Watched, false));
    }

    /// The database as the previous version left it, then upgraded.
    #[tokio::test]
    async fn upgrading_keeps_the_ticks_and_not_the_old_plex_rows() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("test.db");
        let url = format!("sqlite:{}", db.to_string_lossy().replace('\\', "/"));
        let opts: sqlx::sqlite::SqliteConnectOptions = url.parse().unwrap();
        let pool = SqlitePool::connect_with(opts.create_if_missing(true))
            .await
            .unwrap();
        sqlx::migrate!("./migrations")
            .run_to(13, &pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO watch_history (imdb_id, source, watched_at) VALUES
                ('tt1', 'manual', '2020-09-13 12:26:40'),
                ('tt1', 'plex', '2023-01-01 00:00:00'),
                ('tt2', 'plex', '2023-01-01 00:00:00'),
                ('tt2', 'plex', '2023-01-02 00:00:00')",
        )
        .execute(&pool)
        .await
        .unwrap();
        pool.close().await;

        let pool = init_pool(&url).await.unwrap();
        let rows: Vec<(String, String, String, i64)> =
            sqlx::query_as("SELECT imdb_id, source, status, at FROM watch_state")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(
            rows,
            vec![(
                "tt1".into(),
                "manual".into(),
                "watched".into(),
                1_600_000_000
            )]
        );
        // The first sync puts a barely started show where it belongs.
        let r = WatchRecord {
            key: "tt2".into(),
            ..show(1, 10, 1_672_531_200)
        };
        replace_plex(&pool, UserId::OWNER, &[r], 1_700_000_000)
            .await
            .unwrap();
        let all = load(&pool, UserId::OWNER, None).await.unwrap();
        assert_eq!(all["tt1"].status, Watched);
        assert_eq!(all["tt2"].status, InProgress);
    }
}
