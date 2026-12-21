//! Connections through the real routes, with a stand-in Plex and `AniList`.

use actix_web::http::Method;
use serde_json::{json, Value};

use super::accounts_tests::{read, request, Answer, Header};
use super::*;
use crate::auth::testing::sign_in;
use crate::db::motn_meta::now_unix;
use crate::db::users::{self, UserId};
use crate::routes::session::Throttles;
use crate::sync::fake_plex::{Trouble, ANA, BO};
use crate::sync::people::testing::World;
use actix_web::{test, App};

const A: UserId = UserId::OWNER;
const B: UserId = UserId(2);
const DAY: i64 = 86_400;
const NOTHING: [&str; 0] = [];

macro_rules! app {
    ($w:expr, $people:expr) => {
        test::init_service(
            App::new()
                .app_data(web::Data::new($w.pool.clone()))
                .app_data(web::Data::new(Throttles::default()))
                .app_data(web::Data::new($people))
                .configure(crate::routes::configure),
        )
        .await
    };
}

macro_rules! send {
    ($app:expr, $method:ident, $path:expr, $who:expr, $body:expr $(,)?) => {
        read(
            test::call_service(
                $app,
                request(Method::$method, $path, $who, $body).to_request(),
            )
            .await,
        )
        .await
    };
}

