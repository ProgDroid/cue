-- Which Plex profile and AniList list feed each person.
--
-- For Plex, `account` is the person's id at plex.tv. '' means "whoever the server's own
-- token belongs to", until plex.tv has said who that is. For AniList, it is the user name,
-- and `checked_id` the id AniList gave its owner. `libraries` is what the last Plex read
-- saw. `error` is a code, never text from outside. Times are unix seconds.
CREATE TABLE connections (
    user_id        INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    source         TEXT NOT NULL CHECK (source IN ('plex','anilist')),
    account        TEXT NOT NULL,
    label          TEXT NOT NULL,
    checked_id     INTEGER,
    libraries      TEXT,
    read_at        INTEGER,
    error          TEXT,
    failing_since  INTEGER,
    PRIMARY KEY (user_id, source)
);

-- One person per Plex profile. Two may follow the same AniList list.
CREATE UNIQUE INDEX idx_connections_plex ON connections(account) WHERE source = 'plex';

-- The server's Plex token has fed account 1 so far.
INSERT INTO connections (user_id, source, account, label) VALUES (1, 'plex', '', '');
