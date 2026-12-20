# cue — Deferred Follow-ups (backlog)

**Created:** 2026-06-22 (after Plan 4 catalogue-sync merged + first live verification)

Tracked home for work intentionally deferred out of Plans 1–4. Each item that
gets picked up runs through the normal brainstorming → writing-plans →
subagent-driven-development cycle (it is not "planned" until it has its own
spec/plan). Plan 5 (user-data writes) is the next committed plan and is **not**
in this backlog.

## Whole-project audit (2026-06-23)

Five parallel specialist agents reviewed security, code quality/tech-debt, the
data layer, the frontend, and architecture/ops/deps. Verdict: **no Critical
findings**; the codebase is in good shape. Tier-1 quick wins + Docker hardening
were fixed on branch `hardening/audit-tier1`; the rest are recorded here.

### ✅ Fixed in this pass (branch `hardening/audit-tier1`)
- **Image-proxy SSRF/open-redirect hardening** — `serve()` now only 302s a stored
  art URL when it is `https://` on the MOTN CDN (`is_allowed_redirect`), guards
  the Plex `plex_path` against traversal/scheme/userinfo smuggling
  (`is_safe_plex_path`), and fetches Plex art through a shared `reqwest::Client`
  with a 10s timeout and `redirect::Policy::none()` (was a one-off
  `reqwest::get` — no timeout, followed redirects). `src/routes/images.rs`.
- **Latent index panic in `surprise`** — `rmap[ia]`/`rmap[ib]` → `.get().copied().unwrap_or(0.0)`
  so an embedding that outlived its title degrades instead of panicking.
  `src/services/ask_engine.rs`.
- **Sync identity indexes** — migration `0006_identity_indexes.sql` adds
  non-UNIQUE indexes on `titles(tmdb_id)` + `titles(plex_guid)` (the
  `find_existing` fallback was full-scanning per upsert).
- **Silent rating/watched failures** — `DetailView` now renders
  `store.userDataError` near the controls (the store tracked it but no component
  showed it; failed writes rolled back with no feedback).
- **Docker hardening** — non-root `USER cue` owning `/data`, plus a `HEALTHCHECK`
  hitting `/api/health` so `restart: unless-stopped` can recover a wedged
  process. *(Image build not verified locally — Docker daemon down; CI builds it.)*

### ✅ Tier 2 + Tier 3 — DONE 2026-06-23 (branch `hardening/audit-tier1`)
All cleared except two items deliberately left (see "Deferred" below).
- ✅ Up-front config validation (`Config::validate` — bad `BIND_ADDR`/`SYNC_CRON`
  fail at boot naming the value).
- ✅ Magic `<= 28` seed sentinel → `sync_runs::any_sync_ok()`.
- ✅ `isTitle` validates `imdbId`/`imdb`/`rating`.
- ✅ DetailView distinguishes `NotFoundError` from transient errors (+ retry).
- ✅ A11y: focusable grid/sim cards + focus rings + Enter/Space; labelled service
  dots, IMDb/watched badges; `StarRating` group + per-star labels + `aria-pressed`.
- ✅ `find_existing` moved into the upsert transaction (TOCTOU closed).
- ✅ `cargo audit` job added (reusable `tests.yml`, advisory-visibility).
- ✅ Non-root volume caveat documented (README).
- ✅ CI deduped into reusable `tests.yml` (called by `ci.yml` + `docker-publish.yml`).
- ✅ Operator `README.md` written (env table, compose quickstart, GHCR swap, auth warning).
- ✅ `sync_runs(source)` indexed (migration 0007) + `prune_old_runs` keeps newest 100/source.
- ✅ Unused `prune_orphans` gated to `#[cfg(test)]`.
- ✅ Plex section-walk extracted to `for_each_section`.
- ✅ Image-proxy SQL made static (`Kind::select_sql`).
- ✅ `ShimmerGrid` uses 158px min column; `posterPlaceholder` precomputed per sim
  card; redundant `!` removed; `ResizeObserver entries[0]` guarded; `useVirtualGrid`
  now has direct tests; ask `ids`/`baseIds` capped at 1000.

**Deferred (deliberate):**
- **Faint-token WCAG-AA contrast** — raising `--text-faint`/`--text-faintest` to AA
  would collapse them into `--text-muted` and flatten the intended type hierarchy.
  Left as-is for these small decorative mono captions; revisit if AA compliance is
  required (a design call).
