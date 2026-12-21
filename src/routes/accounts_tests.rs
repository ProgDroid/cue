//! Signing in, and two people using the real routes at once.

use std::sync::Arc;

use actix_web::dev::ServiceResponse;
use actix_web::http::{Method, StatusCode};
use actix_web::{body::MessageBody, test, web, App, HttpResponse};
use serde_json::{json, Value};
use sqlx::SqlitePool;

use crate::auth::testing::sign_in;
use crate::db::{embeddings, init_pool, motn_meta::now_unix, users, users::UserId};
use crate::routes::{self, session::Throttles};
use crate::services::embeddings::EMBED_MODEL;
use crate::services::for_you::ForYouService;
use crate::sync::people::People;
use crate::sync::{run_sync, CatalogueSource, Fetched, SyncRunner, WatchRecord};

const A: UserId = UserId::OWNER;
const B: UserId = UserId(2);
const PASSWORD: &str = "a long password";

async fn fresh_pool() -> (SqlitePool, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("test.db");
    let url = format!("sqlite:{}", db.to_string_lossy().replace('\\', "/"));
    (init_pool(&url).await.unwrap(), dir)
}

/// The whole app on a database, as `main` assembles it.
macro_rules! app {
    ($pool:expr) => {{
        let runner = SyncRunner::new($pool.clone(), vec![], None, None, None, None);
        test::init_service(
            App::new()
                .app_data(web::Data::new($pool.clone()))
                .app_data(web::Data::new(Throttles::default()))
                .app_data(web::Data::new(Arc::new(ForYouService::default())))
                .app_data(web::Data::new(runner))
                .app_data(web::Data::new(People::new(
                    $pool.clone(),
                    ".".into(),
                    None,
                    None,
                )))
                .configure(routes::configure)
                .default_service(web::to(|| async {
                    HttpResponse::Ok().body("the app page")
                })),
        )
        .await
    }};
}

/// An answer: status, `Set-Cookie`, `Cache-Control`, `Location` and body.
pub(super) struct Answer {
    pub(super) status: u16,
    cookie: Option<String>,
    cache: Option<String>,
    location: Option<String>,
    pub(super) body: Value,
}

impl Answer {
    /// The `Cookie` header a browser would send back.
    fn session(&self) -> (&'static str, String) {
        let set = self.cookie.as_deref().expect("a Set-Cookie header");
        ("cookie", set.split(';').next().unwrap().to_string())
    }
}

