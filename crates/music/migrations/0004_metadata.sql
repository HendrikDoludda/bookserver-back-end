-- The MusicBrainz release an album's tags name, as Picard writes it; the scan alone sets it.
ALTER TABLE music_albums ADD COLUMN tagged_release_id TEXT;

-- What MusicBrainz states of an album, apart from what its files state: a rescan never overwrites
-- it, and forgetting the match leaves the files' facts as they were.
CREATE TABLE music_album_metadata (
    album_id INTEGER PRIMARY KEY REFERENCES music_albums(id) ON DELETE CASCADE,
    release_id TEXT NOT NULL,
    year INTEGER CHECK (year > 0),
    -- Joined by ", ", as a track's are.
    genres TEXT,
    release_type TEXT,
    cover_image TEXT,
    -- How sure the match is: MusicBrainz's search score, 100 for an id from the tags or an admin.
    score INTEGER NOT NULL CHECK (score BETWEEN 0 AND 100),
    matched_by TEXT NOT NULL CHECK (matched_by IN ('admin', 'auto')),
    matched_at INTEGER NOT NULL
);
