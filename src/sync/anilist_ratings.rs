//! One person's `AniList` list.
//!
//! It holds what they are watching or finished, and their scores, which are stored next
//! to their other ratings. `AniList` scores each season; cue rates the whole show, so the
//! scores of one `IMDb` title are averaged.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Deserialize;

use super::anilist::{AnimeIdMap, ANILIST_URL, GAP, REQUEST_GAP};
use crate::db::connections::{Connection, ListRead, Problem};
use crate::db::watch_state::Mark;
use crate::import::imdb_ratings::RatedTitle;
use crate::models::TitleKind;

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
type:ANIME,status_not:PLANNING,chunk:$chunk,perChunk:500){user{id} hasNextChunk lists{entries{\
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
    #[serde(default)]
    message: String,
    status: Option<i64>,
}

#[derive(Deserialize)]
struct RespData {
    #[serde(rename = "MediaListCollection")]
    collection: Option<Collection>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Collection {
    user: Option<Member>,
    has_next_chunk: Option<bool>,
    lists: Vec<List>,
}

#[derive(Deserialize)]
struct Member {
    id: i64,
}

#[derive(Deserialize)]
struct List {
    entries: Vec<Entry>,
}

/// One part of a list.
struct Chunk {
    /// Whose list it is.
    owner: i64,
    entries: Vec<Entry>,
    more: bool,
}

fn parse_chunk(body: &str) -> Result<Chunk, Problem> {
    let r: Resp = serde_json::from_str(body).map_err(|e| {
        tracing::warn!("AniList's answer makes no sense: {e}");
        Problem::AnilistDown
    })?;
    let Some(c) = r.data.and_then(|d| d.collection) else {
        let hidden =
            |e: &RespError| e.status == Some(404) || e.message.to_lowercase().contains("private");
        if r.errors.iter().any(hidden) {
            return Err(Problem::NoSuchList);
        }
        // The messages could repeat the name that was asked for, so only the codes.
        let codes: Vec<Option<i64>> = r.errors.iter().map(|e| e.status).collect();
        tracing::warn!("AniList returned no list: {codes:?}");
        return Err(Problem::AnilistDown);
    };
    Ok(Chunk {
        owner: c.user.ok_or(Problem::AnilistDown)?.id,
        more: c.has_next_chunk.unwrap_or(false),
        entries: c.lists.into_iter().flat_map(|l| l.entries).collect(),
    })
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

/// Where lists are read.
pub struct AniList {
    client: reqwest::Client,
    url: String,
    gap: Duration,
}

impl Default for AniList {
    fn default() -> Self {
        Self {
            client: crate::http::client(crate::http::SYNC_TIMEOUT),
            url: ANILIST_URL.into(),
            gap: REQUEST_GAP,
        }
    }
}

impl AniList {
    /// Ask a stand-in, which needs no gap between requests.
    #[cfg(test)]
    #[must_use]
    pub fn at(url: String) -> Self {
        Self {
            url,
            gap: Duration::ZERO,
            ..Self::default()
        }
    }

    /// Read the list of the member called `name`.
    ///
    /// # Errors
    /// `NoSuchList` if there is none by that name or it is private, else `AnilistDown`.
    pub async fn read(&self, name: &str, map: &AnimeIdMap) -> Result<ListRead, Problem> {
        let mut entries = Vec::new();
        for part in 1.. {
            let chunk = parse_chunk(&self.ask(name, part).await?)?;
            entries.extend(chunk.entries);
            if !chunk.more {
                return Ok(ListRead {
                    owner: chunk.owner,
                    states: states(&entries, map),
                    ratings: combine(entries, map),
                });
            }
        }
        Err(Problem::AnilistDown)
    }

    async fn ask(&self, name: &str, part: i32) -> Result<String, Problem> {
        GAP.wait(self.gap).await;
        let body = serde_json::json!({
            "query": LIST_QUERY,
            "variables": { "user": name, "chunk": part },
        });
        // Not error_for_status: an unknown user is a 404 whose body says so.
        let answer = async {
            self.client
                .post(&self.url)
                .json(&body)
                .send()
                .await?
                .text()
                .await
        };
        answer.await.map_err(|e: reqwest::Error| {
            tracing::warn!("AniList did not answer: {e:#}");
            Problem::AnilistDown
        })
    }
}

/// Why a nightly read of `before` must not replace what is stored.
///
/// It is somebody else's list, or it has lost all the statuses or scores that `had` says
/// there were. A mishap at `AniList` looks the same as a list emptied on purpose, so a
/// person has to say which it is.
#[must_use]
pub fn unexpected(read: &ListRead, before: &Connection, had: (bool, bool)) -> Option<Problem> {
    let (had_states, had_scores) = had;
    if before.checked_id.is_some_and(|id| id != read.owner) {
        Some(Problem::WrongPerson)
    } else if (had_states || had_scores) && read.states.is_empty() && read.ratings.is_empty() {
        Some(Problem::EmptyList)
    } else if had_scores && read.ratings.is_empty() {
        Some(Problem::NoScores)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::fake_anilist::FakeAniList;

    const LIST: &str = r#"{"data":{"MediaListCollection":{"user":{"id":7},"hasNextChunk":false,"lists":[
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
        let Chunk {
            owner,
            entries,
            more,
        } = parse_chunk(LIST).unwrap();
        assert_eq!((owner, more), (7, false));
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
            r#"{{"data":{{"MediaListCollection":{{"user":{{"id":7}},"lists":[{{"entries":[{}]}}]}}}}}}"#,
            list.join(",")
        );
        states(&parse_chunk(&body).unwrap().entries, &map())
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

    #[test]
    fn the_lowest_scores_stay_on_cues_scale() {
        let mut entries = parse_chunk(LIST).unwrap().entries;
        entries.truncate(1);
        entries[0].score = 3.0;
        assert_eq!(combine(entries, &map())[0].rating, 1);
    }

    #[test]
    fn an_answer_without_a_list_is_a_problem_and_not_an_empty_list() {
        let refused = |message: &str, status: i64| {
            format!(
                r#"{{"errors":[{{"message":"{message}","status":{status}}}],
                    "data":{{"MediaListCollection":null}}}}"#
            )
        };
        for (body, problem) in [
            (refused("User not found", 404), Problem::NoSuchList),
            (refused("Private User", 403), Problem::NoSuchList),
            // What AniList says while it is switched off.
            (
                refused("The API has been temporarily disabled", 403),
                Problem::AnilistDown,
            ),
            (refused("Too Many Requests.", 429), Problem::AnilistDown),
            ("<html>".into(), Problem::AnilistDown),
            (r#"{"data":null}"#.into(), Problem::AnilistDown),
            // A list that does not say whose it is.
            (
                r#"{"data":{"MediaListCollection":{"lists":[]}}}"#.into(),
                Problem::AnilistDown,
            ),
        ] {
            assert_eq!(parse_chunk(&body).err(), Some(problem), "{body}");
        }
    }

    #[actix_web::test]
    async fn a_list_is_read_in_full_and_says_whose_it_is() {
        let fake = FakeAniList::start();
        fake.set(|s| {
            let chunks = vec![vec![(1, "COMPLETED", 80)], vec![(4, "CURRENT", 0)]];
            s.by_name.insert("ana", (7, chunks));
        });
        let anilist = AniList::at(fake.url.clone());
        let read = anilist.read("ana", &map()).await.unwrap();
        assert_eq!(read.owner, 7);
        assert_eq!(read.states, [("tt1".to_string(), Mark::Watched, 50)]);
        assert_eq!((read.ratings.len(), read.ratings[0].rating), (1, 8));
        fake.set(|s| assert_eq!(s.asked, [("ana".into(), 1), ("ana".into(), 2)]));

        let nobody = anilist.read("bob", &map()).await;
        assert_eq!(nobody, Err(Problem::NoSuchList));
        for broken in [(500, "oops"), (200, "<html>")] {
            fake.set(|s| s.broken = Some(broken));
            let read = anilist.read("ana", &map()).await;
            assert_eq!(read, Err(Problem::AnilistDown), "{broken:?}");
        }
        let nowhere = AniList::at("http://127.0.0.1:1/".into());
        assert_eq!(nowhere.read("ana", &map()).await, Err(Problem::AnilistDown));
    }

    #[test]
    fn a_list_that_lost_everything_is_not_believed() {
        let read = |owner, states: usize, ratings: usize| {
            let mut entries = parse_chunk(LIST).unwrap().entries;
            entries.truncate(1);
            ListRead {
                owner,
                states: vec![("tt1".to_string(), Mark::Watched, 5); states],
                ratings: combine(entries, &map()).into_iter().take(ratings).collect(),
            }
        };
        let known = |checked_id| Connection {
            user: crate::db::users::UserId(2),
            source: crate::db::connections::Source::Anilist,
            account: "bo".into(),
            label: "bo".into(),
            checked_id,
            libraries: None,
            read_at: None,
            error: None,
            failing_since: None,
        };
        let both = (true, true);
        let none = (false, false);
        for (read, checked, had, expected) in [
            (read(7, 1, 1), Some(7), both, None),
            (read(8, 1, 1), Some(7), both, Some(Problem::WrongPerson)),
            (read(8, 1, 1), None, both, None),
            (read(7, 0, 0), Some(7), both, Some(Problem::EmptyList)),
            (
                read(7, 0, 0),
                Some(7),
                (true, false),
                Some(Problem::EmptyList),
            ),
            (
                read(7, 0, 0),
                Some(7),
                (false, true),
                Some(Problem::EmptyList),
            ),
            (read(7, 0, 0), Some(7), none, None),
            (read(7, 1, 0), Some(7), both, Some(Problem::NoScores)),
            (read(7, 1, 0), Some(7), (true, false), None),
            // Scores alone: anime without an IMDb id have no status in cue.
            (read(7, 0, 1), Some(7), both, None),
        ] {
            let found = unexpected(&read, &known(checked), had);
            assert_eq!(found, expected, "{read:?} {checked:?} {had:?}");
        }
    }
}
