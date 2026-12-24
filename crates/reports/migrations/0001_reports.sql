CREATE TABLE reports_documents (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    -- The core deletes an account with its row alone, relying on every reference to cascade.
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    revision INTEGER NOT NULL DEFAULT 0 CHECK (revision >= 0),
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE INDEX reports_documents_by_user ON reports_documents (user_id);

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
