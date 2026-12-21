# Each person's own Plex and AniList: Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Each account gets its Plex plays and AniList list from that person's own profile and list.

**Architecture:** A `connections` row says which Plex profile or AniList list feeds a person. `sync::people::People` reads them: the nightly sync calls it for everybody after the catalogue, and routes call it for one person. It reads first and then stores through `db::connections`, whose transactions check that the connection is still the same. Other Plex profiles are reached by switching at plex.tv with the server's own token (`sync::plex_home`).

**Tech Stack:** Rust, Actix-web 4, SQLx runtime queries, SQLite, `reqwest`, `roxmltree` 0.21 (new; plex.tv answers these calls in XML); Vue 3, Pinia, vitest.

**Spec:** `docs/superpowers/specs/2026-12-21-cue-own-plex-anilist-design.md`

**Reviewed:** `docs/superpowers/reviews/2026-12-21-cue-own-plex-anilist-plan-redteam.md`; its fixes are in.

## Global Constraints

- Work on branch `own-plex-anilist`. A push to `main` publishes `latest`, and Tasks 1-5 are not usable alone.
- Runtime SQLx queries only; migrations forward-only, LF, newline-terminated; `cargo clean -p cue` after adding one.
- `cargo clippy --all-targets -- -D warnings`, `cargo test`, `npm test` and `npm run build` pass at each commit that touches their side.
- Every function that touches personal data takes a `UserId`. No `DEFAULT` on a `user_id` column.
- HTTP clients come from `crate::http`. The frontend calls the server through `apiFetch`.
- Tokens and AniList names are never logged and never sent to the browser of anybody else. Errors kept in the database are the codes below, never upstream text.
- No test contacts plex.tv, a Plex server or AniList.
- A read by hand gives up after 45 s (a reverse proxy may stop waiting at 60). The limit covers the reading, never the transaction that stores it.
- All AniList requests, the weekly scores included, are at least 2 s apart, across everybody.

## Review Focus

1. The host replaces `PLEX_TOKEN` with one of another Plex account: account 1 keeps its rows and gains none (Task 4).
2. Somebody disconnects or changes while the nightly read of the old source is under way: neither its data nor its error comes back (Tasks 1, 4).
3. plex.tv is down for a night: account 1 is still fed, everybody else keeps last night's data and sees why (Task 4).
4. The Plex server lets the local network in without a sign-in: no other profile can be connected, and the message says why (Tasks 2, 5).
5. `PLEX_TOKEN` is revoked, or the Plex server is off for days: everybody fed by Plex, account 1 included, sees it and gets the mark, and the message names the right cause (Tasks 2, 4, 6).
6. On the day of the update, before any nightly sync, somebody presses Read again on account 1 or connects a second person: no Watched mark is lost and nobody else gets the main profile (Task 4).

## Files

| File | Holds |
|---|---|
| `migrations/0016_connections.sql` | the table, and account 1's row |
| `src/db/connections.rs` | rows, and every write that needs the connection to be current |
| `src/sync/plex_home.rs` | plex.tv: whose token, the profiles, switching, a person's plays |
| `src/sync/anilist_ratings.rs` | reading a list (whose, entries) apart from storing it |
| `src/sync/people.rs` | `People`: nightly for everybody, connect and disconnect for one |
| `src/routes/connections.rs` | the routes |
| `frontend/src/api/connections.ts`, `components/PlexLink.vue`, `components/AniListForm.vue` | calls; the Plex part of a row; the AniList part of the account card |

## Task 1: Connections in the database

**Files:** create the migration and `src/db/connections.rs`; modify `src/db/{mod,watch_state,user_data,two_accounts_tests}.rs` and the callers of the three changed functions in `src/sync/{mod,anilist_ratings}.rs` and `src/services/for_you.rs`.