pub(super) type Header = (&'static str, String);

pub(super) fn request(
    method: Method,
    path: &str,
    headers: &[Header],
    body: Value,
) -> test::TestRequest {
    let mut req = test::TestRequest::default().method(method).uri(path);
    for h in headers {
        req = req.insert_header(h.clone());
    }
    match body {
        Value::Null => req,
        Value::String(text) => req.set_payload(text),
        json => req.set_json(json),
    }
}

#[allow(clippy::future_not_send)] // actix test responses are !Send
pub(super) async fn read<B: MessageBody>(resp: ServiceResponse<B>) -> Answer {
    let header = |name: &str| {
        let value = resp.headers().get(name)?;
        Some(value.to_str().unwrap().to_string())
    };
    let (cookie, cache, location) = (
        header("set-cookie"),
        header("cache-control"),
        header("location"),
    );
    let status = resp.status().as_u16();
    let bytes = test::read_body(resp).await;
    Answer {
        status,
        cookie,
        cache,
        location,
        body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    }
}

/// A macro because the type of a test app cannot be written down here.
macro_rules! send {
    ($app:expr, $method:expr, $path:expr, $headers:expr, $body:expr $(,)?) => {
        read(test::call_service($app, request($method, $path, $headers, $body).to_request()).await)
    };
}

/// Every route but the three open ones.
const CLOSED: [(Method, &str); 33] = [
    (Method::GET, "/api/session"),
    (Method::DELETE, "/api/session"),
    (Method::DELETE, "/api/sessions"),
    (Method::PUT, "/api/password"),
    (Method::GET, "/api/catalogue"),
    (Method::GET, "/api/titles/1"),
    (Method::GET, "/api/for-you"),
    (Method::POST, "/api/ask"),
    (Method::POST, "/api/ask/similar"),
    (Method::POST, "/api/ask/refine"),
    (Method::POST, "/api/sync"),
    (Method::GET, "/api/sync/status"),
    (Method::PUT, "/api/titles/1/rating"),
    (Method::DELETE, "/api/titles/1/rating"),
    (Method::PUT, "/api/titles/1/status"),
    (Method::GET, "/api/titles/1/watch/plex"),
    (Method::GET, "/api/titles/1/poster"),
    (Method::GET, "/api/titles/1/backdrop"),
    (Method::POST, "/api/import/ratings"),
    (Method::GET, "/api/users"),
    (Method::POST, "/api/users"),
    (Method::PUT, "/api/users/2/password"),
    (Method::PUT, "/api/users/2/admin"),
    (Method::DELETE, "/api/users/2"),
    (Method::PUT, "/api/users/2/plex"),
    (Method::DELETE, "/api/users/2/plex"),
    (Method::GET, "/api/plex/profiles"),
    (Method::GET, "/api/connections"),
    (Method::DELETE, "/api/connections/plex"),
    (Method::PUT, "/api/connections/anilist"),
    (Method::DELETE, "/api/connections/anilist"),
    // Not routes at all, and the open ones under other methods.
    (Method::GET, "/api/nonsense"),
    (Method::GET, "/api/setup"),
];

#[actix_web::test]
async fn every_route_needs_a_session() {
    let (pool, _dir) = fresh_pool().await;
    let app = app!(pool);
    let expired = sign_in(&pool, A).await;
    sqlx::query("UPDATE sessions SET last_used = ?")
        .bind(now_unix() - 91 * 86_400)
        .execute(&pool)
        .await
        .unwrap();
    let made_up = ("cookie", format!("cue_session={}", "0".repeat(64)));
    for headers in [vec![], vec![made_up], vec![expired]] {
        for (method, path) in CLOSED {
            let a = send!(&app, method.clone(), path, &headers, Value::Null).await;
            assert_eq!(a.status, 401, "{method} {path} {headers:?}");
            assert_eq!(
                a.body,
                json!({ "error": "signed_out", "setupNeeded": false }),
                "{method} {path}"
            );
        }
    }
    let health = send!(&app, Method::GET, "/api/health", &[], Value::Null).await;
    assert_eq!(health.status, 200);
}

#[actix_web::test]
async fn the_table_above_names_real_routes() {
    let (pool, _dir) = fresh_pool().await;
    seed_titles(&pool).await;
    let app = app!(pool);
    for (method, path) in CLOSED {
        // A new session each time: two of these end it.
        let auth = sign_in(&pool, A).await;
        sign_in(&pool, B).await;
        let a = send!(&app, method.clone(), path, &[auth], Value::Null).await;
        let known = !["/api/nonsense", "/api/setup"].contains(&path);
        if known {
            assert!(![404, 405].contains(&a.status), "{method} {path}");
        } else if path == "/api/nonsense" {
            assert_eq!(a.status, 404, "not the app page");
        }
        assert_ne!(a.status, 401, "{method} {path}");
    }
}

#[actix_web::test]
async fn a_broken_database_is_an_error_and_not_a_sign_out() {
    let (pool, _dir) = fresh_pool().await;
    let app = app!(pool);
    let auth = sign_in(&pool, A).await;
    sqlx::query("DROP TABLE sessions")
        .execute(&pool)
        .await
        .unwrap();
    let a = send!(&app, Method::GET, "/api/session", &[auth], Value::Null).await;
    assert_eq!(a.status, 500);
}

#[actix_web::test]
async fn a_link_opened_after_the_session_ended_leads_to_the_start_page() {
    let (pool, _dir) = fresh_pool().await;
    let app = app!(pool);
    let html = ("accept", "text/html,application/xhtml+xml".to_string());
    let path = "/api/titles/1/watch/plex";
    let a = send!(&app, Method::GET, path, &[html], Value::Null).await;
    assert_eq!((a.status, a.location.as_deref()), (303, Some("/")));
}

/// tt1 to tt3 along one direction, tt5 to tt7 along another, tt8 and tt9 near each.
async fn seed_titles(pool: &SqlitePool) {
    for (n, v) in [
        (1, [1.0, 0.0]),
        (2, [0.9, 0.1]),
        (3, [0.9, -0.1]),
        (5, [0.0, 1.0]),
        (6, [0.1, 0.9]),
        (7, [-0.1, 0.9]),
        (8, [0.8, 0.1]),
        (9, [0.1, 0.8]),
    ] {
        sqlx::query(
            "INSERT INTO titles (id, imdb_id, title, year, type) VALUES (?, ?, 'T', 2020, 'movie')",
        )
        .bind(n)
        .bind(format!("tt{n}"))
        .execute(pool)
        .await
        .unwrap();
        embeddings::upsert(pool, n, &v, EMBED_MODEL).await.unwrap();
    }
}

#[actix_web::test]
async fn every_personal_route_answers_for_the_caller_only() {
    let (pool, _dir) = fresh_pool().await;
    seed_titles(&pool).await;
    let app = app!(pool);
    let a = [sign_in(&pool, A).await];
    let b = [sign_in(&pool, B).await];

    let csv = |ids: [i64; 3]| {
        ids.iter().fold("Const,Your Rating\n".to_string(), |s, n| {
            s + &format!("tt{n},9\n")
        })
    };
    for (who, ids) in [(&a, [1, 2, 3]), (&b, [5, 6, 7])] {
        let r = send!(
            &app,
            Method::POST,
            "/api/import/ratings",
            who,
            Value::String(csv(ids)),
        )
        .await;
        assert_eq!((r.status, &r.body["imported"]), (200, &json!(3)));
    }
    // The same title, marked and rated by both. Each answer carries the caller's status.
    for (who, rating, status) in [(&a, 8, "watched"), (&b, 3, "in_progress")] {
        for (path, body) in [
            ("/api/titles/8/status", json!({ "status": status })),
            ("/api/titles/8/rating", json!({ "rating": rating })),
        ] {
            let r = send!(&app, Method::PUT, path, who, body).await;
            assert_eq!((r.status, &r.body["status"]), (200, &json!(status)));
        }
    }
    for (who, own, rating, status, next) in [
        (&a, [1, 2, 3], 8, "watched", [9, 5]),
        (&b, [5, 6, 7], 3, "in_progress", [9, 1]),
    ] {
        let list = send!(&app, Method::GET, "/api/catalogue", who, Value::Null).await;
        let rated: Vec<(i64, i64)> = list
            .body
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| Some((t["id"].as_i64()?, t["rating"].as_i64()?)))
            .collect();
        let mut expected: Vec<(i64, i64)> = own.map(|id| (id, 9)).into();
        expected.push((8, rating));
        assert_eq!(rated, expected);
        let title = send!(&app, Method::GET, "/api/titles/8", who, Value::Null).await;
        assert_eq!(title.body["rating"], rating);
        assert_eq!(title.body["status"], status);
        let for_you = send!(&app, Method::GET, "/api/for-you", who, Value::Null).await;
        let ids: Vec<i64> = serde_json::from_value(for_you.body["ids"].clone()).unwrap();
        for id in next {
            assert!(ids.contains(&id), "{id} in {ids:?}");
        }
        for id in own {
            assert!(!ids.contains(&id), "{id} in {ids:?}");
        }
    }
    // B clears a rating and A keeps theirs.
    let path = "/api/titles/8/rating";
    let r = send!(&app, Method::DELETE, path, &b, Value::Null).await;
    assert_eq!((r.status, &r.body["rating"]), (200, &Value::Null));
    assert_eq!(r.body["status"], "in_progress");
    let title = send!(&app, Method::GET, "/api/titles/8", &a, Value::Null).await;
    assert_eq!(title.body["rating"], 8);
}

