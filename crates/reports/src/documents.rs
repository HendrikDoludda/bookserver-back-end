//! Word documents of a reports library: read from their files as they are opened, and saved into
//! them. Nothing of their text is in the database.

use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

use rusqlite::Connection;

use crate::{
    api_models::{EditedDocument, ReportDocument, ReportEntry},
    database_related_scripts::db_reports,
    files::{self, Folder},
    office::{package::Package, OfficeError},
    report_errors::ReportError,
    report_models::{FileState, Report, ReportKind},
    routes::reports::{entry, may_manage, readable},
    text_file,
    word::{document::Document, patch},
};
use bookserver_core::{
    data_models::scan_model::ScanProblem,
    db::Database,
    error_types::{AppErrors, DatabaseError},
    models::WithId,
};

impl From<OfficeError> for AppErrors {
    fn from(error: OfficeError) -> Self {
        match error {
            OfficeError::Unreadable => ReportError::DocumentUnreadable.into(),
            OfficeError::TooLarge => ReportError::DocumentTooLarge.into(),
            OfficeError::Misfit => AppErrors::InvalidRequest,
            OfficeError::Formula => ReportError::FormulaInvalid.into(),
            OfficeError::SheetName => ReportError::SheetNameInvalid.into(),
            OfficeError::SheetNameTaken => ReportError::SheetNameTaken.into(),
            OfficeError::SheetInUse => ReportError::SheetInUse.into(),
        }
    }
}

/// The Word document `id`; 404 `not_found` unless the user `user_id` sees its library, and for a
/// report of another kind.
pub async fn read(
    db: Arc<Database>,
    user_id: i64,
    id: i64,
) -> Result<WithId<ReportDocument>, AppErrors> {
    files::on_disk(move || {
        with_file(&db, user_id, id, ReportKind::Word, |_, path| {
            let (_, document) = open(path)?;
            answer(&db, user_id, id, &document)
        })
    })
    .await
}

/// Puts `edited` into the file of the Word document `id`; refused as [`read`], 409
/// `report_changed` when the file isn't what the device opened.
pub async fn save(
    db: Arc<Database>,
    user_id: i64,
    id: i64,
    edited: EditedDocument,
) -> Result<WithId<ReportDocument>, AppErrors> {
    let EditedDocument {
        based_on,
        blocks,
        looks,
    } = edited;
    files::on_disk(move || {
        with_file(&db, user_id, id, ReportKind::Word, |report, path| {
            if report.revision != based_on {
                return Err(ReportError::Changed.into());
            }
            let (mut package, document) = open(path)?;
            if document.read_only.is_some() {
                return Err(ReportError::DocumentReadOnly.into());
            }
            let (changes, blocks) = patch::patch(&mut package, document, blocks, looks)?;
            if !changes.is_empty() {
                let write = |file: &mut File| package.write(&changes, file);
                let says = |package: &mut _| patch::says(package, blocks, looks);
                replace(&db, id, &report, path, write, says)?;
            }
            let (_, document) = open(path)?;
            answer(&db, user_id, id, &document)
        })
    })
    .await
}

/// What a download of a report is sent from.
pub enum Download {
    File(PathBuf, ReportKind),
    /// A Markdown report's lines, written out as its file has them.
    Text(Vec<u8>),
}

/// The report `id` to download; refused as [`read`], but a file the app can't read is found too.
pub async fn download(db: Arc<Database>, user_id: i64, id: i64) -> Result<Download, AppErrors> {
    files::on_disk(move || {
        let (kind, text) = db.read_now(|conn| {
            let report = readable(conn, user_id, id)?;
            let kind = report.kind();
            // Its file may still lack the last edits, or not be there at all.
            let text = match kind {
                ReportKind::Markdown => {
                    let lines = db_reports::lines(conn, id)?.shown();
                    Some(text_file::render(&lines, report.form))
                }
                _ => None,
            };
            Ok::<_, AppErrors>((kind, text))
        })?;
        if let Some(text) = text {
            return Ok(Download::Text(text));
        }
        held(&db, user_id, id, kind, |_, folder, path| {
            file_in(folder, path)?;
            Ok(Download::File(path.to_path_buf(), kind))
        })
    })
    .await
}