**Produces:**
- `connections(user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE, source TEXT NOT NULL CHECK (source IN ('plex','anilist')), account TEXT NOT NULL, label TEXT NOT NULL, checked_id INTEGER, libraries TEXT, read_at INTEGER, error TEXT, failing_since INTEGER, PRIMARY KEY (user_id, source))` and a unique index on `account` where `source = 'plex'`. The migration inserts `(1, 'plex', '', '')`. For Plex, `account` is the person's plex.tv id and `''` means "whoever owns `PLEX_TOKEN`, not yet known". For AniList, `account` and `label` are the name and `checked_id` is AniList's id of its owner.
- `enum Source { Plex, Anilist }`; `struct Connection { user: UserId, source: Source, account: String, label: String, checked_id: Option<i64>, libraries: Option<String>, read_at: Option<i64>, error: Option<String>, failing_since: Option<i64> }`.
- `enum Problem { TokenRefused, PlexTv, PlexServer, OpenServer, WrongPerson, ProfileGone, HasPin, NotShared, NoLibraries, LibraryMissing, AnilistDown, IdMapDown, NoSuchList, EmptyList, NoScores, TooSlow }` with `code() -> &'static str` in snake case (`plex_tv`, …).
- `all(pool) -> Vec<Connection>`, `of(pool, user) -> Vec<Connection>`.
- `struct PlexRead { records: Vec<WatchRecord>, libraries: String }`; `struct ListRead { owner: i64, states: Vec<(String, Mark, i64)>, ratings: Vec<SyncedRating> }`.
- `refresh_plex(pool, &Connection, &PlexRead, now) -> anyhow::Result<Option<usize>>` and `refresh_anilist(pool, &Connection, &ListRead, now) -> anyhow::Result<Option<usize>>`: one `BEGIN IMMEDIATE` transaction that answers `None`, storing nothing, unless a row with this user, source and account exists and its `read_at` is still the one in the `Connection` given (so a slow nightly read cannot overwrite a newer one by hand); sets `read_at`, `libraries` or `checked_id`, clears the error.
- `connect_plex(pool, user, account, label, &PlexRead, now) -> Result<usize, ConnectError>` and `connect_anilist(pool, user, name, &ListRead, now)`: one transaction; if the account differs from the stored one, first delete what that source said; then upsert and store. `ConnectError { Taken, NoSuchUser, Db }`.
- `disconnect(pool, user, source) -> anyhow::Result<bool>`: deletes the row and what the source said, in one transaction.
- `note_failure(pool, &Connection, Problem, now)`: same check; keeps the first `failing_since`.
- `watch_state::replace_plex`, `watch_state::replace_anilist` and `user_data::replace_anilist_ratings` take `&mut Transaction<'_, Sqlite>` instead of the pool; the existing tests call them through small `#[cfg(test)]` helpers of the same shape as today.

- [ ] Migration test `connections_migration_gives_account_1_the_main_profile`: a 0015 database with rows; afterwards account 1 has the one row above, nobody else has any, and `rows`/`shown` for account 1 are unchanged.
- [ ] `a_refresh_after_a_disconnect_stores_nothing` and `..._after_a_change_...`, for both sources: `rows` identical, answer `None`, and `note_failure` with the old connection writes nothing.
- [ ] `an_older_read_does_not_overwrite_a_newer_one`, nor does its error.
- [ ] `changing_replaces_what_the_old_source_said`: a Watched film of the old profile is gone, a hand-made status and an IMDb rating stay. Connecting the same account again keeps a Watched film that Plex no longer has.
- [ ] `disconnecting_removes_only_that_source_of_that_person`, both sources, with B holding the same titles.
- [ ] `one_profile_feeds_one_person`: B connecting A's profile is `Taken` and changes nothing. The same AniList name for both is fine.
- [ ] `a_list_is_stored_whole_or_not_at_all`: a trigger makes the rating insert fail; the statuses are as before.
- [ ] In `two_accounts_tests`: refresh, connect, disconnect and failure for B change no row of A's, and the reverse. `connections` joins the tables in `removing_a_person_removes_what_is_theirs_and_nothing_else`.
- [ ] Implement, `cargo clean -p cue`, test, lint, commit.

## Task 2: Reading another Plex profile

**Files:** create `src/sync/plex_home.rs`; modify `Cargo.toml`, `src/sync/{mod,plex}.rs`.

**Consumes:** `Problem`, `PlexRead`.

**Produces:**
- `PlexClient::plays(&self) -> anyhow::Result<PlexRead>`: `fetch` without the titles; `libraries` is the sorted keys of the film and show sections joined with `,`. `Fetched.plays` becomes `Option<PlexRead>`.
- `PlexHome::new(server_url, token)`, with `with_cloud(self, url)` for tests; `https://plex.tv` otherwise.
- `struct Profile { id: String, name: String, pin: bool, main: bool }`.
- What plex.tv answers, as the check of 2026-12-21 relied on it. The fake answers in exactly this shape:

| Call | Status | Read from it |
|---|---|---|
| `GET /api/home/users` | 200 | one `<User>` per profile: `id`, `title`, `username`, `admin`, `restricted`, and `protected="1"` for a PIN. `restricted` only means a managed profile; both that were tried had it |
| `POST /api/home/users/{id}/switch` | **201** | `authenticationToken` on the outer element |
| `GET /api/v2/user` with a person's token | 200 | `id` on the outer element |
| `GET /api/v2/resources?includeHttps=1` with it | 200 | the `<resource>` whose `clientIdentifier` is the server's machine id: its `accessToken` |
| `GET {server}/library/sections` with a made-up token | 401 | refused, as it should be. `/identity` answers everybody, so it proves nothing |

  Never seen: a profile with a PIN (`protected` is from the script, not from an answer), and the list of a host without a Plex Home.
