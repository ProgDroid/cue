# NEXT

## Where we are
Everything planned is built, including the October sort orders (Relevance, Trending,
For you). Since 18 December the server runs the "For you" speed fix and a security update
(32 known vulnerabilities cleared in the Rust libraries, 18 in the Docker image).
Measured on your real ratings, "For you" finds the kind of title you watch but barely
knows which ones you would like. Adding public scores to it should help: your call.

## How to run
- Backend tests: `cargo test`. Lint gate: `cargo clippy --all-targets -- -D warnings`.
- Frontend tests: `cd frontend && npm test`; build with `npm run build`.
- Server: pull `ghcr.io/progdroid/cue:latest` and restart the compose stack. This update
  has no database changes.

## How it behaves
The catalogue loads all ~5,600 titles in well under a second. A title opens a detail
view with description, cast, ratings and "Watch on" buttons that open Disney+,
Crunchyroll or your Plex web app on that title. Ratings and watched marks stick.

## Try this
- Check your ratings and watched marks are still there after the update.
- After the next 04:00 sync, open "For you" (the
  sort menu). It should appear in about a second, not twenty.
- Go to Settings: the sync status card should also load straight away.
- Scroll far down the library, open a title, press back. Do you land where you were?
- Set the rating filter to 8+: the grid should narrow to highly rated titles.

## Things you might notice
- Initial D shows no AniList score (known, in the backlog).
- Plex posters can load slower than streaming ones: they are sent at full size.
- AniList scores are fetched once and not refreshed (on purpose, for now).
- There is no login: anyone who can reach the server can use it.

## Tell me if
- "For you" is still slow on the first open after a sync.
- Back from a title does not return you to the same place in the grid.
- The rating filter misbehaves.
- Anything looks different after the security update.

## Housekeeping
- Decide whether "For you" should also weigh public scores (recommended: yes, equally).
- One check needs you, because only the server holds the streaming-catalogue key. Run this
  there and paste me the result (it uses 1 of the 500 monthly requests). It decides
  whether a "Leaving soon" badge is possible:
  ```sh
  KEY=$(docker exec cue printenv MOTN_API_KEY)
  curl -s -H "X-API-Key: $KEY" "https://api.movieofthenight.com/v4/changes?country=gb&catalogs=disney,crunchyroll&change_type=expiring&item_type=show" -o /tmp/motn-expiring.json
  jq '{n: (.changes|length), dated: ([.changes[]|select(.timestamp)]|length), hasMore}' /tmp/motn-expiring.json
  ```
- To test the IMDb import for real, export your ratings from IMDb and upload the CSV in
  Settings.

## Known rough edges
- The catalogue response is not compressed (1.4 MB per load).
- Two other database reads in the nightly sync are slow on a cold disk (reading the
  streaming-catalogue cache, 4-7 s). Harmless at 4 am.

## Feedback log
- 2026-12-17: "it went alright" (the last change was the memory clean-up and the
  project-start ritual).