fn login(name: &str, password: &str) -> Value {
    json!({ "name": name, "password": password })
}

#[actix_web::test]
async fn the_first_visitor_makes_the_first_account_and_nobody_else_can() {
    let (pool, _dir) = fresh_pool().await;
    let app = app!(pool);
    let before = send!(&app, Method::GET, "/api/session", &[], Value::Null).await;
    assert_eq!(before.body["setupNeeded"], true);

    for (name, password, error) in [
        ("  ", PASSWORD, "invalid_name"),
        ("Ana", "too short", "invalid_password"),
    ] {
        let r = send!(&app, Method::POST, "/api/setup", &[], login(name, password)).await;
        assert_eq!((r.status, &r.body["error"]), (400, &json!(error)));
        assert_eq!(r.cookie, None);
    }
    let made = send!(
        &app,
        Method::POST,
        "/api/setup",
        &[],
        login(" Ana ", PASSWORD),
    )
    .await;
    let ana = json!({ "id": 1, "name": "Ana", "admin": true, "mustChange": false });
    assert_eq!((made.status, &made.body), (200, &ana));
    let me = [made.session()];
    let shown = send!(&app, Method::GET, "/api/session", &me, Value::Null).await;
    let mut expected = ana.clone();
    expected["attention"] = false.into();
    assert_eq!(shown.body, expected);

    let again = send!(
        &app,
        Method::POST,
        "/api/setup",
        &[],
        login("Eve", PASSWORD),
    )
    .await;
    assert_eq!(
        (again.status, &again.body["error"]),
        (409, &json!("already_set_up"))
    );
    let after = send!(&app, Method::GET, "/api/session", &[], Value::Null).await;
    assert_eq!(after.body["setupNeeded"], false);
}