/// Replaces the file of `report` at `path` by what `write` writes, once the new one `says` what it
/// was meant to: a mistake in the patching must never reach someone's document.
pub(crate) fn replace(
    db: &Database,
    id: i64,
    report: &Report,
    path: &Path,
    write: impl FnOnce(&mut File) -> io::Result<()>,
    says: impl FnOnce(&mut Package<File>) -> Result<bool, OfficeError>,
) -> Result<(), AppErrors> {
    let mut hash = None;
    let known = report.file.fingerprint.as_deref();
    let fingerprint = files::replace(id, path, known, write, |staged| {
        let file = File::open(staged).map_err(files::disk_error)?;
        let says = Package::open(file).and_then(|mut package| says(&mut package));
        if says != Ok(true) {
            tracing::error!("the document {id} didn't read back as it was sent: {says:?}");
            return Err(ReportError::DocumentNotSaved.into());
        }
        hash = Some(files::hash_file(staged).map_err(files::disk_error)?);
        Ok(())
    })?;
    if fingerprint.is_none() {
        return Err(ReportError::Changed.into());
    }
    let state = FileState { fingerprint, hash };
    db.setup_new_transaction(|conn| {
        Ok(files::store_document(
            conn,
            id,
            &state,
            report.revision + 1,
        )?)
    })
}

fn open(path: &Path) -> Result<(Package<File>, Document), AppErrors> {
    let file = File::open(path).map_err(files::disk_error)?;
    let mut package = Package::open(file)?;
    let document = Document::read(&mut package)?;
    Ok((package, document))
}

/// Runs `work` on the document `id` of `kind`, up to date with its file, and that file's path, which no other
/// thread touches meanwhile. 404 `not_found` as [`read`], and for a report of another kind.
pub(crate) fn with_file<T>(
    db: &Database,
    user_id: i64,
    id: i64,
    kind: ReportKind,
    work: impl FnOnce(Report, &Path) -> Result<T, AppErrors>,
) -> Result<T, AppErrors> {
    held(db, user_id, id, kind, |_, folder, path| {
        let found = look(folder, path)?;
        let report = db.setup_new_transaction(|conn| {
            files::take_in(conn, id, &found)?;
            Ok(Database::get_entry_with_connection::<Report>(conn, id)?)
        })?;
        work(report, path)
    })
}

/// [`with_file`] for a file known to be as it was at `revision`, which it need not read for that;
/// 409 `report_changed` when it isn't.
pub(crate) fn with_unchanged<T>(
    db: &Database,
    user_id: i64,
    id: i64,
    kind: ReportKind,
    revision: i64,
    work: impl FnOnce(&Path) -> Result<T, AppErrors>,
) -> Result<T, AppErrors> {
    held(db, user_id, id, kind, |report, folder, path| {
        let metadata = file_in(folder, path)?;
        let now = files::fingerprint(&metadata).map_err(|_| ReportError::FolderUnavailable)?;
        if report.revision != revision || report.file.fingerprint != Some(now) {
            return Err(ReportError::Changed.into());
        }
        work(path)
    })
}

/// Runs `work` on the report `id` of `kind`, the library's folder and the path of its file, held.
fn held<T>(
    db: &Database,
    user_id: i64,
    id: i64,
    kind: ReportKind,
    work: impl FnOnce(Report, &Folder, &Path) -> Result<T, AppErrors>,
) -> Result<T, AppErrors> {
    let allowed = |conn: &Connection, id| match readable(conn, user_id, id)?.kind() == kind {
        true => Ok(()),
        false => Err(DatabaseError::EntryNotFound.into()),
    };
    let place = |conn: &Connection| files::placed(conn, id, allowed);
    let (_, placed) = db.read_now(place)?;
    let (folder, path) = placed.ok_or(ReportError::FolderUnavailable)?;
    folder.check()?;
    let _held = files::hold(&path);
    let (report, placed) = db.read_now(place)?;
    if placed.is_none_or(|(_, now)| now != path) {
        // Renamed since; the next try finds it.
        return Err(ReportError::FolderUnavailable.into());
    }
    work(report, &folder, &path)
}