/// Ana, an admin, and Bo, who is not, both signed in; and Bo's film in the catalogue.
async fn signed_in(w: &World) -> ([Header; 1], [Header; 1]) {
    users::claim_first(&w.pool, "Ana", "h").await.unwrap();
    sqlx::query(
        "INSERT INTO titles (id, imdb_id, title, year, type) VALUES (1, 'tt1', 'T', 2020, 'movie')",
    )
    .execute(&w.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE users SET must_change = 0")
        .execute(&w.pool)
        .await
        .unwrap();
    ([sign_in(&w.pool, A).await], [sign_in(&w.pool, B).await])
}

fn code(a: &Answer) -> (u16, &str) {
    (a.status, a.body["error"].as_str().unwrap_or_default())
}

#[actix_web::test]
async fn an_admin_connects_somebody_and_only_they_are_fed() {
    let w = World::new().await;
    let app = app!(w, w.people("owner"));
    let (ana, bo) = signed_in(&w).await;

    let r = send!(&app, GET, "/api/plex/profiles", &ana, Value::Null);
    let bos = json!({ "id": BO, "name": "Bo", "pin": false, "main": false, "takenBy": null });
    let anas = json!({ "id": ANA, "name": "Ana", "pin": false, "main": true, "takenBy": 1 });
    assert_eq!((r.status, &r.body[0], &r.body[1]), (200, &anas, &bos));
    let path = "/api/users/2/plex";
    let r = send!(&app, PUT, path, &ana, json!({ "profile": BO }));
    assert_eq!((r.status, r.body), (200, json!({ "films": 1, "shows": 0 })));
    for (who, status) in [(&ana, "unseen"), (&bo, "watched")] {
        let list = send!(&app, GET, "/api/catalogue", who, Value::Null);
        assert_eq!(list.body[0]["status"], status);
    }
    let mine = send!(&app, GET, "/api/connections", &bo, Value::Null);
    assert_eq!(mine.body["plexAvailable"], true);
    assert_eq!(mine.body["plex"]["label"], "Bo");
    assert!(mine.body["plex"]["readAt"].is_i64());
    assert_eq!(mine.body["plex"]["error"], Value::Null);
    assert_eq!(mine.body["anilist"], Value::Null);

    // Read again, with a film more.
    w.plex.set(|f| f.person(BO).films.push(("tt5", 1)));
    let r = send!(&app, PUT, path, &ana, json!({ "profile": null }));
    assert_eq!(r.body, json!({ "films": 2, "shows": 0 }));

    // Bo may leave without an admin, and leaving twice is fine.
    for _ in 0..2 {
        let r = send!(&app, DELETE, "/api/connections/plex", &bo, Value::Null);
        assert_eq!(r.status, 204);
    }
    let list = send!(&app, GET, "/api/catalogue", &bo, Value::Null);
    assert_eq!(list.body[0]["status"], "unseen");
    let r = send!(&app, PUT, path, &ana, json!({ "profile": null }));
    assert_eq!(code(&r), (409, "not_connected"));
    send!(&app, PUT, path, &ana, json!({ "profile": BO }));
    let r = send!(&app, DELETE, path, &ana, Value::Null);
    assert_eq!(r.status, 204);
    let mine = send!(&app, GET, "/api/connections", &bo, Value::Null);
    assert_eq!(mine.body["plex"], Value::Null);
}

#[actix_web::test]
async fn an_anilist_name_is_its_owners_to_see() {
    let w = World::new().await;
    w.lists
        .list("bobs-list", 8, &[(1, "COMPLETED", 60), (2, "CURRENT", 0)]);
    let app = app!(w, w.people("owner"));
    let (ana, bo) = signed_in(&w).await;
    let path = "/api/connections/anilist";
    let r = send!(&app, PUT, path, &bo, json!({ "name": " bobs-list " }));
    assert_eq!(
        (r.status, r.body),
        (200, json!({ "titles": 2, "scores": 1 }))
    );
    let mine = send!(&app, GET, "/api/connections", &bo, Value::Null);
    assert_eq!(mine.body["anilist"]["label"], "bobs-list");
    let anas = send!(&app, GET, "/api/connections", &ana, Value::Null);
    assert_eq!(anas.body["anilist"], Value::Null);
    assert_eq!(anas.body["plex"]["label"], "Main profile");

    w.lists
        .set(|s| s.broken = Some((500, "bobs-list is broken")));
    w.people("owner").sync_all().await;
    let everybody = send!(&app, GET, "/api/users", &ana, Value::Null);
    let bos = &everybody.body[1]["anilist"];
    assert_eq!(bos["error"], "anilist_down");
    assert!(!everybody.body.to_string().contains("bobs-list"));
    assert_eq!(everybody.body[0]["plex"]["label"], "Main profile");

    for (name, refused) in [
        ("nobody", (409, "anilist_down")),
        ("  ", (400, "invalid_name")),
    ] {
        let r = send!(&app, PUT, path, &bo, json!({ "name": name }));
        assert_eq!(code(&r), refused);
    }
    w.lists.set(|s| s.broken = None);
    let r = send!(&app, PUT, path, &bo, json!({ "name": "nobody" }));
    assert_eq!(code(&r), (409, "no_such_list"));
    // Refused, so the old one stays.
    let mine = send!(&app, GET, "/api/connections", &bo, Value::Null);
    assert_eq!(mine.body["anilist"]["label"], "bobs-list");
    let r = send!(&app, DELETE, path, &bo, Value::Null);
    assert_eq!(r.status, 204);
    let mine = send!(&app, GET, "/api/connections", &bo, Value::Null);
    assert_eq!(mine.body["anilist"], Value::Null);
}

#[actix_web::test]
async fn a_refusal_says_why_and_changes_nothing() {
    let w = World::new().await;
    let app = app!(w, w.people("owner"));
    let (ana, _) = signed_in(&w).await;
    let (bos, cys) = ("/api/users/2/plex", "/api/users/3/plex");
    send!(&app, PUT, bos, &ana, json!({ "profile": BO }));
    let before = w.rows(B).await;
    let taken = send!(&app, PUT, cys, &ana, json!({ "profile": BO }));
    assert_eq!(code(&taken), (409, "profile_taken"));
    let nobody = send!(
        &app,
        PUT,
        "/api/users/9/plex",
        &ana,
        json!({ "profile": "103" })
    );
    assert_eq!(code(&nobody), (404, "not_found"));
    let gone = send!(&app, PUT, bos, &ana, json!({ "profile": "999" }));
    assert_eq!(code(&gone), (409, "profile_gone"));
    w.plex.set(|f| f.trouble("switch", Trouble::Status(500)));
    let down = send!(&app, PUT, bos, &ana, json!({ "profile": "103" }));
    assert_eq!(code(&down), (409, "plex_tv"));
    let odd = send!(&app, PUT, bos, &ana, json!({ "profile": 7 }));
    assert_eq!(code(&odd), (400, "invalid_body"));
    assert_eq!(w.rows(B).await, before);

    let app = app!(w, w.people_without_plex());
    for (method, path, body) in [
        (Method::GET, "/api/plex/profiles", Value::Null),
        (Method::PUT, bos, json!({ "profile": BO })),
    ] {
        let r = test::call_service(&app, request(method, path, &ana, body).to_request());
        assert_eq!(code(&read(r.await).await), (409, "plex_not_set_up"));
    }
    // What was never used is not shown; what was, can still be removed.
    let mine = send!(&app, GET, "/api/connections", &ana, Value::Null);
    let nothing = json!({ "plexAvailable": false, "plex": null, "anilist": null });
    assert_eq!(mine.body, nothing);
    let all = send!(&app, GET, "/api/users", &ana, Value::Null);
    assert_eq!(all.body[0]["plex"], Value::Null);
    assert_eq!(all.body[1]["plex"]["label"], "Bo");
    assert_eq!(send!(&app, DELETE, bos, &ana, Value::Null).status, 204);
    assert_eq!(w.rows(B).await, NOTHING);
}

#[actix_web::test]
async fn removing_the_first_account_frees_the_main_profile() {
    let w = World::new().await;
    let app = app!(w, w.people("owner"));
    let (ana, bo) = signed_in(&w).await;
    let only = send!(&app, DELETE, "/api/users/1", &ana, Value::Null);
    assert_eq!(code(&only), (409, "last_admin"));
    w.night("owner").await;
    assert_ne!(w.rows(A).await, NOTHING);
    users::set_admin(&w.pool, B, true).await.unwrap();
    let r = send!(&app, DELETE, "/api/users/1", &bo, Value::Null);
    assert_eq!(r.status, 204);
    assert_eq!(w.rows(A).await, NOTHING);

    // Its sessions are over, and nobody can make a "first" account again.
    let r = send!(&app, GET, "/api/session", &ana, Value::Null);
    assert_eq!((r.status, &r.body["setupNeeded"]), (401, &json!(false)));
    let eve = json!({ "name": "Eve", "password": "a long password" });
    let r = send!(&app, POST, "/api/setup", &[], eve);
    assert_eq!(code(&r), (409, "already_set_up"));

    w.night("owner").await;
    for user in [A, B] {
        assert_eq!(w.rows(user).await, NOTHING, "nobody has that profile");
    }
    let r = send!(
        &app,
        PUT,
        "/api/users/2/plex",
        &bo,
        json!({ "profile": ANA })
    );
    assert_eq!(r.body, json!({ "films": 1, "shows": 1 }));
}

#[actix_web::test]
async fn the_header_is_told_after_three_days() {
    let w = World::new().await;
    let app = app!(w, w.people("owner"));
    let (ana, bo) = signed_in(&w).await;
    for (age, attention) in [(3 * DAY - 3_600, false), (3 * DAY, true)] {
        sqlx::query("UPDATE connections SET error = 'plex_tv', failing_since = ?")
            .bind(now_unix() - age)
            .execute(&w.pool)
            .await
            .unwrap();
        for (who, expected) in [(&ana, attention), (&bo, false)] {
            let r = send!(&app, GET, "/api/session", who, Value::Null);
            assert_eq!(r.body["attention"], expected, "{age}");
        }
    }
}