/// Ana, the first account, and Bo, both with `PASSWORD`.
async fn ana_and_bo(pool: &SqlitePool) {
    let hash = crate::auth::hash_password(PASSWORD.into()).await.unwrap();
    users::claim_first(pool, "Ana", &hash).await.unwrap();
    users::create(pool, "Bo", &hash).await.unwrap();
    sqlx::query("UPDATE users SET must_change = 0")
        .execute(pool)
        .await
        .unwrap();
}

#[actix_web::test]
async fn signing_in_and_out_here_and_everywhere() {
    let (pool, _dir) = fresh_pool().await;
    ana_and_bo(&pool).await;
    let app = app!(pool);
    let path = "/api/session";
    for (name, password) in [("Ana", "wrong password"), ("Eve", PASSWORD), ("", PASSWORD)] {
        let r = send!(&app, Method::POST, path, &[], login(name, password)).await;
        assert_eq!((r.status, r.body), (401, json!({ "error": "wrong_login" })));
        assert_eq!(r.cookie, None);
    }
    let mut devices = Vec::new();
    for name in ["ana", "ANA", "Ana", "Bo"] {
        let r = send!(&app, Method::POST, path, &[], login(name, PASSWORD)).await;
        assert_eq!(r.status, 200, "{name}");
        devices.push([r.session()]);
    }
    let status = |i: usize| {
        let (app, device) = (&app, &devices[i]);
        async move {
            send!(app, Method::GET, path, device, Value::Null)
                .await
                .status
        }
    };
    let out = send!(&app, Method::DELETE, path, &devices[0], Value::Null).await;
    assert_eq!(out.status, 204);
    assert!(out.cookie.unwrap().starts_with("cue_session=; "));
    assert_eq!(
        [
            status(0).await,
            status(1).await,
            status(2).await,
            status(3).await
        ],
        [401, 200, 200, 200]
    );
    let out = send!(
        &app,
        Method::DELETE,
        "/api/sessions",
        &devices[1],
        Value::Null,
    )
    .await;
    assert_eq!(out.status, 204);
    assert_eq!(
        [status(1).await, status(2).await, status(3).await],
        [401, 401, 200]
    );
}

