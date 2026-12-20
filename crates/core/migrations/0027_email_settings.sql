-- The mail settings an admin set in the app; while there are none, the start-up SMTP_* settings
-- count. One row: the server sends through one account. The password is sealed by MailSettings, so
-- a copy of the database alone doesn't give it away.
CREATE TABLE email_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    host TEXT NOT NULL,
    port INTEGER NOT NULL CHECK (port BETWEEN 1 AND 65535),
    tls TEXT NOT NULL CHECK (tls IN ('starttls', 'implicit', 'none')),
    username TEXT,
    sealed_password TEXT,
    from_address TEXT NOT NULL,
    from_name TEXT NOT NULL,
    set_at INTEGER NOT NULL,
    CHECK ((username IS NULL) = (sealed_password IS NULL)),
    -- A login over an unencrypted connection would send the password in the clear.
    CHECK (tls <> 'none' OR username IS NULL)
);
