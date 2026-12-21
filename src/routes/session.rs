//! Making the first account, signing in and out, and changing one's own password.

use std::time::Instant;

use actix_web::http::header::SET_COOKIE;
use actix_web::http::StatusCode;
use actix_web::{web, HttpRequest, HttpResponse};
use serde::Deserialize;
use sqlx::SqlitePool;

use crate::auth::{
    clear_cookie, hash_password, is_https, name_key, new_token, refusal, session_cookie,
    token_hash, valid_name, valid_password, verify_password, CurrentUser, Throttle,
};
use crate::db::connections;
use crate::db::motn_meta::now_unix;
use crate::db::users::{self, AccountError, UserId};

/// Counts of wrong passwords, shared by all workers. Changing a password has its own, so
/// that somebody guessing at the sign-in page cannot keep its owner from changing it.
#[derive(Default)]
pub struct Throttles {
    /// Sign-ins to names that have an account, by its id.
    accounts: Throttle,
    /// Sign-ins to names that have none. They are slowed down the same way, so that the
    /// answer does not tell which names exist.
    strangers: Throttle,
    password: Throttle,
}

impl Throttles {
    /// Where tries for this name are counted, and under which key. Made-up names fill up
    /// a throttle and push others out, so accounts are kept apart from them: no amount of
    /// made-up names can make cue forget the guesses at a real one.
    fn sign_in(&self, account: Option<UserId>, name: &str) -> (&Throttle, String) {
        account.map_or_else(
            || (&self.strangers, name_key(name)),
            |id| (&self.accounts, id.0.to_string()),
        )
    }
}

/// A name and a password, for signing in and for making an account.
#[derive(Deserialize)]
pub struct Credentials {
    pub name: String,
    pub password: String,
}

#[derive(Deserialize)]
pub struct PasswordChange {
    current: String,
    new: String,
}

/// Log an unexpected failure and answer 500.
pub(super) fn failed(what: &str, e: &anyhow::Error) -> HttpResponse {
    tracing::error!("{what} failed: {e:#}");
    HttpResponse::InternalServerError().finish()
}

/// The answer to a change of an account that was refused.
pub(super) fn account_refusal(what: &str, e: AccountError) -> HttpResponse {
    match e {
        AccountError::NameTaken => refusal(StatusCode::CONFLICT, "name_taken"),
        AccountError::LastAdmin => refusal(StatusCode::CONFLICT, "last_admin"),
        AccountError::AlreadySetUp => refusal(StatusCode::CONFLICT, "already_set_up"),
        AccountError::NotFound => refusal(StatusCode::NOT_FOUND, "not_found"),
        AccountError::Db(e) => failed(what, &e),
    }
}

/// The name to store and the password's hash, or the 400 that says what is wrong (boxed,
/// because `HttpResponse` is large).
pub(super) async fn new_credentials(
    body: Credentials,
) -> Result<(String, String), Box<HttpResponse>> {
    let Some(name) = valid_name(&body.name) else {
        return Err(refusal(StatusCode::BAD_REQUEST, "invalid_name").into());
    };
    if !valid_password(&body.password) {
        return Err(refusal(StatusCode::BAD_REQUEST, "invalid_password").into());
    }
    match hash_password(body.password).await {
        Ok(hash) => Ok((name.to_string(), hash)),
        Err(e) => Err(failed("hashing a password", &e).into()),
    }
}

fn describe(id: UserId, name: &str, admin: bool, must_change: bool) -> serde_json::Value {
    serde_json::json!({ "id": id.0, "name": name, "admin": admin, "mustChange": must_change })
}

/// Start a session for a password that was right, and answer with its cookie.
async fn signed_in(
    pool: &SqlitePool,
    id: UserId,
    password_hash: &str,
    https: bool,
) -> anyhow::Result<Option<HttpResponse>> {
    let token = new_token()?;
    let hashed = token_hash(&token);
    let now = now_unix();
    if !users::start_session(pool, id, password_hash, &hashed, now).await? {
        return Ok(None);
    }
    let Some((account, _)) = users::find_session(pool, &hashed, now).await? else {
        return Ok(None);
    };
    Ok(Some(
        HttpResponse::Ok()
            .insert_header((SET_COOKIE, session_cookie(&token, https)))
            .json(describe(
                account.id,
                &account.name,
                account.is_admin,
                account.must_change,
            )),
    ))
}

