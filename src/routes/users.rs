//! Managing the people who use cue. Admins only, on the server too.

use actix_web::http::StatusCode;
use actix_web::{web, HttpResponse};
use serde::Deserialize;
use sqlx::SqlitePool;

use super::connections::{anilist_of, plex_of};
use super::session::{account_refusal, failed, new_credentials, Credentials};
use crate::auth::{hash_password, refusal, valid_password, Admin};
use crate::db::connections;
use crate::db::users::{self, AccountError, UserId};
use crate::sync::people::People;

#[derive(Deserialize)]
pub struct NewPassword {
    password: String,
}

#[derive(Deserialize)]
pub struct AdminFlag {
    admin: bool,
}

fn done(what: &str, result: Result<(), AccountError>) -> HttpResponse {
    match result {
        Ok(()) => HttpResponse::NoContent().finish(),
        Err(e) => account_refusal(what, e),
    }
}

/// `GET /api/users`: everybody, oldest account first.
pub async fn list(
    _: Admin,
    pool: web::Data<SqlitePool>,
    people: web::Data<People>,
) -> HttpResponse {
    let read = async { anyhow::Ok((users::list(&pool).await?, connections::all(&pool).await?)) };
    match read.await {
        Ok((all, links)) => HttpResponse::Ok().json(
            all.iter()
                .map(|p| {
                    serde_json::json!({
                        "id": p.id.0, "name": p.name, "admin": p.is_admin,
                        "plex": plex_of(&links, p.id, people.has_plex()),
                        "anilist": anilist_of(&links, p.id, false),
                    })
                })
                .collect::<Vec<_>>(),
        ),
        Err(e) => failed("listing people", &e),
    }
}

/// `POST /api/users`: add somebody, with a first password they will have to replace.
pub async fn add(
    _: Admin,
    pool: web::Data<SqlitePool>,
    body: web::Json<Credentials>,
) -> HttpResponse {
    let (name, hash) = match new_credentials(body.into_inner()).await {
        Ok(new) => new,
        Err(resp) => return *resp,
    };
    match users::create(&pool, &name, &hash).await {
        Ok(id) => HttpResponse::Created()
            .json(serde_json::json!({ "id": id.0, "name": name, "admin": false })),
        Err(e) => account_refusal("adding a person", e),
    }
}

/// `PUT /api/users/{id}/password`: give somebody else a new first password, which signs
/// them out everywhere.
pub async fn reset_password(
    admin: Admin,
    pool: web::Data<SqlitePool>,
    path: web::Path<i64>,
    body: web::Json<NewPassword>,
) -> HttpResponse {
    let id = UserId(path.into_inner());
    if id == admin.0.id {
        // That page asks for the current password; this one would let anybody at an
        // unlocked screen take the account.
        return refusal(StatusCode::CONFLICT, "use_password_change");
    }
    let password = body.into_inner().password;
    if !valid_password(&password) {
        return refusal(StatusCode::BAD_REQUEST, "invalid_password");
    }
    let hash = match hash_password(password).await {
        Ok(hash) => hash,
        Err(e) => return failed("resetting a password", &e),
    };
    done(
        "resetting a password",
        users::reset_password(&pool, id, &hash).await,
    )
}

/// `PUT /api/users/{id}/admin`: make somebody an admin, or not.
pub async fn set_admin(
    _: Admin,
    pool: web::Data<SqlitePool>,
    path: web::Path<i64>,
    body: web::Json<AdminFlag>,
) -> HttpResponse {
    let id = UserId(path.into_inner());
    done(
        "changing an admin",
        users::set_admin(&pool, id, body.admin).await,
    )
}

/// `DELETE /api/users/{id}`: remove somebody, with their ratings and statuses.
pub async fn remove(_: Admin, pool: web::Data<SqlitePool>, path: web::Path<i64>) -> HttpResponse {
    done(
        "removing a person",
        users::remove(&pool, UserId(path.into_inner())).await,
    )
}
