# Red team: cue accounts design

Date: 2026-12-21. Target: `docs/superpowers/specs/2026-12-21-cue-accounts-design.md`.
Brief: find why this is the wrong thing to build. Read from the code; no build or test was run, and no
live Plex or server was touched.

**Verdict:** the owner column on personal data is the right core and should be built. What is wrong is
what surrounds it: an admin area nobody asked for, a Plex sign-in button whose use depends on a fact
nobody has asked about, and a nightly Plex read per person that can put one person's plays in another's
account for good.

**Do these before approving:**

1. Ask one question: does the second person's Plex profile have its own email and password, or is it a profile
   inside the user's account?
2. Run the stage 2 check with that profile now, before stage 1.
3. Replace the admin area with a command, and move stage 3 to the parking lot.
4. Add the account check and the undo in objection 3 to stage 2.

---

## The three objections

### 1. (a) Simpler design: a command replaces the admin area, and stage 3 goes

The user asked for a login each, with nothing shared. The spec already needs a command run inside the
container, to reset a forgotten admin password. Let that command also add, list, reset and remove people,
and most of the account management goes away:

| In the spec | With `cue user add / list / reset / remove` |
|---|---|
| Admin role, make or unmake admin, last-admin rule | Gone: whoever can run a command in the container is the admin |
| People list with add, reset and remove in Settings | Gone |
| First password set by someone else, forced change | Gone: the command prompts, and the person types their own |
| "Create your account" page, open to whoever arrives first | Gone, with its risk (see pair 1 below) |
| Admin-only sync | Gone, or left to any signed-in person |
| Sign-in page, sessions, own data, any number of accounts | **Kept** |
| Change password, sign out, sign out everywhere | **Kept** |

It still covers the user, the second person, and a stranger hosting for a family. The cost is that adding a
person needs a terminal, which anyone running this container already used to start it.

The admin gate is also inconsistent. The spec lets every person spend the AI credit without a limit (a
stated non-goal) but guards the sync button.

**The approaches section hides this choice.** All three approaches differ only in how a person signs in.
None varies how accounts are managed or how data is kept apart, which is where most of the work is. Two
options are missing:

- **A second container for the second person, from today's image.** Each has its own database, `PLEX_TOKEN` and
  `ANILIST_USERNAME`, behind whatever login the proxy or VPN offers. No code and no migration.
  - Good as a two-week trial of whether the second person uses cue at all. Not good as the product: no login
    page in cue, everything synced twice, and nothing for other hosts.
  - It must start from a copy of the database with the personal rows removed. An empty one triggers a full
    streaming seed of about 340 of the 500 monthly requests.
  - Each copy counts only its own requests, so sharing one key leaves no safe room for a re-seed.
- **A name passed on by the reverse proxy.** The spec drops proxies because "cue would still need to know
  whose ratings are whose". That does not follow: login proxies commonly pass the signed-in name in a
  header. The better reason to reject it is that it needs a proxy, and trusting a header is unsafe when cue
  can also be reached directly. The spec should say that instead.

### 2. (b) Assumed: that the second person can use "Sign in with Plex"

The user said the second person watches "on their own profile". Plex has two kinds, and the spec knows it:

- **A full account**, with its own email and password.
- **A managed profile** inside someone else's account, with no credentials, which cannot sign in by itself.

Nobody has recorded which one the second person has, and it decides the design:

| Second person's profile | Stage 3 button | Best approach for this household |
|---|---|---|
| Managed | Never works for the second person. It serves only the user, who already has a password | 1 |
| Full account | Works for both | 2 or 3 |

So approach 3 is right in one of two cases, and the spec recommends it without listing the question as
open. Approving the document also approves the choice, so the user could settle it without knowing it
depends on something they can answer in seconds.

**The order makes it worse.** Whether another profile's token returns that profile's plays is checked at
the start of stage 2, after stage 1 and its one-way migration have shipped. If the answer is no, the
second person has an account with no Plex plays, and the main reason for approach 3 is gone. The check needs one
read-only request per library and no cue code. Do it first.

