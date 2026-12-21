-- Accounts. Account 1 owns everything stored before there were any; it has no name or
-- password until somebody claims it. AUTOINCREMENT, so the id of a removed person is
-- never given to the next one.
CREATE TABLE users (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    name           TEXT,
    name_key       TEXT UNIQUE,
    password_hash  TEXT,
    is_admin       INTEGER NOT NULL,
    must_change    INTEGER NOT NULL
);
INSERT INTO users (id, is_admin, must_change) VALUES (1, 1, 0);

-- The token itself is only in the browser's cookie. `last_used` is unix seconds.
CREATE TABLE sessions (
    token_hash  TEXT PRIMARY KEY,
    user_id     INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    last_used   INTEGER NOT NULL
);
CREATE INDEX idx_sessions_user ON sessions(user_id);

-- No `user_id` has a default: a write that forgets the owner must fail.
CREATE TABLE user_ratings_new (
    user_id   INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    imdb_id   TEXT NOT NULL,
    rating    INTEGER NOT NULL CHECK (rating BETWEEN 1 AND 10),
    rated_at  TEXT NOT NULL DEFAULT (datetime('now')),
    source    TEXT NOT NULL DEFAULT 'user',
    PRIMARY KEY (user_id, imdb_id)
);
INSERT INTO user_ratings_new (user_id, imdb_id, rating, rated_at, source)
    SELECT 1, imdb_id, rating, rated_at, source FROM user_ratings;
DROP TABLE user_ratings;
ALTER TABLE user_ratings_new RENAME TO user_ratings;

CREATE TABLE watch_state_new (
    user_id  INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    imdb_id  TEXT NOT NULL,
    source   TEXT NOT NULL CHECK (source IN ('manual','plex','anilist')),
    status   TEXT NOT NULL CHECK (status IN ('unseen','in_progress','watched','dropped')),
    at       INTEGER NOT NULL,
    PRIMARY KEY (user_id, imdb_id, source)
);
INSERT INTO watch_state_new (user_id, imdb_id, source, status, at)
    SELECT 1, imdb_id, source, status, at FROM watch_state;
DROP TABLE watch_state;
ALTER TABLE watch_state_new RENAME TO watch_state;

-- What the last sync saw of a person's shows on Plex. An arrival is noticed by comparing
-- their own plays between syncs, so it is theirs; a streaming arrival is everybody's.
CREATE TABLE plex_shows (
    user_id     INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    imdb_id     TEXT NOT NULL,
    arrived_at  INTEGER,
    episodes    INTEGER NOT NULL,
    played      INTEGER NOT NULL,
    PRIMARY KEY (user_id, imdb_id)
);
INSERT INTO plex_shows (user_id, imdb_id, arrived_at, episodes, played)
    SELECT 1, imdb_id, plex_at, plex_episodes, plex_played
    FROM show_episodes WHERE plex_episodes IS NOT NULL;

CREATE TABLE show_episodes_new (
    imdb_id       TEXT PRIMARY KEY,
    streaming_at  INTEGER NOT NULL
);
INSERT INTO show_episodes_new (imdb_id, streaming_at)
    SELECT imdb_id, streaming_at FROM show_episodes WHERE streaming_at IS NOT NULL;
DROP TABLE show_episodes;
ALTER TABLE show_episodes_new RENAME TO show_episodes;
