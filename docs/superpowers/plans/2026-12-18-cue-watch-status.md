# Watch status Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Not seen / In progress / Watched per title, a New episodes badge, a To watch filter, and finished shows back in For you when an unseen episode is available.

**Architecture:** One row per title and source in `watch_state`, resolved into a status when read by one pure function that the catalogue, the detail view and For you all share. `show_episodes` holds the latest episode arrival per show, fed by the streaming service's `/changes` and by Plex episode counts.

**Tech Stack:** Rust, Actix-web, SQLx runtime queries, SQLite; Vue 3, Pinia, vitest.

**Spec:** `docs/superpowers/specs/2026-12-18-cue-watch-status-design.md`

## Global Constraints

- Runtime SQLx queries only; migrations forward-only; `cargo clean -p cue` after adding one.
- `cargo clippy --all-targets -- -D warnings` stays clean.
- Every streaming-service request goes through `MotnClient::get_text`; at most 10 a night for episodes, and none for episodes once the month's count is 160 or more.
- The episode check can never fail or change the catalogue sync's result.
- For you's cache-key query must not read `title_embeddings` rows.
- Times in the new tables are unix seconds (INTEGER).

## Review Focus

1. The same show in two Plex libraries: one state, the most complete one, no failed sync (Task 2).
2. An old show added to Disney+ that he rated years ago: no badge (Task 3).
3. A bulk load of more than 250 episodes: the next night resumes, never loops on one second (Task 3).
4. After the upgrade: every manual tick is still Watched, and a 1 of 10 Plex show becomes In progress (Tasks 1, 2).
5. Rapid clicks on the status buttons: the last click wins, a failure rolls back (Task 5).

## Task 1: Status rules and storage

**Files:** create `migrations/0014_watch_state.sql`, `src/db/watch_state.rs`; modify `src/db/mod.rs`, `src/db/user_data.rs`, `src/db/catalogue.rs`, `src/models.rs`, `src/routes/user_data.rs`, `src/routes/mod.rs`.

**Produces:**
- Tables `watch_state(imdb_id, source CHECK manual|plex|anilist, status CHECK unseen|in_progress|watched|dropped, at INTEGER, PK(imdb_id, source))` and `show_episodes(imdb_id PK, streaming_at, plex_at, plex_episodes, plex_played, all INTEGER NULL)`. Manual `watch_history` rows are copied as `watched`; Plex rows are not; the table is dropped.
- `models::WatchStatus { Unseen, InProgress, Watched }`, serialised `unseen|in_progress|watched`.
- `db::watch_state::WatchState { status: WatchStatus, new_episodes: bool }`, with `to_watch(&self) -> bool`.
- `db::watch_state::load(pool, key: Option<&str>) -> HashMap<String, WatchState>`; `set_manual(pool, key, WatchStatus)`.
- JSON: `watched` is replaced by `status` and `newEpisodes` on list items and details. `PUT /api/titles/{id}/status {"status"}`, and both rating routes, also answer `{status, newEpisodes}`. `/watched` is removed.

- [ ] Table-driven test of the pure resolver, one case per line of the spec's Rules section, plus: equal times keep the manual choice, a newer AniList change beats it both ways and an older one does not, rating 4 hides the badge and 5 does not, AniList Dropped hides it, a streaming arrival needs more than two days after the mark, a Plex arrival only needs to be later.
- [ ] Migration test: build the 0013 schema with a manual row and a Plex row, migrate, expect only the manual one, Watched at its old time.
- [ ] Route tests: status round-trip, unknown status is 400, no IMDb id is 422, rating answers `watched`, clearing it answers `unseen`.
- [ ] Implement, run `cargo test`, commit.

## Task 2: Plex and AniList states

**Files:** modify `src/sync/mod.rs`, `src/sync/plex.rs`, `src/sync/anilist_ratings.rs`, `src/db/watch_state.rs`.

