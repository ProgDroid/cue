# Accounts, stage 1: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** cue needs a sign-in, and each account has its own ratings, statuses, badges and For you.

**Architecture:** Every personal row gets a `user_id`, and every function that touches one takes a `UserId`. A guard on the `/api` scope refuses any request without a session, except a short list, and handlers get the person from a `CurrentUser` extractor. The frontend shows one gate component instead of the app until `GET /api/session` answers 200.

**Tech Stack:** Rust, Actix-web 4.24 (`middleware::from_fn`), SQLx runtime queries, SQLite, `argon2` 0.6, `sha2` 0.11, `getrandom` 0.4; Vue 3, Pinia, vitest.

**Spec:** `docs/superpowers/specs/2026-12-21-cue-accounts-design.md` (stage 1)

**Reviewed:** `docs/superpowers/reviews/2026-12-21-cue-accounts-stage1-plan-redteam.md`; its fixes are in.

## Global Constraints

- Work on branch `accounts`. A push to `main` publishes `latest`, and Tasks 1-6 are not usable alone.
- Runtime SQLx queries only; migrations forward-only, LF, newline-terminated; `cargo clean -p cue` after adding one.
- `cargo clippy --all-targets -- -D warnings`, `cargo test`, `npm test` and `npm run build` pass at each commit that touches their side.
- No `DEFAULT` on any `user_id` column: a write that forgets the owner must fail.
- actix-web's `cookies` feature stays off (RUSTSEC-2026-0594). Read and write the header by hand.
- Read the installed source of `argon2` 0.6 before using it: its API differs from 0.5.
- Passwords: 10 to 200 characters, no other rule. Names: trimmed, 1 to 40 characters, unique ignoring case.
- Sessions last 90 days from the last visit. Tokens, passwords and hashes are never logged.
- For you's cache-key query must not read `title_embeddings` or `rated_titles` rows (existing plan test).
- Wrong name or password always reads exactly "Wrong name or password".

## Review Focus

1. The nightly sync runs before the first account is made: the plays wait for whoever claims it (Task 4). Account 1 cannot be removed while it is the one Plex and AniList feed (Task 5).
2. A session ends while cue is open (removed, reset, signed out elsewhere): the sign-in page appears at the same address, with no reload loop (Task 6).
3. The server is down or answers 500 to the session check: an error with Retry, never the sign-in or "Create your account" page (Task 6).
4. Two people claim the first account at the same moment, or two admins demote each other: exactly one claim wins, and an admin always remains (Tasks 3, 5).
5. A reverse proxy or browser caches a personal answer and shows it to the next person: personal JSON is `no-store` (Task 4).

## Files

| File | Holds |
|---|---|
| `migrations/0015_accounts.sql` | tables below |
| `src/db/users.rs` | accounts and sessions in the database |
| `src/auth.rs` | hashing, tokens, cookie text, slowed guesses, `CurrentUser`, `Admin`, the guard |
| `src/routes/session.rs`, `src/routes/users.rs` | sign-in and own password; managing people |
| `src/reset.rs` | the `reset-account` command |
| `frontend/src/api/http.ts`, `api/session.ts`, `stores/session.ts` | fetch wrapper, calls, who is signed in |
| `frontend/src/views/AccountGate.vue` | create, sign in, choose a new password |
| `frontend/src/components/AccountCard.vue`, `PeopleCard.vue` | Settings cards |

## Task 1: Rows have an owner

**Files:** create the migration and `src/db/users.rs` (the type only); modify `src/db/{mod,user_data,watch_state,catalogue}.rs`, `src/sync/{mod,anilist_ratings}.rs`, `src/services/for_you.rs`, the personal routes, and their tests.

