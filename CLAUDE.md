# cue — project guide

Self-hosted personal media-discovery app. **Backend:** Rust + Actix-web + SQLx + SQLite. **Frontend:** Vue 3 + TypeScript + Pinia (Plan 2). A single Docker container serves the Vue build as static files alongside the REST API.

**Design & plans:** design spec at `docs/superpowers/specs/2026-06-21-cue-design.md` (architecture decisions D1–D9); implementation plans at `docs/superpowers/plans/`. Built as a 5-plan sequence: foundation → frontend → ask engine → catalogue sync → user-data writes.

## Backend conventions (non-obvious — follow these)

- **Crate is lib + bin.** Modules live in `src/lib.rs` as `pub mod …`; `src/main.rs` is a thin binary that consumes them via the `cue::` path. Declare new modules in `lib.rs`, not `main.rs`, so `cargo test --lib` works.
- **SQLx: runtime queries only** (`sqlx::query` / `query_as` / `query_scalar`). Do NOT use the compile-time `query!` / `query_as!` macros — the project must build with no live `DATABASE_URL` and no offline cache.
- **Migrations are embedded at COMPILE time** by `sqlx::migrate!("./migrations")`. After adding a `migrations/NNNN_*.sql` file, run `cargo clean -p cue` (or otherwise force a full rebuild) before `cargo test` — incremental builds don't re-run the macro when only a new `.sql` file is added (its token input is unchanged), so the migration silently won't apply and tests see the old schema. Migrations are forward-only; keep them sequential and newline-terminated.
- **Test databases:** use `tempfile::tempdir()` (NOT `NamedTempFile`, which holds a Windows file lock) and build the URL as `format!("sqlite:{}", path.to_string_lossy().replace('\\', "/"))` — the backslash fixup is required for the `sqlite:` URL to parse on Windows. Keep the `TempDir` guard bound (`_dir`) for the test's lifetime.
- **`actix_web::test` shadows the built-in `#[test]` attribute.** In a `#[cfg(test)] mod` that does `use actix_web::{test, …}`, plain sync `#[test]` fns fail to compile with "the async keyword is missing from the function declaration". Put pure sync unit tests (helper-function tests) in a *separate* child module that does **not** import `actix_web::test` (see `routes/images.rs`: integration `tests` mod + a sibling `guard_tests` mod).
- **MOTN delta-sync round-trip:** any field you add to `FetchedTitle` that the MOTN source populates MUST also be carried through `CachedTitle` in `src/db/motn_cache.rs` (both `From<&FetchedTitle>` and `into_fetched`, with `#[serde(default)]` so pre-existing cache JSON still deserializes). The `/changes` delta path reconstructs the catalogue from `motn_catalog_cache`, not a fresh fetch, so a field that skips the cache is silently lost on every title that came via a delta sync. Unit tests on a fresh-fetch parser won't catch it. (Has bitten poster `*_url`, AniList `score`, and watch `links`.)
- **A `CatalogueSource::fetch` must never return `Ok` without titles for a failure.** `run_sync` treats `Ok` as the complete catalogue: an empty `Ok` reconciles the source's services to zero rows and prune deletes those titles (and embeddings). Unparseable responses, "none of the wanted services", a zero-show seed, a delta that empties the MOTN cache, and seed back-off must all be `Err` (the source then fails scoped, untouched). MOTN's budget is 500 requests/month — every MOTN call goes through `MotnClient::get_text` (counter in `db::motn_meta`).
- **`title_embeddings`: read a row only to get its vector.** `model` and `dims` sit after the 6 KB `vector` blob, so filtering or counting through the row walks its overflow pages: 7-71 s per query on the server's cold cache. Id/count/model queries must be served by `idx_title_embeddings_model` (a `LEFT JOIN ... e.model = ?` is not; use `NOT IN`); add any new one to `embedding_queries_never_read_the_vector_rows`, which asserts the plan. `rated_titles` (titles rated outside the catalogue) follows the same rule through `idx_rated_titles_model`. Reading all the vectors takes ~35 s cold, so a request handler gets them from `services::vector_store::VectorStore` (reloaded by `SyncRunner` after each sync), never from `embeddings::load_all`.
- **Watch status is resolved on read, never stored.** `watch_state` holds what each source said (`manual`, `plex`, `anilist`) and `show_episodes` the episode arrivals; only `db::watch_state::load` turns them into a status and the new-episodes flag. Read through it, and add a source as a new row kind, not as a write to another source's rows. Plex rows depend on the previous sync ("stays Watched"), so they cannot be rebuilt from one scan.
- **Personal data has an owner.** `user_ratings`, `watch_state` and `plex_shows` are keyed by `user_id`, and every function that touches them takes a `db::users::UserId`, so leaving it out does not compile. The compiler cannot see the SQL: a new query needs a case in `db/two_accounts_tests.rs` (nothing of one person's may reach or change another's, in both directions). `rated_titles` and `show_episodes.streaming_at` are shared; do not let one person's write change what is there for others. `UserId::OWNER` is only the account that setup claims and that owned everything before; it can be removed, so nothing may assume it exists.
- **Whose Plex and AniList feed whom is in `connections`.** Read other people's sources through `sync::people::People` and store the result through `db::connections`, which writes only if the connection is still the one the read began with. A read that might be the wrong person's is a failure, never a guess: check who plex.tv and AniList say it is, and that the Plex server refuses a made-up token. `main_person` (whose plays come with the library) needs the hash of the token that did the reading. A `Problem` is shown to the person, so a new one needs its words in `frontend/src/api/http.ts`.
- **Every `/api` route is closed by default.** `auth::guard` wraps the scope and refuses anything without a session except the list in `src/auth/guard.rs`. A handler gets the person from the `CurrentUser` extractor, or `Admin` for what only an admin may do. Add each new route to the table in `routes/accounts_tests.rs`; tests sign in with `auth::testing::sign_in`. A 401 makes the browser start over, so answer 403 for anything but a missing session, and 500 when the check itself fails.
- **In the frontend, call the server through `apiFetch`** (`api/http.ts`), never bare `fetch`: it notices that the session is over, and says whose page is asking, so that a tab left open cannot act for the next person who signs in. A test enforces it.
- **HTTP clients come from `crate::http`** (`client(limit)` or `builder(limit)`), never from `reqwest` directly: without a time limit one stalled request hangs the sync, and every later one, until a restart. `clippy.toml` bans the `reqwest` constructors.
- **Clippy:** the canonical `[lints.clippy]` block (pedantic + nursery + restriction allows) in `Cargo.toml` is the single source of truth. Per-item exceptions use a local `#[allow(clippy::…)]` with a one-line reason — never widen the global table. Gate: `cargo clippy --all-targets -- -D warnings`.
- **Security boundary:** all external keys (Anthropic / OpenAI / Plex / Movie-of-the-Night) are server-side `Config` only and are NEVER serialized to the client. `BIND_ADDR` defaults to `127.0.0.1`. Passwords, password hashes and session tokens are never logged; the database holds only hashes of both. actix-web's `cookies` feature stays off (RUSTSEC-2026-0594), so the one cookie is read and written by hand in `auth.rs`.

