-- The staging file of each upload under way: noted before the file is made, deleted once it is
-- placed or removed. A row left by a crash names a file the next start deletes.
CREATE TABLE upload_staging (
    path TEXT PRIMARY KEY,
    started_at INTEGER NOT NULL
);
