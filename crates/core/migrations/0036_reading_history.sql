-- When each user read a book to its end, a row per reading; empty at first, as `reading_progress`
-- keeps no moment for a finish. `utc_offset` is the device's in minutes: it decides the local day.
CREATE TABLE finished_books (
    id INTEGER PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    -- A book that leaves the catalog leaves what was read.
    book_id INTEGER REFERENCES books(id) ON DELETE SET NULL,
    finished_at INTEGER NOT NULL,
    utc_offset INTEGER NOT NULL,
    UNIQUE (user_id, book_id, finished_at)
);
-- Deleting a book looks up its rows by book, and the unique key starts with the user.
CREATE INDEX finished_books_by_book ON finished_books (book_id);

-- A stretch of time a user spent with a book. `app_id` is the id the app gave it: one sent again
-- after a lost answer counts once.
CREATE TABLE reading_sessions (
    id INTEGER PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    app_id TEXT NOT NULL,
    book_id INTEGER REFERENCES books(id) ON DELETE SET NULL,
    kind TEXT NOT NULL CHECK (kind IN ('reading', 'listening')),
    started_at INTEGER NOT NULL,
    seconds INTEGER NOT NULL CHECK (seconds BETWEEN 1 AND 86400),
    utc_offset INTEGER NOT NULL,
    UNIQUE (user_id, app_id)
);
CREATE INDEX reading_sessions_by_book ON reading_sessions (book_id);
