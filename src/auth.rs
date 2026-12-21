//! Signing in: password hashes, session tokens, the cookie, and slowing down guesses.

mod guard;
#[cfg(test)]
pub mod testing;

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use actix_web::http::header::{HeaderMap, COOKIE};
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{Error as HashError, PasswordHasher as _, PasswordVerifier as _};
use argon2::Argon2;
use sha2::{Digest as _, Sha256};
use tokio::sync::Semaphore;

pub use guard::{guard, is_https, refusal, Admin, CurrentUser};

/// How long a device stays signed in after its last visit.
pub const SESSION_SECS: i64 = 90 * 86_400;

const COOKIE_NAME: &str = "cue_session";

/// Checked when a name has no account, so that a wrong name takes as long as a wrong
/// password. Nothing can match it: the answer is thrown away.
const NO_ACCOUNT_HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$AAAAAAAAAAAAAAAAAAAAAA$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

/// One hash takes 19 MB and a busy core, so a burst of sign-ins queues here instead of
/// taking the server down.
static HASHING: Semaphore = Semaphore::const_new(2);

/// The name as stored, or `None` if it is empty or over 40 characters.
#[must_use]
pub fn valid_name(name: &str) -> Option<&str> {
    let name = name.trim();
    (1..=40).contains(&name.chars().count()).then_some(name)
}

/// 10 to 200 characters, and no other rule.
#[must_use]
pub fn valid_password(password: &str) -> bool {
    (10..=200).contains(&password.chars().count())
}

/// What makes two names the same: "Ana", "ana" and " ANA " are one person.
#[must_use]
pub fn name_key(name: &str) -> String {
    name.trim().to_lowercase()
}

async fn on_hashing_thread<T: Send + 'static>(
    work: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> anyhow::Result<T> {
    let permit = HASHING.acquire().await?;
    // The permit goes along: work carries on after a client hangs up.
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await?
}

/// Argon2id hash of a new password, with its own salt.
///
/// # Errors
/// Returns an error if hashing or the system's random source fails.
pub async fn hash_password(password: String) -> anyhow::Result<String> {
    on_hashing_thread(move || {
        let hash: PasswordHash = Argon2::default()
            .hash_password(password.as_bytes())
            .map_err(|e| anyhow::anyhow!("hashing a password failed: {e}"))?;
        Ok(hash.to_string())
    })
    .await
}

/// Whether `password` is the one behind `hash`. Without a hash the answer is no, after
/// the same amount of work.
///
/// # Errors
/// Returns an error if the stored hash cannot be read.
pub async fn verify_password(password: String, hash: Option<String>) -> anyhow::Result<bool> {
    on_hashing_thread(move || {
        let stored = PasswordHash::new(hash.as_deref().unwrap_or(NO_ACCOUNT_HASH))
            .map_err(|e| anyhow::anyhow!("unreadable password hash: {e}"))?;
        match Argon2::default().verify_password(password.as_bytes(), &stored) {
            Ok(()) => Ok(hash.is_some()),
            Err(HashError::PasswordInvalid) => Ok(false),
            Err(e) => Err(anyhow::anyhow!("checking a password failed: {e}")),
        }
    })
    .await
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// A session token: 32 random bytes, in hex.
///
/// # Errors
/// Returns an error if the system's random source fails.
pub fn new_token() -> anyhow::Result<String> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("no random source: {e}"))?;
    Ok(hex(&bytes))
}

/// What the database keeps of a token. The token is random, so it needs no salt or
/// slow hash.
#[must_use]
pub fn token_hash(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

fn cookie(value: &str, max_age: i64, secure: bool) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!("{COOKIE_NAME}={value}; HttpOnly; SameSite=Lax; Path=/; Max-Age={max_age}{secure}")
}

/// The `Set-Cookie` value that signs a browser in.
#[must_use]
pub fn session_cookie(token: &str, secure: bool) -> String {
    cookie(token, SESSION_SECS, secure)
}

