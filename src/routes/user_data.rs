use actix_web::error::InternalError;
use actix_web::{web, HttpResponse, Responder};
use serde::Deserialize;
use sqlx::SqlitePool;

use crate::auth::CurrentUser;
use crate::db::user_data::{self, KeyLookup};
use crate::db::users::UserId;
use crate::db::watch_state::{self, WatchState};
use crate::models::WatchStatus;

#[derive(Deserialize)]
pub struct RatingBody {
    pub rating: u8,
}

#[derive(Deserialize)]
pub struct StatusBody {
    pub status: WatchStatus,
}

/// JSON body config with a custom extraction-error response.
///
/// Renders body-extraction failures as the same `{"error": …}` JSON shape used
/// for domain-validation errors, instead of actix's default plain-text 400.
/// Attach to the rating/status resources.
#[must_use]
pub fn rating_json_config() -> web::JsonConfig {
    web::JsonConfig::default().error_handler(|err, _req| {
        InternalError::from_response(
            err,
            HttpResponse::BadRequest().json(serde_json::json!({ "error": "invalid_body" })),
        )
        .into()
    })
}

/// Resolve the title id to its key, or return the appropriate early response
/// (404 unknown title, 422 no `imdb_id`, 500 on DB error). The response is boxed
/// because `HttpResponse` is large for an `Err` variant.
async fn resolve_or_respond(pool: &SqlitePool, id: i64) -> Result<String, Box<HttpResponse>> {
    match user_data::resolve_key(pool, id).await {
        Ok(KeyLookup::Key(k)) => Ok(k),
        Ok(KeyLookup::NoImdbId) => Err(HttpResponse::UnprocessableEntity()
            .json(serde_json::json!({ "error": "no_imdb_id" }))
            .into()),
        Ok(KeyLookup::NotFound) => Err(HttpResponse::NotFound().finish().into()),
        Err(e) => {
            tracing::error!("resolve_key failed: {e:#}");
            Err(HttpResponse::InternalServerError().finish().into())
        }
    }
}

/// Answer a write with the rating given and the status the title has now: a rating can
/// change it, and only the server knows what Plex and `AniList` say.
async fn respond_with_state(
    pool: &SqlitePool,
    user: UserId,
    key: &str,
    written: anyhow::Result<()>,
    rating: Option<serde_json::Value>,
) -> HttpResponse {
    let state = match written {
        Ok(()) => watch_state::load(pool, user, Some(key)).await,
        Err(e) => Err(e),
    };
    match state {
        Ok(mut states) => {
            let WatchState {
                status,
                new_episodes,
            } = states.remove(key).unwrap_or_default();
            let mut body = serde_json::json!({ "status": status, "newEpisodes": new_episodes });
            if let Some(r) = rating {
                body["rating"] = r;
            }
            HttpResponse::Ok().json(body)
        }
        Err(e) => {
            tracing::error!("saving user data failed: {e:#}");
            HttpResponse::InternalServerError().finish()
        }
    }
}

/// `PUT /api/titles/{id}/rating` — set the 1-10 rating.
pub async fn set_rating(
    user: CurrentUser,
    pool: web::Data<SqlitePool>,
    path: web::Path<i64>,
    body: web::Json<RatingBody>,
) -> impl Responder {
    let rating = body.rating;
    if !(1..=10).contains(&rating) {
        return HttpResponse::BadRequest()
            .json(serde_json::json!({ "error": "rating must be between 1 and 10" }));
    }
    let key = match resolve_or_respond(pool.get_ref(), path.into_inner()).await {
        Ok(k) => k,
        Err(resp) => return *resp,
    };
    let written = user_data::set_rating(pool.get_ref(), user.id, &key, i64::from(rating)).await;
    respond_with_state(pool.get_ref(), user.id, &key, written, Some(rating.into())).await
}

/// `DELETE /api/titles/{id}/rating` — clear the rating.
pub async fn clear_rating(
    user: CurrentUser,
    pool: web::Data<SqlitePool>,
    path: web::Path<i64>,
) -> impl Responder {
    let key = match resolve_or_respond(pool.get_ref(), path.into_inner()).await {
        Ok(k) => k,
        Err(resp) => return *resp,
    };
    let written = user_data::clear_rating(pool.get_ref(), user.id, &key).await;
    respond_with_state(
        pool.get_ref(),
        user.id,
        &key,
        written,
        Some(serde_json::Value::Null),
    )
    .await
}