#[actix_web::test]
async fn the_sixth_wrong_password_has_to_wait_but_only_at_the_sign_in_page() {
    let (pool, _dir) = fresh_pool().await;
    ana_and_bo(&pool).await;
    let app = app!(pool);
    let path = "/api/session";
    let mine = send!(&app, Method::POST, path, &[], login("Ana", PASSWORD)).await;
    let mine = [mine.session()];
    for n in 1..=5 {
        let r = send!(&app, Method::POST, path, &[], login("ana", "guess")).await;
        assert_eq!(r.status, 401, "try {n}");
    }
    // Even with the right password, and however the name is written.
    let r = send!(&app, Method::POST, path, &[], login("ANA ", PASSWORD)).await;
    assert_eq!((r.status, &r.body["error"]), (429, &json!("slow_down")));
    let wait = r.body["retryAfter"].as_i64().unwrap();
    assert!((1..=2).contains(&wait), "{wait}");
    // Bo, and Ana's own device, notice nothing.
    let bo = send!(&app, Method::POST, path, &[], login("Bo", PASSWORD)).await;
    assert_eq!(bo.status, 200);
    let change = json!({ "current": PASSWORD, "new": "another long one" });
    let r = send!(&app, Method::PUT, "/api/password", &mine, change).await;
    assert_eq!(r.status, 200);

    // Guessing the current password from a signed-in device is slowed down as well.
    let guess = json!({ "current": "guess", "new": "yet another long one" });
    for n in 1..=5 {
        let r = send!(&app, Method::PUT, "/api/password", &mine, guess.clone()).await;
        assert_eq!(
            (r.status, r.body),
            (403, json!({ "error": "wrong_password" })),
            "try {n}"
        );
    }
    let r = send!(&app, Method::PUT, "/api/password", &mine, guess).await;
    assert_eq!(r.status, 429);
}

#[actix_web::test]
async fn a_first_password_must_be_changed_before_anything_else() {
    let (pool, _dir) = fresh_pool().await;
    ana_and_bo(&pool).await;
    sqlx::query("UPDATE users SET must_change = 1 WHERE name = 'Bo'")
        .execute(&pool)
        .await
        .unwrap();
    let app = app!(pool);
    let path = "/api/session";
    let here = send!(&app, Method::POST, path, &[], login("Bo", PASSWORD)).await;
    assert_eq!(here.body["mustChange"], true);
    let here = [here.session()];
    let elsewhere = send!(&app, Method::POST, path, &[], login("Bo", PASSWORD)).await;
    let elsewhere = [elsewhere.session()];

    for (method, closed) in CLOSED {
        if [path, "/api/password"].contains(&closed) {
            continue;
        }
        let r = send!(&app, method.clone(), closed, &here, Value::Null).await;
        assert_eq!(
            (r.status, r.body),
            (403, json!({ "error": "password_change_required" })),
            "{method} {closed}"
        );
    }
    let put = |current: &str, new: &str| json!({ "current": current, "new": new });
    for (body, status, error) in [
        (put(PASSWORD, "short"), 400, "invalid_password"),
        (put(PASSWORD, PASSWORD), 400, "same_password"),
        (
            put("not the password", "a brand new one"),
            403,
            "wrong_password",
        ),
    ] {
        let r = send!(&app, Method::PUT, "/api/password", &here, body).await;
        assert_eq!((r.status, &r.body["error"]), (status, &json!(error)));
    }
    let r = send!(
        &app,
        Method::PUT,
        "/api/password",
        &here,
        put(PASSWORD, "a brand new one"),
    )
    .await;
    assert_eq!((r.status, &r.body["mustChange"]), (200, &json!(false)));

    let open = send!(&app, Method::GET, "/api/catalogue", &here, Value::Null).await;
    assert_eq!(open.status, 200);
    let other = send!(&app, Method::GET, path, &elsewhere, Value::Null).await;
    assert_eq!(other.status, 401, "the other device is signed out");
    for (password, status) in [(PASSWORD, 401), ("a brand new one", 200)] {
        let r = send!(&app, Method::POST, path, &[], login("Bo", password)).await;
        assert_eq!(r.status, status, "{password}");
    }
}

