-- An admin's invites: each lets one person sign up within its seven days. Only the code's BLAKE3
-- hash is kept, so a copy of the database gives no code away.
CREATE TABLE invites (
    id INTEGER PRIMARY KEY,
    code_hash TEXT NOT NULL UNIQUE,
    created_by INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL CHECK (expires_at > created_at),
    -- The account that signed up with it. CASCADE: an account an admin deletes doesn't free its
    -- invite for another sign-up; sign-up frees it itself when the account's code mail fails.
    used_by INTEGER UNIQUE REFERENCES users(id) ON DELETE CASCADE
);

-- Whether anyone may sign up once the first account exists, or only someone with an invite.
-- One row, made here with sign-up closed.
CREATE TABLE sign_up_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    open INTEGER NOT NULL CHECK (open IN (0, 1))
);
INSERT INTO sign_up_settings (id, open) VALUES (1, 0);
