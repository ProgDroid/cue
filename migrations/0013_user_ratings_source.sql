-- 'user' for ratings made in cue or imported from IMDb, 'anilist' for ones derived
-- from the user's AniList list. The nightly sync replaces only its own rows.
ALTER TABLE user_ratings ADD COLUMN source TEXT NOT NULL DEFAULT 'user';
