-- A text an admin wrote: the sync of the shipped files at start neither replaces nor deletes it.
ALTER TABLE translations ADD COLUMN by_admin BOOLEAN NOT NULL DEFAULT FALSE CHECK (by_admin IN (0, 1));
