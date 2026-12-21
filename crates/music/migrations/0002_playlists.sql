CREATE TABLE music_playlists (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    -- The core deletes an account with its row alone, relying on every reference to cascade.
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name TEXT NOT NULL
);

CREATE INDEX music_playlists_by_user ON music_playlists (user_id);

-- Keyed by place, not by track: a track may sit in one playlist more than once.
CREATE TABLE music_playlist_entries (
    playlist_id INTEGER NOT NULL REFERENCES music_playlists(id) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK (position >= 0),
    track_id INTEGER NOT NULL REFERENCES music_tracks(id) ON DELETE CASCADE,
    PRIMARY KEY (playlist_id, position)
);

-- Deleting a track looks up its entries: without it, a scan that deletes many tracks reads every
-- entry once per track.
CREATE INDEX music_playlist_entries_by_track ON music_playlist_entries (track_id);
