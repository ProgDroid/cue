//! Connecting people to their Plex profile and `AniList` list.
//!
//! Everybody sets their own `AniList` name. A Plex profile lives in the Plex Home of the
//! server's owner, so an admin picks it, but anybody may disconnect their own.

use actix_web::http::StatusCode;
use actix_web::{web, HttpResponse};
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::SqlitePool;

use super::session::failed;
use crate::auth::{refusal, valid_name, Admin, CurrentUser};
use crate::db::connections::{self, Connection, Source};
use crate::db::users::UserId;
use crate::sync::people::{People, Refused};

#[derive(Deserialize)]
pub struct ListName {
    name: String,
}

#[derive(Deserialize)]
pub struct ProfileChoice {
    /// `null` reads the one already connected again.
    profile: Option<String>,
}

/// The answer when nobody was connected. Never a 502, however much it is another server's
/// fault: some reverse proxies replace that with a page of their own.
fn refused(what: &str, e: Refused) -> HttpResponse {
    let conflict = |code| refusal(StatusCode::CONFLICT, code);
    match e {
        Refused::Problem(p) => conflict(p.code()),
        Refused::Taken => conflict("profile_taken"),
        Refused::Changed => conflict("changed_meanwhile"),
        Refused::NotConnected => conflict("not_connected"),
        Refused::NotSetUp => conflict("plex_not_set_up"),
        Refused::NoSuchUser => refusal(StatusCode::NOT_FOUND, "not_found"),
        Refused::Db(e) => failed(what, &e),
    }
}

/// `person`'s Plex connection as the browser sees it.
pub(super) fn plex_of(links: &[Connection], person: UserId, has_plex: bool) -> Option<Value> {
    let c = find(links, person, Source::Plex)?;
    // Every database starts with account 1 on the main profile, even without a Plex.
    if c.read_at.is_none() && !has_plex {
        return None;
    }
    let label = if c.label.is_empty() {
        "Main profile"
    } else {
        &c.label
    };
    Some(json!({ "label": label, "readAt": c.read_at, "error": c.error }))
}

/// `person`'s `AniList` connection. Whose list it is, is theirs to know.
pub(super) fn anilist_of(links: &[Connection], person: UserId, own: bool) -> Option<Value> {
    let c = find(links, person, Source::Anilist)?;
    let mut shown = json!({ "readAt": c.read_at, "error": c.error });
    if own {
        shown["label"] = json!(c.label);
    }
    Some(shown)
}

fn find(links: &[Connection], person: UserId, source: Source) -> Option<&Connection> {
    links
        .iter()
        .find(|c| c.user == person && c.source == source)
}

/// `GET /api/connections`: what feeds the caller.
pub async fn own(
    user: CurrentUser,
    pool: web::Data<SqlitePool>,
    people: web::Data<People>,
) -> HttpResponse {
    match connections::all(&pool).await {
        Ok(links) => HttpResponse::Ok().json(json!({
            "plexAvailable": people.has_plex(),
            "plex": plex_of(&links, user.id, people.has_plex()),
            "anilist": anilist_of(&links, user.id, true),
        })),
        Err(e) => failed("reading connections", &e),
    }
}

/// `PUT /api/connections/anilist`: follow this list, or read it again.
pub async fn set_anilist(
    user: CurrentUser,
    people: web::Data<People>,
    body: web::Json<ListName>,
) -> HttpResponse {
    let Some(name) = valid_name(&body.name) else {
        return refusal(StatusCode::BAD_REQUEST, "invalid_name");
    };
    match people.connect_anilist(user.id, name).await {
        Ok(n) => HttpResponse::Ok().json(json!({ "titles": n.titles, "scores": n.scores })),
        Err(e) => refused("connecting AniList", e),
    }
}

async fn disconnect(people: &People, user: UserId, source: Source) -> HttpResponse {
    match people.disconnect(user, source).await {
        Ok(()) => HttpResponse::NoContent().finish(),
        Err(e) => failed("disconnecting", &e),
    }
}

/// `DELETE /api/connections/plex`
pub async fn leave_plex(user: CurrentUser, people: web::Data<People>) -> HttpResponse {
    disconnect(&people, user.id, Source::Plex).await
}

/// `DELETE /api/connections/anilist`
pub async fn leave_anilist(user: CurrentUser, people: web::Data<People>) -> HttpResponse {
    disconnect(&people, user.id, Source::Anilist).await
}

/// `GET /api/plex/profiles`: the profiles to choose from, and who has each.
pub async fn profiles(_: Admin, people: web::Data<People>) -> HttpResponse {
    match people.profiles().await {
        Ok(all) => HttpResponse::Ok().json(
            all.iter()
                .map(|(p, user)| {
                    json!({ "id": p.id, "name": p.name, "pin": p.pin, "main": p.main,
                            "takenBy": user.map(|u| u.0) })
                })
                .collect::<Vec<_>>(),
        ),
        Err(e) => refused("listing Plex profiles", e),
    }
}

/// `PUT /api/users/{id}/plex`: feed somebody from this profile, or read theirs again.
pub async fn set_plex(
    _: Admin,
    people: web::Data<People>,
    path: web::Path<i64>,
    body: web::Json<ProfileChoice>,
) -> HttpResponse {
    let user = UserId(path.into_inner());
    match people.connect_plex(user, body.profile.as_deref()).await {
        Ok(n) => HttpResponse::Ok().json(json!({ "films": n.films, "shows": n.shows })),
        Err(e) => refused("connecting Plex", e),
    }
}

/// `DELETE /api/users/{id}/plex`
pub async fn remove_plex(
    _: Admin,
    people: web::Data<People>,
    path: web::Path<i64>,
) -> HttpResponse {
    disconnect(&people, UserId(path.into_inner()), Source::Plex).await
}
