-- Music's search index: each artist's name, each album's title, and each track's title with its
-- artists' names. Contentless, so each row holds only its words, under its row's id; triggers keep
-- it in step with every write.
CREATE VIRTUAL TABLE music_artists_fts USING fts5(
    name,
    content = '', contentless_delete = 1,
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);

CREATE VIRTUAL TABLE music_albums_fts USING fts5(
    title,
    content = '', contentless_delete = 1,
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);

CREATE VIRTUAL TABLE music_tracks_fts USING fts5(
    title, artists,
    content = '', contentless_delete = 1,
    tokenize = 'unicode61 remove_diacritics 2',
    prefix = '2 3'
);

-- What the index holds of a track: its title, and its artists' names.
CREATE VIEW music_tracks_search_text AS
SELECT tracks.id,
       tracks.title,
       (SELECT group_concat(artists.name, ' ')
        FROM music_track_artists AS links
        JOIN music_artists AS artists ON artists.id = links.artist_id
        WHERE links.track_id = tracks.id) AS artists
FROM music_tracks AS tracks;

CREATE TRIGGER music_artists_search_insert AFTER INSERT ON music_artists
BEGIN
    INSERT INTO music_artists_fts (rowid, name) VALUES (new.id, new.name);
END;

-- A renamed artist's tracks are found by the new name.
CREATE TRIGGER music_artists_search_update AFTER UPDATE OF name ON music_artists
BEGIN
    DELETE FROM music_artists_fts WHERE rowid = old.id;
    INSERT INTO music_artists_fts (rowid, name) VALUES (new.id, new.name);
    DELETE FROM music_tracks_fts
    WHERE rowid IN (SELECT track_id FROM music_track_artists WHERE artist_id = new.id);
    INSERT INTO music_tracks_fts (rowid, title, artists)
    SELECT * FROM music_tracks_search_text
    WHERE id IN (SELECT track_id FROM music_track_artists WHERE artist_id = new.id);
END;

CREATE TRIGGER music_artists_search_delete AFTER DELETE ON music_artists
BEGIN
    DELETE FROM music_artists_fts WHERE rowid = old.id;
END;

CREATE TRIGGER music_albums_search_insert AFTER INSERT ON music_albums
BEGIN
    INSERT INTO music_albums_fts (rowid, title) VALUES (new.id, new.title);
END;

CREATE TRIGGER music_albums_search_update AFTER UPDATE OF title ON music_albums
BEGIN
    DELETE FROM music_albums_fts WHERE rowid = old.id;
    INSERT INTO music_albums_fts (rowid, title) VALUES (new.id, new.title);
END;

CREATE TRIGGER music_albums_search_delete AFTER DELETE ON music_albums
BEGIN
    DELETE FROM music_albums_fts WHERE rowid = old.id;
END;

CREATE TRIGGER music_tracks_search_insert AFTER INSERT ON music_tracks
BEGIN
    INSERT INTO music_tracks_fts (rowid, title, artists)
    SELECT * FROM music_tracks_search_text WHERE id = new.id;
END;

CREATE TRIGGER music_tracks_search_update AFTER UPDATE OF title ON music_tracks
BEGIN
    DELETE FROM music_tracks_fts WHERE rowid = old.id;
    INSERT INTO music_tracks_fts (rowid, title, artists)
    SELECT * FROM music_tracks_search_text WHERE id = new.id;
END;

CREATE TRIGGER music_tracks_search_delete AFTER DELETE ON music_tracks
BEGIN
    DELETE FROM music_tracks_fts WHERE rowid = old.id;
END;

-- A track's artists change as rows of their own; the view finds no track already deleted.
CREATE TRIGGER music_track_artists_search_insert AFTER INSERT ON music_track_artists
BEGIN
    DELETE FROM music_tracks_fts WHERE rowid = new.track_id;
    INSERT INTO music_tracks_fts (rowid, title, artists)
    SELECT * FROM music_tracks_search_text WHERE id = new.track_id;
END;

CREATE TRIGGER music_track_artists_search_delete AFTER DELETE ON music_track_artists
BEGIN
    DELETE FROM music_tracks_fts WHERE rowid = old.track_id;
    INSERT INTO music_tracks_fts (rowid, title, artists)
    SELECT * FROM music_tracks_search_text WHERE id = old.track_id;
END;

INSERT INTO music_artists_fts (rowid, name) SELECT id, name FROM music_artists;

INSERT INTO music_albums_fts (rowid, title) SELECT id, title FROM music_albums;

INSERT INTO music_tracks_fts (rowid, title, artists) SELECT * FROM music_tracks_search_text;
