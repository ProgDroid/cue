//! A stand-in for plex.tv and a Plex server, for tests.
//!
//! It answers in the shape the real ones had when they were tried on 2026-12-21: XML from
//! plex.tv, 201 for a switch, the ids and tokens in attributes, JSON from the server.

// A test server on one thread, where neither matters.
#![allow(clippy::future_not_send, clippy::significant_drop_tightening)]

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use actix_web::{web, App, HttpRequest, HttpResponse, HttpServer};
use serde_json::{json, Value};

pub const ANA: &str = "101";
pub const BO: &str = "102";
pub const CY: &str = "103";

const MACHINE: &str = "machine-1";

/// How a step goes wrong.
#[derive(Debug, Clone, Copy)]
pub enum Trouble {
    Status(u16),
    Garbage,
    /// Answers, but only after this long.
    Slow(Duration),
}

#[derive(Debug, Clone)]
pub struct Person {
    pub id: &'static str,
    pub name: &'static str,
    pub pin: bool,
    /// May open the server.
    pub shared: bool,
    /// "1" holds the films, "2" the shows.
    pub libraries: Vec<&'static str>,
    /// `IMDb` id and times played.
    pub films: Vec<(&'static str, i64)>,
    /// `IMDb` id, episodes played, and how many there are.
    pub shows: Vec<(&'static str, i64, i64)>,
}

#[derive(Debug, Default)]
pub struct State {
    pub people: Vec<Person>,
    /// Tokens that work at plex.tv and on the server, and whose they are.
    pub tokens: HashMap<String, String>,
    /// Tokens that only plex.tv knows.
    pub cloud_tokens: HashMap<String, String>,
    /// Whether plex.tv lists the Plex Home.
    pub home_listed: bool,
    /// The server lets in whoever asks, as its owner.
    pub open: bool,
    /// Who plex.tv says a switched token belongs to, instead of the right person.
    pub whoami: Option<String>,
    troubles: HashMap<&'static str, Trouble>,
    calls: Vec<String>,
    devices: BTreeSet<String>,
}

impl State {
    pub fn person(&mut self, id: &str) -> &mut Person {
        self.people.iter_mut().find(|p| p.id == id).unwrap()
    }

    /// Break a step. At plex.tv: `users`, `switch`, `resources`, `owner` (whose the
    /// server's own token is) and `whoami` (whose a switched one is). On the server:
    /// `identity`, `library` (for a switched token) and `server` (everything).
    pub fn trouble(&mut self, step: &'static str, trouble: Trouble) {
        self.troubles.insert(step, trouble);
    }

    /// End all troubles.
    pub fn repair(&mut self) {
        self.troubles.clear();
    }
}

type Shared = web::Data<Mutex<State>>;

pub struct FakePlex {
    pub url: String,
    state: Arc<Mutex<State>>,
}

impl FakePlex {
    /// Ana owns the token `owner`; Bo and Cy are profiles in her Plex Home.
    pub fn start() -> Self {
        let person = |id, name, films, shows| Person {
            id,
            name,
            pin: false,
            shared: true,
            libraries: vec!["1", "2"],
            films,
            shows,
        };
        let state = Arc::new(Mutex::new(State {
            people: vec![
                person(ANA, "Ana", vec![("tt4", 1)], vec![("tt2", 10, 10)]),
                person(BO, "Bo", vec![("tt1", 1)], vec![("tt2", 0, 10)]),
                person(CY, "Cy", vec![("tt3", 2)], vec![("tt2", 5, 10)]),
            ],
            tokens: HashMap::from([("owner".into(), ANA.into())]),
            home_listed: true,
            ..State::default()
        }));
        let data = web::Data::from(Arc::clone(&state));
        let server = HttpServer::new(move || {
            App::new()
                .app_data(data.clone())
                .route("/identity", web::get().to(identity))
                .route("/library/sections", web::get().to(sections))
                .route("/library/sections/{key}/all", web::get().to(titles))
                .route("/api/v2/user", web::get().to(whoami))
                .route("/api/v2/resources", web::get().to(resources))
                .route("/api/home/users", web::get().to(users))
                .route("/api/home/users/{id}/switch", web::post().to(switch))
        })
        .workers(1)
        .disable_signals()
        .bind("127.0.0.1:0")
        .unwrap();
        let url = format!("http://{}", server.addrs()[0]);
        actix_web::rt::spawn(server.run());
        Self { url, state }
    }

    pub fn set(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.state.lock().unwrap());
    }

    /// What was asked so far, such as `switch 102` or `list server-102 1`.
    pub fn calls(&self) -> Vec<String> {
        self.state.lock().unwrap().calls.clone()
    }

    /// The devices plex.tv has seen.
    pub fn devices(&self) -> Vec<String> {
        let state = self.state.lock().unwrap();
        state.devices.iter().cloned().collect()
    }
}

fn header(req: &HttpRequest, name: &str) -> String {
    let value = req.headers().get(name).and_then(|v| v.to_str().ok());
    value.unwrap_or_default().to_string()
}

/// Whose token this is, and whether it is a switched one.
fn person_of(state: &State, token: &str) -> Option<(String, bool)> {
    if let Some(id) = state.tokens.get(token) {
        return Some((id.clone(), false));
    }
    let id = token
        .strip_prefix("cloud-")
        .or_else(|| token.strip_prefix("server-"))?;
    Some((id.to_string(), true))
}

fn xml(status: u16, body: impl std::fmt::Display) -> HttpResponse {
    let status = actix_web::http::StatusCode::from_u16(status).unwrap();
    HttpResponse::build(status)
        .content_type("application/xml")
        .body(format!(r#"<?xml version="1.0" encoding="UTF-8"?>{body}"#))
}

/// Run a step's trouble, if it has one. `Some` is the answer to give instead.
async fn troubled(state: &Shared, step: &str) -> Option<HttpResponse> {
    let trouble = state.lock().unwrap().troubles.get(step).copied();
    match trouble? {
        Trouble::Status(code) => Some(xml(code, "<errors/>")),
        Trouble::Garbage => Some(HttpResponse::Created().body("<html><p>We'll be back")),
        Trouble::Slow(time) => {
            tokio::time::sleep(time).await;
            None
        }
    }
}

fn unauthorized() -> HttpResponse {
    xml(401, "<errors><error code=\"1001\"/></errors>")
}

async fn whoami(req: HttpRequest, state: Shared) -> HttpResponse {
    let token = header(&req, "x-plex-token");
    let who = {
        let state = state.lock().unwrap();
        let cloud_only = state.cloud_tokens.get(&token).map(|id| (id.clone(), false));
        cloud_only.or_else(|| person_of(&state, &token))
    };
    let Some((id, switched)) = who else {
        return unauthorized();
    };
    let step = if switched { "whoami" } else { "owner" };
    if let Some(answer) = troubled(&state, step).await {
        return answer;
    }
    let mut state = state.lock().unwrap();
    state.calls.push(format!("whoami {token}"));
    state
        .devices
        .insert(header(&req, "x-plex-client-identifier"));
    let id = state.whoami.clone().filter(|_| switched).unwrap_or(id);
    let name = state
        .people
        .iter()
        .find(|p| p.id == id)
        .map_or("?", |p| p.name);
    xml(
        200,
        format!(r#"<user id="{id}" title="{name}" username="{name}"/>"#),
    )
}

async fn users(req: HttpRequest, state: Shared) -> HttpResponse {
    if let Some(answer) = troubled(&state, "users").await {
        return answer;
    }
    let mut state = state.lock().unwrap();
    if !state.tokens.contains_key(&header(&req, "x-plex-token")) {
        return unauthorized();
    }
    state.calls.push("users".into());
    state
        .devices
        .insert(header(&req, "x-plex-client-identifier"));
    let mut list = String::new();
    for p in state.people.iter().filter(|_| state.home_listed) {
        // Everybody but the owner is a managed ("restricted") profile, PIN or not.
        let _ = write!(
            list,
            r#"<User id="{}" admin="{}" restricted="{}" protected="{}" title="{}" username=""/>"#,
            p.id,
            u8::from(p.id == ANA),
            u8::from(p.id != ANA),
            u8::from(p.pin),
            p.name
        );
    }
    xml(200, format!("<MediaContainer>{list}</MediaContainer>"))
}

async fn switch(req: HttpRequest, state: Shared, id: web::Path<String>) -> HttpResponse {
    if let Some(answer) = troubled(&state, "switch").await {
        return answer;
    }
    let mut state = state.lock().unwrap();
    if !state.tokens.contains_key(&header(&req, "x-plex-token")) {
        return unauthorized();
    }
    state.calls.push(format!("switch {id}"));
    state
        .devices
        .insert(header(&req, "x-plex-client-identifier"));
    xml(
        201,
        format!(r#"<user id="{id}" authenticationToken="cloud-{id}"/>"#),
    )
}

async fn resources(req: HttpRequest, state: Shared) -> HttpResponse {
    if let Some(answer) = troubled(&state, "resources").await {
        return answer;
    }
    let token = header(&req, "x-plex-token");
    let mut state = state.lock().unwrap();
    let Some(id) = token.strip_prefix("cloud-") else {
        return unauthorized();
    };
    state.calls.push(format!("resources {id}"));
    state
        .devices
        .insert(header(&req, "x-plex-client-identifier"));
    let ours = if state.person(id).shared {
        format!(r#"<resource clientIdentifier="{MACHINE}" accessToken="server-{id}"/>"#)
    } else {
        String::new()
    };
    xml(
        200,
        format!(
            r#"<resources><resource clientIdentifier="a-phone"/>
               <resource clientIdentifier="machine-2" accessToken="other"/>{ours}</resources>"#
        ),
    )
}

async fn identity(state: Shared) -> HttpResponse {
    for step in ["server", "identity"] {
        if let Some(answer) = troubled(&state, step).await {
            return answer;
        }
    }
    HttpResponse::Ok().json(json!({ "MediaContainer": { "machineIdentifier": MACHINE } }))
}

/// Who the server takes the caller for.
fn let_in(state: &State, token: &str) -> Option<String> {
    let known = person_of(state, token).filter(|_| !token.starts_with("cloud-"));
    known
        .map(|(id, _)| id)
        .or_else(|| state.open.then(|| ANA.to_string()))
}

async fn sections(req: HttpRequest, state: Shared) -> HttpResponse {
    let token = header(&req, "x-plex-token");
    if let Some(answer) = troubled(&state, "server").await {
        return answer;
    }
    if token.starts_with("server-") {
        if let Some(answer) = troubled(&state, "library").await {
            return answer;
        }
    }
    let mut state = state.lock().unwrap();
    let Some(id) = let_in(&state, &token) else {
        return HttpResponse::Unauthorized().finish();
    };
    state.calls.push(format!("sections {token}"));
    let kind = |key: &str| if key == "1" { "movie" } else { "show" };
    // Music comes with every library, and first, as nothing that cue should count.
    let mut dirs = vec![json!({ "key": "9", "type": "artist" })];
    for key in state.person(&id).libraries.iter().rev() {
        dirs.push(json!({ "key": key, "type": kind(key) }));
    }
    HttpResponse::Ok().json(json!({ "MediaContainer": { "Directory": dirs } }))
}

async fn titles(req: HttpRequest, state: Shared, key: web::Path<String>) -> HttpResponse {
    let token = header(&req, "x-plex-token");
    let mut state = state.lock().unwrap();
    let Some(id) = let_in(&state, &token) else {
        return HttpResponse::Unauthorized().finish();
    };
    state.calls.push(format!("list {token} {key}"));
    let person = state.person(&id).clone();
    let guid = |imdb: &str| json!([{ "id": format!("imdb://{imdb}") }]);
    let list: Vec<Value> = if key.as_str() == "1" {
        let film = |(imdb, played): &(&str, i64)| {
            json!({ "type": "movie", "title": imdb, "year": 2020, "ratingKey": imdb,
                    "viewCount": played, "lastViewedAt": 60, "Guid": guid(imdb) })
        };
        person.films.iter().map(film).collect()
    } else {
        let show = |(imdb, played, episodes): &(&str, i64, i64)| {
            json!({ "type": "show", "title": imdb, "year": 2020, "ratingKey": imdb,
                    "leafCount": episodes, "viewedLeafCount": played, "lastViewedAt": 60,
                    "Guid": guid(imdb) })
        };
        person.shows.iter().map(show).collect()
    };
    HttpResponse::Ok().json(json!({ "MediaContainer": { "Metadata": list } }))
}