/// `POST /api/setup`: make the first account, once.
#[allow(clippy::future_not_send)] // Actix requests stay on their worker thread.
pub async fn set_up(
    req: HttpRequest,
    pool: web::Data<SqlitePool>,
    body: web::Json<Credentials>,
) -> HttpResponse {
    // Asked first only to save the hashing; claiming decides.
    match users::needs_setup(&pool).await {
        Ok(true) => {}
        Ok(false) => return account_refusal("setup", AccountError::AlreadySetUp),
        Err(e) => return failed("setup", &e),
    }
    let (name, hash) = match new_credentials(body.into_inner()).await {
        Ok(new) => new,
        Err(resp) => return *resp,
    };
    let id = match users::claim_first(&pool, &name, &hash).await {
        Ok(id) => id,
        Err(e) => return account_refusal("setup", e),
    };
    tracing::info!("the first account was created");
    match signed_in(&pool, id, &hash, is_https(&req)).await {
        Ok(Some(resp)) => resp,
        Ok(None) => failed("setup", &anyhow::anyhow!("the new account is gone")),
        Err(e) => failed("setup", &e),
    }
}

/// 429, with the whole seconds to wait.
fn slow_down(wait: std::time::Duration) -> HttpResponse {
    let seconds = wait.as_millis().div_ceil(1_000);
    HttpResponse::TooManyRequests()
        .json(serde_json::json!({ "error": "slow_down", "retryAfter": seconds }))
}

/// `POST /api/session`: sign in. A wrong name and a wrong password look the same.
#[allow(clippy::future_not_send)] // Actix requests stay on their worker thread.
pub async fn sign_in(
    req: HttpRequest,
    pool: web::Data<SqlitePool>,
    throttles: web::Data<Throttles>,
    body: web::Json<Credentials>,
) -> HttpResponse {
    let wrong = || refusal(StatusCode::UNAUTHORIZED, "wrong_login");
    let Credentials { name, password } = body.into_inner();
    // No account has such a name, and it must not take up the throttle's memory.
    let Some(name) = valid_name(&name) else {
        return wrong();
    };
    let (id, hash) = match users::credentials(&pool, name).await {
        Ok(found) => found.unzip(),
        Err(e) => return failed("sign-in", &e),
    };
    let (throttle, key) = throttles.sign_in(id, name);
    if let Err(wait) = throttle.begin(&key, Instant::now()) {
        return slow_down(wait);
    }
    match verify_password(password, hash.clone()).await {
        Ok(true) => {}
        Ok(false) => return wrong(),
        Err(e) => return failed("sign-in", &e),
    }
    let (Some(id), Some(hash)) = (id, hash) else {
        return wrong();
    };
    match signed_in(&pool, id, &hash, is_https(&req)).await {
        Ok(Some(resp)) => {
            throttle.reset(&key);
            resp
        }
        Ok(None) => wrong(),
        Err(e) => failed("sign-in", &e),
    }
}

/// `GET /api/session`: who is signed in. Without a session the guard has already
/// answered, saying whether the first account is still to be made.
pub async fn show(user: CurrentUser, pool: web::Data<SqlitePool>) -> HttpResponse {
    let attention = match connections::needs_attention(&pool, user.id, now_unix()).await {
        Ok(yes) => yes,
        Err(e) => return failed("reading connections", &e),
    };
    let mut me = describe(user.id, &user.name, user.admin, user.must_change);
    // Their Plex or AniList has not been read for days.
    me["attention"] = attention.into();
    HttpResponse::Ok().json(me)
}

fn signed_out(req: &HttpRequest, done: anyhow::Result<()>) -> HttpResponse {
    match done {
        Ok(()) => HttpResponse::NoContent()
            .insert_header((SET_COOKIE, clear_cookie(is_https(req))))
            .finish(),
        Err(e) => failed("sign-out", &e),
    }
}

