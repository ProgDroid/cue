-- What each source last said about a title; the status shown is worked out when read
-- (db::watch_state). Times are unix seconds. 'dropped' only comes from AniList.
CREATE TABLE watch_state (
    imdb_id  TEXT NOT NULL,
    source   TEXT NOT NULL CHECK (source IN ('manual','plex','anilist')),
    status   TEXT NOT NULL CHECK (status IN ('unseen','in_progress','watched','dropped')),
    at       INTEGER NOT NULL,
    PRIMARY KEY (imdb_id, source)
);

-- The latest episode arrival per show, by where it was noticed, and the episode counts
-- Plex gave at the last sync.
CREATE TABLE show_episodes (
    imdb_id        TEXT PRIMARY KEY,
    streaming_at   INTEGER,
    plex_at        INTEGER,
    plex_episodes  INTEGER,
    plex_played    INTEGER
);

-- Only the ticks made in cue carry over. An old plex row means "at least one episode
-- played", which is not Watched any more; the next sync rebuilds those from Plex.
INSERT INTO watch_state (imdb_id, source, status, at)
SELECT imdb_id, 'manual', 'watched',
       COALESCE(MAX(CAST(strftime('%s', watched_at) AS INTEGER)), 0)
FROM watch_history WHERE source = 'manual' GROUP BY imdb_id;

DROP TABLE watch_history;