- **`--cols` cold-first-paint flash** — can momentarily show 1 column before the
  ResizeObserver corrects within a frame. Accepted (self-heals); gating render on
  `containerWidth > 0` would trade it for a blank frame.
- `Box::leak` in the sync test fakes — harmless test-only artifact; left.

### Cross-cutting (informational)
- All `/api` endpoints are unauthenticated by design (D7, single-user,
  `127.0.0.1`). The instant cue is exposed beyond localhost, every write/import/
  sync endpoint becomes an unauthenticated mutator — worth a README warning, not
  code today.

## Scale — now live-relevant (catalogue is ~5097 titles, no longer the 28-row seed)

These were noted during Plan 3 as "fine at seed scale, revisit at prod scale."
The first real MOTN sync brought the catalogue to ~5097 titles, so they are now
live but still working acceptably:

- ✅ **`GET /api/catalogue` slim list DTO + lazy detail + virtualization — DONE & merged 2026-06-23.**
  `GET /api/catalogue` now returns a `Vec<TitleListItem>` (no `desc`/`cast`),
  materially reducing the startup payload. Full detail (description, cast, etc.)
  is fetched on demand via `GET /api/titles/:id`. The frontend `PosterGrid` uses
  a window-scroll virtualizer (`useVirtualGrid`; JS-authoritative `--cols`,
  measured row height) so only the visible rows are rendered regardless of
  catalogue size. Server-side pagination was intentionally **not** done (design
  D1 — catalogue is bounded ~5k and a slim list DTO achieves the same goal).
  See spec `docs/superpowers/specs/2026-06-23-cue-catalogue-scale-design.md`
  and plan `docs/superpowers/plans/2026-06-23-catalogue-scale.md`.
  **Live-verify (post-merge):** on a real ~5k catalogue confirm (a) the
  `/api/catalogue` payload is materially smaller than before (no desc/cast
  fields); (b) opening a title still shows description + cast via the detail
  fetch; (c) the grid renders a constant-height window while scrolling (DOM
  row count stays stable).
- **Ask retrieval brute-forces cosine** over all title vectors in Rust
  (`similarity` / `candidates_for`). ~5k × 1536-dim f32 is fast; revisit with a
  vector index (e.g. sqlite-vss / HNSW) only if latency becomes noticeable.
- Minor full-table fetches in `candidates_for` / `sort_by_runtime` — same story.

## Features (spec'd / intended, not yet built)

- ✅ **Plan 5 — user-data writes — DONE & merged 2026-06-23** (branch
  `feat/user-data-writes`). `PUT`/`DELETE /api/titles/:id/rating` +
  `PUT /api/titles/:id/watched` + persistence to `user_ratings`/`watch_history`
  (keyed on `imdb_id`, D6); frontend `toggleWatched`/`setRating`/`clearRating`
  now persist (optimistic + rollback). Rating scale widened 1–5 → **1–10**
  (migration `0002`), so the IMDb/Plex ratings imports below are now **lossless**
  (no downscaling). See spec `2026-06-23-cue-user-data-writes-design.md`.
- ✅ **Real poster artwork — DONE & merged 2026-06-23** (branch
  `feat/poster-artwork`). 4 nullable image columns added to `titles` via
  migration `0004` (`poster_url`, `backdrop_url`, `poster_path`, `backdrop_path`);
  MOTN `imageSet` (`verticalPoster.*`, `horizontalBackdrop.*`) and Plex
  `thumb`/`art` captured during sync via `parse_page` / `parse_section`;
  `GET /api/titles/:id/poster` and `GET /api/titles/:id/backdrop` proxy endpoints
  (302 to MOTN CDN for public URLs; buffered token-streamed proxy for Plex paths;
  404 when art is absent so the frontend falls back to the oklch placeholder);
  `<img>` overlay + `v-show` in grid cards, `DetailView` hero + similar-title
  thumbs — placeholder is always the base layer and degrades gracefully on
  network error. See spec `docs/superpowers/specs/2026-06-23-cue-poster-artwork-design.md`
  and plan `docs/superpowers/plans/2026-06-23-poster-artwork.md`.
