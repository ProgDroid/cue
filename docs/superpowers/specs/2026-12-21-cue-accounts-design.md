# cue accounts: design

Date: 2026-12-21. Bead: `cue-eel.4`. Replaces decision D7 (no auth). Status: stage 1 approved
2026-12-21; the later stages get their own approval. Reviewed: `../reviews/2026-12-21-cue-accounts-design-redteam.md`.

## Why

Anyone who can reach cue can use it, change the ratings and spend the AI credit. The user wants to
use it from a phone and a desktop, and to give a second person in the household their own login with
nothing shared. They also expect other people who host cue to want several users (a guess, not known).

## Goals

- Nothing but the sign-in page works without signing in.
- Each person has their own ratings, statuses, New episodes badges, For you, IMDb import, AniList
  list and Plex plays.
- Everything stored today becomes the first account's. Nothing is lost or re-entered.
- Any number of accounts.

## Not goals

- A phone layout. The sign-in page fits a phone; the rest is its own piece of work.
- Sharing between accounts. Watching together on one person's Plex profile counts for that person
  only (the user's call, 2026-12-21); the other marks the title by hand.
- HTTPS. That stays with a reverse proxy or VPN, and the README says so.
- Password reset by email, open sign-up, two-factor codes, a spending limit per person on Ask.

It would be a failure if one person ever saw another's data, or if the update locked the user out
or changed what their account shows.

## Approaches

1. **cue passwords, Plex connected separately.** Works for everyone; one more password each.
2. **Plex sign-in only.** No passwords, but it shuts out a profile that lives under someone else's
   Plex account, and hosts without Plex, and it stops when Plex's sign-in does.
3. **Both.** A cue password for everyone, and a Plex button for those with a full Plex account.

**Chosen: 3, in stages, with the Plex button last.** The user wants the button for other people who host
cue, even if the second person here cannot use it: a profile inside another person's account cannot
sign in by itself. The user is not sure which kind that profile is; the Plex check lists it.

A reverse proxy that passes on a signed-in name was dropped: every host would need one, and the name
could be faked wherever cue can be reached directly.

**Managing people, in Settings or by command.** A command in the container (`add`, `list`, `reset`,
`remove`) would do away with the admin role, the people list, the forced password change and the open
"Create your account" page. **Chosen: Settings**, shown only to admins, because the command needs a
terminal on the server every time.

## Before stage 1: the Plex check

One small read-only script, run by the user, reads the same Plex library as each person and compares
the plays. It also tries a wrong token, which must be refused and not answered as the server's owner.
It takes no cue code, and settles whether stage 2 is possible before the database changes for good.

**Result, 2026-12-21: it works.** Switching to a profile inside the owner's account gave a token whose
account id matched, and the server answered with that profile's own plays, clearly different from the
owner's; the user confirmed they looked right. A wrong token and no token were both refused (401).
The other profiles have no PIN and no sign-in of their own, so the Plex button cannot serve them. Neither
belongs to the second person, who has no profile yet (corrected 2026-12-21). The button can serve the account owner and other hosts. Not tested: an expired token, a profile with
a PIN, a full Plex account.

## Stage 1: accounts

### What people see

- **First visit after the update:** a "Create your account" page with name and password. That
  account is the admin and owns all the data already there.
- **Sign in:** name and password. A wrong pair says only "Wrong name or password".
- **Signed out:** any address in cue shows the sign-in page, then returns to that address.
- **Header:** the avatar shows the signed-in person's initial, not a fixed "FF".
- **Settings, everyone:** change password, sign out, sign out everywhere, IMDb import.
- **Settings, admin only:** Sync now; the list of people, with add (name and a first password),
  reset password, make or unmake admin, and remove. Removing asks for confirmation, says that the
  person's ratings go too, and is refused for the last admin and, until stage 2, for the first
  account, which receives the server's Plex and AniList data.

### Rules

- Names are unique ignoring case. Passwords have at least 10 characters and no other rule. They
  are stored as Argon2id hashes.
- A person signing in with a password someone else set must choose a new one before anything else.
- A session is a random token in an `HttpOnly`, `SameSite=Lax` cookie, `Secure` when the request
  came over HTTPS, directly or as a reverse proxy reports it. The database keeps
  only its hash, so a copied database cannot be used to sign in. (It does hold the
  password hashes, so treat a copy as private.) It lasts 90 days from the last visit and survives restarts and updates.
- Changing or resetting a password ends that person's other sessions. Removing a person ends all
  of theirs.
- The sign-in page says so when the connection is not encrypted.
- After 5 wrong passwords for one name, each further try for it must wait, doubling up to a
  minute. The count is kept in memory. People already signed in stay signed in and can still change
  their password. Someone who keeps guessing at a name can keep its owner from signing in on a new
  device.
- The admin parts of Settings are not shown to anyone else, and the server refuses those requests from
  them too.
- Every `/api` route needs a session except the health check, sign-in, and first-account creation,
  which is refused once the first account exists. New routes are protected by default: the open
  ones are the listed exception. Starting a sync and managing people need an admin.
- Until the first account is made, whoever opens cue first can make it and would own the data.
  The release notes tell the host to do it straight after updating, and the reset command below takes
  the account back.
- A command run inside the container resets any account's name and password. It is the way back in
  for a forgotten admin password or a wrongly claimed first account.

### Data

- New: `users` (name, password hash, admin, must-change flag) and `sessions` (token hash, user,
  last used).
- `user_ratings` and `watch_state` gain an owner. `show_episodes` splits: the streaming arrival
  stays shared, while the Plex arrival and the two Plex counts gain an owner, because they compare
  one person's plays between syncs.
- `rated_titles` stays shared. It describes titles and holds vectors, not opinions. For you must
  join it only through the person's own ratings.
- Account 1 exists from the migration on, without a name or password, and owns all existing rows.
  Creating the first account claims it. A nightly sync before then keeps working.
- The migration cannot be undone by going back to the old image: copy the database first.

### Parts that change

- Every read or write of personal data takes the person's id as a required argument, so leaving it
  out does not compile. That is the catalogue, title detail, ratings, statuses, import, For you and the
  AniList and Plex writes. The compiler cannot see the SQL, so the two-account tests must cover each
  query, the For you cache key and both replace-all writes of a sync.
- For you keeps one shared set of vectors and one cached ranking per person. After a sync it warms
  every account in turn.
- In this stage the Plex token and AniList name in the server's settings feed account 1 only.
- Signing in or out reloads the page, so nothing of the previous person stays in memory. Artwork
  may stay in the browser's cache, marked private; it is the same for everyone.

## Later stages (direction only)

Each gets its own short design and approval.

**Stage 2: each person's own Plex and AniList.** Now designed in `2026-12-21-cue-own-plex-anilist-design.md`,
which replaces the points below: no Plex token is stored, and separate Plex accounts moved to stage 3.
- AniList: a name in each person's Settings. The one in the server's settings moves to account 1 once.
- Plex: each person connects their own; for a profile inside the admin's Plex account, the admin picks
  it. The server's token still reads the library, and keeps feeding account 1 until account 1 connects
  its own.
- **A read as the wrong person must never be stored.** `replace_plex` keeps Watched rows that a new
  read does not mention, so one night of someone else's films would stay for good. Store the Plex
  account id when connecting, and check whose token it is before every read; a mismatch or no answer
  is a failure.
- Disconnecting or switching Plex or AniList removes what that source said for that person, after a
  confirmation. Ratings and statuses set in cue stay.
- To settle then: profiles with a PIN, renewing tokens, how a person learns that theirs stopped
  working, and token storage. A stored token makes every database copy a secret.

**Stage 3: a "Sign in with Plex" button**, for anyone with a full Plex account who connected it in
stage 2. It never creates an account, and the password keeps working.

## Tests that matter

- Two accounts with different ratings, statuses and plays: every personal endpoint returns only the
  caller's, and a write or a sync for one changes nothing for the other.
- Every registered route refuses a request without a session, except the listed ones.
- A database made by the current release, migrated: account 1 shows the same catalogue statuses,
  ratings, badges and For you order as before.
- Session expiry, sign out everywhere, password change, removal, last-admin rule, slowed guesses.

## Left to the builder

Table and route names, how the session check is wired in, the exact words on the pages (plain, in
cue's style), and the libraries for hashing and random tokens (current versions, checked first).
actix-web's `cookies` feature is switched off in `Cargo.toml` because of a security advisory: read and
write the one header by hand, or check that the advisory is fixed first.
