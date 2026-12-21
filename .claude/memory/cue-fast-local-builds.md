---
name: cue-fast-local-builds
description: "Local cargo builds of cue take 6+ minutes by default; a target dir on the C: SSD without debug symbols takes about 40 seconds. Read before running cargo test or clippy in cue."
metadata:
  node_type: memory
  type: reference
  modified: 2026-12-21T13:00:22.600Z
---

Measured 2026-12-21: `cargo test --lib` in the repo's own `target/` took 6m38s for cue alone. With
`CARGO_TARGET_DIR=<session scratchpad on C:>/fast` and `CARGO_PROFILE_DEV_DEBUG=0` it took 36 s
from nothing and 6 s after a small edit. Same tests, and nothing in the repo changes.

**How to apply:** set both variables for every local `cargo test` and `cargo clippy`, with a second
folder for clippy so the two run side by side. Backtraces lose line numbers; panics keep theirs.
For the frontend, `npx vitest run --maxWorkers=8` takes 16 s against 60-90 s with the default number of
workers. The scratch folders come to 1-1.5 GB each and C: is nearly full: delete them when done.

With builds this fast, breaking a query on purpose in a scratch copy to see a test fail is cheap
(about 8 s each), and it found six places in the accounts work where no test would have noticed a leak. See [[cue-ship-check-measure]].

**Every local test run leaves about 275 folders (some 100 MB) in the Windows Temp folder** (`.tmp` plus six characters, holding `test.db` or `t.db`): the database pool still holds the file when the temporary folder is dropped. They had reached 14 GB on 2026-12-21. Until the bead "tests leave their temporary databases behind" is done, delete them after a session with many runs.
