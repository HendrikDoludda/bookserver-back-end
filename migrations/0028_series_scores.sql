-- Each user's own score for a series, a whole number from 1 to 10.
CREATE TABLE series_scores (
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    series_id INTEGER NOT NULL REFERENCES series(id) ON DELETE CASCADE,
    score INTEGER NOT NULL CHECK (score BETWEEN 1 AND 10),
    PRIMARY KEY (user_id, series_id)
);

-- A series' average and deleting a series look up its rows by series, and the primary key starts
-- with the user.
CREATE INDEX series_scores_by_series ON series_scores (series_id);
