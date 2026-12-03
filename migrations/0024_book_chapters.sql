-- The chapters an admin adds to a book by hand: a name and the page it starts on, counted from 0.
CREATE TABLE book_chapters (
    id INTEGER PRIMARY KEY,
    book_id INTEGER NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    page INTEGER NOT NULL CHECK (page >= 0)
);
-- A book's chapters are read in page order, and deleting a book looks its rows up by book.
CREATE INDEX book_chapters_by_book ON book_chapters (book_id, page);