/// The details of the file at `path`, which lies in `folder` and is no link out of it.
fn file_in(folder: &Folder, path: &Path) -> Result<fs::Metadata, AppErrors> {
    let metadata = fs::symlink_metadata(path).map_err(files::disk_error)?;
    if !metadata.is_file() {
        return Err(ReportError::FolderUnavailable.into());
    }
    folder.check_inside(path.parent().unwrap_or(&folder.root))?;
    Ok(metadata)
}

/// The file at `path` in `folder` as it is now.
fn look(folder: &Folder, path: &Path) -> Result<files::Found, AppErrors> {
    file_in(folder, path)?;
    files::read(path).map_err(|problem| match problem {
        ScanProblem::DocumentUnreadable => ReportError::DocumentUnreadable.into(),
        _ => ReportError::FolderUnavailable.into(),
    })
}

fn answer(
    db: &Database,
    user_id: i64,
    id: i64,
    document: &Document,
) -> Result<WithId<ReportDocument>, AppErrors> {
    let blocks = document.blocks()?;
    let (revision, entry) = entry_of(db, user_id, id)?;
    Ok(WithId {
        id,
        data: ReportDocument {
            revision,
            entry,
            read_only: document.read_only,
            text_width: document.text_width,
            styles: document.styles(&blocks),
            blocks,
        },
    })
}

/// The revision of the report `id`, and it as the library's list shows it.
pub(crate) fn entry_of(
    db: &Database,
    user_id: i64,
    id: i64,
) -> Result<(i64, ReportEntry), AppErrors> {
    db.read_now(|conn| {
        let report = readable(conn, user_id, id)?;
        let can_manage = may_manage(conn, user_id, &report)?;
        Ok((report.revision, entry(conn, report, can_manage)?))
    })
}

#[cfg(test)]
mod tests {
    use axum::{
        body::to_bytes,
        http::{header, HeaderMap, StatusCode},
        Router,
    };
    use serde_json::{json, Value};
    use tower::ServiceExt; // for `oneshot`

    use super::*;
    use crate::{
        excel::test_files::workbook,
        files::Written,
        powerpoint::test_files::deck,
        report_models::ReportColumns,
        test_support::{reports_app, ReportFolder},
        word::test_files::{blocks, body, plain, word, word_with, zip_of},
    };
    use bookserver_core::test_support::{authorized, call, logged_in, restrict};

    const TRIP: &str = "<w:p><w:r><w:t>Rome</w:t></w:r></w:p>";

    fn put(files: &ReportFolder, relative: &str, bytes: &[u8]) -> PathBuf {
        let path = files.put(relative, "");
        fs::write(&path, bytes).unwrap();
        path
    }

    /// A library with `Trip.docx`: its path and its id.
    fn trip() -> (ReportFolder, PathBuf, i64) {
        let files = ReportFolder::new();
        let path = put(&files, "Trip.docx", &word(TRIP));
        assert_eq!(files.scan().added, 1);
        let id = files.id_of("Trip.docx");
        (files, path, id)
    }

    async fn open(files: &ReportFolder, id: i64) -> Result<ReportDocument, AppErrors> {
        let read = read(Arc::clone(&files.temp.db), files.user, id).await?;
        Ok(read.data)
    }

    async fn write(
        files: &ReportFolder,
        id: i64,
        based_on: i64,
        text: &str,
    ) -> Result<ReportDocument, AppErrors> {
        let blocks = vec![plain(text)];
        let edited = EditedDocument {
            based_on,
            blocks,
            looks: false,
        };
        let saved = save(Arc::clone(&files.temp.db), files.user, id, edited).await?;
        Ok(saved.data)
    }

    #[tokio::test]
    async fn a_document_is_opened_and_saved_into_its_file() {
        let (files, path, id) = trip();
        let opened = open(&files, id).await.unwrap();
        assert_eq!(opened.entry.kind, ReportKind::Word);
        assert_eq!(opened.entry.title, "Trip");
        assert_eq!(opened.blocks, [plain("Rome")]);

        let saved = write(&files, id, opened.revision, "Rome, Milan")
            .await
            .unwrap();
        assert_eq!(saved.revision, opened.revision + 1);
        assert_eq!(saved.blocks, [plain("Rome, Milan")]);
        assert_eq!(blocks(&fs::read(&path).unwrap()), [plain("Rome, Milan")]);
        assert_eq!(files.names(), ["Trip.docx"], "nothing left beside it");
        let scan = files.scan();
        assert_eq!((scan.updated, scan.unchanged), (0, 1), "its own write");
        let again = write(&files, id, saved.revision, "Milan").await.unwrap();
        assert_eq!(again.blocks, [plain("Milan")]);
    }

