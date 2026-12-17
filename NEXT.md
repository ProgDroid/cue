# NEXT

## Where we are
Everything planned is built and merged: browsing, asking, catalogue sync (Plex + streaming
catalogue, with incremental updates), posters, IMDb ratings import, Plex watch history, ratings
and watched marks, watch-at-source links, and the rating filter. What is missing is proof that
these work on the real server with your real library: none of the ten live checks is recorded
as done. This session starts on those checks.

## How to run
- Backend tests: `cargo test`. Lint gate: `cargo clippy --all-targets -- -D warnings`.
- Frontend tests: `cd frontend && npm test`; build with `npm run build`.
- Server: pull `ghcr.io/progdroid/cue:latest` and restart the compose stack.

## How it behaves
The catalogue grid loads your whole library, a title opens a detail view with description,
cast, ratings and links to watch it where you have it. Ratings and watched marks stick across a
reload. The Settings page runs a sync and takes an IMDb ratings CSV.

## Try this
Nothing new since the last handoff: only the committed memory notes were cleaned of
home-network detail.

## Things you might notice
- AniList scores are fetched once and never refreshed (on purpose, for now).
- There is no login: anyone who can reach the server can use it. The README says so.

## Tell me if
- Anything in the live checks behaves differently from what this file describes.

## Housekeeping
Nothing to do by hand.

## Known rough edges
- A Plex section can be swept twice per sync.
- The faint text colours may fall short of the accessibility contrast target.

## Feedback log
- 2026-12-17: "it went alright" (the last change was the memory clean-up and the
  project-start ritual).