- `token_owner(&self) -> Result<String, Problem>` (`GET /api/v2/user`), `profiles(&self) -> Result<Vec<Profile>, Problem>` (`main` when the id is the token owner's; name from `title`, else `username`; the token owner is added if the list lacks them).
- `read(&self, id: &str, seen: Option<&str>) -> Result<PlexRead, Problem>`: the spec's four checks in order, through `POST /api/home/users/{id}/switch`, `GET /api/v2/user` and `GET /api/v2/resources?includeHttps=1`; `seen` is the stored `libraries`, `None` when read by hand.
- Every plex.tv call sends `Accept: application/xml`, `X-Plex-Product: cue` and `X-Plex-Client-Identifier: cue-<machineIdentifier>`, with the machine id from the server's `/identity`.
- 401 to the server's own token, from plex.tv or the Plex server, is `TokenRefused`.
- A switch refused with 401 or 403 for a profile whose list entry has a PIN is `HasPin`; an id missing from the list is `ProfileGone`; other statuses and timeouts are `PlexTv`.

- [ ] Read the installed `roxmltree` source for `Document::parse`, `descendants` and `attribute` first.
- [ ] A fake plex.tv and Plex server on one `actix_web::HttpServer`, as `routes/images.rs` does it: per token its owner and plays, knobs for each failure, and a list of the calls it got.
- [ ] `each_profile_gives_its_own_plays` for two profiles, and `the_token_owner_is_the_main_profile`.
- [ ] `nothing_is_read_when` as a table: open server → `OpenServer`; token of somebody else → `WrongPerson`; server missing from resources → `NotShared`; no film or show section → `NoLibraries`; `seen = "1,2"` and only `1` → `LibraryMissing`, and fine with `seen = None`; profile gone; PIN; 401 to the server's own token → `TokenRefused`; 500 and garbage at each plex.tv step → `PlexTv`; 500 from the server → `PlexServer`. In every row before the last check the fake got no library call with that person's token.
- [ ] `the_same_client_id_every_time`, and it is not the token.
- [ ] Implement, test, `cargo deny`/`cargo audit` if installed, commit.

## Task 3: Reading an AniList list

**Files:** modify `src/sync/anilist_ratings.rs`, `src/sync/anilist.rs`.

**Produces:**
- `LIST_QUERY` also asks `user{id}`. `struct AniList { client, url }` with `AniList::new()` and `with_url(url)`; one shared `Gap` (a `tokio::sync::Mutex<Option<Instant>>` and `wait(&self)`) keeps every request to AniList `REQUEST_GAP` apart, those of `anilist::enrich` included.
- `AniList::read(&self, name: &str, map: &AnimeIdMap) -> Result<ListRead, Problem>`. A 404 or "not found"/"private" error is `NoSuchList`; anything else that fails is `AnilistDown`. A failure of `load_map`, which reads from another site, is `IdMapDown`.
- `unexpected(read: &ListRead, before: &Connection, had: (bool, bool)) -> Option<Problem>`: `WrongPerson` if `checked_id` differs, `EmptyList` or `NoScores` if there were rows or scores and now there are none. Used by the nightly read only.
- `load_map` holds a static async mutex, so a connect and a sync cannot read each other's half-written file.
- The old `sync` stays, on top of `read` and Task 1's functions, until Task 4 removes it.

- [ ] `a_list_says_whose_it_is`; a list of two chunks; unknown user, private user, 500, garbage.
- [ ] `Gap` on its own, without a server, on tokio's paused clock (add tokio's `test-util` as a dev-dependency): two waits at once are 2 s apart. A paused clock breaks real requests, so no test combines the two.
- [ ] `unexpected` as a table, including: nothing before and nothing now is fine.
- [ ] Keep the existing averaging and status tests, on `read`.
- [ ] Implement, test, commit.

## Task 4: Everybody's nightly read

**Files:** create `src/sync/people.rs`; modify `src/sync/mod.rs`, `src/main.rs`, `src/config.rs` (comment).

