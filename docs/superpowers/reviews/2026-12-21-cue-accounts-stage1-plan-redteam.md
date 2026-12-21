# Red team: accounts stage 1, implementation plan

Date: 2026-12-21. Target: `docs/superpowers/plans/2026-12-21-cue-accounts-stage1.md`.
Brief: find why the plan fails. Probes ran in a scratch crate on this repo's `Cargo.lock` and in Python's
SQLite. The cue crate itself was not built, and no server, live or local, was contacted.

**Verdict:** the design of the guard, the tables and the libraries holds up; every library premise passed.
What fails is the proof. The check meant to show that the update changes nothing for account 1 cannot fail
for For you or for badges, and the tests that keep two people apart look in one direction only.

**Change before starting:**

1. Task 8: put vectors and episode rows in the upgrade database (objection 1).
2. Task 1: add rows with empty halves to the migration fixture, and state which columns may be null
   (objection 1).
3. Task 4: move the 14 test apps that skip `routes::configure` onto it (objection 2).
4. Tasks 1, 5 and 7: decide what happens to the Plex and AniList feeds when account 1 is removed, and test that
   B's Plex result does not depend on A (objection 3).

---

## Objection 1 (a): the upgrade check passes whatever happens to For you and to badges

The spec requires: "account 1 shows the same catalogue statuses, ratings, badges and For you order as before".
Two steps are meant to prove it. Neither covers For you or a realistic episode row.

**Task 8, For you.** It runs "with no keys" on 28 seed titles and expects `/api/for-you` to be identical.
Without an OpenAI key nothing writes a vector: the only non-test writer of `title_embeddings` is
`embeddings::upsert`, called by the backfill. The ranking code, copied out and run:

| Database | Ratings kept | Ratings reversed | Ratings lost |
|---|---|---|---|
| No vectors (Task 8) | `ids: [], basis: 0` | `ids: [], basis: 0` | `ids: [], basis: 0` |
| 12 vectors (control) | `[12, 11, 10, 9]` | `[9, 10, 11, 12]` | `[]` |

An upgrade that lost every rating would still show "identical" for For you. The catalogue comparison would
catch lost ratings, but not a wrong date, which For you uses to choose which likes count. No other task compares
For you across the migration.

**Task 8, badges.** `show_episodes` is written only by a Plex sync and the streaming check. Both need keys, so
the table is empty in both binaries.

**Task 1, the fixture.** Its one `show_episodes` row has "both arrivals and both counts": all four columns
filled. The code also writes half-empty rows: a streaming-only show has no Plex values, and a Plex show with no
arrival has neither date. The plan does not say which new columns may be null, or that halves with nothing in
them are left out. Three versions of the migration, run through sqlx with foreign keys on:

| Migration | Plan's fixture | Plus one streaming-only and one Plex-only row |
|---|---|---|
| Counts `NOT NULL`, empty halves left out | passes | passes |
| Counts `NOT NULL`, all rows copied | **passes** | `NOT NULL constraint failed: plex_shows.episodes` |
| `streaming_at NOT NULL`, all rows copied | **passes** | `NOT NULL constraint failed: ...streaming_at` |

The last two pass every listed test and then stop cue from starting on any database with such rows. (The migration rolls
back, so the old image should still work.)

**Smallest change**
- Task 1: write the column nullability and the two `WHERE ... IS NOT NULL` filters into "Produces". Use three
  rows in the fixture: all four values, streaming only, Plex only with no arrival.
- Task 8: insert vectors with a script (a few numbers each is enough, under the current model name), at
  least 3 ratings of 7 or more, and the three episode rows. Check that `basis` is at least 3, `ids` is not
  empty and at least one badge shows **before** comparing.

---

## Objection 2 (b): "wrapped inside `routes::configure`, so every test meets it" is false

Counted over every `init_service` call in `src/routes`:

| File | Through `routes::configure` | Mounts handlers itself |
|---|---|---|
| `ask`, `catalogue`, `images`, `import`, `watch` | 4 + 4 + 6 + 5 + 5 = 24 | 0 |
| `user_data` (ratings and statuses) | 0 | 10 |
| `sync` | 0 | 3 |
| `for_you` | 0 | 1 |
| **Total: 38** | **24** | **14** |

The 14 cover the personal writes, For you and the route that becomes admin-only: the handlers where a mistake
matters most.

