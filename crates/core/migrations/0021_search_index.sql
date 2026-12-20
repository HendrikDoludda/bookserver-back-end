-- The search index: the words of each book's titles, authors, tags and numbers, and of each
-- series' name. Contentless, so each row holds only its words, under its book's or series' id;
-- triggers keep it in step with every write.
CREATE VIRTUAL TABLE books_fts USING fts5(
    title, display_title, author, tags, numbers,
    content = '', contentless_delete = 1,
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);

CREATE VIRTUAL TABLE series_fts USING fts5(
    name,
    content = '', contentless_delete = 1,
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);

-- What the index holds of a book: an unknown author as none, its volume and chapter as words.
CREATE VIEW books_search_text AS
SELECT id,
       title,
       display_title,
       NULLIF(author, 'Unknown Author') AS author,
       tags,
       trim(coalesce(volume_number, '') || ' ' || coalesce(chapter_number, '')) AS numbers
FROM books;

CREATE TRIGGER books_search_insert AFTER INSERT ON books
BEGIN
    INSERT INTO books_fts (rowid, title, display_title, author, tags, numbers)
    SELECT * FROM books_search_text WHERE id = new.id;
END;

CREATE TRIGGER books_search_update
AFTER UPDATE OF title, display_title, author, tags, volume_number, chapter_number ON books
BEGIN
    DELETE FROM books_fts WHERE rowid = old.id;
    INSERT INTO books_fts (rowid, title, display_title, author, tags, numbers)
    SELECT * FROM books_search_text WHERE id = new.id;
END;

CREATE TRIGGER books_search_delete AFTER DELETE ON books
BEGIN
    DELETE FROM books_fts WHERE rowid = old.id;
END;

CREATE TRIGGER series_search_insert AFTER INSERT ON series
BEGIN
    INSERT INTO series_fts (rowid, name) VALUES (new.id, new.name);
END;

CREATE TRIGGER series_search_update AFTER UPDATE OF name ON series
BEGIN
    DELETE FROM series_fts WHERE rowid = old.id;
    INSERT INTO series_fts (rowid, name) VALUES (new.id, new.name);
END;

CREATE TRIGGER series_search_delete AFTER DELETE ON series
BEGIN
    DELETE FROM series_fts WHERE rowid = old.id;
END;

INSERT INTO books_fts (rowid, title, display_title, author, tags, numbers)
SELECT * FROM books_search_text;

INSERT INTO series_fts (rowid, name) SELECT id, name FROM series;
