CREATE TABLE video_movies (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    directory_id INTEGER NOT NULL REFERENCES directories(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    year INTEGER CHECK (year > 0),
    -- The title's match key with the year: what finds the movie again, and keeps two of one title
    -- apart.
    match_key TEXT NOT NULL,
    -- The ids its folder's or file's name gives, as {tmdb-949}.
    tmdb_id INTEGER CHECK (tmdb_id > 0),
    tvdb_id INTEGER CHECK (tvdb_id > 0),
    imdb_id TEXT,
    -- The pictures beside its files, each a file in the cover folder.
    poster_image TEXT,
    backdrop_image TEXT,
    -- What those pictures were when they were last read.
    pictures_fingerprint TEXT,
    UNIQUE (directory_id, match_key)
);

CREATE TABLE video_shows (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    directory_id INTEGER NOT NULL REFERENCES directories(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    year INTEGER CHECK (year > 0),
    match_key TEXT NOT NULL,
    tmdb_id INTEGER CHECK (tmdb_id > 0),
    tvdb_id INTEGER CHECK (tvdb_id > 0),
    imdb_id TEXT,
    poster_image TEXT,
    backdrop_image TEXT,
    pictures_fingerprint TEXT,
    UNIQUE (directory_id, match_key)
);

CREATE TABLE video_seasons (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    show_id INTEGER NOT NULL REFERENCES video_shows(id) ON DELETE CASCADE,
    -- 0 holds the specials; a show whose episodes go by date has a season for each year.
    number INTEGER NOT NULL CHECK (number >= 0),
    poster_image TEXT,
    pictures_fingerprint TEXT,
    UNIQUE (show_id, number)
);

CREATE TABLE video_episodes (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    season_id INTEGER NOT NULL REFERENCES video_seasons(id) ON DELETE CASCADE,
    number INTEGER CHECK (number >= 0),
    -- YYYY-MM-DD, for an episode named by its date instead of a number.
    aired_on TEXT CHECK (aired_on GLOB '[0-9][0-9][0-9][0-9]-[0-1][0-9]-[0-3][0-9]'),
    title TEXT,
    still_image TEXT,
    pictures_fingerprint TEXT,
    CHECK ((number IS NULL) <> (aired_on IS NULL)),
    UNIQUE (season_id, number),
    UNIQUE (season_id, aired_on)
);

CREATE TABLE video_files (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    directory_id INTEGER NOT NULL REFERENCES directories(id) ON DELETE CASCADE,
    -- NULL for a file of episodes. No ON DELETE: a movie is deleted only once it has no file, so
    -- deleting one that has fails.
    movie_id INTEGER REFERENCES video_movies(id),
    file_path TEXT NOT NULL UNIQUE,
    -- What its name tells this version apart by, such as "4K".
    version TEXT,
    container TEXT NOT NULL CHECK (container IN ('matroska', 'mp4', 'avi', 'mpegts')),
    size INTEGER NOT NULL CHECK (size >= 0),
    duration_ms INTEGER CHECK (duration_ms >= 0),
    -- The whole file's, in bits a second.
    bitrate INTEGER CHECK (bitrate >= 0),
    -- Its size and time, and those of the subtitle files beside it: a scan reads only a file whose
    -- fingerprint changed.
    fingerprint TEXT,
    -- Of its size, start and end alone: only to find a moved file's row.
    file_hash TEXT NOT NULL
);

CREATE INDEX video_files_by_directory ON video_files (directory_id);
CREATE INDEX video_files_by_movie ON video_files (movie_id);
CREATE INDEX video_files_by_hash ON video_files (file_hash);

CREATE TABLE video_file_episodes (
    file_id INTEGER NOT NULL REFERENCES video_files(id) ON DELETE CASCADE,
    -- No ON DELETE, as for a file's movie.
    episode_id INTEGER NOT NULL REFERENCES video_episodes(id),
    position INTEGER NOT NULL CHECK (position >= 0),
    PRIMARY KEY (file_id, position),
    UNIQUE (file_id, episode_id)
);

CREATE INDEX video_file_episodes_by_episode ON video_file_episodes (episode_id);

CREATE TABLE video_tracks (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    file_id INTEGER NOT NULL REFERENCES video_files(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK (kind IN ('video', 'audio', 'subtitle')),
    -- Its number among the file's streams, as ffmpeg counts them.
    stream_index INTEGER CHECK (stream_index >= 0),
    -- The subtitle file beside the video, for a track that is one.
    file_path TEXT,
    -- As ffmpeg names it, such as hevc.
    codec TEXT NOT NULL,
    profile TEXT,
    -- Two letters for a language the server knows, else as the file has it.
    language TEXT,
    title TEXT,
    width INTEGER CHECK (width > 0),
    height INTEGER CHECK (height > 0),
    frame_rate REAL CHECK (frame_rate > 0),
    interlaced INTEGER NOT NULL DEFAULT 0 CHECK (interlaced IN (0, 1)),
    hdr TEXT CHECK (hdr IN ('hdr10', 'hlg')),
    dolby_vision_profile INTEGER,
    -- What a device without Dolby Vision sees of it: 0 nothing, 1 HDR10, 2 SDR, 4 HLG.
    dolby_vision_compatibility INTEGER,
    channels INTEGER CHECK (channels > 0),
    is_default INTEGER NOT NULL CHECK (is_default IN (0, 1)),
    is_forced INTEGER NOT NULL CHECK (is_forced IN (0, 1)),
    is_hearing_impaired INTEGER NOT NULL CHECK (is_hearing_impaired IN (0, 1)),
    CHECK ((stream_index IS NULL) <> (file_path IS NULL)),
    CHECK (file_path IS NULL OR kind = 'subtitle'),
    UNIQUE (file_id, stream_index),
    UNIQUE (file_id, file_path)
);

CREATE TABLE video_chapters (
    file_id INTEGER NOT NULL REFERENCES video_files(id) ON DELETE CASCADE,
    position INTEGER NOT NULL CHECK (position >= 0),
    start_ms INTEGER NOT NULL CHECK (start_ms >= 0),
    title TEXT,
    PRIMARY KEY (file_id, position)
);
