CREATE TABLE photos_albums (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    directory_id INTEGER NOT NULL REFERENCES directories(id) ON DELETE CASCADE,
    path TEXT NOT NULL UNIQUE,
    -- NULL for a top album. No ON DELETE: an album is deleted only once empty, so deleting one
    -- that isn't fails.
    parent_id INTEGER REFERENCES photos_albums(id)
);

CREATE INDEX photos_albums_by_directory ON photos_albums (directory_id);
-- Without it, deleting an album reads every other to find its own.
CREATE INDEX photos_albums_by_parent ON photos_albums (parent_id);

CREATE TABLE photos_items (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    -- No ON DELETE, as for an album's parent.
    album_id INTEGER NOT NULL REFERENCES photos_albums(id),
    -- Its album's, kept here too so a library's timeline is read without its albums.
    directory_id INTEGER NOT NULL REFERENCES directories(id) ON DELETE CASCADE,
    file_path TEXT NOT NULL UNIQUE,
    -- What the file holds, whatever its name says.
    format TEXT NOT NULL CHECK (format IN ('jpeg', 'png', 'webp', 'gif', 'heic')),
    -- What the camera's clock showed: most files name no time zone, so unix seconds would claim
    -- a moment nobody knows.
    taken_at TEXT NOT NULL CHECK (
        taken_at GLOB '[0-9][0-9][0-9][0-9]-[0-1][0-9]-[0-3][0-9]T[0-2][0-9]:[0-5][0-9]:[0-5][0-9]'
    ),
    -- As shown, once turned upright.
    width INTEGER NOT NULL CHECK (width > 0),
    height INTEGER NOT NULL CHECK (height > 0),
    camera TEXT,
    -- Whether the file names a place; the place itself stays in the file.
    has_location INTEGER NOT NULL CHECK (has_location IN (0, 1)),
    -- Its size and nanosecond time: a scan reads only a file whose fingerprint changed.
    fingerprint TEXT,
    -- A scan finds a moved file's row by it, and its thumbnail is named by it.
    file_hash TEXT NOT NULL
);

CREATE INDEX photos_items_by_album ON photos_items (album_id, taken_at);
CREATE INDEX photos_items_by_directory ON photos_items (directory_id, taken_at);
CREATE INDEX photos_items_by_hash ON photos_items (file_hash);
