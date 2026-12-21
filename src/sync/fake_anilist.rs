//! A stand-in for `AniList`'s list query, for tests.

// A test server on one thread, where it does not matter.
#![allow(clippy::significant_drop_tightening)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use actix_web::http::StatusCode;
use actix_web::{web, App, HttpResponse, HttpServer};
use serde_json::{json, Value};

/// `AniList`'s id of an anime, its status on the list and its score of 100.
pub type Entry = (i64, &'static str, i64);

#[derive(Default)]
pub struct Lists {
    /// By user name: the id of its owner, and the chunks the list comes in.
    pub by_name: HashMap<&'static str, (i64, Vec<Vec<Entry>>)>,
    /// Answer everything with this instead.
    pub broken: Option<(u16, &'static str)>,
    pub asked: Vec<(String, i64)>,
}

pub struct FakeAniList {
    pub url: String,
    state: Arc<Mutex<Lists>>,
}

impl FakeAniList {
    pub fn start() -> Self {
        let state = Arc::new(Mutex::new(Lists::default()));
        let data = web::Data::from(Arc::clone(&state));
        let server = HttpServer::new(move || {
            App::new()
                .app_data(data.clone())
                .route("/", web::post().to(answer))
        })
        .workers(1)
        .disable_signals()
        .bind("127.0.0.1:0")
        .unwrap();
        let url = format!("http://{}/", server.addrs()[0]);
        actix_web::rt::spawn(server.run());
        Self { url, state }
    }

    pub fn set(&self, change: impl FnOnce(&mut Lists)) {
        change(&mut self.state.lock().unwrap());
    }

    /// Give `name`'s list these entries.
    pub fn list(&self, name: &'static str, owner: i64, entries: &[Entry]) {
        self.set(|s| {
            s.by_name.insert(name, (owner, vec![entries.to_vec()]));
        });
    }
}

async fn answer(body: web::Json<Value>, state: web::Data<Mutex<Lists>>) -> HttpResponse {
    let name = body["variables"]["user"].as_str().unwrap().to_string();
    let chunk = body["variables"]["chunk"].as_i64().unwrap();
    let mut state = state.lock().unwrap();
    state.asked.push((name.clone(), chunk));
    if let Some((status, text)) = state.broken {
        return HttpResponse::build(StatusCode::from_u16(status).unwrap()).body(text);
    }
    assert!(body["query"].as_str().unwrap().contains("user{id}"));
    let Some((owner, chunks)) = state.by_name.get(name.as_str()) else {
        return HttpResponse::NotFound().json(json!({
            "errors": [{ "message": "User not found", "status": 404 }],
            "data": { "MediaListCollection": null },
        }));
    };
    let at = usize::try_from(chunk - 1).unwrap();
    let entries: Vec<Value> = chunks[at]
        .iter()
        .map(|(id, status, score)| {
            json!({ "status": status, "score": score, "updatedAt": 50, "media": {
                "id": id, "format": "TV", "startDate": { "year": 2012 }, "genres": [],
                "title": { "english": format!("Anime {id}"), "romaji": null } } })
        })
        .collect();
    HttpResponse::Ok().json(json!({ "data": { "MediaListCollection": {
        "user": { "id": owner },
        "hasNextChunk": at + 1 < chunks.len(),
        "lists": [{ "entries": entries }],
    } } }))
}
