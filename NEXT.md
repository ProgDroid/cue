# NEXT

## Where we are
Watch status is live on your server. Each title is now Not seen, In progress or Watched, and
a finished show comes back only when there is an episode you have not seen. The statuses look
right on your real library.

The faster "For you" is on your server since 20 December, but has not been through a nightly
sync yet, so its speed is not confirmed.

The nightly check for new episodes on Disney+ and Crunchyroll is fixed and pushed, but not yet
on your server. It was starting a month back and never reached the present. It now starts at
most a week back. It also no longer takes an old season that is listed again for new episodes
(Dr. STONE's 2023 season would have given you a false badge).

Suggested next: a time limit on cue's requests to outside services. Without one, a stalled
request could hang the nightly sync until you restart cue.

## How to run
- Backend tests: `cargo test`. Lint gate: `cargo clippy --all-targets -- -D warnings`.
- Frontend tests: `cd frontend && npm test`; build with `npm run build`.
- Server: pull `ghcr.io/progdroid/cue:latest` and restart the compose stack. This update
  changes nothing in the database, so no copy is needed first.

## How it behaves
The catalogue loads all ~5,600 titles in well under a second. A title opens a detail
view with description, cast, ratings and "Watch on" buttons that open Disney+,
Crunchyroll or your Plex web app on that title. Ratings and statuses stick.
Rating something counts as Watched. Plex and your AniList list set the status too; the
newest of those and your own choice wins. "To watch" hides what you are done with.

## Try this
- Press "To watch" above the grid: nothing you are done with should be there.
- Open a show you are part-way through on Plex: it should say In progress.
- Find DanDaDan. If you have rated it or marked it Watched, it should stay out of "To watch"
  and "For you" until the new season is out.
- Open an anime you rated on AniList but not on IMDb: your rating should be there.
- Leave "For you" closed until the next session has timed it after a 04:00 sync. From then on
  it should open in about a second, every day.
- Open any title first thing in the morning: "More like this" should fill in at once too.
- Go to Settings: the sync status card should also load straight away.
- Scroll far down the library, open a title, press back. Do you land where you were?
- Set the rating filter to 8+: the grid should narrow to highly rated titles.

## Things you might notice
- No New episodes badge for the first two nights after updating, while the episode check
  catches up. Episodes from before the past week never get one.
- Disney+ badges may come days late: the service seems to report Disney+ in batches.
- A show with unplayed specials on Plex stays In progress until you press Watched.
- An episode you watch on Crunchyroll while Plex also gets a copy can still show the badge.
- A show has one rating in cue, so AniList seasons are averaged (JoJo becomes a 9).
- Clearing an AniList rating in cue only lasts until the next sync. Rate it in cue to
  override it for good.
- Initial D shows no AniList score (known, in the backlog).
- Plex posters are resized by your Plex server; the first view of each may take a moment.
- AniList scores refresh once a week, as part of the nightly sync.
- There is no login: anyone who can reach the server can use it.

## Tell me if
- The Apothecary Diaries gets a badge in the next few days. You finished it, so it should not.
- You see the first New episodes badge: which show, and was there really something new?
- A show is in the wrong status, or has a New episodes badge with nothing new to watch.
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
- 2026-12-20: "last change was fine", and the faster "For you" deployed the same day.
- 2026-12-20: "last change was fine" (watch status).
- 2026-12-19: deployed and synced. The Apothecary Diaries having no badge is correct: season 3
  was finished and rated the same day.
- 2026-12-18: the latest changes "were fine". New question from testing: what should happen to
  watched or rated shows that are still running.
- 2026-12-18: Plex posters look good and "loading cue feels snappy".
- 2026-12-18: with public scores at 25%, "For you" "makes sense, I'm OK with how it is now".
- 2026-12-18: "For you" was decent before, and "definitely improved slightly" after
  uploading the full IMDb export.
- 2026-12-17: "it went alright" (the last change was the memory clean-up and the
  project-start ritual).
