-- A book's title as its file or its online match gives it, its word count, and which version of
-- the scanner last read its file's details. Every stored book starts at 0, so the next scan reads
-- each one's details once more without hashing its file.
ALTER TABLE books ADD COLUMN display_title TEXT;
ALTER TABLE books ADD COLUMN word_count INTEGER;
ALTER TABLE books ADD COLUMN details_version INTEGER NOT NULL DEFAULT 0;
