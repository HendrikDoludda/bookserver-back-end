-- Whether the book server scans and watches the folder. One it doesn't holds media files for
-- another server, such as a Plex library's folder, that admins upload into; fixed when added.
ALTER TABLE directories ADD COLUMN scanned INTEGER NOT NULL DEFAULT 1 CHECK (scanned IN (0, 1));
