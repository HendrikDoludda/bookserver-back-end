//! PowerPoint files of a reports library: read as they are opened, and changed texts saved into
//! the file. Nothing of their contents is in the database.

use std::{fs::File, path::Path, sync::Arc};

use crate::{
    api_models::{EditedPresentation, ReportPresentation, ShownSlide},
    documents::{entry_of, replace, with_file, with_unchanged},
    files,
    office::package::Package,
    powerpoint::{patch, presentation::Presentation},
    report_errors::ReportError,
    report_models::ReportKind,
};
use bookserver_core::{
    db::Database,
    error_types::{AppErrors, DatabaseError},
    models::WithId,
    scanner::cover_image_retriever::Picture,
};

/// The most a picture may unpack to; one is held whole for each request.
const MAX_PICTURE_BYTES: u64 = 32 * 1024 * 1024;

/// The PowerPoint file `id`; 404 `not_found` unless the user `user_id` sees its library, and for a
/// report of another kind.
pub async fn read(
    db: Arc<Database>,
    user_id: i64,
    id: i64,
) -> Result<WithId<ReportPresentation>, AppErrors> {
    files::on_disk(move || {
        with_file(&db, user_id, id, ReportKind::PowerPoint, |_, path| {
            let (_, presentation) = open(path)?;
            answer(&db, user_id, id, presentation)
        })
    })
    .await
}

/// Puts the changes of `edited` into the PowerPoint file `id`; refused as [`read`], 409
/// `report_changed` when the file isn't what the device opened.
pub async fn save(
    db: Arc<Database>,
    user_id: i64,
    id: i64,
    edited: EditedPresentation,
) -> Result<WithId<ReportPresentation>, AppErrors> {
    let EditedPresentation { based_on, changes } = edited;
    files::on_disk(move || {
        with_file(&db, user_id, id, ReportKind::PowerPoint, |report, path| {
            if report.revision != based_on {
                return Err(ReportError::Changed.into());
            }
            let (mut package, presentation) = open(path)?;
            if presentation.read_only.is_some() {
                return Err(ReportError::DocumentReadOnly.into());
            }
            let patch = patch::patch(&mut package, &presentation, changes)?;
            if patch.changes.is_empty() {
                return answer(&db, user_id, id, presentation);
            }
            let write = |file: &mut File| package.write(&patch.changes, file);
            let says = |package: &mut _| patch::says(package, &patch);
            replace(&db, id, &report, path, write, says)?;
            let (_, presentation) = open(path)?;
            answer(&db, user_id, id, presentation)
        })
    })
    .await
}

#[derive(Debug)]
pub struct FoundPicture {
    pub bytes: Vec<u8>,
    pub media_type: &'static str,
}

/// The picture at the place `number` in the PowerPoint file `id`; refused as [`read`], 409
/// `report_changed` when the file isn't as it was at `revision`.
pub async fn picture(
    db: Arc<Database>,
    user_id: i64,
    id: i64,
    number: usize,
    revision: i64,
) -> Result<FoundPicture, AppErrors> {
    let kind = ReportKind::PowerPoint;
    files::on_disk(move || {
        with_unchanged(&db, user_id, id, kind, revision, |path| {
            let file = File::open(path).map_err(files::disk_error)?;
            let mut package = Package::open(file)?;
            // Told by its bytes, so that no other part of the file is ever answered.
            let picture = package
                .bytes_at(number, MAX_PICTURE_BYTES)?
                .and_then(Picture::read)
                .ok_or(DatabaseError::EntryNotFound)?;
            Ok(FoundPicture {
                media_type: match picture.extension {
                    "jpg" => "image/jpeg",
                    "gif" => "image/gif",
                    "webp" => "image/webp",
                    _ => "image/png",
                },
                bytes: picture.bytes,
            })
        })
    })
    .await
}

fn open(path: &Path) -> Result<(Package<File>, Presentation), AppErrors> {
    let file = File::open(path).map_err(files::disk_error)?;
    let mut package = Package::open(file)?;
    let presentation = Presentation::read(&mut package)?;
    Ok((package, presentation))
}

