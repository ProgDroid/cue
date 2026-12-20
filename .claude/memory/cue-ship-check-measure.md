---
name: cue-ship-check-measure
description: "cue: how to ship a change, check the live server, test an upgrade locally, and measure a For you ranking change; read before deploying or tuning"
metadata:
  node_type: memory
  type: project
  modified: 2026-12-18T17:57:55.993Z
---

**Shipping**
- The user lets the agent push to `main` once tests and clippy pass (2026-12-18, "you can push to main whenever"; he still says so per feature). A push touching code publishes `latest`; he pulls and deploys himself, usually within minutes.
- Wait for CI, then say plainly whether to pull, and what the update needs (new variable, database change, upload). He often deploys as soon as the push is mentioned.
- **A release with a migration cannot be rolled back by pulling the old image:** sqlx refuses a database holding a migration the binary does not know. Tell him to copy the database before deploying, every time there is a new file in `migrations/`.
- A red CI run may still have published the image: the audit job is `continue-on-error` and the image scan runs after the push. Read which step failed. Look at the latest run at session start.
- Debian's fixes lag in the base image, so the runtime stage runs `apt-get upgrade` and is never cached (`no-cache-filters: runtime`).

**Checking the live server**
- Portainer MCP, GET only: container inspect (image label `org.opencontainers.image.revision` = deployed commit) and logs. Inspect sometimes fails with "outputSchema defined": retry it, or read the version from the log lines.
- **Checking badges and statuses without the database:** `/api/catalogue` gives every title's status, badge and rating, and AniList's public `airingSchedules` (about 11 pages a month) says what really aired; match the two locally. A Watched show that aired without a badge is a lead, not a bug: ask whether he rated or updated it recently, because the API does not show the dates.
- **Is the episode check keeping up?** `requestsThisMonth` on `/api/sync/status` growing by about 12 a night means it spent its whole allowance and is behind; about 2 to 4 means it caught up. The log prints no arrivals line when the count is 0.
- For slowness read the log first: sqlx logs slow statements with SQL and time. **A slow query warms the disk cache for the ones after it**, so their times in the same request are not their cold cost; fixing the first moves the wait to the next (cue-eel.9, fixed twice).

**Testing an upgrade locally**
- Migrations are pinned to LF; a CRLF copy changes sqlx's checksums and the app refuses a database made by the published image. Build images from `git -c core.autocrlf=false archive`.
- Run the binary from a scratch directory, so dotenv cannot load the real keys and no outside service is called. Seed titles have no imdb_id: rating and watched writes return 422 until some are set.
- **Sync behaviour can be tried without his Plex:** point the Plex setting at a small local HTTP server returning hand-written library responses, leave the other keys unset, and change its answers between syncs (1 of 10 played, all played, an episode added). It showed the whole status cycle on 2026-12-18. It proves our logic, never Plex's real field values.

**Measuring a For you change**
- Ask the user for a copy of the live DB in `data/` (gitignored; `cue.db` plus `cue.db-wal`). Hold out ratings 5-fold, compare AUC for 8+ against 5-or-less, and compare the binary's top 20 with the prediction.
- Use ALL ratings, not only those joined to `titles`: that join drops more than half, and the user caught the resulting "only 28 low ratings" claim. Say how many rows a join drops.
- `rated_titles` holds live vectors for titles outside the catalogue. Without them, local `bge-small-en-v1.5` (fastembed) gives the same AUC as the live vectors, and IMDb's public datasets supply titles, genres and scores without a key.
- Numbers so far: `docs/superpowers/deferred-followups.md`, Sort orders (a).

**Why:** each of these cost a wrong turn or a false alarm on 2026-12-17/18. **How to apply:** read before shipping or tuning; state of the project is in [[cue-project-state]].