**What happens.** `CurrentUser` answers 401 "if the guard did not run". So in those tests the planned helper
`sign_in(pool, user) -> header` does nothing: they stay 401 with a valid cookie. Whoever does Task 4 then
either moves them onto `configure`, which is right but not in the plan, or adds a way to insert a `CurrentUser`
by hand. The second is quicker and leaves these handlers tested without the guard for good.

`user_data.rs` also repeats its three routes in the test module and says that this "mirrors production". That
copy can drift from the real table.

**Smallest change.** Add to Task 4: "First move the tests in `user_data.rs`, `sync.rs` and `for_you.rs` onto
`routes::configure`. No test builds a `CurrentUser` by hand." `import.rs` already shows how to supply the
missing app data.

**A second false count, same category.** Task 2 says "`?2` limits all seven personal subqueries, plus the sum of
`plex_shows.arrived_at`". There are six. See fixed check, pair 1.

---

## Objection 3 (c): one fixed Plex owner, and tests that cannot see a leak towards the second person

**Removing account 1 stops Plex and AniList for good, and nobody is told.** Another admin may remove account 1;
only the last admin is protected. From then on:

- The feeds are tied to `UserId::OWNER = UserId(1)`, "only if that account exists".
- `AUTOINCREMENT` never gives the id out again. Run: after removing 1, the next accounts were 2 and 3.
- `reset-account` needs an existing id, so it cannot bring it back.
- The sync still reports success. `sync_without_account_1_stores_no_plays_and_succeeds` makes that permanent.
- The confirmation says only "Their ratings and statuses are deleted too".

So the host who set cue up, made someone else admin and then tidied up the old account has a server that reads
Plex every night and drops the result. The way out is editing the database by hand, or stage 2.

*Smallest change:* in stage 1, refuse to remove account 1 (409 `feeds_account`, with a plain message). If it must
be removable, store the feed owner in `app_meta` and let an admin change it. At the least, log a warning on each
such sync and say it in the confirmation.

**The two-account tests look one way.** Each one lets B write and checks that **A** is unchanged. A write that
reads A's rows while working out **B's** result passes. `replace_plex` has exactly that read: its `before` query
joins `watch_state` to the episode counts, and after the split the join needs the owner on both sides. Run, with
A at 10 of 10 played and B at 5 of 10, nothing new since the last sync:

| Join | B's show becomes | A's rows unchanged |
|---|---|---|
| Owner on both sides | In progress | yes |
| Owner forgotten in the join | **Watched** | yes |

The plan's tests pass both ways. In stage 1 only account 1 is synced, so nothing shows. When stage 2 syncs a
second person, shows they are halfway through turn Watched because the first person finished them. That is the
spec's own failure case, one person seeing another's data. `replace_anilist_ratings` has the same shape: if its
conflict check forgets the owner, B's score is dropped because A rated the title. The new key makes that one a
SQL error, so it is safe; the join is not.

*Smallest change:* for `replace_plex`, `replace_anilist`, `replace_anilist_ratings` and `import_ratings`, run the
same call for B in a database with A's rows and in one without, and expect the same rows for B.

---

## Premises, and what was run

| # | Premise | Run | Result |
|---|---|---|---|
| 1 | A guard on the scope also covers paths that match no route | 21 requests to a scope with `from_fn`, `Compress` and an app-wide fallback page | **Holds.** Unknown paths, wrong methods, `/api`, `/api/`, `/api//health`, `/%61pi/...` all 401. `/API/...`, `//api/...` and `/api%2F...` reach the app page, not a handler. The guard can read the pool from app data |
| 2 | A guard can answer with its own 401 body | Same crate, compiled and run with `Compress` | **Holds**, returning `ServiceResponse<EitherBody<B>>` |
| 3 | Table rebuilds and cascades work with sqlx migrations and foreign keys on | Migrations 1-14 plus a draft 15, through sqlx 0.9 | **Holds.** Missing owner: `NOT NULL` error. Unknown owner: foreign key error. Removing account 1 left only the other person's rating and both shared rows. Two claims at once: 1 row and 0 rows. The fixture is the weak part, objection 1 |
| 4 | `argon2` 0.6, `getrandom` 0.4, `sha2` 0.11 work together | Built and run | **Holds.** Defaults are Argon2id, 19 MiB, 2 passes; right password accepted, wrong one refused; SHA-256 gives 64 hex characters. The version in use hashes without a salt argument |
| 5 | Every route test goes through `routes::configure` | Counted the calls | **False**, objection 2 |
| 6 | The For you key has seven personal subqueries | Counted by table | **False**, six |

