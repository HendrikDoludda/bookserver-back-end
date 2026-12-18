use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
    time::SystemTime,
};

use axum::{
    body::Body,
    extract::State,
    http::{header, Request, Response, StatusCode},
    response::IntoResponse,
    Json,
};

use crate::{
    audio_tracks,
    book_pages::{self, PageContent},
    book_tracks,
    data_models::books_model::{
        BookChanges, BookDetails, BookListQuery, BookSummary, BookTracks, ChapterChanges,
        CheckpointChanges, FoundSeries, LibraryChanges, LibraryCoverChoice, LibraryOverview,
        LibrarySeries, LibrarySummary, NewChapter, NewCheckpoint, NewLibrary, PageSummary,
        ProgressChange, ReadingModeChange, ReadingModeSetting, ScoreChange, SearchQuery,
        SearchResults, SeriesBook, SeriesChanges, SeriesCoverChoice, SeriesDetails,
        SeriesListQuery, SeriesListing, SeriesMerge, SeriesScores, SeriesSummary, StartedBook,
    },
    database_related_scripts::{db_reading_modes, db_reading_progress},
    db::{convert_system_time_to_unix_time, Database},
    error_types::{AppErrors, DatabaseError, PageError, TrackError},
    models::{
        BookChapter, BookMetadata, BookSeriesMetadata, Checkpoint, DatabaseTypes, LibraryMetadata,
        ReadingProgress, WithId,
    },
    routes::{
        book_chapters, book_management, browse, checkpoints, covers::CoverKind, library_management,
        plan_to_read, reading_modes, reading_progress, search, series_scores, served_files,
    },
    scanner::cover_image_retriever::Covers,
    stream_reader::serve_file,
};

use super::extractors::{AdminSession, AuthSession, JsonBody, PathParams, QueryParams};

// === Library, series & book handlers =========================================