/// Tabs share the cookie: a page Ana left open must not act for Bo once Bo signs in.
#[actix_web::test]
async fn a_page_opened_by_somebody_else_is_refused() {
    let (pool, _dir) = fresh_pool().await;
    seed_titles(&pool).await;
    let app = app!(pool);
    let bo = sign_in(&pool, B).await;
    let path = "/api/titles/8/rating";
    for (page_of, status) in [("1", 401), ("nonsense", 401), ("", 401), ("2", 200)] {
        let headers = [bo.clone(), ("x-cue-account", page_of.to_string())];
        let r = send!(&app, Method::PUT, path, &headers, json!({ "rating": 9 })).await;
        assert_eq!(r.status, status, "a page of '{page_of}'");
        if status == 401 {
            assert_eq!(r.body["error"], "signed_out");
            let stored: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_ratings")
                .fetch_one(&pool)
                .await
                .unwrap();
            assert_eq!(stored, 0);
        }
    }
}

#[actix_web::test]
async fn only_an_admin_can_start_a_sync() {
    let (pool, _dir) = fresh_pool().await;
    let app = app!(pool);
    for (user, status) in [(B, 403), (A, 202)] {
        let auth = [sign_in(&pool, user).await];
        let r = send!(&app, Method::POST, "/api/sync", &auth, Value::Null).await;
        assert_eq!(r.status, status, "{user:?}");
        if user == B {
            assert_eq!(r.body, json!({ "error": "admin_only" }));
        }
    }
}

#[actix_web::test]
async fn personal_answers_are_never_cached() {
    let (pool, _dir) = fresh_pool().await;
    let app = app!(pool);
    let auth = [sign_in(&pool, A).await];
    for (path, headers) in [
        ("/api/catalogue", &auth[..]),
        ("/api/catalogue", &[]),
        ("/api/session", &auth[..]),
    ] {
        let r = send!(&app, Method::GET, path, headers, Value::Null).await;
        assert_eq!(r.cache.as_deref(), Some("no-store"), "{path}");
    }
}

#[actix_web::test]
async fn the_cookie_is_secure_only_when_the_browser_used_https() {
    let (pool, _dir) = fresh_pool().await;
    ana_and_bo(&pool).await;
    let app = app!(pool);
    let body = || login("Ana", PASSWORD);
    let proxied = [("x-forwarded-proto", "https".to_string())];
    for (headers, secure) in [(&proxied[..], true), (&[], false)] {
        let r = send!(&app, Method::POST, "/api/session", headers, body()).await;
        assert_eq!(r.cookie.unwrap().ends_with("; Secure"), secure);
    }
}

#[actix_web::test]
async fn a_visit_after_a_day_renews_the_cookie_unless_it_signs_out() {
    let (pool, _dir) = fresh_pool().await;
    let app = app!(pool);
    let auth = [sign_in(&pool, A).await];
    let a_day_passes = || async {
        sqlx::query("UPDATE sessions SET last_used = last_used - 86400")
            .execute(&pool)
            .await
            .unwrap();
    };
    let get = || async { send!(&app, Method::GET, "/api/catalogue", &auth, Value::Null).await };
    assert_eq!(get().await.cookie, None);
    a_day_passes().await;
    let renewed = get().await;
    assert_eq!(renewed.session(), auth[0]);
    assert!(renewed.cookie.unwrap().contains("Max-Age=7776000"));
    assert_eq!(get().await.cookie, None, "once a day is enough");
    a_day_passes().await;
    let out = send!(&app, Method::DELETE, "/api/session", &auth, Value::Null).await;
    assert!(out.cookie.unwrap().contains("Max-Age=0"));
}

