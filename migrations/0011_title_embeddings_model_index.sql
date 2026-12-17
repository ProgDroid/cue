-- `model` is stored after the 6 KB `vector` blob, so reading it from the table
-- row walks the blob's overflow pages. On the live server, with a cold page
-- cache, that made every count, MAX(title_id) and missing-embedding join over
-- title_embeddings take 7-71 s. This covering index answers those queries
-- without touching a row; only load_all, which needs the vectors, reads them.
CREATE INDEX IF NOT EXISTS idx_title_embeddings_model ON title_embeddings(model, title_id);
