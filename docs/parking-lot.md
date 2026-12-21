# Parking lot

Ideas that are out of scope for the current work. One bullet per idea: the idea, the date, where it
came from, and a pointer to a detail doc when there is one.

- **Connecting a separate Plex account** (2026-12-21, moved out of accounts stage 2; bead `cue-eel.21`).
  Stage 2 connects only profiles inside the server owner's Plex Home. People with a Plex account of their
  own come with the "Sign in with Plex" button, because both need Plex's sign-in page and a stored key.
- **Plex profiles with a PIN** (2026-12-21, accounts stage 2; bead `cue-eel.23`). Shown in the list but not
  selectable until it is decided whether cue may keep the PIN.
- **More than one Plex profile for one person** (2026-12-21, accounts stage 2; no bead). The second person here
  has two, but one has never played anything, so one each is enough for now.
- **A phone layout** (2026-12-21, from the accounts design; bead `cue-eel.19`). The user will use cue from a phone
  too, but the frontend was designed for a desktop only. The new sign-in page will fit a phone; the grid,
  title view, filters and Settings do not yet have a layout for one.
- **An open Plex server and a token that is not the owner's** (2026-12-21, server review of accounts stage 2;
  no bead). If the server answers anybody on its network, `PLEX_TOKEN` belongs to somebody who is not the
  server's owner, and that token is then revoked, the server may answer the nightly library read as its
  owner, and those plays would go to the person `PLEX_TOKEN` belonged to. All three at once is rare, and
  checking for it every night would stop a main profile that has always worked on an open server. If it
  matters: ask the server whose token it was given.
- **Better AniList scores for shows with several parts** (2026-12-18, same review; bead `cue-eel.2`).
  When several AniList entries share one IMDb id, the public score is dropped because cue cannot tell
  which part to use. The user's own scores are averaged instead (JoJo: nine entries, 60 to 100, stored
  as 9), and he noted the parts differ a lot. The same work could feed each part to For you on its own;
  weigh them so a long show does not count many times over.
