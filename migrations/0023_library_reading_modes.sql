-- A user's reading mode for a whole library: its series open in it until the user chooses one for
-- a series.
CREATE TABLE library_reading_modes (
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    library_id INTEGER NOT NULL REFERENCES library(id) ON DELETE CASCADE,
    mode TEXT NOT NULL CHECK (mode IN ('rtl', 'ltr', 'continuous')),
    PRIMARY KEY (user_id, library_id)
);
-- Deleting a library looks up its rows by library, and the primary key starts with the user.
CREATE INDEX library_reading_modes_by_library ON library_reading_modes (library_id);
