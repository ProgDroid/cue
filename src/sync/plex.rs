//! Plex client: list library sections and parse items into `FetchedTitle`.

use async_trait::async_trait;
use serde::Deserialize;

use crate::db::connections::PlexRead;
use crate::models::{Service, TitleKind};
use crate::sync::{CatalogueSource, Fetched, FetchedTitle, ImageRef, WatchRecord};

#[derive(Deserialize)]
struct Container {
    #[serde(rename = "MediaContainer")]
    media_container: MediaContainer,
}
#[derive(Deserialize)]
struct MediaContainer {
    #[serde(default, rename = "Metadata")]
    metadata: Vec<Meta>,
}
#[derive(Deserialize)]
struct Meta {
    #[serde(rename = "ratingKey")]
    rating_key: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    title: String,
    year: Option<i64>,
    summary: Option<String>,
    thumb: Option<String>,
    art: Option<String>,
    rating: Option<f64>,
    #[serde(rename = "audienceRating")]
    audience_rating: Option<f64>,
    duration: Option<i64>,
    #[serde(rename = "viewCount")]
    view_count: Option<i64>,
    #[serde(rename = "lastViewedAt")]
    last_viewed_at: Option<i64>,
    #[serde(rename = "leafCount")]
    leaf_count: Option<i64>,
    #[serde(rename = "viewedLeafCount")]
    viewed_leaf_count: Option<i64>,
    #[serde(default, rename = "Guid")]
    guid: Vec<Tagged>,
    #[serde(default, rename = "Genre")]
    genre: Vec<Tag>,
    #[serde(default, rename = "Role")]
    role: Vec<Tag>,
}
#[derive(Deserialize)]
struct Tagged {
    id: String,
}
#[derive(Deserialize)]
struct Tag {
    tag: String,
}

fn guid_value(guids: &[Tagged], scheme: &str) -> Option<String> {
    let prefix = format!("{scheme}://");
    guids
        .iter()
        .find_map(|g| g.id.strip_prefix(&prefix).map(str::to_string))
}

/// Path for a section's bulk listing, including `includeGuids=1`.
///
/// Plex does NOT return the per-item `<Guid>` external-ID array (`imdb://`,
/// `tmdb://`, `plex://`) in a bulk `/library/sections/{key}/all` response
/// unless `includeGuids=1` is requested. Without it, `parse_section` /
/// `parse_plays` see an empty `guid` vec and every title resolves to a
/// NULL `imdb_id` (so user-data writes 422 and watch-history rows are dropped).
fn section_all_path(key: &str) -> String {
    format!("/library/sections/{key}/all?includeGuids=1")
}

/// Parse one `/library/sections/{key}/all` JSON body into fetched titles.
///
/// Only `movie` and `show` items are kept. Any other top-level `type` is
/// skipped with a warning rather than silently coerced to a movie — in
/// practice `fetch()` only feeds movie/show sections, so this guards against
/// an unexpected section shape rather than a routine case.
///
/// # Errors
/// Returns an error if the JSON does not match the expected shape.
pub fn parse_section(json: &str) -> anyhow::Result<Vec<FetchedTitle>> {
    let parsed: Container = serde_json::from_str(json)?;
    Ok(parsed
        .media_container
        .metadata
        .into_iter()
        .filter_map(|m| {
            let kind = match m.kind.as_str() {
                "movie" => TitleKind::Movie,
                "show" => TitleKind::Series,
                other => {
                    tracing::warn!(
                        "skipping Plex item {:?} with unexpected type {:?}",
                        m.title,
                        other
                    );
                    return None;
                }
            };
            let length = m.duration.map(|ms| format!("{} min", ms / 60000));
            Some(FetchedTitle {
                imdb_id: guid_value(&m.guid, "imdb"),
                tmdb_id: guid_value(&m.guid, "tmdb"),
                plex_guid: guid_value(&m.guid, "plex"),
                title: m.title,
                year: m.year,
                kind,
                // Plex stores the IMDb/TMDB audience score in `audienceRating`;
                // the legacy `rating` field is empty for these libraries (and is
                // a critic score when present). Prefer audienceRating, fall back
                // to rating only when audienceRating is absent.
                score: m.audience_rating.or(m.rating),
                length,
                description: m.summary,
                genres: m.genre.into_iter().map(|g| g.tag).collect(),
                cast: m.role.into_iter().map(|r| r.tag).collect(),
                services: vec![Service::Plex],
                plex_rating_key: m.rating_key,
                links: vec![],
                poster: m.thumb.map(|value| ImageRef {
                    value,
                    remote: false,
                }),
                backdrop: m.art.map(|value| ImageRef {
                    value,
                    remote: false,
                }),
            })
        })
        .collect())
}

