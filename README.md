# cue

A self-hosted media-discovery app for one household: it ingests your library (Plex)
and what's on your streaming services (Movie-of-the-Night), then lets you browse
and ask for recommendations in natural language. Everybody has their own account,
with their own ratings, statuses and recommendations. **Backend:** Rust + Actix-web +
SQLx + SQLite. **Frontend:** Vue 3 + TypeScript + Pinia, served as static files
by the same container that runs the API.

> [!WARNING]
> cue asks for a name and password, but it does not encrypt the connection itself.
> **Over plain `http`, others on the same network could read your password.** To use
> it from another machine, put it behind a reverse proxy with HTTPS, or a VPN such as
> Tailscale. The proxy must send `X-Forwarded-Proto`, so that cue marks its cookie as
> HTTPS-only.

## Quickstart (Docker)

cue ships as a single container that serves the Vue build alongside the REST API.

1. Copy the env template and fill in your keys:
   ```sh
   cp .env.example .env
   # edit .env — at minimum set the keys you want (all are optional; see below)
   ```
2. Start it:
   ```sh
   docker compose up -d
   ```
   `docker-compose.yml` builds the image locally by default and publishes the app
   on `127.0.0.1:8080`. The SQLite database lives in the `cue-data` named volume.

3. Open it and **create your account straight away**. Until the first account exists,
   whoever opens cue first can make it, and that account is the admin.

To run the **published image** instead of building locally, edit
`docker-compose.yml`: comment out `build: .` and use
`image: ghcr.io/progdroid/cue:latest`.

The container has a `HEALTHCHECK` on `/api/health`, so `docker ps` shows health
and `restart: unless-stopped` recovers a wedged process.

## Accounts

- The first account is an admin. Admins add other people under **Settings**, with a
  first password that each person replaces when they sign in. Only admins see the list
  of people and **Sync now**.
- **Everybody can have their own Plex plays and AniList list.** They are read when you
  connect them and again with every sync.
  - *Plex:* an admin picks a profile of the server owner's Plex Home for each person,
    under **Settings > People**. The Plex library has to be shared with that profile.
    Profiles with a PIN and people outside the Plex Home cannot be connected yet. The
    profile that `PLEX_TOKEN` belongs to starts out connected to the first account.
  - *AniList:* everybody enters their own user name under **Settings**. There is no
    login, so the AniList profile must not be private.
  - Your own ratings always win over AniList's scores. For watched or not, the newest
    wins: your mark in cue, a play on Plex, or a change on AniList.
- If a source of yours fails, Settings says why, and cue keeps what it had. After three
  days your picture in the header gets a mark.
- A device stays signed in for 90 days after its last visit. Changing a password signs
  out the other devices.
- After five wrong passwords for one name, each further try has to wait, up to a minute.

**Forgotten the admin password, or did somebody else make the first account?** Run this
on the server:

```sh
docker compose exec cue cue reset-account              # lists the accounts and their numbers
docker compose exec cue cue reset-account <number> "Your name"  # a new password and admin rights for that one
```

### A new Plex token

cue keeps a hash of `PLEX_TOKEN` and notices when it changes. It then asks plex.tv whose
the new one is, and stores no plays from it until it knows. A new token of the same person
changes nothing else. If it is somebody else's, their plays go to whoever is connected to
that profile, and the others are read through the new token, which only works if it belongs
to the owner of the Plex Home.

If the Plex server lets devices on its network in without signing in (in Plex: Settings >
Network > "List of IP addresses and networks that are allowed without auth"), only the
profile of `PLEX_TOKEN` itself can be read, and no new token of another person is accepted:
such a server may answer for the wrong person. Settings says so.

### Updating

**Copy the database first.** An update can change it, and an older image refuses to open
it afterwards, so the copy is the only way back:

```sh
docker compose stop cue
B=cue-backup-2                                # a new name every time
test ! -e "$B" && docker compose cp cue:/data "./$B" && ls "$B"
```

This has to list `cue.db`. If it prints nothing, the folder already exists: choose another
name. Docker would put the new copy *inside* it, and going back would then restore the old
one. Treat copies as private: they hold everybody's data and password hashes. Then update:

```sh
docker compose pull && docker compose up -d   # the published image
# or, if you build it yourself: git pull && docker compose up -d --build
```

- **From a version without accounts:** open cue, refresh the page once if it looks like
  the old version, and create your account at once. It gets all the ratings and statuses
  already there.
- **To the version with everybody's own Plex and AniList:** leave `PLEX_TOKEN` as it is
  during the update, so that cue can learn whose it is; change it later if you want to.
  `ANILIST_USERNAME` moves to the first account at the first start and is ignored from
  then on.

To go back, put the copy in place of the new database, then start the earlier version:
its image has a tag of its own, `sha-` and the short commit id.

