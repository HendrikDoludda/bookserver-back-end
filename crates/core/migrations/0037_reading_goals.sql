-- What each user means to read per day, week, month or year: at most one goal for each. `target`
-- is a number of books, or of minutes.
CREATE TABLE reading_goals (
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    period TEXT NOT NULL CHECK (period IN ('day', 'week', 'month', 'year')),
    kind TEXT NOT NULL CHECK (kind IN ('books', 'time')),
    target INTEGER NOT NULL CHECK (target > 0),
    PRIMARY KEY (user_id, period)
);
