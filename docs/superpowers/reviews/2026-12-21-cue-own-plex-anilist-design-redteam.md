# Red team: each person's own Plex and AniList (accounts stage 2)

> **Correction, 2026-12-21:** neither of the two other Plex profiles in this household belongs to the second
> person, who has no profile yet. Where this review says otherwise, it repeats a wrong assumption.

Date: 2026-12-21. Target: `docs/superpowers/specs/2026-12-21-cue-own-plex-anilist-design.md` ("the spec").
Brief: find why this is the wrong thing to build. Read from the code, the documents and the web. No build
or test was run, and no Plex server, plex.tv, AniList or live deployment was contacted.

**Verdict:** the way it reads Plex is right, and I found evidence for it that the spec lacks. What is wrong
is the size: about half of it serves nobody who is known to exist. The rest needs one missing check, on
the server's own token, before it keeps its main promise.

**Do these before planning:**

1. Build Plex for other people first. Leave account 1 and AniList as they are (objection 1).
2. Before any code, have the second person sign in and use cue, and count what their profile holds (objection 2).
3. Check whose token `PLEX_TOKEN` is whenever it changes (objection 3).
4. Fix the AniList transaction and the rule about empty lists, if AniList stays in (defects 1 and 2).

---

## The three objections

### 1. (a) Simpler design: only Plex, only for other people

The stated problem is one person whose Plex plays do not arrive (spec lines 8-9). This solves it:

- An admin connects or disconnects a Home profile for anyone except account 1.
- The four checks before each read, "keep the last good data", and the error shown in Settings all stay.

Account 1 keeps what it has today: `PLEX_TOKEN`, `ANILIST_USERNAME`, and the rule that it cannot be removed.

| Left for later | What it costs in the spec |
|---|---|
| An AniList name per person | A form, connect and disconnect, the rule for empty lists, a second source in the table |
| Moving `ANILIST_USERNAME` into the database | A one-time move at start-up, then a setting that is silently ignored (lines 71-72) |
| Removing account 1 | Undoing a guard that exists for a reason (`src/db/users.rs:296`), and what happens to the main profile then |
| "Change" as its own action | "Read the new one first, replace all at once" (line 66). Disconnect, then connect, does the same |

**Evidence.** Nothing I found in the spec, the accounts design, the parking lot, the tracker or the project
notes says that anyone but the first person has an AniList list. The accounts design names AniList per
person as a goal, not as a request with somebody behind it. Nor did I find anyone asking to remove account 1.

**How likely:** high that these parts go unused in the first months. **Cost:** moderate. It is extra code
and tests, and it moves the only account with real data to a new source of settings in a one-way update.

**Smallest change:** split the spec into 2a (above) and 2b (the table), and start 2b when somebody has a
list to connect.

**I also looked for a cheaper way to read Plex, and the spec's choice holds.** Its Approaches section
should record why, because a builder will find the first of these at once:

- **One call that lists everybody's server key** (`/api/servers/{id}/shared_servers`, missing from the spec).
  It needs no switch and also covers people with their own Plex account. python-plexapi's `switchUser` uses
  it. But Plex stopped returning these keys in March 2026, restored them two days later, and said it still
  intends to remove them, with notice (Plex staff, forum thread 935164). Do not build on it.
- **The server's own play history** (the spec's approach 3). Plex documents it, with a filter per account.
  The doubt about titles marked by hand is justified: forum users saw such marks in it in 2023 (thread
  831078), but the source of another tool (Shortlist, `engine/clients/plextv.py`) says a mark was missing
  from 11,476 history rows when checked in July 2026. A forum user also says a film stopped half-way is
  listed (thread 830753).
- **Switching profiles** (chosen). A python-plexapi maintainer calls it the supported way, the one Plex's
  own apps use (thread 935164). That is a forum statement, not Plex documentation.

### 2. (b) Assumed: that the second person uses cue and marks everything there by hand

The spec's reason to exist is one sentence: the second person "has to mark everything by hand". It is
written as a fact. The records say otherwise:

