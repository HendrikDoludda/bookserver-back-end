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
    book_errors::{PageError, TrackError},
    book_models::{
        BookChapter, BookMetadata, BookSeriesMetadata, Checkpoint, PdfAnnotation, ReadingProgress,
    },
    book_pages::{self, PageContent},
    book_tracks,
    data_models::books_model::{
        BookChanges, BookDetails, BookListQuery, BookSummary, BookTracks, ChapterChanges,
        CheckpointChanges, FoundSeries, LibraryCoverChoice, LibrarySeries, NewChapter,
        NewCheckpoint, NewPdfAnnotation, PageSummary, PdfAnnotationChange, ProgressChange,
        ReadingModeChange, ReadingModeSetting, ScoreChange, SearchQuery, SearchResults, SeriesBook,
        SeriesChanges, SeriesCoverChoice, SeriesDetails, SeriesListQuery, SeriesListing,
        SeriesMerge, SeriesScores, SeriesSummary, StartedBook,
    },
    data_models::goal_model::{Goal, GoalPeriod, GoalTarget, GoalsQuery},
    data_models::statistics_model::{ReadingSessions, Statistics, StatisticsQuery},
    database_related_scripts::db_reading_progress,
    routes::{
        book_chapters, book_management, browse, checkpoints, library_management, pdf_annotations,
        plan_to_read, reading_goals, reading_history, reading_modes, reading_progress, search,
        series_scores, served_files,
    },
};
use bookserver_core::{
    db::{convert_system_time_to_unix_time, Database},
    error_types::AppErrors,
    models::WithId,
    scanner::cover_image_retriever::Covers,
    stream_reader::serve_file,
};

use super::readers::{AnnotationOwner, BookReader, CoverReader, SeriesReader};
use bookserver_core::routes::api_caller::extractors::{
    AdminSession, AuthSession, JsonBody, LibraryReader, PathParams, QueryParams,
};

// === Library, series & book handlers =========================================

/// `GET /api/v1/libraries/{id}/series?sort=&direction=&limit=&offset=`: the library's series, each
/// with its number of books, how many of them the calling user finished, its matched entry's score
/// and its initial, each with its row id — by name unless `sort` is `added`, `year`, `books` or
/// `score`, `direction` `asc` or `desc`, every one unless `limit` asks for a page.
pub async fn get_series_in_library(
    LibraryReader {
        user_id,
        id: library_id,
    }: LibraryReader,
    State(db): State<Arc<Database>>,
    QueryParams(query): QueryParams<SeriesListQuery>,
) -> Result<Json<Vec<WithId<LibrarySeries>>>, AppErrors> {
    library_management::books_library(Arc::clone(&db), library_id).await?;
    Ok(Json(
        browse::series_of_library(db, user_id, library_id, query).await?,
    ))
}

/// `GET /api/v1/series/{id}`: the series, how many of its books the calling user finished, its
/// matched entry's score, its books' authors and tags, and the initial and folded name a library's
/// series list files and sorts it by; 404 `not_found` for an unknown id.
pub async fn get_series(
    SeriesReader {
        user_id,
        id: series_id,
    }: SeriesReader,
    State(db): State<Arc<Database>>,
) -> Result<Json<WithId<SeriesDetails>>, AppErrors> {
    let details = browse::series_details(db, user_id, series_id).await?;
    Ok(Json(WithId {
        id: series_id,
        data: details,
    }))
}

