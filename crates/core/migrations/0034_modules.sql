-- An admin's switch of a module compiled into the server; a module without a row is on.
CREATE TABLE modules (
    name    TEXT    PRIMARY KEY,
    enabled INTEGER NOT NULL CHECK (enabled IN (0, 1))
);
