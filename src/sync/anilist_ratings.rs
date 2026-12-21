//! One person's `AniList` list.
//!
//! It holds what they are watching or finished, and their scores, which are stored next
//! to their other ratings. `AniList` scores each season; cue rates the whole show, so the
//! scores of one `IMDb` title are averaged.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;
use sqlx::SqlitePool;

use super::anilist::{load_map, AnimeIdMap, ANILIST_URL, REQUEST_GAP};
use crate::db::user_data;
use crate::db::users::UserId;
use crate::db::watch_state::{self, Mark};
use crate::import::imdb_ratings::RatedTitle;
use crate::models::TitleKind;
use crate::services::embeddings::{backfill_rated, Embedder};

/// One rating derived from the list, keyed like `user_ratings.imdb_id`.
#[derive(Debug, PartialEq, Eq)]
pub struct SyncedRating {
    /// The `IMDb` id, or `anilist:<id>` for an entry that has none.
    pub key: String,
    pub rating: i64,
    /// Unix time of the latest change to any of its entries.
    pub updated_at: i64,
    pub title: RatedTitle,
}

const LIST_QUERY: &str = "query($user:String,$chunk:Int){MediaListCollection(userName:$user,\
type:ANIME,status_not:PLANNING,chunk:$chunk,perChunk:500){hasNextChunk lists{entries{\
status score(format:POINT_100) updatedAt media{id format startDate{year} genres \
title{english romaji}}}}}}";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    #[serde(default)]
    status: ListStatus,
    score: f64,
    updated_at: Option<i64>,
    media: Media,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum ListStatus {
    Current,
    Paused,
    Completed,
    Repeating,
    Dropped,
    #[default]
    #[serde(other)]
    Unknown,
}