- **Real poster artwork — live-verify (post-merge):** (a) pick a MOTN title and
  confirm `GET /api/titles/:id/poster` returns a 302 that resolves to a working
  `cdn.movieofthenight.com` URL; (b) pick a Plex-only title and confirm its
  poster streams through the backend with no Plex token visible in the
  client-side network request URL; (c) spot-check the grid and a detail page —
  real art should render for MOTN/Plex-backed titles; oklch placeholder should
  appear only where art is genuinely absent; (d) confirm the exact size-key
  names used by MOTN `imageSet` against a real `/shows` response and capture a
  `parse_page` fixture to lock the parser to live data (deferred from Task 4 —
  no MOTN key in the build env).
- ✅ **IMDb ratings-export import — DONE & merged 2026-06-23** (branch
  `feat/imdb-ratings-import`). `POST /api/import/ratings` accepts the raw IMDb
  ratings CSV (text body, `csv` crate, header-named `Const`/`Your Rating`/
  `Date Rated`); `parse_ratings` skips invalid/unrated rows; `import_ratings`
  upserts in one transaction — **import everything** regardless of catalogue
  membership (no FK; unmatched ratings sit dormant until a matching title
  syncs), **overwrite on conflict**, **preserve `Date Rated`** into `rated_at`
  via `COALESCE(?, datetime('now'))`. 1–10 lossless (migration `0002`). Endpoint
  returns `{ imported, skipped, matched }`; `400 no_ratings_found` on empty.
  Frontend Settings card uploads the file (`file.text()` → `importRatings`),
  shows the summary, and re-fetches the catalogue so ratings surface without a
  reload. Payload cap raised 256 KB → 8 MB (endpoint-scoped). See spec
  `docs/superpowers/specs/2026-06-23-cue-imdb-ratings-import-design.md` and plan
  `docs/superpowers/plans/2026-06-23-imdb-ratings-import.md`.
- **IMDb ratings import — live-verify (post-merge):** run a real IMDb ratings
  export through the Settings card and confirm (a) the summary counts look sane
  vs the file (imported + skipped ≈ rated rows; `matched` ≈ titles you own);
  (b) ratings appear on the grid/detail for owned titles after the automatic
  re-fetch (no manual reload); (c) real-export quirks parse cleanly — a UTF-8
  BOM on the first header, CRLF line endings, and the full 14-column header.
  The automated suite proves the contract + persistence; only a real export
  exercises these CSV quirks.
  Non-blocking polish noted at merge (✅ all four code items below DONE 2026-10-03,
  `89601ed`: indexed `matched`, production route table in tests, `invalid_utf8`
  test, calendar-aware date check): ~~result line has no singular/plural
  handling ("1 rows skipped")~~ (fixed 2026-06-23, see Polish section);
  `matched` scans the full `titles` table
  (fine at ~5k, scales with catalogue not import); endpoint test harness
  registers via plain `cfg.route()` so it wouldn't catch loss of the
  production `PayloadConfig`; `invalid_utf8` branch untested;
  `looks_like_iso_date` accepts impossible dates (e.g. `2021-02-31`).
- ✅ **Plex watch-history import — DONE & merged 2026-06-23** (branch
  `feat/plex-watch-history-import`). Folded into catalogue sync: new default-empty
  `CatalogueSource::fetch_watch_history()` + `watch_history_source()` tag gate
  (Plex → `Some("plex")`); `run_sync` applies `db::user_data::replace_watch_history`
  per successful tagged source (replace-by-source; skipped on source failure or
  tag-less source, so a Plex outage / MOTN never wipes plex rows). Movie watched =
  `viewCount>0`, series = `viewedLeafCount>0`; `imdb_id` keying (no-imdb skipped);
  `lastViewedAt` epoch→ISO; manual rows preserved (D5.2). Frontend reloads the
  catalogue when a sync completes so watched flags surface. See spec
  `docs/superpowers/specs/2026-06-23-cue-plex-watch-history-import-design.md` and
  plan `docs/superpowers/plans/2026-06-23-plex-watch-history-import.md`.
- **Plex watch-history import — live-verify (post-merge):** confirm the real Plex
  `/library/sections/{key}/all` field names (`viewCount`, `lastViewedAt`,
  `viewedLeafCount`) against a live server and capture a `parse_watch_history`
  fixture from real data; run one sync against a real Plex library and confirm
  watched titles light up in grid/detail after the post-sync catalogue refresh,
  and that un-watching in Plex clears the cue flag on the next sync.