- Accounts went live on the day the spec was written. "A second account starting empty" is still on the
  list of things to see (`cue-eel.22`, open), and `NEXT.md` still suggests adding the second person as
  something to try.
- So nobody has recorded that the second person has signed in, let alone marked titles by hand.

**What they would get is also smaller than it sounds:**

- **For you does not learn from plays.** It learns from ratings only, and shows nothing below three liked
  titles (`src/services/for_you.rs:36`, `:145`, `:209`). Plex plays only take titles out of it.
- **Streaming is still marked by hand.** Only Plex reports plays; the Disney+ and Crunchyroll source does
  not know them (`src/sync/mod.rs:88-90`).
- **One of their two profiles has never played anything** (`docs/parking-lot.md`). How much the other holds
  is not written down. The check's result says only "clearly different from the owner's".

**How likely:** I would call it even odds that it changes what to build first. **Cost:** the whole stage, if
they do not come back to cue, or if For you stays empty and that was what mattered.

**Smallest change:** three steps, no code.

1. Add the account and let the second person use it for a week or two.
2. Have the check script, which already works, print how many films and shows their profile has played.
3. Ask them which they miss more: statuses, or recommendations. For the second, rating titles or an IMDb
   import helps and exists today.

### 3. (c) The collision: `PLEX_TOKEN` gets replaced, and it is the one token nobody checks

The spec's first promise is "a read as the wrong person is never stored". Its checks apply "before every
read of **another** profile" (line 57). The main profile is defined as whoever `PLEX_TOKEN` belongs to
(line 55), and is read with no check.

**Why within months.** Plex now files this kind of long-lived token under "Legacy" and calls a new kind,
valid for 7 days, the preferred one (`developer.plex.tv/pms`). I found no end date for the old kind. A token
also dies when its owner changes the password and signs out all devices (forum, thread 932451). Either way,
the host pastes a new one.

**What happens if it belongs to somebody else,** for example another Plex account of the host's:

- `sync_watch_data` stores its plays in account 1 without asking whose they are (`src/sync/mod.rs:266`).
- Films marked Watched stay after the token is put right. `replace_plex` keeps every Watched row that the
  new read does not mention (`src/db/watch_state.rs:271-275`), and an unplayed film is never mentioned
  (`src/sync/plex.rs:154`).
- It lands in the only account known to hold real data.
- If the new token belongs to a profile somebody else is connected to, two people share one profile, which
  line 54 forbids.

**It is also the single root.** Every other person is read by switching with this same token. When it dies,
everybody's Plex stops on the same night, although the spec says none can expire (line 31).

**How likely:** that it is replaced within six months, fairly likely. That the new one is the wrong
person's, unlikely. **Cost:** high. It is permanent, silent, and in the account that matters most.

**Smallest change:** remember the Plex id that account 1's token had, and a hash of the token.

- Token unchanged since it was checked: read as now. This still works while plex.tv is down.
- Token new: ask plex.tv whose it is. A different id, or no answer, stores no plays and shows in Settings.
  The library itself still syncs.
- One test: a new token of somebody else changes no row of account 1.

---

## Fixed check: facts set side by side

**Residuals.** The spec has no "N total, M present, K missing" figure. Three sets can be summed:

| Set | Parts | Sums? |
|---|---|---|
| Points the accounts design left "to settle then" (4) | PIN: put off. Renewing tokens: not needed. Learning that it stopped: Settings. Storage: none | Yes, 4 of 4 |
| Kinds of people who watch on the server (4) | Token owner and Home profile without PIN: served. Home profile with PIN and separate account: later | Yes, 2 + 2 |
| Plex profiles recorded in this household (3) | The owner's, the second person's in use, the second person's never played | Yes. One stays unconnected |

The household count covers only the profiles written down. The total in the Plex Home is not recorded.

**Pairs:**

