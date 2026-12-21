# Red team: the plan for each person's own Plex and AniList

> **Correction, 2026-12-21:** neither of the two other Plex profiles in this household belongs to the second
> person, who has no profile yet. Where this review says otherwise, it repeats a wrong assumption.

Date: 2026-12-21. Target: `docs/superpowers/plans/2026-12-21-cue-own-plex-anilist.md` ("the plan"), against
its spec `docs/superpowers/specs/2026-12-21-cue-own-plex-anilist-design.md`.
Brief: find why this plan fails. Experiments ran in a throwaway copy of the repository, now deleted. No Plex
server, plex.tv or live deployment was contacted. AniList got a few public queries without a login.

**Verdict:** the design holds, but the plan as written can delete part of account 1's Plex history on the day of
the update. One sentence in Task 4 fixes that. The two other objections are also small changes to the plan.

**Do these before starting:**

1. Ask whose token `PLEX_TOKEN` is before anything is connected by hand, not only at night (objection 1).
2. Copy the known shape of plex.tv's answers into Task 2, and try the branch on the real Plex before merging
   (objection 2).
3. Give a refused `PLEX_TOKEN` its own code, and record failures for the main profile too (objection 3).
4. Fix the five plan defects that stop a task from passing as written (defects 1 to 5).

---

## The three objections

### 1. (a) On the first day, "Read again" on account 1 deletes Watched marks that cannot come back

The migration gives account 1 the row `account = ''`, meaning "the main profile, id not known yet". Only
`check_token` replaces `''` with the real id, and the plan calls it in one place: the nightly sync (Task 4,
`SyncRunner`). A sync at start-up runs only if none ever succeeded (`src/main.rs:131-138`). So from the update
until that night the row says `''`, and that is when Task 7 tells the user to go to People and connect somebody.

**What goes wrong in that window:**

- **Account 1's own row has "Read again".** It sends the main profile's real id. `connect_plex` compares it with
  `''`, finds "the account differs", and first deletes what Plex said (Task 1). Films no longer on Plex are
  gone for good, which the spec itself says. "Read again" does not ask first (Task 6). The row also invites the
  click, because the migration sets no `read_at`, so it cannot say when it was last read.
- **The main profile looks free.** `takenBy` compares ids, and `''` matches none. Another person can be connected
  to it, because the unique index sees `''` and the real id as different. That night `check_token` tries to
  write the same id into account 1's row and fails, and it fails again every night after that.

**Evidence, run.** Task 1's table, index and "delete if the account differs" rule, on a database made by
migration 0015 and then upgraded. Account 1 had a watched film since deleted from Plex, and a finished show
that had gained an episode:

| Step | The deleted film | The finished show |
|---|---|---|
| After the upgrade | Watched | Watched, new episodes |
| After a nightly refresh | Watched | Watched, new episodes |
| Id checked first, then "Read again" | Watched | Watched, new episodes |
| **"Read again" before the check** | **no status at all** | **In progress, no badge** |

| Second person picks the main profile | Result |
|---|---|
| Id checked first | refused by the unique index, as intended |
| **Before the check** | **accepted; then `check_token` fails with `UNIQUE constraint failed: connections.account`** |

**How likely:** fairly likely for the first, since the instructions lead there on the first day. Unlikely for the
second. **Cost:** high. It is permanent, silent, in the account with the most data, and only the database copy
brings it back.

**Smallest change:** one sentence in Task 4: "`People` runs `check_token` before listing profiles and before any
Plex connect, and refuses with `plex_tv` if the id is still unknown." Listing profiles needs plex.tv anyway, so
this costs nothing. Add both tables above as tests.

### 2. (b) What plex.tv really answers is known, but not in the plan

Task 2 parses four plex.tv answers. The plan names the addresses, but not one element or attribute, except the
profile name (`title`, else `username`). I searched the documents, notes, tracker, source and the ignored working
folder for the rest and found nothing. It exists only in the check script from the same day, in a session's
temporary folder that a clean-up may empty. The script reads:

| Answer | What the script relies on | Risk if guessed |
|---|---|---|
| Profile list | `id`, `title`, `username`, `admin`, `restricted`, and `protected` for a PIN | "protected" and "restricted" are easy to swap. The second is set on both profiles that were tried, so every profile would look as if it had a PIN |
| Switch | status **201**, and `authenticationToken` on the outer element | a test for exactly 200 refuses every switch |
| Whose token | `id` on the outer element | |
| Resources | `clientIdentifier` equal to the server's machine id, then `accessToken` | |
| Made-up token | tried on `/library/sections`; answered 401 | on `/identity`, every server may look open |

**Why it matters.** The plan is written for workers with no memory of that check. They would write the fake plex.tv
and the parser from the same guess, and the rule "no test contacts plex.tv" means nothing can contradict it. All
tests pass either way. The first real contact comes after the push to `main` that publishes `latest`, and after a
database change that cannot be undone. A wrong guess shows up as `plex_tv`, which points away from the cause.

**This project has been caught by Plex answers before.** Outside ids are missing unless asked for with
`includeGuids=1` (`src/sync/plex.rs:65-71`), and the score sits in a different field than expected in 193 of 193
titles (`src/sync/plex.rs:336-339`). Both are now comments in the code.

**One value was never seen:** a profile with a PIN. Neither profile that was tried had one, so `HasPin` rests on the
name `protected` alone.

**How likely:** a wrong guess in at least one place, moderate. **Cost:** moderate. Nothing wrong is stored, because the
checks fail closed, but the feature does not work after a one-way update.

**Smallest change:**

- Copy the table above into Task 2 and make the fake answer in exactly that shape, 201 included.
- In Task 7, move the first real read of another profile before the merge: run the branch once on a copy of the
  database.

### 3. (c) When the server's own token dies, nobody is told the truth

A Plex token stops working when it is revoked, for example by a password change that signs out all devices. The
earlier review called a replacement within six months fairly likely. Everybody's plays depend on this one token.

**What the plan then shows:**

- **Other people:** `plex_tv`. Task 2 sends every refusal that is not a PIN or a missing profile to that code,
  so a dead token looks like an outage that heals by itself. It never does.
- **Account 1:** nothing. `sync_all` notes failures for every Plex connection "that is not the main person's", and
  `run_sync` only stores successes. The account card says connected, with an old date, and the avatar never gets its
  mark. The spec promises "what went wrong and what to do" on that line.
- **`check_token` does not notice.** The hash has not changed, so it stops there "without plex.tv".

**Evidence, run.** A sync against a fake Plex that answers 401, with the planned table in place:

- `run_sync` returned `Ok(())`.
- `sync_runs` got `plex error HTTP status client error (401 Unauthorized)`, so the Sync card does show that Plex
  failed.
- Account 1's connection kept `read_at`, `error` and `failing_since` all empty. No step in the plan writes them.