/// The `Set-Cookie` value that signs it out.
#[must_use]
pub fn clear_cookie(secure: bool) -> String {
    cookie("", 0, secure)
}

/// The session token a request carries. actix-web's own cookie support is switched off
/// (see `Cargo.toml`).
#[must_use]
pub fn read_cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(COOKIE)
        // Not `to_str`: another app on this host may have set a cookie that is not ASCII.
        .flat_map(|h| h.as_bytes().split(|b| *b == b';'))
        .filter_map(|pair| std::str::from_utf8(pair).ok()?.trim().split_once('='))
        .find(|(name, value)| *name == COOKIE_NAME && !value.is_empty())
        .map(|(_, value)| value.to_string())
}

/// Wrong passwords for one name before the next try has to wait.
const FREE_TRIES: u32 = 5;
const LONGEST_WAIT_SECS: u64 = 60;
/// Names remembered, so that made-up ones cannot fill the memory.
const NAMES_KEPT: usize = 1_000;

struct Tries {
    count: u32,
    last: Instant,
    wait_until: Instant,
}

/// Slows down guesses at a password, by name or another key. In memory only: a restart
/// forgets it.
#[derive(Default)]
pub struct Throttle(Mutex<HashMap<String, Tries>>);

impl Throttle {
    /// Count a try, before the password is checked so that tries sent together all count.
    ///
    /// # Errors
    /// Returns how long to wait if the name has had too many. A refused try is not
    /// counted, so asking again does not make the wait longer.
    pub fn begin(&self, name_key: &str, now: Instant) -> Result<(), Duration> {
        let mut names = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if !names.contains_key(name_key) && names.len() >= NAMES_KEPT {
            // The least tried, then the oldest. Whoever keeps names that matter in here
            // must not let made-up ones in as well: see `routes::session::Throttles`.
            let least = names.iter().min_by_key(|(_, t)| (t.count, t.last));
            if let Some(name) = least.map(|(name, _)| name.clone()) {
                names.remove(&name);
            }
        }
        let tries = names.entry(name_key.to_string()).or_insert(Tries {
            count: 0,
            last: now,
            wait_until: now,
        });
        if let Some(wait) = tries.wait_until.checked_duration_since(now) {
            if !wait.is_zero() {
                return Err(wait);
            }
        }
        tries.count = tries.count.saturating_add(1);
        tries.last = now;
        if let Some(over) = tries.count.checked_sub(FREE_TRIES) {
            // 2 s after the fifth, then 4, 8 and so on.
            let wait = 2_u64
                .checked_pow(over + 1)
                .unwrap_or(LONGEST_WAIT_SECS)
                .min(LONGEST_WAIT_SECS);
            tries.wait_until = now + Duration::from_secs(wait);
        }
        drop(names);
        Ok(())
    }

