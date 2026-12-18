# NEXT

## Where we are
Everything planned is built. "For you" can now learn from all 695 of your IMDb ratings,
not just the 293 for titles on your services. That and a fix for wrong scores are
published but not on the server yet. "Leaving soon" is dropped: the streaming catalogue
has no leaving dates for Disney+ or Crunchyroll.

## How to run
- Backend tests: `cargo test`. Lint gate: `cargo clippy --all-targets -- -D warnings`.
- Frontend tests: `cd frontend && npm test`; build with `npm run build`.
- Server: pull `ghcr.io/progdroid/cue:latest` and restart the compose stack. This update
  adds one small database table on start-up (migration 0012).

## How it behaves
The catalogue loads all ~5,600 titles in well under a second. A title opens a detail
view with description, cast, ratings and "Watch on" buttons that open Disney+,
Crunchyroll or your Plex web app on that title. Ratings and watched marks stick.

## Try this
- Pull the new image and restart. Then export your ratings from IMDb (Your Ratings page,
  desktop site) and upload the CSV in Settings. "For you" only improves after that.
- Open "For you" before and after the upload: is the new list more to your taste?
- After the next 04:00 sync, open "For you" (the
  sort menu). It should appear in about a second, not twenty.
- Go to Settings: the sync status card should also load straight away.
- Scroll far down the library, open a title, press back. Do you land where you were?
- Set the rating filter to 8+: the grid should narrow to highly rated titles.

## Things you might notice
- Initial D shows no AniList score (known, in the backlog).
- Plex posters can load slower than streaming ones: they are sent at full size.
- About 400 titles show a score of 0 until the first sync after the update, then no score
  or their AniList score.
- AniList scores are fetched once and not refreshed (on purpose, for now).
- There is no login: anyone who can reach the server can use it.

## Tell me if
- "For you" is still slow on the first open after a sync.
- Back from a title does not return you to the same place in the grid.
- The rating filter misbehaves.
- "For you" gets worse after you upload your ratings, or the upload fails.

## Housekeeping
- After a few days with the new "For you", decide whether public scores should count for
  25% of it (recommended; 50% drifts towards whatever is popular).
- When you rate more on IMDb, export and upload again. IMDb offers no automatic way.

## Known rough edges
- The catalogue response is not compressed (1.4 MB per load).
- Two other database reads in the nightly sync are slow on a cold disk (reading the
  streaming-catalogue cache, 4-7 s). Harmless at 4 am.

## Feedback log
- 2026-12-17: "it went alright" (the last change was the memory clean-up and the
  project-start ritual).
