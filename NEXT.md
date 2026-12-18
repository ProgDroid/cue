# NEXT

## Where we are
Watch status is built, tested and pushed to `main`, ready for you to deploy. Each title is
now Not seen, In progress or Watched, and a finished show comes back only when there is an
episode you have not seen. It has not met your real Plex, AniList or streaming data yet. Still open from before: how fast "For you" opens after a night's sync.

## How to run
- Backend tests: `cargo test`. Lint gate: `cargo clippy --all-targets -- -D warnings`.
- Frontend tests: `cd frontend && npm test`; build with `npm run build`.
- Server: copy the database first (this update changes it, and the older version will not
  start on the changed one), then pull `ghcr.io/progdroid/cue:latest` and restart the
  compose stack.

## How it behaves
The catalogue loads all ~5,600 titles in well under a second. A title opens a detail
view with description, cast, ratings and "Watch on" buttons that open Disney+,
Crunchyroll or your Plex web app on that title. Ratings and statuses stick.
Rating something counts as Watched. Plex and your AniList list set the status too; the
newest of those and your own choice wins. "To watch" hides what you are done with.

## Try this
- After deploying, go to Settings and press Sync now once. Until then, shows watched only on
  Plex appear as Not seen.
- Press "To watch" above the grid: nothing you are done with should be there.
- Open a show you are part-way through on Plex: it should say In progress.
- Find DanDaDan. If you have rated it or marked it Watched, it should stay out of "To watch"
  and "For you" until the new season is out.
- When a finished show gets an episode, look for the New episodes badge. Press Watched
  again to clear it.
- Open an anime you rated on AniList but not on IMDb: your rating should be there.
- After the next 04:00 sync, open "For you" (the
  sort menu). It should appear in about a second, not twenty.
- Go to Settings: the sync status card should also load straight away.
- Scroll far down the library, open a title, press back. Do you land where you were?
- Set the rating filter to 8+: the grid should narrow to highly rated titles.

## Things you might notice
- A show with unplayed specials on Plex stays In progress until you press Watched.
- Seasons that came out more than a month ago do not get the badge on Disney+ or
  Crunchyroll.
- An episode you watch on Crunchyroll while Plex also gets a copy can still show the badge.
- A show has one rating in cue, so AniList seasons are averaged (JoJo becomes a 9).
- Clearing an AniList rating in cue only lasts until the next sync. Rate it in cue to
  override it for good.
- Initial D shows no AniList score (known, in the backlog).
- Plex posters are resized by your Plex server; the first view of each may take a moment.
- AniList scores refresh once a week, as part of the nightly sync.
- There is no login: anyone who can reach the server can use it.

## Tell me if
- A show is in the wrong status, or has a New episodes badge with nothing new to watch.
- A show got a new episode and no badge appeared within two or three days.
- An AniList rating is missing, or sits on the wrong title.
- Any Plex poster is missing, blurry or oddly cropped.
- "For you" feels too much like a list of popular titles, or lost something you liked.
- "For you" is still slow on the first open after a sync.
- Back from a title does not return you to the same place in the grid.
- The rating filter misbehaves.

## Housekeeping
- Two ideas for next are in `docs/parking-lot.md`: a login, and better AniList scores for
  shows with several parts.
- When you rate more on IMDb, export and upload again. IMDb offers no automatic way.

## Known rough edges
- Two other database reads in the nightly sync are slow on a cold disk (reading the
  streaming-catalogue cache, 4-7 s). Harmless at 4 am.

## Feedback log
- 2026-12-18: the latest changes "were fine". New question from testing: what should happen to
  watched or rated shows that are still running.
- 2026-12-18: Plex posters look good and "loading cue feels snappy".
- 2026-12-18: with public scores at 25%, "For you" "makes sense, I'm OK with how it is now".
- 2026-12-18: "For you" was decent before, and "definitely improved slightly" after
  uploading the full IMDb export.
- 2026-12-17: "it went alright" (the last change was the memory clean-up and the
  project-start ritual).