    /// Forget the tries for a name that got its password right.
    pub fn reset(&self, name_key: &str) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(name_key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use actix_web::http::header::HeaderValue;

    #[tokio::test]
    async fn a_password_matches_its_own_hash_only() {
        let hash = hash_password("correct horse".into()).await.unwrap();
        assert!(hash.starts_with("$argon2id$"), "{hash}");
        let check = |p: &str, h: Option<&str>| verify_password(p.into(), h.map(Into::into));
        assert!(check("correct horse", Some(&hash)).await.unwrap());
        assert!(!check("correct horsf", Some(&hash)).await.unwrap());
        assert!(!check("correct horse", None).await.unwrap());
        assert!(check("correct horse", Some("nonsense")).await.is_err());
        let again = hash_password("correct horse".into()).await.unwrap();
        assert_ne!(hash, again, "each hash has its own salt");
        // A wrong name must cost what a wrong password costs.
        let cost = |h: &str| h.split('$').take(4).map(String::from).collect::<Vec<_>>();
        assert_eq!(cost(NO_ACCOUNT_HASH), cost(&hash));
    }

    #[test]
    fn names_and_passwords_have_only_the_stated_limits() {
        assert_eq!(valid_name("  Ana "), Some("Ana"));
        assert_eq!(valid_name(&"é".repeat(40)).map(str::len), Some(80));
        assert_eq!(valid_name(&"a".repeat(41)), None);
        assert_eq!(valid_name("  "), None);
        assert!(valid_password(&"é".repeat(10)) && valid_password(&" ".repeat(200)));
        assert!(!valid_password(&"a".repeat(9)) && !valid_password(&"a".repeat(201)));
        assert_eq!(name_key(" ÁNA "), name_key("ána"));
    }

    #[test]
    fn tokens_are_random_and_stored_as_a_hash() {
        let (a, b) = (new_token().unwrap(), new_token().unwrap());
        assert_ne!(a, b);
        assert_eq!(a.len(), 64);
        // The published SHA-256 of "abc".
        assert_eq!(
            token_hash("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn the_cookie_cannot_be_read_by_scripts_and_is_secure_over_https() {
        assert_eq!(
            session_cookie("t0k", false),
            "cue_session=t0k; HttpOnly; SameSite=Lax; Path=/; Max-Age=7776000"
        );
        assert_eq!(
            session_cookie("t0k", true),
            "cue_session=t0k; HttpOnly; SameSite=Lax; Path=/; Max-Age=7776000; Secure"
        );
        assert_eq!(
            clear_cookie(false),
            "cue_session=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0"
        );
    }

    #[test]
    fn the_cookie_is_found_among_others() {
        let read = |lines: &[&'static str]| {
            let mut headers = HeaderMap::new();
            for line in lines {
                headers.append(COOKIE, HeaderValue::from_static(line));
            }
            read_cookie(&headers)
        };
        assert_eq!(read(&["cue_session=a"]).as_deref(), Some("a"));
        assert_eq!(read(&["x=1; cue_session=a;y=2"]).as_deref(), Some("a"));
        assert_eq!(read(&["x=1", "cue_session=a"]).as_deref(), Some("a"));
        assert_eq!(read(&["x=cue_session; not_cue_session=a"]), None);
        assert_eq!(read(&["cue_session="]), None);
        // Browsers share cookies between everything on one host, whatever is in them.
        let mut headers = HeaderMap::new();
        let other = HeaderValue::from_bytes("city=São; cue_session=a".as_bytes()).unwrap();
        headers.append(COOKIE, other);
        assert_eq!(read_cookie(&headers).as_deref(), Some("a"));
        assert_eq!(read(&[]), None);
    }

    #[test]
    fn the_sixth_try_waits_and_each_later_one_twice_as_long() {
        let t = Throttle::default();
        let mut now = Instant::now();
        for _ in 0..5 {
            assert_eq!(t.begin("ana", now), Ok(()));
        }
        for wait in [2, 4, 8, 16, 32, 60, 60] {
            assert_eq!(t.begin("ana", now), Err(Duration::from_secs(wait)));
            // Asking while waiting changes nothing.
            now += Duration::from_secs(wait - 1);
            assert_eq!(t.begin("ana", now), Err(Duration::from_secs(1)));
            assert_eq!(t.begin("bo", now), Ok(()), "another name is not slowed");
            t.reset("bo");
            now += Duration::from_secs(1);
            assert_eq!(t.begin("ana", now), Ok(()), "after {wait} s");
        }
        t.reset("ana");
        for _ in 0..5 {
            assert_eq!(t.begin("ana", now), Ok(()));
        }
    }

    #[test]
    fn made_up_names_push_out_each_other_and_not_a_name_being_guessed_at() {
        let t = Throttle::default();
        let start = Instant::now();
        for _ in 0..5 {
            t.begin("ana", start).unwrap();
        }
        for n in 0..1_100_u32 {
            let now = start + Duration::from_millis(n.into());
            t.begin(&n.to_string(), now).unwrap();
        }
        assert!(t.begin("ana", start).is_err(), "still has to wait");
        let names = t.0.lock().unwrap();
        assert_eq!(names.len(), NAMES_KEPT);
        assert!(names.contains_key("1099") && !names.contains_key("99"));
        drop(names);
    }
}