/// `DELETE /api/session`: sign out on this device.
#[allow(clippy::future_not_send)] // Actix requests stay on their worker thread.
pub async fn sign_out(
    req: HttpRequest,
    pool: web::Data<SqlitePool>,
    user: CurrentUser,
) -> HttpResponse {
    let done = users::end_session(&pool, &user.session).await;
    signed_out(&req, done)
}

/// `DELETE /api/sessions`: sign out on every device, this one included.
#[allow(clippy::future_not_send)] // Actix requests stay on their worker thread.
pub async fn sign_out_everywhere(
    req: HttpRequest,
    pool: web::Data<SqlitePool>,
    user: CurrentUser,
) -> HttpResponse {
    let done = users::end_all_sessions(&pool, user.id).await;
    signed_out(&req, done)
}

/// `PUT /api/password`: change one's own password, which signs out the other devices.
pub async fn change_password(
    pool: web::Data<SqlitePool>,
    throttles: web::Data<Throttles>,
    user: CurrentUser,
    body: web::Json<PasswordChange>,
) -> HttpResponse {
    let PasswordChange { current, new } = body.into_inner();
    if !valid_password(&new) {
        return refusal(StatusCode::BAD_REQUEST, "invalid_password");
    }
    if new == current {
        // Whoever chose the first password would still know it.
        return refusal(StatusCode::BAD_REQUEST, "same_password");
    }
    let key = user.id.0.to_string();
    if let Err(wait) = throttles.password.begin(&key, Instant::now()) {
        return slow_down(wait);
    }
    match replace_password(&pool, &user, current, new).await {
        Ok(true) => {
            throttles.password.reset(&key);
            HttpResponse::Ok().json(describe(user.id, &user.name, user.admin, false))
        }
        // Not a 401, which would mean the session is over.
        Ok(false) => refusal(StatusCode::FORBIDDEN, "wrong_password"),
        Err(e) => failed("password change", &e),
    }
}

/// Whether `current` was right, and still was when the new password was written.
async fn replace_password(
    pool: &SqlitePool,
    user: &CurrentUser,
    current: String,
    new: String,
) -> anyhow::Result<bool> {
    let Some((_, old)) = users::credentials(pool, &user.name).await? else {
        return Ok(false);
    };
    if !verify_password(current, Some(old.clone())).await? {
        return Ok(false);
    }
    let hash = hash_password(new).await?;
    users::replace_password(pool, user.id, &old, &hash, &user.session).await
}

#[cfg(test)]
mod throttle_tests {
    use super::*;

    #[test]
    fn made_up_names_cannot_make_cue_forget_guesses_at_an_account() {
        let throttles = Throttles::default();
        let now = Instant::now();
        let guess = |account: Option<UserId>, name: &str| {
            let (throttle, key) = throttles.sign_in(account, name);
            throttle.begin(&key, now)
        };
        // Fill the memory with names tried more often than Ana has been.
        for n in 0..1_000 {
            for _ in 0..5 {
                guess(None, &format!("name {n}")).unwrap();
            }
        }
        // Then follow every guess at Ana with a new name, which needs a place.
        for n in 1..=5 {
            assert_eq!(guess(Some(UserId::OWNER), "Ana"), Ok(()), "guess {n}");
            guess(None, &format!("newcomer {n}")).unwrap();
        }
        assert!(guess(Some(UserId::OWNER), "ana").is_err());
    }

    #[test]
    fn a_name_without_an_account_is_slowed_down_the_same_way() {
        let throttles = Throttles::default();
        let now = Instant::now();
        let mut waits = Vec::new();
        for account in [Some(UserId(2)), None] {
            let (throttle, key) = throttles.sign_in(account, "Bo");
            for _ in 0..5 {
                throttle.begin(&key, now).unwrap();
            }
            waits.push(throttle.begin(&key, now).unwrap_err());
        }
        assert_eq!(waits[0], waits[1]);
    }
}