/// `GET /api/v1/libraries/{id}/tags`: the tags of the library's books, each once whatever its case,
/// for filtering its series by.
pub async fn get_library_tags(
    LibraryReader { id: library_id, .. }: LibraryReader,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<String>>, AppErrors> {
    library_management::books_library(Arc::clone(&db), library_id).await?;
    Ok(Json(browse::tags_of_library(db, library_id).await?))
}

/// `GET /api/v1/libraries/{id}/authors`: the authors of the library's books, one name each and
/// once whatever its case, for filtering its series by.
pub async fn get_library_authors(
    LibraryReader { id: library_id, .. }: LibraryReader,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<String>>, AppErrors> {
    library_management::books_library(Arc::clone(&db), library_id).await?;
    Ok(Json(browse::authors_of_library(db, library_id).await?))
}

/// `GET /api/v1/series/{id}/books?sort=&direction=&limit=&offset=`: the series' books, with the
/// calling user's progress in each, each with its row id — in reading order unless `sort` is
/// `title` or `added`, `direction` `asc` or `desc`, every one unless `limit` asks for a page.
pub async fn get_series_children(
    SeriesReader {
        user_id,
        id: series_id,
    }: SeriesReader,
    State(db): State<Arc<Database>>,
    QueryParams(query): QueryParams<BookListQuery>,
) -> Result<Json<Vec<WithId<SeriesBook>>>, AppErrors> {
    Ok(Json(
        browse::books_of_series(db, user_id, series_id, query).await?,
    ))
}

/// `GET /api/v1/books/{id}/next`: the book after this one in its series' reading order, as
/// `GET /api/v1/series/{id}/books` lists it with the calling user's progress — `null` for a
/// series' last book and for a book in no series.
pub async fn get_next_book(
    BookReader {
        user_id,
        id: book_id,
    }: BookReader,
    State(db): State<Arc<Database>>,
) -> Result<Json<Option<WithId<SeriesBook>>>, AppErrors> {
    Ok(Json(browse::next_book(db, user_id, book_id).await?))
}

/// `GET /api/v1/series/{id}/current_book`: the book of the series the calling user is on, as
/// `GET /api/v1/series/{id}/books` lists it with their progress — `null` for a series without
/// books.
pub async fn get_current_book(
    SeriesReader {
        user_id,
        id: series_id,
    }: SeriesReader,
    State(db): State<Arc<Database>>,
) -> Result<Json<Option<WithId<SeriesBook>>>, AppErrors> {
    Ok(Json(browse::current_book(db, user_id, series_id).await?))
}

/// Stream a book's file, with HTTP range support.
pub async fn request_file(
    BookReader { id, .. }: BookReader,
    State(db): State<Arc<Database>>,
    request: Request<Body>,
) -> Result<Response<Body>, AppErrors> {
    // TODO: also serve partial books.
    let book = served_files::book_file(db, id).await?;
    Ok(serve_file(
        &book.path,
        bookserver_audio::media_type(&book.path),
        request,
    )
    .await)
}

/// List the pages of an image-folder or CBZ book, numbered from 1, each with its size.
pub async fn get_pages(
    BookReader { id, .. }: BookReader,
    State(db): State<Arc<Database>>,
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
    BookReader { id, .. }: BookReader,
    State(db): State<Arc<Database>>,
    PathParams((_, number)): PathParams<(i64, usize)>,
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
    BookReader { id, .. }: BookReader,
    State(db): State<Arc<Database>>,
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
    BookReader { id, .. }: BookReader,
    State(db): State<Arc<Database>>,
    PathParams((_, number)): PathParams<(i64, usize)>,
    request: Request<Body>,
) -> Result<Response<Body>, AppErrors> {
    let book = served_files::book_file(db, id).await?;
    let track = blocking(TrackError::TaskFailed, move || {
        book_tracks::track(&book.format, &book.path, number)
    })
    .await?;
    Ok(serve_file(&track, bookserver_audio::media_type(&track), request).await)
}

/// Return a single book's metadata, and the mode the calling user opens it in, without streaming
/// the file itself.
pub async fn retrieve_metadata(
    BookReader { user_id, id }: BookReader,
    State(db): State<Arc<Database>>,
) -> Result<Json<BookDetails>, AppErrors> {
    // TODO: return metadata for every metadata type, not just books.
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
    BookReader { id, .. }: BookReader,
    State(db): State<Arc<Database>>,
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
    SeriesReader { user_id, id }: SeriesReader,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<WithId<Checkpoint>>>, AppErrors> {
    Ok(Json(
        checkpoints::checkpoints_of_series(db, user_id, id).await?,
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

/// `GET /api/v1/books/{id}/annotations`: what the calling user marked in the book, by page. 404 for
/// an unknown book.
pub async fn list_annotations(
    BookReader { user_id, id }: BookReader,
    State(db): State<Arc<Database>>,
) -> Result<Json<Vec<WithId<PdfAnnotation>>>, AppErrors> {
    Ok(Json(
        pdf_annotations::annotations_of_book(db, user_id, id).await?,
    ))
}

/// `POST /api/v1/books/{id}/annotations` with `{"page", "rects", "comment"?}`: answers 201 with
/// the calling user's new annotation. 400 `invalid_annotation` or `annotation_too_long`; 404 for an
/// unknown book.
pub async fn add_annotation(
    BookReader { user_id, id }: BookReader,
    State(db): State<Arc<Database>>,
    JsonBody(new): JsonBody<NewPdfAnnotation>,
) -> Result<(StatusCode, Json<WithId<PdfAnnotation>>), AppErrors> {
    let now = convert_system_time_to_unix_time(SystemTime::now());
    let annotation = pdf_annotations::add_annotation(db, user_id, id, new, now).await?;
    Ok((StatusCode::CREATED, Json(annotation)))
}

/// `PATCH /api/v1/annotations/{id}` with `{"comment"}`, `null` leaving a plain highlight: answers
/// the changed annotation. 400 `invalid_request` without the field, or `annotation_too_long`; 404
/// for one that isn't the calling user's.
pub async fn update_annotation(
    AnnotationOwner { id }: AnnotationOwner,
    State(db): State<Arc<Database>>,
    JsonBody(change): JsonBody<PdfAnnotationChange>,
) -> Result<Json<WithId<PdfAnnotation>>, AppErrors> {
    let now = convert_system_time_to_unix_time(SystemTime::now());
    Ok(Json(
        pdf_annotations::change_annotation(db, id, change, now).await?,
    ))
}

/// `DELETE /api/v1/annotations/{id}`: 204; 404 for one that isn't the calling user's.
pub async fn delete_annotation(
    AnnotationOwner { id }: AnnotationOwner,
    State(db): State<Arc<Database>>,
) -> Result<StatusCode, AppErrors> {
    pdf_annotations::remove_annotation(db, id).await?;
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
    BookReader { user_id, id }: BookReader,
    State(db): State<Arc<Database>>,
) -> Result<Json<ReadingProgress>, AppErrors> {
    Ok(Json(reading_progress::progress_of(db, user_id, id).await?))
}

/// `PATCH /api/v1/books/{id}/progress` with `{"position"?, "total"?, "finished"?, "read_at"?,
/// "utc_offset"?, "restarted"?}`:
/// changes the calling user's progress in the book and answers it as stored.
pub async fn save_progress(
    BookReader { user_id, id }: BookReader,
    State(db): State<Arc<Database>>,
    JsonBody(change): JsonBody<ProgressChange>,
) -> Result<Json<ReadingProgress>, AppErrors> {
    let now = convert_system_time_to_unix_time(SystemTime::now());
    Ok(Json(
        reading_progress::save_progress(db, user_id, id, change, now).await?,
    ))
}

/// `POST /api/v1/reading_sessions` with `{"sessions": [{"id", "book_id", "started_at", "seconds",
/// "utc_offset"}]}`, at most 500: keeps the time the calling user spent with books.
pub async fn add_reading_sessions(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    JsonBody(sent): JsonBody<ReadingSessions>,
) -> Result<StatusCode, AppErrors> {
    let now = convert_system_time_to_unix_time(SystemTime::now());
    reading_history::keep_sessions(db, session.0.user_id, sent.sessions, now).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/v1/account/statistics?year=&utc_offset=`: the calling user's year in books.
pub async fn get_statistics(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    QueryParams(query): QueryParams<StatisticsQuery>,
) -> Result<Json<Statistics>, AppErrors> {
    let now = convert_system_time_to_unix_time(SystemTime::now());
    Ok(Json(
        reading_history::statistics(db, session.0.user_id, query, now).await?,
    ))
}

/// `GET /api/v1/account/goals?utc_offset=`: the calling user's reading goals and how far each is.
pub async fn get_goals(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    QueryParams(query): QueryParams<GoalsQuery>,
) -> Result<Json<Vec<Goal>>, AppErrors> {
    let now = convert_system_time_to_unix_time(SystemTime::now());
    Ok(Json(
        reading_goals::goals(db, session.0.user_id, query, now).await?,
    ))
}

/// `PUT /api/v1/account/goals/{period}` with `{"kind", "target"}`: the calling user's goal for
/// each `day`, `week`, `month` or `year`, in `books` or in minutes of `time`.
pub async fn set_goal(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(period): PathParams<GoalPeriod>,
    JsonBody(goal): JsonBody<GoalTarget>,
) -> Result<StatusCode, AppErrors> {
    reading_goals::set_goal(db, session.0.user_id, period, goal).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/v1/account/goals/{period}`: the calling user has no goal for it any more.
pub async fn remove_goal(
    session: AuthSession,
    State(db): State<Arc<Database>>,
    PathParams(period): PathParams<GoalPeriod>,
) -> Result<StatusCode, AppErrors> {
    reading_goals::remove_goal(db, session.0.user_id, period).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /api/v1/series/{id}/reading_mode`: the calling user's mode for every book of the series;
/// answers it as stored.
pub async fn set_reading_mode(
    SeriesReader {
        user_id,
        id: series_id,
    }: SeriesReader,
    State(db): State<Arc<Database>>,
    JsonBody(change): JsonBody<ReadingModeChange>,
) -> Result<Json<ReadingModeSetting>, AppErrors> {
    let mode = reading_modes::set_mode(db, user_id, series_id, &change.mode).await?;
    Ok(Json(ReadingModeSetting { mode }))
}

/// `PUT /api/v1/libraries/{id}/reading_mode`: the calling user's mode for every series of the
/// library they chose none for; answers it as stored.
pub async fn set_library_reading_mode(
    LibraryReader {
        user_id,
        id: library_id,
    }: LibraryReader,
    State(db): State<Arc<Database>>,
    JsonBody(change): JsonBody<ReadingModeChange>,
) -> Result<Json<ReadingModeSetting>, AppErrors> {
    library_management::books_library(Arc::clone(&db), library_id).await?;
    let mode = reading_modes::set_library_mode(db, user_id, library_id, &change.mode).await?;
    Ok(Json(ReadingModeSetting { mode }))
}

/// `DELETE /api/v1/libraries/{id}/reading_mode`: the calling user's mode for the library is gone,
/// also when they had none.
pub async fn clear_library_reading_mode(
    LibraryReader {
        user_id,
        id: library_id,
    }: LibraryReader,
    State(db): State<Arc<Database>>,
) -> Result<StatusCode, AppErrors> {
    library_management::books_library(Arc::clone(&db), library_id).await?;
    reading_modes::clear_library_mode(db, user_id, library_id).await?;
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
    SeriesReader { user_id, id }: SeriesReader,
    State(db): State<Arc<Database>>,
) -> Result<StatusCode, AppErrors> {
    let now = convert_system_time_to_unix_time(SystemTime::now());
    plan_to_read::plan(db, user_id, id, now).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/v1/series/{id}/planned`: the series is off the calling user's plan to read.
pub async fn unplan_series(
    SeriesReader { user_id, id }: SeriesReader,
    State(db): State<Arc<Database>>,
) -> Result<StatusCode, AppErrors> {
    plan_to_read::unplan(db, user_id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT /api/v1/series/{id}/my_score` with `{"score"}`, 1 to 10: the calling user's own score for
/// the series; answers its scores as `GET /api/v1/series/{id}` does.
pub async fn set_series_score(
    SeriesReader { user_id, id }: SeriesReader,
    State(db): State<Arc<Database>>,
    JsonBody(change): JsonBody<ScoreChange>,
) -> Result<Json<SeriesScores>, AppErrors> {
    Ok(Json(
        series_scores::set_score(db, user_id, id, change.score).await?,
    ))
}

/// `DELETE /api/v1/series/{id}/my_score`: the calling user's score is off the series; answers its
/// scores as `GET /api/v1/series/{id}` does.
pub async fn remove_series_score(
    SeriesReader { user_id, id }: SeriesReader,
    State(db): State<Arc<Database>>,
) -> Result<Json<SeriesScores>, AppErrors> {
    Ok(Json(series_scores::remove_score(db, user_id, id).await?))
}

/// Serve the cover a book, a series or a library shows: `kind` is `book`, `series` or `library`.
pub async fn get_cover(
    CoverReader { kind, id }: CoverReader,
    State(db): State<Arc<Database>>,
    State(cover_files): State<Covers>,
    request: Request<Body>,
) -> Result<Response<Body>, AppErrors> {
    let path = served_files::cover_file(db, &cover_files, kind, id).await?;
    Ok(serve_file(&path, None, request).await)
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
    library_management::books_library(Arc::clone(&db), library_id).await?;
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
    library_management::books_library(Arc::clone(&db), library_id).await?;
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
    library_management::books_library(Arc::clone(&db), id).await?;
    library_management::choose_library_cover(db, id, choice.series_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/v1/libraries/{id}/cover`: the library shows its automatic cover again.
pub async fn reset_library_cover(
    _admin: AdminSession,
    State(db): State<Arc<Database>>,
    PathParams(id): PathParams<i64>,
) -> Result<StatusCode, AppErrors> {
    library_management::books_library(Arc::clone(&db), id).await?;
    library_management::reset_library_cover(db, id).await?;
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

#[cfg(test)]
mod tests {
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };

    use axum::Router;

    use crate::test_support::{BookFiles, BooksDatabase};
    use bookserver_audio::test_support::{Chaptered, Silence};
    use bookserver_core::{
        routes::email_helper::Mailer,
        test_support::{authorized, call, encoded_image, json, TempDatabase, TempDir},
    };

    use crate::test_support::books_app;
    use crate::test_support::{scanned_book, scanned_series};
    use bookserver_core::test_support::logged_in;

    #[tokio::test]
    async fn a_missing_book_answers_404_json() {
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));

        let (status, _, body) =
            call(&app, authorized("GET", "/api/v1/books/999", &member, None)).await;

        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&body), serde_json::json!({ "error": "not_found" }));
    }

    #[tokio::test]
    async fn the_library_and_series_lists_load_what_the_scanner_wrote() {
        let temp = TempDatabase::open();
        let (library, series) = temp
            .db
            .setup_new_transaction(|conn| {
                // Like the scanner: no covers, descriptions or release years.
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('/books', 'books')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                conn.execute("INSERT INTO series (name) VALUES ('the long road')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                    [library, series],
                )
                .unwrap();
                Ok((library, series))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));

        let (status, _, body) =
            call(&app, authorized("GET", "/api/v1/libraries", &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!([{
                "id": library,
                "name": "/books",
                "library_type": "books",
                "description": null,
                "is_sensitive": false,
                "adult_metadata": false,
                "metadata_provider": "openlibrary",
                "series_count": 1,
                "book_count": 0,
                "finished_count": 0,
                "reading_mode": null,
            }])
        );

        let uri = format!("/api/v1/libraries/{library}/series");
        let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!([{
                "id": series,
                "name": "the long road",
                "start_release_year": null,
                "end_release_year": null,
                "book_count": 0,
                "finished_count": 0,
                "score": null,
                "initial": "T",
                "planned": false,
            }]),
            "no description: the series' own answer carries it"
        );
    }

    #[tokio::test]
    async fn the_library_and_series_lists_never_send_a_stored_cover_path() {
        let temp = TempDatabase::open();
        let library = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type, cover_image) \
                     VALUES ('manga', 'comics', '/srv/covers/manga.jpg')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO series (name, cover_image) VALUES ('berserk', '/srv/covers/b.jpg')",
                    [],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                    [library, conn.last_insert_rowid()],
                )
                .unwrap();
                Ok(library)
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));

        for uri in [
            "/api/v1/libraries".to_string(),
            format!("/api/v1/libraries/{library}/series"),
        ] {
            let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            let row = &json(&body)[0];
            assert!(row.get("cover_image").is_none(), "{uri}: {row}");
            assert!(!row.to_string().contains("/srv/covers"), "{uri}: {row}");
        }
    }

    #[tokio::test]
    async fn an_admin_creates_a_library_edits_it_and_chooses_its_series() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let berserk = scanned_series(&temp, "berserk");
        let app = books_app(temp.state(Mailer::Disabled));

        let body = serde_json::json!({
            "name": " Favourites ",
            "library_type": "comics",
            "description": "Picked by hand",
        });
        let (status, _, created) = call(
            &app,
            authorized("POST", "/api/v1/libraries", &admin, Some(body)),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let library = json(&created)["id"].as_i64().unwrap();
        assert_eq!(
            json(&created),
            serde_json::json!({
                "id": library,
                "name": "Favourites",
                "library_type": "comics",
                "description": "Picked by hand",
                "is_sensitive": false,
                "adult_metadata": false,
                "metadata_provider": "wikidata",
                "series_count": 0,
                "book_count": 0,
                "finished_count": 0,
                "reading_mode": null,
            })
        );

        let uri = format!("/api/v1/libraries/{library}");
        let body = serde_json::json!({ "library_type": "books", "description": null });
        let (status, _, changed) = call(&app, authorized("PATCH", &uri, &admin, Some(body))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&changed),
            serde_json::json!({
                "id": library,
                "name": "Favourites",
                "library_type": "books",
                "description": null,
                "is_sensitive": false,
                "adult_metadata": false,
                "metadata_provider": "openlibrary",
                "series_count": 0,
                "book_count": 0,
                "finished_count": 0,
                "reading_mode": null,
            })
        );

        let body = serde_json::json!({ "adult_metadata": true });
        let (status, _, changed) = call(&app, authorized("PATCH", &uri, &admin, Some(body))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&changed)["adult_metadata"], true);
        assert_eq!(json(&changed)["library_type"], "books", "nothing else");
        for refused in [
            serde_json::json!({ "adult_metadata": "yes" }),
            serde_json::json!({ "adult_metadata": 1 }),
        ] {
            let (status, _, answer) = call(
                &app,
                authorized("PATCH", &uri, &admin, Some(refused.clone())),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "invalid_request" })
            );
        }
        let (_, _, listed) = call(&app, authorized("GET", "/api/v1/libraries", &admin, None)).await;
        assert_eq!(
            json(&listed)[0]["adult_metadata"],
            true,
            "a refused change left it on"
        );

        for (provider, expected, answered) in [
            (
                serde_json::json!("openlibrary"),
                StatusCode::OK,
                "openlibrary",
            ),
            (serde_json::json!(null), StatusCode::OK, "openlibrary"),
            (
                serde_json::json!("anilist"),
                StatusCode::BAD_REQUEST,
                "invalid_metadata_provider",
            ),
            (
                serde_json::json!("goodreads"),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
        ] {
            let body = serde_json::json!({ "metadata_provider": provider });
            let (status, _, answer) =
                call(&app, authorized("PATCH", &uri, &admin, Some(body))).await;
            assert_eq!(status, expected, "{provider}");
            let field = if status == StatusCode::OK {
                "metadata_provider"
            } else {
                "error"
            };
            assert_eq!(json(&answer)[field], answered, "{provider}");
        }

        let membership = format!("/api/v1/libraries/{library}/series/{berserk}");
        for _ in 0..2 {
            let (status, _, body) = call(&app, authorized("PUT", &membership, &admin, None)).await;
            assert_eq!(status, StatusCode::NO_CONTENT);
            assert!(body.is_empty());
        }
        let (status, _, listed) =
            call(&app, authorized("GET", "/api/v1/series", &admin, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&listed),
            serde_json::json!([{
                "id": berserk,
                "name": "berserk",
                "description": null,
                "start_release_year": null,
                "end_release_year": null,
                "book_count": 0,
                "folded_name": "berserk",
                "library_ids": [library],
            }])
        );
        let (_, _, in_library) = call(
            &app,
            authorized("GET", &format!("{uri}/series"), &admin, None),
        )
        .await;
        assert_eq!(json(&in_library)[0]["id"], berserk);

        let (status, _, _) = call(&app, authorized("DELETE", &membership, &admin, None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (_, _, listed) = call(&app, authorized("GET", "/api/v1/series", &admin, None)).await;
        assert_eq!(json(&listed)[0]["library_ids"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn a_library_membership_of_an_unknown_series_answers_404_json() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let library = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('manga', 'comics')",
                    [],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        let app = books_app(temp.state(Mailer::Disabled));

        let uri = format!("/api/v1/libraries/{library}/series/999");
        let (status, _, answer) = call(&app, authorized("PUT", &uri, &admin, None)).await;

        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&answer), serde_json::json!({ "error": "not_found" }));
    }

    #[tokio::test]
    async fn only_an_admin_changes_series_or_library_membership_and_lists_every_series() {
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let berserk = scanned_series(&temp, "berserk");
        let library = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('manga', 'comics')",
                    [],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        let app = books_app(temp.state(Mailer::Disabled));
        let membership = format!("/api/v1/libraries/{library}/series/{berserk}");

        for (method, uri, body) in [
            ("GET", "/api/v1/series".to_string(), None),
            ("PUT", membership.clone(), None),
            ("DELETE", membership.clone(), None),
            (
                "PATCH",
                format!("/api/v1/series/{berserk}"),
                Some(serde_json::json!({ "name": "Mine" })),
            ),
            ("DELETE", format!("/api/v1/series/{berserk}"), None),
            (
                "POST",
                format!("/api/v1/series/{berserk}/merges"),
                Some(serde_json::json!({ "series_id": berserk + 1 })),
            ),
            (
                "PATCH",
                format!("/api/v1/series/{berserk}"),
                Some(serde_json::json!({ "is_sensitive": true })),
            ),
        ] {
            let (status, _, answer) = call(&app, authorized(method, &uri, &member, body)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
            assert_eq!(json(&answer), serde_json::json!({ "error": "forbidden" }));
        }

        let links: i64 = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row("SELECT COUNT(*) FROM library_elements", [], |row| {
                        row.get(0)
                    })
                    .unwrap())
            })
            .unwrap();
        assert_eq!(links, 0, "a member links nothing");
        let flagged: i64 = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT COUNT(*) FROM series WHERE is_sensitive",
                        [],
                        |row| row.get(0),
                    )
                    .unwrap())
            })
            .unwrap();
        assert_eq!(flagged, 0, "a member marks nothing sensitive");
        let series: Vec<String> = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .prepare("SELECT name FROM series")
                    .unwrap()
                    .query_map([], |row| row.get(0))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap())
            })
            .unwrap();
        assert_eq!(
            series,
            ["berserk"],
            "a member renames and deletes no series"
        );
    }

    #[tokio::test]
    async fn an_admin_edits_a_series_and_deletes_it_only_once_it_has_no_books() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let berserk = scanned_series(&temp, "berserk");
        let monster = scanned_series(&temp, "monster");
        scanned_book(&temp, berserk, "/books/Berserk v01.cbz");
        let app = books_app(temp.state(Mailer::Disabled));
        let berserk_uri = format!("/api/v1/series/{berserk}");
        let monster_uri = format!("/api/v1/series/{monster}");

        let body = serde_json::json!({ "name": "Berserk", "start_release_year": 1989 });
        let (status, _, changed) =
            call(&app, authorized("PATCH", &berserk_uri, &admin, Some(body))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&changed),
            serde_json::json!({
                "id": berserk,
                "name": "Berserk",
                "description": null,
                "start_release_year": 1989,
                "end_release_year": null,
                "book_count": 1,
            })
        );

        let body = serde_json::json!({ "end_release_year": 1980 });
        let (status, _, answer) =
            call(&app, authorized("PATCH", &berserk_uri, &admin, Some(body))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            json(&answer),
            serde_json::json!({ "error": "invalid_release_years" })
        );

        let (status, _, answer) =
            call(&app, authorized("DELETE", &berserk_uri, &admin, None)).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(
            json(&answer),
            serde_json::json!({ "error": "series_not_empty" })
        );

        let (status, _, answer) =
            call(&app, authorized("DELETE", &monster_uri, &admin, None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(answer.is_empty());
        let (status, _, answer) =
            call(&app, authorized("DELETE", &monster_uri, &admin, None)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&answer), serde_json::json!({ "error": "not_found" }));
    }

    #[tokio::test]
    async fn an_admin_edits_a_book_and_the_answers_show_what_was_set_by_hand() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let berserk = scanned_series(&temp, "berserk");
        scanned_book(&temp, berserk, "/books/Berserk v01.cbz");
        let book: i64 = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row("SELECT id FROM books", [], |row| row.get(0))
                    .unwrap())
            })
            .unwrap();
        let app = books_app(temp.state(Mailer::Disabled));
        let uri = format!("/api/v1/books/{book}");

        let body = serde_json::json!({
            "authors": ["Kentaro Miura", "Miura, Kentaro"],
            "tags": ["Dark Fantasy"],
            "volume_number": 1,
        });
        let (status, _, changed) = call(&app, authorized("PATCH", &uri, &admin, Some(body))).await;
        assert_eq!(status, StatusCode::OK);
        let (_, _, shown) = call(&app, authorized("GET", &uri, &member, None)).await;
        assert_eq!(
            json(&changed),
            json(&shown),
            "a change answers the book as GET does"
        );
        assert_eq!(json(&shown)["author"], "Kentaro Miura, Miura Kentaro");
        assert_eq!(json(&shown)["tags"], serde_json::json!(["Dark Fantasy"]));
        assert_eq!(
            json(&shown)["hand_edited"],
            serde_json::json!(["authors", "tags", "volume_number"])
        );

        let body = serde_json::json!({ "authors": null });
        let (status, _, changed) = call(&app, authorized("PATCH", &uri, &admin, Some(body))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&changed)["author"], "Unknown Author");
        assert_eq!(
            json(&changed)["hand_edited"],
            serde_json::json!(["tags", "volume_number"])
        );

        let series_uri = format!("/api/v1/series/{berserk}");
        let body = serde_json::json!({ "description": "Dark fantasy" });
        let (status, _, _) = call(&app, authorized("PATCH", &series_uri, &admin, Some(body))).await;
        assert_eq!(status, StatusCode::OK);
        let (_, _, series) = call(&app, authorized("GET", &series_uri, &member, None)).await;
        assert_eq!(
            json(&series)["hand_edited"],
            serde_json::json!(["description"])
        );

        let too_long = "x".repeat(501);
        for (uri, body, status, key) in [
            (
                uri.clone(),
                serde_json::json!({}),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                uri.clone(),
                serde_json::json!({ "volume_number": 1.5 }),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                uri.clone(),
                serde_json::json!({ "volume_number": -1 }),
                StatusCode::BAD_REQUEST,
                "invalid_book_details",
            ),
            (
                uri.clone(),
                serde_json::json!({ "display_title": too_long }),
                StatusCode::BAD_REQUEST,
                "invalid_book_details",
            ),
            (
                format!("/api/v1/books/{}", book + 100),
                serde_json::json!({ "tags": ["Seinen"] }),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
        ] {
            let (answered, _, answer) =
                call(&app, authorized("PATCH", &uri, &admin, Some(body.clone()))).await;
            assert_eq!(answered, status, "{body}");
            assert_eq!(json(&answer), serde_json::json!({ "error": key }), "{body}");
        }

        let body = serde_json::json!({ "tags": ["Seinen"] });
        let (status, _, answer) = call(&app, authorized("PATCH", &uri, &member, Some(body))).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(json(&answer), serde_json::json!({ "error": "forbidden" }));

        let (_, _, shown) = call(&app, authorized("GET", &uri, &member, None)).await;
        assert_eq!(json(&shown)["tags"], serde_json::json!(["Dark Fantasy"]));
        assert_eq!(
            json(&shown)["volume_number"],
            1,
            "a refused change stores nothing"
        );
    }

    #[tokio::test]
    async fn a_series_description_past_10_000_characters_answers_400() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let berserk = scanned_series(&temp, "berserk");
        let app = books_app(temp.state(Mailer::Disabled));

        let uri = format!("/api/v1/series/{berserk}");
        let body = serde_json::json!({ "description": "x".repeat(10_001) });
        let (status, _, answer) = call(&app, authorized("PATCH", &uri, &admin, Some(body))).await;

        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            json(&answer),
            serde_json::json!({ "error": "invalid_description" })
        );
    }

    #[tokio::test]
    async fn a_search_answers_the_series_and_the_books_it_found_as_their_lists_send_them() {
        let temp = TempDatabase::open();
        let (berserk, goblet) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('Shelf', 'books')",
                    [],
                )
                .unwrap();
                let shelf = conn.last_insert_rowid();
                let series = |name: &str| {
                    conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
                        .unwrap();
                    let id = conn.last_insert_rowid();
                    conn.execute(
                        "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                        [shelf, id],
                    )
                    .unwrap();
                    id
                };
                let berserk = series("Berserk");
                let potter = series("Harry Potter");
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, series, \
                     volume_number) VALUES ('Berserk', 'Kentaro Miura', 'cbz', 'ja', '', \
                     '/b1.cbz', ?1, 1)",
                    [berserk],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO books (title, display_title, author, format, language, tags, \
                     file_path, series, volume_number) VALUES ('Harry Potter', \
                     'Harry Potter and the Goblet of Fire', 'J. K. Rowling', 'epub', 'en', '', \
                     '/hp4.epub', ?1, 4)",
                    [potter],
                )
                .unwrap();
                Ok((berserk, conn.last_insert_rowid()))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));

        let (status, _, body) = call(
            &app,
            authorized("GET", "/api/v1/search?query=%20miura%20", &member, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!({
                "series": [{
                    "id": berserk,
                    "name": "Berserk",
                    "start_release_year": null,
                    "end_release_year": null,
                    "book_count": 1,
                    "finished_count": 0,
                    "score": null,
                    "initial": "B",
                    "planned": false,
                    "library_ids": [1],
                }],
                "books": [],
            })
        );

        let (_, _, body) = call(
            &app,
            authorized("GET", "/api/v1/search?query=goblet", &member, None),
        )
        .await;
        let answer = json(&body);
        assert_eq!(answer["series"], serde_json::json!([]));
        assert_eq!(answer["books"][0]["id"], goblet);
        assert_eq!(answer["books"][0]["series_name"], "Harry Potter");
        assert_eq!(
            answer["books"][0]["display_title"],
            "Harry Potter and the Goblet of Fire"
        );
        assert_eq!(
            answer["books"][0]["progress"],
            serde_json::json!({ "position": null, "total": null, "finished": false })
        );
    }

    #[tokio::test]
    async fn a_search_without_a_query_or_with_one_of_no_or_too_many_characters_answers_400() {
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        let too_long = format!("/api/v1/search?query={}", "x".repeat(201));

        for uri in [
            "/api/v1/search",
            "/api/v1/search?query=",
            "/api/v1/search?query=%20%20",
            too_long.as_str(),
        ] {
            let (status, _, body) = call(&app, authorized("GET", uri, &member, None)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "invalid_request" }),
                "{uri}"
            );
        }
        let (status, _, body) = call(
            &app,
            authorized("GET", "/api/v1/search?query=%3F%21", &member, None),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "signs alone are a search that finds nothing"
        );
        assert_eq!(
            json(&body),
            serde_json::json!({ "series": [], "books": [] })
        );
    }

    #[tokio::test]
    async fn an_admin_merges_a_series_into_another_over_http() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let kept = scanned_series(&temp, "Hellboy BPRD");
        let merged = scanned_series(&temp, "hellboybprd");
        scanned_book(&temp, kept, "/books/upper/v10.cbz");
        scanned_book(&temp, merged, "/books/lower/v10.cbz");
        scanned_book(&temp, merged, "/books/lower/v11.cbz");
        let app = books_app(temp.state(Mailer::Disabled));
        let merges = format!("/api/v1/series/{kept}/merges");

        let body = serde_json::json!({ "series_id": merged });
        let (status, _, answer) = call(&app, authorized("POST", &merges, &admin, Some(body))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&answer),
            serde_json::json!({
                "id": kept,
                "name": "Hellboy BPRD",
                "description": null,
                "start_release_year": null,
                "end_release_year": null,
                "book_count": 3,
            })
        );
        let (_, _, listed) = call(&app, authorized("GET", "/api/v1/series", &admin, None)).await;
        let ids: Vec<i64> = json(&listed)
            .as_array()
            .unwrap()
            .iter()
            .map(|one| one["id"].as_i64().unwrap())
            .collect();
        assert_eq!(ids, [kept], "the merged series is gone");

        for (body, status, key) in [
            (
                serde_json::json!({ "series_id": kept }),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                serde_json::json!({ "series_id": merged }),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                serde_json::json!({}),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
        ] {
            let (answered, _, answer) = call(
                &app,
                authorized("POST", &merges, &admin, Some(body.clone())),
            )
            .await;
            assert_eq!(answered, status, "{body}");
            assert_eq!(json(&answer), serde_json::json!({ "error": key }), "{body}");
        }
    }

    #[tokio::test]
    async fn each_user_saves_and_reads_back_their_own_progress_over_http() {
        let temp = TempDatabase::open();
        let bob = logged_in(&temp, "bob", "member");
        let carol = logged_in(&temp, "carol", "member");
        let berserk = scanned_series(&temp, "Berserk");
        scanned_book(&temp, berserk, "/books/Berserk v01.cbz");
        let book: i64 = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row("SELECT id FROM books", [], |row| row.get(0))
                    .unwrap())
            })
            .unwrap();
        let app = books_app(temp.state(Mailer::Disabled));
        let uri = format!("/api/v1/books/{book}/progress");
        let unread = serde_json::json!({ "position": null, "total": null, "finished": false });

        let (status, _, answer) = call(&app, authorized("GET", &uri, &bob, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&answer), unread);

        let body = serde_json::json!({ "position": 4, "total": 200 });
        let (status, _, answer) = call(&app, authorized("PATCH", &uri, &bob, Some(body))).await;
        assert_eq!(status, StatusCode::OK);
        let read = serde_json::json!({ "position": 4, "total": 200, "finished": false });
        assert_eq!(json(&answer), read);
        let (_, _, answer) = call(&app, authorized("GET", &uri, &bob, None)).await;
        assert_eq!(json(&answer), read);

        let body = serde_json::json!({ "finished": true });
        let (_, _, answer) = call(&app, authorized("PATCH", &uri, &bob, Some(body))).await;
        assert_eq!(
            json(&answer),
            serde_json::json!({ "position": 4, "total": 200, "finished": true })
        );

        let (_, _, answer) = call(&app, authorized("GET", &uri, &carol, None)).await;
        assert_eq!(json(&answer), unread, "bob's progress is his own");

        for body in [
            serde_json::json!({}),
            serde_json::json!({ "position": 4 }),
            serde_json::json!({ "position": 200, "total": 200 }),
            serde_json::json!({ "position": null, "total": null }),
            serde_json::json!({ "position": "4", "total": 200 }),
        ] {
            let (status, _, answer) =
                call(&app, authorized("PATCH", &uri, &bob, Some(body.clone()))).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "invalid_request" }),
                "{body}"
            );
        }
        let unknown = format!("/api/v1/books/{}/progress", book + 1);
        let body = serde_json::json!({ "finished": true });
        for (method, body) in [("GET", None), ("PATCH", Some(body))] {
            let (status, _, answer) = call(&app, authorized(method, &unknown, &bob, body)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method}");
            assert_eq!(json(&answer), serde_json::json!({ "error": "not_found" }));
        }
    }

    #[tokio::test]
    async fn a_place_sent_with_when_it_was_reached_replaces_only_an_older_one_over_http() {
        let temp = TempDatabase::open();
        let bob = logged_in(&temp, "bob", "member");
        let berserk = scanned_series(&temp, "Berserk");
        scanned_book(&temp, berserk, "/books/Berserk v01.cbz");
        let book: i64 = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row("SELECT id FROM books", [], |row| row.get(0))
                    .unwrap())
            })
            .unwrap();
        let app = books_app(temp.state(Mailer::Disabled));
        let uri = format!("/api/v1/books/{book}/progress");
        let patch = |body: serde_json::Value| {
            let app = app.clone();
            let request = authorized("PATCH", &uri, &bob, Some(body));
            async move { call(&app, request).await }
        };

        let (status, _, _) = patch(serde_json::json!({ "position": 4, "total": 200 })).await;
        assert_eq!(status, StatusCode::OK);

        // 2001, before the place just stored.
        let older = serde_json::json!({
            "position": 9, "total": 200, "finished": true, "read_at": 1_000_000_000
        });
        let (status, _, answer) = patch(older).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&answer),
            serde_json::json!({ "position": 4, "total": 200, "finished": false }),
            "the place read later stays, and is the answer"
        );

        let ahead = serde_json::json!({ "position": 9, "total": 200, "read_at": i64::MAX });
        let (status, _, answer) = patch(ahead).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&answer),
            serde_json::json!({ "position": 9, "total": 200, "finished": false })
        );

        for body in [
            serde_json::json!({ "finished": true, "read_at": 1_000_000_000 }),
            serde_json::json!({ "position": 1, "total": 200, "read_at": 0 }),
            serde_json::json!({ "position": 1, "total": 200, "read_at": "yesterday" }),
            serde_json::json!({ "position": 1, "total": 200, "read_at": 1.5 }),
        ] {
            let (status, _, answer) = patch(body.clone()).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "invalid_request" }),
                "{body}"
            );
        }
    }

    #[tokio::test]
    async fn post_and_patch_answer_a_library_as_its_get_libraries_entry() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let berserk = scanned_series(&temp, "berserk");
        scanned_book(&temp, berserk, "/books/Berserk v01.cbz");
        let app = books_app(temp.state(Mailer::Disabled));
        let entry = |id: i64| {
            let app = &app;
            let admin = &admin;
            async move {
                let (_, _, listed) =
                    call(app, authorized("GET", "/api/v1/libraries", admin, None)).await;
                json(&listed)
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|library| library["id"] == id)
                    .unwrap()
                    .clone()
            }
        };

        let body = serde_json::json!({ "name": "Manga", "library_type": "manga" });
        let (status, _, created) = call(
            &app,
            authorized("POST", "/api/v1/libraries", &admin, Some(body)),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let created = json(&created);
        let library = created["id"].as_i64().unwrap();
        assert_eq!(created, entry(library).await);

        let membership = format!("/api/v1/libraries/{library}/series/{berserk}");
        call(&app, authorized("PUT", &membership, &admin, None)).await;
        let mode = serde_json::json!({ "mode": "continuous" });
        let uri = format!("/api/v1/libraries/{library}/reading_mode");
        call(&app, authorized("PUT", &uri, &admin, Some(mode))).await;
        let uri = format!("/api/v1/libraries/{library}");
        let body = serde_json::json!({ "adult_metadata": true, "metadata_provider": "mangadex" });
        let (status, _, changed) = call(&app, authorized("PATCH", &uri, &admin, Some(body))).await;

        assert_eq!(status, StatusCode::OK);
        let changed = json(&changed);
        assert_eq!(changed, entry(library).await);
        assert_eq!(
            changed,
            serde_json::json!({
                "id": library,
                "name": "Manga",
                "library_type": "manga",
                "description": null,
                "is_sensitive": false,
                "adult_metadata": true,
                "metadata_provider": "mangadex",
                "series_count": 1,
                "book_count": 1,
                "finished_count": 0,
                "reading_mode": "continuous",
            })
        );
    }

    #[tokio::test]
    async fn deleting_a_library_only_unlinks_its_series_and_keeps_their_books() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let berserk = scanned_series(&temp, "berserk");
        scanned_book(&temp, berserk, "/books/Berserk v01.cbz");
        let library = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('manga', 'comics')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                    [library, berserk],
                )
                .unwrap();
                Ok(library)
            })
            .unwrap();
        let app = books_app(temp.state(Mailer::Disabled));

        let uri = format!("/api/v1/libraries/{library}");
        let (status, _, _) = call(&app, authorized("DELETE", &uri, &admin, None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);

        let (_, _, listed) = call(&app, authorized("GET", "/api/v1/series", &admin, None)).await;
        assert_eq!(json(&listed)[0]["id"], berserk);
        assert_eq!(json(&listed)[0]["book_count"], 1, "its book stays");
        assert_eq!(json(&listed)[0]["library_ids"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn the_library_and_series_lists_count_their_series_and_books() {
        let temp = TempDatabase::open();
        let (manga, empty) = temp
            .db
            .setup_new_transaction(|conn| {
                let library = |name: &str| {
                    conn.execute(
                        "INSERT INTO library (library_name, library_type) VALUES (?1, 'books')",
                        [name],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                let (manga, empty) = (library("/manga"), library("/empty"));
                for (name, books) in [("alpha", 2), ("beta", 1), ("gamma", 0)] {
                    conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
                        .unwrap();
                    let series = conn.last_insert_rowid();
                    conn.execute(
                        "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                        [manga, series],
                    )
                    .unwrap();
                    for volume in 1..=books {
                        conn.execute(
                            "INSERT INTO books (title, author, format, language, tags, \
                             file_path, volume_number, series) \
                             VALUES (?1, 'Unknown Author', 'cbz', 'Unknown', '', ?2, ?3, ?4)",
                            rusqlite::params![
                                name,
                                format!("/manga/{name} v{volume}.cbz"),
                                volume,
                                series
                            ],
                        )
                        .unwrap();
                    }
                }
                Ok((manga, empty))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        let pairs = |body: &[u8], key: &str, count: &str| -> Vec<(serde_json::Value, i64)> {
            json(body)
                .as_array()
                .unwrap()
                .iter()
                .map(|row| (row[key].clone(), row[count].as_i64().unwrap()))
                .collect()
        };

        let (status, _, body) =
            call(&app, authorized("GET", "/api/v1/libraries", &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            pairs(&body, "id", "series_count"),
            [(manga.into(), 3), (empty.into(), 0)]
        );

        let uri = format!("/api/v1/libraries/{manga}/series");
        let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            pairs(&body, "name", "book_count"),
            [("alpha".into(), 2), ("beta".into(), 1), ("gamma".into(), 0)]
        );
    }

    /// One field of each row of the list `uri` answers with 200.
    async fn field_of_each(
        app: &Router,
        uri: &str,
        token: &str,
        field: &str,
    ) -> Vec<serde_json::Value> {
        let (status, _, body) = call(app, authorized("GET", uri, token, None)).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        json(&body)
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row[field].clone())
            .collect()
    }

    #[tokio::test]
    async fn a_library_s_series_sort_by_folded_name_or_newest_book_and_come_in_pages() {
        let temp = TempDatabase::open();
        let library = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('/manga', 'books')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                for name in ["Zelda", "Über Alles", "apfel", "20th Century Boys", "Empty"] {
                    conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
                        .unwrap();
                    conn.execute(
                        "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                        [library, conn.last_insert_rowid()],
                    )
                    .unwrap();
                }
                // Added in this order, so "Über Alles" holds the newest book.
                for name in ["apfel", "Zelda", "20th Century Boys", "Über Alles"] {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         series) VALUES (?1, 'Unknown Author', 'cbz', 'Unknown', '', ?2, \
                         (SELECT id FROM series WHERE name = ?1))",
                        rusqlite::params![name, format!("/manga/{name}.cbz")],
                    )
                    .unwrap();
                }
                Ok(library)
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        let uri = |query: &str| format!("/api/v1/libraries/{library}/series{query}");
        let names = |query| {
            let uri = uri(query);
            let (app, member) = (app.clone(), member.clone());
            async move { field_of_each(&app, &uri, &member, "name").await }
        };

        let by_name = ["20th Century Boys", "apfel", "Empty", "Über Alles", "Zelda"];
        assert_eq!(names("").await, by_name);
        assert_eq!(names("?sort=name").await, by_name);
        assert_eq!(
            field_of_each(&app, &uri(""), &member, "initial").await,
            ["#", "A", "E", "U", "Z"]
        );
        assert_eq!(
            names("?sort=added").await,
            ["Über Alles", "20th Century Boys", "Zelda", "apfel", "Empty"]
        );
        assert_eq!(
            names("?sort=added&limit=2&offset=1").await,
            ["20th Century Boys", "Zelda"]
        );
        assert_eq!(names("?limit=2").await, ["20th Century Boys", "apfel"]);
        assert_eq!(names("?offset=4").await, ["Zelda"]);
        assert!(names("?offset=9").await.is_empty());
    }

    #[tokio::test]
    async fn a_library_s_series_sort_by_year_books_or_score_either_way_the_gaps_last() {
        let temp = TempDatabase::open();
        let library = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('/manga', 'manga')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                // Name, first year, number of books, score.
                for (name, year, books, score) in [
                    ("Monster", Some(1994), 3, Some(88)),
                    ("Berserk", Some(1989), 1, None),
                    ("Pluto", None, 2, Some(84)),
                    ("Akira", Some(1982), 0, Some(88)),
                ] {
                    conn.execute(
                        "INSERT INTO series (name, start_release_year) VALUES (?1, ?2)",
                        rusqlite::params![name, year],
                    )
                    .unwrap();
                    let series = conn.last_insert_rowid();
                    conn.execute(
                        "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                        [library, series],
                    )
                    .unwrap();
                    for volume in 1..=books {
                        conn.execute(
                            "INSERT INTO books (title, author, format, language, tags, \
                             file_path, volume_number, series) \
                             VALUES (?1, 'Unknown Author', 'cbz', 'Unknown', '', ?2, ?3, ?4)",
                            rusqlite::params![
                                name,
                                format!("/manga/{name} {volume}.cbz"),
                                volume,
                                series
                            ],
                        )
                        .unwrap();
                    }
                    if let Some(score) = score {
                        conn.execute(
                            "INSERT INTO series_metadata_sources (series_id, provider, \
                             external_id, matched_by, matched_at, score) \
                             VALUES (?1, 'anilist', ?2, 'auto', 1700000000, ?3)",
                            rusqlite::params![series, format!("{series}"), score],
                        )
                        .unwrap();
                    }
                }
                Ok(library)
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        let names = |query: &str| {
            let uri = format!("/api/v1/libraries/{library}/series{query}");
            let (app, member) = (app.clone(), member.clone());
            async move { field_of_each(&app, &uri, &member, "name").await }
        };

        for (query, expected) in [
            ("?sort=year", ["Monster", "Berserk", "Akira", "Pluto"]),
            (
                "?sort=year&direction=desc",
                ["Monster", "Berserk", "Akira", "Pluto"],
            ),
            (
                "?sort=year&direction=asc",
                ["Akira", "Berserk", "Monster", "Pluto"],
            ),
            ("?sort=books", ["Monster", "Pluto", "Berserk", "Akira"]),
            (
                "?sort=books&direction=asc",
                ["Akira", "Berserk", "Pluto", "Monster"],
            ),
            ("?sort=score", ["Akira", "Monster", "Pluto", "Berserk"]),
            (
                "?sort=score&direction=asc",
                ["Pluto", "Akira", "Monster", "Berserk"],
            ),
            ("?direction=desc", ["Pluto", "Monster", "Berserk", "Akira"]),
            (
                "?sort=name&direction=asc",
                ["Akira", "Berserk", "Monster", "Pluto"],
            ),
            ("?sort=added", ["Pluto", "Berserk", "Monster", "Akira"]),
            (
                "?sort=added&direction=asc",
                ["Monster", "Berserk", "Pluto", "Akira"],
            ),
        ] {
            assert_eq!(names(query).await, expected, "{query}");
        }
        assert_eq!(
            names("?sort=score&direction=asc&limit=2&offset=1").await,
            ["Akira", "Monster"]
        );
    }

    #[tokio::test]
    async fn a_library_s_series_sort_by_their_newest_file_either_way_the_undated_last() {
        let temp = TempDatabase::open();
        let library = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('/manga', 'manga')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                // Each series with its books' modification times; Akira and Monster tie on their
                // newest, Dorohedoro has an undated book beside a dated one.
                for (name, times) in [
                    ("Monster", vec![Some(1_700_000_000), Some(1_700_000_500)]),
                    ("Berserk", vec![Some(1_600_000_000)]),
                    ("Pluto", vec![None]),
                    ("Akira", vec![Some(1_700_000_500)]),
                    ("Dorohedoro", vec![None, Some(1_650_000_000)]),
                    ("Empty", vec![]),
                ] {
                    conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
                        .unwrap();
                    let series = conn.last_insert_rowid();
                    conn.execute(
                        "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                        [library, series],
                    )
                    .unwrap();
                    for (volume, time) in times.into_iter().enumerate() {
                        conn.execute(
                            "INSERT INTO books (title, author, format, language, tags, \
                             file_path, volume_number, series, last_modified) \
                             VALUES (?1, 'Unknown Author', 'cbz', 'Unknown', '', ?2, ?3, ?4, ?5)",
                            rusqlite::params![
                                name,
                                format!("/manga/{name} {volume}.cbz"),
                                volume as i64,
                                series,
                                time
                            ],
                        )
                        .unwrap();
                    }
                }
                Ok(library)
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        let names = |query: &str| {
            let uri = format!("/api/v1/libraries/{library}/series{query}");
            let (app, member) = (app.clone(), member.clone());
            async move { field_of_each(&app, &uri, &member, "name").await }
        };

        let newest_first = [
            "Akira",
            "Monster",
            "Dorohedoro",
            "Berserk",
            "Empty",
            "Pluto",
        ];
        assert_eq!(names("?sort=modified").await, newest_first);
        assert_eq!(names("?sort=modified&direction=desc").await, newest_first);
        assert_eq!(
            names("?sort=modified&direction=asc").await,
            [
                "Berserk",
                "Dorohedoro",
                "Akira",
                "Monster",
                "Empty",
                "Pluto"
            ]
        );
        assert_eq!(
            names("?sort=modified&limit=2&offset=1").await,
            ["Monster", "Dorohedoro"]
        );
    }

    #[tokio::test]
    async fn a_series_books_sort_by_reading_order_title_or_newest_and_come_in_pages() {
        let temp = TempDatabase::open();
        let (series, [arger, zelda, berserk]) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('mixed')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                let book = |title: &str, volume: i64| {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, series) \
                         VALUES (?1, 'Unknown Author', 'cbz', 'Unknown', '', ?2, ?3, ?4)",
                        rusqlite::params![title, format!("/books/{title}.cbz"), volume, series],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                // Added in this order; the reading order goes by volume.
                Ok((
                    series,
                    [book("Ärger", 2), book("Zelda", 1), book("Berserk", 3)],
                ))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        let uri = |query: &str| format!("/api/v1/series/{series}/books{query}");
        let ids = |query| {
            let uri = uri(query);
            let (app, member) = (app.clone(), member.clone());
            async move { field_of_each(&app, &uri, &member, "id").await }
        };

        assert_eq!(ids("").await, [zelda, arger, berserk]);
        assert_eq!(ids("?sort=reading_order").await, [zelda, arger, berserk]);
        assert_eq!(ids("?sort=title").await, [arger, berserk, zelda]);
        assert_eq!(ids("?sort=added").await, [berserk, zelda, arger]);
        assert_eq!(ids("?sort=title&limit=1&offset=1").await, [berserk]);

        assert_eq!(ids("?direction=asc").await, [zelda, arger, berserk]);
        assert_eq!(ids("?direction=desc").await, [berserk, arger, zelda]);
        assert_eq!(
            ids("?sort=title&direction=desc").await,
            [zelda, berserk, arger]
        );
        assert_eq!(
            ids("?sort=added&direction=asc").await,
            [arger, zelda, berserk]
        );
        assert_eq!(
            ids("?sort=added&direction=desc").await,
            [berserk, zelda, arger]
        );
        assert_eq!(ids("?direction=desc&limit=1&offset=1").await, [arger]);
    }

    #[tokio::test]
    async fn a_series_books_sort_by_their_file_s_time_either_way_the_undated_last() {
        let temp = TempDatabase::open();
        let (series, [arger, zelda, berserk, dune, akira]) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('mixed')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                let book = |title: &str, volume: i64, modified: Option<i64>| {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, series, last_modified) \
                         VALUES (?1, 'Unknown Author', 'cbz', 'Unknown', '', ?2, ?3, ?4, ?5)",
                        rusqlite::params![
                            title,
                            format!("/books/{title}.cbz"),
                            volume,
                            series,
                            modified
                        ],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                // Ärger and Zelda share a time, Dune and Akira have none; the reading order goes
                // by volume.
                Ok((
                    series,
                    [
                        book("Ärger", 2, Some(1_700_000_000)),
                        book("Zelda", 1, Some(1_700_000_000)),
                        book("Berserk", 3, Some(1_600_000_000)),
                        book("Dune", 4, None),
                        book("Akira", 5, None),
                    ],
                ))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        let ids = |query: &str| {
            let uri = format!("/api/v1/series/{series}/books{query}");
            let (app, member) = (app.clone(), member.clone());
            async move { field_of_each(&app, &uri, &member, "id").await }
        };

        let newest_first = [zelda, arger, berserk, dune, akira];
        assert_eq!(ids("?sort=modified").await, newest_first);
        assert_eq!(ids("?sort=modified&direction=desc").await, newest_first);
        assert_eq!(
            ids("?sort=modified&direction=asc").await,
            [berserk, zelda, arger, dune, akira]
        );
        assert_eq!(
            ids("?sort=modified&limit=2&offset=1").await,
            [arger, berserk]
        );
    }

    #[tokio::test]
    async fn a_book_s_next_is_what_its_series_lists_after_it_with_the_caller_s_progress() {
        let temp = TempDatabase::open();
        let (series, [c1_5, extra, v2, c1, v1], loose) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('mixed')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                let book = |title: &str,
                            volume: Option<i64>,
                            chapter: Option<f64>,
                            series: Option<i64>| {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, chapter_number, series) \
                         VALUES (?1, 'Unknown Author', 'cbz', 'Unknown', '', ?2, ?3, ?4, ?5)",
                        rusqlite::params![
                            title,
                            format!("/books/{title}.cbz"),
                            volume,
                            chapter,
                            series
                        ],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                // Added out of reading order: the volumes, then the chapters without one, then a
                // book with neither.
                let books = [
                    book("Mixed c1.5", None, Some(1.5), Some(series)),
                    book("Extra", None, None, Some(series)),
                    book("Mixed v2", Some(2), None, Some(series)),
                    book("Mixed c1", None, Some(1.0), Some(series)),
                    book("Mixed v1", Some(1), None, Some(series)),
                ];
                Ok((series, books, book("Loose", Some(1), None, None)))
            })
            .unwrap();
        let alice = logged_in(&temp, "alice", "admin");
        let bob = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        for (token, position) in [(&alice, 9), (&bob, 3)] {
            let uri = format!("/api/v1/books/{v2}/progress");
            let body = serde_json::json!({ "position": position, "total": 10 });
            let (status, _, _) = call(&app, authorized("PATCH", &uri, token, Some(body))).await;
            assert_eq!(status, StatusCode::OK);
        }
        let next = |book: i64, token: &str| {
            let uri = format!("/api/v1/books/{book}/next");
            let (app, token) = (app.clone(), token.to_string());
            async move {
                let (status, _, body) = call(&app, authorized("GET", &uri, &token, None)).await;
                assert_eq!(status, StatusCode::OK, "{uri}");
                json(&body)
            }
        };

        for token in [&alice, &bob] {
            let uri = format!("/api/v1/series/{series}/books");
            let (_, _, body) = call(&app, authorized("GET", &uri, token, None)).await;
            let listed = json(&body).as_array().unwrap().clone();
            let ids: Vec<_> = listed.iter().map(|book| book["id"].clone()).collect();
            assert_eq!(ids, [v1, v2, c1, c1_5, extra]);
            for pair in listed.windows(2) {
                let book = pair[0]["id"].as_i64().unwrap();
                assert_eq!(next(book, token).await, pair[1], "after {book}");
            }
            assert_eq!(next(extra, token).await, serde_json::Value::Null);
        }
        assert_eq!(next(v1, &bob).await["progress"]["position"], 3);
        assert_eq!(next(v1, &alice).await["progress"]["position"], 9);
        assert_eq!(next(loose, &bob).await, serde_json::Value::Null);

        let unknown = format!("/api/v1/books/{}/next", loose + 1);
        let (status, _, body) = call(&app, authorized("GET", &unknown, &bob, None)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&body), serde_json::json!({ "error": "not_found" }));
    }

    #[tokio::test]
    async fn a_series_current_book_is_the_one_the_caller_is_on_with_their_progress() {
        let temp = TempDatabase::open();
        let (series, empty, [v1, v2, v3]) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('Berserk')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                conn.execute("INSERT INTO series (name) VALUES ('Empty')", [])
                    .unwrap();
                let empty = conn.last_insert_rowid();
                let book = |volume: i64| {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, series) \
                         VALUES ('Berserk', 'Unknown Author', 'cbz', 'Unknown', '', ?1, ?2, ?3)",
                        rusqlite::params![format!("/books/Berserk v{volume}.cbz"), volume, series],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                // Added out of reading order.
                let v3 = book(3);
                let v1 = book(1);
                let v2 = book(2);
                Ok((series, empty, [v1, v2, v3]))
            })
            .unwrap();
        let alice = logged_in(&temp, "alice", "member");
        let bob = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        let current = |series: i64, token: &str| {
            let uri = format!("/api/v1/series/{series}/current_book");
            let (app, token) = (app.clone(), token.to_string());
            async move {
                let (status, _, body) = call(&app, authorized("GET", &uri, &token, None)).await;
                assert_eq!(status, StatusCode::OK, "{uri}");
                json(&body)
            }
        };
        let progress = |book: i64, token: &str, change: serde_json::Value| {
            let uri = format!("/api/v1/books/{book}/progress");
            let (app, token) = (app.clone(), token.to_string());
            async move {
                let (status, _, _) =
                    call(&app, authorized("PATCH", &uri, &token, Some(change))).await;
                assert_eq!(status, StatusCode::OK);
            }
        };

        let on = current(series, &alice).await;
        assert_eq!(on["id"], v1, "never read");
        assert_eq!(
            on["progress"],
            serde_json::json!({ "position": null, "total": null, "finished": false })
        );

        progress(v1, &bob, serde_json::json!({ "finished": true })).await;
        assert_eq!(
            current(series, &bob).await["id"],
            v2,
            "marked by hand alone"
        );
        assert_eq!(
            current(series, &alice).await["id"],
            v1,
            "another user's place"
        );

        let place = |position: i64, read_at: i64| serde_json::json!({ "position": position, "total": 10, "read_at": read_at });
        progress(v1, &alice, place(4, 1_000)).await;
        let on = current(series, &alice).await;
        assert_eq!(
            (&on["id"], &on["progress"]["position"]),
            (&v1.into(), &4.into())
        );

        let mut finished = place(9, 1_100);
        finished["finished"] = true.into();
        progress(v1, &alice, finished).await;
        assert_eq!(current(series, &alice).await["id"], v2, "just finished one");

        progress(v2, &alice, serde_json::json!({ "finished": true })).await;
        assert_eq!(
            current(series, &alice).await["id"],
            v3,
            "past one marked by hand"
        );

        let mut finished = place(9, 1_200);
        finished["finished"] = true.into();
        progress(v3, &alice, finished).await;
        let on = current(series, &alice).await;
        assert_eq!(on["id"], v1, "all finished");
        assert_eq!(on["progress"]["finished"], true);

        assert_eq!(current(empty, &alice).await, serde_json::Value::Null);
        let unknown = format!("/api/v1/series/{}/current_book", empty + 1);
        let (status, _, body) = call(&app, authorized("GET", &unknown, &alice, None)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&body), serde_json::json!({ "error": "not_found" }));
    }

    #[tokio::test]
    async fn a_browse_list_refuses_an_order_a_filter_or_a_page_it_does_not_know() {
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));

        for uri in [
            "/api/v1/libraries/1/series?sort=volume",
            "/api/v1/libraries/1/series?sort=Name",
            "/api/v1/libraries/1/series?sort=",
            "/api/v1/libraries/1/series?limit=0",
            "/api/v1/libraries/1/series?limit=501",
            "/api/v1/libraries/1/series?limit=-1",
            "/api/v1/libraries/1/series?offset=first",
            "/api/v1/libraries/1/series?limit=1&limit=2",
            "/api/v1/libraries/1/series?finished=maybe",
            "/api/v1/libraries/1/series?finished=1",
            "/api/v1/libraries/1/series?tag=a&tag=b",
            "/api/v1/libraries/1/series?direction=up",
            "/api/v1/libraries/1/series?direction=Desc",
            "/api/v1/libraries/1/series?direction=",
            "/api/v1/libraries/1/series?sort=year&direction=asc&direction=desc",
            "/api/v1/libraries/1/series?sort=last_modified",
            "/api/v1/series/1/books?sort=name",
            "/api/v1/series/1/books?sort=Modified",
            "/api/v1/series/1/books?limit=0",
            "/api/v1/series/1/books?finished=yes",
            "/api/v1/series/1/books?direction=down",
            "/api/v1/series/1/books?sort=added&direction=ASC",
        ] {
            let (status, _, body) = call(&app, authorized("GET", uri, &member, None)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "invalid_request" }),
                "{uri}"
            );
        }

        let unsigned = Request::get("/api/v1/libraries/1/series?sort=volume")
            .body(Body::empty())
            .unwrap();
        let (status, _, _) = call(&app, unsigned).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "the session is checked first"
        );
    }

    #[tokio::test]
    async fn a_library_s_series_filter_by_what_the_user_finished_by_tag_and_by_author() {
        let temp = TempDatabase::open();
        let (library, [berserk_1, berserk_2, _monster, pluto, _haikyu]) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('/manga', 'books')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                for name in ["Berserk", "Monster", "Pluto", "Haikyu", "Empty"] {
                    conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
                        .unwrap();
                    conn.execute(
                        "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                        [library, conn.last_insert_rowid()],
                    )
                    .unwrap();
                }
                let book = |series: &str, volume: i64, author: &str, tags: &str| {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, series) VALUES (?1, ?2, 'cbz', 'Unknown', ?3, ?4, ?5, \
                         (SELECT id FROM series WHERE name = ?1))",
                        rusqlite::params![
                            series,
                            author,
                            tags,
                            format!("/manga/{series} v{volume}.cbz"),
                            volume
                        ],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                let books = [
                    book("Berserk", 1, "Kentarou Miura", "Action,Dark Fantasy"),
                    book("Berserk", 2, "Kentarou Miura", "Action,Dark Fantasy"),
                    book("Monster", 1, "Naoki Urasawa", "Mystery"),
                    book(
                        "Pluto",
                        1,
                        "Naoki Urasawa, Takashi Nagasaki",
                        "Mystery,Sci-Fi",
                    ),
                    book("Haikyu", 1, "Unknown Author", "Action Comedy,Sports"),
                ];
                Ok((library, books))
            })
            .unwrap();
        let alice = logged_in(&temp, "alice", "member");
        let bob = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        for book in [berserk_1, berserk_2, pluto] {
            let uri = format!("/api/v1/books/{book}/progress");
            let body = serde_json::json!({ "finished": true });
            let (status, _, _) = call(&app, authorized("PATCH", &uri, &alice, Some(body))).await;
            assert_eq!(status, StatusCode::OK);
        }
        let names = |query: &str, token: &str| {
            let uri = format!("/api/v1/libraries/{library}/series{query}");
            let (app, token) = (app.clone(), token.to_string());
            async move { field_of_each(&app, &uri, &token, "name").await }
        };

        assert_eq!(names("?finished=true", &alice).await, ["Berserk", "Pluto"]);
        assert_eq!(
            names("?finished=false", &alice).await,
            ["Empty", "Haikyu", "Monster"]
        );
        assert!(
            names("?finished=true", &bob).await.is_empty(),
            "what alice finished isn't bob's"
        );
        assert_eq!(names("?finished=false", &bob).await.len(), 5);

        assert_eq!(
            names("?tag=action", &bob).await,
            ["Berserk"],
            "a whole tag, in any case"
        );
        assert_eq!(names("?tag=Dark%20Fantasy", &bob).await, ["Berserk"]);
        assert_eq!(names("?tag=MYSTERY", &bob).await, ["Monster", "Pluto"]);
        assert_eq!(
            names("?tag=", &bob).await.len(),
            5,
            "an empty tag is no filter"
        );

        assert_eq!(
            names("?author=naoki%20urasawa", &bob).await,
            ["Monster", "Pluto"]
        );
        assert_eq!(names("?author=Takashi%20Nagasaki", &bob).await, ["Pluto"]);
        assert!(names("?author=Unknown%20Author", &bob).await.is_empty());

        assert_eq!(
            names("?finished=false&tag=mystery", &alice).await,
            ["Monster"]
        );
        assert_eq!(
            names("?tag=mystery&author=takashi%20nagasaki", &bob).await,
            ["Pluto"]
        );
        assert_eq!(
            names("?tag=mystery&sort=added&limit=1", &bob).await,
            ["Pluto"]
        );
    }

    #[tokio::test]
    async fn a_series_books_filter_by_what_the_user_finished() {
        let temp = TempDatabase::open();
        let (series, [first, second, third]) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('Berserk')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                let book = |volume: i64| {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, series) \
                         VALUES ('Berserk', 'Unknown Author', 'cbz', 'Unknown', '', ?1, ?2, ?3)",
                        rusqlite::params![format!("/manga/Berserk v{volume}.cbz"), volume, series],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                Ok((series, [book(1), book(2), book(3)]))
            })
            .unwrap();
        let alice = logged_in(&temp, "alice", "member");
        let bob = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        let uri = format!("/api/v1/books/{second}/progress");
        let body = serde_json::json!({ "finished": true });
        let (status, _, _) = call(&app, authorized("PATCH", &uri, &alice, Some(body))).await;
        assert_eq!(status, StatusCode::OK);
        let ids = |query: &str, token: &str| {
            let uri = format!("/api/v1/series/{series}/books{query}");
            let (app, token) = (app.clone(), token.to_string());
            async move { field_of_each(&app, &uri, &token, "id").await }
        };

        assert_eq!(ids("?finished=true", &alice).await, [second]);
        assert_eq!(ids("?finished=false", &alice).await, [first, third]);
        assert!(ids("?finished=true", &bob).await.is_empty());
        assert_eq!(
            ids("?finished=false&sort=added&limit=1", &alice).await,
            [third]
        );
    }

    #[tokio::test]
    async fn a_library_s_tags_and_authors_come_once_each_in_folded_order() {
        let temp = TempDatabase::open();
        let (manga, other) = temp
            .db
            .setup_new_transaction(|conn| {
                let library = |name: &str| {
                    conn.execute(
                        "INSERT INTO library (library_name, library_type) VALUES (?1, 'books')",
                        [name],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                let (manga, other) = (library("/manga"), library("/other"));
                let book = |library: i64, series: &str, author: &str, tags: &str| {
                    conn.execute("INSERT INTO series (name) VALUES (?1)", [series])
                        .unwrap();
                    let series_id = conn.last_insert_rowid();
                    conn.execute(
                        "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                        [library, series_id],
                    )
                    .unwrap();
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         series) VALUES (?1, ?2, 'cbz', 'Unknown', ?3, ?4, ?5)",
                        rusqlite::params![
                            series,
                            author,
                            tags,
                            format!("/books/{series}.cbz"),
                            series_id
                        ],
                    )
                    .unwrap();
                };
                book(manga, "Berserk", "Kentarou Miura", "Action,Dark Fantasy");
                book(
                    manga,
                    "Pluto",
                    "Naoki Urasawa, Takashi Nagasaki",
                    "action,Drama",
                );
                book(manga, "Monster", "naoki urasawa", "Ästhetik");
                book(manga, "Haikyu", "Unknown Author", "");
                book(manga, "La Parenthèse", "Élodie Durand", "");
                book(other, "Emma", "Jane Austen", "Romance");
                Ok((manga, other))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        let answer = |path: String| {
            let (app, member) = (app.clone(), member.clone());
            async move {
                let (status, _, body) = call(&app, authorized("GET", &path, &member, None)).await;
                assert_eq!(status, StatusCode::OK, "{path}");
                json(&body)
            }
        };

        assert_eq!(
            answer(format!("/api/v1/libraries/{manga}/tags")).await,
            serde_json::json!(["Action", "Ästhetik", "Dark Fantasy", "Drama"])
        );
        assert_eq!(
            answer(format!("/api/v1/libraries/{manga}/authors")).await,
            serde_json::json!([
                "Élodie Durand",
                "Kentarou Miura",
                "Naoki Urasawa",
                "Takashi Nagasaki"
            ])
        );
        assert_eq!(
            answer(format!("/api/v1/libraries/{other}/tags")).await,
            serde_json::json!(["Romance"])
        );
        assert_eq!(
            answer(format!("/api/v1/libraries/{other}/authors")).await,
            serde_json::json!(["Jane Austen"])
        );
        let unknown = other + 100;
        assert_eq!(
            answer(format!("/api/v1/libraries/{unknown}/tags")).await,
            serde_json::json!([])
        );

        let unsigned = Request::get(format!("/api/v1/libraries/{manga}/authors"))
            .body(Body::empty())
            .unwrap();
        let (status, _, _) = call(&app, unsigned).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn a_series_answers_with_its_score_and_its_books_authors_and_tags_in_reading_order() {
        let temp = TempDatabase::open();
        let (series, [first, second]) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO series (name, description, start_release_year, \
                     end_release_year) VALUES ('Pluto', 'A robot detective.', 2003, 2009)",
                    [],
                )
                .unwrap();
                let series = conn.last_insert_rowid();
                let book = |volume: i64, author: &str, tags: &str| {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, series) VALUES ('Pluto', ?1, 'cbz', 'Unknown', ?2, ?3, \
                         ?4, ?5)",
                        rusqlite::params![
                            author,
                            tags,
                            format!("/manga/Pluto v{volume}.cbz"),
                            volume,
                            series
                        ],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                // Stored last to first, so the reading order differs from the order of the rows.
                book(3, "Unknown Author", "sci-fi,Drama");
                let second = book(2, "naoki urasawa", "Mystery");
                let first = book(1, "Naoki Urasawa, Takashi Nagasaki", "Sci-Fi,Mystery");
                conn.execute(
                    "INSERT INTO series_metadata_sources (series_id, provider, external_id, \
                     matched_by, matched_at, score) \
                     VALUES (?1, 'anilist', '30001', 'auto', 1700000000, 87)",
                    [series],
                )
                .unwrap();
                Ok((series, [first, second]))
            })
            .unwrap();
        let alice = logged_in(&temp, "alice", "member");
        let bob = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        for book in [first, second] {
            let uri = format!("/api/v1/books/{book}/progress");
            let body = serde_json::json!({ "finished": true });
            let (status, _, _) = call(&app, authorized("PATCH", &uri, &alice, Some(body))).await;
            assert_eq!(status, StatusCode::OK);
        }
        let uri = format!("/api/v1/series/{series}");

        let (status, _, body) = call(&app, authorized("GET", &uri, &alice, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!({
                "id": series,
                "name": "Pluto",
                "description": "A robot detective.",
                "start_release_year": 2003,
                "end_release_year": 2009,
                "book_count": 3,
                "finished_count": 2,
                "metadata_provider": "anilist",
                "score": 87,
                "my_score": null,
                "average_score": null,
                "score_count": 0,
                "authors": ["Naoki Urasawa", "Takashi Nagasaki"],
                "tags": ["Sci-Fi", "Mystery", "Drama"],
                "hand_edited": [],
                "is_sensitive": false,
                "library_sensitive": false,
                "planned": false,
                "initial": "P",
                "folded_name": "pluto",
            })
        );

        let (_, _, body) = call(&app, authorized("GET", &uri, &bob, None)).await;
        assert_eq!(
            json(&body)["finished_count"],
            0,
            "what alice finished isn't bob's"
        );
    }

    #[tokio::test]
    async fn a_series_answer_files_its_name_by_the_letter_and_folded_name_the_lists_use() {
        let temp = TempDatabase::open();
        let (library, [elan, boys]) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('/manga', 'books')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                let series = |name: &str| {
                    conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
                        .unwrap();
                    let series = conn.last_insert_rowid();
                    conn.execute(
                        "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                        [library, series],
                    )
                    .unwrap();
                    series
                };
                Ok((library, [series("Élan"), series("20th Century Boys")]))
            })
            .unwrap();
        let admin = logged_in(&temp, "alice", "admin");
        let app = books_app(temp.state(Mailer::Disabled));
        let get = |uri: String| {
            let (app, admin) = (app.clone(), admin.clone());
            async move {
                let (status, _, body) = call(&app, authorized("GET", &uri, &admin, None)).await;
                assert_eq!(status, StatusCode::OK, "{uri}");
                json(&body)
            }
        };
        let in_library = get(format!("/api/v1/libraries/{library}/series")).await;
        let in_every = get("/api/v1/series".to_string()).await;
        let listed = |list: &serde_json::Value, id: i64, field: &str| {
            list.as_array()
                .unwrap()
                .iter()
                .find(|one| one["id"] == id)
                .unwrap()[field]
                .clone()
        };

        for (series, initial, folded_name) in
            [(elan, "E", "elan"), (boys, "#", "20th century boys")]
        {
            let answer = get(format!("/api/v1/series/{series}")).await;
            assert_eq!(answer["initial"], initial);
            assert_eq!(answer["folded_name"], folded_name);
            assert_eq!(
                answer["initial"],
                listed(&in_library, series, "initial"),
                "as a library's series list files it"
            );
            assert_eq!(
                answer["folded_name"],
                listed(&in_every, series, "folded_name"),
                "as the list of every series folds it"
            );
        }
    }

    #[tokio::test]
    async fn a_series_without_books_or_a_match_answers_empty_and_an_unknown_one_404() {
        let temp = TempDatabase::open();
        let series = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('Empty')", [])
                    .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));

        let uri = format!("/api/v1/series/{series}");
        let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!({
                "id": series,
                "name": "Empty",
                "description": null,
                "start_release_year": null,
                "end_release_year": null,
                "book_count": 0,
                "finished_count": 0,
                "metadata_provider": null,
                "score": null,
                "my_score": null,
                "average_score": null,
                "score_count": 0,
                "authors": [],
                "tags": [],
                "hand_edited": [],
                "is_sensitive": false,
                "library_sensitive": false,
                "planned": false,
                "initial": "E",
                "folded_name": "empty",
            })
        );

        let unknown = format!("/api/v1/series/{}", series + 100);
        let (status, _, body) = call(&app, authorized("GET", &unknown, &member, None)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&body), serde_json::json!({ "error": "not_found" }));

        let unsigned = Request::get(&uri).body(Body::empty()).unwrap();
        let (status, _, _) = call(&app, unsigned).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn the_books_of_a_series_load_what_the_scanner_wrote() {
        let temp = TempDatabase::open();
        let (series, book) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('the long road')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                // Like the scanner: no tags, no language, and a file time it couldn't read.
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, \
                     volume_number, series) \
                     VALUES ('The Long Road', 'Unknown Author', 'cbz', 'Unknown', '', \
                     '/books/The Long Road v01.cbz', 1, ?1)",
                    [series],
                )
                .unwrap();
                Ok((series, conn.last_insert_rowid()))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));

        let uri = format!("/api/v1/series/{series}/books");
        let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!([{
                "id": book,
                "title": "The Long Road",
                "display_title": null,
                "author": "Unknown Author",
                "narrator": null,
                "format": "cbz",
                "tags": [],
                "has_description": false,
                "language": null,
                "page_count": null,
                "word_count": null,
                "duration_ms": null,
                "series": series,
                "volume_number": 1,
                "chapter_number": null,
                "page_number": null,
                "last_modified": null,
                "file_size": null,
                "progress": { "position": null, "total": null, "finished": false },
            }])
        );
    }

    #[tokio::test]
    async fn a_books_answer_carries_no_server_path_or_hash() {
        let temp = TempDatabase::open();
        let book = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO books (title, author, format, language, cover_image, \
                     description, tags, file_path, page_count, volume_number, chapter_number, \
                     file_hash, last_modified, file_size, display_title, details_version, \
                     word_count, hand_edited) \
                     VALUES ('A Quiet Sea', 'R. Writer', 'epub', 'de', \
                     './cover_images/abc123.jpg', 'Twelve chapters', 'sea,quiet', \
                     '/Users/someone/books/A Quiet Sea v03 c12.epub', 240, 3, 12, 'abc123', \
                     1700000000, 1048576, 'A Quiet Sea, Book Three: The Tide', 1, 81250, \
                     'tags,authors')",
                    [],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));

        let uri = format!("/api/v1/books/{book}");
        let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;

        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!({
                "title": "A Quiet Sea",
                "display_title": "A Quiet Sea, Book Three: The Tide",
                "author": "R. Writer",
                "narrator": null,
                "format": "epub",
                "tags": ["sea", "quiet"],
                "has_description": true,
                "file_name": "A Quiet Sea v03 c12.epub",
                "description": "Twelve chapters",
                "hand_edited": ["authors", "tags"],
                "language": "de",
                "page_count": 240,
                "word_count": 81250,
                "duration_ms": null,
                "series": null,
                "volume_number": 3,
                "chapter_number": 12,
                "page_number": null,
                "last_modified": 1700000000,
                "file_size": 1048576,
                "reading_mode": "ltr",
                "progress": { "position": null, "total": null, "finished": false },
            })
        );
        let text = String::from_utf8_lossy(&body);
        assert!(!text.contains("/Users/someone"), "{text}");
    }

    #[tokio::test]
    async fn the_libraries_count_their_books_and_the_callers_finished_ones() {
        let temp = TempDatabase::open();
        let alice = logged_in(&temp, "alice", "member");
        let bob = logged_in(&temp, "bob", "member");
        let library = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('Manga', 'comics')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                conn.execute("INSERT INTO series (name) VALUES ('Berserk')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                    [library, series],
                )
                .unwrap();
                let mut books = Vec::new();
                for volume in 1..=3 {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, series) \
                         VALUES ('Berserk', 'Kentaro Miura', 'cbz', 'ja', '', ?1, ?2, ?3)",
                        rusqlite::params![format!("/books/Berserk v{volume}.cbz"), volume, series],
                    )
                    .unwrap();
                    books.push(conn.last_insert_rowid());
                }
                let alice_id: i64 = conn
                    .query_row("SELECT id FROM users WHERE username = 'alice'", [], |row| {
                        row.get(0)
                    })
                    .unwrap();
                conn.execute(
                    "INSERT INTO reading_progress (user_id, book_id, finished) \
                     VALUES (?1, ?2, 1), (?1, ?3, 1)",
                    [alice_id, books[0], books[1]],
                )
                .unwrap();
                Ok(library)
            })
            .unwrap();
        let app = books_app(temp.state(Mailer::Disabled));

        for (token, finished) in [(&alice, 2), (&bob, 0)] {
            let (_, _, body) =
                call(&app, authorized("GET", "/api/v1/libraries", token, None)).await;
            let listed = &json(&body)[0];
            assert_eq!(listed["id"], library);
            assert_eq!(
                (&listed["book_count"], &listed["finished_count"]),
                (&3.into(), &finished.into())
            );
        }
    }

    #[tokio::test]
    async fn an_audio_book_is_listed_and_answered_with_its_length_and_narrator() {
        let temp = TempDatabase::open();
        let alice = logged_in(&temp, "alice", "member");
        let (series, book) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('Dune')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, \
                     series, duration_ms, narrator) \
                     VALUES ('Dune', 'Frank Herbert', 'audio_folder', 'Unknown', '', \
                     '/books/Dune', ?1, 1440806, 'Scott Brick, Simon Vance')",
                    [series],
                )
                .unwrap();
                let book = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO reading_progress \
                     (user_id, book_id, position, total, finished, last_read_at) \
                     SELECT id, ?1, 60000, 1440806, 0, 100 FROM users WHERE username = 'alice'",
                    [book],
                )
                .unwrap();
                Ok((series, book))
            })
            .unwrap();
        let app = books_app(temp.state(Mailer::Disabled));
        let get = |uri: String| authorized("GET", &uri, &alice, None);

        let (_, _, one) = call(&app, get(format!("/api/v1/books/{book}"))).await;
        let (_, _, of_series) = call(&app, get(format!("/api/v1/series/{series}/books"))).await;
        let (_, _, started) = call(&app, get("/api/v1/books/started".to_string())).await;

        for answer in [
            json(&one),
            json(&of_series)[0].clone(),
            json(&started)[0].clone(),
        ] {
            assert_eq!(answer["format"], "audio_folder", "{answer}");
            assert_eq!(answer["duration_ms"], 1_440_806, "{answer}");
            assert_eq!(answer["narrator"], "Scott Brick, Simon Vance", "{answer}");
        }
    }

    #[tokio::test]
    async fn the_started_books_are_the_callers_latest_first_with_their_series() {
        let temp = TempDatabase::open();
        let alice = logged_in(&temp, "alice", "member");
        let bob = logged_in(&temp, "bob", "member");
        let (series_book, loose_book) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('Berserk')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                let book = |path: &str, series: Option<i64>| {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, series) \
                         VALUES ('Berserk', 'Kentaro Miura', 'cbz', 'ja', '', ?1, 3, ?2)",
                        rusqlite::params![path, series],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                let series_book = book("/books/Berserk v03.cbz", Some(series));
                let loose_book = book("/books/Loose.cbz", None);
                conn.execute(
                    "UPDATE books SET description = 'Guts returns.' WHERE id = ?1",
                    [series_book],
                )
                .unwrap();
                let alice_id: i64 = conn
                    .query_row("SELECT id FROM users WHERE username = 'alice'", [], |row| {
                        row.get(0)
                    })
                    .unwrap();
                conn.execute(
                    "INSERT INTO reading_progress \
                     (user_id, book_id, position, total, finished, last_read_at) \
                     VALUES (?1, ?2, 3, 10, 0, 100), (?1, ?3, 7, 20, 0, 200)",
                    [alice_id, series_book, loose_book],
                )
                .unwrap();
                Ok((series_book, loose_book))
            })
            .unwrap();
        let app = books_app(temp.state(Mailer::Disabled));

        let (status, _, body) = call(
            &app,
            authorized("GET", "/api/v1/books/started", &alice, None),
        )
        .await;

        assert_eq!(status, StatusCode::OK, "`started` is no book id");
        let listed: Vec<_> = json(&body)
            .as_array()
            .unwrap()
            .iter()
            .map(|book| {
                (
                    book["id"].clone(),
                    book["series_name"].clone(),
                    book["volume_number"].clone(),
                    book["progress"].clone(),
                    book["has_description"].clone(),
                    book.get("description").is_some(),
                )
            })
            .collect();
        assert_eq!(
            listed,
            [
                (
                    loose_book.into(),
                    serde_json::Value::Null,
                    3.into(),
                    serde_json::json!({ "position": 7, "total": 20, "finished": false }),
                    false.into(),
                    false,
                ),
                (
                    series_book.into(),
                    "Berserk".into(),
                    3.into(),
                    serde_json::json!({ "position": 3, "total": 10, "finished": false }),
                    true.into(),
                    false,
                ),
            ],
            "the most recently read first; a list says whether a book is described, never how"
        );
        let (_, _, body) = call(&app, authorized("GET", "/api/v1/books/started", &bob, None)).await;
        assert_eq!(json(&body), serde_json::json!([]));
    }

    #[tokio::test]
    async fn a_member_plans_a_series_finds_it_planned_everywhere_and_takes_it_off() {
        let temp = TempDatabase::open();
        let alice = logged_in(&temp, "alice", "member");
        let bob = logged_in(&temp, "bob", "member");
        let (library, berserk) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('Manga', 'manga')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                conn.execute("INSERT INTO series (name) VALUES ('Berserk')", [])
                    .unwrap();
                let berserk = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                    [library, berserk],
                )
                .unwrap();
                Ok((library, berserk))
            })
            .unwrap();
        let app = books_app(temp.state(Mailer::Disabled));
        let planned_uri = format!("/api/v1/series/{berserk}/planned");
        let list_uri = format!("/api/v1/libraries/{library}/series");
        let series_uri = format!("/api/v1/series/{berserk}");
        let planned_flags = |app: &Router, token: &str| {
            let (app, token) = (app.clone(), token.to_string());
            let (list_uri, series_uri) = (list_uri.clone(), series_uri.clone());
            async move {
                let (_, _, list) = call(&app, authorized("GET", &list_uri, &token, None)).await;
                let (_, _, one) = call(&app, authorized("GET", &series_uri, &token, None)).await;
                (
                    json(&list)[0]["planned"].clone(),
                    json(&one)["planned"].clone(),
                )
            }
        };

        for _ in 0..2 {
            let (status, _, body) = call(&app, authorized("PUT", &planned_uri, &alice, None)).await;
            assert_eq!(status, StatusCode::NO_CONTENT, "twice is fine");
            assert!(body.is_empty());
        }

        let (status, _, body) = call(
            &app,
            authorized("GET", "/api/v1/series/planned", &alice, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "`planned` is no series id");
        assert_eq!(
            json(&body),
            serde_json::json!([{
                "id": berserk,
                "name": "Berserk",
                "start_release_year": null,
                "end_release_year": null,
                "book_count": 0,
                "finished_count": 0,
                "score": null,
                "initial": "B",
                "planned": true,
                "library_ids": [library],
            }]),
            "listed once, as a search finds a series"
        );
        assert_eq!(
            planned_flags(&app, &alice).await,
            (true.into(), true.into())
        );

        let (_, _, body) = call(
            &app,
            authorized("GET", "/api/v1/series/planned", &bob, None),
        )
        .await;
        assert_eq!(
            json(&body),
            serde_json::json!([]),
            "alice's plan isn't bob's"
        );
        assert_eq!(
            planned_flags(&app, &bob).await,
            (false.into(), false.into())
        );

        for _ in 0..2 {
            let (status, _, body) =
                call(&app, authorized("DELETE", &planned_uri, &alice, None)).await;
            assert_eq!(status, StatusCode::NO_CONTENT, "twice is fine");
            assert!(body.is_empty());
        }
        let (_, _, body) = call(
            &app,
            authorized("GET", "/api/v1/series/planned", &alice, None),
        )
        .await;
        assert_eq!(json(&body), serde_json::json!([]));
        assert_eq!(
            planned_flags(&app, &alice).await,
            (false.into(), false.into())
        );
    }

    #[tokio::test]
    async fn planning_a_series_that_does_not_exist_answers_404_either_way() {
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));

        for method in ["PUT", "DELETE"] {
            let (status, _, body) = call(
                &app,
                authorized(method, "/api/v1/series/999/planned", &member, None),
            )
            .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "not_found" }),
                "{method}"
            );
        }
    }

    #[tokio::test]
    async fn members_score_a_series_each_sees_their_own_score_and_the_average_and_sorts_by_theirs()
    {
        let temp = TempDatabase::open();
        let alice = logged_in(&temp, "alice", "member");
        let bob = logged_in(&temp, "bob", "member");
        let (library, [berserk, monster, _pluto]) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('Manga', 'manga')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                let series = |name: &str| {
                    conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
                        .unwrap();
                    let id = conn.last_insert_rowid();
                    conn.execute(
                        "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                        [library, id],
                    )
                    .unwrap();
                    id
                };
                Ok((
                    library,
                    [series("Berserk"), series("Monster"), series("Pluto")],
                ))
            })
            .unwrap();
        let app = books_app(temp.state(Mailer::Disabled));
        let score_uri = |series: i64| format!("/api/v1/series/{series}/my_score");
        let scored = |series: i64, token: &str, score: i64| {
            let (app, uri, token) = (app.clone(), score_uri(series), token.to_string());
            async move {
                let body = serde_json::json!({ "score": score });
                let (status, _, body) =
                    call(&app, authorized("PUT", &uri, &token, Some(body))).await;
                assert_eq!(status, StatusCode::OK, "{uri} {score}");
                json(&body)
            }
        };
        let scores = |my: Option<i64>, average: Option<f64>, count: i64| serde_json::json!({ "my_score": my, "average_score": average, "score_count": count });

        assert_eq!(
            scored(berserk, &alice, 8).await,
            scores(Some(8), Some(8.0), 1)
        );
        assert_eq!(
            scored(berserk, &bob, 6).await,
            scores(Some(6), Some(7.0), 2)
        );
        assert_eq!(
            scored(berserk, &bob, 7).await,
            scores(Some(7), Some(7.5), 2),
            "a second score replaces the first"
        );
        let details = |token: &str| {
            let (app, uri, token) = (
                app.clone(),
                format!("/api/v1/series/{berserk}"),
                token.to_string(),
            );
            async move {
                let (_, _, body) = call(&app, authorized("GET", &uri, &token, None)).await;
                let body = json(&body);
                scores(
                    body["my_score"].as_i64(),
                    body["average_score"].as_f64(),
                    body["score_count"].as_i64().unwrap(),
                )
            }
        };
        assert_eq!(details(&alice).await, scores(Some(8), Some(7.5), 2));
        assert_eq!(details(&bob).await, scores(Some(7), Some(7.5), 2));

        scored(monster, &alice, 3).await;
        let names = |query: &str, token: &str| {
            let uri = format!("/api/v1/libraries/{library}/series{query}");
            let (app, token) = (app.clone(), token.to_string());
            async move { field_of_each(&app, &uri, &token, "name").await }
        };
        for (query, token, expected) in [
            ("?sort=my_score", &alice, ["Berserk", "Monster", "Pluto"]),
            (
                "?sort=my_score&direction=asc",
                &alice,
                ["Monster", "Berserk", "Pluto"],
            ),
            ("?sort=my_score", &bob, ["Berserk", "Monster", "Pluto"]),
            (
                "?sort=my_score&direction=asc",
                &bob,
                ["Berserk", "Monster", "Pluto"],
            ),
        ] {
            assert_eq!(names(query, token).await, expected, "{query}");
        }

        for _ in 0..2 {
            let (status, _, body) = call(
                &app,
                authorized("DELETE", &score_uri(berserk), &alice, None),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "twice is fine");
            assert_eq!(json(&body), scores(None, Some(7.0), 1), "bob's score stays");
        }
        assert_eq!(details(&alice).await, scores(None, Some(7.0), 1));
        assert_eq!(
            names("?sort=my_score&direction=asc", &alice).await,
            ["Monster", "Berserk", "Pluto"],
            "unscored again: by name among the unscored"
        );
    }

    #[tokio::test]
    async fn a_score_outside_1_to_10_or_for_a_series_that_does_not_exist_is_refused() {
        let temp = TempDatabase::open();
        let member = logged_in(&temp, "bob", "member");
        let series = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('Berserk')", [])
                    .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        let app = books_app(temp.state(Mailer::Disabled));
        let uri = format!("/api/v1/series/{series}/my_score");

        for (body, key) in [
            (serde_json::json!({ "score": 0 }), "invalid_score"),
            (serde_json::json!({ "score": 11 }), "invalid_score"),
            (serde_json::json!({ "score": -1 }), "invalid_score"),
            (serde_json::json!({ "score": 7.5 }), "invalid_request"),
            (serde_json::json!({ "score": "7" }), "invalid_request"),
            (serde_json::json!({ "score": null }), "invalid_request"),
            (serde_json::json!({}), "invalid_request"),
        ] {
            let (status, _, answer) =
                call(&app, authorized("PUT", &uri, &member, Some(body.clone()))).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(json(&answer), serde_json::json!({ "error": key }), "{body}");
        }
        let (_, _, answer) = call(
            &app,
            authorized("GET", &format!("/api/v1/series/{series}"), &member, None),
        )
        .await;
        assert_eq!(json(&answer)["score_count"], 0, "nothing was stored");

        let unknown = format!("/api/v1/series/{}/my_score", series + 100);
        for (method, body) in [
            ("PUT", Some(serde_json::json!({ "score": 5 }))),
            ("DELETE", None),
        ] {
            let (status, _, answer) = call(&app, authorized(method, &unknown, &member, body)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": "not_found" }),
                "{method}"
            );
        }
        let (status, _, answer) = call(
            &app,
            authorized(
                "PUT",
                &unknown,
                &member,
                Some(serde_json::json!({ "score": 11 })),
            ),
        )
        .await;
        assert_eq!(
            (status, json(&answer)),
            (
                StatusCode::BAD_REQUEST,
                serde_json::json!({ "error": "invalid_score" })
            ),
            "the score is checked before the series is looked up"
        );
    }

    #[tokio::test]
    async fn the_lists_and_a_book_carry_the_callers_own_progress() {
        let temp = TempDatabase::open();
        let alice = logged_in(&temp, "alice", "member");
        let bob = logged_in(&temp, "bob", "member");
        let (library, series, first, second) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('Manga', 'comics')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                conn.execute("INSERT INTO series (name) VALUES ('Berserk')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                    [library, series],
                )
                .unwrap();
                let mut books = Vec::new();
                for volume in 1..=2 {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, series) \
                         VALUES ('Berserk', 'Kentaro Miura', 'cbz', 'ja', '', ?1, ?2, ?3)",
                        rusqlite::params![format!("/books/Berserk v{volume}.cbz"), volume, series],
                    )
                    .unwrap();
                    books.push(conn.last_insert_rowid());
                }
                let alice_id: i64 = conn
                    .query_row("SELECT id FROM users WHERE username = 'alice'", [], |row| {
                        row.get(0)
                    })
                    .unwrap();
                conn.execute(
                    "INSERT INTO reading_progress (user_id, book_id, position, total, finished) \
                     VALUES (?1, ?2, 9, 10, 1), (?1, ?3, 3, 10, 0)",
                    [alice_id, books[0], books[1]],
                )
                .unwrap();
                Ok((library, series, books[0], books[1]))
            })
            .unwrap();
        let app = books_app(temp.state(Mailer::Disabled));
        let finished = serde_json::json!({ "position": 9, "total": 10, "finished": true });
        let started = serde_json::json!({ "position": 3, "total": 10, "finished": false });
        let unread = serde_json::json!({ "position": null, "total": null, "finished": false });

        let series_list = format!("/api/v1/libraries/{library}/series");
        let books = format!("/api/v1/series/{series}/books");
        for (token, finished_count, progress) in [
            (&alice, 1, [finished.clone(), started.clone()]),
            (&bob, 0, [unread.clone(), unread.clone()]),
        ] {
            let (_, _, body) = call(&app, authorized("GET", &series_list, token, None)).await;
            assert_eq!(json(&body)[0]["finished_count"], finished_count);
            let (_, _, body) = call(&app, authorized("GET", &books, token, None)).await;
            let listed: Vec<_> = json(&body)
                .as_array()
                .unwrap()
                .iter()
                .map(|book| (book["id"].clone(), book["progress"].clone()))
                .collect();
            assert_eq!(
                listed,
                [
                    (first.into(), progress[0].clone()),
                    (second.into(), progress[1].clone())
                ]
            );
        }
        let (_, _, body) = call(
            &app,
            authorized("GET", &format!("/api/v1/books/{second}"), &alice, None),
        )
        .await;
        assert_eq!(json(&body)["progress"], started);
    }

    #[tokio::test]
    async fn a_book_opens_in_the_callers_mode_for_its_series_over_http() {
        let temp = TempDatabase::open();
        let (series, manga, scan) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('berserk')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                let book = |format: &str, path: &str, direction: Option<&str>| {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         series, reading_direction) \
                         VALUES ('Berserk', 'Kentaro Miura', ?1, 'ja', '', ?2, ?3, ?4)",
                        rusqlite::params![format, path, series, direction],
                    )
                    .unwrap();
                    conn.last_insert_rowid()
                };
                let manga = book("cbz", "/manga/Berserk v01.cbz", Some("rtl"));
                let scan = book("pdf", "/manga/Berserk v02.pdf", None);
                Ok((series, manga, scan))
            })
            .unwrap();
        let alice = logged_in(&temp, "alice", "member");
        let bob = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        let mode_of = |book: i64, token: &str| {
            authorized("GET", &format!("/api/v1/books/{book}"), token, None)
        };
        let choose = |series: i64, body: serde_json::Value| {
            authorized(
                "PUT",
                &format!("/api/v1/series/{series}/reading_mode"),
                &alice,
                Some(body),
            )
        };
        async fn mode(app: &Router, request: Request<Body>) -> serde_json::Value {
            let (status, _, body) = call(app, request).await;
            assert_eq!(status, StatusCode::OK);
            json(&body)["reading_mode"].clone()
        }

        assert_eq!(
            mode(&app, mode_of(manga, &alice)).await,
            "rtl",
            "the file's"
        );
        assert_eq!(
            mode(&app, mode_of(scan, &alice)).await,
            "continuous",
            "a PDF's"
        );

        let (status, _, body) =
            call(&app, choose(series, serde_json::json!({ "mode": "ltr" }))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body), serde_json::json!({ "mode": "ltr" }));
        assert_eq!(mode(&app, mode_of(manga, &alice)).await, "ltr");
        assert_eq!(
            mode(&app, mode_of(scan, &alice)).await,
            "ltr",
            "the whole series"
        );
        assert_eq!(mode(&app, mode_of(manga, &bob)).await, "rtl", "bob's own");

        for (body, key) in [
            (
                serde_json::json!({ "mode": "sideways" }),
                "invalid_reading_mode",
            ),
            (serde_json::json!({ "mode": "RTL" }), "invalid_reading_mode"),
            (serde_json::json!({ "mode": "" }), "invalid_reading_mode"),
            (serde_json::json!({ "mode": 3 }), "invalid_request"),
            (serde_json::json!({}), "invalid_request"),
        ] {
            let (status, _, answer) = call(&app, choose(series, body.clone())).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(json(&answer), serde_json::json!({ "error": key }), "{body}");
        }
        let (status, _, answer) = call(
            &app,
            choose(series + 1, serde_json::json!({ "mode": "rtl" })),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&answer), serde_json::json!({ "error": "not_found" }));
        assert_eq!(mode(&app, mode_of(manga, &alice)).await, "ltr", "unchanged");
    }

    #[tokio::test]
    async fn a_member_gives_a_library_a_mode_its_series_open_in_over_http() {
        let temp = TempDatabase::open();
        let (library, series, scan) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('Manga', 'manga')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                conn.execute("INSERT INTO series (name) VALUES ('berserk')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                    [library, series],
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, series) \
                     VALUES ('Berserk', 'Kentaro Miura', 'pdf', 'ja', '', '/manga/v01.pdf', ?1)",
                    [series],
                )
                .unwrap();
                Ok((library, series, conn.last_insert_rowid()))
            })
            .unwrap();
        let alice = logged_in(&temp, "alice", "member");
        let bob = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        let uri = format!("/api/v1/libraries/{library}/reading_mode");
        let book = format!("/api/v1/books/{scan}");
        async fn field(app: &Router, request: Request<Body>, name: &str) -> serde_json::Value {
            let (status, _, body) = call(app, request).await;
            assert_eq!(status, StatusCode::OK);
            json(&body)[name].clone()
        }
        let opens_in = |token: &str| authorized("GET", &book, token, None);
        let libraries = |token: &str| authorized("GET", "/api/v1/libraries", token, None);

        assert_eq!(
            field(&app, opens_in(&alice), "reading_mode").await,
            "rtl",
            "a PDF in a manga library"
        );
        let (_, _, listed) = call(&app, libraries(&alice)).await;
        assert_eq!(json(&listed)[0]["id"], library);
        assert_eq!(json(&listed)[0]["reading_mode"], serde_json::Value::Null);

        let continuous = serde_json::json!({ "mode": "continuous" });
        let (status, _, body) = call(
            &app,
            authorized("PUT", &uri, &alice, Some(continuous.clone())),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body), continuous);
        assert_eq!(
            field(&app, opens_in(&alice), "reading_mode").await,
            "continuous"
        );
        assert_eq!(field(&app, opens_in(&bob), "reading_mode").await, "rtl");
        let (_, _, listed) = call(&app, libraries(&alice)).await;
        assert_eq!(json(&listed)[0]["reading_mode"], "continuous");
        let (_, _, listed) = call(&app, libraries(&bob)).await;
        assert_eq!(json(&listed)[0]["id"], library);
        assert_eq!(
            json(&listed)[0]["reading_mode"],
            serde_json::Value::Null,
            "bob's own"
        );

        for _ in 0..2 {
            let (status, _, body) = call(&app, authorized("DELETE", &uri, &alice, None)).await;
            assert_eq!(status, StatusCode::NO_CONTENT);
            assert!(body.is_empty());
        }
        assert_eq!(field(&app, opens_in(&alice), "reading_mode").await, "rtl");

        let (status, _, answer) = call(
            &app,
            authorized(
                "PUT",
                &uri,
                &alice,
                Some(serde_json::json!({ "mode": "sideways" })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(
            json(&answer),
            serde_json::json!({ "error": "invalid_reading_mode" })
        );
        let missing = format!("/api/v1/libraries/{}/reading_mode", library + 1);
        for request in [
            authorized("PUT", &missing, &alice, Some(continuous.clone())),
            authorized("DELETE", &missing, &alice, None),
        ] {
            let (status, _, answer) = call(&app, request).await;
            assert_eq!(status, StatusCode::NOT_FOUND);
            assert_eq!(json(&answer), serde_json::json!({ "error": "not_found" }));
        }

        call(&app, authorized("PUT", &uri, &alice, Some(continuous))).await;
        call(
            &app,
            authorized(
                "PUT",
                &format!("/api/v1/series/{series}/reading_mode"),
                &alice,
                Some(serde_json::json!({ "mode": "ltr" })),
            ),
        )
        .await;
        assert_eq!(
            field(&app, opens_in(&alice), "reading_mode").await,
            "ltr",
            "the series' own beats the library's"
        );
    }

    #[tokio::test]
    async fn the_series_and_book_lists_answer_in_reading_order() {
        let temp = TempDatabase::open();
        // Inserted against the expected order, so the id order would be the wrong one.
        let (library, alpha) = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('/books', 'books')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                let mut series = Vec::new();
                for name in ["zeta", "alpha"] {
                    conn.execute("INSERT INTO series (name) VALUES (?1)", [name])
                        .unwrap();
                    let id = conn.last_insert_rowid();
                    conn.execute(
                        "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                        [library, id],
                    )
                    .unwrap();
                    series.push(id);
                }
                let alpha = series[1];
                for volume in [2, 1] {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, series) \
                         VALUES ('Alpha', 'Unknown Author', 'cbz', 'Unknown', '', ?1, ?2, ?3)",
                        rusqlite::params![format!("/books/Alpha v{volume}.cbz"), volume, alpha],
                    )
                    .unwrap();
                }
                Ok((library, alpha))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        let field = |body: &[u8], name: &str| -> Vec<serde_json::Value> {
            json(body)
                .as_array()
                .unwrap()
                .iter()
                .map(|row| row[name].clone())
                .collect()
        };

        let uri = format!("/api/v1/libraries/{library}/series");
        let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(field(&body, "name"), ["alpha", "zeta"]);

        let uri = format!("/api/v1/series/{alpha}/books");
        let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(field(&body, "volume_number"), [1, 2]);
    }

    #[tokio::test]
    async fn a_cover_comes_from_its_own_row_or_else_from_the_first_book_in_reading_order() {
        let temp = TempDatabase::open();
        // Each file holds its own name, so a body shows which cover was served. Rows name a file
        // in the cover folder.
        let cover = |name: &str| {
            temp.covers.write(name, name.as_bytes());
            name.to_string()
        };
        let [extra, two, three, zeta_own, zeta_book, library_own] = [
            "extra.png",
            "two.png",
            "three.png",
            "zeta-own.png",
            "zeta-book.png",
            "library-own.png",
        ]
        .map(cover);
        let (volume_three, beta, zeta, library, own_library) = temp
            .db
            .setup_new_transaction(move |conn| {
                let add = |sql: &str, params: &[&dyn rusqlite::ToSql]| {
                    conn.execute(sql, params).unwrap();
                    conn.last_insert_rowid()
                };
                let series = |name: &str, cover: Option<&str>| {
                    add(
                        "INSERT INTO series (name, cover_image) VALUES (?1, ?2)",
                        &[&name, &cover],
                    )
                };
                let book = |series: i64, volume: Option<i64>, cover: Option<&str>| {
                    add(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, series, cover_image) \
                         VALUES ('Book', 'Unknown Author', 'cbz', 'Unknown', '', ?1, ?2, ?3, ?4)",
                        &[&uuid::Uuid::new_v4().to_string(), &volume, &series, &cover],
                    )
                };
                let library = |cover: Option<&str>| {
                    add(
                        "INSERT INTO library (library_name, library_type, cover_image) \
                         VALUES ('books', 'books', ?1)",
                        &[&cover],
                    )
                };
                let link = |library: i64, series: i64| {
                    add(
                        "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                        &[&library, &series],
                    );
                };

                // Beta's lowest id has a cover but no volume, and its volume 1 has no cover.
                let beta = series("Beta", None);
                book(beta, None, Some(extra.as_str()));
                book(beta, Some(1), None);
                let volume_three = book(beta, Some(3), Some(three.as_str()));
                book(beta, Some(2), Some(two.as_str()));
                let zeta = series("zeta", Some(zeta_own.as_str()));
                book(zeta, Some(1), Some(zeta_book.as_str()));
                let alpha = series("alpha", None);

                // "alpha" comes first by name but has no cover at all.
                let library_id = library(None);
                for series in [zeta, beta, alpha] {
                    link(library_id, series);
                }
                let own_library = library(Some(library_own.as_str()));
                link(own_library, zeta);
                Ok((volume_three, beta, zeta, library_id, own_library))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));

        for (uri, expected) in [
            (format!("/api/v1/covers/book/{volume_three}"), "three.png"),
            (format!("/api/v1/covers/series/{beta}"), "two.png"),
            (format!("/api/v1/covers/series/{zeta}"), "zeta-own.png"),
            (format!("/api/v1/covers/library/{library}"), "two.png"),
            (
                format!("/api/v1/covers/library/{own_library}"),
                "library-own.png",
            ),
        ] {
            let (status, headers, body) = call(&app, authorized("GET", &uri, &member, None)).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            assert_eq!(headers["content-type"], "image/png", "{uri}");
            assert_eq!(body, expected.as_bytes(), "{uri}");
        }
    }

    #[tokio::test]
    async fn a_cover_that_is_not_there_answers_404_json_and_an_unknown_kind_400_json() {
        let temp = TempDatabase::open();
        // A name in the cover folder whose file isn't there.
        let gone = "gone.png".to_string();
        let (coverless_book, gone_book, empty_series, empty_library) = temp
            .db
            .setup_new_transaction(move |conn| {
                let add = |sql: &str, params: &[&dyn rusqlite::ToSql]| {
                    conn.execute(sql, params).unwrap();
                    conn.last_insert_rowid()
                };
                let book = |cover: Option<&str>| {
                    add(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         cover_image) \
                         VALUES ('Book', 'Unknown Author', 'cbz', 'Unknown', '', ?1, ?2)",
                        &[&uuid::Uuid::new_v4().to_string(), &cover],
                    )
                };
                let coverless_book = book(None);
                let gone_book = book(Some(gone.as_str()));
                let empty_series = add("INSERT INTO series (name) VALUES ('empty')", &[]);
                let empty_library = add(
                    "INSERT INTO library (library_name, library_type) VALUES ('empty', 'books')",
                    &[],
                );
                add(
                    "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                    &[&empty_library, &empty_series],
                );
                Ok((coverless_book, gone_book, empty_series, empty_library))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));

        for uri in [
            format!("/api/v1/covers/book/{coverless_book}"),
            format!("/api/v1/covers/book/{gone_book}"),
            "/api/v1/covers/book/999".to_string(),
            format!("/api/v1/covers/series/{empty_series}"),
            "/api/v1/covers/series/999".to_string(),
            format!("/api/v1/covers/library/{empty_library}"),
            "/api/v1/covers/library/999".to_string(),
        ] {
            let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "not_found" }),
                "{uri}"
            );
        }

        for uri in [
            "/api/v1/covers/author/1",
            "/api/v1/covers/Book/1",
            "/api/v1/covers/book/abc",
        ] {
            let (status, _, body) = call(&app, authorized("GET", uri, &member, None)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "invalid_request" }),
                "{uri}"
            );
        }
    }

    /// A series in a library, with two volumes covered by `first.png` and `second.png`; each file
    /// holds its own name. Answers the series', the second volume's and the library's ids.
    fn covered_series(temp: &TempDatabase) -> (i64, i64, i64) {
        for name in ["first.png", "second.png"] {
            temp.covers.write(name, name.as_bytes());
        }
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('berserk')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                for (volume, cover) in [(1, "first.png"), (2, "second.png")] {
                    conn.execute(
                        "INSERT INTO books (title, author, format, language, tags, file_path, \
                         volume_number, series, cover_image) \
                         VALUES ('Berserk', 'Kentaro Miura', 'cbz', 'ja', '', ?1, ?2, ?3, ?4)",
                        rusqlite::params![
                            format!("/books/Berserk v{volume}.cbz"),
                            volume,
                            series,
                            cover
                        ],
                    )
                    .unwrap();
                }
                let second = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO library (library_name, library_type) VALUES ('manga', 'comics')",
                    [],
                )
                .unwrap();
                let library = conn.last_insert_rowid();
                conn.execute(
                    "INSERT INTO library_elements (library_id, series_id) VALUES (?1, ?2)",
                    [library, series],
                )
                .unwrap();
                Ok((series, second, library))
            })
            .unwrap()
    }

    /// The body of the cover that `GET uri` serves.
    async fn served_cover(app: &Router, token: &str, uri: &str) -> Vec<u8> {
        let (status, _, body) = call(app, authorized("GET", uri, token, None)).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        body
    }

    #[tokio::test]
    async fn an_admin_chooses_covers_and_the_cover_route_serves_them_until_they_are_deleted() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let (series, second, library) = covered_series(&temp);
        let app = books_app(temp.state(Mailer::Disabled));
        let series_cover = format!("/api/v1/series/{series}/cover");
        let library_cover = format!("/api/v1/libraries/{library}/cover");
        let shown_for_series = format!("/api/v1/covers/series/{series}");
        let shown_for_library = format!("/api/v1/covers/library/{library}");

        for (uri, body) in [
            (&series_cover, serde_json::json!({ "book_id": second })),
            (&library_cover, serde_json::json!({ "series_id": series })),
        ] {
            let (status, _, answer) = call(&app, authorized("PUT", uri, &admin, Some(body))).await;
            assert_eq!(status, StatusCode::NO_CONTENT, "{uri}");
            assert!(answer.is_empty(), "{uri}");
        }
        assert_eq!(
            served_cover(&app, &admin, &shown_for_series).await,
            b"second.png"
        );
        assert_eq!(
            served_cover(&app, &admin, &shown_for_library).await,
            b"second.png"
        );

        let (status, _, _) = call(&app, authorized("DELETE", &series_cover, &admin, None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            served_cover(&app, &admin, &shown_for_series).await,
            b"first.png",
            "the first volume's again"
        );
        assert_eq!(
            served_cover(&app, &admin, &shown_for_library).await,
            b"second.png",
            "the library keeps the picture it was given"
        );

        let (status, _, _) = call(&app, authorized("DELETE", &library_cover, &admin, None)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            served_cover(&app, &admin, &shown_for_library).await,
            b"first.png",
            "its series' again"
        );
    }

    #[tokio::test]
    async fn a_cover_choice_answers_400_or_404_json_and_only_an_admin_makes_one() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let (series, second, library) = covered_series(&temp);
        let monster = scanned_series(&temp, "monster");
        let app = books_app(temp.state(Mailer::Disabled));
        let series_cover = format!("/api/v1/series/{series}/cover");
        let library_cover = format!("/api/v1/libraries/{library}/cover");

        for (method, uri, body, status, key) in [
            // A book no series has, a body without `book_id`, a series the library doesn't hold.
            (
                "PUT",
                series_cover.clone(),
                Some(serde_json::json!({ "book_id": second + 100 })),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                "PUT",
                series_cover.clone(),
                Some(serde_json::json!({ "series_id": series })),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                "PUT",
                library_cover.clone(),
                Some(serde_json::json!({ "series_id": monster })),
                StatusCode::BAD_REQUEST,
                "invalid_request",
            ),
            (
                "PUT",
                "/api/v1/series/999/cover".to_string(),
                Some(serde_json::json!({ "book_id": second })),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                "DELETE",
                "/api/v1/series/999/cover".to_string(),
                None,
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                "PUT",
                "/api/v1/libraries/999/cover".to_string(),
                Some(serde_json::json!({ "series_id": series })),
                StatusCode::NOT_FOUND,
                "not_found",
            ),
            (
                "DELETE",
                "/api/v1/libraries/999/cover".to_string(),
                None,
                StatusCode::NOT_FOUND,
                "not_found",
            ),
        ] {
            let (answered, _, answer) = call(&app, authorized(method, &uri, &admin, body)).await;
            assert_eq!(answered, status, "{method} {uri}");
            assert_eq!(
                json(&answer),
                serde_json::json!({ "error": key }),
                "{method} {uri}"
            );
        }

        for (method, uri, body) in [
            (
                "PUT",
                &series_cover,
                Some(serde_json::json!({ "book_id": second })),
            ),
            ("DELETE", &series_cover, None),
            (
                "PUT",
                &library_cover,
                Some(serde_json::json!({ "series_id": series })),
            ),
            ("DELETE", &library_cover, None),
        ] {
            let (status, _, answer) = call(&app, authorized(method, uri, &member, body)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
            assert_eq!(json(&answer), serde_json::json!({ "error": "forbidden" }));
        }

        let stored: (Option<String>, Option<String>) = temp
            .db
            .setup_new_transaction(|conn| {
                Ok(conn
                    .query_row(
                        "SELECT (SELECT cover_image FROM series WHERE id = ?1), \
                         (SELECT cover_image FROM library WHERE id = ?2)",
                        [series, library],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .unwrap())
            })
            .unwrap();
        assert_eq!(stored, (None, None), "nothing refused was stored");
    }

    #[tokio::test]
    async fn a_books_file_streams_and_a_folder_or_a_file_gone_answers_404_json() {
        let temp = TempDatabase::open();
        let files = TempDir::new();
        let path = |relative: &str| files.path().join(relative).to_string_lossy().into_owned();
        files.write("A Quiet Sea.pdf", b"%PDF-1.7 tiny");
        files.write("The Long Road/001.png", b"page");
        let (pdf, folder, gone) = (
            path("A Quiet Sea.pdf"),
            path("The Long Road"),
            path("Gone.pdf"),
        );
        let books = files.path().to_path_buf();
        let (pdf_book, folder_book, gone_book) = temp
            .db
            .setup_new_transaction(move |conn| {
                let directory = insert_directory_row(conn, &books);
                Ok((
                    insert_book_file(conn, directory, "pdf", &pdf),
                    insert_book_file(conn, directory, "image_comic", &folder),
                    insert_book_file(conn, directory, "pdf", &gone),
                ))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));

        let uri = format!("/api/v1/books/{pdf_book}/file");
        let (status, headers, body) = call(&app, authorized("GET", &uri, &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers["content-type"], "application/pdf");
        assert_eq!(body, b"%PDF-1.7 tiny");

        // An image-folder book's stored path is its folder.
        for book in [folder_book, gone_book] {
            let uri = format!("/api/v1/books/{book}/file");
            let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "not_found" }),
                "{uri}"
            );
        }
    }

    /// A directory row for `folder`, written with plain SQL; answers its id.
    fn insert_directory_row(conn: &rusqlite::Connection, folder: &std::path::Path) -> i64 {
        conn.execute(
            "INSERT INTO directories (path) VALUES (?1)",
            [folder.to_string_lossy()],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    /// A book of `format` at `file_path` in `directory`, written with plain SQL; answers its id.
    fn insert_book_file(
        conn: &rusqlite::Connection,
        directory: impl Into<Option<i64>>,
        format: &str,
        file_path: &str,
    ) -> i64 {
        conn.execute(
            "INSERT INTO books (title, author, format, language, tags, file_path, directory_id) \
             VALUES ('Book', 'Unknown Author', ?1, 'Unknown', '', ?2, ?3)",
            rusqlite::params![format, file_path, directory.into()],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    #[tokio::test]
    async fn the_pages_of_an_image_folder_and_a_cbz_are_listed_and_served_in_natural_order() {
        let temp = TempDatabase::open();
        let files = TempDir::new();
        for (name, contents) in [("10.png", "ten"), ("2.png", "two"), ("1.png", "one")] {
            files.write(&format!("The Long Road/{name}"), contents.as_bytes());
        }
        let cbz = files.write_cbz(
            "A Quiet Sea.cbz",
            &[("p10.webp", b"ten"), ("p2.jpg", b"two")],
        );
        let folder = files.path().join("The Long Road");
        let (folder, cbz) = (
            folder.to_string_lossy().into_owned(),
            cbz.to_string_lossy().into_owned(),
        );
        let books = files.path().to_path_buf();
        let (folder_book, cbz_book) = temp
            .db
            .setup_new_transaction(move |conn| {
                let directory = insert_directory_row(conn, &books);
                Ok((
                    insert_book_file(conn, directory, "image_comic", &folder),
                    insert_book_file(conn, directory, "cbz", &cbz),
                ))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));

        for (book, count) in [(folder_book, 3), (cbz_book, 2)] {
            let uri = format!("/api/v1/books/{book}/pages");
            let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            // The pages hold words, not images, so none has a size.
            let numbers: Vec<serde_json::Value> = (1..=count)
                .map(
                    |number| serde_json::json!({ "number": number, "width": null, "height": null }),
                )
                .collect();
            assert_eq!(json(&body), serde_json::Value::Array(numbers), "{uri}");
        }

        for (book, number, content_type, contents) in [
            (folder_book, 1, "image/png", "one"),
            (folder_book, 3, "image/png", "ten"),
            (cbz_book, 1, "image/jpeg", "two"),
            (cbz_book, 2, "image/webp", "ten"),
        ] {
            let uri = format!("/api/v1/books/{book}/pages/{number}");
            let (status, headers, body) = call(&app, authorized("GET", &uri, &member, None)).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            assert_eq!(headers["content-type"], content_type, "{uri}");
            assert_eq!(body, contents.as_bytes(), "{uri}");
        }
    }

    #[tokio::test]
    async fn a_books_page_list_carries_each_pages_size_and_null_where_none_can_be_read() {
        let temp = TempDatabase::open();
        let files = TempDir::new();
        let jpeg = encoded_image(image::ImageFormat::Jpeg, 120, 180);
        let png = encoded_image(image::ImageFormat::Png, 180, 120);
        files.write("The Long Road/1.jpg", &jpeg);
        files.write("The Long Road/2.png", &png);
        let cbz = files.write_cbz(
            "A Quiet Sea.cbz",
            &[("1.png", &png), ("2.jpg", b"broken"), ("3.jpg", &jpeg)],
        );
        let folder = files.path().join("The Long Road");
        let (folder, cbz) = (
            folder.to_string_lossy().into_owned(),
            cbz.to_string_lossy().into_owned(),
        );
        let books = files.path().to_path_buf();
        let (folder_book, cbz_book) = temp
            .db
            .setup_new_transaction(move |conn| {
                let directory = insert_directory_row(conn, &books);
                Ok((
                    insert_book_file(conn, directory, "image_comic", &folder),
                    insert_book_file(conn, directory, "cbz", &cbz),
                ))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));

        for (book, expected) in [
            (
                folder_book,
                serde_json::json!([
                    { "number": 1, "width": 120, "height": 180 },
                    { "number": 2, "width": 180, "height": 120 },
                ]),
            ),
            (
                cbz_book,
                serde_json::json!([
                    { "number": 1, "width": 180, "height": 120 },
                    { "number": 2, "width": null, "height": null },
                    { "number": 3, "width": 120, "height": 180 },
                ]),
            ),
        ] {
            let uri = format!("/api/v1/books/{book}/pages");
            let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            assert_eq!(json(&body), expected, "{uri}");
        }
    }

    #[tokio::test]
    async fn a_page_that_is_not_there_answers_404_json_and_a_broken_archive_500_json() {
        let temp = TempDatabase::open();
        let files = TempDir::new();
        let path = |relative: &str| files.path().join(relative).to_string_lossy().into_owned();
        files.write("The Long Road/1.png", b"one");
        files.write("A Quiet Sea.pdf", b"%PDF-1.7");
        files.write("Broken.cbz", b"Rar! renamed to cbz");
        let (folder, pdf, broken, gone) = (
            path("The Long Road"),
            path("A Quiet Sea.pdf"),
            path("Broken.cbz"),
            path("Gone"),
        );
        let books = files.path().to_path_buf();
        let (folder_book, pdf_book, broken_book, gone_book) = temp
            .db
            .setup_new_transaction(move |conn| {
                let directory = insert_directory_row(conn, &books);
                Ok((
                    insert_book_file(conn, directory, "image_comic", &folder),
                    insert_book_file(conn, directory, "pdf", &pdf),
                    insert_book_file(conn, directory, "cbz", &broken),
                    insert_book_file(conn, directory, "image_comic", &gone),
                ))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        let answer = |status: StatusCode, key: &str| (status, serde_json::json!({ "error": key }));

        let cases = [
            (
                format!("/api/v1/books/{folder_book}/pages/0"),
                answer(StatusCode::NOT_FOUND, "not_found"),
            ),
            (
                format!("/api/v1/books/{folder_book}/pages/2"),
                answer(StatusCode::NOT_FOUND, "not_found"),
            ),
            (
                format!("/api/v1/books/{pdf_book}/pages"),
                answer(StatusCode::NOT_FOUND, "not_found"),
            ),
            (
                format!("/api/v1/books/{pdf_book}/pages/1"),
                answer(StatusCode::NOT_FOUND, "not_found"),
            ),
            (
                format!("/api/v1/books/{gone_book}/pages"),
                answer(StatusCode::NOT_FOUND, "not_found"),
            ),
            (
                "/api/v1/books/999/pages".to_string(),
                answer(StatusCode::NOT_FOUND, "not_found"),
            ),
            (
                "/api/v1/books/999/pages/1".to_string(),
                answer(StatusCode::NOT_FOUND, "not_found"),
            ),
            (
                format!("/api/v1/books/{folder_book}/pages/abc"),
                answer(StatusCode::BAD_REQUEST, "invalid_request"),
            ),
            (
                format!("/api/v1/books/{folder_book}/pages/-1"),
                answer(StatusCode::BAD_REQUEST, "invalid_request"),
            ),
            (
                format!("/api/v1/books/{broken_book}/pages"),
                answer(StatusCode::INTERNAL_SERVER_ERROR, "internal_error"),
            ),
            (
                format!("/api/v1/books/{broken_book}/pages/1"),
                answer(StatusCode::INTERNAL_SERVER_ERROR, "internal_error"),
            ),
        ];
        for (uri, (expected_status, expected_body)) in cases {
            let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
            assert_eq!(status, expected_status, "{uri}");
            assert_eq!(json(&body), expected_body, "{uri}");
        }
    }

    #[tokio::test]
    async fn an_audio_books_tracks_are_listed_and_each_served_as_its_audio_media_type() {
        let temp = TempDatabase::open();
        let files = TempDir::new();
        files.write("Dune/CD1/01 Opening.mp3", Silence::Mp3.bytes());
        files.write("Dune/CD2/01 Arrakis.flac", Silence::Flac.bytes());
        let m4b = files.write("Hyperion.m4b", Chaptered::M4b.bytes());
        let (folder, m4b) = (
            files.path().join("Dune").to_string_lossy().into_owned(),
            m4b.to_string_lossy().into_owned(),
        );
        let books = files.path().to_path_buf();
        let (folder_book, m4b_book) = temp
            .db
            .setup_new_transaction(move |conn| {
                let directory = insert_directory_row(conn, &books);
                Ok((
                    insert_book_file(conn, directory, "audio_folder", &folder),
                    insert_book_file(conn, directory, "audio", &m4b),
                ))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        let get = |uri: String| authorized("GET", &uri, &member, None);
        // A lossy codec's length runs to its last whole frame, past its seconds of sound.
        let lasts = |listed: &serde_json::Value, seconds: u64| {
            listed
                .as_u64()
                .is_some_and(|ms| (seconds * 1000..=seconds * 1000 + 200).contains(&ms))
        };

        let (status, _, body) =
            call(&app, get(format!("/api/v1/books/{folder_book}/tracks"))).await;
        assert_eq!(status, StatusCode::OK);
        let listing = json(&body);
        assert_eq!(listing["tracks"][0]["number"], 1);
        assert_eq!(listing["tracks"][0]["file_name"], "CD1/01 Opening.mp3");
        assert!(lasts(&listing["tracks"][0]["duration_ms"], 1), "{listing}");
        assert_eq!(
            listing["tracks"][1],
            serde_json::json!({ "number": 2, "file_name": "CD2/01 Arrakis.flac", "duration_ms": 1000 })
        );
        assert_eq!(listing["tracks"].as_array().unwrap().len(), 2);
        assert_eq!(
            listing["chapters"],
            serde_json::json!([
                { "track": 1, "start_ms": 0, "name": null },
                { "track": 2, "start_ms": 0, "name": null },
            ])
        );

        let (status, _, body) = call(&app, get(format!("/api/v1/books/{m4b_book}/tracks"))).await;
        assert_eq!(status, StatusCode::OK);
        let listing = json(&body);
        assert_eq!(listing["tracks"][0]["file_name"], "Hyperion.m4b");
        assert!(lasts(&listing["tracks"][0]["duration_ms"], 3), "{listing}");
        assert_eq!(
            listing["chapters"],
            serde_json::json!([
                { "track": 1, "start_ms": 0, "name": "Opening" },
                { "track": 1, "start_ms": 1000, "name": "Arrakis" },
                { "track": 1, "start_ms": 2000, "name": "Dune" },
            ])
        );

        for (uri, content_type, contents) in [
            (
                format!("/api/v1/books/{folder_book}/tracks/1"),
                "audio/mpeg",
                Silence::Mp3.bytes(),
            ),
            (
                format!("/api/v1/books/{m4b_book}/tracks/1"),
                "audio/mp4",
                Chaptered::M4b.bytes(),
            ),
            (
                format!("/api/v1/books/{m4b_book}/file"),
                "audio/mp4",
                Chaptered::M4b.bytes(),
            ),
        ] {
            let (status, headers, body) = call(&app, get(uri.clone())).await;
            assert_eq!(status, StatusCode::OK, "{uri}");
            assert_eq!(headers["content-type"], content_type, "{uri}");
            assert_eq!(body, contents, "{uri}");
        }
        let mut ranged = get(format!("/api/v1/books/{folder_book}/tracks/2"));
        ranged
            .headers_mut()
            .insert("range", "bytes=0-3".parse().unwrap());
        let (status, headers, body) = call(&app, ranged).await;
        assert_eq!(status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(headers["content-type"], "audio/flac");
        assert_eq!(body, b"fLaC");
    }

    #[tokio::test]
    async fn a_track_that_is_not_there_answers_404_json() {
        let temp = TempDatabase::open();
        let files = TempDir::new();
        let path = |relative: &str| files.path().join(relative).to_string_lossy().into_owned();
        files.write("Dune/1.flac", Silence::Flac.bytes());
        let deleted = files.write("Dune/2.flac", Silence::Flac.bytes());
        files.write("A Quiet Sea.epub", b"not audio");
        let (folder, epub, gone) = (path("Dune"), path("A Quiet Sea.epub"), path("Gone"));
        let books = files.path().to_path_buf();
        let (folder_book, epub_book, gone_book) = temp
            .db
            .setup_new_transaction(move |conn| {
                let directory = insert_directory_row(conn, &books);
                Ok((
                    insert_book_file(conn, directory, "audio_folder", &folder),
                    insert_book_file(conn, directory, "epub", &epub),
                    insert_book_file(conn, directory, "audio_folder", &gone),
                ))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));
        let not_found = (
            StatusCode::NOT_FOUND,
            serde_json::json!({ "error": "not_found" }),
        );
        let invalid = (
            StatusCode::BAD_REQUEST,
            serde_json::json!({ "error": "invalid_request" }),
        );

        let cases = [
            (format!("/api/v1/books/{folder_book}/tracks/0"), &not_found),
            (format!("/api/v1/books/{folder_book}/tracks/3"), &not_found),
            (format!("/api/v1/books/{epub_book}/tracks"), &not_found),
            (format!("/api/v1/books/{epub_book}/tracks/1"), &not_found),
            (format!("/api/v1/books/{gone_book}/tracks"), &not_found),
            (format!("/api/v1/books/{gone_book}/tracks/1"), &not_found),
            ("/api/v1/books/999/tracks".to_string(), &not_found),
            ("/api/v1/books/999/tracks/1".to_string(), &not_found),
            (format!("/api/v1/books/{folder_book}/tracks/abc"), &invalid),
            (format!("/api/v1/books/{folder_book}/tracks/-1"), &invalid),
        ];
        for (uri, (expected_status, expected_body)) in cases {
            let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
            assert_eq!(status, *expected_status, "{uri}");
            assert_eq!(json(&body), *expected_body, "{uri}");
        }

        std::fs::remove_file(deleted).unwrap();
        let uri = format!("/api/v1/books/{folder_book}/tracks");
        let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body)["tracks"].as_array().unwrap().len(), 1);
        let uri = format!("/api/v1/books/{folder_book}/tracks/2");
        let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(json(&body), not_found.1);
    }

    #[tokio::test]
    async fn a_file_outside_where_the_server_serves_from_answers_404_json_on_every_route() {
        let temp = TempDatabase::open();
        let files = TempDir::new();
        let path = |relative: &str| files.path().join(relative).to_string_lossy().into_owned();
        files.write_cbz("books/Unplaced.cbz", &[("1.png", b"page")]);
        files.write_cbz("elsewhere/Secret.cbz", &[("1.png", b"secret page")]);
        files.write("elsewhere/secret.png", b"secret cover");
        // A cover name that climbs out of the cover folder into `files`.
        let climbing = format!(
            "../{}/elsewhere/secret.png",
            files.path().file_name().unwrap().to_string_lossy()
        );
        let (books, unplaced, outside) = (
            files.path().join("books"),
            path("books/Unplaced.cbz"),
            path("elsewhere/Secret.cbz"),
        );
        let (unplaced_book, outside_book) = temp
            .db
            .setup_new_transaction(move |conn| {
                let directory = insert_directory_row(conn, &books);
                let outside_book = insert_book_file(conn, directory, "cbz", &outside);
                conn.execute(
                    "UPDATE books SET cover_image = ?1 WHERE id = ?2",
                    rusqlite::params![climbing, outside_book],
                )
                .unwrap();
                Ok((insert_book_file(conn, None, "cbz", &unplaced), outside_book))
            })
            .unwrap();
        let member = logged_in(&temp, "bob", "member");
        let app = books_app(temp.state(Mailer::Disabled));

        let mut uris = vec![format!("/api/v1/covers/book/{outside_book}")];
        for book in [unplaced_book, outside_book] {
            for route in ["file", "pages", "pages/1", "tracks", "tracks/1"] {
                uris.push(format!("/api/v1/books/{book}/{route}"));
            }
        }
        for uri in uris {
            let (status, _, body) = call(&app, authorized("GET", &uri, &member, None)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "not_found" }),
                "{uri}"
            );
        }
    }

    #[tokio::test]
    async fn an_id_that_is_not_a_number_answers_400_json() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let app = books_app(temp.state(Mailer::Disabled));

        for (method, uri) in [
            ("GET", "/api/v1/books/abc"),
            ("GET", "/api/v1/books/abc/file"),
            ("GET", "/api/v1/libraries/abc/series"),
            ("GET", "/api/v1/series/abc/books"),
            ("DELETE", "/api/v1/libraries/abc"),
            ("GET", "/api/v1/books/99999999999999999999"),
        ] {
            let (status, _, body) = call(&app, authorized(method, uri, &admin, None)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {uri}");
            assert_eq!(
                json(&body),
                serde_json::json!({ "error": "invalid_request" }),
                "{method} {uri}"
            );
        }
    }

    /// A book of `format` with `page_count` pages, with plain SQL; answers its id.
    fn measured_book(
        temp: &TempDatabase,
        file_path: &str,
        format: &str,
        pages: Option<i64>,
    ) -> i64 {
        temp.db
            .setup_new_transaction(|conn| {
                conn.execute(
                    "INSERT INTO books (title, author, format, language, tags, file_path, \
                     page_count) VALUES ('Scan', 'Unknown Author', ?1, 'Unknown', '', ?2, ?3)",
                    rusqlite::params![format, file_path, pages],
                )
                .unwrap();
                Ok(conn.last_insert_rowid())
            })
            .unwrap()
    }

    #[tokio::test]
    async fn an_admin_adds_changes_and_removes_a_books_chapters_and_every_user_reads_them() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let scan = measured_book(&temp, "/books/scan.pdf", "pdf", Some(20));
        let app = books_app(temp.state(Mailer::Disabled));
        let chapters = format!("/api/v1/books/{scan}/chapters");

        let (status, _, body) = call(
            &app,
            authorized(
                "POST",
                &chapters,
                &admin,
                Some(serde_json::json!({ "name": "  Prologue ", "page": 0 })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let prologue = json(&body)["id"].as_i64().unwrap();
        assert_eq!(
            json(&body),
            serde_json::json!({ "id": prologue, "book_id": scan, "name": "Prologue", "page": 0 })
        );
        let (_, _, body) = call(
            &app,
            authorized(
                "POST",
                &chapters,
                &admin,
                Some(serde_json::json!({ "name": "Chapter 1", "page": 4 })),
            ),
        )
        .await;
        let first = json(&body)["id"].as_i64().unwrap();

        let (status, _, body) = call(&app, authorized("GET", &chapters, &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!([
                { "id": prologue, "book_id": scan, "name": "Prologue", "page": 0 },
                { "id": first, "book_id": scan, "name": "Chapter 1", "page": 4 },
            ])
        );

        let (status, _, body) = call(
            &app,
            authorized(
                "PATCH",
                &format!("/api/v1/chapters/{first}"),
                &admin,
                Some(serde_json::json!({ "page": 19 })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!({ "id": first, "book_id": scan, "name": "Chapter 1", "page": 19 })
        );

        let (status, _, body) = call(
            &app,
            authorized(
                "DELETE",
                &format!("/api/v1/chapters/{prologue}"),
                &admin,
                None,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(body.is_empty());
        let (_, _, body) = call(&app, authorized("GET", &chapters, &member, None)).await;
        assert_eq!(
            json(&body),
            serde_json::json!([{ "id": first, "book_id": scan, "name": "Chapter 1", "page": 19 }])
        );
    }

    #[tokio::test]
    async fn an_admin_marks_a_series_arcs_and_every_user_reads_them_as_its_timeline() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let first = measured_book(&temp, "/books/b1.cbz", "cbz", Some(200));
        let second = measured_book(&temp, "/books/b2.epub", "epub", None);
        let series = temp
            .db
            .setup_new_transaction(|conn| {
                conn.execute("INSERT INTO series (name) VALUES ('Berserk')", [])
                    .unwrap();
                let series = conn.last_insert_rowid();
                for (book, volume) in [(first, 1), (second, 2)] {
                    conn.execute(
                        "UPDATE books SET series = ?1, volume_number = ?2 WHERE id = ?3",
                        rusqlite::params![series, volume, book],
                    )
                    .unwrap();
                }
                Ok(series)
            })
            .unwrap();
        let app = books_app(temp.state(Mailer::Disabled));
        let add = |book: i64, body: serde_json::Value| {
            authorized(
                "POST",
                &format!("/api/v1/books/{book}/checkpoints"),
                &admin,
                Some(body),
            )
        };

        let (status, _, body) = call(
            &app,
            add(
                second,
                serde_json::json!({ "name": "Golden Age", "position": 40, "total": 400 }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let arc = json(&body)["id"].as_i64().unwrap();
        assert_eq!(
            json(&body),
            serde_json::json!({
                "id": arc, "book_id": second, "position": 40, "total": 400,
                "name": "Golden Age", "description": null, "parent_id": null,
            })
        );
        let (status, _, body) = call(
            &app,
            add(
                first,
                serde_json::json!({
                    "name": "Prologue", "description": "Before the Hawks",
                    "position": 3, "parent_id": arc,
                }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let sub_arc = json(&body)["id"].as_i64().unwrap();
        for (book, body, key) in [
            (
                second,
                serde_json::json!({ "name": "Eclipse", "position": 40 }),
                "invalid_checkpoint_position",
            ),
            (
                first,
                serde_json::json!({ "name": "Eclipse", "position": 3, "parent_id": sub_arc }),
                "invalid_checkpoint_parent",
            ),
            (
                first,
                serde_json::json!({ "name": "Eclipse", "position": 3, "description": "a".repeat(301) }),
                "invalid_checkpoint_description",
            ),
        ] {
            let (status, _, answer) = call(&app, add(book, body)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{key}");
            assert_eq!(json(&answer), serde_json::json!({ "error": key }));
        }

        let timeline = format!("/api/v1/series/{series}/checkpoints");
        let (status, _, body) = call(&app, authorized("GET", &timeline, &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body)
                .as_array()
                .unwrap()
                .iter()
                .map(|checkpoint| (checkpoint["id"].as_i64(), checkpoint["parent_id"].as_i64()))
                .collect::<Vec<_>>(),
            [(Some(sub_arc), Some(arc)), (Some(arc), None)],
            "volume 1's sub-arc first: the series' order, not the arcs'"
        );
        let checkpoint = format!("/api/v1/checkpoints/{sub_arc}");
        let mine = serde_json::json!({ "name": "Mine", "position": 0 });
        for (method, uri, body) in [
            (
                "POST",
                format!("/api/v1/books/{first}/checkpoints"),
                Some(mine.clone()),
            ),
            ("PATCH", checkpoint.clone(), Some(mine)),
            ("DELETE", checkpoint.clone(), None),
        ] {
            let (status, _, _) = call(&app, authorized(method, &uri, &member, body)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "a member's {method}");
        }

        let (status, _, body) = call(
            &app,
            authorized(
                "PATCH",
                &checkpoint,
                &admin,
                Some(
                    serde_json::json!({ "description": null, "parent_id": null, "position": 150 }),
                ),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!({
                "id": sub_arc, "book_id": first, "position": 150, "total": null,
                "name": "Prologue", "description": null, "parent_id": null,
            })
        );
        let (status, _, _) = call(
            &app,
            authorized(
                "PATCH",
                &checkpoint,
                &admin,
                Some(serde_json::json!({ "parent_id": arc })),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, _, body) = call(
            &app,
            authorized(
                "DELETE",
                &format!("/api/v1/checkpoints/{arc}"),
                &admin,
                None,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(body.is_empty());
        let (_, _, body) = call(&app, authorized("GET", &timeline, &member, None)).await;
        assert_eq!(
            json(&body),
            serde_json::json!([]),
            "the arc took its sub-arc along"
        );
        let (status, _, _) = call(
            &app,
            authorized("GET", "/api/v1/series/999/checkpoints", &member, None),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn a_member_reads_a_books_chapters_but_adds_changes_and_removes_none() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let member = logged_in(&temp, "bob", "member");
        let scan = measured_book(&temp, "/books/scan.pdf", "pdf", Some(20));
        let app = books_app(temp.state(Mailer::Disabled));
        let chapters = format!("/api/v1/books/{scan}/chapters");
        let (_, _, body) = call(
            &app,
            authorized(
                "POST",
                &chapters,
                &admin,
                Some(serde_json::json!({ "name": "Prologue", "page": 0 })),
            ),
        )
        .await;
        let prologue = json(&body)["id"].as_i64().unwrap();
        let chapter = format!("/api/v1/chapters/{prologue}");

        for (method, uri, body) in [
            (
                "POST",
                chapters.as_str(),
                Some(serde_json::json!({ "name": "Mine", "page": 1 })),
            ),
            (
                "PATCH",
                chapter.as_str(),
                Some(serde_json::json!({ "name": "Mine" })),
            ),
            ("DELETE", chapter.as_str(), None),
        ] {
            let (status, _, answer) = call(&app, authorized(method, uri, &member, body)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
            assert_eq!(json(&answer), serde_json::json!({ "error": "forbidden" }));
        }

        let (status, _, body) = call(&app, authorized("GET", &chapters, &member, None)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            json(&body),
            serde_json::json!([{ "id": prologue, "book_id": scan, "name": "Prologue", "page": 0 }]),
            "unchanged"
        );
    }

    #[tokio::test]
    async fn a_chapter_without_a_fitting_name_or_page_answers_400_and_one_of_nothing_404() {
        let temp = TempDatabase::open();
        let admin = logged_in(&temp, "alice", "admin");
        let scan = measured_book(&temp, "/books/scan.pdf", "pdf", Some(20));
        let flowing = measured_book(&temp, "/books/novel.epub", "epub", None);
        let app = books_app(temp.state(Mailer::Disabled));
        let chapters = format!("/api/v1/books/{scan}/chapters");
        let (_, _, body) = call(
            &app,
            authorized(
                "POST",
                &chapters,
                &admin,
                Some(serde_json::json!({ "name": "Prologue", "page": 19 })),
            ),
        )
        .await;
        let chapter = format!("/api/v1/chapters/{}", json(&body)["id"]);
        let flowing_chapters = format!("/api/v1/books/{flowing}/chapters");
        let long_name = "a".repeat(201);

        for (method, uri, body, key) in [
            (
                "POST",
                chapters.as_str(),
                serde_json::json!({ "name": " ", "page": 0 }),
                "invalid_name",
            ),
            (
                "POST",
                chapters.as_str(),
                serde_json::json!({ "name": long_name, "page": 0 }),
                "invalid_name",
            ),
            (
                "POST",
                chapters.as_str(),
                serde_json::json!({ "name": "Past the end", "page": 20 }),
                "invalid_chapter_page",
            ),
            (
                "POST",
                chapters.as_str(),
                serde_json::json!({ "name": "Before the start", "page": -1 }),
                "invalid_chapter_page",
            ),
            (
                "POST",
                flowing_chapters.as_str(),
                serde_json::json!({ "name": "Flowing", "page": 0 }),
                "invalid_chapter_page",
            ),
            (
                "POST",
                chapters.as_str(),
                serde_json::json!({ "name": "No page" }),
                "invalid_request",
            ),
            (
                "POST",
                chapters.as_str(),
                serde_json::json!({ "name": "Half a page", "page": 2.5 }),
                "invalid_request",
            ),
            (
                "PATCH",
                chapter.as_str(),
                serde_json::json!({}),
                "invalid_request",
            ),
            (
                "PATCH",
                chapter.as_str(),
                serde_json::json!({ "page": 20 }),
                "invalid_chapter_page",
            ),
            (
                "PATCH",
                chapter.as_str(),
                serde_json::json!({ "name": "" }),
                "invalid_name",
            ),
        ] {
            let (status, _, answer) =
                call(&app, authorized(method, uri, &admin, Some(body.clone()))).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{method} {uri} {body}");
            assert_eq!(json(&answer), serde_json::json!({ "error": key }), "{body}");
        }

        for (method, uri, body) in [
            ("GET", "/api/v1/books/999/chapters", None),
            (
                "POST",
                "/api/v1/books/999/chapters",
                Some(serde_json::json!({ "name": "Nowhere", "page": 0 })),
            ),
            (
                "PATCH",
                "/api/v1/chapters/999",
                Some(serde_json::json!({ "name": "Nowhere" })),
            ),
            ("DELETE", "/api/v1/chapters/999", None),
        ] {
            let (status, _, answer) = call(&app, authorized(method, uri, &admin, body)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}");
            assert_eq!(json(&answer), serde_json::json!({ "error": "not_found" }));
        }

        let (_, _, body) = call(&app, authorized("GET", &chapters, &admin, None)).await;
        assert_eq!(
            json(&body).as_array().map(Vec::len),
            Some(1),
            "only the first chapter"
        );
        assert_eq!(json(&body)[0]["page"], 19, "and as it was added");
    }
}