## Secrets

`.env` and `data/` are gitignored — never commit them. Copy `.env.example` → `.env` for local and `docker compose` runs.

**Committed agent memory is public.** `.claude/memory/` is tracked (synced from user-scope memory at session stop) and this repo is public. Notes there carry no home-network detail (hostnames, LAN addresses, ports, topology), no session ids (`originSessionId`) and no credential scopes; say "the user's home deployment" instead. Edit the user-scope copy too, or the next sync brings the detail back.

## Commands

- Backend tests: `cargo test` (after adding a migration: `cargo clean -p cue && cargo test`, see above).
- Lint gate: `cargo clippy --all-targets -- -D warnings`.
- Frontend tests: `cd frontend && npm test` (vitest); build with `npm run build`.
- Decision record: `docs/superpowers/specs/` (design D1–D9); follow-ups in `docs/superpowers/deferred-followups.md` and `docs/parking-lot.md`.


<!-- BEGIN BEADS INTEGRATION v:1 profile:minimal hash:6cd5cc61 -->
## Beads Issue Tracker

This project uses **bd (beads)** for issue tracking. Run `bd prime` to see full workflow context and commands.

### Quick Reference

```bash
bd ready              # Find available work
bd show <id>          # View issue details
bd update <id> --claim  # Claim work
bd close <id>         # Complete work
```

### Rules

