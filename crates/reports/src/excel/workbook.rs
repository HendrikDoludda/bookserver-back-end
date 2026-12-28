//! A workbook: its sheets, the texts and looks they share, and a sheet as the app shows it.

use std::{
    collections::HashMap,
    io::{Read, Seek},
    sync::Arc,
};

use super::{
    address::{Area, Place},
    conditions::{self, Known},
    formula::Names,
    model::{
        Cell, Columns, FormatKind, Lock, Locked, Look, Row, SheetName, SheetView, Test, Value,
    },
    results::Results,
    shown::{date_of, Format, Language},
    source::{self, is_true, pieces, rich_text, Grid, Spread, Stored},
    styles::{theme_colors, Styles},
    NAMESPACE,
};
use crate::office::{
    package::{Changes, Package},
    xml::{Element, Tree},
    OfficeError, ReadOnly,
};

const STRICT_NAMESPACE: &str = "http://purl.oclc.org/ooxml/spreadsheetml/main";

/// How many cells a sheet is shown with: the answer holds them all. Empty ones only fill what room
/// is left.
pub const MAX_CELLS: usize = 200_000;

pub struct Workbook {
    pub xml: String,
    pub sheets: Vec<Sheet>,
    pub styles: Styles,
    pub from_1904: bool,
    pub read_only: Option<ReadOnly>,
    /// Its author locked which sheets it has, and their names.
    pub sheets_locked: bool,
    shared: Vec<Shared>,
}

/// A text cells refer to by its number.
struct Shared {
    text: String,
    pieces: Option<Arc<str>>,
}

pub struct Sheet {
    pub name: String,
    /// `None` for one without cells, such as a chart on a sheet of its own.
    pub part: Option<String>,
    is_hidden: bool,
}

impl Sheet {
    /// The part of a sheet the app shows.
    pub fn shown(&self) -> Option<&str> {
        self.part.as_deref().filter(|_| !self.is_hidden)
    }
}

impl Workbook {
    pub fn read<R: Read + Seek>(package: &mut Package<R>) -> Result<Workbook, OfficeError> {
        let xml = package
            .part(&package.document.clone())?
            .ok_or(OfficeError::Unreadable)?;
        let relations = package.relations(&package.document.clone())?;
        let target = |kind: &str| {
            let relation = relations.iter().find(|relation| relation.kind == kind);
            relation.map(|relation| relation.target.clone())
        };
        let tree = Tree::parse(&xml)?;
        // Every known program but a few leaves the prefix out; with one, no element would be found.
        if tree.name(&tree.root) != "workbook" {
            return Err(OfficeError::Unreadable);
        }
        let read_only = if package.is_signed() {
            Some(ReadOnly::Signed)
        } else {
            match tree.attribute(&tree.root, "xmlns").as_deref() {
                Some(NAMESPACE) => None,
                Some(STRICT_NAMESPACE) => Some(ReadOnly::Strict),
                _ => return Err(OfficeError::Unreadable),
            }
        };
        let list = tree.child(&tree.root, "sheets");
        let mut sheets = Vec::new();
        for sheet in list.iter().flat_map(|list| tree.children(list, "sheet")) {
            let id = tree.attribute(sheet, "r:id");
            let part = relations
                .iter()
                .find(|relation| Some(&relation.id) == id.as_ref())
                .filter(|relation| relation.kind == "worksheet");
            sheets.push(Sheet {
                name: tree
                    .attribute(sheet, "name")
                    .ok_or(OfficeError::Unreadable)?,
                part: part.map(|relation| relation.target.clone()),
                is_hidden: matches!(
                    tree.attribute(sheet, "state").as_deref(),
                    Some("hidden" | "veryHidden")
                ),
            });
        }
        let properties = tree.child(&tree.root, "workbookPr");
        let from_1904 = is_true(properties.and_then(|p| tree.attribute(p, "date1904")));
        let protection = tree.child(&tree.root, "workbookProtection");
        let sheets_locked = is_true(protection.and_then(|p| tree.attribute(p, "lockStructure")));
        let mut part = |kind| match target(kind) {
            Some(name) => package.part(&name),
            None => Ok(None),
        };
        let theme = part("theme")?.map(|theme| theme_colors(&theme));
        let styles = Styles::read(part("styles")?, &theme.unwrap_or_default())?;
        let shared = match part("sharedStrings")? {
            Some(texts) => {
                let tree = Tree::parse(&texts)?;
                let texts = tree.children(&tree.root, "si");
                texts
                    .map(|text| {
                        Ok(Shared {
                            text: rich_text(&tree, text)?,
                            pieces: pieces(&tree, text),
                        })
                    })
                    .collect::<Result<_, OfficeError>>()?
            }
            None => Vec::new(),
        };
        drop(tree);
        Ok(Workbook {
            xml,
            sheets,
            styles,
            from_1904,
            read_only,
            sheets_locked,
            shared,
        })
    }

