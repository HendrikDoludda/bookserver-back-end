//! Excel files of a reports library: one sheet read as it is opened, and changed cells saved into
//! the file. Nothing of their contents is in the database.

use std::{fs::File, path::Path, sync::Arc};

use crate::{
    api_models::{CellResult, EditedWorkbook, ReportResults, ReportWorkbook, SheetQuery},
    documents::{entry_of, replace, with_file},
    excel::{model::Value, patch, results, sheets, shown::Language, workbook::Workbook},
    files,
    office::package::{Changes, Package},
    report_errors::ReportError,
    report_models::ReportKind,
};
use bookserver_core::{
    db::Database,
    error_types::{AppErrors, DatabaseError},
    models::WithId,
};

/// The Excel file `id` with the sheet `query` asks for; 404 `not_found` unless the user `user_id`
/// sees its library, for a report of another kind, and for a sheet that isn't shown.
pub async fn read(
    db: Arc<Database>,
    user_id: i64,
    id: i64,
    query: SheetQuery,
) -> Result<WithId<ReportWorkbook>, AppErrors> {
    files::on_disk(move || {
        with_file(&db, user_id, id, ReportKind::Excel, |_, path| {
            let (mut package, workbook) = open(path)?;
            answer(&db, user_id, id, (&mut package, &workbook), &query)
        })
    })
    .await
}

/// Puts the changes of `edited` into the Excel file `id`; refused as [`read`], 409
/// `report_changed` when the file isn't what the device opened. Or changes its sheets: 409
/// `sheet_name_taken` and `sheet_in_use`, 400 `sheet_name_invalid`.
pub async fn save(
    db: Arc<Database>,
    user_id: i64,
    id: i64,
    edited: EditedWorkbook,
) -> Result<WithId<ReportWorkbook>, AppErrors> {
    let EditedWorkbook {
        based_on,
        edits,
        sheet_change,
        sheet,
        language,
    } = edited;
    let mut query = SheetQuery { sheet, language };
    let language = Language::of(query.language.as_deref());
    files::on_disk(move || {
        with_file(&db, user_id, id, ReportKind::Excel, |report, path| {
            if report.revision != based_on {
                return Err(ReportError::Changed.into());
            }
            let (mut package, mut workbook) = open(path)?;
            if workbook.read_only.is_some() {
                return Err(ReportError::DocumentReadOnly.into());
            }
            // A sheet that isn't there is refused before anything is written.
            let shown = shown_sheet(&workbook, &query)?;
            if let Some(change) = sheet_change {
                if !edits.is_empty() {
                    return Err(AppErrors::InvalidRequest);
                }
                let patch = sheets::patch(&mut package, &workbook, &change, shown)?;
                if !patch.changes.is_empty() {
                    let write = |file: &mut File| package.write(&patch.changes, file);
                    let says = |package: &mut _| sheets::says(package, &patch);
                    replace(&db, id, &report, path, write, says)?;
                }
                query.sheet = Some(patch.shown);
            } else {
                let patch =
                    results::patched(&mut package, &mut workbook, edits, (None, language))?.0;
                if !patch.changes.is_empty() {
                    let write = |file: &mut File| package.write(&patch.changes, file);
                    let says = |package: &mut _| patch::says(package, &patch);
                    replace(&db, id, &report, path, write, says)?;
                }
            }
            let (mut package, workbook) = open(path)?;
            answer(&db, user_id, id, (&mut package, &workbook), &query)
        })
    })
    .await
}