**The second assumed requirement is other hosts.** The user "reckons" people would like several users. That
is a guess about demand, and the spec's Why section states it as fact. Against it: the repository has no
licence file, and the README says "no license granted for redistribution". Whether anyone else runs cue is
unknown; I did not check. Supporting any number of people costs nothing once rows have an owner. The admin
area and a second way to sign in do cost something, and lean on this guess.

### 3. (c) The collision: one wrong Plex read marks films Watched for good

Stage 2 reads plays with each person's stored token every night, and promises that "one person's failure
leaves the others, and that person's stored plays, alone". That covers a read that fails. It does not cover
one that succeeds as the wrong person.

**The damage does not heal by itself**, by today's code:

- `parse_plays` leaves out a film with no plays (`src/sync/plex.rs:154`), so an unplayed film is never
  mentioned to the store.
- `replace_plex` keeps every Plex row that says Watched, unless the new read mentions that title
  (`src/db/watch_state.rs:242` and `:253`). This is deliberate: deleting a film does not unsee it.
- So a single night of the user's plays read into the second person's account leaves each of those films Watched.
  Later correct reads never mention them. They stay out of the second person's "To watch" and For you until each
  is changed by hand. Shows recover, because every show is always reported.

**Three ways to get there:**

1. **The admin picks the wrong profile from the list.** No fault in Plex is needed. Picking the right one
   afterwards does not undo it, and disconnecting removes the token, not the plays.
2. **A server that allows local access without sign-in.** Plex users report that when a home user's token
   expires on such a server, requests are silently answered as the admin (Plex forum, thread 932451). They
   are users, not staff, and one of them disagrees, so treat this as unconfirmed. It is exactly the case a
   check with a fresh token would miss.
3. **A second person who later moves** from a managed profile to a full account.

**Why within six months.** Today there is one token, set by hand. Stage 2 adds one per person, unattended.
Plex has announced sign-in tokens that last 7 days, and whether the old long-lived ones will stay is not
settled in anything I found. A design that stores a token and never refreshes it is built on the old kind.

This is the spec's own definition of failure: "if one person ever saw another's data".

**Fix, all in stage 2:**

- Store the Plex account id at connection. Before each read, ask whose token it is, and treat a mismatch or
  no answer as a failure.
- Connecting a different profile, or disconnecting, removes that person's Plex rows.
- Test it: read A's plays into B, then B's own, and expect none of A's left.
- Extend the check before building to an expired or invalid token. It must be refused, not answered.
- Say what happens when a token expires: who is told, and where.

---

## Fixed check: facts placed side by side

The spec has no "N total, M present, K missing" figure. Its one sum that can be decomposed is the tables,
in pair 4.

**1. "Until the first account is made, whoever opens cue first can make it. That is no weaker than today."**
- Reader infers: the host risks nothing new by waiting. **Unsupported. FLAGGED.**
- Today a stranger who reaches cue shares it with the owner. After the update, the first one to arrive owns
  every rating and the owner is shut out until they run a command in the container.
- The spec names "the update locked the user out" as a failure. Objection 1 removes the page.

**2. "The database keeps only its hash, so a copied database cannot be used to sign in", with "copy the
database first" and "Plex tokens stay on the server".**
- Reader infers: a copy of the database is harmless. **Unsupported from stage 2. FLAGGED.**
- cue must be able to read a Plex token to use it, so it cannot be kept as a hash. The spec does not say
  where tokens live. In the database, every backup holds working Plex credentials.
- Fix: say where they are kept, and that a backup is then a secret.

**3. "One person's failure leaves the others, and that person's stored plays, alone."**
- Reader infers: a bad token always shows up as a failure. **Unsupported**, objection 3.