    /// The sheets the app shows, in order.
    pub fn sheet_names(&self) -> Vec<SheetName> {
        let shown = self.sheets.iter().enumerate();
        shown
            .filter(|(_, sheet)| sheet.shown().is_some())
            .map(|(number, sheet)| SheetName {
                sheet: number,
                name: sheet.name.clone(),
            })
            .collect()
    }

    /// What a formula typed into this workbook can name.
    pub fn names<R: Read + Seek>(&self, package: &mut Package<R>) -> Result<Names, OfficeError> {
        let mut tables = Vec::new();
        for part in self.sheets.iter().filter_map(|sheet| sheet.part.as_ref()) {
            for relation in package.relations(part)? {
                if relation.kind != "table" {
                    continue;
                }
                if let Some(xml) = package.part(&relation.target)? {
                    let tree = Tree::parse(&xml)?;
                    tables.extend(tree.attribute(&tree.root, "displayName"));
                }
            }
        }
        Ok(Names {
            sheets: self.sheets.iter().map(|sheet| sheet.name.clone()).collect(),
            tables,
        })
    }

    /// `stored` with the text a shared one stands for.
    pub fn resolved(&self, stored: &Stored) -> Result<Stored, OfficeError> {
        Ok(match stored {
            Stored::Shared(number) => {
                let text = self.shared.get(*number);
                Stored::Text(text.ok_or(OfficeError::Unreadable)?.text.clone())
            }
            other => other.clone(),
        })
    }

    /// What `cell` holds, as [`pieces`] of different looks.
    pub fn pieces(&self, tree: &Tree, cell: &source::Cell) -> Option<Arc<str>> {
        match cell.stored {
            Stored::Shared(number) => self.shared.get(number)?.pieces.clone(),
            Stored::Text(_) => pieces(tree, tree.child(cell.element, "is")?),
            _ => None,
        }
    }

    /// The sheet with the number `sheet`, as `changes` leave it and with `results`; `None` when the
    /// app shows none of that number.
    pub fn view<R: Read + Seek>(
        &self,
        package: &mut Package<R>,
        (sheet, language): (usize, Language),
        changes: &Changes,
        results: &Results,
    ) -> Result<Option<SheetView>, OfficeError> {
        let Some(part) = self.sheets.get(sheet).and_then(Sheet::shown) else {
            return Ok(None);
        };
        let xml = package.changed(part, changes)?;
        let xml = xml.ok_or(OfficeError::Unreadable)?;
        let tree = Tree::parse(&xml)?;
        let mut grid = Grid::read(&tree)?;
        grid.take_in(results.found.get(&sheet), results.lost.get(&sheet));
        let Locks { locked, tables } = locked(package, part, &grid)?;
        let mut view = SheetView {
            sheet,
            protected: is_protected(&tree),
            default_size: self.styles.default_size(),
            merged: merged(&tree).iter().map(Area::to_string).collect(),
            locked: locked
                .into_iter()
                .map(|(area, why)| Locked {
                    area: area.to_string(),
                    why,
                })
                .collect(),
            tables: tables.iter().map(Area::to_string).collect(),
            ..SheetView::default()
        };
        read_frame(&tree, &mut view);
        (view.rules, view.rules_locked) = conditions::rules(&tree, &self.styles);
        view.rows = grid
            .rows
            .iter()
            .filter_map(|row| read_row(&tree, row))
            .collect();

        let mut looks = Looks {
            workbook: self,
            language,
            numbers: HashMap::new(),
            formats: Vec::new(),
            looks: Vec::new(),
        };
        // What the cells hold, for the rules.
        let mut known = Vec::new();
        // Empty cells whose look shows, and those where it only shows once something is typed.
        let (mut seen, mut unseen) = (Vec::new(), Vec::new());
        for cell in grid.cells() {
            let look = looks.number(cell.look.unwrap_or(0));
            if cell.formula.is_none() && cell.stored == Stored::Nothing {
                let own = &looks.looks[look];
                if own.fill.is_some() || !own.borders.is_none() {
                    seen.push((cell, look));
                } else if *own != Look::default() {
                    unseen.push((cell, look));
                }
                continue;
            }
            if view.cells.len() == MAX_CELLS {
                return Err(OfficeError::TooLarge);
            }
            let stored = self.resolved(&cell.stored)?;
            if !view.rules.is_empty() {
                known.push(Known {
                    place: cell.place,
                    stored: stored.clone(),
                    is_outdated: false,
                });
            }
            view.cells
                .push(self.show(cell, stored, (look, &looks.formats[look]), language));
        }
        seen.truncate(MAX_CELLS - view.cells.len());
        if unseen.len() <= MAX_CELLS - view.cells.len() - seen.len() {
            seen.append(&mut unseen);
        }
        for (cell, look) in seen {
            let format = &looks.formats[look];
            view.cells
                .push(self.show(cell, Stored::Nothing, (look, format), language));
        }
        view.looks = looks.looks;
        // An array's other cells hold a result each, but no formula.
        for cell in grid.cells() {
            let Some(formula) = &cell.formula else {
                continue;
            };
            if let (Spread::Over(area), false) = (formula.spread, cell.has_result) {
                if area.first == area.last {
                    continue;
                }
                for other in &mut view.cells {
                    let place = Place::parse(&other.cell);
                    other.outdated |= place.is_some_and(|place| area.contains(place));
                }
            }
        }
        // The first cells shown are those that hold something.
        for (known, cell) in known.iter_mut().zip(&view.cells) {
            known.is_outdated = cell.outdated;
        }
        let hits = conditions::work_out(&mut view.rules, &known, language);
        for (cell, hits) in view.cells.iter_mut().zip(hits) {
            (cell.rules, cell.scales) = (hits.rules, hits.scales);
        }
        self.name_dates(&mut view);
        Ok(Some(view))
    }