| # | Lines | The two facts | What a reader infers | Holds? |
|---|---|---|---|---|
| 1 | 8-9 | The settings feed account 1 only. The second person has to mark everything by hand | They do so today, and connecting Plex ends it | **No. FLAGGED**, objection 2 |
| 2 | 55-56 | Main plays come with the library read. It needs no switch | It needs no check either | **No. FLAGGED**, objection 3 |
| 3 | 30-31 | No database copy holds a Plex key. None can expire | No Plex credential here can expire | **No. FLAGGED.** `PLEX_TOKEN` can, and everybody depends on it |
| 4 | 31, 78-79 | No copy holds a Plex key. Copy the database first | A copy is harmless | **No. FLAGGED.** It holds password hashes; the accounts design says to treat a copy as private |
| 5 | 29-30 | The check did exactly this. It got each profile's own plays | Every profile was shown to work, every night | **No. FLAGGED.** The recorded result describes one switched profile, on one day. A profile that never played anything cannot show "its own plays" |
| 6 | 62 | Read the libraries. Seeing none is a failure | Seeing some means the read is complete | **No. FLAGGED**, defect 3 |
| 7 | 63 | A failed read keeps the last good data. It is tried again next night | A failure costs a night | **No. FLAGGED.** A lasting failure freezes that person's data for good, and only Settings says so |
| 8 | 93-94 | cue gives the same device name. So it should be one entry | The name is what identifies a device | **No. FLAGGED.** Plex documents `X-Plex-Client-Identifier` as the unique one, and the name as a friendly label. cue sends neither today (`src/sync/plex.rs:207-215`) |
| 9 | 35-36 | History was never tried. Marks by hand may be missing | It was rejected on a guess | It was, but the guess looks right (objection 1). Cite the evidence |
| 10 | 58-59 | A made-up token must be refused. A server open to the local network could answer as its owner | If it refuses, a dead token will be refused too | Yes, going by the forum reports in thread 932451 |

Pairs 1 and 2 are objections 2 and 3. None of the others is heavier than objection 1, so none displaces it.

---

## Smaller defects and missing rules

**Would store or keep the wrong thing**

1. **AniList is stored in two transactions.** Statuses go in one and scores in another
   (`src/sync/anilist_ratings.rs:241`, `:244`). The rule on line 64 speaks of "that very transaction". Taken
   literally, a disconnect between the two brings the scores back. Use one transaction, started with
   `BEGIN IMMEDIATE`, since both use a plain `begin()` today; the comment at `src/db/watch_state.rs:253`
   says why that fails.
2. **The rule for an empty list contradicts two others (lines 69-70).**
   - "As today" is not a clean failure. A list without scores has already replaced the statuses when the
     error is raised, so not all of the last good data is kept.
   - Changing from a list with scores to one without is refused for ever, because that person "had some".
   - Someone who clears their scores on purpose fails every night, with no way out but to disconnect.
   - Fix: compare with what the *same* connection brought before, and offer "yes, it is empty now".
3. **Losing one library of two passes the check.** In-progress marks and episode counts for the missing one
   are deleted (`src/db/watch_state.rs:271-280`). When it returns, a finished show that gained an episode
   becomes In progress instead of Watched with a badge, because the earlier count is gone (`:343`).
   Fix: remember which libraries were seen, and treat a missing one as a failure or keep its rows.
4. **Disconnecting and reconnecting the same profile loses data.** Watched marks for films since deleted from
   Plex cannot be read again, and the same finished shows turn to In progress. The confirmation should say so.
5. **A late failure is written to the wrong connection.** Line 64 covers what a read brings, not its error or
   its "last read" time. A slow failure of the old profile can mark the new one as broken.
6. **The admin can pick the wrong profile by its name.** The second person here has two, one of them empty.
   Choosing that one passes every check and "succeeds" with nothing. Show how much each has played, and warn
   on zero.
7. **AniList is identified by a typed name.** A wrong name that exists is somebody else's list, and a name can
   change. Keep AniList's own id, show the avatar or entry count, and ask "is this you?". This heals after a
   correction, since each read replaces all rows.