/// The results that the changes of `edited` would lead to on the sheet it asks for, worked out
/// without writing anything; refused as [`save`].
pub async fn results(
    db: Arc<Database>,
    user_id: i64,
    id: i64,
    edited: EditedWorkbook,
) -> Result<ReportResults, AppErrors> {
    let EditedWorkbook {
        based_on,
        edits,
        sheet_change,
        sheet,
        language,
    } = edited;
    if sheet_change.is_some() {
        return Err(AppErrors::InvalidRequest);
    }
    let query = SheetQuery { sheet, language };
    let language = Language::of(query.language.as_deref());
    files::on_disk(move || {
        with_file(&db, user_id, id, ReportKind::Excel, |report, path| {
            if report.revision != based_on {
                return Err(ReportError::Changed.into());
            }
            let (mut package, mut workbook) = open(path)?;
            if workbook.read_only.is_some() {
                return Err(ReportError::DocumentReadOnly.into());
            }
            let sheet = shown_sheet(&workbook, &query)?;
            let for_sheet = (Some(sheet), language);
            let (patch, results) = results::patched(&mut package, &mut workbook, edits, for_sheet)?;
            let view = workbook.view(&mut package, (sheet, language), &patch.changes, &results)?;
            let cells = view.ok_or(DatabaseError::EntryNotFound)?.cells;
            let formulas = cells
                .into_iter()
                .filter(|cell| matches!(cell.value, Value::Formula { .. }));
            Ok(ReportResults {
                sheet,
                results: formulas
                    .map(|cell| CellResult {
                        cell: cell.cell,
                        shown: cell.shown.unwrap_or_default(),
                        numeric: cell.numeric,
                        outdated: cell.outdated,
                    })
                    .collect(),
            })
        })
    })
    .await
}

fn open(path: &Path) -> Result<(Package<File>, Workbook), AppErrors> {
    let file = File::open(path).map_err(files::disk_error)?;
    let mut package = Package::open(file)?;
    let workbook = Workbook::read(&mut package)?;
    Ok((package, workbook))
}

/// The number of the sheet asked for.
fn shown_sheet(workbook: &Workbook, query: &SheetQuery) -> Result<usize, AppErrors> {
    let sheets = workbook.sheet_names();
    let first = sheets.first().ok_or(ReportError::DocumentUnreadable)?;
    let wanted = query.sheet.unwrap_or(first.sheet);
    match sheets.iter().any(|sheet| sheet.sheet == wanted) {
        true => Ok(wanted),
        false => Err(DatabaseError::EntryNotFound.into()),
    }
}