impl ListStatus {
    const fn mark(self) -> Option<Mark> {
        match self {
            Self::Current | Self::Paused => Some(Mark::InProgress),
            Self::Completed | Self::Repeating => Some(Mark::Watched),
            Self::Dropped => Some(Mark::Dropped),
            Self::Unknown => None,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Media {
    id: i64,
    format: Option<String>,
    start_date: Option<StartDate>,
    #[serde(default)]
    genres: Vec<String>,
    title: Names,
}

#[derive(Debug, Deserialize)]
struct StartDate {
    year: Option<i64>,
}

#[derive(Debug, Deserialize)]
struct Names {
    english: Option<String>,
    romaji: Option<String>,
}

#[derive(Deserialize)]
struct Resp {
    data: Option<RespData>,
    #[serde(default)]
    errors: Vec<RespError>,
}

#[derive(Deserialize)]
struct RespError {
    message: String,
}

#[derive(Deserialize)]
struct RespData {
    #[serde(rename = "MediaListCollection")]
    collection: Option<Collection>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Collection {
    has_next_chunk: Option<bool>,
    lists: Vec<List>,
}

#[derive(Deserialize)]
struct List {
    entries: Vec<Entry>,
}

/// Parse one chunk into its entries and whether more follow.
fn parse_chunk(body: &str) -> anyhow::Result<(Vec<Entry>, bool)> {
    let r: Resp = serde_json::from_str(body)?;
    let Some(c) = r.data.and_then(|d| d.collection) else {
        let why: Vec<String> = r.errors.into_iter().map(|e| e.message).collect();
        anyhow::bail!("AniList returned no list: {}", why.join("; "));
    };
    let more = c.has_next_chunk.unwrap_or(false);
    Ok((c.lists.into_iter().flat_map(|l| l.entries).collect(), more))
}

/// What the list says about each title with an `IMDb` id, and when it last changed. A
/// title has an entry per season: one in progress makes it in progress, otherwise the
/// entry changed last decides.
fn states(entries: &[Entry], map: &AnimeIdMap) -> Vec<(String, Mark, i64)> {
    let mut by_title: BTreeMap<&str, (Mark, i64)> = BTreeMap::new();
    for e in entries {
        let (Some(key), Some(mark)) = (map.imdb_of(e.media.id), e.status.mark()) else {
            continue;
        };
        let at = e.updated_at.unwrap_or(0);
        let slot = by_title.entry(key).or_insert((mark, at));
        let deciding = (mark == Mark::InProgress, at) > (slot.0 == Mark::InProgress, slot.1);
        *slot = (if deciding { mark } else { slot.0 }, slot.1.max(at));
    }
    by_title
        .into_iter()
        .map(|(key, (mark, at))| (key.to_string(), mark, at))
        .collect()
}

/// Average the scored entries of each title. An entry on several lists counts once.
fn combine(entries: Vec<Entry>, map: &AnimeIdMap) -> Vec<SyncedRating> {
    // By AniList id, which drops repeats; 0 means unscored.
    let scored: BTreeMap<i64, Entry> = entries
        .into_iter()
        .filter(|e| e.score > 0.0)
        .map(|e| (e.media.id, e))
        .collect();
    let mut groups: BTreeMap<String, Vec<Entry>> = BTreeMap::new();
    for (id, e) in scored {
        let key = map
            .imdb_of(id)
            .map_or_else(|| format!("anilist:{id}"), str::to_string);
        groups.entry(key).or_default().push(e);
    }
    groups
        .into_iter()
        .filter_map(|(key, group)| {
            #[allow(clippy::cast_precision_loss)] // a handful of seasons
            let mean = group.iter().map(|e| e.score).sum::<f64>() / group.len() as f64;
            #[allow(clippy::cast_possible_truncation)] // clamped to 1..=10
            let rating = (mean / 10.0).round().clamp(1.0, 10.0) as i64;
            let updated_at = group.iter().filter_map(|e| e.updated_at).max().unwrap_or(0);
            // The first season describes the show best.
            let first = group.into_iter().min_by_key(|e| e.media.year())?;
            Some(SyncedRating {
                key,
                rating,
                updated_at,
                title: first.media.describe()?,
            })
        })
        .collect()
}

impl Media {
    fn year(&self) -> i64 {
        self.start_date
            .as_ref()
            .and_then(|d| d.year)
            .unwrap_or(i64::MAX)
    }

    /// `None` for an entry with no title or year, which nothing could match.
    fn describe(self) -> Option<RatedTitle> {
        Some(RatedTitle {
            year: self.start_date.as_ref().and_then(|d| d.year)?,
            title: self.title.english.or(self.title.romaji)?,
            kind: if self.format.as_deref() == Some("MOVIE") {
                TitleKind::Movie
            } else {
                TitleKind::Series
            },
            genres: self.genres.join(", "),
        })
    }
}

async fn fetch_list(client: &reqwest::Client, user: &str) -> anyhow::Result<Vec<Entry>> {
    let mut all = Vec::new();
    for chunk in 1.. {
        if chunk > 1 {
            tokio::time::sleep(REQUEST_GAP).await;
        }
        let body = serde_json::json!({
            "query": LIST_QUERY,
            "variables": { "user": user, "chunk": chunk },
        });
        // Not error_for_status: a private or unknown user is a 404 whose body says so.
        let resp = client.post(ANILIST_URL).json(&body).send().await?;
        let (entries, more) = parse_chunk(&resp.text().await?)?;
        all.extend(entries);
        if !more {
            break;
        }
    }
    Ok(all)
}

/// Store what the list says about `user`. Returns how many scores are stored.
async fn store(
    pool: &SqlitePool,
    user: UserId,
    entries: Vec<Entry>,
    map: &AnimeIdMap,
) -> anyhow::Result<usize> {
    anyhow::ensure!(!entries.is_empty(), "the AniList list is empty");
    watch_state::replace_anilist(pool, user, &states(&entries, map)).await?;
    let ratings = combine(entries, map);
    anyhow::ensure!(!ratings.is_empty(), "the AniList list has no scores");
    user_data::replace_anilist_ratings(pool, user, &ratings).await
}

/// Sync the `AniList` list of the member called `list` into `user`'s account.
///
/// Statuses go into `watch_state` and scores into `user_ratings`; titles outside the
/// catalogue are embedded so For you learns from them. Returns how many scores are stored.
///
/// # Errors
/// Returns an error, leaving what is stored alone, if the list or the id map cannot be
/// fetched or the list is empty. A list without scores keeps the stored ratings.
pub async fn sync(
    pool: &SqlitePool,
    user: UserId,
    data_dir: &Path,
    list: &str,
    embedder: Option<&dyn Embedder>,
) -> anyhow::Result<usize> {
    std::fs::create_dir_all(data_dir)?;
    let client = crate::http::client(crate::http::SYNC_TIMEOUT);
    let map = load_map(&client, &data_dir.join("anime-list-full.json")).await?;
    let stored = store(pool, user, fetch_list(&client, list).await?, &map).await?;
    if let Some(embedder) = embedder {
        backfill_rated(pool, embedder).await?;
    }
    Ok(stored)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r#"{"data":{"MediaListCollection":{"hasNextChunk":false,"lists":[
      {"entries":[
        {"score":100,"updatedAt":50,"media":{"id":1,"format":"TV","startDate":{"year":2012},"genres":["Action","Drama"],"title":{"english":"Show","romaji":"Shou"}}},
        {"score":70,"updatedAt":90,"media":{"id":2,"format":"TV","startDate":{"year":2014},"genres":["Action"],"title":{"english":"Show 2","romaji":"Shou 2"}}},
        {"score":0,"updatedAt":99,"media":{"id":3,"format":"TV","startDate":{"year":2016},"genres":[],"title":{"english":"Show 3","romaji":null}}},
        {"score":85,"updatedAt":10,"media":{"id":4,"format":"MOVIE","startDate":{"year":2001},"genres":["Fantasy"],"title":{"english":null,"romaji":"Eiga"}}}]},
      {"entries":[
        {"score":70,"updatedAt":90,"media":{"id":2,"format":"TV","startDate":{"year":2014},"genres":["Action"],"title":{"english":"Show 2","romaji":"Shou 2"}}}]}
    ]}}}"#;

