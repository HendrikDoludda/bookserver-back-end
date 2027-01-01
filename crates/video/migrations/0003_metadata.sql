-- What TMDB states of a movie or a show, apart from what its files state: a rescan never
-- overwrites it, and forgetting the match leaves the files' facts as they were.
CREATE TABLE video_metadata (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    movie_id INTEGER UNIQUE REFERENCES video_movies(id) ON DELETE CASCADE,
    show_id INTEGER UNIQUE REFERENCES video_shows(id) ON DELETE CASCADE,
    -- NULL for a title an admin keeps unmatched: no pass looks it up.
    tmdb_id INTEGER CHECK (tmdb_id > 0),
    matched_by TEXT NOT NULL CHECK (matched_by IN ('admin', 'auto')),
    matched_at INTEGER NOT NULL,
    -- The name the files had when it was matched: an automatic match goes with the name.
    matched_name TEXT NOT NULL,
    -- When TMDB answered what follows, and in which language it was asked; NULL while none of it is
    -- here. TMDB allows nothing of it to be kept longer than 6 months.
    fetched_at INTEGER,
    language TEXT,
    imdb_id TEXT,
    tvdb_id INTEGER CHECK (tvdb_id > 0),
    title TEXT,
    original_title TEXT,
    overview TEXT,
    tagline TEXT,
    content_rating TEXT,
    -- YYYY-MM-DD: a movie's release, a show's first and, once it ended, last episode.
    released_on TEXT,
    ended_on TEXT,
    status TEXT CHECK (status IN ('running', 'ended')),
    rating REAL CHECK (rating BETWEEN 0 AND 10),
    votes INTEGER NOT NULL DEFAULT 0 CHECK (votes >= 0),
    -- A JSON array of names: a movie's studios, a show's networks.
    studios TEXT NOT NULL DEFAULT '[]',
    -- Where each picture lies on TMDB's image host, and its file in the cover folder once fetched.
    poster_path TEXT,
    poster_image TEXT,
    backdrop_path TEXT,
    backdrop_image TEXT,
    CHECK ((movie_id IS NULL) <> (show_id IS NULL)),
    CHECK (tmdb_id IS NOT NULL OR matched_by = 'admin'),
    CHECK ((fetched_at IS NULL) = (language IS NULL))
);

CREATE TABLE video_season_metadata (
    season_id INTEGER PRIMARY KEY REFERENCES video_seasons(id) ON DELETE CASCADE,
    fetched_at INTEGER NOT NULL,
    language TEXT NOT NULL,
    -- When TMDB was last asked for the episodes it didn't describe yet.
    asked_at INTEGER NOT NULL,
    title TEXT,
    overview TEXT,
    poster_path TEXT,
    poster_image TEXT
);

CREATE TABLE video_episode_metadata (
    episode_id INTEGER PRIMARY KEY REFERENCES video_episodes(id) ON DELETE CASCADE,
    fetched_at INTEGER NOT NULL,
    title TEXT,
    overview TEXT,
    aired_on TEXT,
    rating REAL CHECK (rating BETWEEN 0 AND 10),
    votes INTEGER NOT NULL DEFAULT 0 CHECK (votes >= 0),
    still_path TEXT,
    still_image TEXT
);

-- By TMDB's own number, so a person is one row in however many titles.
CREATE TABLE video_people (
    id INTEGER PRIMARY KEY CHECK (id > 0),
    name TEXT NOT NULL,
    portrait_path TEXT,
    portrait_image TEXT,
    portrait_fetched_at INTEGER,
    CHECK ((portrait_image IS NULL) = (portrait_fetched_at IS NULL))
);

CREATE TABLE video_credits (
    metadata_id INTEGER NOT NULL REFERENCES video_metadata(id) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK (position >= 0),
    person_id INTEGER NOT NULL REFERENCES video_people(id),
    kind TEXT NOT NULL CHECK (kind IN ('actor', 'director', 'writer', 'creator')),
    -- The character an actor plays.
    role TEXT,
    PRIMARY KEY (metadata_id, position)
);

CREATE INDEX video_credits_by_person ON video_credits (person_id);

-- By TMDB's own number.
CREATE TABLE video_genres (
    id INTEGER PRIMARY KEY CHECK (id > 0),
    name TEXT NOT NULL
);

CREATE TABLE video_metadata_genres (
    metadata_id INTEGER NOT NULL REFERENCES video_metadata(id) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK (position >= 0),
    genre_id INTEGER NOT NULL REFERENCES video_genres(id),
    PRIMARY KEY (metadata_id, position),
    UNIQUE (metadata_id, genre_id)
);

CREATE INDEX video_metadata_genres_by_genre ON video_metadata_genres (genre_id);