**Produces:**
- `People::new(pool, data_dir: Option<PathBuf>, plex: Option<PlexHome>, embedder)`, with `with_anilist(AniList)` for tests.
- `check_token(&self)`: compares a SHA-256 of `PLEX_TOKEN` with `app_meta` `plex.token_hash`. Same and `plex.token_id` known (neither absent nor `'?'`): done, without plex.tv. Otherwise asks `token_owner`. Answer: store hash and id, and turn an `account = ''` row into it. No answer: with no hash stored yet, change nothing; with a different one, store `plex.token_id = '?'` and leave the hash, so that it is asked again. An old token that comes back is asked about too. If the id already belongs to another row, the `''` row is removed instead of clashing with it.
- **`profiles` and `connect_plex` run `check_token` first** and refuse with its problem while the id is unknown. Before that, account 1's row says `''`, so its own profile would count as another one.
- `main_person(pool) -> Option<Connection>` in `db::connections`: with `plex.token_id` absent the row with `account = ''`, else the row whose account equals it.
- `run_sync` stores a source's plays with `refresh_plex` for `main_person`, or for nobody. For the main profile a missing library is not a failure: the catalogue read already treats it as removed.
- When the Plex source fails in `run_sync`, `note_failure` for `main_person`: `TokenRefused` for a 401, else `PlexServer`.
- `sync_all(&self)`: every Plex connection that is not the main person's, then every AniList one, one after another; a failure is noted and logged as `account {id}: {source}: {code}`, and the next goes on. Then one `backfill_rated`.
- `connect_plex(&self, user, profile_id) -> Result<Connected, Refused>`, `connect_anilist(&self, user, name)`, `disconnect(&self, user, source)`; `Connected { films, shows, titles, scores }`. The reading in the first two runs under the 45 s limit (`TooSlow`) and embed new rated titles in a spawned task afterwards. `Refused` is a `Problem`, `Taken`, `NoSuchUser`, or a database error. Picking the main profile reads with `PlexClient::plays`.
- `move_anilist_name(&self, name: Option<&str>)`, at start-up: once per database (`app_meta` `anilist.moved`), and only if account 1 exists and has no AniList connection; the owner's id is filled in at the first read. A name set later is ignored with one log line that does not show it.
- `SyncRunner::new(pool, sources, embedder, anilist_dir, people: Option<Arc<People>>, for_you)`: `check_token`, `run_sync`, `anilist::enrich`, `sync_all`, then `warm`.

- [ ] `everybody_gets_their_own`: A on the main profile, B on another, both with lists; each gets theirs.
- [ ] `one_failure_stops_nobody`: B's switch fails and C's works; C is stored, B keeps yesterday's rows and has `plex_tv` with `failing_since`, which the second failing night does not move and a good one clears.
- [ ] `reading_again_on_the_first_day_loses_nothing`: a migrated database with a Watched film gone from Plex and a finished show that gained an episode; Read again before any sync; both are as before. With plex.tv down it is refused and nothing changes.
- [ ] `the_main_profile_is_not_free_on_the_first_day`: another person picking it before any sync is refused.
- [ ] `a_dead_token_is_named_for_everybody`: 401 from plex.tv and from the server; account 1 and B both get `token_refused` and `failing_since`. A server that is off gives account 1 `plex_server`.
- [ ] `the_old_token_coming_back_feeds_account_1_again`.
- [ ] `a_new_token_brings_account_1_nothing_of_somebody_elses`, with plex.tv answering another id, and with it down; the catalogue syncs in both. When that other person is B's profile, B gets the plays.
- [ ] `plex_tv_down_does_not_stop_the_main_profile`; `before_plex_tv_first_answers_account_1_is_fed_as_before`; then the row gets its id.
- [ ] `the_anilist_name_moves_once`: not again after a disconnect and restart, not over a name already there, not without account 1.
- [ ] `a_disconnect_during_a_read_wins`: the fake holds its answer until the disconnect is done.
- [ ] `a_slow_connect_gives_up_and_changes_nothing` with a short limit injected, and one where the storing is slow: it is stored and says so.
- [ ] The AniList tests in `sync/mod.rs` and `plays_synced_before_the_first_account_wait_for_it` still pass.
- [ ] Implement, test, commit.

## Task 5: Routes, and removing account 1

**Files:** create `src/routes/connections.rs`; modify `src/routes/{mod,session,users,accounts_tests}.rs`, `src/db/users.rs`, `src/main.rs`.

