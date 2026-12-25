-- A report is a file of its library's folder. One without a `file_path` waits for its library to
-- get a folder; `ON DELETE SET NULL` because the module decides which reports go with a folder.
ALTER TABLE reports_documents ADD COLUMN directory_id INTEGER REFERENCES directories(id) ON DELETE SET NULL;
ALTER TABLE reports_documents ADD COLUMN file_path TEXT;
-- The file as last read or written: size and nanosecond time, then the BLAKE3 of its bytes. No
-- fingerprint: the file isn't there yet.
ALTER TABLE reports_documents ADD COLUMN fingerprint TEXT;
ALTER TABLE reports_documents ADD COLUMN file_hash TEXT;
-- The revision the file holds; the report has edits to write while it is another.
ALTER TABLE reports_documents ADD COLUMN file_revision INTEGER NOT NULL DEFAULT 0;
-- What a write under way puts there: found in the file after a crash, it is no change from outside.
ALTER TABLE reports_documents ADD COLUMN pending_hash TEXT;
ALTER TABLE reports_documents ADD COLUMN pending_revision INTEGER;
-- The last write failed; the app says so.
ALTER TABLE reports_documents ADD COLUMN file_failed INTEGER NOT NULL DEFAULT 0 CHECK (file_failed IN (0, 1));
-- What the lines leave out, kept so a write changes nothing but them.
ALTER TABLE reports_documents ADD COLUMN crlf INTEGER NOT NULL DEFAULT 0 CHECK (crlf IN (0, 1));
ALTER TABLE reports_documents ADD COLUMN final_break INTEGER NOT NULL DEFAULT 1 CHECK (final_break IN (0, 1));
ALTER TABLE reports_documents ADD COLUMN bom INTEGER NOT NULL DEFAULT 0 CHECK (bom IN (0, 1));

CREATE UNIQUE INDEX reports_documents_by_path ON reports_documents (file_path);
CREATE INDEX reports_documents_by_directory ON reports_documents (directory_id);
-- A scan finds a moved file's report by it.
CREATE INDEX reports_documents_by_hash ON reports_documents (file_hash);

-- The lines a file held when no revision says it: it was changed outside while edits waited to be
-- written. The next change from outside is told apart by them.
CREATE TABLE reports_file_lines (
    report_id INTEGER NOT NULL REFERENCES reports_documents(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    line_id TEXT NOT NULL,
    text TEXT NOT NULL,
    PRIMARY KEY (report_id, position)
) WITHOUT ROWID;
