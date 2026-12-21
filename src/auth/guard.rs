//! The check in front of every `/api` route, and who a handler finds behind it.

use std::future::{ready, Ready};

use actix_web::body::{BoxBody, EitherBody, MessageBody};
use actix_web::dev::{Payload, ServiceRequest, ServiceResponse};
use actix_web::error::InternalError;
use actix_web::http::header::{HeaderValue, ACCEPT, CACHE_CONTROL, LOCATION, SET_COOKIE};
use actix_web::http::{Method, StatusCode};
use actix_web::middleware::Next;
use actix_web::{web, Error, FromRequest, HttpMessage as _, HttpRequest, HttpResponse};
use sqlx::SqlitePool;

use super::{read_cookie, session_cookie, token_hash};
use crate::db::motn_meta::now_unix;
use crate::db::users::{self, UserId};

/// What answers without a session. Everything else needs one, so a new route is closed
/// until it is added here.
const OPEN: [(Method, &str); 3] = [
    (Method::GET, "/api/health"),
    (Method::POST, "/api/session"),
    (Method::POST, "/api/setup"),
];

/// What still answers somebody who has to choose a new password first.
const OPEN_BEFORE_PASSWORD_CHANGE: [(Method, &str); 3] = [
    (Method::GET, "/api/session"),
    (Method::DELETE, "/api/session"),
    (Method::PUT, "/api/password"),
];

/// The person making the request.
#[derive(Debug, Clone)]
pub struct CurrentUser {
    pub id: UserId,
    pub name: String,
    pub admin: bool,
    pub must_change: bool,
    /// Hash of the token of the session they are using.
    pub session: String,
}

/// The same, for what only an admin may do.
#[derive(Debug, Clone)]
pub struct Admin(pub CurrentUser);

/// An answer in the `{"error": …}` shape the frontend reads.
#[must_use]
pub fn refusal(status: StatusCode, error: &str) -> HttpResponse {
    HttpResponse::build(status).json(serde_json::json!({ "error": error }))
}

fn refuse(status: StatusCode, error: &'static str) -> Error {
    InternalError::from_response(error, refusal(status, error)).into()
}

fn current_user(req: &HttpRequest) -> Result<CurrentUser, Error> {
    // Missing only where the guard did not run.
    req.extensions()
        .get::<CurrentUser>()
        .cloned()
        .ok_or_else(|| refuse(StatusCode::UNAUTHORIZED, "signed_out"))
}

impl FromRequest for CurrentUser {
    type Error = Error;
    type Future = Ready<Result<Self, Error>>;

    fn from_request(req: &HttpRequest, _: &mut Payload) -> Self::Future {
        ready(current_user(req))
    }
}

impl FromRequest for Admin {
    type Error = Error;
    type Future = Ready<Result<Self, Error>>;

    fn from_request(req: &HttpRequest, _: &mut Payload) -> Self::Future {
        ready(current_user(req).and_then(|user| {
            if user.admin {
                Ok(Self(user))
            } else {
                Err(refuse(StatusCode::FORBIDDEN, "admin_only"))
            }
        }))
    }
}

/// Whether the browser reached cue over https, directly or as a reverse proxy reports it.
#[must_use]
pub fn is_https(req: &HttpRequest) -> bool {
    req.connection_info().scheme() == "https"
}

/// Names the account a page was opened by.
const PAGE_ACCOUNT: &str = "x-cue-account";

/// Whether the page asking belongs to somebody else. All tabs of a browser share one
/// cookie, so a page left open would otherwise act for whoever signed in after it.
fn is_somebody_elses_page(req: &ServiceRequest, id: UserId) -> bool {
    req.headers()
        .get(PAGE_ACCOUNT)
        .is_some_and(|v| v.as_bytes() != id.0.to_string().as_bytes())
}

fn listed(list: &[(Method, &str)], req: &ServiceRequest) -> bool {
    list.iter()
        .any(|(method, path)| req.method() == method && req.path() == *path)
}

/// Let the request through, with the cookie to renew if it is time, or say why not.
#[allow(clippy::future_not_send)] // Actix requests stay on their worker thread.
async fn check(req: &ServiceRequest) -> Result<Option<String>, Box<HttpResponse>> {
    if listed(&OPEN, req) {
        return Ok(None);
    }
    let failed = |e: anyhow::Error| {
        // Not a 401: that would send everybody to the sign-in page.
        tracing::error!("checking a session failed: {e:#}");
        Box::new(HttpResponse::InternalServerError().finish())
    };
    let Some(pool) = req.app_data::<web::Data<SqlitePool>>() else {
        return Err(failed(anyhow::anyhow!("no database configured")));
    };
    let token = read_cookie(req.headers());
    let found = match &token {
        Some(t) => users::find_session(pool, &token_hash(t), now_unix())
            .await
            .map_err(failed)?,
        None => None,
    }
    .filter(|(account, _)| !is_somebody_elses_page(req, account.id));
    let (Some(token), Some((account, touched))) = (token, found) else {
        let setup_needed = users::needs_setup(pool).await.map_err(failed)?;
        return Err(Box::new(if wants_page(req) {
            to_start_page()
        } else {
            HttpResponse::Unauthorized()
                .json(serde_json::json!({ "error": "signed_out", "setupNeeded": setup_needed }))
        }));
    };
    if account.must_change && !listed(&OPEN_BEFORE_PASSWORD_CHANGE, req) {
        return Err(Box::new(if wants_page(req) {
            to_start_page()
        } else {
            refusal(StatusCode::FORBIDDEN, "password_change_required")
        }));
    }
    req.extensions_mut().insert(CurrentUser {
        id: account.id,
        name: account.name,
        admin: account.is_admin,
        must_change: account.must_change,
        session: token_hash(&token),
    });
    Ok(touched.then(|| session_cookie(&token, is_https(req.request()))))
}

/// A link opened in the browser, such as "Watch on", rather than a call from the page.
fn wants_page(req: &ServiceRequest) -> bool {
    req.headers()
        .get(ACCEPT)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.contains("text/html"))
}

fn to_start_page() -> HttpResponse {
    HttpResponse::SeeOther()
        .insert_header((LOCATION, "/"))
        .finish()
}

/// Wrapped around the whole `/api` scope: no session, no answer.
///
/// # Errors
/// Returns whatever error the handler returned.
#[allow(clippy::future_not_send)] // Actix requests stay on their worker thread.
pub async fn guard<B: MessageBody>(
    req: ServiceRequest,
    next: Next<B>,
) -> Result<ServiceResponse<EitherBody<B, BoxBody>>, Error> {
    let mut resp = match check(&req).await {
        Ok(renewed) => {
            let mut resp = next.call(req).await?.map_into_left_body();
            // Signing out has already said what the cookie becomes.
            if let Some(cookie) = renewed.filter(|_| !resp.headers().contains_key(SET_COOKIE)) {
                if let Ok(value) = HeaderValue::from_str(&cookie) {
                    resp.headers_mut().insert(SET_COOKIE, value);
                }
            }
            resp
        }
        Err(refused) => req.into_response(*refused).map_into_right_body(),
    };
    // Most answers are about one person, and a browser or proxy must not give them to
    // the next.
    if !resp.headers().contains_key(CACHE_CONTROL) {
        resp.headers_mut()
            .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    Ok(resp)
}
