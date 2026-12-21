# Accounts, stage 2: each person's own Plex and AniList

Date: 2026-12-21. Bead: `cue-eel.20`. Status: approved by the user 2026-12-21, with separate Plex
accounts moved to stage 3. Continues `2026-12-21-cue-accounts-design.md`, whose rules still hold.
Reviewed: `../reviews/2026-12-21-cue-own-plex-anilist-design-redteam.md`. The review proposed building
Plex only and waiting with the rest; the user chose the full build. Its other findings are in here.

## Why

The Plex token and AniList name in the server's settings feed the first account only. Everybody else
has to mark by hand what they watch, on Plex too. Other people who host cue will want the same.

What it does not change: For you learns from ratings, so plays only take titles out of it, and what is
watched on Disney+ or Crunchyroll is still marked by hand. The second person here has no Plex profile yet
(corrected 2026-12-21: this said that one of the two other profiles was theirs), so for them the gain starts
with what they watch once they have one.

## Goals

- Each person's Plex plays and AniList list feed their own account, as they do for account 1 today.
- **A read as the wrong person is never stored.** A Watched mark outlives the reads that follow, so
  one wrong night would stay for good. This holds for the server's own token too.
- Nobody's failure stops anybody else's sync, and it is visible in Settings, not only in the log.
- The first account behaves as before, and can now be removed.

## Not goals

- A Plex account of one's own, outside the server owner's Plex Home. That moved to stage 3
  (`cue-eel.21`): it needs the same Plex sign-in page and a stored key per person, and nobody here
  can test it.
- Profiles with a PIN (`cue-eel.23`), and several profiles for one person.
- A private AniList list, which needs a login at AniList.

## Approaches

1. **Switch to each profile with the server's own token, every time (chosen).** A check on 2026-12-21
   did this with cue's `PLEX_TOKEN` for two profiles, once, and got a token of the right person each time.
   cue stores only which profile belongs to whom, so it adds no Plex key to the database. Everybody's
   plays then depend on `PLEX_TOKEN` and on plex.tv answering. A python-plexapi maintainer calls it the
   supported way; Plex does not document it.
2. **Store a key per person.** Also covers separate Plex accounts, but a copy of the database then
   opens somebody's Plex, and somebody has to sign in at Plex to make each key.
3. **One call that lists everybody's server key** (`shared_servers`). Plex stopped returning those keys in
   March 2026, put them back, and says it still means to remove them.
4. **The server's own play history.** A list of plays, not a state: films stopped half-way appear in it,
   and another tool's authors found titles marked by hand missing from it.

## What people see

- **Settings > People (admins), on every row, your own included:** "Plex: not connected" with a Connect
  button, or the profile's name and when it was last read, with Change, Read again and Disconnect.
  Connect asks Plex for the profiles and offers them in a list. One that somebody else has, or
  with a PIN (except the main one, which needs no switch), is shown but cannot be picked, with the reason. If a person's last read failed, the row says so,
  for AniList as well; it does not show the AniList name.
- **Settings > Your account (everyone):** an AniList name with Save and Disconnect, and a line for Plex and
  for AniList: connected as what, last read when, or what went wrong and what to do. Anybody can
  disconnect their own Plex; connecting needs an admin.