- **"Not on your services" discovery row** — open recommendations on the
  retrieval backbone (master spec §11).
  **Decision 2026-06-23: deferred by choice (won't-build for now; revisit if
  the need actually surfaces).** Rationale captured during brainstorming so a
  future session doesn't re-derive it:
  - It deliberately breaks the load-bearing **D2 boundary** — retrieval finds
    candidates *from the catalogue* and Claude is server-constrained so it can
    never surface a non-owned title. That hallucination-proof grounding is a
    core trust property; this row is the one feature that punches a hole in it.
  - **Grounded version is disproportionate.** "Not on your services" means real
    titles on Netflix/Prime/HBO/etc., but the catalogue is sourced only from
    Disney+/Crunchyroll (`WANTED`) + Plex. Doing it properly means syncing a
    broad MOTN dataset for all GB services → catalogue bloat (~5k → tens of
    thousands), MOTN quota burn (the whole incremental-sync feature exists to
    conserve quota), and OpenAI embedding cost for all of it.
  - **Cheap version is ungrounded.** The alternative — let Claude free-generate
    "acclaimed titles like this, not in your library" as an extra `beyond` array
    on `/api/ask` — can hallucinate and carries no real availability data (we'd
    only know a pick isn't in the catalogue, not which service it's actually on).
  - **Weak actionability.** Results are by definition things you can't play; for
    a personal "what can I watch now" app, surfacing "go buy another sub" is
    somewhat anti-aligned.
  - **If revived**, the only proportionate shape is the cheap one: a Claude
    open-knowledge `beyond` array on `/api/ask`, filtered against the catalogue,
    rendered as a muted read-only row (no detail page, posters best-effort).
- **Auth (token/login)** — no-op middleware slot reserved (D7); single-user /
  `127.0.0.1` for now.

## Polish (cosmetic, non-blocking)

- ✅ **Bare colour literals tokenized — DONE 2026-06-23.** Added two tokens to
  `frontend/src/design/tokens.css` at their exact values (no rendered shift):
  `--accent-dim: #8a7a30` (dimmed-amber IMDb label) and
  `--text-secondary-strong: #d2d6dd` (brighter secondary). Consumers now use the
  `var(--token, #literal)` form: `DetailView` `.imdb-label` + `.sim-title`,
  `ServicePill` `.label`, and `RefineChips` `.chip` (the chip previously read
  `var(--text-secondary, #d2d6dd)`, which actually rendered `#c2c7d0` — a latent
  mismatch vs the design handoff, now fixed to the intended `#d2d6dd`).
- ✅ **IMDb-import result singular/plural — DONE 2026-06-23.** Added a small
  `plural(n, word)` helper in `SettingsView.vue`; the summary now reads
  "1 rating"/"2 ratings" and "1 row skipped"/"2 rows skipped".

## Plan 5 deferred minors — ✅ ALL CLEARED 2026-06-23

(From per-task + whole-branch reviews; all non-blocking. Cleared in one
hardening pass — backend tests 129 passing, clippy `-D warnings` clean.)

- ✅ **`watch_history` manual-watch idempotency now a hard invariant** —
  migration `0005_manual_watch_unique.sql` adds a partial
  `UNIQUE INDEX idx_watch_history_manual_unique ON watch_history(imdb_id) WHERE source='manual'`.
  The `set_watched` `INSERT … WHERE NOT EXISTS` guard is retained (still the
  normal path); the index makes a duplicate manual row a structural error.
  Plex/other sources are outside the partial predicate, so their repeat-view
  rows stay unconstrained. Test
  `manual_watch_unique_index_rejects_duplicate` proves both halves.
- ✅ **`RatingBody.rating` narrowed `i64` → `u8`** — converted with
  `i64::from(rating)` at the `set_rating` call. Self-documents the small
  non-negative domain; negatives/over-255 are now rejected at extraction (see
  next item) rather than reaching the 1–10 range check.
- ✅ **Malformed rating/watched body returns the JSON `{"error":"invalid_body"}`
  shape** — new `rating_json_config()` (`web::JsonConfig` with an
  `error_handler`) attached to the rating/watched `web::resource`s in
  `routes::configure` and mirrored in the test harness. Tests
  `put_rating_malformed_body_is_json_400` + `put_rating_negative_is_json_400`.
- ✅ **Dedicated `DELETE /rating` 404 + 422 tests added** —
  `delete_rating_unknown_title_is_404`, `delete_rating_null_imdb_is_422`
  (coverage was previously only transitive via the shared `resolve_or_respond`).
- ✅ **Trailing-newline nit moot** — all `migrations/*.sql` (incl. `0002`)
  already end in `\n` (verified at byte level); nothing to change.

