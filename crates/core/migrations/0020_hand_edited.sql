-- The fields of a book or a series an admin set by hand, by name, joined by "," as tags are: no
-- scan or online match writes them. Nothing is set by hand yet.
ALTER TABLE books ADD COLUMN hand_edited TEXT NOT NULL DEFAULT '';
ALTER TABLE series ADD COLUMN hand_edited TEXT NOT NULL DEFAULT '';
