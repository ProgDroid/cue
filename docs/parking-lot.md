# Parking lot

Ideas that are out of scope for the current work. One bullet per idea: the idea, the date, where it
came from, and a pointer to a detail doc when there is one.

- **Add a login** (2026-12-18, end-of-session review; bead `cue-eel.4`). Anyone who can reach cue can
  use it and change ratings. Worth doing before it is ever reachable from outside the home network.
  Design D7 reserved the middleware slot; a token or a login page is still to be chosen.
- **Better AniList scores for shows with several parts** (2026-12-18, same review; bead `cue-eel.2`).
  When several AniList entries share one IMDb id, the public score is dropped because cue cannot tell
  which part to use. The user's own scores are averaged instead (JoJo: nine entries, 60 to 100, stored
  as 9), and he noted the parts differ a lot. The same work could feed each part to For you on its own;
  weigh them so a long show does not count many times over.
