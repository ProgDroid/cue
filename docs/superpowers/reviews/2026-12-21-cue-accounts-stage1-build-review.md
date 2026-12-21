# Accounts, stage 1: reviews of the build

Date: 2026-12-21. Branch `accounts`, from 6d9bc1e. Two independent reviews, one after Task 5 (server)
and one of the whole branch, plus an automated security check of each commit. No way to read another
person's data was found. Every finding below was reproduced before it was fixed, and every code fix
has a test that failed first.

## Found and fixed

| Finding | Fixed in |
|---|---|
| A tab left open by one person acted for the next one to sign in, because tabs share the cookie. Each call now says whose page is asking, and the server refuses a mismatch; a tab also checks when it is shown again. | final fixes |
| A cookie that is not ASCII, from another app on the same host, made signing in impossible. | 07fa0fc |
| A password change under way undid a reset that landed meanwhile. | 07fa0fc |
| Made-up names pushed a name being guessed at out of the throttle; the first fix still allowed it, so accounts are now counted apart. | 07fa0fc, bfe0084 |
| The first visit of a day failed if the database was busy writing. | 07fa0fc |
| One person's import reworded a title another person's For you learns from. | 07fa0fc |
| After an update a browser could keep showing the old app. | final fixes |
| "Choose a new password" had no way out. | final fixes |
| README: update steps for a local build, and how to restore the copy. | final fixes |

Breaking about 70 owner filters and checks on purpose, one at a time, also found six places where the
tests would not have noticed a leak. The code was right in all six; the tests now cover them.

## Checked by running it

- A database made by the release before (33a5652), with ratings, statuses and all three kinds of
  episode rows, shows account 1 the same catalogue, details and For you after the upgrade. Two
  controls, reversed ratings and one changed date, do differ. The old release refuses the database
  afterwards.
- The whole flow in Chromium at 1280 and 360 px, and `reset-account` beside a running server.

## Accepted, with the reason

- **Whoever sends thousands of sign-ins could learn that a name exists**, because only made-up names
  can be pushed out of the throttle. Guesses at that name stay at one a minute.
- **A burst of sign-ins delays everybody's sign-in**, about 10 s in the reviewer's test, since only two
  passwords are checked at a time. People already signed in are not affected.
- **The first visit of a day can wait up to 15 s** if a sync is writing at that moment. How long syncs
  hold the database was not measured.
- **Somebody who loses admin rights sees the admin cards until they reload.** The server refuses the
  actions.
- Everybody signed in can read the sync status.

## Not checked

- The README's container commands: Docker was not running.
- The upgrade on a copy of the user's real database.