---

### Cleared 2026-06-23 (Plan 5 final fix wave)

- ✅ Added store rollback tests (`clearRating` failure; `setRating` no-prior-
  rating delete-branch) — closes the spec §6.5 rollback-coverage intent.
- ✅ Added a `.no-imdb-hint` render assertion to the disabled-controls test.
- ✅ Removed the stale `Writes below are local only — persistence is Plan 5`
  comment from `DetailView.vue`.

---

### Cleared 2026-06-22 (in-repo follow-ups)

- ✅ **PR-triggered CI** — `.github/workflows/ci.yml` mirrors the backend
  (clippy + test) and frontend (build + test) gates on `pull_request` to `main`.
- ✅ **`parse_section` hardening** — unknown Plex `type` values are now skipped
  with a `tracing::warn!` instead of being coerced to `Movie`
  (`skips_items_with_unexpected_type` test added).
- ✅ **Tokenised `DetailView`/`SettingsView` hex literals** — exact-match hexes
  moved to `var(--token, #fallback)`; added a `--text-danger` token for the
  Settings error text.
- ✅ **Micro-opts** — `merge::merge` now sizes its maps with capacity hints and
  moves (not clones) first-seen genres; `catalogue_stats` collapsed 4 queries
  into 2 (one aggregate over `titles`, one count over `title_embeddings`).

## MOTN incremental sync — post-merge verification (Plan Feat/motn-incremental-sync)

- **MOTN incremental sync — spec §12 assumption RESOLVED via docs (2026-06-23):**
  Validated against https://docs.movieofthenight.com/resource/changes — the `/changes`
  `200` response is `{ changes[] (25 items), shows{} (25 keys, map keyed by showId),
  hasMore, nextCursor }`. So `shows` IS a map (our `ChangesPage.shows: HashMap<String,
  Show>` is correct — no `Vec<Show>` change needed). The Show object (per
  /resource/shows) carries `id`, `imdbId`, and `streamingOptions`, and the embedded
  `/changes` shows are full Show objects — so `show_to_fetched` attributes a `new`
  title from its real `streamingOptions[gb]`; the both-services fallback only triggers
  if availability is entirely absent, which does not occur for a real embedded show.
  The final-review attribution concern is therefore moot in practice. No code change.
- **MOTN incremental sync — operational live-verify (post-merge, when convenient):**
  Only an operational confirmation remains (no correctness risk): on the server, run one
  sync with a non-empty cache and confirm logs show `MOTN delta: +N -M` (not a full
  seed) and that the monthly request counter rises by only a few. Optionally capture a
  real `/changes` response as a `parse_changes` fixture to lock the parser to live data.
- **MOTN cache state in settings UI (deferred):** `/api/sync/status` could surface
  cache size + last seed vs delta mode. Out of scope for the incremental-sync plan.

## Watch-at-source deep links (2026-06-24, branch feat/watch-at-source-links)

Whole-branch review verdict was **Ready to merge** (no Critical/Major). These are
non-blocking follow-ups surfaced during the review:

- ✅ **DONE 2026-10-03 (`c6fb27b`).** **Route-level test for the non-allowlisted-link → 404 path** (`watch::redirect`):
  the `is_allowed_motn_link` predicate is unit-tested (http/wrong-host/Plex), but
  no integration test seeds a stored-but-non-allowlisted link and asserts the
  `tracing::warn` arm returns 404. The most security-adjacent of the deferred gaps.
- ✅ **DONE 2026-10-03 (`c6fb27b`).** **Log the swallowed DB error in `watch::redirect`:** the `plex_rating_key`/`link`
  lookups use `.ok()`, turning a transient DB error into a silent 404 with no log
  line. Add a `tracing::warn` on the `Err` arm for debuggability (read-only path,
  not a correctness/security issue).
- ✅ **DONE 2026-10-03 (`c6fb27b`) — title detail drops `plex` from `watchable` without `PLEX_WEB_URL`.** **`watchable` vs `plex_web_url` residual edge:** `watchable` gates Plex on
  `plex_rating_key + machine_id` but not `plex_web_url`. Removing `PLEX_URL`/
  `PLEX_WEB_URL` after a successful Plex sync would render a "Watch on Plex" button
  whose redirect 404s. Pathological config change (can't sync Plex without
  `PLEX_URL`); document or add the guard if it ever bites.