**4. "`user_ratings` and `watch_state` gain an owner. `show_episodes` splits", with "`rated_titles` stays
shared".**
- Reader infers: nothing else stored is personal. **Supported.** The migrations leave 12 tables:
  - 2 gain an owner: `user_ratings`, `watch_state`
  - 1 splits: `show_episodes`
  - 1 is named as shared: `rated_titles`
  - 8 are not mentioned: `titles`, `title_services`, `title_genres`, `title_cast`, `title_embeddings`,
    `sync_runs`, `motn_catalog_cache`, `app_meta`. 2 + 1 + 1 + 8 = 12.
  - None of the 8 holds a person's opinions or plays today.
- One leftover: "the person's ratings go too" on removal is true, but the titles they imported stay in
  `rated_titles`. Harmless, and worth a sentence.

**5. Personal functions take the person's id as a required argument, "so leaving it out does not compile".**
- Reader infers: the compiler prevents mixing people's data. **Unsupported.**
- It checks the argument, not the SQL. This project uses runtime queries only, by its own rule.
- The For you cache key alone has 7 personal subqueries in one string (`RESULT_KEY_SQL`): 3 on ratings, 3 on
  watch state, 1 on episodes. Miss one and it compiles.
- `replace_plex` and `replace_anilist_ratings` clear rows for everyone today. One missed owner there wipes
  the other person's plays or ratings. Only the two-account tests catch this, so they must include a sync.

**6. The user said Plex sign-in "does make some sense" and "has not yet chosen between the three".**
- Reader infers: the user leans towards 3. **Unsupported**: the remark fits 2 as well as 3. The spec is open
  about the missing choice, but should ask for it separately from approval.

Pairs 1 and 2 are flagged. Neither displaces an objection: both have small fixes, and the objections change
what gets built.

---

## Smaller points

- **Cookies are switched off in this build.** `Cargo.toml` disables actix-web's `cookies` feature, citing
  RUSTSEC-2026-0594 in `cookie` 0.16, and CI runs `cargo audit`. The spec relies on a cookie and leaves
  libraries to the builder, who may turn the feature back on and fail that check. Reading and writing one
  header by hand avoids it.
- **`Secure` "when the request came over HTTPS".** Behind a proxy that handles HTTPS, cue sees plain HTTP. It
  needs a trusted forwarded header or a setting, or the flag is never set in the setup the README advises.
- **Password over plain HTTP.** The user's word was "more secure". Say on the page, not only in the README,
  when the connection is not encrypted. Where they will use the phone from is still not recorded: "as
  normal" could mean at home or away.
- **The phone.** It is one of the two devices the user named, and the layout is a non-goal. Fair to split,
  but tell them plainly that signing in will fit the phone and the rest of cue will not yet.
- **Slowed guesses are per name.** Anyone who can reach the page can keep a name slowed, delaying its owner
  on a new device by up to a minute each time.
- **Different Plex libraries.** The catalogue is read with the server's token. A profile limited to some
  libraries will still see, and be recommended, titles it cannot play.

---

## What was checked

| Claim | How | Result |
|---|---|---|
| No owner on personal data today | Migrations and every use of the three tables in `src` | Holds |
| A wrongly stored film stays Watched | Read `parse_plays`, `replace_plex` and `plex_mark` | Holds by reading. Not run |
| A choice made in cue can correct it | `Evidence::resolve`: the newest mark wins | Holds, one title at a time |
| A full seed costs about 340 requests | Comment in `src/sync/motn.rs` and `deferred-followups.md` | As recorded. Not measured again |
| Managed profiles cannot sign in alone | Search summary of Plex support and forum pages | Likely. The support page refused my request |
| Plex tokens that last 7 days | Search summary of Plex's own announcement | Likely. The page refused my request |
| A server answers as admin when a token expires | Read a summary of the forum thread | Users' reports, disputed in the thread |

**Not checked:** which kind of profile the second person has, what another profile's token returns, how the user
reaches cue from the phone, whether anyone else hosts it, and `.env.example`, which I was not allowed to
read.
