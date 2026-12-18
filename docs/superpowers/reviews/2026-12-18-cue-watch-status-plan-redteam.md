# Red-team review: watch status plan

**Plan:** `docs/superpowers/plans/2026-12-18-cue-watch-status.md`
**Spec:** `docs/superpowers/specs/2026-12-18-cue-watch-status-design.md`
**Date:** 2026-12-18. Nothing is implemented yet, so histories were run two ways:

- **Today's code:** a scratch crate calling the real `init_pool`, `parse_watch_history`,
  `replace_watch_history` and `set_watched` on a temporary database.
- **The new rules:** a small script written from the spec's Rules and the plan's Task 2. Before
  walking any history it ran 9 assertions taken from the plan's listed resolver and Plex store
  tests; all passed. It is my reading of the plan, not the future code.

Verdict: the storage shape is sound. Three rules are wrong, and the listed tests would pass with all
three wrong. Each fix is one or two lines in the plan.

---

## Objection 1: an AniList update never beats a choice made in cue, but it does clear the badge, so a show vanishes while he is watching it

**Category (a), the spec contradicts itself.**

- Status rule 1: the choice in cue wins "unless **Plex** was played after it". AniList is not excepted.
- New episodes rule: the badge needs an arrival after the latest of the choice, the Plex play, **the
  AniList update** and the rating.

So watching on Crunchyroll with AniList counts as "he has seen it" for the badge and as nothing for the
status.

**History.** Show ticked Watched in cue. A new season starts on Crunchyroll, he watches weekly, and
AniList goes to Watching.

| Day | Event | Result | In To watch and For you |
|---|---|---|---|
| 300 | episode 1 arrives | Watched + badge | yes |
| 301 | he watches it, AniList = Watching | **Watched, no badge** | **no** |
| 307 | episode 2 arrives | Watched + badge | yes |
| 308 | he watches it | **Watched, no badge** | **no** |

Control: the same history without the tick in cue gives In progress throughout, which is right.

**The reverse also fails.** He sets In progress by hand, then finishes the show and AniList says
Completed. The result stays In progress for good, so it stays in To watch and For you with nothing left
to watch. The spec lists that as "failure even if it works".

**Who it hits.** Every tick that exists today: Task 1 turns each one into a manual row, and Review Focus
item 4 protects exactly that. It also breaks the goal "no weekly clicking".

**Smallest change.**
- Spec rule 1: "unless Plex was played **or the AniList list changed** after it".
- Task 1 resolver tests, add: manual Watched then newer AniList Watching is In progress; manual In
  progress then newer AniList Completed is Watched; an older AniList row does not beat the choice.

**Cost of the fix.** AniList's `updatedAt` is "When the entry data was last updated" (introspected), so
editing an old score also counts as a change. On a Completed entry that yields Watched, which is harmless
except over a later-regretted manual In progress or Not seen.

---

## Objection 2: an arrival is stamped when it is noticed, not when the episode became available, so an episode he has already watched raises the badge

**Category (a) and (c).**

**Plex, certain from the plan's text.** Task 2 passes `now` to `replace_plex`, and "growth 10 to 11
records an arrival" does not look at whether the new episode was played. The sync runs at about 04:00.

**History.** Weekly show on Plex, up to date. The episode lands at 18:00, he watches it at 21:00, the
sync runs at 04:00.

| When | Plex says | Result |
|---|---|---|
| week 1 | 11 of 11 played | Watched + **New episodes** |
| week 2 | 12 of 12 played | Watched + **New episodes** |
| day 100, show over | 12 of 12 played | Watched + **New episodes**, still in To watch and For you |

The arrival (04:00) is later than the play (21:00) every time. After the finale nothing clears it except
a click. This is the spec's named failure, "recommending a show with nothing left to watch", and it
happens to whoever watches an episode the day it lands.

**Streaming, likely.** The service's public spec defines `availableSince` as the date the option "was
**detected**". It calls a change's `timestamp` only "Unix Time Stamp of the change". If that is also
detection time, finishing a finale on release night and being detected the next day gives the same
permanent badge. I could not confirm it: that needs a live request.

**Same cause, across services.** He finishes a show on Plex on day 10 and Crunchyroll adds the same
episodes on day 60: Watched + badge. Each change carries `season` and `episode`, but
`parse_episode_changes` returns only `(String, i64)` and drops them.

**Smallest change.**
- Task 2: record an arrival only when the count grew **and** fewer episodes are played than exist. Add
  the test "10 of 10, then 11 of 11 in one sync: Watched, no badge".
- Task 3: before building on `timestamp`, compare one known episode's `timestamp` with its release time
  on the server (one request). If it lags, ignore streaming arrivals within about two days of the mark.
- Cross-service case: either fix it or add it to Known limits. It is not there now.

---

## Objection 3: the migration turns every half-watched Plex show into Watched, and the "stays Watched" rule can then keep it there

**Category (b), a false premise about existing data.**

Task 1: "manual and plex rows become `watched`". But an existing Plex row means "at least one episode
played". That is the behaviour this work exists to replace.

**Evidence, run on today's code.** A show with 1 of 10 played and one with 10 of 10 played produce
identical rows:

```
("ttPART", "plex", "2023-11-14 22:13:20", 1700000000)
("ttFULL", "plex", "2023-11-14 22:13:20", 1700000000)
("ttNODATE", "plex", "2026-12-18 18:27:42", 1797618462)   <- no lastViewedAt: stamped with the sync time
```

