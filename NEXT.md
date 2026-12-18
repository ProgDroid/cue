# NEXT

## Where we are
Everything planned is built. "For you" learns from all 706 of your IMDb ratings, with
public scores deciding 25% of it. Published but not on the server yet: your own AniList
ratings, read from your list at every sync (81 titles, seasons averaged).

## How to run
- Backend tests: `cargo test`. Lint gate: `cargo clippy --all-targets -- -D warnings`.
- Frontend tests: `cd frontend && npm test`; build with `npm run build`.
- Server: pull `ghcr.io/progdroid/cue:latest` and restart the compose stack.

## How it behaves
The catalogue loads all ~5,600 titles in well under a second. A title opens a detail
view with description, cast, ratings and "Watch on" buttons that open Disney+,
Crunchyroll or your Plex web app on that title. Ratings and watched marks stick.

## Try this
- Set `ANILIST_USERNAME` next to cue's other settings, pull the new image, recreate the
  container and start a sync from Settings. Then open an anime you rated on AniList but
  not on IMDb: your rating should be there.
- After the next 04:00 sync, open "For you" (the
  sort menu). It should appear in about a second, not twenty.
- Go to Settings: the sync status card should also load straight away.
- Scroll far down the library, open a title, press back. Do you land where you were?
- Set the rating filter to 8+: the grid should narrow to highly rated titles.

## Things you might notice
- A show has one rating in cue, so AniList seasons are averaged (JoJo becomes a 9).
- Clearing an AniList rating in cue only lasts until the next sync. Rate it in cue to
  override it for good.
- Initial D shows no AniList score (known, in the backlog).
- Plex posters are resized by your Plex server; the first view of each may take a moment.
- About 400 titles show a score of 0 until the first sync after the update, then no score
  or their AniList score.
- AniList scores refresh once a week, as part of the nightly sync.
- There is no login: anyone who can reach the server can use it.

## Tell me if
- An AniList rating is missing, or sits on the wrong title.
- Any Plex poster is missing, blurry or oddly cropped.
- "For you" feels too much like a list of popular titles, or lost something you liked.
- "For you" is still slow on the first open after a sync.
- Back from a title does not return you to the same place in the grid.
- The rating filter misbehaves.

## Housekeeping
- When you rate more on IMDb, export and upload again. IMDb offers no automatic way.

## Known rough edges
- Two other database reads in the nightly sync are slow on a cold disk (reading the
  streaming-catalogue cache, 4-7 s). Harmless at 4 am.

## Feedback log
- 2026-12-18: Plex posters look good and "loading cue feels snappy".
- 2026-12-18: with public scores at 25%, "For you" "makes sense, I'm OK with how it is now".
- 2026-12-18: "For you" was decent before, and "definitely improved slightly" after
  uploading the full IMDb export.
- 2026-12-17: "it went alright" (the last change was the memory clean-up and the
  project-start ritual).