struct PlexWithOnePlay;
#[async_trait::async_trait]
impl CatalogueSource for PlexWithOnePlay {
    fn name(&self) -> &'static str {
        "plex"
    }
    fn services(&self) -> &'static [crate::models::Service] {
        &[crate::models::Service::Plex]
    }
    async fn fetch(&self) -> anyhow::Result<Fetched> {
        Ok(Fetched {
            titles: vec![crate::sync::FetchedTitle {
                imdb_id: Some("tt1".into()),
                tmdb_id: None,
                plex_guid: None,
                title: "Heat".into(),
                year: Some(1995),
                kind: crate::models::TitleKind::Movie,
                score: None,
                length: None,
                description: None,
                genres: vec![],
                cast: vec![],
                services: vec![crate::models::Service::Plex],
                plex_rating_key: None,
                links: vec![],
                poster: None,
                backdrop: None,
            }],
            plays: Some(
                vec![WatchRecord {
                    key: "tt1".into(),
                    played: 1,
                    episodes: None,
                    played_at: 60,
                    film: true,
                }]
                .into(),
            ),
        })
    }
}

#[actix_web::test]
async fn plays_synced_before_the_first_account_wait_for_it() {
    let (pool, _dir) = fresh_pool().await;
    let plex: Arc<dyn CatalogueSource> = Arc::new(PlexWithOnePlay);
    run_sync(&pool, &[plex], None).await.unwrap();
    let app = app!(pool);
    let ana = send!(
        &app,
        Method::POST,
        "/api/setup",
        &[],
        login("Ana", PASSWORD),
    )
    .await;
    let bo = sign_in(&pool, B).await;
    for (auth, status) in [(ana.session(), "watched"), (bo, "unseen")] {
        let list = send!(&app, Method::GET, "/api/catalogue", &[auth], Value::Null).await;
        assert_eq!(list.status, StatusCode::OK.as_u16());
        assert_eq!(list.body[0]["status"], status);
    }
}

/// The names, and whether each is an admin, as `GET /api/users` lists them.
fn people(a: &Answer) -> Vec<(i64, String, bool)> {
    let person = |p: &Value| {
        (
            p["id"].as_i64().unwrap(),
            p["name"].as_str().unwrap().to_string(),
            p["admin"].as_bool().unwrap(),
        )
    };
    a.body.as_array().unwrap().iter().map(person).collect()
}

