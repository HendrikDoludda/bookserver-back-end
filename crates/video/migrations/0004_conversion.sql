-- What an admin set of conversions; no row until then, when the server goes by what it can do.
CREATE TABLE video_conversion_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    -- Whose picture is converted: no video's, those up to 1080p, or all.
    pictures TEXT NOT NULL CHECK (pictures IN ('off', 'hd', 'all')),
    at_once INTEGER NOT NULL CHECK (at_once BETWEEN 1 AND 16)
);