    #[tokio::test]
    async fn a_table_is_edited_by_what_an_app_sends() {
        let cell = |word: &str| format!("<w:tc><w:p><w:r><w:t>{word}</w:t></w:r></w:p></w:tc>");
        let file = word(&format!(
            "<w:tbl><w:tr>{}{}</w:tr></w:tbl><w:p/>",
            cell("a"),
            cell("b")
        ));
        let files = ReportFolder::new();
        let path = put(&files, "Table.docx", &file);
        files.scan();
        let id = files.id_of("Table.docx");
        let opened = serde_json::to_value(open(&files, id).await.unwrap()).unwrap();
        assert_eq!(opened["text_width"], 9072);
        let mut table = opened["blocks"][0].clone();
        assert_eq!(table["type"], "kept");
        table["type"] = json!("table");
        table["table"]["rows"][0]["cells"][1]["fill"] = json!("#00ff00");
        let edit = |table: &Value| {
            let edited = json!({
                "based_on": 0, "looks": true, "blocks": [table, opened["blocks"][1]],
            });
            let edited: EditedDocument = serde_json::from_value(edited).unwrap();
            save(Arc::clone(&files.temp.db), files.user, id, edited)
        };

        let mut broken = table.clone();
        broken["table"]["rows"][0]["cells"][1]["rows"] = json!(2);
        let refused = edit(&broken).await.unwrap_err();
        assert!(matches!(refused, AppErrors::InvalidRequest));
        assert_eq!(fs::read(&path).unwrap(), file);

        edit(&table).await.unwrap();
        let shaded = "<w:tcPr><w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"00FF00\"/></w:tcPr>";
        let written = body(&fs::read(&path).unwrap());
        assert!(written.contains(&format!("{}<w:tc>{shaded}<w:p>", cell("a"))));
    }

    #[tokio::test]
    async fn saving_nothing_new_leaves_the_file_alone() {
        let (files, path, id) = trip();
        let before = (fs::read(&path).unwrap(), fs::metadata(&path).unwrap());
        let saved = write(&files, id, 0, "Rome").await.unwrap();
        assert_eq!(saved.revision, 0);
        assert_eq!(fs::read(&path).unwrap(), before.0);
        assert_eq!(
            fs::metadata(&path).unwrap().modified().unwrap(),
            before.1.modified().unwrap()
        );
        files.write_all();
        assert_eq!(fs::read(&path).unwrap(), before.0, "nor does the writer");
    }

    #[tokio::test]
    async fn a_file_changed_since_it_was_opened_is_never_overwritten() {
        let (files, path, id) = trip();
        let theirs = word(&TRIP.replace("Rome", "Paris"));
        fs::write(&path, &theirs).unwrap();
        let refused = write(&files, id, 0, "Milan").await.unwrap_err();
        assert_eq!(refused.module::<ReportError>(), Some(&ReportError::Changed));
        assert_eq!(fs::read(&path).unwrap(), theirs);

        let opened = open(&files, id).await.unwrap();
        assert_eq!((opened.revision, opened.blocks), (1, vec![plain("Paris")]));
        write(&files, id, 1, "Milan").await.unwrap();
        // The other device, which still has what was there before.
        let late = write(&files, id, 1, "Oslo").await.unwrap_err();
        assert_eq!(late.module::<ReportError>(), Some(&ReportError::Changed));
        assert_eq!(blocks(&fs::read(&path).unwrap()), [plain("Milan")]);
    }

    #[tokio::test]
    async fn a_new_file_that_reads_back_differently_replaces_nothing() {
        let (files, path, id) = trip();
        let before = fs::read(&path).unwrap();
        let wrong = word(&TRIP.replace("Rome", "Rme"));
        let refused = replace(
            &files.temp.db,
            id,
            &files.report(id),
            &path,
            |file| io::Write::write_all(file, &wrong),
            |package| patch::says(package, vec![plain("Rome!")], false),
        );
        assert_eq!(
            refused.unwrap_err().module::<ReportError>(),
            Some(&ReportError::DocumentNotSaved)
        );
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(files.names(), ["Trip.docx"]);
    }

