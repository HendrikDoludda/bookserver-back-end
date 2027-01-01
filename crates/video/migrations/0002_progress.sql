-- Each user's place in a movie or an episode, and whether they watched it to its end. On the movie
-- or the episode, not its file: a better file taking over from the old one keeps the place.
CREATE TABLE video_progress (
    user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    movie_id INTEGER REFERENCES video_movies(id) ON DELETE CASCADE,
    episode_id INTEGER REFERENCES video_episodes(id) ON DELETE CASCADE,
    -- Where they stopped; NULL once watched or marked by hand. A watched one has a place again
    -- while it is watched again.
    position_ms INTEGER CHECK (position_ms > 0),
    watched INTEGER NOT NULL CHECK (watched IN (0, 1)),
    -- When the place or the mark was reached, in Unix seconds.
    last_watched_at INTEGER NOT NULL,
    CHECK ((movie_id IS NULL) <> (episode_id IS NULL)),
    UNIQUE (user_id, movie_id),
    UNIQUE (user_id, episode_id)
);

-- Deleting a movie or an episode looks up its rows by it, and the unique keys start with the user.
CREATE INDEX video_progress_by_movie ON video_progress (movie_id);
CREATE INDEX video_progress_by_episode ON video_progress (episode_id);

-- Video's search index: the titles of movies, shows and episodes. Contentless, so each row holds
-- only its words, under its row's id; triggers keep it in step with every write.
CREATE VIRTUAL TABLE video_movies_fts USING fts5(
    title,
    content = '', contentless_delete = 1,
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);

CREATE VIRTUAL TABLE video_shows_fts USING fts5(
    title,
    content = '', contentless_delete = 1,
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);

CREATE VIRTUAL TABLE video_episodes_fts USING fts5(
    title,
    content = '', contentless_delete = 1,
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);

CREATE TRIGGER video_movies_search_insert AFTER INSERT ON video_movies
BEGIN
    INSERT INTO video_movies_fts (rowid, title) VALUES (new.id, new.title);
END;

CREATE TRIGGER video_movies_search_update AFTER UPDATE OF title ON video_movies
BEGIN
    DELETE FROM video_movies_fts WHERE rowid = old.id;
    INSERT INTO video_movies_fts (rowid, title) VALUES (new.id, new.title);
END;

CREATE TRIGGER video_movies_search_delete AFTER DELETE ON video_movies
BEGIN
    DELETE FROM video_movies_fts WHERE rowid = old.id;
END;

CREATE TRIGGER video_shows_search_insert AFTER INSERT ON video_shows
BEGIN
    INSERT INTO video_shows_fts (rowid, title) VALUES (new.id, new.title);
END;

CREATE TRIGGER video_shows_search_update AFTER UPDATE OF title ON video_shows
BEGIN
    DELETE FROM video_shows_fts WHERE rowid = old.id;
    INSERT INTO video_shows_fts (rowid, title) VALUES (new.id, new.title);
END;

CREATE TRIGGER video_shows_search_delete AFTER DELETE ON video_shows
BEGIN
    DELETE FROM video_shows_fts WHERE rowid = old.id;
END;

CREATE TRIGGER video_episodes_search_insert AFTER INSERT ON video_episodes
BEGIN
    INSERT INTO video_episodes_fts (rowid, title) VALUES (new.id, new.title);
END;

CREATE TRIGGER video_episodes_search_update AFTER UPDATE OF title ON video_episodes
BEGIN
    DELETE FROM video_episodes_fts WHERE rowid = old.id;
    INSERT INTO video_episodes_fts (rowid, title) VALUES (new.id, new.title);
END;

CREATE TRIGGER video_episodes_search_delete AFTER DELETE ON video_episodes
BEGIN
    DELETE FROM video_episodes_fts WHERE rowid = old.id;
END;

INSERT INTO video_movies_fts (rowid, title) SELECT id, title FROM video_movies;

INSERT INTO video_shows_fts (rowid, title) SELECT id, title FROM video_shows;

INSERT INTO video_episodes_fts (rowid, title) SELECT id, title FROM video_episodes;