/// Parse one `/library/sections/{key}/all` body into what has been played.
///
/// Every show is kept, played or not, because its episode count reveals new episodes;
/// a film only once played. Items without an `imdb://` GUID are skipped: user data is
/// keyed on `imdb_id` (D6).
///
/// # Errors
/// Returns an error if the JSON does not match the expected shape.
pub fn parse_plays(json: &str) -> anyhow::Result<Vec<WatchRecord>> {
    let parsed: Container = serde_json::from_str(json)?;
    Ok(parsed
        .media_container
        .metadata
        .into_iter()
        .filter_map(|m| {
            let film = m.kind == "movie";
            let played = match m.kind.as_str() {
                "movie" => m.view_count.filter(|n| *n > 0)?,
                "show" => m.viewed_leaf_count.unwrap_or(0),
                _ => return None,
            };
            Some(WatchRecord {
                key: guid_value(&m.guid, "imdb")?,
                played,
                episodes: m.leaf_count.filter(|_| !film),
                played_at: m.last_viewed_at.unwrap_or(0),
                film,
            })
        })
        .collect())
}

#[derive(Deserialize)]
struct Identity {
    #[serde(rename = "MediaContainer")]
    media_container: IdentityBody,
}
#[derive(Deserialize)]
struct IdentityBody {
    #[serde(rename = "machineIdentifier")]
    machine_identifier: Option<String>,
}

/// Extract the server `machineIdentifier` from a Plex `/identity` body.
///
/// # Errors
/// Returns an error if the JSON does not match the expected shape.
pub fn parse_machine_id(json: &str) -> anyhow::Result<Option<String>> {
    let parsed: Identity = serde_json::from_str(json)?;
    Ok(parsed.media_container.machine_identifier)
}

/// The token sees no film or show library. An answer without titles would empty the catalogue.
#[derive(Debug, thiserror::Error)]
#[error("the Plex server shows no film or show library")]
pub(super) struct NoLibraries;

/// Live Plex client (raw HTTP — fetches sections then items).
pub struct PlexClient {
    client: reqwest::Client,
    base_url: String,
    token: String,
}

impl PlexClient {
    #[must_use]
    #[allow(clippy::needless_pass_by_value)] // trim_end_matches requires owned input
    pub fn new(base_url: String, token: String) -> Self {
        Self {
            client: crate::http::client(crate::http::SYNC_TIMEOUT),
            base_url: base_url.trim_end_matches('/').to_string(),
            token,
        }
    }

    async fn get_json(&self, path: &str) -> anyhow::Result<String> {
        Ok(self
            .client
            .get(format!("{}{path}", self.base_url))
            .header("X-Plex-Token", &self.token)
            .header("Accept", "application/json")
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?)
    }

    /// The keys of the film and show libraries this token may open, sorted.
    ///
    /// # Errors
    /// Returns an error if the server does not answer, refuses or makes no sense.
    pub async fn sections(&self) -> anyhow::Result<Vec<String>> {
        let all: Sections = serde_json::from_str(&self.get_json("/library/sections").await?)?;
        let mut keys: Vec<String> = all
            .media_container
            .directory
            .into_iter()
            .filter(|dir| dir.kind == "movie" || dir.kind == "show")
            .map(|dir| dir.key)
            .collect();
        keys.sort_unstable();
        Ok(keys)
    }

    /// What the owner of this token has played.
    ///
    /// # Errors
    /// Returns an error if any library cannot be read.
    pub async fn plays(&self) -> anyhow::Result<PlexRead> {
        let keys = self.sections().await?;
        let mut records = Vec::new();
        for key in &keys {
            records.extend(parse_plays(&self.get_json(&section_all_path(key)).await?)?);
        }
        Ok(PlexRead {
            records,
            libraries: keys.join(","),
        })
    }

