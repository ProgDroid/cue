//! `cue reset-account`: the way back in, for whoever runs the server.
//!
//! For a forgotten admin password, or a first account that somebody else made first.

use std::fmt::Write as _;

use anyhow::Context as _;
use sqlx::SqlitePool;

use crate::auth::{hash_password, valid_name};
use crate::db::users::{self, UserId};

const USAGE: &str = "To name an account and give it a new password:\n  \
                     cue reset-account <id> <new name>";

/// 32 characters, none easily taken for another, so one random byte picks one evenly.
const ALPHABET: &[u8; 32] = b"abcdefghjkmnpqrstuvwxyz123456789";

/// 16 random characters.
fn random_password() -> anyhow::Result<String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("no random source: {e}"))?;
    Ok(bytes
        .iter()
        .map(|b| char::from(ALPHABET[usize::from(b % 32)]))
        .collect())
}

async fn list(pool: &SqlitePool) -> anyhow::Result<String> {
    let mut out = "Accounts:\n".to_string();
    for a in users::list(pool).await? {
        let name = if a.name.is_empty() {
            "(not created yet)"
        } else {
            &a.name
        };
        let admin = if a.is_admin { "  admin" } else { "" };
        let _ = writeln!(out, "  {}  {name}{admin}", a.id.0);
    }
    out.push_str(USAGE);
    Ok(out)
}

/// Run the command with the arguments after `reset-account`, and return what to print.
/// Without any it lists the accounts.
///
/// # Errors
/// Returns an error if the arguments make no sense, the account does not exist, the name
/// is taken, or the database fails. Nothing changes then.
pub async fn run(pool: &SqlitePool, args: &[String]) -> anyhow::Result<String> {
    let Some((id, name)) = args.split_first() else {
        return list(pool).await;
    };
    let id: i64 = id
        .parse()
        .with_context(|| format!("'{id}' is not an account id.\n{USAGE}"))?;
    // A name with spaces works with or without quotes.
    let name = name.join(" ");
    let name =
        valid_name(&name).with_context(|| format!("A name has 1 to 40 characters.\n{USAGE}"))?;
    let password = random_password()?;
    let hash = hash_password(password.clone()).await?;
    users::take_over(pool, UserId(id), name, &hash).await?;
    Ok(format!(
        "Account {id} is now '{name}', an admin, and is signed out everywhere.\n\
         Sign in with this password, then choose your own:\n  {password}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::verify_password;
    use crate::db::init_pool;
    use crate::db::users::Account;

    async fn fresh_pool() -> (SqlitePool, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("test.db");
        let url = format!("sqlite:{}", db.to_string_lossy().replace('\\', "/"));
        (init_pool(&url).await.unwrap(), dir)
    }

    async fn reset(pool: &SqlitePool, args: &[&str]) -> anyhow::Result<String> {
        let args: Vec<String> = args.iter().map(ToString::to_string).collect();
        run(pool, &args).await
    }

    #[tokio::test]
    async fn without_arguments_it_lists_the_accounts() {
        let (pool, _dir) = fresh_pool().await;
        let out = reset(&pool, &[]).await.unwrap();
        assert!(out.contains("  1  (not created yet)  admin\n"), "{out}");
        users::claim_first(&pool, "Ana", "h").await.unwrap();
        users::create(&pool, "Bo", "h").await.unwrap();
        let out = reset(&pool, &[]).await.unwrap();
        assert!(out.contains("  1  Ana  admin\n  2  Bo\n"), "{out}");
    }

    #[tokio::test]
    async fn the_printed_password_works_and_must_be_changed() {
        let (pool, _dir) = fresh_pool().await;
        users::claim_first(&pool, "Eve", "h1").await.unwrap();
        let bo = users::create(&pool, "Bo", "h2").await.unwrap();
        for (id, hash, token) in [(UserId::OWNER, "h1", "eve"), (bo, "h2", "bo")] {
            users::start_session(&pool, id, hash, token, 1)
                .await
                .unwrap();
        }
        let out = reset(&pool, &["1", "Ana", "Maria"]).await.unwrap();
        let password = out.lines().last().unwrap().trim().to_string();
        assert_eq!(password.len(), 16, "{out}");

        assert_eq!(users::credentials(&pool, "Eve").await.unwrap(), None);
        let (id, hash) = users::credentials(&pool, "ana maria")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(id, UserId::OWNER);
        assert!(verify_password(password, Some(hash)).await.unwrap());
        assert_eq!(
            users::list(&pool).await.unwrap()[0],
            Account {
                id,
                name: "Ana Maria".into(),
                is_admin: true,
                must_change: true
            }
        );
        // Eve is out; Bo is not touched.
        assert!(users::find_session(&pool, "eve", 1)
            .await
            .unwrap()
            .is_none());
        assert!(users::find_session(&pool, "bo", 1).await.unwrap().is_some());

        // Anybody can be made the admin, also under the name they already have.
        reset(&pool, &["2", "bo"]).await.unwrap();
        assert!(users::list(&pool).await.unwrap()[1].is_admin);
    }

    #[tokio::test]
    async fn an_account_nobody_made_yet_counts_as_made() {
        let (pool, _dir) = fresh_pool().await;
        reset(&pool, &["1", "Ana"]).await.unwrap();
        assert!(!users::needs_setup(&pool).await.unwrap());
    }

    #[tokio::test]
    async fn a_mistake_is_explained_and_changes_nothing() {
        let (pool, _dir) = fresh_pool().await;
        users::claim_first(&pool, "Ana", "h1").await.unwrap();
        users::create(&pool, "Bo", "h2").await.unwrap();
        for (args, expected) in [
            (&["Ana", "x"][..], "'Ana' is not an account id"),
            (&["1"], "1 to 40 characters"),
            (&["7", "Cy"], "no such account"),
            (&["1", "BO"], "name is taken"),
        ] {
            let err = reset(&pool, args).await.unwrap_err().to_string();
            assert!(err.contains(expected), "{args:?}: {err}");
        }
        let ana = users::credentials(&pool, "Ana").await.unwrap();
        assert_eq!(ana, Some((UserId::OWNER, "h1".into())));
    }

    #[test]
    fn passwords_differ() {
        assert_ne!(random_password().unwrap(), random_password().unwrap());
    }
}