- ✅ **DONE 2026-10-03 (`c6fb27b`), except the `color-mix` note (accepted).** **Minor test/cosmetic niceties:** rename `run_sync_persists_server_meta_non_fatally`
  → `…_persists_server_meta` (the Err test is the real non-fatal guard); add an
  exclusion assertion to the `watchable` test; `color-mix` in WatchLinks.vue needs
  Baseline-2023 browsers (acceptable for self-hosted).

## Catalogue performance + loading UX (branch `feat/catalogue-performance`, 2026-07-02)

Merged the catalogue-page perf fixes (estimate-based virtualization window,
`markRaw` catalogue, `useDelayedFlag` load shimmer, debounced search). Final
whole-branch review: READY TO MERGE, no Critical/Major. Deferred items:

- **Operator measurement checkpoint (the spec's "measure" gate).** The seed DB
  has only 28 titles, so the freeze/OOM fix can only be verified against a real
  ~5k-title library in a browser. Record time-to-interactive, peak tab memory
  during a full scroll-through, and scroll smoothness here. Only if still
  inadequate do we revisit server-side pagination (which would then also need a
  "hydrate titles by ids" endpoint so Ask results can render).
- ✅ **DONE 2026-10-03 — `debounce` gained `cancel()`, called on unmount.** **M3 (Minor): AppHeader debounce timer not cleared on unmount.** A pending
  `setTimeout` can fire `store.setQuery` after unmount. Harmless today (the
  header is a persistent shell component and the Pinia store outlives it); add an
  `onUnmounted` clear for tidiness if the file is touched.
- ✅ **DONE 2026-10-03 — renamed `firstWindowEnd`.** **M1 (Minor): `firstWindow` naming in `computeWindow.ts`** — holds a count but
  is assigned to `endIndex`; rename to `firstWindowEnd`/`windowSize` opportunistically.
- ✅ **DONE 2026-10-03 — direct getter test added.** **M2 (Minor): `useDelayedFlag` getter-arg path has no dedicated unit test** —
  covered transitively via BrowseView; add a direct case opportunistically.
- **Pre-existing (not a regression): one-frame `--cols:1` cold flash** before the
  first width measurement. Deferred previously; unchanged by this branch.

## Rating filter (2026-07-09, branch feat/rating-filter)

- ✅ **DONE (2026-07-09, branch `fix/rating-filter-minors`, commit `e6cc2f0`).**
  **Sort/filter scale divergence** — the catalogue `visibleTitles` "Top rated"
  sort (`byRating`, `src/stores/catalogue.ts`) keyed off raw `t.score`
  (`?? -Infinity`), while the rating FILTER uses the normalised
  `externalRating()` (`score`, else `anilistScore / 10`). An anime with only
  `anilistScore` (e.g. 8.5) passed an `8+` filter but sank to the bottom under
  "Top rated". Fixed: `byRating` now uses
  `externalRating(b) ?? -Infinity` (non-anime behaviour unchanged), covered by
  a store test (`sort=rating ranks an AniList-only title by its normalised
  score, not last`).
- ✅ **DONE (2026-07-09, same commit).** **Missing `aria-label` on filter
  selects** — the Genre, Sort, and Rating `<select>`s in `FilterBar.vue` now
  have `aria-label`s (`Filter by genre` / `Sort by` / `Filter by minimum
  rating`), covered by a FilterBar test.

## Sort orders (2026-10-03)

Homelab items that gate tuning and Phase 2 (need the live DB / a real MOTN key):

- **(a) Measure the real cosine spread** (raw and centred) on the live DB, then
  tune `FOR_YOU_K` / `FOR_YOU_LAMBDA` and the `MAX_POSITIVES` / `MAX_NEGATIVES`
  caps accordingly.
  **2026-12-18: measured on a copy of the live DB; leave the constants alone, the
  missing piece is a quality term** (bead `cue-eel.13`, needs a decision).
  5,552 vectors; 293 rated catalogue titles (227 positive, 14 negative, so neither
  cap is reached).
  - Spread: random pairs raw 0.11 / 0.26 / 0.47 (1st / 50th / 99th percentile),
    centred -0.18 / -0.01 / 0.25; median nearest neighbour 0.60 raw, 0.44 centred.
    Centring does its job.
  - 5-fold hold-out, AUC for telling 8+ from 5-or-less: 0.56 today (95% CI
    0.45-0.66; 0.5 is chance). Every K in 1-40 and lambda in 0-1.5 lands in
    0.52-0.57, inside the noise. Clamping `neg` at 0 changes nothing.
  - Held-out 9+ titles rank at the 88th percentile against unrated titles, but
    with the ratings shuffled they still reach the 86th: the ranking knows what
    kind of title gets rated, hardly how much it is liked.
  - The external score alone has AUC 0.98 (0.95-0.99; it is not leaking the user's
    ratings: correlation 0.73, 8 of 293 equal). Adding it, both terms divided by
    their catalogue-wide standard deviation, at weight 0.5 / 1 / 1.5 gives AUC
    0.67 / 0.76 / 0.82 and 9+ percentile 93 / 95 / 96.
  - Re-measured on all 695 imported ratings (the 293 above are only those in the
    catalogue; 90 ratings are 5 or less, not 28) with IMDb's public scores: AUC
    0.976, and 0.975 on the 402 titles outside the catalogue.
  - For you ignores those 402 ratings (no vector). Using them lifts AUC from 0.56 to
    0.63 over all rated titles (gain 95% CI 0.03-0.11); on catalogue titles alone
    0.56 to 0.60 (CI -0.01 to 0.09). Local bge-small model, which matches the live
    vectors' 0.56. Text was title, year, kind and genres for the outside titles.
  - The MOTN score is not IMDb's: correlation 0.34 over the catalogue, 0.98 above
    100k votes, about 0 below 1,000 votes, where it runs 1.5-3 points lower. A score
    term therefore also favours popular titles. 397 titles hold 0.0 for "no score".
  - Since 2026-12-18 For you learns from those ratings (`rated_titles`, filled by the
    IMDb import). `MAX_POSITIVES` stays 300: with 518 positives, caps of 100-300 give
    AUC 0.65-0.66, no cap 0.62.
  - Score share, similarity and score both as z-scores, all ratings: 0% AUC 0.60,
    10% 0.65, 25% 0.74, 35% 0.79, 50% 0.87. Titles kept from today's top 100: 92, 76,
    66, 52. The top 100's median IMDb votes go 29k (0%), 115k (25%), 215k (50%).
    Adding AniList moves none of this by 0.01 (14 rated titles have one). 25% with
    AniList built 2026-12-18 (`FOR_YOU_SCORE_SHARE`, bead `cue-eel.13`).
  - Confirmed on the live vectors after the real upload (706 ratings, 405 of them
    outside the catalogue): AUC on catalogue titles 0.58 to 0.65 (gain 95% CI
    0.02-0.11), and 32 of the top 100 changed. Score shares 10 / 25 / 35 / 50% then
    give 0.69 / 0.75 / 0.79 / 0.86.
  - Limits: one user, and people choose what they rate.
- **(b) Time a For you recompute after a rating.** Fallback if too slow:
  per-title top-50 neighbour lists.
  **2026-12-17: the ranking is fast; the cache key was slow.** First
  `GET /api/for-you` on the live server took 19.6 s (cached 0.07 s). The server
  log's sqlx slow-statement warning puts 18.9 s of it in the cache-key query:
  `COUNT(*)` / `MAX(title_id) ... WHERE model = ?` on `title_embeddings`, where
  `model` sits after the 6 KB vector blob, so a cold page cache walks every
  overflow page. Vector load, centring and `rank()` together took under 0.7 s, so
  the top-50 neighbour-list fallback is not needed. Fixed by migration 0011 (a
  covering `(model, title_id)` index) plus a `NOT IN` rewrite of
  `missing_for_model`, which also took 20–71 s in every nightly sync. Guarded by
  `embedding_queries_never_read_the_vector_rows`.
  **2026-12-20: that was only half of it.** On the deployed fix the first call after
  the 04:00 sync took 37.3 s, 34.6 s of it in `load_all`'s vector read. The "under
  0.7 s" above was measured right after the slow count had pulled the same pages into
  memory; with the count fixed, the vector read became the cold one. Ask, similar and
  the refine chips read all vectors on every request, so they had the same cost. Now
  one in-memory `VectorStore` serves them all, reloaded after each sync and at
  start-up. Bead `cue-eel.9` closes when the live log's `for-you ready in` line after
  a 04:00 sync is followed by a fast first call.
- **(c) After ~2 weeks, read `requestsThisMonth`** (Settings MOTN line) to clear
  the Phase 2 popularity gate.
  **2026-12-17: cleared.** `GET /api/sync/status` on the live server (image
  `60ae05e`, running since 2026-10-03) read `requestsThisMonth: 36` of 500 on
  17 December, all delta runs: ~66/month. 66 + ~30 (popularity) + a 340-request
  re-seed = 436, under 500. Only the current month is visible to the API.
- **(d) Run the spec §10 `expiring` curl** to clear the Leaving soon gate.
  **2026-12-18: Leaving soon DROPPED.** 0 changes for UK Disney+ and Crunchyroll,
  also with `include_unknown_dates=true` (it defaults to false); the same request for
  Netflix returned a full page of 25, all dated. MOTN has no expiry data for these
  services.

### Deferred minors (sort orders Phase 1)

Carried from the Phase 1 task reviews and the final review. They are not fixed by
the final fix wave, and none of them blocks the merge. One line each.

**Backend: catalogue / `newSince`**
- `fetch_title` loads every `added_at` per detail request (O(n); fine at ~5k).
- `unix_now()` falls back to 0 on a pre-epoch clock.
- No unsorted-input test for `new_since_map`.

**Backend: For you scoring / service**
- One NaN/inf vector makes the centroid non-finite → whole `VectorSet` empty; filter non-finite input before the mean.
- A raw all-zero embedding is not dropped before centring (survives as `-mean`); zero-norm test uses an absolute `EPSILON`.
- Tuning: with centred vectors `neg` can be negative (all negatives dissimilar) → acts as a bonus; consider clamping at 0 (see item (a)).
- `VectorSet` build clones vectors (2× peak memory); per-candidate `Vec` allocation in `candidate_score` (see item (b)).
- Top-k / negative cosine ties are resolved by unstable selection, not by id.
- No tests for negative recency tie-break, empty build input, mode-length tie.
- Single mutex: cache hits queue behind an in-flight recompute.
- Result key misses a same-second count+sum-preserving rating swap; vector key misses an embedding re-upserted in place (same count/max id) until a titles/sync change.
- No tests for rebuild via titles-count/sync_run change or the handler 500 path; the 500 has an empty body (other routes use JSON `{"error"}`).
- Production `AtomicUsize` counters are only read by tests.

**Backend: similar strip**
- `/api/ask/similar` (every detail view) runs `embeddings::load_all` (~5k × 1536) and a full cosine scan on an actix worker; share `ForYouService`'s cached vectors or move the scan into `spawn_blocking`.

**Backend: MOTN sync**
- Cached-catalogs fallback is tested only for HTTP 500, not for unparseable / none-listed with a cache present.
- No test pins "429 on `/countries` never falls back to the cached catalogs".
- `/changes` requests are not asserted against `requests_this_month`.
- `unparseable_countries` test asserts only `is_err()`, not the cause / that nothing was cached.
- The fallback doesn't refresh `checked_at`, so `/countries` is retried on every delta while it keeps failing (~1 req/day).
- A future-dated `SEED_FAILED_AT` / `checked_at` (clock stepped back) stretches the windows.
- `motn_meta::now_unix()` duplicates `catalogue::unix_now`.
- Observation (pre-existing): a seed whose `/countries` lists only one of disney/crunchyroll returns Ok with one service, and `run_sync` reconciles the other to empty because `services()` returns both.

**Backend: sync status**
- The state test inserts a `motn_catalog_cache` row via raw SQL (schema-coupled).
- `has_source` is covered only via route tests.

**Frontend: API / types tests**
- `forYou.test.ts`: one test asserts two cases with a mid-test re-stub; `toHaveBeenCalledWith` pins exact fetch args; `client.test.ts:70` regex looser than its siblings.

**Frontend: catalogue store**
- Older store test files don't mock `@/api/forYou` (the real fetch fails and is swallowed); add a global `vi.mock` in setup.
- "refine keeps an explicitly chosen sort" can't tell the refine success branch from the error branch.
- No test for equal non-null `newSince` falling through to rating/id; `byTrending` recomputes `externalRating` per comparison; module-level `forYouSeq` is shared across Pinia instances.

**Frontend: FilterBar**
- Retry button has no explicit `:focus-visible` style; the hint/error line has no `aria-live` region.
- No test for the unlock hint in answer mode with basis < 3 (the in-flight/no-hint case is now covered).

**Frontend: Settings**
- No tests for `lastMode` null omission or the exact back-off boundary; `SEED_BACKOFF_SECS` is duplicated client-side; test wrappers are not unmounted; docs say "spec §10" without a path.