**What the first sync does.** Task 2 needs a rule that keeps a show Watched when it was Watched and has
not been played since (10 of 10, then 10 of 11). That rule must hold on later nights too, when the count
no longer grows, so the obvious test is "previous status Watched and no newer play". A migrated 1 of 10
row matches it exactly, because its time **is** `lastViewedAt`.

| How "stays Watched" is written | 1 of 10 after two syncs | Plan's listed tests |
|---|---|---|
| previous Watched, no newer play | **Watched, for good** | pass |
| same, and an episode count was already stored | In progress | pass |

The plan does not choose between them and no listed test tells them apart. The first one keeps the main
bug for every show he has already started, until he plays another episode in Plex. The migration test
(one manual and two Plex rows) would lock the wrong copy in.

**Smallest change.**
- Task 1: copy only `manual` rows and drop the Plex ones. Plex is the source of truth and the next sync
  rebuilds them. Cost: Plex-only titles show as Not seen, or Watched if rated, until that sync, so run
  one right after the deploy.
- Task 2: state that "stays Watched" needs a stored earlier episode count, and test "first sync after the
  upgrade, 1 of 10 is In progress".

---

## Premises, and what was run

The plan lists none. These are the six it rests on.

| # | Premise | Run | Result |
|---|---|---|---|
| 1 | Old Plex rows mean Watched | Today's parser and store on a scratch database | **False**, objection 3 |
| 2 | `/changes` takes `item_type=episode`, `change_type=new`, `order_direction=asc`, `from`; 25 a page; 31 days back; `lastAirYear` exists | Fetched the public `openapi.yaml` and read each parameter | Holds. `lastAirYear` is optional on a show, as the plan assumes |
| 3 | A streaming arrival time is when the episode became available | Same file | **Unproven**, objection 2 |
| 4 | AniList has the six list statuses and a per-entry update time | Introspected `MediaListStatus` and `MediaList` | Holds: CURRENT, PLANNING, COMPLETED, DROPPED, PAUSED, REPEATING. `updatedAt` covers any edit |
| 5 | For you's key query avoids vector rows today, so adding small tables is safe | `cargo test --lib embedding_queries_never_read` | Holds: 1 passed. The plan rightly extends it |
| 6 | Plex's show listing carries total and played counts | A community-written Plex API description defines `leafCount`, `viewedLeafCount` and `lastViewedAt` | **Documented, not confirmed**. The repo's section fixture has none of the three fields |

**Could not run**
- Live Plex: needs a token. `deferred-followups.md` still lists checking `viewedLeafCount` and
  `lastViewedAt` against a real server as open. Task 2 should do it first and save a fixture.
- Live streaming API: excluded by the brief. So premise 3 and the real number of new episodes a night are
  unknown.

---

## Fixed check: facts placed side by side

**1. Spec, Constraints: "500 streaming-service requests a month, about 66 used. The episode check is
capped at 10 requests a night."**
- Reader infers: there is always room. **Unsupported.**
- The 66 adds up: 2 change types x 31 nights = 62, plus a weekly `/countries` at about 4.
- Worst month: 66 + 310 (10 x 31) = 376 used, 124 left.
- A full re-seed costs 340 (`deferred-followups.md`, Sort orders (c)). 376 + 340 = 716, over by 216.
  Without the episode check it fits: 66 + 340 = 406.
- Manual syncs add up to 10 more each.
- Fix: skip the episode check once the month's count reaches 160 (500 - 340). The counter already exists.
- It does not displace an objection: it needs a re-seed in the same month as many capped nights.

**2. Spec, Approaches: "Exact about availability, covers both services with one question".**
- Reader infers: the arrival time is the availability time. **Unsupported**, see objection 2.

**3. Spec, Storage: one row per source, and "re-syncing a source then needs no undo logic".**
- Reader infers: the Plex rows can be rebuilt from Plex at any time. **False.** "Stays Watched" depends on
  the previous row, so a 10 of 11 show rebuilt from nothing is In progress. Say so in the spec.

**4. Spec, Approaches: totals growing is rejected because "the service's totals include announced
episodes".**
- Reader infers: Plex totals do not have that problem. Supported: Plex counts episodes in the library.

**5. Spec, My calls: a small table replaces `watch_history`; "its season and episode columns were never
used".**
- Reader infers: dropping the table loses nothing. The columns half holds: a search of `src` found no code
  using them. The rest fails for another reason, objection 3: the Plex rows change meaning.

No other pair in either document sets a count against an absence or a total against a remainder.

---

## Smaller points, not among the three

- **Unplayed Plex shows.** Task 2 emits a record for every show, Unseen included, and status rule 2 comes
  before ratings. If that Unseen row is stored, a show rated 8 on IMDb that sits unplayed in Plex resolves
  to Not seen. State that a 0-played show updates only its episode count, and test it with a rating.
- **AniList Dropped.** It maps to Watched, so an unscored or 5+ dropped show that is still airing gets the
  badge and returns to For you each week. The spec keeps a show away only when it is rated 4 or lower.
  Suppressing the badge for Dropped needs no new status in cue. This is the user's call.

**Histories that came out right:** rated on IMDb years ago then partly replayed on Plex (In progress);
AniList season 1 completed and season 2 being watched, with no tick in cue (In progress); ticked Watched,
then a new season started on Plex (In progress); a rated film played on Plex (Watched, no badge).