-- Every picture file fetched from TMDB and not deleted yet: one no row names any more is found here
-- and deleted, as its 6 months go on.
CREATE TABLE video_fetched_pictures (
    name TEXT PRIMARY KEY
);

-- The one row an admin set; none stands for English.
CREATE TABLE video_metadata_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    language TEXT NOT NULL
);

-- What the search index holds of each: the title of its files, TMDB's and the original one.
CREATE VIEW video_movie_words AS
SELECT movies.id, concat_ws(char(10), movies.title, metadata.title, metadata.original_title) AS words
FROM video_movies AS movies LEFT JOIN video_metadata AS metadata ON metadata.movie_id = movies.id;

CREATE VIEW video_show_words AS
SELECT shows.id, concat_ws(char(10), shows.title, metadata.title, metadata.original_title) AS words
FROM video_shows AS shows LEFT JOIN video_metadata AS metadata ON metadata.show_id = shows.id;

CREATE VIEW video_episode_words AS
SELECT episodes.id, concat_ws(char(10), episodes.title, metadata.title) AS words
FROM video_episodes AS episodes
LEFT JOIN video_episode_metadata AS metadata ON metadata.episode_id = episodes.id;

DROP TRIGGER video_movies_search_update;
DROP TRIGGER video_shows_search_update;
DROP TRIGGER video_episodes_search_update;

CREATE TRIGGER video_movies_search_update AFTER UPDATE OF title ON video_movies
BEGIN
    DELETE FROM video_movies_fts WHERE rowid = old.id;
    INSERT INTO video_movies_fts (rowid, title)
    SELECT id, words FROM video_movie_words WHERE id = new.id;
END;

CREATE TRIGGER video_shows_search_update AFTER UPDATE OF title ON video_shows
BEGIN
    DELETE FROM video_shows_fts WHERE rowid = old.id;
    INSERT INTO video_shows_fts (rowid, title)
    SELECT id, words FROM video_show_words WHERE id = new.id;
END;

CREATE TRIGGER video_episodes_search_update AFTER UPDATE OF title ON video_episodes
BEGIN
    DELETE FROM video_episodes_fts WHERE rowid = old.id;
    INSERT INTO video_episodes_fts (rowid, title)
    SELECT id, words FROM video_episode_words WHERE id = new.id;
END;

-- Each metadata row is a movie's or a show's: of the two statements, one finds nothing.
CREATE TRIGGER video_metadata_search_insert AFTER INSERT ON video_metadata
BEGIN
    DELETE FROM video_movies_fts WHERE rowid = new.movie_id;
    INSERT INTO video_movies_fts (rowid, title)
    SELECT id, words FROM video_movie_words WHERE id = new.movie_id;
    DELETE FROM video_shows_fts WHERE rowid = new.show_id;
    INSERT INTO video_shows_fts (rowid, title)
    SELECT id, words FROM video_show_words WHERE id = new.show_id;
END;

CREATE TRIGGER video_metadata_search_update AFTER UPDATE OF title, original_title ON video_metadata
BEGIN
    DELETE FROM video_movies_fts WHERE rowid = new.movie_id;
    INSERT INTO video_movies_fts (rowid, title)
    SELECT id, words FROM video_movie_words WHERE id = new.movie_id;
    DELETE FROM video_shows_fts WHERE rowid = new.show_id;
    INSERT INTO video_shows_fts (rowid, title)
    SELECT id, words FROM video_show_words WHERE id = new.show_id;
END;

-- A movie or a show that is deleted takes its metadata along, and is in no index then.
CREATE TRIGGER video_metadata_search_delete AFTER DELETE ON video_metadata
BEGIN
    DELETE FROM video_movies_fts WHERE rowid = old.movie_id;
    INSERT INTO video_movies_fts (rowid, title)
    SELECT id, words FROM video_movie_words WHERE id = old.movie_id;
    DELETE FROM video_shows_fts WHERE rowid = old.show_id;
    INSERT INTO video_shows_fts (rowid, title)
    SELECT id, words FROM video_show_words WHERE id = old.show_id;
END;

CREATE TRIGGER video_episode_metadata_search_insert AFTER INSERT ON video_episode_metadata
BEGIN
    DELETE FROM video_episodes_fts WHERE rowid = new.episode_id;
    INSERT INTO video_episodes_fts (rowid, title)
    SELECT id, words FROM video_episode_words WHERE id = new.episode_id;
END;

CREATE TRIGGER video_episode_metadata_search_delete AFTER DELETE ON video_episode_metadata
BEGIN
    DELETE FROM video_episodes_fts WHERE rowid = old.episode_id;
    INSERT INTO video_episodes_fts (rowid, title)
    SELECT id, words FROM video_episode_words WHERE id = old.episode_id;
END;