    #[tokio::test]
    async fn a_protected_document_is_opened_but_not_saved() {
        let settings = "<w:settings><w:documentProtection w:enforcement=\"1\"/></w:settings>";
        let file = word_with(TRIP, &[("word/settings.xml", settings)]);
        let files = ReportFolder::new();
        let path = put(&files, "Form.docx", &file);
        files.scan();
        let id = files.id_of("Form.docx");
        assert!(open(&files, id).await.unwrap().read_only.is_some());
        let refused = write(&files, id, 0, "x").await.unwrap_err();
        assert_eq!(
            refused.module::<ReportError>(),
            Some(&ReportError::DocumentReadOnly)
        );
        assert_eq!(fs::read(&path).unwrap(), file);
    }

    #[tokio::test]
    async fn a_scan_takes_word_files_and_names_those_it_cant_read() {
        let files = ReportFolder::new();
        put(&files, "Notes/Trip.DOCX", &word(TRIP));
        put(&files, "Broken.docx", b"\xd0\xcf\x11\xe0");
        put(&files, "Other.docx", &zip_of(&[("mimetype", b"x")]));
        put(&files, "~$Trip.docx", b"who has it open");
        put(&files, "Old.doc", b"x");
        let report = files.scan();
        assert_eq!(report.added, 1);
        let failures: Vec<_> = report
            .failures
            .iter()
            .map(|failure| (failure.relative_path.as_str(), failure.error_key))
            .collect();
        assert_eq!(
            failures,
            [
                ("Broken.docx", ScanProblem::DocumentUnreadable),
                ("Other.docx", ScanProblem::DocumentUnreadable),
            ]
        );
    }

    #[tokio::test]
    async fn a_document_moved_changed_or_deleted_outside_is_followed() {
        let (files, path, id) = trip();
        let moved = files.root.join("Rome.docx");
        fs::rename(&path, &moved).unwrap();
        assert_eq!(files.scan().moved, 1);
        assert_eq!(files.id_of("Rome.docx"), id);
        assert_eq!(files.report(id).title, "Rome");

        fs::write(&moved, word(&TRIP.replace("Rome", "Oslo"))).unwrap();
        assert_eq!(files.scan().updated, 1);
        assert_eq!(files.report(id).revision, 1);
        assert!(!files.report(id).waits_for_file());

        fs::remove_file(&moved).unwrap();
        put(&files, "Other.docx", &word(""));
        assert_eq!(files.scan().removed, 1);
    }