fn answer(
    db: &Database,
    user_id: i64,
    id: i64,
    (package, workbook): (&mut Package<File>, &Workbook),
    query: &SheetQuery,
) -> Result<WithId<ReportWorkbook>, AppErrors> {
    let sheet = shown_sheet(workbook, query)?;
    let language = Language::of(query.language.as_deref());
    let no_changes = Changes::new();
    let results = results::missing(package, workbook, &no_changes, Some(sheet), language);
    let view = workbook.view(package, (sheet, language), &no_changes, &results)?;
    let (revision, entry) = entry_of(db, user_id, id)?;
    Ok(WithId {
        id,
        data: ReportWorkbook {
            entry,
            revision,
            read_only: workbook.read_only,
            sheets: workbook.sheet_names(),
            sheets_locked: workbook.sheets_locked,
            sheet: view.ok_or(DatabaseError::EntryNotFound)?,
        },
    })
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use axum::Router;
    use serde_json::{json, Value as Json};

    use super::*;
    use crate::{
        excel::{
            model::{Change, Value},
            test_files::{self, number, part, view, workbook, zip_of, SHEET},
        },
        test_support::{reports_app, ReportFolder},
        word::test_files::word,
    };
    use bookserver_core::{
        data_models::scan_model::ScanProblem,
        test_support::{authorized, call, logged_in, restrict},
    };

    const COSTS: &str = "<row r=\"1\"><c r=\"A1\" s=\"3\"><v>1.5</v></c>\
        <c r=\"B1\"><f>A1*2</f><v>3</v></c></row>";

    fn put(files: &ReportFolder, relative: &str, bytes: &[u8]) -> PathBuf {
        let path = files.put(relative, "");
        fs::write(&path, bytes).unwrap();
        path
    }

    /// A library with `Costs.xlsx`: its path and its id.
    fn costs() -> (ReportFolder, PathBuf, i64) {
        let files = ReportFolder::new();
        let path = put(&files, "Costs.xlsx", &workbook(COSTS));
        assert_eq!(files.scan().added, 1);
        let id = files.id_of("Costs.xlsx");
        (files, path, id)
    }

    async fn open(files: &ReportFolder, id: i64) -> Result<ReportWorkbook, AppErrors> {
        let query = SheetQuery {
            sheet: None,
            language: Some("de".to_string()),
        };
        let read = read(Arc::clone(&files.temp.db), files.user, id, query).await?;
        Ok(read.data)
    }

    async fn write(
        files: &ReportFolder,
        id: i64,
        based_on: i64,
        change: Change,
    ) -> Result<ReportWorkbook, AppErrors> {
        let edited = EditedWorkbook {
            based_on,
            edits: vec![change].into(),
            sheet_change: None,
            sheet: None,
            language: None,
        };
        let saved = save(Arc::clone(&files.temp.db), files.user, id, edited).await?;
        Ok(saved.data)
    }

    #[tokio::test]
    async fn a_workbook_is_opened_and_saved_into_its_file() {
        let (files, path, id) = costs();
        let opened = open(&files, id).await.unwrap();
        assert_eq!(opened.entry.kind, ReportKind::Excel);
        assert_eq!(opened.entry.title, "Costs");
        assert_eq!(opened.sheets.len(), 2);
        assert_eq!(opened.sheet.cells[0].shown.as_deref(), Some("1,50 €"));

        let saved = write(&files, id, opened.revision, number("A1", 2.0))
            .await
            .unwrap();
        assert_eq!(saved.revision, opened.revision + 1);
        assert_eq!(saved.sheet.cells[0].shown.as_deref(), Some("2.00 €"));
        assert!(!saved.sheet.cells[1].outdated);
        assert_eq!(saved.sheet.cells[1].shown.as_deref(), Some("4"));
        let on_disk = view(&fs::read(&path).unwrap(), 0, Language::English);
        assert_eq!(on_disk, saved.sheet);
        assert_eq!(files.names(), ["Costs.xlsx"], "nothing left beside it");
        let scan = files.scan();
        assert_eq!((scan.updated, scan.unchanged), (0, 1), "its own write");
        write(&files, id, saved.revision, number("A1", 3.0))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn saving_nothing_new_leaves_the_file_alone() {
        let (files, path, id) = costs();
        let before = fs::read(&path).unwrap();
        let saved = write(&files, id, 0, number("A1", 1.5)).await.unwrap();
        assert_eq!(saved.revision, 0);
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    #[tokio::test]
    async fn a_file_changed_since_it_was_opened_is_never_overwritten() {
        let (files, path, id) = costs();
        let theirs = workbook(&COSTS.replace("1.5", "7"));
        fs::write(&path, &theirs).unwrap();
        let refused = write(&files, id, 0, number("A1", 2.0)).await.unwrap_err();
        assert_eq!(refused.module::<ReportError>(), Some(&ReportError::Changed));
        assert_eq!(fs::read(&path).unwrap(), theirs);
        assert_eq!(open(&files, id).await.unwrap().revision, 1);
    }

    #[tokio::test]
    async fn refused_changes_write_nothing() {
        let (files, path, id) = costs();
        let before = fs::read(&path).unwrap();
        let bad = test_files::formula("A1", "SUM(");
        let refused = write(&files, id, 0, bad).await.unwrap_err();
        assert_eq!(
            refused.module::<ReportError>(),
            Some(&ReportError::FormulaInvalid)
        );
        let error = Change {
            value: Some(Value::Error {
                error: "#N/A".to_string(),
            }),
            ..number("A1", 0.0)
        };
        let refused = write(&files, id, 0, error).await.unwrap_err();
        assert!(matches!(refused, AppErrors::InvalidRequest));
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(files.report(id).revision, 0);

        let signed = test_files::workbook_with(&[("_xmlsignatures/a.xml", "")]);
        fs::write(&path, &signed).unwrap();
        let revision = open(&files, id).await.unwrap().revision;
        let refused = write(&files, id, revision, number("A1", 2.0)).await;
        assert_eq!(
            refused.unwrap_err().module::<ReportError>(),
            Some(&ReportError::DocumentReadOnly)
        );
        assert_eq!(fs::read(&path).unwrap(), signed);
    }

    #[tokio::test]
    async fn a_scan_takes_excel_files_and_names_those_it_cant_read() {
        let files = ReportFolder::new();
        put(&files, "Notes/Costs.XLSX", &workbook(COSTS));
        put(&files, "Broken.xlsx", b"\xd0\xcf\x11\xe0");
        put(&files, "Letter.xlsx", &word(""));
        put(&files, "Sums.docx", &workbook(""));
        put(&files, "Zip.xlsx", &zip_of(&[("mimetype", b"x")]));
        for ignored in ["~$Costs.xlsx", "Macros.xlsm", "Old.xls"] {
            put(&files, ignored, b"x");
        }
        let report = files.scan();
        assert_eq!(report.added, 1);
        let mut failures: Vec<_> = report
            .failures
            .iter()
            .map(|failure| (failure.relative_path.as_str(), failure.error_key))
            .collect();
        failures.sort_by_key(|(path, _)| *path);
        let unreadable = ScanProblem::DocumentUnreadable;
        assert_eq!(
            failures,
            [
                ("Broken.xlsx", unreadable),
                ("Letter.xlsx", unreadable),
                ("Sums.docx", unreadable),
                ("Zip.xlsx", unreadable),
            ]
        );
    }

    async fn send(
        app: &Router,
        token: &str,
        method: &str,
        path: &str,
        body: Option<Json>,
    ) -> (u16, Json) {
        let request = authorized(method, &format!("/api/v1/reports{path}"), token, body);
        let (status, _, body) = call(app, request).await;
        let body = serde_json::from_slice(&body).unwrap_or(Json::Null);
        (status.as_u16(), body)
    }

    #[tokio::test]
    async fn the_routes_make_open_save_rename_and_delete_a_workbook() {
        let files = ReportFolder::new();
        let token = logged_in(&files.temp, "maker", "member");
        let app = reports_app(&files.temp);
        let new = json!({ "title": "Costs", "kind": "excel" });
        let (status, made) = send(&app, &token, "POST", "/libraries/1/items", Some(new)).await;
        assert_eq!((status, &made["kind"]), (201, &json!("excel")));
        assert_eq!(made["file"], "Costs.xlsx");
        let one = format!("/{}", made["id"]);
        let book = format!("{one}/workbook");

        let (status, opened) = send(&app, &token, "GET", &book, None).await;
        assert_eq!(status, 200, "{opened}");
        assert_eq!(opened["sheets"], json!([{ "sheet": 0, "name": "Sheet1" }]));
        assert_eq!(opened["sheet"]["cells"], json!([]));

        let edited = json!({ "based_on": opened["revision"], "language": "de", "changes": [
            { "sheet": 0, "cell": "A1", "value": { "type": "date", "date": "2026-12-24" } },
            { "sheet": 0, "cell": "B1", "value": { "type": "number", "number": 0.5, "percent": true },
              "bold": true, "italic": null },
            { "sheet": 0, "cell": "C1", "value": { "type": "formula", "formula": "B1*2" } },
            { "sheet": 0, "cell": "D1", "value": { "type": "text", "text": "=1+1" } },
        ] });
        let (status, saved) = send(&app, &token, "PUT", &book, Some(edited.clone())).await;
        assert_eq!(status, 200, "{saved}");
        let cells = &saved["sheet"]["cells"];
        assert_eq!(cells[0]["shown"], "24.12.2026");
        assert_eq!(
            cells[0]["value"],
            json!({ "type": "date", "date": "2026-12-24" })
        );
        assert_eq!(cells[1]["shown"], "50%");
        let look = cells[1]["look"].as_u64().unwrap() as usize;
        assert_eq!(saved["sheet"]["looks"][look]["bold"], true);
        assert_eq!(cells[2]["shown"], "1");
        assert_eq!(
            cells[3]["value"],
            json!({ "type": "text", "text": "=1+1" }),
            "a text is never taken for a formula"
        );
        let file = fs::read(files.root.join("Costs.xlsx")).unwrap();
        let sheet = String::from_utf8(part(&file, SHEET)).unwrap();
        assert!(sheet.contains("<f>B1*2</f><v>1</v>"), "{sheet}");

        let (status, late) = send(&app, &token, "PUT", &book, Some(edited)).await;
        assert_eq!((status, &late["error"]), (409, &json!("report_changed")));
        let bad = json!({ "based_on": saved["revision"], "changes": [
            { "sheet": 0, "cell": "A1", "value": { "type": "formula", "formula": "1+" } },
        ] });
        let (status, bad) = send(&app, &token, "PUT", &book, Some(bad)).await;
        assert_eq!((status, &bad["error"]), (400, &json!("formula_invalid")));

        let none = format!("{book}?sheet=5");
        assert_eq!(send(&app, &token, "GET", &none, None).await.0, 404);
        let blocks = format!("{one}/document");
        assert_eq!(send(&app, &token, "GET", &blocks, None).await.0, 404);
        let (status, answer) = send(&app, &token, "GET", &one, None).await;
        assert_eq!(
            (status, &answer["error"]),
            (409, &json!("report_is_document"))
        );

        let title = Some(json!({ "title": "Sums" }));
        let (_, renamed) = send(&app, &token, "PATCH", &one, title).await;
        assert_eq!(renamed["file"], "Sums.xlsx");
        assert_eq!(send(&app, &token, "DELETE", &one, None).await.0, 204);
        assert!(files.names().is_empty());
    }

    #[tokio::test]
    async fn results_of_unsaved_changes_are_answered_and_nothing_is_written() {
        let (files, path, id) = costs();
        let before = fs::read(&path).unwrap();
        let token = logged_in(&files.temp, "maker", "member");
        let app = reports_app(&files.temp);
        let route = format!("/{id}/workbook/results");
        let typed = |formula: &str| {
            json!([
                { "sheet": 0, "cell": "A1", "value": { "type": "number", "number": 2 } },
                { "sheet": 0, "cell": "C1", "value": { "type": "formula", "formula": formula } },
            ])
        };
        let edited = json!({ "based_on": 0, "language": "de", "changes": typed("B1/8") });
        let (status, answer) = send(&app, &token, "POST", &route, Some(edited)).await;
        let expected = json!({ "sheet": 0, "results": [
            { "cell": "B1", "shown": "4", "numeric": true, "outdated": false },
            { "cell": "C1", "shown": "0,5", "numeric": true, "outdated": false },
        ] });
        assert_eq!((status, answer), (200, expected));
        let edited = json!({ "based_on": 0, "changes": typed("RAND()") });
        let (_, answer) = send(&app, &token, "POST", &route, Some(edited)).await;
        assert_eq!(
            answer["results"][1],
            json!({ "cell": "C1", "shown": "", "numeric": false, "outdated": true })
        );

        let add = json!({ "type": "add", "name": "Trip" });
        for (body, expected) in [
            (
                json!({ "based_on": 5, "changes": [] }),
                (409, "report_changed"),
            ),
            (
                json!({ "based_on": 0, "changes": typed("1+") }),
                (400, "formula_invalid"),
            ),
            (
                json!({ "based_on": 0, "changes": [], "sheet_change": add }),
                (400, "invalid_request"),
            ),
            (
                json!({ "based_on": 0, "changes": [], "sheet": 1 }),
                (404, "not_found"),
            ),
        ] {
            let (status, answer) = send(&app, &token, "POST", &route, Some(body.clone())).await;
            assert_eq!(
                (status, answer["error"].as_str().unwrap()),
                expected,
                "{body}"
            );
        }
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(files.report(id).revision, 0);

        let stranger = logged_in(&files.temp, "stranger", "member");
        restrict(&files.temp, "stranger", &[]);
        let edited = json!({ "based_on": 0, "changes": [] });
        let (status, _) = send(&app, &stranger, "POST", &route, Some(edited)).await;
        assert_eq!(status, 404);
    }

    #[tokio::test]
    async fn sizes_merges_and_formats_are_saved_and_an_older_app_strips_none() {
        let (files, _, id) = costs();
        let token = logged_in(&files.temp, "maker", "member");
        let app = reports_app(&files.temp);
        let book = format!("/{id}/workbook");
        let format = json!({ "kind": "currency", "decimals": 1, "currency": "pound" });
        let edited = json!({ "based_on": 0,
            "changes": [{ "sheet": 0, "cell": "A1", "number_format": format }],
            "sizes": [
                { "sheet": 0, "line": "columns", "first": 2, "last": 3, "size": 20 },
                { "sheet": 0, "line": "rows", "first": 4, "last": 4, "size": 30.5 },
                { "sheet": 0, "line": "rows", "first": 5, "last": 5, "size": null },
            ],
            "merges": [{ "sheet": 0, "merge": ["D1:E2"] }] });
        let (status, saved) = send(&app, &token, "PUT", &book, Some(edited)).await;
        assert_eq!(status, 200, "{saved}");
        let expect = |sheet: &Json| {
            assert_eq!(sheet["merged"], json!(["D1:E2"]));
            assert_eq!(sheet["tables"], json!([]));
            assert_eq!(sheet["columns"][0]["width"], 20.0);
            assert_eq!(
                sheet["rows"],
                json!([{ "row": 4, "height": 30.5, "hidden": false }])
            );
            let look = sheet["cells"][0]["look"].as_u64().unwrap() as usize;
            assert_eq!(sheet["looks"][look]["number_format"], format);
        };
        expect(&saved["sheet"]);
        assert_eq!(saved["sheet"]["cells"][0]["shown"], "£1.5");

        let old = json!({ "based_on": saved["revision"], "changes": [
            { "sheet": 0, "cell": "A1", "value": { "type": "number", "number": 2 } }] });
        let (_, saved) = send(&app, &token, "PUT", &book, Some(old)).await;
        expect(&saved["sheet"]);

        for bad in [
            json!({ "changes": [], "sizes": [{ "sheet": 0, "line": "rows", "first": 1, "last": 1, "size": 500 }] }),
            json!({ "changes": [], "sizes": [{ "sheet": 9, "line": "rows", "first": 1, "last": 1, "size": 5 }] }),
            json!({ "changes": [], "merges": [{ "sheet": 0, "merge": ["E2:F2"] }] }),
            json!({ "changes": [{ "sheet": 0, "cell": "A1", "number_format": { "kind": "odd" } }] }),
        ] {
            let mut bad = bad;
            bad["based_on"] = saved["revision"].clone();
            let (status, answer) = send(&app, &token, "PUT", &book, Some(bad.clone())).await;
            assert_eq!(status, 400, "{bad} {answer}");
        }
    }

    #[tokio::test]
    async fn sheets_are_added_renamed_and_deleted_one_at_a_time() {
        let (files, path, id) = costs();
        let token = logged_in(&files.temp, "maker", "member");
        let app = reports_app(&files.temp);
        let book = format!("/{id}/workbook");
        let put = async |revision: &Json, change: Json, more: Json| {
            let mut edited = json!({ "based_on": revision, "changes": [], "language": "de",
                "sheet_change": change });
            let edited_map = edited.as_object_mut().unwrap();
            edited_map.extend(more.as_object().unwrap().clone());
            send(&app, &token, "PUT", &book, Some(edited)).await
        };
        let names = |answer: &Json| -> Vec<(u64, String)> {
            let sheets = answer["sheets"].as_array().unwrap().iter();
            let name = |sheet: &Json| sheet["name"].as_str().unwrap().to_string();
            sheets
                .map(|sheet| (sheet["sheet"].as_u64().unwrap(), name(sheet)))
                .collect()
        };
        let named = |pairs: &[(u64, &str)]| -> Vec<(u64, String)> {
            let pairs = pairs.iter();
            pairs.map(|(n, name)| (*n, name.to_string())).collect()
        };
        let (_, opened) = send(&app, &token, "GET", &book, None).await;
        assert_eq!(opened["sheets_locked"], false);

        let add = json!({ "type": "add", "name": "Trip" });
        let (status, added) = put(&opened["revision"], add.clone(), json!({})).await;
        assert_eq!(status, 200, "{added}");
        let all = named(&[(0, "Kosten"), (3, "Zweites & Blatt"), (4, "Trip")]);
        assert_eq!(names(&added), all);
        assert_eq!(added["sheet"]["sheet"], 4, "the new one opens");
        let rename = json!({ "type": "rename", "sheet": 4, "name": "Reise" });
        let (_, renamed) = put(&added["revision"], rename, json!({ "sheet": 0 })).await;
        assert_eq!(names(&renamed)[2].1, "Reise");
        assert_eq!(renamed["sheet"]["sheet"], 0);
        let delete = json!({ "type": "delete", "sheet": 3 });
        let (_, deleted) = put(&renamed["revision"], delete, json!({ "sheet": 4 })).await;
        assert_eq!(names(&deleted), named(&[(0, "Kosten"), (3, "Reise")]));
        assert_eq!(
            deleted["sheet"]["sheet"], 3,
            "the same sheet under its new number"
        );
        let scan = files.scan();
        assert_eq!((scan.updated, scan.unchanged), (0, 1), "its own writes");

        let before = fs::read(&path).unwrap();
        let now = &deleted["revision"];
        let typed = json!({ "changes": [{ "sheet": 0, "cell": "A1", "bold": true }] });
        for (revision, change, more, expected) in [
            (
                &opened["revision"],
                add.clone(),
                json!({}),
                (409, "report_changed"),
            ),
            (now, add, typed, (400, "invalid_request")),
            (
                now,
                json!({ "type": "add", "name": "REISE" }),
                json!({}),
                (409, "sheet_name_taken"),
            ),
            (
                now,
                json!({ "type": "add", "name": "a/b" }),
                json!({}),
                (400, "sheet_name_invalid"),
            ),
            (
                now,
                json!({ "type": "delete", "sheet": 1 }),
                json!({}),
                (400, "invalid_request"),
            ),
        ] {
            let (status, answer) = put(revision, change.clone(), more).await;
            let answer = (status, answer["error"].as_str().unwrap());
            assert_eq!(answer, expected, "{change}");
        }
        let uses = json!({ "based_on": now, "changes": [{ "sheet": 0, "cell": "C1",
            "value": { "type": "formula", "formula": "Reise!A1" } }] });
        let (_, saved) = send(&app, &token, "PUT", &book, Some(uses)).await;
        let delete = json!({ "type": "delete", "sheet": 3 });
        let (status, refused) = put(&saved["revision"], delete, json!({})).await;
        assert_eq!((status, &refused["error"]), (409, &json!("sheet_in_use")));
        assert_ne!(fs::read(&path).unwrap(), before);
    }

    #[tokio::test]
    async fn looks_are_sent_and_saved_and_an_older_app_strips_none() {
        let (files, _, id) = costs();
        let token = logged_in(&files.temp, "maker", "member");
        let app = reports_app(&files.temp);
        let book = format!("/{id}/workbook");
        let save = async |revision: &Json, change: Json| {
            let edited = json!({ "based_on": revision, "changes": [change] });
            send(&app, &token, "PUT", &book, Some(edited)).await
        };
        let look_in = |saved: &Json| {
            let cells = saved["sheet"]["cells"].as_array().unwrap();
            let cell = cells.iter().find(|cell| cell["cell"] == "H9").unwrap();
            saved["sheet"]["looks"][cell["look"].as_u64().unwrap() as usize].clone()
        };
        let (_, opened) = send(&app, &token, "GET", &book, None).await;
        assert_eq!(opened["sheet"]["default_size"], 11.0);

        let dressed = json!({ "sheet": 0, "cell": "H9",
            "value": { "type": "text", "text": "Trip" }, "underline": true, "strikethrough": true,
            "size": 14.5, "color": "#0000FF", "fill": "#ffff00", "align": "right",
            "vertical": "center", "wrap": true,
            "borders": { "left": "thin", "bottom": "thick", "top": "none", "right": null } });
        let (status, saved) = save(&opened["revision"], dressed).await;
        assert_eq!(status, 200, "{saved}");
        let expected = json!({ "bold": false, "italic": false, "underline": true,
            "strikethrough": true, "size": 14.5, "color": "#0000ff", "fill": "#ffff00",
            "align": "right", "vertical": "center", "wrap": true, "format": "number",
            "number_format": { "kind": "standard", "decimals": 0 },
            "borders": { "left": { "width": "thin", "color": null },
                "bottom": { "width": "thick", "color": null } } });
        assert_eq!(look_in(&saved), expected);

        // What an app from before these looks sends.
        let old = json!({ "sheet": 0, "cell": "H9", "value": { "type": "number", "number": 1 },
            "bold": true });
        let (_, saved) = save(&saved["revision"], old).await;
        let mut bold = expected;
        bold["bold"] = json!(true);
        assert_eq!(look_in(&saved), bold);

        for bad in [
            json!({ "color": "red" }),
            json!({ "color": "#ff00" }),
            json!({ "fill": "#+12345" }),
            json!({ "align": "justify" }),
            json!({ "vertical": "auto" }),
            json!({ "size": 0 }),
            json!({ "borders": { "left": "medium" } }),
            json!({ "borders": "all" }),
        ] {
            let mut change = json!({ "sheet": 0, "cell": "H9" });
            change
                .as_object_mut()
                .unwrap()
                .extend(bad.as_object().unwrap().clone());
            assert_eq!(save(&saved["revision"], change).await.0, 400, "{bad}");
        }

        let cleared = json!({ "sheet": 0, "cell": "H9", "color": "none", "fill": "none",
            "align": "auto", "wrap": null });
        let (_, saved) = save(&saved["revision"], cleared).await;
        let look = look_in(&saved);
        assert_eq!(
            [&look["color"], &look["fill"], &look["align"]],
            [&Json::Null; 3]
        );
        assert_eq!(look["wrap"], true);
    }

    #[tokio::test]
    async fn only_who_sees_the_library_opens_or_saves_and_only_an_excel_file() {
        let (files, path, id) = costs();
        put(&files, "Letter.docx", &word(""));
        files.scan();
        let letter = files.id_of("Letter.docx");
        let before = fs::read(&path).unwrap();
        let is_missing = |refused: AppErrors| {
            matches!(refused, AppErrors::Database(DatabaseError::EntryNotFound))
        };
        assert!(is_missing(open(&files, letter).await.unwrap_err()));
        restrict(&files.temp, "writer", &[]);
        assert!(is_missing(open(&files, id).await.unwrap_err()));
        let refused = write(&files, id, 0, number("A1", 2.0)).await;
        assert!(is_missing(refused.unwrap_err()));
        assert_eq!(fs::read(&path).unwrap(), before);
    }

    #[tokio::test]
    async fn rules_are_exchanged_as_the_app_knows_them() {
        let (files, _, id) = costs();
        let revision = open(&files, id).await.unwrap().revision;
        let rule = json!({
            "areas": ["A1:B1"],
            "test": {"type": "compare", "operator": "between",
                "value": {"type": "number", "number": 1}, "to": {"type": "number", "number": 2}},
            "stop": true,
            "look": {"bold": true, "fill": "#ffff00"},
        });
        let scale = json!({
            "areas": ["A1:B1"],
            "test": {"type": "scale", "points": [
                {"at": "lowest", "color": "#ffffff"}, {"at": "highest", "color": "#ff0000"}]},
        });
        let edited = json!({
            "based_on": revision, "changes": [],
            "rules": [{"sheet": 0, "rules": [{"content": rule}, {"content": scale}]}],
        });
        let edited: EditedWorkbook = serde_json::from_value(edited).unwrap();
        let saved = save(Arc::clone(&files.temp.db), files.user, id, edited).await;
        let sheet = serde_json::to_value(saved.unwrap().data.sheet).unwrap();
        assert_eq!(sheet["rules_locked"], false);
        assert_eq!(sheet["rules"][0]["id"], 0);
        assert_eq!(sheet["rules"][0]["test"]["to"]["number"], 2.0);
        assert_eq!(sheet["rules"][0]["stop"], true);
        assert_eq!(sheet["rules"][0]["look"]["fill"], "#ffff00");
        assert_eq!(sheet["rules"][0]["look"]["italic"], Json::Null);
        assert_eq!(sheet["rules"][1]["test"]["points"][0]["at"], "lowest");
        assert_eq!(sheet["cells"][0]["rules"], json!([0]));
        assert_eq!(sheet["cells"][0]["scales"], json!([[1, "#ffffff"]]));
        assert_eq!(sheet["cells"][1].get("rules"), None);
    }
}