**Produces:**
- `users(id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT, name_key TEXT UNIQUE, password_hash TEXT, is_admin INTEGER NOT NULL, must_change INTEGER NOT NULL)`, with row `(1, NULL, NULL, NULL, 1, 0)`. `AUTOINCREMENT` so a removed person's id is never reused.
- `sessions(token_hash TEXT PRIMARY KEY, user_id INTEGER NOT NULL REFERENCES users ON DELETE CASCADE, last_used INTEGER NOT NULL)`, index on `user_id`.
- `user_ratings` keyed `(user_id, imdb_id)`; `watch_state` keyed `(user_id, imdb_id, source)`; `plex_shows(user_id, imdb_id, arrived_at, episodes, played)` keyed `(user_id, imdb_id)`; `show_episodes(imdb_id, streaming_at NOT NULL)`. In `plex_shows` only `arrived_at` may be null. The migration copies the Plex half `WHERE plex_episodes IS NOT NULL` and the streaming half `WHERE streaming_at IS NOT NULL`. All `user_id` columns reference `users ON DELETE CASCADE`. Existing rows go to user 1 with every other column unchanged, `rated_at` and `source` included.
- `db::users::UserId(pub i64)` (Copy, Eq, Hash, sqlx transparent), `UserId::OWNER = UserId(1)`.
- `user: UserId` is the argument after the pool in `user_data::{set_rating, clear_rating, import_ratings, replace_anilist_ratings}`, `watch_state::{load, set_manual, replace_plex, replace_anilist}`, `catalogue::{fetch_catalogue, fetch_title}` and `anilist_ratings::sync`. `record_streaming` stays shared.
- `run_sync` stores Plex plays, and `try_start` the AniList list, for `UserId::OWNER`, which always exists. Routes and For you pass `UserId::OWNER` until Tasks 2 and 4.

- [ ] Migration test `accounts_migration_gives_everything_to_account_1`: build the 0014 schema with a cue rating, an AniList rating with an old `rated_at`, one `watch_state` row per source, and three `show_episodes` rows: all four values, streaming only, and Plex counts with no arrival. Migrate. Expect the same `watch_state::load` result as before, both ratings with their dates and sources, `plex_shows` = the Plex half, `show_episodes` = the streaming half, and no empty halves in either.
- [ ] Two-account tests, one per function above: B rates, clears, marks, imports, and gets a Plex and an AniList replace, including empty ones; A's `load`, `fetch_catalogue` and `fetch_title` are identical before and after. Same title rated 9 by A and 3 by B: each reads their own.
- [ ] The other direction, `what_a_has_never_changes_bs_result`: run `replace_plex`, `replace_anilist`, `replace_anilist_ratings` and `import_ratings` for B in a database with A's rows and in one without; B's rows are the same. Include a show A finished and B is halfway through: B stays In progress.
- [ ] `one_persons_plex_arrival_is_not_anothers`: A's show grows from 10 to 11 episodes and gets the badge; B, who watched 10 on their own profile and has not been synced again, does not. A streaming arrival reaches both.
- [ ] `a_write_without_an_owner_fails`: a raw insert into each of the three tables without `user_id` is an error.
- [ ] Implement, `cargo clean -p cue`, run tests and lint, commit.

## Task 2: For you per person

**Files:** modify `src/services/for_you.rs`, `src/db/embeddings.rs` (plan test), `src/routes/for_you.rs`, `src/sync/mod.rs`, `src/main.rs`.

**Produces:** `ForYouService::get(&self, pool, user: UserId)`; `warm(&self, pool)` prepares every account in id order and drops cached results of accounts that are gone. The cache keeps one shared `VectorSet` and `HashMap<UserId, (ResultKey, ForYouResult)>`. In `RESULT_KEY_SQL`, `?2` limits the six personal subqueries (three on `user_ratings`, three on `watch_state`). The mixed `show_episodes` sum splits into a personal one on `plex_shows.arrived_at` and a shared one on `streaming_at`.