    #[tokio::test]
    async fn a_file_that_became_unreadable_is_neither_shown_nor_saved() {
        let (files, path, id) = trip();
        fs::write(&path, b"damaged").unwrap();
        for refused in [
            open(&files, id).await.unwrap_err(),
            write(&files, id, 0, "x").await.unwrap_err(),
        ] {
            assert_eq!(
                refused.module::<ReportError>(),
                Some(&ReportError::DocumentUnreadable)
            );
        }
        assert_eq!(fs::read(&path).unwrap(), b"damaged");
        fs::remove_file(&path).unwrap();
        assert!(open(&files, id).await.is_err());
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
    async fn looks_are_saved_stay_when_an_older_app_saves_and_are_checked() {
        let files = ReportFolder::new();
        let token = logged_in(&files.temp, "maker", "member");
        let app = reports_app(&files.temp);
        let new = json!({ "title": "Trip", "kind": "word" });
        let (_, made) = send(&app, &token, "POST", "/libraries/1/items", Some(new)).await;
        let document = format!("/{}/document", made["id"]);
        let (_, opened) = send(&app, &token, "GET", &document, None).await;
        let styles = opened["styles"].as_array().unwrap();
        assert_eq!(styles[0]["id"], "Normal");
        assert_eq!(styles[1]["name"], "Title");
        assert_eq!(
            (&styles[1]["half_points"], &styles[1]["font"]),
            (&json!(56), &json!("Calibri"))
        );

        let edited = |based_on: &Value, looks: bool, span: Value| {
            json!({ "based_on": based_on, "looks": looks, "blocks": [
                { "type": "paragraph", "heading": null, "list": null, "style": "Title",
                  "alignment": "center", "spans": [span] }] })
        };
        let span = json!({ "type": "text", "text": "Rome", "bold": false, "italic": null,
            "underline": true, "color": "#ff0000", "highlight": "none", "font": "Arial",
            "half_points": 23 });
        let body = edited(&opened["revision"], true, span.clone());
        let (status, saved) = send(&app, &token, "PUT", &document, Some(body)).await;
        assert_eq!(status, 200, "{saved}");
        let block = &saved["blocks"][0];
        assert_eq!(block["spans"][0], span);
        assert_eq!(
            (&block["style"], &block["alignment"]),
            (&json!("Title"), &json!("center"))
        );

        let older = json!({ "based_on": saved["revision"], "blocks": [
            { "type": "paragraph", "heading": null, "list": null,
              "spans": [{ "type": "text", "text": "Rome!", "bold": false, "italic": false }] }] });
        let (status, kept) = send(&app, &token, "PUT", &document, Some(older)).await;
        assert_eq!(status, 200, "{kept}");
        let mut longer = block.clone();
        longer["spans"][0]["text"] = json!("Rome!");
        assert_eq!(kept["blocks"][0], longer);

        for (name, value) in [
            ("color", json!("red")),
            ("color", json!("#ff00\"/>")),
            ("highlight", json!("#12345")),
            ("half_points", json!(1)),
            ("font", json!("")),
        ] {
            let mut span = span.clone();
            span[name] = value;
            let body = edited(&kept["revision"], true, span);
            let (status, _) = send(&app, &token, "PUT", &document, Some(body)).await;
            assert_eq!(status, 400, "{name}");
        }
    }

    #[tokio::test]
    async fn the_routes_make_open_save_rename_and_delete_a_document() {
        let files = ReportFolder::new();
        let token = logged_in(&files.temp, "maker", "member");
        let app = reports_app(&files.temp);
        let items = "/libraries/1/items";
        let new = json!({ "title": "Trip", "kind": "word" });
        let (status, made) = send(&app, &token, "POST", items, Some(new)).await;
        assert_eq!((status, &made["kind"]), (201, &json!("word")));
        assert_eq!(made["file"], "Trip.docx");
        let one = format!("/{}", made["id"]);
        let document = format!("{one}/document");

        let (status, opened) = send(&app, &token, "GET", &document, None).await;
        assert_eq!(status, 200);
        let empty = json!([{ "type": "paragraph", "heading": null, "list": null, "style": null,
            "alignment": null, "spans": [] }]);
        assert_eq!(opened["blocks"], empty);
        assert_eq!(opened["read_only"], Value::Null);

        let edited = json!({ "based_on": opened["revision"], "blocks": [
            { "type": "paragraph", "heading": 1, "list": null,
              "spans": [{ "type": "text", "text": "Trip" }] },
            { "type": "paragraph", "heading": null, "list": { "kind": "bullet", "level": 0 },
              "spans": [{ "type": "text", "text": "hat", "bold": true }] },
        ] });
        let (status, saved) = send(&app, &token, "PUT", &document, Some(edited)).await;
        assert_eq!(status, 200, "{saved}");
        assert_eq!(saved["blocks"][0]["heading"], 1);
        assert_eq!(saved["blocks"][1]["spans"][0]["bold"], true);
        assert!(body(&fs::read(files.root.join("Trip.docx")).unwrap()).contains("<w:b/>"));
        // More than Axum takes by itself.
        let long = "long ".repeat(500_000);
        let edited = json!({ "based_on": opened["revision"], "blocks": [
            { "type": "paragraph", "heading": null, "list": null,
              "spans": [{ "type": "text", "text": long }] },
        ] });
        let (status, late) = send(&app, &token, "PUT", &document, Some(edited)).await;
        assert_eq!((status, &late["error"]), (409, &json!("report_changed")));
        let misfit = json!({ "based_on": saved["revision"],
            "blocks": [{ "type": "kept", "kept": 4 }] });
        assert_eq!(
            send(&app, &token, "PUT", &document, Some(misfit)).await.0,
            400
        );

        for (method, path, body) in [
            ("GET", one.clone(), None),
            ("GET", format!("{one}/events?after=0"), None),
            ("GET", format!("{one}/versions"), None),
            ("GET", format!("{one}/versions/0"), None),
            (
                "POST",
                format!("{one}/restorations"),
                Some(json!({ "revision": 0 })),
            ),
            (
                "POST",
                format!("{one}/ops"),
                Some(json!({ "based_on": 0, "ops": [] })),
            ),
        ] {
            let (status, answer) = send(&app, &token, method, &path, body).await;
            assert_eq!(
                (status, &answer["error"]),
                (409, &json!("report_is_document")),
                "{method} {path}"
            );
        }

        let title = Some(json!({ "title": "Rome" }));
        let (status, renamed) = send(&app, &token, "PATCH", &one, title).await;
        assert_eq!((status, &renamed["file"]), (200, &json!("Rome.docx")));
        assert_eq!(send(&app, &token, "GET", &document, None).await.0, 200);
        assert_eq!(send(&app, &token, "DELETE", &one, None).await.0, 204);
        assert!(files.names().is_empty());
    }

    #[tokio::test]
    async fn only_who_sees_the_library_opens_or_saves_and_only_a_word_document() {
        let (files, path, id) = trip();
        files.put("Text.md", "x\n");
        files.scan();
        let markdown = files.id_of("Text.md");
        assert!(matches!(
            open(&files, markdown).await,
            Err(AppErrors::Database(DatabaseError::EntryNotFound))
        ));
        restrict(&files.temp, "writer", &[]);
        for refused in [
            open(&files, id).await.unwrap_err(),
            write(&files, id, 0, "x").await.unwrap_err(),
        ] {
            assert!(matches!(
                refused,
                AppErrors::Database(DatabaseError::EntryNotFound)
            ));
        }
        assert_eq!(blocks(&fs::read(&path).unwrap()), [plain("Rome")]);
    }

    async fn download(files: &ReportFolder, token: &str, id: i64) -> (u16, HeaderMap, Vec<u8>) {
        let request = authorized("GET", &format!("/api/v1/reports/{id}/file"), token, None);
        let answer = reports_app(&files.temp).oneshot(request).await.unwrap();
        let (status, headers) = (answer.status().as_u16(), answer.headers().clone());
        let body = to_bytes(answer.into_body(), usize::MAX).await.unwrap();
        (status, headers, body.to_vec())
    }

    #[tokio::test]
    async fn each_kind_of_file_is_downloaded_as_it_is() {
        let settings = "<w:settings><w:documentProtection w:enforcement=\"1\"/></w:settings>";
        let files = ReportFolder::new();
        let token = logged_in(&files.temp, "reader", "member");
        let office = "application/vnd.openxmlformats-officedocument";
        let all = [
            (
                "Trips/Übersicht.docx",
                word(TRIP),
                "wordprocessingml.document",
            ),
            (
                "Form.docx",
                word_with(TRIP, &[("word/settings.xml", settings)]),
                "wordprocessingml.document",
            ),
            ("Costs.xlsx", workbook(""), "spreadsheetml.sheet"),
            ("Talk.pptx", deck(""), "presentationml.presentation"),
        ];
        for (name, bytes, _) in &all {
            put(&files, name, bytes);
        }
        assert_eq!(files.scan().added, all.len());
        for (name, bytes, kind) in all {
            let (status, headers, body) = download(&files, &token, files.id_of(name)).await;
            assert_eq!(status, 200, "{name}");
            assert!(body == bytes, "{name} came changed");
            assert_eq!(headers[header::CONTENT_TYPE], format!("{office}.{kind}"));
            assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        }
    }

    #[tokio::test]
    async fn a_download_has_what_was_saved_last() {
        let (files, path, id) = trip();
        let token = logged_in(&files.temp, "reader", "member");
        write(&files, id, 0, "Oslo").await.unwrap();
        let (_, _, body) = download(&files, &token, id).await;
        assert_eq!(blocks(&body), [plain("Oslo")]);
        // One the app can't read is still the user's file.
        fs::write(&path, b"damaged").unwrap();
        assert_eq!(download(&files, &token, id).await.2, b"damaged");
    }

    #[tokio::test]
    async fn only_who_sees_the_library_downloads() {
        let (files, _, letter) = trip();
        files.put("Text.md", "x\n");
        files.scan();
        let ids = [letter, files.id_of("Text.md")];
        let token = logged_in(&files.temp, "reader", "member");
        assert_eq!(download(&files, &token, 999).await.0, 404);
        for id in ids {
            assert_eq!(download(&files, &token, id).await.0, 200);
            assert_eq!(download(&files, "wrong", id).await.0, 401);
        }
        restrict(&files.temp, "reader", &[]);
        for id in ids {
            assert_eq!(download(&files, &token, id).await.0, 404);
        }
    }

    #[tokio::test]
    async fn a_markdown_report_is_downloaded_with_its_newest_edits_in_its_files_form() {
        let files = ReportFolder::new();
        let token = logged_in(&files.temp, "reader", "member");
        let text = "\u{feff}# Größe\r\n\r\nlast";
        files.put("Trips/Notes.md", text);
        files.scan();
        let id = files.id_of("Trips/Notes.md");
        let (status, headers, body) = download(&files, &token, id).await;
        assert_eq!(status, 200);
        assert_eq!(body, text.as_bytes());
        assert_eq!(
            headers[header::CONTENT_TYPE],
            "text/markdown; charset=utf-8"
        );
        assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");

        files.edit_line(id, "last", "new").await;
        let expected = "\u{feff}# Größe\r\n\r\nnew";
        assert_eq!(files.read("Trips/Notes.md"), text, "not written yet");
        assert_eq!(download(&files, &token, id).await.2, expected.as_bytes());
        assert_eq!(files.write(id), Written::Done { heard: false });
        assert_eq!(files.read("Trips/Notes.md"), expected);
    }

    #[tokio::test]
    async fn a_report_without_a_file_is_downloaded_as_one_would_be_written() {
        let files = ReportFolder::new();
        files.sql(|conn| conn.execute("DELETE FROM directories", []).unwrap());
        let token = logged_in(&files.temp, "maker", "member");
        let app = reports_app(&files.temp);
        let new = json!({ "title": "Trip" });
        let (_, made) = send(&app, &token, "POST", "/libraries/1/items", Some(new)).await;
        let id = made["id"].as_i64().unwrap();
        assert_eq!(files.report(id).file_path, None);
        let (status, _, body) = download(&files, &token, id).await;
        assert_eq!((status, body), (200, Vec::new()));
        files.append(id, "one").await;
        files.append(id, "two").await;
        assert_eq!(download(&files, &token, id).await.2, b"one\ntwo\n");
    }

    #[tokio::test]
    async fn a_file_gone_or_replaced_by_a_link_is_not_downloaded() {
        let (files, path, id) = trip();
        let token = logged_in(&files.temp, "reader", "member");
        fs::remove_file(&path).unwrap();
        let (status, _, body) = download(&files, &token, id).await;
        assert!(status >= 400, "{status}");
        assert!(serde_json::from_slice::<Value>(&body).unwrap()["error"].is_string());
        #[cfg(unix)]
        {
            let secret = files.dir.path().join("secret.docx");
            fs::write(&secret, b"secret").unwrap();
            std::os::unix::fs::symlink(&secret, &path).unwrap();
            let (status, _, body) = download(&files, &token, id).await;
            assert!(status >= 400, "{status}");
            assert!(!body.windows(6).any(|part| part == b"secret"));
        }
    }

    #[tokio::test]
    async fn a_library_without_a_folder_takes_no_document() {
        let files = ReportFolder::new();
        files.sql(|conn| conn.execute("DELETE FROM directories", []).unwrap());
        let token = logged_in(&files.temp, "maker", "member");
        let app = reports_app(&files.temp);
        let new = json!({ "title": "Trip", "kind": "word" });
        let (status, answer) = send(&app, &token, "POST", "/libraries/1/items", Some(new)).await;
        assert_eq!(status, StatusCode::CONFLICT.as_u16());
        assert_eq!(answer["error"], "report_needs_folder");
        let none = files.sql(|conn| {
            Database::search_for_multiple_rows_with_id_with_connection::<Report>(
                conn,
                &[ReportColumns::LibraryId],
                &[&files.library],
                bookserver_core::models::QuerySeparator::And,
            )
            .unwrap()
        });
        assert!(none.is_empty());
    }
}