#[actix_web::test]
async fn an_admin_manages_people() {
    let (pool, _dir) = fresh_pool().await;
    ana_and_bo(&pool).await;
    let app = app!(pool);
    let ana = [sign_in(&pool, A).await];
    let bo = [sign_in(&pool, B).await];

    let add = |name: &str, password: &str| login(name, password);
    let r = send!(
        &app,
        Method::POST,
        "/api/users",
        &ana,
        add(" Cy ", PASSWORD)
    )
    .await;
    assert_eq!(
        (r.status, r.body),
        (201, json!({ "id": 3, "name": "Cy", "admin": false }))
    );
    for (body, status, error) in [
        (add("cy", PASSWORD), 409, "name_taken"),
        (add("", PASSWORD), 400, "invalid_name"),
        (add("Di", "short"), 400, "invalid_password"),
    ] {
        let r = send!(&app, Method::POST, "/api/users", &ana, body).await;
        assert_eq!((r.status, &r.body["error"]), (status, &json!(error)));
    }
    let cy = send!(
        &app,
        Method::POST,
        "/api/session",
        &[],
        login("Cy", PASSWORD)
    )
    .await;
    assert_eq!(cy.body["mustChange"], true);

    // A reset signs Bo out and gives a password to replace.
    let path = "/api/users/2/password";
    let new = json!({ "password": "a reset password" });
    let r = send!(&app, Method::PUT, path, &ana, new).await;
    assert_eq!(r.status, 204);
    let r = send!(&app, Method::GET, "/api/session", &bo, Value::Null).await;
    assert_eq!(r.status, 401);
    let bo = login("Bo", "a reset password");
    let r = send!(&app, Method::POST, "/api/session", &[], bo).await;
    assert_eq!((r.status, &r.body["mustChange"]), (200, &json!(true)));

    let yes = || json!({ "admin": true });
    let no = || json!({ "admin": false });
    let new = || json!({ "password": "whatever it is" });
    for (method, path, body, status, error) in [
        (Method::PUT, "/api/users/1/admin", no(), 409, "last_admin"),
        (
            Method::DELETE,
            "/api/users/1",
            Value::Null,
            409,
            "last_admin",
        ),
        (
            Method::PUT,
            "/api/users/1/password",
            new(),
            409,
            "use_password_change",
        ),
        (
            Method::PUT,
            path,
            json!({ "password": "short" }),
            400,
            "invalid_password",
        ),
        (
            Method::PUT,
            "/api/users/2/admin",
            json!({}),
            400,
            "invalid_body",
        ),
        (
            Method::PUT,
            "/api/users/9/password",
            new(),
            404,
            "not_found",
        ),
        (Method::PUT, "/api/users/9/admin", yes(), 404, "not_found"),
        (
            Method::DELETE,
            "/api/users/9",
            Value::Null,
            404,
            "not_found",
        ),
    ] {
        let r = send!(&app, method.clone(), path, &ana, body).await;
        assert_eq!(
            (r.status, &r.body["error"]),
            (status, &json!(error)),
            "{method} {path}"
        );
    }
    let r = send!(&app, Method::PUT, "/api/users/2/admin", &ana, yes()).await;
    assert_eq!(r.status, 204);
    let r = send!(&app, Method::DELETE, "/api/users/3", &ana, Value::Null).await;
    assert_eq!(r.status, 204);
    let r = send!(&app, Method::GET, "/api/users", &ana, Value::Null).await;
    assert_eq!(
        people(&r),
        [(1, "Ana".into(), true), (2, "Bo".into(), true)]
    );
}

#[actix_web::test]
async fn nobody_else_can_manage_people() {
    let (pool, _dir) = fresh_pool().await;
    ana_and_bo(&pool).await;
    let app = app!(pool);
    let bo = [sign_in(&pool, B).await];
    let before = users::list(&pool).await.unwrap();
    let hashes = || sqlx::query_scalar::<_, String>("SELECT password_hash FROM users ORDER BY id");
    let hashes_before = hashes().fetch_all(&pool).await.unwrap();
    for (method, path, body) in [
        (Method::GET, "/api/users", Value::Null),
        (Method::POST, "/api/users", login("Eve", PASSWORD)),
        (
            Method::PUT,
            "/api/users/1/password",
            json!({ "password": PASSWORD }),
        ),
        (
            Method::PUT,
            "/api/users/2/password",
            json!({ "password": PASSWORD }),
        ),
        (Method::PUT, "/api/users/1/admin", json!({ "admin": false })),
        (Method::PUT, "/api/users/2/admin", json!({ "admin": true })),
        (Method::DELETE, "/api/users/1", Value::Null),
        (Method::DELETE, "/api/users/2", Value::Null),
        (Method::GET, "/api/plex/profiles", Value::Null),
        (Method::PUT, "/api/users/2/plex", json!({ "profile": "1" })),
        (Method::DELETE, "/api/users/1/plex", Value::Null),
    ] {
        let r = send!(&app, method.clone(), path, &bo, body).await;
        assert_eq!(
            (r.status, r.body),
            (403, json!({ "error": "admin_only" })),
            "{method} {path}"
        );
    }
    assert_eq!(users::list(&pool).await.unwrap(), before);
    assert_eq!(hashes().fetch_all(&pool).await.unwrap(), hashes_before);
}