/// Return every library with its number of series and of books, how many of those books the
/// calling user finished, and the mode they chose for its series, each paired with its row id.
pub async fn get_libraries(
    session: AuthSession,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<WithId<LibraryOverview>>>, AppErrors> {
    let user_id = session.0.user_id;
    let libraries = db
        .read(move |conn| {
            let libraries = Database::get_all_entries_with_connection::<LibraryMetadata>(conn)?;
            let series_counts = Database::count_series_per_library_with_connection(conn)?;
            let book_counts = Database::count_books_per_library_with_connection(conn)?;
            let finished_counts = db_reading_progress::finished_per_library(conn, user_id)?;
            let modes = db_reading_modes::library_modes(conn, user_id)?;
            let count = |counts: &HashMap<i64, i64>, id| counts.get(&id).copied().unwrap_or(0);
            Ok(libraries
                .into_iter()
                .map(|library| WithId {
                    id: library.id,
                    data: LibraryOverview {
                        book_count: count(&book_counts, library.id),
                        finished_count: count(&finished_counts, library.id),
                        reading_mode: modes.get(&library.id).copied(),
                        library: LibrarySummary::new(
                            library.data,
                            count(&series_counts, library.id),
                        ),
                    },
                })
                .collect::<Vec<_>>())
        })
        .await?;
    Ok(Json(libraries))
}

/// `GET /api/v1/libraries/{id}/series?sort=&direction=&limit=&offset=`: the library's series, each
/// with its number of books, how many of them the calling user finished, its matched entry's score
/// and its initial, each with its row id — by name unless `sort` is `added`, `year`, `books` or
/// `score`, `direction` `asc` or `desc`, every one unless `limit` asks for a page.
pub async fn get_series_in_library(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(library_id): PathParams<i64>,
    QueryParams(query): QueryParams<SeriesListQuery>,
) -> Result<Json<Vec<WithId<LibrarySeries>>>, AppErrors> {
    Ok(Json(
        browse::series_of_library(db, session.0.user_id, library_id, query).await?,
    ))
}

/// `GET /api/v1/series/{id}`: the series, how many of its books the calling user finished, its
/// matched entry's score, its books' authors and tags, and the initial and folded name a library's
/// series list files and sorts it by; 404 `not_found` for an unknown id.
pub async fn get_series(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(series_id): PathParams<i64>,
) -> Result<Json<WithId<SeriesDetails>>, AppErrors> {
    let details = browse::series_details(db, session.0.user_id, series_id).await?;
    Ok(Json(WithId {
        id: series_id,
        data: details,
    }))
}

/// `GET /api/v1/libraries/{id}/tags`: the tags of the library's books, each once whatever its case,
/// for filtering its series by.
pub async fn get_library_tags(
    _session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(library_id): PathParams<i64>,
) -> Result<Json<Vec<String>>, AppErrors> {
    Ok(Json(browse::tags_of_library(db, library_id).await?))
}

/// `GET /api/v1/libraries/{id}/authors`: the authors of the library's books, one name each and
/// once whatever its case, for filtering its series by.
pub async fn get_library_authors(
    _session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(library_id): PathParams<i64>,
) -> Result<Json<Vec<String>>, AppErrors> {
    Ok(Json(browse::authors_of_library(db, library_id).await?))
}

/// `GET /api/v1/series/{id}/books?sort=&direction=&limit=&offset=`: the series' books, with the
/// calling user's progress in each, each with its row id — in reading order unless `sort` is
/// `title` or `added`, `direction` `asc` or `desc`, every one unless `limit` asks for a page.
pub async fn get_series_children(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(series_id): PathParams<i64>,
    QueryParams(query): QueryParams<BookListQuery>,
) -> Result<Json<Vec<WithId<SeriesBook>>>, AppErrors> {
    Ok(Json(
        browse::books_of_series(db, session.0.user_id, series_id, query).await?,
    ))
}

/// `GET /api/v1/books/{id}/next`: the book after this one in its series' reading order, as
/// `GET /api/v1/series/{id}/books` lists it with the calling user's progress — `null` for a
/// series' last book and for a book in no series.
pub async fn get_next_book(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(book_id): PathParams<i64>,
) -> Result<Json<Option<WithId<SeriesBook>>>, AppErrors> {
    Ok(Json(
        browse::next_book(db, session.0.user_id, book_id).await?,
    ))
}

/// `GET /api/v1/series/{id}/current_book`: the book of the series the calling user is on, as
/// `GET /api/v1/series/{id}/books` lists it with their progress — `null` for a series without
/// books.
pub async fn get_current_book(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(series_id): PathParams<i64>,
) -> Result<Json<Option<WithId<SeriesBook>>>, AppErrors> {
    Ok(Json(
        browse::current_book(db, session.0.user_id, series_id).await?,
    ))
}

/// Stream a book's file, with HTTP range support.
pub async fn request_file(
    _session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    request: Request<Body>,
) -> Result<Response<Body>, AppErrors> {
    // TODO: also serve partial books.
    let book = served_files::book_file(db, id).await?;
    Ok(serve_file(&book.path, audio_tracks::media_type(&book.path), request).await)
}

/// List the pages of an image-folder or CBZ book, numbered from 1, each with its size.
pub async fn get_pages(
    _session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
) -> Result<Json<Vec<PageSummary>>, AppErrors> {
    let book = served_files::book_file(db, id).await?;
    let sizes = blocking(PageError::TaskFailed, move || {
        book_pages::page_sizes(&book.format, &book.path)
    })
    .await?;
    Ok(Json(
        sizes
            .into_iter()
            .zip(1..)
            .map(|(size, number)| PageSummary {
                number,
                width: size.map(|size| size.width),
                height: size.map(|size| size.height),
            })
            .collect(),
    ))
}

/// Serve one page of an image-folder or CBZ book; pages are numbered from 1.
pub async fn get_page(
    _session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams((id, number)): PathParams<(i64, usize)>,
    request: Request<Body>,
) -> Result<Response<Body>, AppErrors> {
    let book = served_files::book_file(db, id).await?;
    let page = blocking(PageError::TaskFailed, move || {
        book_pages::page(&book.format, &book.path, number, book_pages::MAX_PAGE_BYTES)
    })
    .await?;
    Ok(match page {
        PageContent::File(path) => serve_file(&path, None, request).await,
        PageContent::Bytes { bytes, media_type } => {
            ([(header::CONTENT_TYPE, media_type)], bytes).into_response()
        }
    })
}

/// List an audio book's tracks, numbered from 1, each with its length, and the chapters they mark.
pub async fn get_tracks(
    _session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
) -> Result<Json<BookTracks>, AppErrors> {
    let book = served_files::book_file(db, id).await?;
    Ok(Json(
        blocking(TrackError::TaskFailed, move || {
            book_tracks::listing(&book.format, &book.path)
        })
        .await?,
    ))
}

/// Serve one track of an audio book, as its audio media type; tracks are numbered from 1.
pub async fn get_track(
    _session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams((id, number)): PathParams<(i64, usize)>,
    request: Request<Body>,
) -> Result<Response<Body>, AppErrors> {
    let book = served_files::book_file(db, id).await?;
    let track = blocking(TrackError::TaskFailed, move || {
        book_tracks::track(&book.format, &book.path, number)
    })
    .await?;
    Ok(serve_file(&track, audio_tracks::media_type(&track), request).await)
}

/// Return a single book's metadata, and the mode the calling user opens it in, without streaming
/// the file itself.
pub async fn retrieve_metadata(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
) -> Result<Json<BookDetails>, AppErrors> {
    // TODO: return metadata for every metadata type, not just books.
    let user_id = session.0.user_id;
    let details = db
        .read(move |conn| browse::book_details(conn, user_id, id))
        .await?;
    Ok(Json(details))
}

/// `PATCH /api/v1/books/{id}` with any of `{"display_title", "authors", "description", "tags",
/// "volume_number", "chapter_number"}`: answers the book as `GET /api/v1/books/{id}` does.
pub async fn update_book(
    admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    JsonBody(changes): JsonBody<BookChanges>,
) -> Result<Json<BookDetails>, AppErrors> {
    Ok(Json(
        book_management::change_book(db, admin.0.user_id, id, changes).await?,
    ))
}

/// `GET /api/v1/books/{id}/chapters`: the chapters added to the book by hand, by page, each with
/// its id. 404 for an unknown book.
pub async fn list_chapters(
    _session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
) -> Result<Json<Vec<WithId<BookChapter>>>, AppErrors> {
    Ok(Json(book_chapters::chapters_of(db, id).await?))
}

/// `POST /api/v1/books/{id}/chapters` with `{"name", "page"}`, the page counted from 0: answers
/// 201 with the chapter. 400 `invalid_name` or `invalid_chapter_page`; 404 for an unknown book.
pub async fn add_chapter(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    JsonBody(new): JsonBody<NewChapter>,
) -> Result<(StatusCode, Json<WithId<BookChapter>>), AppErrors> {
    let chapter = book_chapters::add_chapter(db, id, new).await?;
    Ok((StatusCode::CREATED, Json(chapter)))
}

/// `PATCH /api/v1/chapters/{id}` with `{"name"?, "page"?}`: answers the changed chapter. 400
/// `invalid_request` for neither field, else as the `POST` refuses them; 404 for an unknown
/// chapter.
pub async fn update_chapter(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    JsonBody(changes): JsonBody<ChapterChanges>,
) -> Result<Json<WithId<BookChapter>>, AppErrors> {
    Ok(Json(book_chapters::change_chapter(db, id, changes).await?))
}

/// `DELETE /api/v1/chapters/{id}`: 204, or 404 for an unknown chapter.
pub async fn delete_chapter(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
) -> Result<StatusCode, AppErrors> {
    book_chapters::remove_chapter(db, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/series/{id}/checkpoints`: the checkpoints in the series' volumes, in the order
/// `GET /api/v1/series/{id}/books` lists the volumes, each volume's by place, each with its id and
/// its arc's. 404 for an unknown series.
pub async fn list_checkpoints(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
) -> Result<Json<Vec<WithId<Checkpoint>>>, AppErrors> {
    Ok(Json(
        checkpoints::checkpoints_of_series(db, session.0.user_id, id).await?,
    ))
}

/// `POST /api/v1/books/{id}/checkpoints` with `{"name", "description"?, "position", "total"?,
/// "parent_id"?}`: answers 201 with the checkpoint. 400 `invalid_name`,
/// `invalid_checkpoint_description`, `invalid_checkpoint_position` or `invalid_checkpoint_parent`;
/// 404 for an unknown book.
pub async fn add_checkpoint(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    JsonBody(new): JsonBody<NewCheckpoint>,
) -> Result<(StatusCode, Json<WithId<Checkpoint>>), AppErrors> {
    let checkpoint = checkpoints::add_checkpoint(db, id, new).await?;
    Ok((StatusCode::CREATED, Json(checkpoint)))
}

/// `PATCH /api/v1/checkpoints/{id}` with `{"name"?, "description"?, "position"?, "total"?,
/// "parent_id"?}`, `null` clearing the description or the arc: answers the changed checkpoint. 400
/// `invalid_request` for no field or a `total` without `position`, else as the `POST` refuses
/// them; 404 for an unknown checkpoint.
pub async fn update_checkpoint(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    JsonBody(changes): JsonBody<CheckpointChanges>,
) -> Result<Json<WithId<Checkpoint>>, AppErrors> {
    Ok(Json(checkpoints::change_checkpoint(db, id, changes).await?))
}

/// `DELETE /api/v1/checkpoints/{id}`: 204, the sub-arcs of an arc removed with it; 404 for an
/// unknown checkpoint.
pub async fn delete_checkpoint(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
) -> Result<StatusCode, AppErrors> {
    checkpoints::remove_checkpoint(db, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/search?query=`: the series and the books the words of `query` find for the calling
/// user, at most 50 of each, best first. 400 `invalid_request` for a query of no or more than 200
/// characters once trimmed.
pub async fn search_catalog(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    QueryParams(query): QueryParams<SearchQuery>,
) -> Result<Json<SearchResults>, AppErrors> {
    Ok(Json(
        search::search(db, session.0.user_id, &query.query).await?,
    ))
}

/// `GET /api/v1/books/started`: the books the calling user started and hasn't finished, the most
/// recently read first, each with its series' name and their progress in it.
pub async fn started_books(
    session: AuthSession,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<WithId<StartedBook>>>, AppErrors> {
    let user_id = session.0.user_id;
    let (books, series, progress) = db
        .read(move |conn| {
            let started = db_reading_progress::started(conn, user_id)?;
            let ids: Vec<i64> = started.iter().map(|(id, _)| *id).collect();
            let books = Database::get_entries_batch_with_connection::<BookMetadata>(conn, &ids)?;
            let series_ids: Vec<i64> = books
                .iter()
                .filter_map(|book| book.data.series)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            let series = Database::get_entries_batch_with_connection::<BookSeriesMetadata>(
                conn,
                &series_ids,
            )?;
            Ok((books, series, started))
        })
        .await?;

    let names: HashMap<i64, String> = series
        .into_iter()
        .map(|one| (one.id, one.data.name))
        .collect();
    let progress: HashMap<i64, ReadingProgress> = progress.into_iter().collect();
    Ok(Json(
        books
            .into_iter()
            .map(|book| WithId {
                id: book.id,
                data: StartedBook {
                    series_name: book.data.series.and_then(|id| names.get(&id).cloned()),
                    progress: progress.get(&book.id).copied().unwrap_or_default(),
                    book: BookSummary::from(book.data),
                },
            })
            .collect(),
    ))
}

/// `GET /api/v1/books/{id}/progress`: the calling user's progress in the book.
pub async fn get_progress(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
) -> Result<Json<ReadingProgress>, AppErrors> {
    Ok(Json(
        reading_progress::progress_of(db, session.0.user_id, id).await?,
    ))
}

/// `PATCH /api/v1/books/{id}/progress` with `{"position"?, "total"?, "finished"?, "read_at"?}`:
/// changes the calling user's progress in the book and answers it as stored.
pub async fn save_progress(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    JsonBody(change): JsonBody<ProgressChange>,
) -> Result<Json<ReadingProgress>, AppErrors> {
    let now = convert_system_time_to_unix_time(SystemTime::now());
    Ok(Json(
        reading_progress::save_progress(db, session.0.user_id, id, change, now).await?,
    ))
}

/// `PUT /api/v1/series/{id}/reading_mode`: the calling user's mode for every book of the series;
/// answers it as stored.
pub async fn set_reading_mode(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(series_id): PathParams<i64>,
    JsonBody(change): JsonBody<ReadingModeChange>,
) -> Result<Json<ReadingModeSetting>, AppErrors> {
    let mode = reading_modes::set_mode(db, session.0.user_id, series_id, &change.mode).await?;
    Ok(Json(ReadingModeSetting { mode }))
}

/// `PUT /api/v1/libraries/{id}/reading_mode`: the calling user's mode for every series of the
/// library they chose none for; answers it as stored.
pub async fn set_library_reading_mode(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(library_id): PathParams<i64>,
    JsonBody(change): JsonBody<ReadingModeChange>,
) -> Result<Json<ReadingModeSetting>, AppErrors> {
    let mode =
        reading_modes::set_library_mode(db, session.0.user_id, library_id, &change.mode).await?;
    Ok(Json(ReadingModeSetting { mode }))
}

/// `DELETE /api/v1/libraries/{id}/reading_mode`: the calling user's mode for the library is gone,
/// also when they had none.
pub async fn clear_library_reading_mode(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(library_id): PathParams<i64>,
) -> Result<StatusCode, AppErrors> {
    reading_modes::clear_library_mode(db, session.0.user_id, library_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/series/planned`: the series on the calling user's plan to read that are in a
/// library, the last added first, each as `GET /api/v1/search` finds a series.
pub async fn planned_series(
    session: AuthSession,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<WithId<FoundSeries>>>, AppErrors> {
    Ok(Json(
        plan_to_read::planned_series(db, session.0.user_id).await?,
    ))
}

/// `PUT /api/v1/series/{id}/planned`: the series is on the calling user's plan to read.
pub async fn plan_series(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
) -> Result<StatusCode, AppErrors> {
    let now = convert_system_time_to_unix_time(SystemTime::now());
    plan_to_read::plan(db, session.0.user_id, id, now).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/v1/series/{id}/planned`: the series is off the calling user's plan to read.
pub async fn unplan_series(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
) -> Result<StatusCode, AppErrors> {
    plan_to_read::unplan(db, session.0.user_id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /api/v1/series/{id}/my_score` with `{"score"}`, 1 to 10: the calling user's own score for
/// the series; answers its scores as `GET /api/v1/series/{id}` does.
pub async fn set_series_score(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    JsonBody(change): JsonBody<ScoreChange>,
) -> Result<Json<SeriesScores>, AppErrors> {
    Ok(Json(
        series_scores::set_score(db, session.0.user_id, id, change.score).await?,
    ))
}

/// `DELETE /api/v1/series/{id}/my_score`: the calling user's score is off the series; answers its
/// scores as `GET /api/v1/series/{id}` does.
pub async fn remove_series_score(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
) -> Result<Json<SeriesScores>, AppErrors> {
    Ok(Json(
        series_scores::remove_score(db, session.0.user_id, id).await?,
    ))
}

/// Serve the cover a book, a series or a library shows: `kind` is `book`, `series` or `library`.
pub async fn get_cover(
    _session: AuthSession,
    State(db): State<Arc<Database>>,
    State(cover_files): State<Covers>,
    PathParams((kind, id)): PathParams<(CoverKind, i64)>,
    request: Request<Body>,
) -> Result<Response<Body>, AppErrors> {
    let path = served_files::cover_file(db, &cover_files, kind, id).await?;
    Ok(serve_file(&path, None, request).await)
}

/// `POST /api/v1/libraries` with `{"name", "library_type", "description"?}`: answers 201 and the
/// new library.
pub async fn add_library(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    JsonBody(new): JsonBody<NewLibrary>,
) -> Result<(StatusCode, Json<WithId<LibrarySummary>>), AppErrors> {
    let library = library_management::create_library(db, new).await?;
    Ok((StatusCode::CREATED, Json(library)))
}

/// `PATCH /api/v1/libraries/{id}` with `{"name"?, "library_type"?, "description"?,
/// "adult_metadata"?, "metadata_provider"?}`: answers the changed library. 400
/// `invalid_metadata_provider` for a provider its type lacks.
pub async fn update_library(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    JsonBody(changes): JsonBody<LibraryChanges>,
) -> Result<Json<WithId<LibrarySummary>>, AppErrors> {
    Ok(Json(
        library_management::change_library(db, id, changes).await?,
    ))
}

/// `GET /api/v1/series`: every series by name, to choose a library's series from.
pub async fn list_series(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<WithId<SeriesListing>>>, AppErrors> {
    Ok(Json(library_management::all_series(db).await?))
}

/// `PUT /api/v1/libraries/{id}/series/{series_id}`: the library holds the series.
pub async fn add_series_to_library(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams((library_id, series_id)): PathParams<(i64, i64)>,
) -> Result<StatusCode, AppErrors> {
    library_management::add_series(db, library_id, series_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/v1/libraries/{id}/series/{series_id}`: the library no longer holds the series;
/// the series and its books stay.
pub async fn remove_series_from_library(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams((library_id, series_id)): PathParams<(i64, i64)>,
) -> Result<StatusCode, AppErrors> {
    library_management::remove_series(db, library_id, series_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PATCH /api/v1/series/{id}` with `{"name"?, "description"?, "start_release_year"?,
/// "end_release_year"?}`: answers the changed series.
pub async fn update_series(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    JsonBody(changes): JsonBody<SeriesChanges>,
) -> Result<Json<WithId<SeriesSummary>>, AppErrors> {
    Ok(Json(
        library_management::change_series(db, id, changes).await?,
    ))
}

/// `POST /api/v1/series/{id}/merges` with `{"series_id"}`: merges that series into this one and
/// answers this one as `PATCH /api/v1/series/{id}` does; 400 `invalid_request` for itself.
pub async fn merge_series(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    JsonBody(merge): JsonBody<SeriesMerge>,
) -> Result<Json<WithId<SeriesSummary>>, AppErrors> {
    Ok(Json(
        library_management::merge_series(db, id, merge.series_id).await?,
    ))
}

/// `DELETE /api/v1/series/{id}`: only a series without books; 409 `series_not_empty` otherwise.
pub async fn delete_series(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
) -> Result<StatusCode, AppErrors> {
    library_management::delete_series(db, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /api/v1/series/{id}/cover` with `{"book_id"}`: the series shows that book's cover.
pub async fn choose_series_cover(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    JsonBody(choice): JsonBody<SeriesCoverChoice>,
) -> Result<StatusCode, AppErrors> {
    library_management::choose_series_cover(db, id, choice.book_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/v1/series/{id}/cover`: the series shows its automatic cover again.
pub async fn reset_series_cover(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
) -> Result<StatusCode, AppErrors> {
    library_management::reset_series_cover(db, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /api/v1/libraries/{id}/cover` with `{"series_id"}`: the library shows the cover that
/// series shows now.
pub async fn choose_library_cover(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
    JsonBody(choice): JsonBody<LibraryCoverChoice>,
) -> Result<StatusCode, AppErrors> {
    library_management::choose_library_cover(db, id, choice.series_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/v1/libraries/{id}/cover`: the library shows its automatic cover again.
pub async fn reset_library_cover(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
) -> Result<StatusCode, AppErrors> {
    library_management::reset_library_cover(db, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Delete a library row by id; 404 when no library has it.
pub async fn delete_library(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
) -> Result<StatusCode, AppErrors> {
    let deleted = db
        .transact(move |conn| {
            Ok(Database::remove_entry_with_connection(
                conn,
                DatabaseTypes::Library,
                id,
            )?)
        })
        .await?;
    if deleted == 0 {
        return Err(DatabaseError::EntryNotFound.into());
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Runs a book's file or archive reading on Tokio's blocking pool; `failed` when the task doesn't
/// finish.
async fn blocking<T, E, F>(failed: E, work: F) -> Result<T, AppErrors>
where
    F: FnOnce() -> Result<T, E> + Send + 'static,
    T: Send + 'static,
    E: Into<AppErrors> + Send + 'static,
{
    match tokio::task::spawn_blocking(work).await {
        Ok(done) => done.map_err(Into::into),
        Err(_) => Err(failed.into()),
    }
}