```sh
docker compose stop cue
B=cue-backup-2                                # the copy made before the update
docker compose run --rm --user root -v "$PWD/$B":/backup cue \
  sh -c 'test -f /backup/cue.db && rm -f /data/cue.db* && cp /backup/cue.db* /data/ && chown -R cue:cue /data'
```

## Configuration

All configuration is via environment variables. For Docker, put them in `.env`
(loaded via `env_file`); for local runs they're read from the environment / `.env`.

### Secrets & runtime config (used by both Docker and local runs)

| Variable | Required | Default | Purpose |
|---|---|---|---|
| `ANTHROPIC_API_KEY` | optional | — | Enables the natural-language **Ask** ranking (Claude). Unset → Ask returns 503. |
| `OPENAI_API_KEY` | optional | — | Enables embeddings (retrieval for Ask + "similar"). Unset → Ask/similar disabled; `refine` still works. |
| `MOTN_API_KEY` | optional | — | Movie-of-the-Night (Streaming Availability) sync. Unset → that source is skipped. |
| `PLEX_URL` | optional | — | Base URL of your Plex server (e.g. `http://10.0.0.5:32400`). |
| `PLEX_TOKEN` | optional | — | Plex auth token of the server's owner. `PLEX_URL` + `PLEX_TOKEN` together enable the Plex source, and let an admin connect people to their Plex Home profiles. See [A new Plex token](#a-new-plex-token). |
| `PLEX_WEB_URL` | optional | `PLEX_URL` | Browser-facing Plex base URL for the **"Watch on Plex"** detail links. Set only when the browser can't reach `PLEX_URL` directly (e.g. `PLEX_URL` is a Docker-internal host); otherwise it defaults to `PLEX_URL`. |
| `REGION` | optional | `gb` | ISO-3166 alpha-2 country for Movie-of-the-Night (e.g. `gb`, `us`). |
| `SYNC_CRON` | optional | `0 0 3 * * *` | **6-field** cron (`sec min hour dom mon dow`) for the scheduled sync. Validated at startup. |
| `ANILIST_USERNAME` | no longer used | — | Everybody enters their own AniList name in Settings. A name found here is given to the first account once and then ignored; you can remove it. |
| `ASK_MODEL` | optional | `claude-sonnet-5` | Claude model to use for ranking. |

All keys are **server-side only** and are never serialized to the client. Missing
keys degrade gracefully (the relevant feature is disabled with a log line) rather
than crashing. A malformed `SYNC_CRON` or `BIND_ADDR` fails fast at startup with
an error naming the offending value.

### Local-run only (ignored under Docker)

`docker-compose.yml` pins these via `environment:` (which overrides `env_file`),
so editing them in `.env` has no effect in a container. The published image bakes
in production values.

| Variable | Default (local) | Notes |
|---|---|---|
| `BIND_ADDR` | `127.0.0.1:8080` | Must be `host:port`. In Docker this is `0.0.0.0:8080` (compose handles it) — a `127.0.0.1` bind is unreachable through Docker's port mapping. |
| `DATABASE_URL` | `sqlite:./data/cue.db` | SQLite URL. Docker uses `sqlite:/data/cue.db` (the `cue-data` volume). |
| `STATIC_DIR` | `frontend/dist` | Directory of the built Vue SPA. |
| `RUST_LOG` | `info,sqlx=warn` | `tracing` env-filter. |

> [!NOTE]
> The container runs as a non-root user (`cue`, uid 10001) that owns `/data`. A
> **fresh** named volume inherits that ownership automatically. If you are
> upgrading from an older image that ran as root, an existing root-owned volume
> may need a one-off `docker run --rm -v cue-data:/data busybox chown -R 10001 /data`.

## Local development

Backend (Rust):
```sh
cp .env.example .env       # optional: fill in keys
cargo run                  # serves the API on BIND_ADDR (default 127.0.0.1:8080)
cargo test                 # full suite
cargo clippy --all-targets -- -D warnings
```

Frontend (Vue), in `frontend/`:
```sh
npm install
npm run dev                # Vite dev server with API proxy
npm test                   # vitest
npm run build              # type-check + production build into frontend/dist
```

## How it works (brief)

- The catalogue is assembled by syncing from configured sources (Plex for owned
  media; Movie-of-the-Night for what's on your streaming services in `REGION`)
  into SQLite. Sync runs on a schedule (`SYNC_CRON`) and once on first startup.
- **Ask** embeds your query (OpenAI), retrieves the closest catalogue titles by
  cosine similarity, and has Claude rank *only those* — it can never recommend a
  title you don't have.
- See `docs/superpowers/specs/` for the full design (decisions D1–D9) and
  `CLAUDE.md` for backend conventions.

## License

Personal project; no license granted for redistribution.
