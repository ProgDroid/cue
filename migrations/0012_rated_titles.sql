-- What an IMDb ratings export says about each rated title, so For you can learn
-- from ratings of titles that are not in the catalogue. `vector` is last, and the
-- index covers counts, so id/model queries never read it (see 0011).
CREATE TABLE rated_titles (
    id       INTEGER PRIMARY KEY,
    imdb_id  TEXT NOT NULL UNIQUE,
    title    TEXT NOT NULL,
    year     INTEGER NOT NULL,
    type     TEXT NOT NULL CHECK (type IN ('movie','series')),
    genres   TEXT NOT NULL DEFAULT '',
    model    TEXT,
    vector   BLOB
);

CREATE INDEX idx_rated_titles_model ON rated_titles(model, id);
