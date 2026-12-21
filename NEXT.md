# NEXT

## Where we are
Everybody with an account can now have their own Plex plays and AniList list. You connect people to
Plex profiles in Settings, under People; everybody enters their own AniList name. Your own account is
connected to both already. The image is published; it is not on your server yet.

**Before you update:**
1. Copy the database into a **new** folder, not the one from the accounts update. The old version
   cannot open the updated one, so the copy is the only way back.
2. Leave `PLEX_TOKEN` as it is. After the update you can remove `ANILIST_USERNAME`.

The second person has no Plex profile yet. For their plays to show up: add a profile to your Plex Home
without a PIN, share the libraries with it, then press Connect next to their name in Settings.

Next, if you want it: "Sign in with Plex" and separate Plex accounts, mostly for other people who
host cue, or a layout for phones.

## How to run
- Backend tests: `cargo test`. Lint gate: `cargo clippy --all-targets -- -D warnings`.
- Frontend tests: `cd frontend && npm test`; build with `npm run build`.
- Server: stop cue, copy its database (`cue.db`, and `cue.db-wal` if there is one), pull
  `ghcr.io/progdroid/cue:latest` and start the stack again.
- Forgotten password, or somebody else made the first account: run `cue reset-account` inside the
  container. It lists the accounts and says what to type next.

## How it behaves
The catalogue loads all ~5,600 titles in well under a second. A title opens a detail
view with description, cast, ratings and "Watch on" buttons that open Disney+,
Crunchyroll or your Plex web app on that title. Ratings and statuses stick.
Rating something counts as Watched. Plex and your AniList list set the status too; the
newest of those and your own choice wins. "To watch" hides what you are done with.

## Try this
- After updating, open Settings: your account should show your Plex profile and your AniList name.
  Your ratings, statuses and "For you" should look the same as before.
- Under People, press Read again next to your own name: it should say how many films and shows came in.
- In Settings, add the second person with a first password. They sign in on their own device, choose
  their own password, and start with nothing rated or watched.
- Rate the same title differently on both accounts: each should keep their own.
- Sign in on your phone. It should stay signed in for 90 days after your last visit.
- Look at Settings as the second person: no list of people and no Sync now.
- Press "To watch" above the grid: nothing you are done with should be there.
- Open a show you are part-way through on Plex: it should say In progress.
- Find DanDaDan. If you have rated it or marked it Watched, it should stay out of "To watch"
  and "For you" until the new season is out.
- Open an anime you rated on AniList but not on IMDb: your rating should be there.
- After the next sync, check a film or show you just played on Plex: its status should be right.
- Open any title first thing in the morning: "More like this" should fill in at once too.
- Go to Settings: the sync status card should also load straight away.
- Scroll far down the library, open a title, press back. Do you land where you were?
- Set the rating filter to 8+: the grid should narrow to highly rated titles.

## Things you might notice
- No New episodes badge, or an incomplete set, until about 23 December, while the episode check
  catches up. Episodes from before the past week never get one.
- If an outside service hangs, that part of the sync is skipped for the night and tried again the
  next. Ask gives an error instead of loading for ever.
- Disney+ badges may come days late: the service seems to report Disney+ in batches.
- A show with unplayed specials on Plex stays In progress until you press Watched.
- An episode you watch on Crunchyroll while Plex also gets a copy can still show the badge.
- A show has one rating in cue, so AniList seasons are averaged (JoJo becomes a 9).
- Clearing an AniList rating in cue only lasts until the next sync. Rate it in cue to
  override it for good.
- Initial D shows no AniList score (known, in the backlog).
- Plex posters are resized by your Plex server; the first view of each may take a moment.
- AniList scores refresh once a week, as part of the nightly sync.
- Over plain http the sign-in page warns that the connection is not encrypted. That is true: use
  the https address when you are not on the server itself.
- If Plex or AniList could not be read, Settings says why and cue keeps what it had. After three
  days your picture at the top gets a mark.
- Profiles with a PIN are listed but cannot be picked yet.
- cue switches to a connected profile every night. Plex may show that as a new device called "cue".
- After five wrong passwords for a name, each further try has to wait, up to a minute. Devices
  already signed in are not affected.
- On a phone, only the sign-in page and Settings are made to fit. The rest is still laid out for
  a desktop.

## Tell me if
- After the first nightly sync, a Plex play or an AniList rating of yours is missing.
- Plex sends anybody a message about a new sign-in because of cue.
- A message in Settings is unclear, or tells you to do something that does not help.
- Either of you ever sees something that belongs to the other.
- You are asked to sign in again when you should not be.
- The Apothecary Diaries gets a badge in the next few days. You finished it, so it should not.
- You see the first New episodes badge: which show, and was there really something new?
- A show is in the wrong status, or has a New episodes badge with nothing new to watch.
- An AniList rating is missing, or sits on the wrong title.
- Any Plex poster is missing, blurry or oddly cropped.
- "For you" feels too much like a list of popular titles, or lost something you liked.
- "For you" is slow again on the first open after a sync.
- Back from a title does not return you to the same place in the grid.
- The rating filter misbehaves.

## Housekeeping
- Two ideas for later are in `docs/parking-lot.md`: a phone layout, and better AniList scores
  for shows with several parts.
- When you rate more on IMDb, export and upload again. IMDb offers no automatic way.

## Known rough edges
- Each test run on Windows leaves about 100 MB of temporary databases in your Temp folder. They
  had grown to 14 GB and are cleared; stopping it is in the backlog.
- Two other database reads in the nightly sync are slow on a cold disk (reading the
  streaming-catalogue cache, 4-15 s). Harmless at 4 am.

## Feedback log
- 2026-12-21: the check against the real Plex worked with the final code, on your profile and on one
  of the others. The second person has no Plex profile yet.
- 2026-12-21: accounts are on the server. Ratings, statuses and "For you" look the same as before.
- 2026-12-21: "last change was fine, 'For you' was fast". The first page load with Trending is a
  little slower, under 2 seconds, "wasn't that slow".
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
