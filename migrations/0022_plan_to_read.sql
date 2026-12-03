-- The series each user means to read next, and when they added each one.
CREATE TABLE plan_to_read (
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    series_id INTEGER NOT NULL REFERENCES series(id) ON DELETE CASCADE,
    added_at INTEGER NOT NULL,
    PRIMARY KEY (user_id, series_id)
);

-- Deleting a series looks up its rows by series, and the primary key starts with the user.
CREATE INDEX plan_to_read_by_series ON plan_to_read (series_id);