- [ ] `each_person_gets_their_own_ranking`: opposite ratings give A and B different orders; neither list holds a title that person has watched; `vector_builds()` is 1.
- [ ] `another_persons_change_does_not_recompute_mine`: B rates, marks and gets a Plex arrival; `get(A)` returns the same result and `computations()` does not grow. The same changes by A do recompute A's.
- [ ] `warm_prepares_everyone_and_forgets_the_removed`.
- [ ] Keep `embedding_queries_never_read_the_vector_rows` passing with the new query.
- [ ] Implement, test, commit.

## Task 3: Accounts, passwords and sessions

**Files:** create `src/auth.rs`; extend `src/db/users.rs`; modify `Cargo.toml`, `src/lib.rs`.

**Produces, in `auth`:**
- `hash_password(String) -> anyhow::Result<String>` and `verify_password(String, Option<String>) -> anyhow::Result<bool>`, both async on the blocking pool, at most two at a time. A `None` hash still does the work against a fixed dummy hash, then answers false.
- `new_token() -> anyhow::Result<String>` (32 random bytes, hex); `token_hash(&str) -> String` (SHA-256, hex).
- `session_cookie(token, secure: bool) -> String` = `cue_session=…; HttpOnly; SameSite=Lax; Path=/; Max-Age=7776000`, plus `; Secure`; `clear_cookie(secure) -> String`; `read_cookie(&HeaderMap) -> Option<String>`.
- `Throttle::begin(&self, name_key: &str, now: Instant) -> Result<(), Duration>` counts the try before it is checked; `Throttle::reset(&self, name_key)`. The 6th try waits 2 s, then 4, 8 … up to 60 s. A try made while waiting is refused and does not extend the wait. At most 1,000 names; the oldest is dropped.

**Produces, in `db::users`:**
- `Account { id, name, is_admin, must_change }`; `AccountError { NameTaken, LastAdmin, FeedsAccount, NotFound, AlreadySetUp, Db(anyhow::Error) }`.
- `needs_setup(pool)` (row 1 exists without a password); `claim_first(pool, name, hash) -> UserId`, one `UPDATE … WHERE id = 1 AND password_hash IS NULL`.
- `create`, `list`, `credentials(name)`, `set_password(id, hash, must_change, keep: Option<&str>)` (ends every other session in the same transaction), `set_admin`, `remove`. The last two take `BEGIN IMMEDIATE` and refuse to leave no admin. `remove` also refuses account 1 (`FeedsAccount`): in this stage the server's Plex and AniList settings feed it, ids are never reused, and the feeds would stop with nobody told. Stage 2 lifts this.
- `start_session`, `find_session(token_hash, now) -> Option<(Account, touched: bool)>` (over 90 days: deleted, `None`; `last_used` is written at most once a day), `end_session`, `end_all_sessions(id)`.

- [ ] Tests: hash round trip, wrong password, `None` hash; two tokens differ; cookie text with and without `Secure`; cookie read among others, across two headers, and absent; throttle timings with a made-up clock, reset on success, one name does not slow another.
- [ ] Tests: second claim is `AlreadySetUp`, also when both run at once; "Ana" and "ana" and "ÁNA"/"ána" clash; session valid at 89 days and gone at 91; password change keeps only the named session; removing a person removes their sessions, ratings, marks and `plex_shows` and nobody else's; removing or demoting the last admin is refused, also when two admins do it to each other at once.
- [ ] Implement, `cargo audit` if installed (CI runs it), test, commit.

## Task 4: The guard and signing in

**Files:** create `src/routes/session.rs`; modify `src/auth.rs`, `src/routes/*.rs`, `src/main.rs`.

