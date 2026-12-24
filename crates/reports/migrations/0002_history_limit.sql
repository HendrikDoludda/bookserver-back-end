-- The log is kept from this revision on; what came before is `reports_history_start`.
ALTER TABLE reports_documents ADD COLUMN history_start INTEGER NOT NULL DEFAULT 0;
-- What the log takes up, counted along: summing it with every batch would read all of it.
ALTER TABLE reports_documents ADD COLUMN history_bytes INTEGER NOT NULL DEFAULT 0;

UPDATE reports_documents SET history_bytes = (
    SELECT COALESCE(SUM(octet_length(op) + 100), 0) FROM reports_ops
    WHERE report_id = reports_documents.id
);

-- The lines a report showed at its `history_start`.
CREATE TABLE reports_history_start (
    report_id INTEGER NOT NULL REFERENCES reports_documents(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    line_id TEXT NOT NULL,
    text TEXT NOT NULL,
    PRIMARY KEY (report_id, position)
) WITHOUT ROWID;