    fn map() -> AnimeIdMap {
        AnimeIdMap::parse(
            r#"[{"anilist_id":1,"imdb_id":["tt1"]},{"anilist_id":2,"imdb_id":["tt1"]},
                {"anilist_id":3,"imdb_id":["tt1"]},{"anilist_id":4}]"#,
        )
        .unwrap()
    }

    #[test]
    fn seasons_average_and_unscored_or_repeated_entries_do_not_count() {
        let (entries, more) = parse_chunk(LIST).unwrap();
        assert!(!more);
        let title = |title: &str, year, kind, genres: &str| RatedTitle {
            title: title.into(),
            year,
            kind,
            genres: genres.into(),
        };
        assert_eq!(
            combine(entries, &map()),
            vec![
                SyncedRating {
                    key: "anilist:4".into(),
                    rating: 9, // 8.5 rounds up
                    updated_at: 10,
                    title: title("Eiga", 2001, TitleKind::Movie, "Fantasy"),
                },
                SyncedRating {
                    key: "tt1".into(),
                    rating: 9, // (100 + 70) / 2, once each
                    updated_at: 90,
                    // Described by its first season.
                    title: title("Show", 2012, TitleKind::Series, "Action, Drama"),
                },
            ]
        );
    }

    /// The states of one title whose entries have these `(status, updatedAt)`.
    fn states_of(entries: &[(&str, i64)]) -> Vec<(String, Mark, i64)> {
        let list: Vec<String> = entries
            .iter()
            .zip(1..)
            .map(|((status, at), id)| {
                format!(
                    r#"{{"status":"{status}","score":0,"updatedAt":{at},
                        "media":{{"id":{id},"title":{{}}}}}}"#
                )
            })
            .collect();
        let body = format!(
            r#"{{"data":{{"MediaListCollection":{{"lists":[{{"entries":[{}]}}]}}}}}}"#,
            list.join(",")
        );
        states(&parse_chunk(&body).unwrap().0, &map())
    }

    #[test]
    fn list_statuses_become_one_state_per_title() {
        for (entries, mark, at) in [
            (vec![("COMPLETED", 5)], Mark::Watched, 5),
            (vec![("REPEATING", 5)], Mark::Watched, 5),
            (vec![("PAUSED", 5)], Mark::InProgress, 5),
            // One season in progress decides, whichever comes first or changed last.
            (vec![("COMPLETED", 9), ("CURRENT", 5)], Mark::InProgress, 9),
            (vec![("CURRENT", 5), ("COMPLETED", 9)], Mark::InProgress, 9),
            // Otherwise the latest change does.
            (vec![("COMPLETED", 5), ("DROPPED", 9)], Mark::Dropped, 9),
            (vec![("COMPLETED", 9), ("DROPPED", 5)], Mark::Watched, 9),
        ] {
            assert_eq!(
                states_of(&entries),
                vec![("tt1".to_string(), mark, at)],
                "{entries:?}"
            );
        }
        // A status added later by AniList, and a title with no IMDb id (entry 4).
        assert_eq!(states_of(&[("SOMETHING_NEW", 5)]), vec![]);
        let no_imdb = [("X", 1), ("X", 1), ("X", 1), ("COMPLETED", 5)];
        assert_eq!(states_of(&no_imdb), vec![]);
    }

    #[tokio::test]
    async fn storing_a_list_keeps_both_statuses_and_scores() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("test.db");
        let url = format!("sqlite:{}", db.to_string_lossy().replace('\\', "/"));
        let pool = crate::db::init_pool(&url).await.unwrap();
        let list = LIST.replacen(r#"{"score":100"#, r#"{"status":"CURRENT","score":100"#, 1);
        let (entries, _) = parse_chunk(&list).unwrap();
        // Somebody other than the owner, who must get none of it.
        let user = UserId(2);
        sqlx::query("INSERT INTO users (id, is_admin, must_change) VALUES (2, 0, 0)")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(store(&pool, user, entries, &map()).await.unwrap(), 2);
        let all = watch_state::load(&pool, user, None).await.unwrap();
        let owners = watch_state::load(&pool, UserId::OWNER, None).await.unwrap();
        assert!(owners.is_empty(), "{owners:?}");
        // Scored, but one season is still being watched.
        assert_eq!(all["tt1"].status, crate::models::WatchStatus::InProgress);

        // An empty answer leaves everything alone.
        assert!(store(&pool, user, vec![], &map()).await.is_err());
        let after = watch_state::load(&pool, user, None).await.unwrap();
        assert_eq!(after, all);
    }

    #[test]
    fn the_lowest_scores_stay_on_cues_scale() {
        let (mut entries, _) = parse_chunk(LIST).unwrap();
        entries.truncate(1);
        entries[0].score = 3.0;
        assert_eq!(combine(entries, &map())[0].rating, 1);
    }

    #[test]
    fn an_error_or_private_list_is_an_error_not_an_empty_list() {
        let body = r#"{"errors":[{"message":"Private User","status":404}],"data":{"MediaListCollection":null}}"#;
        let err = parse_chunk(body).unwrap_err().to_string();
        assert!(err.contains("Private User"), "{err}");
        assert!(parse_chunk("<html>").is_err());
    }
}
