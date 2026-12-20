-- When an admin disabled the account, in unix seconds; NULL while it works.
ALTER TABLE users ADD COLUMN disabled_at INTEGER;

-- Whether the code went out by mail, which proves the account's address; an admin's reset code is
-- handed over instead. Every code before this one was mailed.
ALTER TABLE email_codes ADD COLUMN mailed INTEGER NOT NULL DEFAULT 1 CHECK (mailed IN (0, 1));
