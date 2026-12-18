-- An audio book's length in milliseconds, summed over its tracks, and its narrator, as its tags
-- state them; NULL for every other book, and for an audio book whose tags don't.
ALTER TABLE books ADD COLUMN duration_ms INTEGER CHECK (duration_ms >= 0);
ALTER TABLE books ADD COLUMN narrator TEXT;
