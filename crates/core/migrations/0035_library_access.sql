-- Whether the account sees every library, as each one starts, or only those library_access names.
ALTER TABLE users ADD COLUMN all_libraries INTEGER NOT NULL DEFAULT 1
    CHECK (all_libraries IN (0, 1));

CREATE TABLE library_access (
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    library_id INTEGER NOT NULL REFERENCES library(id) ON DELETE CASCADE,
    PRIMARY KEY (user_id, library_id)
);
-- Deleting a library looks up its rows by library, and the primary key starts with the user.
CREATE INDEX library_access_by_library ON library_access (library_id);

-- Who sees everything, also what is in no library: every admin, whatever their own row says.
CREATE VIEW unrestricted_users (user_id) AS
SELECT id FROM users WHERE role = 'admin' OR all_libraries;

-- Which libraries each user sees: every query that lists for a user reads the rule from here.
CREATE VIEW visible_libraries (user_id, library_id) AS
SELECT unrestricted_users.user_id, library.id FROM unrestricted_users CROSS JOIN library
UNION
SELECT user_id, library_id FROM library_access;