**Produces:**
- `auth::guard`, wrapped around the `/api` scope inside `routes::configure`, so every test meets it. Open, by exact method and path: `GET /api/health`, `POST /api/session`, `POST /api/setup`. Everything else without a valid session is 401 `{"error":"signed_out","setupNeeded":bool}`, or a 303 to `/` when `Accept` names `text/html` (a "Watch on" link opened after the session ended). A database error in the guard is 500, never 401. The scope gets a default 404, so an unknown `/api` path no longer answers with the app page.
- An account with `must_change` gets 403 `{"error":"password_change_required"}` everywhere except `GET /api/session`, `DELETE /api/session` and `PUT /api/password`.
- The guard renews the cookie when `touched`, and adds `Cache-Control: no-store` to answers that set none. Artwork changes from `public` to `private, max-age=86400`.
- Extractors `CurrentUser { id: UserId, name: String, admin: bool }` (401 if the guard did not run) and `Admin(CurrentUser)` (403 `{"error":"admin_only"}`). All personal handlers take `CurrentUser`; `POST /api/sync` takes `Admin`.
- `POST /api/setup {name, password}`: 200 and signed in, 409 `already_set_up`. `POST /api/session {name, password}`: 200, 401 `wrong_login`, 429 `{"error":"slow_down","retryAfter":seconds}`. `GET /api/session`: `{name, admin, mustChange}`. `DELETE /api/session` and `DELETE /api/sessions` sign out here and everywhere. `PUT /api/password {current, new}`: 200, 403 `wrong_password` (not 401), with its own `Throttle`, so guesses at the sign-in page cannot block it. Bad input is 400 `invalid_name` or `invalid_password`.
- `Secure` is set when `connection_info().scheme()` is `https`, which reads the proxy's forwarded header.
- Test helper `auth::testing::sign_in(pool, UserId) -> (header name, value)`, used by the existing route tests.

- [ ] First move the 14 test apps that mount handlers themselves (`user_data.rs` 10, `sync.rs` 3, `for_you.rs` 1) onto `routes::configure`, as `import.rs` does. No test builds a `CurrentUser` by hand.
- [ ] `every_route_needs_a_session`: a table of every method and path in `configure` except the three open ones, plus `/api/nonsense`; all 401 without a cookie, with a made-up one, and with an expired one. A comment in `configure` points at the table. Signed in, `/api/nonsense` is 404. With the `sessions` table dropped, the answer is 500.
- [ ] Two accounts through the routes: catalogue, detail, rating, status, import and For you each answer for the caller only.
- [ ] Setup, sign-in, throttle (429 on the 6th), sign out here and everywhere, password change (other device signed out, this one kept), `must_change`, admin-only sync, `no-store` on the catalogue, `Secure` with `X-Forwarded-Proto: https` and not without.
- [ ] A sync before setup stores plays for account 1; claiming it then shows them.
- [ ] Implement, test, commit.

## Task 5: Managing people, and the way back in

**Files:** create `src/routes/users.rs`, `src/reset.rs`; modify `src/routes/mod.rs`, `src/main.rs`, `src/lib.rs`.

**Produces:**
- All take `Admin`: `GET /api/users` → `[{id, name, admin}]`; `POST /api/users {name, password}` → 201, `must_change` on; `PUT /api/users/{id}/password {password}` → `must_change` on, their sessions end; `PUT /api/users/{id}/admin {admin}`; `DELETE /api/users/{id}`. Errors: 404, 409 `name_taken`, 409 `last_admin`, 409 `feeds_account`, 400 as above. Resetting your own password here is 409 `use_password_change`.
- `cue reset-account` lists id, name and admin. `cue reset-account <id> <new name>` sets the name, makes the account an admin, sets and prints a random 16-character password with `must_change`, and ends its sessions. `main` handles it after opening the database and before anything else starts.

- [ ] Add the five routes to the table in `every_route_needs_a_session`.
- [ ] Route tests for each line above, and every one 403 for a non-admin with nothing changed.
- [ ] `reset::run(pool, args) -> anyhow::Result<String>` tests: list, reset then sign in with the printed password, unknown id, name taken, an unclaimed account 1 becomes claimed.
- [ ] Implement, test, commit.

## Task 6: The gate in the browser

