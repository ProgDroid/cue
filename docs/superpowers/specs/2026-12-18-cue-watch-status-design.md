# cue: watch status, new episodes and the To watch filter

**Date:** 2026-12-18
**Status:** Design approved by the user in conversation ("agree with this design, go for it")
**Bead:** `cue-687`
**Revised:** 2026-12-18 after the plan's red-team review; the user approved every change
**Replaces:** W4 of `2026-06-23-cue-plex-watch-history-import-design.md` (one played episode = watched)

## Why

The user wants seen titles out of the way without losing shows that have more to watch.
Today a show is watched for good after one Plex episode, a rating does not count as having
seen something, nothing filters on it, and For you drops a finished show even when a new
season arrives. The opposite mistake matters as much: a show he loves with nothing new
available (DanDaDan between seasons) is not a good recommendation.

## What he decided

- **Watched means done with it:** finished, or consciously dropped. No separate Dropped
  status; he does not want much to manage. Rating a show 4 or lower keeps it away for good.
- **Three statuses:** Not seen, In progress, Watched. All can be set by hand.
- **A rating, imported ones included, counts as Watched** unless the title is In progress.
- **Plex:** some episodes played is In progress, all played is Watched.
- **A finished show comes back only when an unseen episode is available**, not because it is
  still running or a season was announced.
- **The New episodes badge sits beside the watched tick**, it does not replace it.
- **Filter:** Everything / To watch / Watched. To watch is Not seen, In progress, and Watched
  with new episodes.

## Rules

**Status.**
1. The newest of the choice made in cue, the last Plex play and the last AniList list change.
   One exception: a rating newer than a "Not seen" choice makes it Watched.
2. With none of those, a rating: Watched.
3. Otherwise Not seen.

An unplayed Plex show says nothing, so a rating still makes it Watched. A show that was
Watched on Plex stays Watched when it is deleted from Plex.

AniList: Watching and Paused are In progress; Completed, Dropped and Rewatching are Watched.
A show has several AniList entries: any In progress one makes the show In progress, otherwise
the entry changed last decides.

**New episodes.** A Watched title has the badge when an episode arrived after the latest of:
the choice in cue, the Plex play, the AniList update, the rating. Never when rated 4 or lower,
and never when Dropped on AniList. Pressing Watched again records a new choice, which clears it.

**Arrivals** come from two places:
- *Disney+ and Crunchyroll:* one more nightly question to the streaming service, "episodes
  added since". An arrival is ignored when the episode aired before the previous year
  (the show's last year stands in when the episode's is unknown): that is an old season
  joining the service or listed again, not a new episode. The service may notice an
  episode late, so one that turns up within two days of that latest mark does not count.
- *Plex:* since the last sync the show has more episodes and more of them unplayed. Once
  everything is played the arrival is forgotten. A fully played show that gains
  an episode stays Watched, with the badge, until one of the new ones is played.

**For you** ranks everything in To watch except titles rated 4 or lower. A rated title that is
back in the running is not compared with itself.

## Goals, non-goals, anti-goals

- Goal: no weekly clicking. A show being followed stays In progress and needs nothing.
- Non-goals: episode-level tracking, air dates, part-watched films from Plex, telling
  which season is unseen.
- Failure even if it works: recommending a show with nothing left to watch, or a badge on an
  old show because it moved service.

## Constraints

- 500 streaming-service requests a month, about 66 used. The episode check is capped at 10
  requests a night (25 changes each) and resumes the next night where it stopped. It pauses
  once the month reaches 160 requests, which leaves room for a full reload (about 340).
- A failed episode check must not fail the catalogue sync.
- For you's speed on a cold disk: its cache key stays on small tables.

## Approaches

1. **Episode arrivals (chosen).** Exact about availability, covers both services with one
   question, needs no idea of what is ongoing.
2. **Episode totals growing.** Rejected: the service's totals include announced episodes.
3. **Airing status from AniList.** Rejected: anime only, and "airing" is not "available".

Storage: one small table of statuses per source, resolved when read, over writing a single
final status. Clearing a rating then needs no undo logic. The Plex rows cannot be rebuilt
exactly from nothing: "stays Watched" depends on the previous sync.

## Known limits

- An episode watched on Crunchyroll the day it lands, with an unplayed copy in Plex that the
  nightly sync notices later, shows the badge. One press clears it. A grace period for Plex
  would hide it, but could also hide a whole season added the day after a show was finished.
- The service looks back 31 days, so older seasons of shows finished long ago are not
  flagged on Disney+ or Crunchyroll.
- Adding old seasons to Plex of a show already marked Watched shows the badge. One press
  clears it.
- Finishing a show on one service, and another adding the same episodes more than two days
  later, shows the badge. One press clears it.
- Plex counts specials as episodes, so a show with unplayed specials stays In progress until
  it is marked Watched.

## My calls

- A small table replaces `watch_history`; its season and episode columns were never used. Only
  the ticks made in cue are carried over: the old Plex rows mean "at least one episode played",
  so Plex rebuilds them at the first sync, which should be run right after the deploy.
- The filter starts on Everything and applies to Ask answers like the other filters.
- The first episode check, and one that fell behind, reaches back 7 days. (30 until
  2026-12-20: three nights of 10 requests had not reached the present. Measured that day: the
  latest 75 changes covered 2.5 days, 49 of them two old shows listed again in bulk, Mob
  Psycho 100 and Dr. STONE season 3. `/changes` cannot be limited to given shows; looking up
  each finished show with `/shows/{id}?series_granularity=episode` was the alternative, at one
  request per show.)