- Use `bd` for all DURABLE task tracking: file the issue before writing the code. TodoWrite is a different layer and is NOT banned here; see "Task tracking vs. execution structure" below.
- Run `bd prime` for detailed command reference and session close protocol
- Use `bd` for WORK STATE only. Memory is files, not `bd remember`; see "Task tracking vs. execution structure" below.

**Architecture in one line:** issues live in a local Dolt DB; sync uses `refs/dolt/data` on your git remote; `.beads/issues.jsonl` is a passive export. See https://github.com/gastownhall/beads/blob/main/docs/SYNC_CONCEPTS.md for details and anti-patterns.

## Agent Context Profiles

The managed Beads block is task-tracking guidance, not permission to override repository, user, or orchestrator instructions.

- **Conservative (default)**: Use `bd` for task tracking. Do not run git commits, git pushes, or Dolt remote sync unless explicitly asked. At handoff, report changed files, validation, and suggested next commands.
- **Minimal**: Keep tool instruction files as pointers to `bd prime`; use the same conservative git policy unless active instructions say otherwise.
- **Team-maintainer**: Only when the repository explicitly opts in, agents may close beads, run quality gates, commit, and push as part of session close. A current "do not commit" or "do not push" instruction still wins.

## Session Completion

This protocol applies when ending a Beads implementation workflow. It is subordinate to explicit user, repository, and orchestrator instructions.

1. **File issues for remaining work** - Create beads for anything that needs follow-up
2. **Run quality gates** (if code changed) - Tests, linters, builds
3. **Update issue status** - Close finished work, update in-progress items
4. **Handle git/sync by active profile**:
   ```bash
   # Conservative/minimal/default: report status and proposed commands; wait for approval.
   git status

   # Team-maintainer opt-in only, unless current instructions forbid it:
   git pull --rebase
   git push
   git status
   ```
5. **Hand off** - Summarize changes, validation, issue status, and any blocked sync/commit/push step

**Critical rules:**
- Explicit user or orchestrator instructions override this Beads block.
- Do not commit or push without clear authority from the active profile or the current user request.
- If a required sync or push is blocked, stop and report the exact command and error.
<!-- END BEADS INTEGRATION -->

## Task tracking vs. execution structure

<!-- This section sits deliberately OUTSIDE the managed Beads block: `bd setup claude`
     rewrites the lines between the BEGIN/END markers wholesale. -->

The generated Beads block bans `TodoWrite`. **That ban is overridden here**, which the block
itself sanctions: *"Explicit user or orchestrator instructions override this Beads block."*

| | Owns | Lifetime |
|---|---|---|
| **bd** | what work exists, dependencies, what is ready next | across sessions |
| **TodoWrite / TaskCreate** | how a procedure gets followed — the checklist a skill hands you | within the turn |

Banning `TodoWrite` does not move that state into bd; it deletes it, and with it the
enforcement mechanism of every skill that hands you a checklist (systematic debugging,
test-driven development, verification before completion). **File the issue before writing
the code**, then use `TodoWrite` for the procedure.

**bd owns work state only; memory stays in files**, never `bd remember`.

### After any `bd setup claude` or beads upgrade

The managed block is regenerated and the ban comes back. Check it:

```sh
sh .beads/check-block.sh     # 0 = ok, 1 = the override was clobbered, 2 = UNKNOWN
```

It is a script rather than a grep line in this file on purpose: a probe written inside the
file it probes matches its own documentation (see the script's header).

## Working rules

- **Parking lot.** An idea that is out of scope for the current work goes to
  `docs/parking-lot.md` (dated, with where it came from); that includes anything a spec or plan
  would call "deferred" or "later" — the spec or plan may point at the entry but must not be the
  only place it lives. Read `docs/parking-lot.md` when scoping or brainstorming the next piece of
  work, not at session start. Notes about ANOTHER project don't go here: use
  `sb add --project <x> "…"` once the `sb` CLI provides it; until then put them in that project's
  parking lot if reachable, else tell the user.

## Session routine

- **Handoff.** This repo follows the `handoff` skill (`NEXT.md` plus `handoff:` commits); read it for the rules.
- Session start: ask the `.claude/handoff.json` question (default: "How did the last change go?") and log the dated answer in `NEXT.md`'s feedback log.
- Then show what changed since the newest commit whose subject starts `handoff:`.
- Session end: update `NEXT.md` and commit it on its own, with a subject starting `handoff:`.
- A squash merge to the default branch also gets a subject starting `handoff:`.
