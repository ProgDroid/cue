# NEXT

## Where we are
Everything planned is built, including the October sort orders (Relevance, Trending,
For you). Today's live check of the home server found most features working on real
data, and found why "For you" took about 20 seconds the first time you opened it after
each nightly sync. That is fixed in code and pushed. It is live once the server pulls
the new image.

## How to run
- Backend tests: `cargo test`. Lint gate: `cargo clippy --all-targets -- -D warnings`.
- Frontend tests: `cd frontend && npm test`; build with `npm run build`.
- Server: pull `ghcr.io/progdroid/cue:latest` and restart the compose stack. The new
  image adds one small database index on start-up (migration 0011).

## How it behaves
The catalogue loads all ~5,600 titles in well under a second. A title opens a detail
view with description, cast, ratings and "Watch on" buttons that open Disney+,
Crunchyroll or your Plex web app on that title. Ratings and watched marks stick.

## Try this
- After the new image is running and the next 04:00 sync has run, open "For you" (the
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

## Housekeeping
- Two checks need you, because only the server holds the streaming-catalogue key:
  run this on the server and paste me the result (it uses 1 of the 500 monthly requests):
  `curl -s -H "X-API-Key: $MOTN_API_KEY" "https://api.movieofthenight.com/v4/changes?country=gb&catalogs=disney,crunchyroll&change_type=expiring&item_type=show" | jq '{n: (.changes|length), dated: ([.changes[]|select(.timestamp)]|length), hasMore}'`
  It decides whether a "Leaving soon" badge is possible. The other check (tuning "For
  you") needs a copy of the live database file.
- To test the IMDb import for real, export your ratings from IMDb and upload the CSV in
  Settings.

## Known rough edges
- The catalogue response is not compressed (1.4 MB per load).
- The Rust version is not pinned, so a new release can add lint errors (it did today).
- Two other database reads in the nightly sync are slow on a cold disk (reading the
  streaming-catalogue cache, 4-7 s). Harmless at 4 am.

## Feedback log
- 2026-12-17: "it went alright" (the last change was the memory clean-up and the
  project-start ritual).