Also checked: `Secure` detection works for `X-Forwarded-Proto` of `https`, `http` and `https,http`.

**Readers and writers of the three tables.** Searched all of `src` for the names. Outside tests: `catalogue`,
`user_data`, `watch_state` and `for_you`, plus calls from `sync/mod`, `sync/anilist_ratings`, `sync/motn`
(`record_streaming`, shared) and the routes. All are named in the plan or stay shared. The Ask engine reads
none of them.

**Could not run**
- The old and new binary side by side: needs a full build, excluded. Objection 1 rests on the copied ranking code.
- Container behaviour of `cue reset-account`: Docker was not running.
- Browser cookie rules over mixed HTTP and HTTPS: needs a certificate.
- `cargo audit` on the three new crates.

---

## Fixed check: facts placed side by side

**1. Plan, Task 2: "all seven personal subqueries, plus the sum of `plex_shows.arrived_at`".**
- Reader infers: eight personal values. **Unsupported, false.**
- The 13 subqueries today: 6 personal (3 on `user_ratings`, 3 on `watch_state`), 1 mixed (`show_episodes`, both
  arrivals), 6 shared (2 `title_embeddings`, 2 `rated_titles`, 1 `titles`, 1 `sync_runs`). 6 + 1 + 6 = 13.
- After the split: 6 + 1 Plex sum = 7 personal, 1 streaming sum, 6 shared = 14.
- Fix: "all six, plus the Plex sum". Someone looking for the seventh may limit the streaming sum.

**2. Spec, Rules: "each further try for it must wait" next to "People already signed in are not affected".**
- Reader infers: guessing at someone's name cannot touch their signed-in session. **Unsupported.** Task 4 puts
  `PUT /api/password` on the "same throttle", so guesses at the sign-in page also block that person's password
  change.
- It hides more: tries are counted before they are checked, so the right password is refused too. Anyone who
  can reach the page and keeps asking takes each free slot, and a signed-out person stays out.
- Fix: a separate count for `PUT /api/password`, and say in the spec that a name can be locked by others.

**3. Plan, Task 8: "no keys" next to "identical" for `/api/for-you`.**
- Reader infers: For you survived the upgrade. **Unsupported**, objection 1.

**4. Plan, Task 4: three open routes next to a table of "every method and path in `configure`", "all 401".**
- Reader infers: the table covers every route. **Unsupported**, twice.
- 16 routes today + 6 in Task 4 + 5 in Task 5 = 27. Open 3, closed 24. The three open ones cannot be 401, so the
  test needs an exception list.
- Written in Task 4 it holds 22. Task 5 does not say to add its 5, and only a comment reminds anyone. The guard
  still covers them, so this is a weak test, not a hole.

**5. Spec, Plex check: "Neither profile has a PIN or a sign-in of its own, so the Plex button is for other hosts".**
- Reader infers: nobody here could use the button. **Unsupported.** The check switched to a profile "inside the
  owner's account", and the owner of that account signs in to Plex. Say which two profiles "neither" means.
- No effect on stage 1.

**6. Spec, Rules: only the token's hash is kept, "so a copied database cannot be used to sign in".**
- Reader infers: a copied database is harmless. **Partly unsupported.** It is true of sessions. The password
  hashes are in the same file and can be guessed at offline; Argon2id only makes that slow.

None displaces an objection. Pair 1 is part of objection 2 and pair 3 is objection 1.

---

## Smaller items

- A signed-in request to an unknown `/api` path, or a known path with the wrong method, gets the app page
  with status 200, not a 404 (run). `apiFetch` would call that a success. A default 404 on the scope fixes it.
- Watch links are plain links to `/api/titles/{id}/watch/{service}`. After a session ends, clicking one shows
  raw JSON, where the spec promises the sign-in page.
- If the same host name is used over HTTPS and then plain HTTP, browsers do not let the plain page replace the
  `Secure` cookie. Sign-in would answer 200, reload, and show the sign-in page again with no message. From the
  cookie rules, not run. If the session check fails right after a successful sign-in, say so.
- The guard's answer to a database error is not stated. It must be 500, not 401, or a busy database signs people
  out and Review Focus 3 fails.