**Produces:**
- `GET /api/connections` (own): `{"plexAvailable": bool, "plex": C|null, "anilist": C|null}` with `C = {"label", "readAt", "error"}`; the label of an unchecked main profile is `"Main profile"`, and without Plex settings a `''` row that was never read is `null`.
- `PUT /api/connections/anilist {"name"}` (own; trimmed, 1 to 40 characters, else 400 `invalid_name`), `DELETE /api/connections/{plex|anilist}` (own).
- `GET /api/plex/profiles` (`Admin`): `[{"id","name","pin","main","takenBy": userId|null}]`; 409 `plex_not_set_up` without Plex settings.
- `PUT /api/users/{id}/plex {"profile": id|null}` and `DELETE /api/users/{id}/plex` (`Admin`). `null` is "Read again": the profile already connected, else 409 `not_connected`.
- Connecting answers 200 with `{"films","shows"}` or `{"titles","scores"}`; a `Problem` is 502 with its code, or 409 for `token_refused`, `open_server`, `has_pin`, `not_shared`, `no_libraries`, `profile_gone`, `wrong_person`, `no_such_list`; 409 `profile_taken`; 404 `not_found`. Disconnecting is 204, also when there was nothing.
- `GET /api/users` adds `"plex": C|null` and `"anilist": {"readAt","error"}|null`. `GET /api/session` adds `"attention": bool`: one of this person's own sources has been failing for three days.
- `users::remove` treats account 1 like any other. `AccountError::FeedsAccount` and `feeds_account` go, here and in the frontend.

- [ ] Add the six routes to `CLOSED`; `nobody_else_can_manage_people` covers the three admin ones.
- [ ] Through the routes with the fake Plex: connect B, B's catalogue shows it, A's does not; B sees the connection, and A sees B's error but nowhere B's AniList name.
- [ ] Each refusal above with its status and code; a refused connect leaves the old connection and rows.
- [ ] Removing account 1 when another admin exists: its rows are gone, setup stays closed (`needs_setup` false, 409), a sync with the main profile unconnected stores plays for nobody, and the other admin can then connect it. The last admin still cannot be removed.
- [ ] `attention` at 2 days and 23 hours, and at 3 days.
- [ ] Implement, test, commit.

## Task 6: Settings

**Files:** create the three frontend files above; modify `components/{PeopleCard,AccountCard,AppHeader}.vue`, `api/{http,users,session}.ts`, `stores/session.ts`, `design/account-cards.css`, and tests.

- [ ] `PlexLink` in every row of People: not connected, connected, failing; Connect loads the profiles only when pressed; taken ones, and those with a PIN except the main one, are disabled with the reason; the result line, with "Nothing has been played on this profile. Is it the right one?" when both counts are 0.
- [ ] `AniListForm` and the Plex line in the account card; Disconnect for one's own Plex.
- [ ] Change and Disconnect ask first with the spec's sentence and do nothing on no. Read again does not ask.
- [ ] A message for every code of Task 5, saying what to do. For `library_missing`, `empty_list` and `no_scores`: that reading again by hand accepts it, and for `library_missing`, to somebody who is not an admin, to ask one. For `token_refused`: that `PLEX_TOKEN` no longer works and the host has to set a new one.
- [ ] While a connect runs the buttons are off and it says "Reading from Plex…"; the catalogue is reloaded after one's own data changed.
- [ ] The avatar's mark when `attention`, also in its label for a screen reader; asked for again after a connect or disconnect.
- [ ] The row says nothing about Plex when it is not set up and not connected.
- [ ] Implement, `npm test`, `npm run build`, look at it in a browser at 1280 and 360 px, commit.

## Task 7: Documents, checks and release

- [ ] README: Accounts (own Plex and AniList, who can be connected, what a new `PLEX_TOKEN` does), `ANILIST_USERNAME` (read once), "copy the database first" and "do not change `PLEX_TOKEN` in the same step" for this update, the `reset-account` example without assuming account 1. CLAUDE.md: the owner rule (`UserId::OWNER` is only the account that setup claims), reads go through `People`, writes through `db::connections`. `UserId::OWNER`'s comment.
- [ ] Break each check on purpose in a scratch copy, one at a time: the four Plex checks, the token check, the AniList id, every `user_id` and `account` filter in `db/connections.rs`. Each must fail a test.
- [ ] Upgrade check: a database made by the current release with ratings, statuses and all sources; catalogue, details and For you of account 1 are identical, and after one sync against the fake Plex too.
- [ ] Final gate, then a fresh reviewer on the whole branch. Fix.
- [ ] **One real read before merging.** The user runs a small command in their own terminal, with the token at a hidden prompt as in the earlier check: it uses the branch's own `PlexHome` to list the profiles and read one, and saves only counts, statuses and problem codes. Not merged until that works, because the update cannot be undone.
- [ ] Merge, push, wait for CI, hand off.
- [ ] Tell the user: copy the database, update, connect the second person's profile. File a bead to confirm on the live server: the first nightly read of another profile, and whether Plex sends that person a message.
