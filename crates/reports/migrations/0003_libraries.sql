-- A report belongs to a library, and outlives the account that made it. The reports written before
-- were private to their writers and fit no library: they go, and so the tables are made anew.
CREATE TEMP TABLE last_report AS SELECT seq FROM sqlite_sequence WHERE name = 'reports_documents';

DROP TABLE reports_history_start;
DROP TABLE reports_ops;
DROP TABLE reports_lines;
DROP TABLE reports_documents;

CREATE TABLE reports_documents (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    library_id INTEGER NOT NULL REFERENCES library(id) ON DELETE RESTRICT,
    created_by INTEGER REFERENCES users(id) ON DELETE SET NULL,
    title TEXT NOT NULL,
    revision INTEGER NOT NULL DEFAULT 0 CHECK (revision >= 0),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    -- The log is kept from this revision on; what came before is `reports_history_start`.
    history_start INTEGER NOT NULL DEFAULT 0,
    -- What the log takes up, counted along: summing it with every batch would read all of it.
    history_bytes INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX reports_documents_by_library ON reports_documents (library_id);
-- Deleting an account looks up what it made.
CREATE INDEX reports_documents_by_creator ON reports_documents (created_by);

-- Devices keep copies by a report's id: given out again, it would take their edits of the old one.
INSERT INTO sqlite_sequence (name, seq) SELECT 'reports_documents', seq FROM last_report;
DROP TABLE last_report;

-- A deleted line stays, marked: an edit a device made offline may still name it.
CREATE TABLE reports_lines (
    report_id INTEGER NOT NULL REFERENCES reports_documents(id) ON DELETE CASCADE,
    line_id TEXT NOT NULL,
    -- The line before it, deleted ones counted; NULL for the first. An insert changes two rows,
    -- where numbered places would renumber every line below.
    previous TEXT,
    text TEXT NOT NULL,
    revision INTEGER NOT NULL,
    deleted INTEGER NOT NULL DEFAULT 0 CHECK (deleted IN (0, 1)),
    PRIMARY KEY (report_id, line_id)
) WITHOUT ROWID;

-- What came of each edit, in order: replayed from the first, it gives the report's lines.
CREATE TABLE reports_ops (
    report_id INTEGER NOT NULL REFERENCES reports_documents(id) ON DELETE CASCADE,
    revision INTEGER NOT NULL,
    op_id TEXT NOT NULL,
    op TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (report_id, revision),
    UNIQUE (report_id, op_id)
);

-- The lines a report showed at its `history_start`.
CREATE TABLE reports_history_start (
    report_id INTEGER NOT NULL REFERENCES reports_documents(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    line_id TEXT NOT NULL,
    text TEXT NOT NULL,
    PRIMARY KEY (report_id, position)
) WITHOUT ROWID;