    /// Shows what rules compare with as the first of their cells shows its numbers: the file has a
    /// date as a number too.
    fn name_dates(&self, view: &mut SheetView) {
        for rule in &mut view.rules {
            let Some(Test::Compare { value, to, .. }) = &mut rule.content.test else {
                continue;
            };
            let first = rule
                .content
                .areas
                .first()
                .and_then(|area| Area::parse(area));
            let first = first.map(|area| area.first.to_string());
            let cell = view
                .cells
                .iter()
                .find(|cell| Some(&cell.cell) == first.as_ref());
            let format = cell.map(|cell| view.looks[cell.look].format);
            for value in std::iter::once(value).chain(to) {
                let Value::Number { number, percent } = value else {
                    continue;
                };
                match format {
                    Some(FormatKind::Percent) => *percent = true,
                    Some(FormatKind::Date) => {
                        if let Some(date) = date_of(*number, self.from_1904) {
                            *value = Value::Date { date };
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn show(
        &self,
        cell: &source::Cell,
        stored: Stored,
        (look, format): (usize, &Format),
        language: Language,
    ) -> Cell {
        let numeric = matches!(stored, Stored::Number(_));
        let shown = match &stored {
            Stored::Nothing | Stored::Shared(_) => String::new(),
            Stored::Text(text) => text.clone(),
            Stored::Error(error) => language.error(error).to_string(),
            Stored::Number(number) => format.show(*number),
            Stored::Bool(value) => language.truth(*value).to_string(),
        };
        let value = match (&cell.formula, stored) {
            (Some(formula), _) => Value::Formula {
                formula: formula.text.clone(),
            },
            (None, Stored::Nothing | Stored::Shared(_)) => Value::Empty,
            (None, Stored::Text(text)) => Value::Text { text },
            (None, Stored::Error(error)) => Value::Error { error },
            (None, Stored::Bool(bool)) => Value::Bool { bool },
            (None, Stored::Number(number)) => {
                let date = match format.is_date {
                    true => date_of(number, self.from_1904),
                    false => None,
                };
                match date {
                    Some(date) => Value::Date { date },
                    None => Value::Number {
                        number,
                        percent: false,
                    },
                }
            }
        };
        let says_it = matches!(&value, Value::Text { .. } | Value::Empty);
        Cell {
            cell: cell.place.to_string(),
            outdated: cell.formula.is_some() && !cell.has_result,
            value,
            shown: (!says_it).then_some(shown),
            look,
            numeric,
            rules: Vec::new(),
            scales: Vec::new(),
        }
    }
}

/// The looks a sheet uses, under numbers of their own.
struct Looks<'w> {
    workbook: &'w Workbook,
    language: Language,
    numbers: HashMap<usize, usize>,
    formats: Vec<Format>,
    looks: Vec<Look>,
}

impl Looks<'_> {
    fn number(&mut self, look: usize) -> usize {
        if let Some(number) = self.numbers.get(&look) {
            return *number;
        }
        let styles = &self.workbook.styles;
        let format = styles.format(look, self.language, self.workbook.from_1904);
        self.looks.push(styles.look(look, &format));
        self.formats.push(format);
        self.numbers.insert(look, self.looks.len() - 1);
        self.looks.len() - 1
    }
}

pub fn is_protected(tree: &Tree) -> bool {
    let protection = tree.child(&tree.root, "sheetProtection");
    is_true(protection.and_then(|protection| tree.attribute(protection, "sheet")))
}

pub fn merged(tree: &Tree) -> Vec<Area> {
    let list = tree.child(&tree.root, "mergeCells");
    list.iter()
        .flat_map(|list| tree.children(list, "mergeCell"))
        .filter_map(|area| Area::parse(&tree.attribute(area, "ref")?))
        .collect()
}

pub struct Locks {
    /// What isn't edited.
    pub locked: Vec<(Area, Lock)>,
    pub tables: Vec<Area>,
}

/// The areas of the sheet in `part` that can't be changed in every way.
pub fn locked<R: Read + Seek>(
    package: &mut Package<R>,
    part: &str,
    grid: &Grid,
) -> Result<Locks, OfficeError> {
    let mut tables = Vec::new();
    let mut locked: Vec<(Area, Lock)> = grid
        .cells()
        .filter_map(|cell| match cell.formula.as_ref()?.spread {
            Spread::Over(area) => Some((area, Lock::Array)),
            _ => None,
        })
        .collect();
    for relation in package.relations(part)? {
        if !matches!(relation.kind.as_str(), "table" | "pivotTable") {
            continue;
        }
        let xml = package.part(&relation.target)?;
        let xml = xml.ok_or(OfficeError::Unreadable)?;
        let tree = Tree::parse(&xml)?;
        let area_of = |element: &Element| Area::parse(&tree.attribute(element, "ref")?);
        if relation.kind == "pivotTable" {
            let area = tree.child(&tree.root, "location").and_then(area_of);
            locked.extend(area.map(|area| (area, Lock::Pivot)));
            continue;
        }
        let Some(area) = area_of(&tree.root) else {
            continue;
        };
        tables.push(area);
        let rows = |name, usual| -> u32 {
            let count = tree.attribute(&tree.root, name);
            count.and_then(|count| count.parse().ok()).unwrap_or(usual)
        };
        let header = rows("headerRowCount", 1);
        if header > 0 {
            let mut header_area = area;
            header_area.last.row = area.last.row.min(area.first.row + header - 1);
            locked.push((header_area, Lock::Table));
        }
        let totals = rows("totalsRowCount", 0);
        if totals > 0 {
            let mut totals_area = area;
            totals_area.first.row = area
                .first
                .row
                .max((area.last.row + 1).saturating_sub(totals));
            locked.push((totals_area, Lock::Table));
        }
    }
    Ok(Locks { locked, tables })
}

/// The widths of the columns, and what stays in place as the sheet scrolls.
fn read_frame(tree: &Tree, view: &mut SheetView) {
    let number = |element: &Element, name: &str| -> Option<f64> {
        let number = tree.attribute(element, name)?.parse().ok();
        number.filter(|number: &f64| number.is_finite() && *number >= 0.0)
    };
    let pane = tree
        .child(&tree.root, "sheetViews")
        .and_then(|views| tree.child(views, "sheetView"))
        .and_then(|sheet| tree.child(sheet, "pane"));
    if let Some(pane) = pane {
        let state = tree.attribute(pane, "state");
        if matches!(state.as_deref(), Some("frozen" | "frozenSplit")) {
            view.frozen_rows = number(pane, "ySplit").unwrap_or(0.0) as u32;
            view.frozen_columns = number(pane, "xSplit").unwrap_or(0.0) as u32;
        }
    }
    let format = tree.child(&tree.root, "sheetFormatPr");
    view.default_width = format.and_then(|format| number(format, "defaultColWidth"));
    let columns = tree.child(&tree.root, "cols");
    view.columns = columns
        .iter()
        .flat_map(|columns| tree.children(columns, "col"))
        .filter_map(|column| {
            Some(Columns {
                first: number(column, "min")? as u32,
                last: number(column, "max")? as u32,
                width: number(column, "width"),
                hidden: is_true(tree.attribute(column, "hidden")),
            })
        })
        .collect();
}

pub fn read_row(tree: &Tree, row: &source::Row) -> Option<Row> {
    let hidden = is_true(tree.attribute(row.element, "hidden"));
    let height = tree
        .attribute(row.element, "ht")
        .filter(|_| is_true(tree.attribute(row.element, "customHeight")))
        .and_then(|height| height.parse::<f64>().ok())
        .filter(|height| height.is_finite() && *height >= 0.0);
    (hidden || height.is_some()).then_some(Row {
        row: row.number,
        height,
        hidden,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::excel::{
        model::{FormatKind, Lock},
        test_files::{self, opened, seen, sheet_xml, view, workbook, workbook_with, zip_of, SHEET},
    };

    fn cell<'v>(view: &'v SheetView, name: &str) -> &'v Cell {
        view.cells.iter().find(|cell| cell.cell == name).unwrap()
    }

    #[test]
    fn a_sheet_shows_what_its_cells_hold_and_show() {
        let file = workbook(
            "<row r=\"1\"><c r=\"A1\" s=\"1\" t=\"s\"><v>0</v></c><c r=\"B1\" s=\"3\"><v>1234.5</v>\
             </c><c r=\"C1\" s=\"2\"><v>46380</v></c><c r=\"D1\" t=\"b\"><v>0</v></c>\
             <c r=\"E1\" s=\"3\"><f>B1*2</f><v>2469</v></c><c r=\"F1\"><f>B1</f></c>\
             <c r=\"G1\" t=\"e\"><v>#N/A</v></c><c r=\"H1\" s=\"5\"><v>0.5</v></c>\
             <c r=\"I1\"/><c r=\"J1\" s=\"1\"/></row>",
        );
        let view = view(&file, 0, Language::German);
        let shown = |name| cell(&view, name).shown.as_deref();
        assert_eq!(
            cell(&view, "A1").value,
            Value::Text {
                text: "Größe".to_string()
            }
        );
        assert_eq!(shown("A1"), None);
        assert!(view.looks[cell(&view, "A1").look].bold);
        assert_eq!(shown("B1"), Some("1.234,50 €"));
        assert_eq!(
            cell(&view, "C1").value,
            Value::Date {
                date: "2026-12-24".to_string()
            }
        );
        assert_eq!(shown("C1"), Some("24.12.2026"));
        assert_eq!(shown("D1"), Some("FALSCH"));
        assert_eq!(shown("G1"), Some("#NV"));
        let error = "#N/A".to_string();
        assert_eq!(
            cell(&view, "G1").value,
            Value::Error { error },
            "as the file has it"
        );
        assert_eq!(
            cell(&view, "E1").value,
            Value::Formula {
                formula: "B1*2".to_string()
            }
        );
        assert_eq!(
            (shown("E1"), cell(&view, "E1").outdated),
            (Some("2.469,00 €"), false)
        );
        assert!(cell(&view, "F1").outdated);
        assert!(cell(&view, "E1").numeric && !cell(&view, "A1").numeric);
        assert_eq!(
            view.looks[cell(&view, "H1").look].format,
            FormatKind::Percent
        );
        assert!(
            !view.cells.iter().any(|cell| cell.cell == "I1"),
            "empty and plain"
        );
        assert_eq!(cell(&view, "J1").value, Value::Empty, "it has a colour");
    }

    #[test]
    fn a_sheets_frame_is_read() {
        let xml = sheet_xml(
            "<sheetViews><sheetView><pane xSplit=\"1\" ySplit=\"2\" state=\"frozen\"/></sheetView>\
             </sheetViews><sheetFormatPr defaultColWidth=\"12\"/><cols><col min=\"2\" max=\"3\" \
             width=\"20.5\"/><col min=\"4\" max=\"4\" hidden=\"1\"/></cols>",
            "<row r=\"1\" ht=\"30\" customHeight=\"1\"/><row r=\"2\" ht=\"15\"/>\
             <row r=\"3\" hidden=\"1\"/>",
            "<sheetProtection sheet=\"1\"/><mergeCells><mergeCell ref=\"A1:C1\"/></mergeCells>",
        );
        let view = view(&workbook_with(&[(SHEET, &xml)]), 0, Language::English);
        assert!(view.protected);
        assert_eq!((view.frozen_rows, view.frozen_columns), (2, 1));
        assert_eq!(view.default_width, Some(12.0));
        assert_eq!(view.columns[0].width, Some(20.5));
        assert!(view.columns[1].hidden);
        let rows: Vec<_> = view.rows.iter().map(|row| (row.row, row.height)).collect();
        assert_eq!(rows, [(1, Some(30.0)), (3, None)]);
        assert_eq!(view.merged, ["A1:C1"]);
    }

    #[test]
    fn hidden_sheets_and_charts_arent_shown_but_counted() {
        let (mut package, book) = opened(&workbook("")).unwrap();
        let names: Vec<_> = book
            .sheet_names()
            .into_iter()
            .map(|sheet| (sheet.sheet, sheet.name))
            .collect();
        assert_eq!(
            names,
            [
                (0, "Kosten".to_string()),
                (3, "Zweites & Blatt".to_string())
            ]
        );
        for none in [1, 2, 4] {
            let view = seen(&book, &mut package, none).unwrap();
            assert!(view.is_none(), "{none}");
        }
    }

    #[test]
    fn a_tables_header_and_totals_and_a_pivot_table_are_locked() {
        let relations = "<Relationships><Relationship Id=\"a\" Type=\"x/table\" \
            Target=\"../tables/table1.xml\"/><Relationship Id=\"b\" Type=\"x/pivotTable\" \
            Target=\"/xl/pivot.xml\"/></Relationships>";
        let file = workbook_with(&[
            (
                SHEET,
                &sheet_xml(
                    "",
                    "<row r=\"9\"><c r=\"F9\"><f t=\"array\" ref=\"F9:G9\">A1:B1</f></c></row>",
                    "",
                ),
            ),
            ("xl/worksheets/_rels/sheet1.xml.rels", relations),
            (
                "xl/tables/table1.xml",
                "<table displayName=\"Sales\" ref=\"A2:C9\" totalsRowCount=\"1\"/>",
            ),
            (
                "xl/pivot.xml",
                "<pivotTableDefinition><location ref=\"E1:F5\"/></pivotTableDefinition>",
            ),
        ]);
        let locked: Vec<_> = view(&file, 0, Language::German)
            .locked
            .into_iter()
            .map(|locked| (locked.area, locked.why))
            .collect();
        assert_eq!(
            locked,
            [
                ("F9:G9".to_string(), Lock::Array),
                ("A2:C2".to_string(), Lock::Table),
                ("A9:C9".to_string(), Lock::Table),
                ("E1:F5".to_string(), Lock::Pivot),
            ]
        );
        let (mut package, book) = opened(&file).unwrap();
        assert_eq!(book.names(&mut package).unwrap().tables, ["Sales"]);
    }

    #[test]
    fn a_strict_or_signed_workbook_is_only_read() {
        let xml = String::from_utf8(crate::excel::test_files::part(
            &workbook(""),
            "xl/workbook.xml",
        ))
        .unwrap();
        let strict = xml.replace(NAMESPACE, STRICT_NAMESPACE);
        let read_only = |more: &[(&str, &str)]| opened(&workbook_with(more)).unwrap().1.read_only;
        assert_eq!(read_only(&[]), None);
        assert_eq!(
            read_only(&[("xl/workbook.xml", &strict)]),
            Some(ReadOnly::Strict)
        );
        assert_eq!(
            read_only(&[("_xmlsignatures/a.xml", "")]),
            Some(ReadOnly::Signed)
        );
    }

    #[test]
    fn a_broken_or_hostile_workbook_is_refused() {
        let refused = |more: &[(&str, &str)]| {
            let (mut package, book) = match opened(&workbook_with(more)) {
                Ok(opened) => opened,
                Err(error) => return Some(error),
            };
            seen(&book, &mut package, 0).err()
        };
        assert!(opened(b"\xd0\xcf\x11\xe0").is_err(), "encrypted");
        assert!(opened(&zip_of(&[("a", b"b")])).is_err());
        let unreadable = Some(OfficeError::Unreadable);
        assert_eq!(refused(&[("xl/workbook.xml", "<x:workbook/>")]), unreadable);
        assert_eq!(
            refused(&[(SHEET, "<!DOCTYPE a [<!ENTITY b \"c\">]><worksheet/>")]),
            unreadable
        );
        let lost = sheet_xml(
            "",
            "<row r=\"1\"><c r=\"A1\" t=\"s\"><v>99</v></c></row>",
            "",
        );
        assert_eq!(
            refused(&[(SHEET, &lost)]),
            unreadable,
            "no such shared text"
        );
        let huge = " ".repeat(crate::office::package::MAX_PART_BYTES as usize + 1);
        assert_eq!(refused(&[(SHEET, &huge)]), Some(OfficeError::TooLarge));
    }

    #[test]
    fn a_sheet_with_too_many_cells_is_refused() {
        let rows: String = (1..=MAX_CELLS / 1_000 + 1)
            .map(|row| {
                let cells = "<c><v>1</v></c>".repeat(1_000);
                format!("<row r=\"{row}\">{cells}</row>")
            })
            .collect();
        let file = workbook(&rows);
        let (mut package, book) = opened(&file).unwrap();
        let refused = seen(&book, &mut package, 0).err();
        assert_eq!(refused, Some(OfficeError::TooLarge));
    }

    /// `count` cells `cell`, which has no address, in rows from `first` on.
    fn many(first: usize, count: usize, cell: &str) -> String {
        let rows = (0..count.div_ceil(1_000)).map(|row| {
            let cells = cell.repeat((count - row * 1_000).min(1_000));
            format!("<row r=\"{}\">{cells}</row>", first + row)
        });
        rows.collect()
    }

    #[test]
    fn empty_cells_with_a_look_of_their_own_are_shown() {
        let styles = test_files::styles()
            .replace(
                "<border/>",
                "<border/><border><top style=\"thin\"/></border>",
            )
            .replace(
                "</cellXfs>",
                "<xf borderId=\"1\"/><xf fontId=\"1\"/></cellXfs>",
            );
        let rows = "<row r=\"1\"><c r=\"A1\" s=\"6\"/><c r=\"B1\" s=\"7\"/><c r=\"C1\" s=\"0\"/>\
            <c r=\"D1\"/><c r=\"E1\" s=\"4\"/><c r=\"F1\"><v>1</v></c></row>";
        let file = workbook_with(&[
            (SHEET, &sheet_xml("", rows, "")),
            ("xl/styles.xml", &styles),
        ]);
        let view = view(&file, 0, Language::German);
        let mut names: Vec<&str> = view.cells.iter().map(|cell| cell.cell.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["A1", "B1", "E1", "F1"]);
        assert!(view.looks[cell(&view, "A1").look].borders.top.is_some());
        assert!(view.looks[cell(&view, "B1").look].bold);
        assert_eq!(cell(&view, "A1").value, Value::Empty);
    }

    #[test]
    fn empty_cells_only_take_the_room_that_is_left() {
        let full = "<c><v>1</v></c>";
        // A fill is seen, a text's format isn't.
        let (seen, unseen) = ("<c s=\"1\"/>", "<c s=\"4\"/>");
        let count = |full_cells: usize, seen_cells: usize, unseen_cells: usize| {
            let rows = many(1, full_cells, full)
                + &many(1_001, seen_cells, seen)
                + &many(2_001, unseen_cells, unseen);
            let view = view(&workbook(&rows), 0, Language::German);
            let of = |wanted: fn(&Look) -> bool| {
                let is_so =
                    |cell: &&Cell| cell.value == Value::Empty && wanted(&view.looks[cell.look]);
                view.cells.iter().filter(is_so).count()
            };
            let (seen, unseen) = (
                of(|look| look.fill.is_some()),
                of(|look| look.fill.is_none()),
            );
            assert_eq!(view.cells.len() - seen - unseen, full_cells);
            (seen, unseen)
        };
        assert_eq!(count(MAX_CELLS, 5, 5), (0, 0));
        assert_eq!(count(MAX_CELLS - 7, 5, 2), (5, 2));
        assert_eq!(count(MAX_CELLS - 7, 5, 3), (5, 0));
        assert_eq!(count(MAX_CELLS - 7, 9, 1), (7, 0));
        assert_eq!(count(1, MAX_CELLS + 1, 0), (MAX_CELLS - 1, 0));
    }
}
