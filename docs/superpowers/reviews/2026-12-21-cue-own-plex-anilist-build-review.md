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

## Review of the whole branch: found and fixed

It found no way for one person's data to reach, change or remove another's.

| Finding | What happens now |
|---|---|
| README: copying the database into the folder of an earlier copy puts it inside, and going back would restore the older one. | The commands refuse a folder that exists. |
| README said marks in cue always win. The newest wins; only ratings always do. | Corrected. |
| A connect that failed promised another try at night, which only happens for what is connected. | "Try again later." |
| Choosing a lost profile again warned that data would be removed; nothing is. | No question then. The loss is shown at once, not after the next night. |
| A token that sees no library emptied the Plex catalogue (older than this branch). | That source fails, and its titles stay. |
| A night that failed while storing the catalogue was not shown to the main profile's person. | It is. |
| The first night's plays were dropped if plex.tv answered in the middle of it. | They are stored. |
| An out-of-date page replaced somebody's profile without asking. | It asks. |
| A refused switch was called an outage of plex.tv. | A message of its own: the token has to belong to the owner of the Plex Home. |
| People who are not admins were told to choose a profile. | They are told to ask an admin. |
| The password example reset account 2. | `<number>`. |

## Accepted, with the reason

- **After a lost profile, choosing somebody else's keeps the old plays too.** cue cannot tell whether it is
  the same person, and removing plays that cannot be read again would be worse. Disconnecting first removes
  them.

- **An open Plex server, a `PLEX_TOKEN` of somebody who is not the server's owner, and that token then
  revoked:** the server may answer the nightly read as its owner. All three at once is rare; see the
  parking lot.
- **A first look at an open server is trusted,** because it is what fed account 1 until now.

## Checked by running it

- **The real Plex, 2026-12-21, with the final code** in a throwaway database: three profiles listed, the main
  one recognised and read, another one switched to and read twice, by hand and as the nightly sync does.
  The counts were the same as a separate script had found that morning, and different from the main profile's.
- **A database of the release before (81f5115)**, with ratings, statuses and all sources: account 1 sees the
  same catalogue, details and For you, before and after a sync with plex.tv out of reach. A changed copy
  does differ. The old release refuses the database afterwards.
- **The pages** in Chromium at 1280 and 360 px, before the last wording fixes.
- Not tried: a real AniList list, a real refused switch, and the README's container commands.

## Checked by breaking it

About 150 filters, checks and conditions were broken on purpose, one at a time, server and page. Where no
test noticed, one was added. One is left: the guard against a second press repeats what the disabled
buttons already do.