**Produces:** `sync::WatchRecord { key, status, at: i64, episodes: Option<i64> }`, emitted for watched films and every show; `watch_state::replace_plex(pool, &[WatchRecord], now)`; `watch_state::replace_anilist(pool, &[(String, WatchStatus, i64)])`.

- [ ] Parser tests: 1 of 10 played is In progress, 10 of 10 Watched, 0 of 10 Unseen with `episodes` 10, missing total with plays is In progress.
- [ ] Store tests: first sync after the upgrade, 1 of 10 is In progress; 10 of 10 then 11 of 11 has no badge; an unplayed show with a rating is Watched; growth 10 to 11 records an arrival; a first sight does not; a fully played show that grows stays Watched with the badge; playing the new one makes it In progress; unmarking episodes makes it In progress; a duplicate key keeps the most complete state; manual rows survive.
- [ ] AniList tests: Completed plus Watching is In progress; an unscored Completed entry is Watched; Completed then a later Dropped is Dropped; `anilist:` keys are skipped.
- [ ] Implement, test, commit.

## Task 3: Episode arrivals from the streaming service

**Files:** modify `src/sync/motn.rs`, `src/sync/mod.rs`, `src/db/motn_meta.rs`, `src/db/watch_state.rs`.

**Produces:** `CatalogueSource::sync_episodes(&self) -> anyhow::Result<usize>` (default 0), called after the catalogue for sources that succeeded, errors only logged; `motn::parse_episode_changes(json) -> (Vec<(String, i64)>, last timestamp, next cursor)`; `app_meta` key `motn.episodes_since`.

Query: `item_type=episode`, `change_type=new`, `order_direction=asc`, `from` = the stored mark, never more than 30 days back. A finished run stores its start minus the 6 hour overlap. A capped or failed run stores the last timestamp it read, at least one second past `from`, if it read any page.

- [ ] Parser test: ignores shows with no IMDb id and shows whose `lastAirYear` is before the previous year; keeps one with no `lastAirYear`.
- [ ] Client tests against the local HTTP stub: makes no request at 160 used; stops after 10 requests and resumes from the last timestamp; a full night of one timestamp moves on by a second; a 500 leaves the catalogue sync successful.
- [ ] Implement, test, commit.

## Task 4: For you

**Files:** modify `src/services/for_you.rs`, `src/routes/for_you.rs`, `src/db/embeddings.rs` (plan test).

- [ ] Tests: an In progress show rated 8 is ranked and does not match itself; a Watched show with new episodes is ranked; either rated 4 is not; a status change and an arrival both invalidate the cached ranking; unrated scores are unchanged.
- [ ] Implement, test, commit.

## Task 5: Frontend

**Files:** modify `types.ts`, `api/client.ts`, `api/userData.ts`, `stores/catalogue.ts`, `components/FilterBar.vue`, `components/PosterCard.vue`, `components/PosterGrid.vue`, `views/DetailView.vue`, and their tests.

**Produces:** store `states: Record<number, { status, newEpisodes }>`, getters `statusOf(id)`, `hasNewEpisodes(id)`, `isToWatch(id)`, filter `seen: 'all' | 'towatch' | 'watched'`, action `setStatus(id, status)`.

- [ ] Store tests: To watch holds Not seen, In progress and Watched with new episodes; Watched holds both Watched kinds; For you sinks Watched and anything rated 4 or lower; a rating updates the status from the answer; a failure rolls back; a late answer does not undo a newer click.
- [ ] Component tests: card shows tick and New episodes together; In progress mark; three status buttons with `aria-pressed`; disabled with no IMDb id.
- [ ] Implement, `npm test`, `npm run build`, commit.

## Task 6: Check the real app and hand over

- [ ] Run the binary on a scratch database made by the previous version with ticks in it; drive the filter and the status buttons in a browser.
- [ ] Independent review of the whole branch; fix what it finds.
- [ ] Update `NEXT.md` ("Try this", "Tell me if"), project memory, `CLAUDE.md` if a trap turned up; close `cue-687`.
