-- What each user marked in a PDF: a highlight, or with `comment` a commented one. `page` counts
-- from 0. `rects` is a JSON list of `[left, top, right, bottom]`, each from 0 to 1 of the page as
-- it is shown, from its top left; a selection over several lines has one for each.
CREATE TABLE pdf_annotations (
    id INTEGER PRIMARY KEY,
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    book_id INTEGER NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    page INTEGER NOT NULL CHECK (page >= 0),
    rects TEXT NOT NULL CHECK (json_valid(rects)),
    comment TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX pdf_annotations_by_reader ON pdf_annotations (user_id, book_id, page);
-- Deleting a book looks up its rows by book, and the other index starts with the user.
CREATE INDEX pdf_annotations_by_book ON pdf_annotations (book_id);