Review Focus 5 (the admin's row and own card agree) would pass, because both would say nothing.

The same gap covers a Plex server that is off for days: the others get `plex_server`, account 1 gets nothing.

**A second failure that never heals:** removing or recreating a Plex library. Everybody except the main profile
then fails with `library_missing` every night until an admin presses "Read again" for each of them. The spec chose
this, but the affected person cannot do it, so the message must say "ask an admin".

**How likely:** fairly likely within six months. **Cost:** moderate. No data is lost, but plays stop arriving for
everybody while Settings blames plex.tv.

**Smallest change:** add `Problem::TokenRefused` for a 401 to the server's own token, from plex.tv or the Plex
server, with the message "`PLEX_TOKEN` no longer works; the host has to set a new one". Call `note_failure` for
`main_person` when the Plex source fails. One test for each.

---

## The claims the plan rests on

| # | Claim | What I ran | Result |
|---|---|---|---|
| 1 | The unique index keeps one profile to one person | Second person connects the main id while account 1 has `''` | **False** until the first check (objection 1) |
| 2 | Reading account 1 again keeps films that Plex no longer has | "Read again" before and after the check | **False** before it (objection 1) |
| 3 | Every commit compiles and passes (Global Constraints) | Task 3's and part of Task 1's signature changes, with `cargo check` | **False** for Tasks 1 and 3 (defects 1 and 2) |
| 4 | "Two reads at once are 2 s apart (paused clock)" can be tested | A request to a local server with the clock paused | **False** as described (defect 3) |
| 5 | AniList says whose list it is, and answers 404 for an unknown name | Public queries | **True**. `MediaListCollection` has `user{id}`, also when the answer holds no entries (asked for a chunk past the end) |
| 6 | Without account 1, setup stays closed | Deleted account 1 in the upgraded copy | **True**. `needs_setup` is false, claiming is refused, and its rows in all three tables are gone |

Before any change, all 359 backend tests passed in the copy.

**Could not be run,** because each needs a real Plex:

- The four plex.tv answers. The recorded result of the earlier check is the only evidence: both profiles were
  switched and read, and a made-up token got 401. I read that result and did not repeat it.
- That the fixed client id does not disturb the server's own token.
- That a Plex server open to the local network accepts a made-up token. Check 1 depends on it.
- What the profile list holds for a host without a Plex Home. If it is empty, the main profile cannot be picked.

---

## Fixed check: facts set side by side

**Residuals.** Each one summed:

| Set | Parts | Sums? |
|---|---|---|
| Problem codes in Task 1 (14) | Plex 8, both sources 1 (`WrongPerson`), AniList 4, `TooSlow` 1 | Yes |
| The same 14 by answer in Task 5 | 409: 7. 502: `plex_tv`, `plex_server`, `anilist_down`, `too_slow`. Nightly only: `library_missing`, `empty_list`, `no_scores` | Yes, 7 + 4 + 3. A dead token is in none of them |
| New routes (6) | Own 3, admin 3 | Yes |
| Checks before a read (4) | Open server, whose token, server key, libraries | Yes |
| Plays in the second person's profile (3) | 1 film, 2 started shows | Yes. How many of them have an IMDb id, and so would arrive, is not said |
| Profiles in this Plex Home (3), from the check's own result | The main one, read with the server's token; 2 switched to, one of which has played nothing | Yes, but the spec gives only the 2 |

**Pairs:**

| # | Where | The two facts | What a reader infers | Holds? |
|---|---|---|---|---|
| 1 | Plan, Task 1 migration test | Account 1 has the one row. Its rows and what it is shown are unchanged | The update is safe for account 1 | **No. FLAGGED**, objection 1 |
| 2 | Spec, "cue remembers whose token" | A new token is asked about first. Until plex.tv answers, account 1 is fed as before | Nothing differs for account 1 before the first answer | **No. FLAGGED**, objection 1 |
| 3 | Spec, "A failed read" | It keeps the last good data. It is tried again the next night | A failure costs a night | **No. FLAGGED**, objection 3. A dead token, a missing library and an emptied list never heal |
| 4 | Plan, Review Focus 3 | Account 1 is still fed. Everybody else sees why | Whoever is not fed sees why | **No. FLAGGED**, objection 3. True for plex.tv only |
| 5 | Spec, approach 1 | Two profiles, once. The right person's token each time | Every kind of profile works, every night | **No. FLAGGED.** Both were managed profiles without a PIN, on one day. The spec's "Not known" admits the second part |
| 6 | Spec, "The main profile" and "What people see" | The main profile needs no switch. A profile with a PIN cannot be picked | The PIN rule does not touch the main profile | **No. FLAGGED**, defect 6 |
| 7 | Plan, Review Focus 1 | Account 1 keeps its rows. It gains none | A new token freezes account 1 | **No. FLAGGED**, defect 8 |
| 8 | Plan, Global Constraints | By hand gives up after 60 s. List requests are 2 s apart across everybody | cue stays inside AniList's limit | **No. FLAGGED**, defect 13 |
| 9 | Plan, Task 4 | A slow connect gives up. It changes nothing | "Too slow" always means nothing was stored | **No. FLAGGED**, defect 9 |
| 10 | Plan, Task 5 | Account 1's rows are gone. Setup stays closed | Nobody can claim a removed account 1 | Yes, run |

Pairs 1 to 4 are objections 1 and 3. No other pair is heavier than an objection, so none is displaced.

---

## Smaller defects

**A task cannot pass as written**

1. **Task 3 does not compile.** It removes `anilist_ratings::sync`, which `src/sync/mod.rs:343` calls until Task 4
   replaces it (`cannot find function sync in module anilist_ratings`). Remove it in Task 4.
2. **Task 1's file list is too short.** The three functions that now take a transaction are also called in
   `src/sync/mod.rs:266`, `src/sync/anilist_ratings.rs:241` and `:244`, and `src/services/for_you.rs:1218`.
3. **The paused clock test cannot be written that way.** `tokio::time::pause` needs tokio's `test-util` feature, which
   is not enabled, so it does not compile. With it enabled, a request to a local server failed as "timed out"
   after 2 ms of real time: a paused clock jumps to the next timer, here a request limit, while the socket is still
   waiting. Test the waiting on its own, without a server, and add the dev-dependency.
4. **404 `plex_not_set_up` breaks an existing test.** `the_table_above_names_real_routes` fails for any listed route
   that answers 404. Run with such a route: it failed on `GET /api/plex/profiles`. Answer 409.
5. **`SyncRunner::new` loses the data folder that `anilist::enrich` needs.** It moves into `People`, which has no way
   to hand it out. Without `People` the public AniList scores would stop too.

**Rules that are missing or contradict each other**

6. **A main profile with a PIN can never be reconnected.** Task 6 disables every profile with a PIN, but the main one
   needs no switch. An owner who puts a PIN on their own profile, for example to keep children out, is locked out
   after one Disconnect. Disable only `pin && !main`.
7. **"Read again" has no id to send.** `PUT /api/users/{id}/plex` needs the profile, but `C` holds only `label`,
   `readAt` and `error`. Add the id for admins, or let an empty body mean "the same one".
8. **The test for a new token contradicts `sync_all`.** When the new token belongs to another profile in the same
   home, account 1 is no longer the main person, so `sync_all` reads it by switching and stores its new plays.
   That is right, but "changes nothing of account 1" would then fail. Say "gains nothing of the other person's".
9. **"Too slow" can be reported after the data was stored.** I ran today's `replace_plex` 3,000 times under very short
   limits: 2,988 finished and 12 gave up, and 10 of those 12 were stored anyway. Put the limit around the reading
   only, not the transaction.
10. **The token goes away and comes back.** After a failed check of a new token, `plex.token_id` is `'?'`. If the host
    restores the old token, its hash matches again. The plan does not say that `'?'` counts as "not known". If it
    counts as known, account 1 is not fed as the main profile any more.
11. **Every server without Plex shows a connected main profile,** because the migration always adds the row and
    Task 6 hides Plex only when it is "not set up and not connected". Hide an unread `''` row there.
12. **A nightly read can overwrite a newer read by hand.** Both have the same user, source and account, so the check
    passes. An old `library_missing` can land on top of the "Read again" that just accepted it. Compare `read_at`
    as well.
13. **The 2 s gap covers list requests only.** The weekly score refresh keeps its own gap (`src/sync/anilist.rs`). A
    Save during it doubles the rate, to about 60 a minute against the 30 the code notes for a degraded AniList.
14. **A failed id map has no code.** `load_map` reads from another site. If that fails, the person is told AniList is
    down.
15. **The avatar's mark stays after the problem is fixed,** until the page is reloaded, because `attention` comes only
    with the session. Load it again after a connect or disconnect.
16. **A proxy may answer first.** cue is meant to sit behind one, and 60 s is a common default limit there, so the
    `too_slow` message may never arrive. Use 45 s. (The proxy default is from memory, not checked.)
17. **The first check trusts whatever token is there.** If the host changes `PLEX_TOKEN` in the same step as the
    update, account 1 is tied to the new token's owner. One line in the README: change one thing at a time.

---

## What I could not check

- Everything listed as "could not be run" above.
- The real database: how many Watched marks belong to films no longer on Plex, and so how much objection 1 costs.
- The frontend parts were read, not run. No components from Task 6 were built.
- The objection 1 runs used the plan's rules written as SQL in a test, not finished code. A builder might notice
  the problem, but nothing in the plan asks them to.