- **Connecting reads the data straight away** and says what came in ("1 film and 2 shows played", "120 titles,
  80 scores"), or why nothing was changed. If a profile has played nothing, it asks whether it is the
  right one. It gives up after 45 seconds.
- Changing or disconnecting asks first: "This removes what Plex added for Ana. Ratings and statuses
  set in cue stay. Films no longer on Plex cannot be read again."
- When a person's source has failed for three days, their avatar in the header gets a mark.
- Without `PLEX_URL` and `PLEX_TOKEN`, Connect is not offered. An existing connection can still be removed.

## Rules

- **One profile per person, one person per profile.** Two accounts may name the same AniList list.
- **The main profile** is the one `PLEX_TOKEN` belongs to. Its plays come with the nightly library read, so
  it needs no switch. Account 1 starts with it.
- **cue remembers whose token `PLEX_TOKEN` is,** by a hash it stores at the first start. While the token is
  unchanged, the main profile is read even when plex.tv is down. A new token is asked about first: until
  plex.tv says whose it is, its plays are stored for nobody, and if it is somebody else's, they go to the
  person connected to that profile, if any. The library itself always syncs. After the update, until
  plex.tv first answers, account 1 is fed as before, and nobody can be connected or read again by hand.
  If the token is replaced in that very window, account 1 keeps its data and has to choose its profile again.
- **A new token of another person, and a new person for the main profile, are refused while the server is
  open** (answers a made-up token). A first look at an open server is accepted: it is what fed account 1
  until now.
- **A refused `PLEX_TOKEN` is named as such** to everybody it feeds, account 1 included. It does not heal by
  itself: the host has to set a new one.
- **Before every read of another profile,** in this order; any failure stores nothing:
  1. The Plex server must refuse a made-up token. One that answers anybody on the local network could
     answer as its owner, and cue could not tell.
  2. Switch to the profile, and ask plex.tv whose token came back. It must be the stored id.
  3. Get that person's key for this server. None means the library is not shared with them.
  4. Read the film and show libraries. None at all, or one missing that the last read saw, is a failure.
- **AniList says whose list it returned.** cue remembers that id at the first read, and a list by the same
  name from somebody else is a failure.
- **A failed read keeps all of the last good data** and is tried again the next night. That includes an empty
  AniList list, or one without scores, for somebody who had some.
- **A read started by hand accepts what is there:** "Read again" for Plex, which needs an admin, and Save for
  AniList. That is the way out when a library was removed or a list emptied on purpose; until then those
  fail every night.
- **What a read brings, its error included, is stored only if the connection is still the same** in that very
  transaction, and nobody has read it since. A slow read cannot bring back what a disconnect removed. So connecting can run beside
  the nightly sync. A read started by hand is stored only if the person is still connected to what they were
  when it began; otherwise it says that something changed.
- **A read that cannot be stored is a failure like any other,** and shown.
- **Changing** reads the new source first. Only if that works are the old rows replaced, all at once.
- **Disconnecting Plex** removes that person's Plex marks and episode counts; **disconnecting AniList**
  removes the statuses and scores from the list. Nothing set in cue or imported from IMDb is touched.
- `ANILIST_USERNAME` moves to account 1 once, at the first start that finds both. After that the setting is
  ignored, and the log and the README say so.
- With account 1 gone, the main profile is free for anybody.
- Tokens and AniList names are never logged. A person's token is kept in memory for one read only. cue does not
  end it at Plex: what that would do to the person's devices is not known.
- cue identifies itself to plex.tv with one fixed client id per server.

## Data

One new table: a person, a source (`plex` or `anilist`), which account there, the name to show, the
libraries last seen, when it was last read, and what went wrong last. Beside it, whose token `PLEX_TOKEN` is
and a hash to notice a new one. Account 1 starts connected to the main profile. The update cannot be undone by
going back to the old image: copy the database first, and treat the copy as private.

## Tests that matter

- A fake Plex: the right profile's plays reach the right person; a token of somebody else, a server
  that accepts anything, no key, no libraries, one library fewer, and an error at each step all store nothing.
- `PLEX_TOKEN` replaced by somebody else's: no row of account 1 changes.
- Two people, one failing: the other's data is stored, and only the failing one shows a problem.
- Connect, change and disconnect for one person changes no row of another's.
- A disconnect during a read wins, for the data and for the error.
- A database from the current release, migrated: account 1 shows the same, and the next sync feeds it
  from the same places.

## Not known

- What switching every night looks like to the person at Plex (a new-device message, an entry in their list of
  devices), and how often plex.tv allows it.
- How long plex.tv keeps offering the switch, and long-lived tokens at all. Plex now lists those as legacy
  and gives no end date. If either stops, the reads fail and say so.

## Left to the builder

Table, route and type names, the exact words on the page, and how the fake Plex is built.