    /// The server's id at plex.tv.
    ///
    /// # Errors
    /// Returns an error if the server does not answer or makes no sense.
    pub async fn machine_id(&self) -> anyhow::Result<Option<String>> {
        parse_machine_id(&self.get_json("/identity").await?)
    }
}

/// The status a request was refused with, if that is why it failed.
#[must_use]
pub fn status_of(e: &anyhow::Error) -> Option<reqwest::StatusCode> {
    e.downcast_ref::<reqwest::Error>()?.status()
}

#[derive(Deserialize)]
struct Sections {
    #[serde(rename = "MediaContainer")]
    media_container: SectionList,
}
#[derive(Deserialize)]
struct SectionList {
    #[serde(default, rename = "Directory")]
    directory: Vec<SectionDir>,
}
#[derive(Deserialize)]
struct SectionDir {
    key: String,
    #[serde(rename = "type")]
    kind: String,
}

#[async_trait]
impl CatalogueSource for PlexClient {
    fn name(&self) -> &'static str {
        "plex"
    }
    fn token_hash(&self) -> Option<String> {
        Some(crate::auth::token_hash(&self.token))
    }
    fn services(&self) -> &'static [Service] {
        &[Service::Plex]
    }

    /// Read each film and show library once; its listing holds the titles and the plays.
    async fn fetch(&self) -> anyhow::Result<Fetched> {
        let keys = self.sections().await?;
        if keys.is_empty() {
            return Err(NoLibraries.into());
        }
        let mut titles = Vec::new();
        let mut records = Vec::new();
        for key in &keys {
            let body = self.get_json(&section_all_path(key)).await?;
            titles.extend(parse_section(&body)?);
            records.extend(parse_plays(&body)?);
        }
        Ok(Fetched {
            titles,
            plays: Some(PlexRead {
                records,
                libraries: keys.join(","),
            }),
        })
    }

    async fn server_meta(&self) -> anyhow::Result<Vec<(String, String)>> {
        let id = self.machine_id().await?;
        Ok(id.map_or_default(|id| vec![("plex_machine_id".to_string(), id)]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Service;

    #[test]
    fn parses_metadata_into_fetched_titles() {
        let json = include_str!("../../tests/fixtures/plex_section_all.json");
        let out = parse_section(json).unwrap();
        assert_eq!(out.len(), 2);

        let film = &out[0];
        assert_eq!(film.imdb_id.as_deref(), Some("tt1856101"));
        assert_eq!(film.tmdb_id.as_deref(), Some("335984"));
        assert_eq!(film.kind, TitleKind::Movie);
        assert_eq!(film.year, Some(2017));
        assert_eq!(film.genres, vec!["Sci-Fi".to_string(), "Drama".to_string()]);
        assert_eq!(
            film.cast,
            vec!["Ryan Gosling".to_string(), "Harrison Ford".to_string()]
        );
        assert_eq!(film.services, vec![Service::Plex]);
        assert_eq!(film.length.as_deref(), Some("164 min"));

        let show = &out[1];
        assert_eq!(show.kind, TitleKind::Series);
        assert_eq!(show.imdb_id.as_deref(), Some("tt11280740"));
    }

    #[test]
    fn section_all_path_requests_external_guids() {
        // Plex omits the <Guid> external-ID array (imdb://, tmdb://, plex://)
        // from a bulk /library/sections/{key}/all listing unless includeGuids=1
        // is set. Without it every Plex title deserializes with an empty guid
        // vec, so imdb_id/tmdb_id/plex_guid are all NULL and downstream
        // write/watch-history paths silently drop the title.
        let path = section_all_path("3");
        assert!(
            path.starts_with("/library/sections/3/all"),
            "unexpected base path: {path:?}"
        );
        assert!(
            path.contains("includeGuids=1"),
            "section listing must request external GUIDs, got {path:?}"
        );
    }

    #[test]
    fn parse_section_extracts_thumb_and_art_as_plex_refs() {
        let json = r#"{"MediaContainer":{"Metadata":[
          {"type":"movie","title":"M","year":2020,
           "thumb":"/library/metadata/1/thumb/9","art":"/library/metadata/1/art/9",
           "Guid":[{"id":"imdb://tt1"}]}
        ]}}"#;
        let out = parse_section(json).unwrap();
        let p = out[0].poster.as_ref().unwrap();
        assert!(!p.remote);
        assert_eq!(p.value, "/library/metadata/1/thumb/9");
        let b = out[0].backdrop.as_ref().unwrap();
        assert!(!b.remote);
        assert_eq!(b.value, "/library/metadata/1/art/9");
    }

    #[test]
    fn parse_section_reads_audience_rating_as_score() {
        // Plex stores the IMDb/TMDB audience score in `audienceRating`; the
        // legacy `rating` field is empty for these libraries (confirmed live:
        // 0/193 had `rating`, all had `audienceRating`). Prefer audienceRating,
        // fall back to `rating` only when audienceRating is absent.
        let json = r#"{"MediaContainer":{"Metadata":[
          {"type":"movie","title":"Alien","year":1979,"audienceRating":8.4,
           "audienceRatingImage":"imdb://image.rating","Guid":[{"id":"imdb://tt1"}]},
          {"type":"movie","title":"Both","year":2000,"rating":5.0,"audienceRating":7.2,
           "Guid":[{"id":"imdb://tt2"}]},
          {"type":"movie","title":"CriticOnly","year":2001,"rating":6.1,
           "Guid":[{"id":"imdb://tt3"}]}
        ]}}"#;
        let out = parse_section(json).unwrap();
        assert_eq!(out[0].score, Some(8.4), "audienceRating used as score");
        assert_eq!(
            out[1].score,
            Some(7.2),
            "audienceRating preferred over critic rating"
        );
        assert_eq!(
            out[2].score,
            Some(6.1),
            "falls back to rating when audienceRating absent"
        );
    }

    #[test]
    fn parse_section_handles_missing_thumb_art() {
        let json = r#"{"MediaContainer":{"Metadata":[
          {"type":"movie","title":"M","year":2020,"Guid":[{"id":"imdb://tt1"}]}
        ]}}"#;
        let out = parse_section(json).unwrap();
        assert!(out[0].poster.is_none());
        assert!(out[0].backdrop.is_none());
    }

    #[test]
    fn skips_items_with_unexpected_type() {
        // A "movie", a "show", and a stray top-level type (e.g. a collection).
        // Only the movie and show should survive; the unknown type is dropped
        // rather than coerced into a Movie.
        let json = r#"{
            "MediaContainer": {
                "Metadata": [
                    {"type": "movie", "title": "A Film", "year": 2020},
                    {"type": "collection", "title": "A Collection"},
                    {"type": "show", "title": "A Series", "year": 2021}
                ]
            }
        }"#;
        let out = parse_section(json).unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].title, "A Film");
        assert_eq!(out[0].kind, TitleKind::Movie);
        assert_eq!(out[1].title, "A Series");
        assert_eq!(out[1].kind, TitleKind::Series);
    }

    #[test]
    fn parses_rating_key() {
        let json = include_str!("../../tests/fixtures/plex_section_all.json");
        let out = parse_section(json).unwrap();
        assert_eq!(out[0].plex_rating_key.as_deref(), Some("49518"));
    }

    #[test]
    fn parses_machine_identifier() {
        let json = r#"{"MediaContainer":{"machineIdentifier":"abc123def","version":"1.40"}}"#;
        assert_eq!(
            parse_machine_id(json).unwrap().as_deref(),
            Some("abc123def")
        );
    }

    #[test]
    fn parse_plays_reads_films_and_episode_counts() {
        let json = r#"{"MediaContainer":{"Metadata":[
          {"type":"movie","viewCount":1,"lastViewedAt":1600000000,"title":"Watched Film",
           "Guid":[{"id":"imdb://tt1"}]},
          {"type":"movie","viewCount":0,"title":"Unwatched Film","Guid":[{"id":"imdb://tt2"}]},
          {"type":"movie","title":"Never-Played Film","Guid":[{"id":"imdb://tt3"}]},
          {"type":"show","title":"Started","leafCount":10,"viewedLeafCount":1,
           "lastViewedAt":1700000000,"Guid":[{"id":"imdb://tt4"}]},
          {"type":"show","title":"Finished","leafCount":10,"viewedLeafCount":10,
           "Guid":[{"id":"imdb://tt5"}]},
          {"type":"show","title":"Untouched","leafCount":10,"Guid":[{"id":"imdb://tt6"}]},
          {"type":"show","title":"No Total","viewedLeafCount":4,"Guid":[{"id":"imdb://tt7"}]},
          {"type":"movie","title":"Watched No IMDb","viewCount":2,"Guid":[{"id":"tmdb://9"}]}
        ]}}"#;
        let got: Vec<(String, i64, Option<i64>, i64, bool)> = parse_plays(json)
            .unwrap()
            .into_iter()
            .map(|r| {
                let finished = r.finished();
                (r.key, r.played, r.episodes, r.played_at, finished)
            })
            .collect();
        let want = [
            ("tt1", 1, None, 1_600_000_000, true),
            ("tt4", 1, Some(10), 1_700_000_000, false),
            ("tt5", 10, Some(10), 0, true),
            ("tt6", 0, Some(10), 0, false),
            ("tt7", 4, None, 0, false),
        ]
        .map(|(k, p, e, at, f)| (k.to_string(), p, e, at, f));
        assert_eq!(got, want);
    }
}