fn answer(
    db: &Database,
    user_id: i64,
    id: i64,
    presentation: Presentation,
) -> Result<WithId<ReportPresentation>, AppErrors> {
    let (revision, entry) = entry_of(db, user_id, id)?;
    let slides = presentation.slides.into_iter().map(|read| ShownSlide {
        backdrop: read.backdrop,
        slide: read.slide,
    });
    Ok(WithId {
        id,
        data: ReportPresentation {
            entry,
            revision,
            read_only: presentation.read_only,
            width: presentation.width,
            height: presentation.height,
            backdrops: presentation.backdrops,
            slides: slides.collect(),
        },
    })
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use axum::Router;
    use serde_json::{json, Value};

    use super::*;
    use crate::{
        powerpoint::test_files::{
            change, deck, deck_with, opened, part, plain, title, PICTURE, SLIDE,
        },
        test_support::{reports_app, ReportFolder},
        word::test_files::word,
    };
    use bookserver_core::{
        data_models::scan_model::ScanProblem,
        test_support::{authorized, call, logged_in, restrict},
    };

    const TRIP: &str = "<a:p><a:r><a:t>Rome</a:t></a:r></a:p>";
    const SHOWN: &str =
        "<p:pic><p:blipFill><a:blip r:embed=\"rId9\"/></p:blipFill><p:spPr/></p:pic>";

    fn put(files: &ReportFolder, relative: &str, bytes: &[u8]) -> PathBuf {
        let path = files.put(relative, "");
        fs::write(&path, bytes).unwrap();
        path
    }

    /// A library with `Trip.pptx`, a title and a picture: its path and its id.
    fn trip() -> (ReportFolder, PathBuf, i64) {
        let files = ReportFolder::new();
        let path = put(&files, "Trip.pptx", &deck(&(title(TRIP) + SHOWN)));
        assert_eq!(files.scan().added, 1);
        let id = files.id_of("Trip.pptx");
        (files, path, id)
    }

    async fn opening(files: &ReportFolder, id: i64) -> Result<ReportPresentation, AppErrors> {
        let read = read(Arc::clone(&files.temp.db), files.user, id).await?;
        Ok(read.data)
    }

    async fn write(
        files: &ReportFolder,
        id: i64,
        based_on: i64,
        text: &str,
    ) -> Result<ReportPresentation, AppErrors> {
        let mut paragraph = plain(text);
        if let crate::office::text::Span::Text(text) = &mut paragraph.spans[0] {
            text.look.bold = Some(true);
        }
        let changes = vec![change(0, vec![paragraph])];
        let edited = EditedPresentation { based_on, changes };
        let saved = save(Arc::clone(&files.temp.db), files.user, id, edited).await?;
        Ok(saved.data)
    }

    fn says(bytes: &[u8], text: &str) -> bool {
        part(bytes, SLIDE).contains(&format!("<a:t>{text}</a:t>"))
    }

    fn is_changed(refused: AppErrors) -> bool {
        refused.module::<ReportError>() == Some(&ReportError::Changed)
    }

    fn is_missing(refused: AppErrors) -> bool {
        matches!(refused, AppErrors::Database(DatabaseError::EntryNotFound))
    }

    #[tokio::test]
    async fn a_presentation_is_opened_and_saved_into_its_file() {
        let (files, path, id) = trip();
        let first = opening(&files, id).await.unwrap();
        assert_eq!(first.entry.kind, ReportKind::PowerPoint);
        let saved = write(&files, id, first.revision, "Milan").await.unwrap();
        assert_eq!(saved.revision, first.revision + 1);
        assert!(says(&fs::read(&path).unwrap(), "Milan"));
        assert_eq!(files.names(), ["Trip.pptx"], "nothing left beside it");
        let scan = files.scan();
        assert_eq!((scan.updated, scan.unchanged), (0, 1), "its own write");

        let before = fs::metadata(&path).unwrap().modified().unwrap();
        let same = write(&files, id, saved.revision, "Milan").await.unwrap();
        assert_eq!(same.revision, saved.revision);
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), before);
    }

    #[tokio::test]
    async fn a_file_changed_since_it_was_opened_is_never_overwritten() {
        let (files, path, id) = trip();
        let theirs = deck(&title(&TRIP.replace("Rome", "Paris")));
        fs::write(&path, &theirs).unwrap();
        assert!(is_changed(write(&files, id, 0, "Milan").await.unwrap_err()));
        assert_eq!(fs::read(&path).unwrap(), theirs);
        write(&files, id, 1, "Milan").await.unwrap();
        assert!(is_changed(write(&files, id, 1, "Oslo").await.unwrap_err()));
        assert!(says(&fs::read(&path).unwrap(), "Milan"));
    }

    #[tokio::test]
    async fn a_new_file_that_reads_back_differently_replaces_nothing() {
        let (files, path, id) = trip();
        let before = fs::read(&path).unwrap();
        let mut package = Package::open(std::io::Cursor::new(before.clone())).unwrap();
        let edits = vec![change(0, vec![plain("Milan")])];
        let patch = patch::patch(&mut package, &opened(&before).unwrap(), edits).unwrap();
        let wrong = deck(&title(&TRIP.replace("Rome", "Mlan")));
        let refused = replace(
            &files.temp.db,
            id,
            &files.report(id),
            &path,
            |file| std::io::Write::write_all(file, &wrong),
            |package| patch::says(package, &patch),
        );
        assert_eq!(
            refused.unwrap_err().module::<ReportError>(),
            Some(&ReportError::DocumentNotSaved)
        );
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    #[tokio::test]
    async fn one_that_is_protected_is_only_read() {
        let files = ReportFolder::new();
        let file = deck_with(&[&title(TRIP)], &[("_xmlsignatures/sig1.xml", "")]);
        let path = put(&files, "Trip.pptx", &file);
        files.scan();
        let id = files.id_of("Trip.pptx");
        assert!(opening(&files, id).await.unwrap().read_only.is_some());
        let refused = write(&files, id, 0, "Milan").await.unwrap_err();
        assert_eq!(
            refused.module::<ReportError>(),
            Some(&ReportError::DocumentReadOnly)
        );
        assert_eq!(fs::read(&path).unwrap(), file);
    }

    #[test]
    fn a_scan_takes_powerpoint_files_and_names_those_it_cant_read() {
        let files = ReportFolder::new();
        put(&files, "Good.PPTX", &deck(""));
        put(&files, "Broken.pptx", b"\xd0\xcf\x11\xe0");
        put(&files, "Letter.pptx", &word(""));
        for ignored in ["~$Good.pptx", "Macros.pptm", "Old.ppt", "Show.ppsx"] {
            put(&files, ignored, &deck(""));
        }
        let scan = files.scan();
        assert_eq!(scan.added, 1);
        let mut failures: Vec<_> = scan
            .failures
            .iter()
            .map(|failure| (failure.relative_path.as_str(), failure.error_key))
            .collect();
        failures.sort_by_key(|(path, _)| *path);
        let unreadable = ScanProblem::DocumentUnreadable;
        assert_eq!(
            failures,
            [("Broken.pptx", unreadable), ("Letter.pptx", unreadable)]
        );
    }

    async fn send(
        app: &Router,
        token: &str,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> (u16, Value) {
        let request = authorized(method, &format!("/api/v1/reports{path}"), token, body);
        let (status, _, body) = call(app, request).await;
        let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
        (status.as_u16(), body)
    }

    #[tokio::test]
    async fn the_routes_open_and_save_a_presentation_and_make_none() {
        let (files, _, id) = trip();
        let token = logged_in(&files.temp, "maker", "member");
        let app = reports_app(&files.temp);
        let new = json!({ "title": "Costs", "kind": "powerpoint" });
        let (status, refused) = send(&app, &token, "POST", "/libraries/1/items", Some(new)).await;
        assert_eq!(
            (status, &refused["error"]),
            (400, &json!("invalid_request"))
        );
        assert_eq!(files.names(), ["Trip.pptx"]);

        let one = format!("/{id}");
        let slides = format!("{one}/presentation");
        let (status, read) = send(&app, &token, "GET", &slides, None).await;
        assert_eq!(
            (status, &read["kind"]),
            (200, &json!("powerpoint")),
            "{read}"
        );
        assert_eq!(
            (&read["width"], &read["read_only"]),
            (&json!(960.0), &json!(null))
        );
        let slide = &read["slides"][0];
        assert_eq!(
            (&slide["backdrop"], &slide["hidden"]),
            (&json!(0), &json!(false))
        );
        let text = &slide["shapes"][0]["text"];
        assert_eq!(
            (&text["number"], &text["anchor"]),
            (&json!(0), &json!("middle"))
        );
        assert_eq!(
            text["paragraphs"][0]["spans"][0],
            json!({ "type": "text", "text": "Rome", "bold": true, "italic": false,
                    "size": 44.0, "color": 0xff44_546a_u32, "font": "Calibri Light" })
        );

        let edited = json!({ "based_on": read["revision"], "changes": [{ "slide": 0, "text": 1,
            "paragraphs": [{ "level": 0, "spans": [{ "type": "text", "text": "Hi", "bold": true }] }] }] });
        let (status, saved) = send(&app, &token, "PUT", &slides, Some(edited.clone())).await;
        assert_eq!(status, 200, "{saved}");
        let notes = &saved["slides"][0]["notes"]["paragraphs"][0]["spans"][0];
        assert_eq!(
            (&notes["text"], &notes["bold"]),
            (&json!("Hi"), &json!(true))
        );
        let (status, late) = send(&app, &token, "PUT", &slides, Some(edited)).await;
        assert_eq!((status, &late["error"]), (409, &json!("report_changed")));
        let nowhere = json!({ "based_on": saved["revision"], "changes": [
            { "slide": 7, "text": 0, "paragraphs": [{ "spans": [] }] }] });
        assert_eq!(
            send(&app, &token, "PUT", &slides, Some(nowhere)).await.0,
            400
        );

        let (status, answer) = send(&app, &token, "GET", &one, None).await;
        assert_eq!(
            (status, &answer["error"]),
            (409, &json!("report_is_document"))
        );
        let blocks = format!("{one}/document");
        assert_eq!(send(&app, &token, "GET", &blocks, None).await.0, 404);
    }

    #[tokio::test]
    async fn a_picture_is_answered_and_nothing_else_of_the_file() {
        let (files, path, id) = trip();
        let page = "<html><script>alert(1)</script></html>";
        let more = [("ppt/media/page.png", page)];
        fs::write(&path, deck_with(&[&(title(TRIP) + SHOWN)], &more)).unwrap();
        let token = logged_in(&files.temp, "maker", "member");
        let app = reports_app(&files.temp);
        let read = opening(&files, id).await.unwrap();
        let shown = read.slides[0].slide.shapes[1].picture.unwrap();
        let get = |number: usize, revision: i64| {
            let path =
                format!("/api/v1/reports/{id}/presentation/pictures/{number}?revision={revision}");
            call(&app, authorized("GET", &path, &token, None))
        };
        let (status, headers, bytes) = get(shown, read.revision).await;
        assert_eq!((status.as_u16(), &bytes[..]), (200, PICTURE));
        assert_eq!(headers["content-type"], "image/png");
        assert_eq!(headers["x-content-type-options"], "nosniff");
        for other in (0..30).filter(|number| *number != shown) {
            assert_eq!(get(other, read.revision).await.0.as_u16(), 404, "{other}");
        }
        assert_eq!(get(shown, read.revision - 1).await.0.as_u16(), 409);
        fs::write(&path, deck("")).unwrap();
        assert_eq!(get(shown, read.revision).await.0.as_u16(), 409);
    }

    #[tokio::test]
    async fn only_who_sees_the_library_opens_or_saves_or_sees_a_picture() {
        let (files, path, id) = trip();
        put(&files, "Letter.docx", &word(""));
        files.scan();
        let letter = files.id_of("Letter.docx");
        assert!(is_missing(opening(&files, letter).await.unwrap_err()));
        let shown = opening(&files, id).await.unwrap().slides[0].slide.shapes[1].picture;
        let before = fs::read(&path).unwrap();
        restrict(&files.temp, "writer", &[]);
        assert!(is_missing(opening(&files, id).await.unwrap_err()));
        assert!(is_missing(write(&files, id, 0, "Milan").await.unwrap_err()));
        let db = Arc::clone(&files.temp.db);
        let picture = picture(db, files.user, id, shown.unwrap(), 0).await;
        assert!(is_missing(picture.unwrap_err()));
        assert_eq!(fs::read(&path).unwrap(), before);
    }
}
