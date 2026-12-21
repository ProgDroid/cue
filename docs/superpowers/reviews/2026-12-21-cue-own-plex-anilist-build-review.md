# Accounts, stage 2: reviews of the build

Date: 2026-12-21. Branch `own-plex-anilist`, from 81f5115. An independent review of the server part
(81f5115..064a410) after the nightly sync was in place, and one of the whole branch at the end.

## Server review: found and fixed

| Finding | What cue does now |
|---|---|
| A slow "Connect" or "Read again" undid a disconnect, or a newer choice, made meanwhile. | It is stored only if the person is still connected to what they were when it began; otherwise it says so and shows how it is now. |
| Until plex.tv had answered once, a replaced `PLEX_TOKEN` went unnoticed, and somebody else's plays reached account 1. | The hash is stored at the first start, before plex.tv is asked. If the token is replaced in that window, account 1 keeps its data and chooses its profile again. |
| The check that the Plex server refuses a made-up token did not cover the main profile. | A new token of another person, and a new person for the main profile, need it too. |
| A new token was marked as "in doubt" by a write, so a database error left it trusted. | Nothing has to be written: a token whose hash is not the known one is not trusted. |
| A read that could not be stored was only in the log. | Settings shows it. |
| A failure to note a failure stopped the whole sync. | It is logged. |
| The nightly library read accepted "no libraries at all" as a complete answer. | That is a failure; the old data stays. |

Each fix has a test that notices when the fix is taken out again.

## Accepted, with the reason

- **An open Plex server, a `PLEX_TOKEN` of somebody who is not the server's owner, and that token then
  revoked:** the server may answer the nightly read as its owner. All three at once is rare; see the
  parking lot.
- **A first look at an open server is trusted,** because it is what fed account 1 until now.

## Checked by breaking it

About 150 filters, checks and conditions were broken on purpose, one at a time, server and page. Where no
test noticed, one was added. One is left: the guard against a second press repeats what the disabled
buttons already do.