#[cfg(test)]
mod request_tests {
    use std::sync::{Arc, Mutex};

    use actix_web::{web, App, HttpRequest, HttpResponse, HttpServer};

    use super::*;
    use crate::sync::run_sync;

    const SECTIONS: &str = r#"{"MediaContainer":{"Directory":[
        {"key":"1","type":"movie"},{"key":"2","type":"show"},{"key":"3","type":"artist"}]}}"#;
    const FILMS: &str = r#"{"MediaContainer":{"Metadata":[
        {"type":"movie","title":"Film","year":2020,"viewCount":1,"lastViewedAt":1600000000,
         "Guid":[{"id":"imdb://tt1"}]}]}}"#;
    const SHOWS: &str = r#"{"MediaContainer":{"Metadata":[
        {"type":"show","title":"Show","year":2021,"leafCount":10,"viewedLeafCount":1,
         "lastViewedAt":1700000000,"Guid":[{"id":"imdb://tt2"}]}]}}"#;

    /// A Plex server with a film and a show library, noting each request it gets.
    fn fake_plex() -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = web::Data::new(Arc::clone(&seen));
        let server = HttpServer::new(move || {
            App::new().app_data(log.clone()).default_service(web::to(
                |req: HttpRequest, log: web::Data<Arc<Mutex<Vec<String>>>>| async move {
                    log.lock().unwrap().push(req.uri().to_string());
                    HttpResponse::Ok().body(match req.path() {
                        "/library/sections" => SECTIONS,
                        "/library/sections/1/all" => FILMS,
                        "/library/sections/2/all" => SHOWS,
                        _ => r#"{"MediaContainer":{"machineIdentifier":"m"}}"#,
                    })
                },
            ))
        })
        .workers(1)
        .disable_signals()
        .shutdown_timeout(0)
        .listen(listener)
        .unwrap()
        .run();
        actix_web::rt::spawn(server);
        (url, seen)
    }

    #[actix_web::test]
    async fn a_sync_reads_each_library_once_and_stores_titles_and_plays() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("t.db");
        let db_url = format!("sqlite:{}", db.to_string_lossy().replace('\\', "/"));
        let pool = crate::db::init_pool(&db_url).await.unwrap();
        let (url, seen) = fake_plex();
        let mut plex = PlexClient::new(url, "token".into());
        plex.client = crate::http::builder(crate::http::SYNC_TIMEOUT)
            .no_proxy()
            .build()
            .unwrap();

        run_sync(&pool, &[Arc::new(plex) as Arc<dyn CatalogueSource>], None)
            .await
            .unwrap();

        assert_eq!(
            *seen.lock().unwrap(),
            [
                "/library/sections",
                "/library/sections/1/all?includeGuids=1",
                "/library/sections/2/all?includeGuids=1",
                "/identity",
            ]
        );
        let titles: Vec<String> = sqlx::query_scalar("SELECT imdb_id FROM titles ORDER BY imdb_id")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(titles, ["tt1", "tt2"]);
        let plays: Vec<(String, String)> = sqlx::query_as(
            "SELECT imdb_id, status FROM watch_state WHERE source = 'plex' ORDER BY imdb_id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            plays,
            [
                ("tt1".to_string(), "watched".to_string()),
                ("tt2".to_string(), "in_progress".to_string())
            ]
        );
    }
}
