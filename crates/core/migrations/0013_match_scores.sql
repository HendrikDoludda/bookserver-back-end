-- The matched entry's score from its provider's users, 0 to 100; none when it has none.
ALTER TABLE series_metadata_sources ADD COLUMN score INTEGER CHECK (score BETWEEN 0 AND 100);
