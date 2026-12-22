-- A stretch of time a user listened to music, as the core's `reading_sessions` keeps a book's.
CREATE TABLE music_listening_sessions (
    id INTEGER PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    app_id TEXT NOT NULL,
    -- A track that leaves the catalog leaves the time it played.
    track_id INTEGER REFERENCES music_tracks(id) ON DELETE SET NULL,
    started_at INTEGER NOT NULL,
    seconds INTEGER NOT NULL CHECK (seconds BETWEEN 1 AND 86400),
    utc_offset INTEGER NOT NULL,
    UNIQUE (user_id, app_id)
);
-- Deleting a track looks up its rows by track, and the unique key starts with the user.
CREATE INDEX music_listening_sessions_by_track ON music_listening_sessions (track_id);