/// `PUT /api/titles/{id}/status` — set Not seen, In progress or Watched by hand.
pub async fn set_status(
    user: CurrentUser,
    pool: web::Data<SqlitePool>,
    path: web::Path<i64>,
    body: web::Json<StatusBody>,
) -> impl Responder {
    let key = match resolve_or_respond(pool.get_ref(), path.into_inner()).await {
        Ok(k) => k,
        Err(resp) => return *resp,
    };
    let written = watch_state::set_manual(pool.get_ref(), user.id, &key, body.status).await;
    respond_with_state(pool.get_ref(), user.id, &key, written, None).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::init_pool;
    use actix_web::{test, App};

    async fn fresh_pool() -> (SqlitePool, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("test.db");
        let url = format!("sqlite:{}", db.to_string_lossy().replace('\\', "/"));
        let pool = init_pool(&url).await.unwrap();
        (pool, dir)
    }

    async fn insert_title(pool: &SqlitePool, imdb: Option<&str>) -> i64 {
        sqlx::query_scalar(
            "INSERT INTO titles (imdb_id, title, year, type) VALUES (?, 'T', 2020, 'movie') RETURNING id",
        )
        .bind(imdb).fetch_one(pool).await.unwrap()
    }

    #[actix_web::test]
    async fn put_rating_ok() {
        let (pool, _dir) = fresh_pool().await;
        let id = insert_title(&pool, Some("tt100")).await;
        let auth = crate::auth::testing::sign_in(&pool, crate::db::users::UserId::OWNER).await;
        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(pool))
                .configure(crate::routes::configure),
        )
        .await;
        let req = test::TestRequest::put()
            .insert_header(auth.clone())
            .uri(&format!("/api/titles/{id}/rating"))
            .set_json(serde_json::json!({ "rating": 7 }))
            .to_request();
        let resp = test::call_service(&app, req).await;
        assert_eq!(resp.status(), 200);
        let body: serde_json::Value = test::read_body_json(resp).await;
        assert_eq!(body["rating"], 7);
        assert_eq!(body["status"], "watched", "a rating means it was seen");
    }

    #[actix_web::test]
    async fn put_rating_out_of_range_is_400() {
        let (pool, _dir) = fresh_pool().await;
        let id = insert_title(&pool, Some("tt100")).await;
        let auth = crate::auth::testing::sign_in(&pool, crate::db::users::UserId::OWNER).await;
        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(pool))
                .configure(crate::routes::configure),
        )
        .await;
        for bad in [0, 11] {
            let req = test::TestRequest::put()
                .insert_header(auth.clone())
                .uri(&format!("/api/titles/{id}/rating"))
                .set_json(serde_json::json!({ "rating": bad }))
                .to_request();
            assert_eq!(test::call_service(&app, req).await.status(), 400);
        }
    }

    #[actix_web::test]
    async fn put_rating_unknown_title_is_404() {
        let (pool, _dir) = fresh_pool().await;
        let auth = crate::auth::testing::sign_in(&pool, crate::db::users::UserId::OWNER).await;
        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(pool))
                .configure(crate::routes::configure),
        )
        .await;
        let req = test::TestRequest::put()
            .insert_header(auth.clone())
            .uri("/api/titles/4242/rating")
            .set_json(serde_json::json!({ "rating": 5 }))
            .to_request();
        assert_eq!(test::call_service(&app, req).await.status(), 404);
    }

    #[actix_web::test]
    async fn put_rating_null_imdb_is_422() {
        let (pool, _dir) = fresh_pool().await;
        let id = insert_title(&pool, None).await;
        let auth = crate::auth::testing::sign_in(&pool, crate::db::users::UserId::OWNER).await;
        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(pool))
                .configure(crate::routes::configure),
        )
        .await;
        let req = test::TestRequest::put()
            .insert_header(auth.clone())
            .uri(&format!("/api/titles/{id}/rating"))
            .set_json(serde_json::json!({ "rating": 5 }))
            .to_request();
        let resp = test::call_service(&app, req).await;
        assert_eq!(resp.status(), 422);
        let body: serde_json::Value = test::read_body_json(resp).await;
        assert_eq!(body["error"], "no_imdb_id");
    }

    #[actix_web::test]
    async fn delete_rating_ok() {
        let (pool, _dir) = fresh_pool().await;
        let id = insert_title(&pool, Some("tt100")).await;
        user_data::set_rating(&pool, UserId::OWNER, "tt100", 8)
            .await
            .unwrap();
        let auth = crate::auth::testing::sign_in(&pool, crate::db::users::UserId::OWNER).await;
        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(pool.clone()))
                .configure(crate::routes::configure),
        )
        .await;
        let req = test::TestRequest::delete()
            .insert_header(auth.clone())
            .uri(&format!("/api/titles/{id}/rating"))
            .to_request();
        let resp = test::call_service(&app, req).await;
        assert_eq!(resp.status(), 200);
        let body: serde_json::Value = test::read_body_json(resp).await;
        assert!(body["rating"].is_null());
        assert_eq!(body["status"], "unseen");
        let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_ratings")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(rows, 0);
    }

    #[actix_web::test]
    async fn put_status_round_trips_and_rejects_unknown_ones() {
        let (pool, _dir) = fresh_pool().await;
        let id = insert_title(&pool, Some("tt100")).await;
        let no_imdb = insert_title(&pool, None).await;
        let auth = crate::auth::testing::sign_in(&pool, crate::db::users::UserId::OWNER).await;
        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(pool))
                .configure(crate::routes::configure),
        )
        .await;
        let put = |id: i64, status: &str| {
            test::TestRequest::put()
                .insert_header(auth.clone())
                .uri(&format!("/api/titles/{id}/status"))
                .set_json(serde_json::json!({ "status": status }))
                .to_request()
        };
        for status in ["watched", "in_progress", "unseen"] {
            let resp = test::call_service(&app, put(id, status)).await;
            assert_eq!(resp.status(), 200);
            let body: serde_json::Value = test::read_body_json(resp).await;
            assert_eq!(
                body,
                serde_json::json!({ "status": status, "newEpisodes": false })
            );
        }
        for (id, status, code) in [
            (id, "dropped", 400),
            (no_imdb, "watched", 422),
            (4242, "watched", 404),
        ] {
            let resp = test::call_service(&app, put(id, status)).await;
            assert_eq!(resp.status(), code);
        }
    }

    #[actix_web::test]
    async fn delete_rating_unknown_title_is_404() {
        let (pool, _dir) = fresh_pool().await;
        let auth = crate::auth::testing::sign_in(&pool, crate::db::users::UserId::OWNER).await;
        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(pool))
                .configure(crate::routes::configure),
        )
        .await;
        let req = test::TestRequest::delete()
            .insert_header(auth.clone())
            .uri("/api/titles/4242/rating")
            .to_request();
        assert_eq!(test::call_service(&app, req).await.status(), 404);
    }

    #[actix_web::test]
    async fn delete_rating_null_imdb_is_422() {
        let (pool, _dir) = fresh_pool().await;
        let id = insert_title(&pool, None).await;
        let auth = crate::auth::testing::sign_in(&pool, crate::db::users::UserId::OWNER).await;
        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(pool))
                .configure(crate::routes::configure),
        )
        .await;
        let req = test::TestRequest::delete()
            .insert_header(auth.clone())
            .uri(&format!("/api/titles/{id}/rating"))
            .to_request();
        let resp = test::call_service(&app, req).await;
        assert_eq!(resp.status(), 422);
        let body: serde_json::Value = test::read_body_json(resp).await;
        assert_eq!(body["error"], "no_imdb_id");
    }

    #[actix_web::test]
    async fn put_rating_malformed_body_is_json_400() {
        let (pool, _dir) = fresh_pool().await;
        let id = insert_title(&pool, Some("tt100")).await;
        let auth = crate::auth::testing::sign_in(&pool, crate::db::users::UserId::OWNER).await;
        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(pool))
                .configure(crate::routes::configure),
        )
        .await;
        // `rating` is the wrong type — extraction fails before the handler runs.
        let req = test::TestRequest::put()
            .insert_header(auth.clone())
            .uri(&format!("/api/titles/{id}/rating"))
            .set_json(serde_json::json!({ "rating": "seven" }))
            .to_request();
        let resp = test::call_service(&app, req).await;
        assert_eq!(resp.status(), 400);
        let body = test::read_body(resp).await;
        let json: serde_json::Value =
            serde_json::from_slice(&body).expect("malformed-body 400 should be JSON");
        assert_eq!(json["error"], "invalid_body");
    }

    #[actix_web::test]
    async fn put_rating_negative_is_json_400() {
        let (pool, _dir) = fresh_pool().await;
        let id = insert_title(&pool, Some("tt100")).await;
        let auth = crate::auth::testing::sign_in(&pool, crate::db::users::UserId::OWNER).await;
        let app = test::init_service(
            App::new()
                .app_data(web::Data::new(pool))
                .configure(crate::routes::configure),
        )
        .await;
        // With `rating: u8`, a negative value can't deserialize: it's rejected at
        // extraction as a malformed body, not by the 1-10 range check.
        let req = test::TestRequest::put()
            .insert_header(auth.clone())
            .uri(&format!("/api/titles/{id}/rating"))
            .set_json(serde_json::json!({ "rating": -3 }))
            .to_request();
        let resp = test::call_service(&app, req).await;
        assert_eq!(resp.status(), 400);
        let body = test::read_body(resp).await;
        let json: serde_json::Value =
            serde_json::from_slice(&body).expect("negative-rating 400 should be JSON");
        assert_eq!(json["error"], "invalid_body");
    }
}
