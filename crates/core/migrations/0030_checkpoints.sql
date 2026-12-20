-- The places an admin marks in a series' volumes where an arc, or a sub-arc of one, starts.
CREATE TABLE checkpoints (
    id INTEGER PRIMARY KEY,
    book_id INTEGER NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    -- Counted from 0, as read state counts a place: a page, or a flowing EPUB's block.
    position INTEGER NOT NULL CHECK (position >= 0),
    -- A flowing EPUB's block count when the place was set, which its position is out of.
    total INTEGER CHECK (total IS NULL OR position < total),
    name TEXT NOT NULL,
    description TEXT,
    -- SET NULL: a volume leaving the catalog turns the sub-arcs of its arcs in other volumes into
    -- arcs, rather than taking them along.
    parent_id INTEGER REFERENCES checkpoints(id) ON DELETE SET NULL
);
-- A series' checkpoints are read by book in place order; an arc's sub-arcs by their arc.
CREATE INDEX checkpoints_by_book ON checkpoints (book_id, position);
CREATE INDEX checkpoints_by_parent ON checkpoints (parent_id);
