//! Signing in without a password, for tests of everything behind the guard.

use sqlx::SqlitePool;

use super::{new_token, token_hash};
use crate::db::motn_meta::now_unix;
use crate::db::users::UserId;

/// A `Cookie` header that signs `user` in, making the account if there is none. The first
/// account is an admin, any other is not.
///
/// # Panics
/// Panics if the database refuses.
pub async fn sign_in(pool: &SqlitePool, user: UserId) -> (&'static str, String) {
    sqlx::query(
        "INSERT INTO users (id, name, name_key, password_hash, is_admin, must_change)
         VALUES (?1, 'user ' || ?1, 'user ' || ?1, 'unusable', ?1 = 1, 0)
         ON CONFLICT(id) DO UPDATE SET
             name = COALESCE(name, excluded.name),
             name_key = COALESCE(name_key, excluded.name_key),
             password_hash = COALESCE(password_hash, excluded.password_hash)",
    )
    .bind(user)
    .execute(pool)
    .await
    .unwrap();
    let token = new_token().unwrap();
    sqlx::query("INSERT INTO sessions (token_hash, user_id, last_used) VALUES (?, ?, ?)")
        .bind(token_hash(&token))
        .bind(user)
        .bind(now_unix())
        .execute(pool)
        .await
        .unwrap();
    ("cookie", format!("cue_session={token}"))
}
