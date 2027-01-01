-- Details come from more than one source: an entry and a person are a source's number, which another
-- source may use for something else. Genres keep TMDB's numbers, whoever names them.
ALTER TABLE video_metadata RENAME COLUMN tmdb_id TO entry_id;

-- Says nothing in a row without an entry. TVmaze has no movies.
ALTER TABLE video_metadata ADD COLUMN source TEXT NOT NULL DEFAULT 'tmdb'
    CHECK (source = 'tmdb' OR (source = 'tvmaze' AND show_id IS NOT NULL));

-- When TMDB last had no certain entry for a show that is matched to another source's.
ALTER TABLE video_metadata ADD COLUMN tmdb_asked_at INTEGER;

-- From now on `id` is the row's own number; those given so far were TMDB's.
ALTER TABLE video_people ADD COLUMN source TEXT NOT NULL DEFAULT 'tmdb'
    CHECK (source IN ('tmdb', 'tvmaze'));
ALTER TABLE video_people ADD COLUMN source_id INTEGER CHECK (source_id > 0);
UPDATE video_people SET source_id = id;
CREATE UNIQUE INDEX video_people_by_source ON video_people (source, source_id);

ALTER TABLE video_metadata_settings ADD COLUMN tvmaze INTEGER NOT NULL DEFAULT 0
    CHECK (tvmaze IN (0, 1));