**Failures nobody sees**

8. **The person affected may never look.** The message lives in Settings. After a few failed nights, put a
   mark on the Settings link.
9. **Without `PLEX_URL` or `PLEX_TOKEN` nothing about Plex is shown (line 50),** and Disconnect goes with it. Old
   marks stay with no way to remove them. Hide Connect only.
10. **The person cannot undo it.** They see what they are connected to, but only an admin can disconnect.
11. **A changed `ANILIST_USERNAME` is ignored and only the log says so,** against the goal on line 16.

**Not specified**

12. **Connect during a nightly sync.** `SyncRunner` allows one run at a time (`src/sync/mod.rs:322-330`), but
    Connect is outside it. Say whether it waits, is refused or runs alongside.
13. **How long Connect takes.** It "says how much came in", so the page waits for several requests that may
    each take 120 seconds (`src/http.rs`). AniList also downloads its id map and embeds titles. A proxy may
    give up first. Use a shorter limit, or show progress.
14. **Requests to AniList are spaced within one list only** (`src/sync/anilist_ratings.rs:215`). Several people,
    and anyone pressing Save repeatedly, share one address and one limit.
15. **A switched token opens that person's whole Plex account,** not only this server (forum, thread 935164).
    Dropping it from memory does not end it at Plex. Say whether cue signs it out.
16. **Removing account 1:** say what a later start does with an unmoved `ANILIST_USERNAME`, who may take the
    main profile, and change the README's `reset-account 1` example.
17. **PINs.** One forum report says switching works without the PIN, another says it is needed (both in
    thread 935164). Refuse by the flag in the profile list, not by waiting for the switch to fail.

**Checked and fine:** For you is recomputed after a connect or disconnect, since its cache key covers a
person's marks, ratings and Plex arrivals (`src/services/for_you.rs`, `RESULT_KEY_SQL`). The switch, then
server key, order is what a developer reported working in March 2026 (thread 936928).

---

## What I could not check

- Anything on a real Plex server or on AniList: the check script's output, how many profiles exist, how much
  the second person has played, or whether the first nightly sync with accounts has run.
- The check script itself. It is not in the repository, so "did exactly this" is the spec's word.
- Whether switching sends the person a "new sign-in" message, how often plex.tv allows it, and whether each
  switch leaves a token behind. I found no documentation for any of these.
- When Plex will retire long-lived tokens. One developer reports that a server key obtained with the new kind
  is refused by the server (thread 934478), so moving cue to the new kind may not work yet.
- Whether AniList lets a freed name be taken by somebody else, or its current request limit.
- Whether the forum's account of a local network without sign-in still matches the newest server version.
- The private settings file and its example, which I did not read.

**Kinds of source.** Documented by Plex (`developer.plex.tv/pms`): the history endpoint and its filter, the
client identifier, the 7-day tokens and the "Legacy" heading. Said by Plex staff on the forum: the plan to
remove shared keys. Forum users or the source of other tools: everything else about Plex above.

Sources:
[935164](https://forums.plex.tv/t/information-related-to-security-vulnerabilities/935164),
[936928](https://forums.plex.tv/t/third-party-app-managed-user-session-attribution-via-public-api/936928),
[934478](https://forums.plex.tv/t/question-on-https-clients-plex-tv-api-v2-resources-and-jwt-authentication/934478),
[932451](https://forums.plex.tv/t/plex-api-home-users-and-disabled-authentication-for-lan-in-server-settings/932451),
[831078](https://forums.plex.tv/t/files-marked-as-watched/831078),
[830753](https://forums.plex.tv/t/get-full-plex-history-and-check-if-the-item-has-been-fully-played-or-not/830753),
[Plex server API](https://developer.plex.tv/pms/),
[python-plexapi](https://github.com/pushingkarmaorg/python-plexapi/blob/master/plexapi/server.py),
[Shortlist](https://github.com/stevezau/shortlist/blob/HEAD/shortlist/engine/clients/plextv.py).