**Files:** create `frontend/src/api/{http,session}.ts`, `stores/session.ts`, `views/AccountGate.vue`; modify `App.vue`, `AppHeader.vue`, every `api/*.ts`, `services/askService.ts`, and tests.

**Produces:**
- `apiFetch(input, init?)`: as `fetch`, but a 401, or a 403 `password_change_required`, calls `useSession().ended()`. Every `/api` call uses it except those in `api/session.ts`.
- `useSession`: `state: 'loading' | 'error' | 'setup' | 'signedOut' | 'mustChange' | 'in'`, `name`, `admin`, `load()`, `ended()`. `ended()` reloads the page once; the page then finds out by `GET /api/session` where it stands.
- `App.vue` shows the app only when `in`; the address never changes, so signing in returns to it. A successful sign-in, setup, sign-out or forced change ends in `location.reload()`. Before reloading after a sign-in, it asks `GET /api/session`; a 401 there means the browser refused the cookie, and it says "Your browser did not keep the sign-in. If you have used cue over https here, open that address instead."
- `AccountGate.vue`: "Create your account" (name, password twice), "Sign in" (name, password), "Choose a new password" (current, new twice). Real `<form>`, labels, `autocomplete` `username`, `current-password`, `new-password`; fits 360 px wide; on plain `http:` other than localhost it says "This connection is not encrypted. Others on the network could read your password."
- The header avatar shows the first letter of the name, upper case.

- [ ] Tests: each state shows its own form and never mounts `BrowseView`; a 500 or a network failure shows Retry; wrong login, 429 with the seconds, mismatched and short passwords show their message and keep the name; a 401 from the catalogue calls `ended()` once for ten parallel calls; the encryption line by protocol; the avatar letter.
- [ ] A test that no file under `frontend/src` outside `api/http.ts` and `api/session.ts` calls bare `fetch(`.
- [ ] Implement, `npm test`, `npm run build`, commit.

## Task 7: Settings

**Files:** create `AccountCard.vue`, `PeopleCard.vue`; modify `SettingsView.vue`, `api/session.ts`, tests.

**Produces:** `AccountCard` for everyone (change password, Sign out, Sign out everywhere). `PeopleCard` and the "Sync now" button only when `admin` is true. People: add, reset password, make or unmake admin, Remove, which asks "Remove <name>? Their ratings and statuses are deleted too." Nobody sees Remove or Reset password on their own row. `feeds_account` reads "This account receives the server's Plex and AniList data, so it can't be removed yet."

- [ ] Tests: a non-admin sees neither the people list nor "Sync now", and `GET /api/users` is never called; each action calls its route and refreshes the list; cancelling a removal sends nothing; `name_taken` and `last_admin` have plain messages.
- [ ] Implement, `npm test`, `npm run build`, commit.

## Task 8: Try the upgrade, then the documents

- [ ] Build the binary, run it from a scratch directory with no keys on a database made by the current release (28 seed titles given IMDb ids, ratings, statuses). Add by script: small made-up vectors for the current model name, ratings of 7 or more on at least 3 titles and low ones on others, and the three kinds of episode row from Task 1. **Before comparing**, check on the old binary that For you has `basis` 3 or more and ids, and that a badge shows. Then compare `/api/catalogue` and `/api/for-you` from both binaries for account 1: identical. Control: with one rating's date changed, or the ratings reversed, the comparison must fail.
- [ ] In a browser at desktop and phone width: create the account, add a second person, sign in as them in a private window, change the first password, rate the same title differently, sign out everywhere, open a deep link signed out, `cue reset-account`.
- [ ] README: replace the "no authentication" warning (now: sign in, use HTTPS or a VPN away from home), the first-visit step, `reset-account`, and that the update cannot be undone without a copy of the database. Mark D7 as replaced in the 2026-06-21 spec. Add the `UserId` and guard rules to `CLAUDE.md`.
- [ ] Merge to `main`, wait for CI, then tell the user: copy the database, pull, create the account at once. Hand off.
