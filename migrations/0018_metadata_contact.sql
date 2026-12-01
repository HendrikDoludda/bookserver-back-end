-- The contact an admin set in the app for the providers that ask for one; while there is none, the
-- start-up setting's counts. One row: the server has one contact.
CREATE TABLE metadata_contact (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    contact TEXT NOT NULL,
    set_at INTEGER NOT NULL
);
