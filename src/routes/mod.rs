pub mod ask;
pub mod catalogue;
pub mod connections;
pub mod for_you;
pub mod images;
pub mod import;
pub mod session;
pub mod sync;
pub mod user_data;
pub mod users;
pub mod watch;

#[cfg(test)]
mod accounts_tests;
#[cfg(test)]
mod connections_tests;

use actix_web::middleware::from_fn;
use actix_web::{web, HttpResponse};

async fn health() -> HttpResponse {
    HttpResponse::Ok().json(serde_json::json!({ "status": "ok" }))
}

/// Every `/api` route. The guard closes them all to anyone not signed in, except the few
/// listed in `auth::guard`; add a new one to the table in
/// `accounts_tests::every_route_needs_a_session`.
pub fn configure(cfg: &mut web::ServiceConfig) {
    cfg.service(
        web::scope("/api")
            .wrap(from_fn(crate::auth::guard))
            // Not the app page, which is what an unknown address outside `/api` gets.
            .default_service(web::to(HttpResponse::NotFound))
            .route("/health", web::get().to(health))
            .service(
                web::resource("/setup")
                    .app_data(user_data::rating_json_config())
                    .route(web::post().to(session::set_up)),
            )
            .service(
                web::resource("/session")
                    .app_data(user_data::rating_json_config())
                    .route(web::get().to(session::show))
                    .route(web::post().to(session::sign_in))
                    .route(web::delete().to(session::sign_out)),
            )
            .route("/sessions", web::delete().to(session::sign_out_everywhere))
            .service(
                web::resource("/password")
                    .app_data(user_data::rating_json_config())
                    .route(web::put().to(session::change_password)),
            )
            .service(
                web::resource("/users")
                    .app_data(user_data::rating_json_config())
                    .route(web::get().to(users::list))
                    .route(web::post().to(users::add)),
            )
            .service(
                web::resource("/users/{id}/password")
                    .app_data(user_data::rating_json_config())
                    .route(web::put().to(users::reset_password)),
            )
            .service(
                web::resource("/users/{id}/admin")
                    .app_data(user_data::rating_json_config())
                    .route(web::put().to(users::set_admin)),
            )
            .route("/users/{id}", web::delete().to(users::remove))
            .service(
                web::resource("/users/{id}/plex")
                    .app_data(user_data::rating_json_config())
                    .route(web::put().to(connections::set_plex))
                    .route(web::delete().to(connections::remove_plex)),
            )
            .route("/plex/profiles", web::get().to(connections::profiles))
            .route("/connections", web::get().to(connections::own))
            .route(
                "/connections/plex",
                web::delete().to(connections::leave_plex),
            )
            .service(
                web::resource("/connections/anilist")
                    .app_data(user_data::rating_json_config())
                    .route(web::put().to(connections::set_anilist))
                    .route(web::delete().to(connections::leave_anilist)),
            )
            .route("/catalogue", web::get().to(catalogue::get_catalogue))
            .route("/titles/{id}", web::get().to(catalogue::get_title))
            .route("/for-you", web::get().to(for_you::get_for_you))
            .route("/ask", web::post().to(ask::ask))
            .route("/ask/similar", web::post().to(ask::similar))
            .route("/ask/refine", web::post().to(ask::refine))
            .route("/sync", web::post().to(sync::trigger))
            .route("/sync/status", web::get().to(sync::status))
            .service(
                // Shared JsonConfig renders malformed bodies as {"error":…}
                // JSON (matching the domain-validation error shape) instead of
                // actix's default plain-text 400.
                web::resource("/titles/{id}/rating")
                    .app_data(user_data::rating_json_config())
                    .route(web::put().to(user_data::set_rating))
                    .route(web::delete().to(user_data::clear_rating)),
            )
            .service(
                web::resource("/titles/{id}/status")
                    .app_data(user_data::rating_json_config())
                    .route(web::put().to(user_data::set_status)),
            )
            .route(
                "/titles/{id}/watch/{service}",
                web::get().to(watch::redirect),
            )
            .route("/titles/{id}/poster", web::get().to(images::poster))
            .route("/titles/{id}/backdrop", web::get().to(images::backdrop))
            .service(
                // Raise the Bytes payload cap above actix's 256 KB default; an
                // IMDb export of several thousand rows can exceed it.
                web::resource("/import/ratings")
                    .app_data(web::PayloadConfig::new(8 * 1024 * 1024))
                    .route(web::post().to(import::import_ratings)),
            ),
    );
}
