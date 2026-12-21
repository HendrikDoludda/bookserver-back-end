-- One row per artist across the server, whichever library's tracks name them.
CREATE TABLE music_artists (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    -- The name lowercased and composed (NFC), as a series' match key: what finds the artist again.
    match_key TEXT NOT NULL UNIQUE
);

CREATE TABLE music_albums (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    -- An album lies in one added directory, so removing one removes exactly its albums.
    directory_id INTEGER NOT NULL REFERENCES directories(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    -- NULL when its tracks name none.
    album_artist_id INTEGER REFERENCES music_artists(id),
    -- Its album artist's and title's keys, else its folder's and title's: one column, as a UNIQUE
    -- over a NULL album artist would never match.
    match_key TEXT NOT NULL,
    year INTEGER CHECK (year > 0),
    cover_image TEXT,
    UNIQUE (directory_id, match_key)
);

CREATE INDEX music_albums_by_artist ON music_albums (album_artist_id);

CREATE TABLE music_tracks (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    -- No ON DELETE: an album is deleted only once empty, so deleting one that isn't fails.
    album_id INTEGER NOT NULL REFERENCES music_albums(id),
    directory_id INTEGER NOT NULL REFERENCES directories(id) ON DELETE CASCADE,
    file_path TEXT NOT NULL UNIQUE,
    title TEXT NOT NULL,
    disc_number INTEGER CHECK (disc_number > 0),
    track_number INTEGER CHECK (track_number > 0),
    -- Joined by ", ", as a book's authors are.
    genres TEXT,
    duration_ms INTEGER CHECK (duration_ms >= 0),
    -- Its size and nanosecond time: a scan reads only a file whose fingerprint changed.
    fingerprint TEXT,
    -- A scan finds a moved file's row by it.
    file_hash TEXT
);

CREATE INDEX music_tracks_by_album ON music_tracks (album_id);
CREATE INDEX music_tracks_by_directory ON music_tracks (directory_id);
CREATE INDEX music_tracks_by_hash ON music_tracks (file_hash);

CREATE TABLE music_track_artists (
    track_id INTEGER NOT NULL REFERENCES music_tracks(id) ON DELETE CASCADE,
    -- No ON DELETE: an artist is deleted only once no track or album names them.
    artist_id INTEGER NOT NULL REFERENCES music_artists(id),
    position INTEGER NOT NULL CHECK (position >= 0),
    PRIMARY KEY (track_id, position),
    UNIQUE (track_id, artist_id)
);

CREATE INDEX music_track_artists_by_artist ON music_track_artists (artist_id);
