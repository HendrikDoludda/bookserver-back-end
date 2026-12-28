//! A sheet's XML read into its cells, each with where it stands in the original.

use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use super::{
    address::{Area, Place, MAX_COLUMN, MAX_ROW},
    formula,
    outdated::Cells,
};
use crate::office::{
    xml::{Element, Tree},
    OfficeError,
};

/// More formulas that fill several cells than a sheet has in practice; every cell is compared with
/// each of them.
const MAX_ARRAYS: usize = 1_000;

#[derive(Debug, Clone, Default, PartialEq)]
pub enum Stored {
    #[default]
    Nothing,
    Text(String),
    /// The text with this number among the workbook's shared ones.
    Shared(usize),
    Number(f64),
    Bool(bool),
    Error(String),
}

/// How a cell's formula stands in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spread {
    /// For its cell alone.
    Own,
    /// Written once for many cells, in the first of the group with this number.
    First(usize),
    /// One of that group, without a text of its own.
    Member(usize),
    /// Fills these cells at once.
    Over(Area),
}

#[derive(Debug, Clone)]
pub struct CellFormula<'t> {
    pub text: String,
    pub spread: Spread,
    pub element: &'t Element,
}

#[derive(Debug, Clone)]
pub struct Cell<'t> {
    pub place: Place,
    pub element: &'t Element,
    pub look: Option<usize>,
    pub formula: Option<CellFormula<'t>>,
    /// What it holds, or its formula's last result.
    pub stored: Stored,
    /// Whether a result is in the file at all, even an empty text.
    pub has_result: bool,
}

#[derive(Debug)]
pub struct Row<'t> {
    pub number: u32,
    pub element: &'t Element,
    /// The look of its empty cells.
    pub look: Option<usize>,
    pub cells: Vec<Cell<'t>>,
}

#[derive(Debug)]
pub struct Grid<'t> {
    pub data: &'t Element,
    pub rows: Vec<Row<'t>>,
    /// Whether every row and cell says where it stands; without that the order alone does.
    pub has_addresses: bool,
}

impl<'t> Grid<'t> {
    pub fn read(tree: &'t Tree) -> Result<Grid<'t>, OfficeError> {
        let data = tree
            .child(&tree.root, "sheetData")
            .ok_or(OfficeError::Unreadable)?;
        let mut grid = Grid {
            data,
            rows: Vec::new(),
            has_addresses: true,
        };
        let mut groups = Groups::default();
        let mut above = 0;
        for row in tree.children(data, "row") {
            let number = match tree.attribute(row, "r") {
                Some(number) => number.parse().map_err(|_| OfficeError::Unreadable)?,
                None => {
                    grid.has_addresses = false;
                    above + 1
                }
            };
            // Out of order or twice, Excel takes the file for damaged as well.
            if number <= above || number > MAX_ROW {
                return Err(OfficeError::Unreadable);
            }
            above = number;
            let mut cells = Vec::new();
            let mut left = 0;
            for cell in tree.children(row, "c") {
                let place = match tree.attribute(cell, "r") {
                    Some(place) => Place::parse(&place).ok_or(OfficeError::Unreadable)?,
                    None => {
                        grid.has_addresses = false;
                        Place {
                            row: number,
                            column: left + 1,
                        }
                    }
                };
                if place.row != number || place.column <= left || place.column > MAX_COLUMN {
                    return Err(OfficeError::Unreadable);
                }
                left = place.column;
                cells.push(read_cell(tree, cell, place, &mut groups)?);
            }
            let is_styled = is_true(tree.attribute(row, "customFormat"));
            grid.rows.push(Row {
                number,
                element: row,
                look: look_of(tree, row).filter(|_| is_styled),
                cells,
            });
        }
        let fills_several = |cell: &&Cell| match &cell.formula {
            Some(CellFormula {
                spread: Spread::Over(area),
                ..
            }) => area.first != area.last,
            _ => false,
        };
        match grid.cells().filter(fills_several).count() > MAX_ARRAYS {
            true => Err(OfficeError::TooLarge),
            false => Ok(grid),
        }
    }

    /// Gives cells the results `found` for them, and takes those `lost` away.
    pub fn take_in(&mut self, found: Option<&BTreeMap<Place, Stored>>, lost: Option<&Cells>) {
        if found.is_none() && lost.is_none() {
            return;
        }
        for cell in self.rows.iter_mut().flat_map(|row| &mut row.cells) {
            if let Some(result) = found.and_then(|found| found.get(&cell.place)) {
                (cell.stored, cell.has_result) = (result.clone(), true);
            } else if cell.formula.is_some() && lost.is_some_and(|lost| lost.contains(cell.place)) {
                (cell.stored, cell.has_result) = (Stored::Nothing, false);
            }
        }
    }

    pub fn row(&self, number: u32) -> Option<&Row<'t>> {
        let at = self.rows.binary_search_by_key(&number, |row| row.number);
        at.ok().map(|at| &self.rows[at])
    }

    pub fn cell(&self, place: Place) -> Option<&Cell<'t>> {
        let cells = &self.row(place.row)?.cells;
        let at = cells.binary_search_by_key(&place, |cell| cell.place);
        at.ok().map(|at| &cells[at])
    }

    pub fn cells(&self) -> impl Iterator<Item = &Cell<'t>> {
        self.rows.iter().flat_map(|row| &row.cells)
    }
}

/// The formulas written once for many cells.
#[derive(Default)]
struct Groups {
    /// The group each of the file's numbers stands for: a number can be used again further down.
    current: HashMap<String, usize>,
    firsts: Vec<(Place, String)>,
}

fn read_cell<'t>(
    tree: &'t Tree,
    cell: &'t Element,
    place: Place,
    groups: &mut Groups,
) -> Result<Cell<'t>, OfficeError> {
    let formula = tree
        .child(cell, "f")
        .map(|formula| read_formula(tree, formula, place, groups))
        .transpose()?;
    let kind = tree.attribute(cell, "t");
    let result = tree.child(cell, "v");
    let text = result.map(|result| text_of(tree, result)).transpose()?;
    // Only a text can be empty: other programs leave it so for what they never worked out.
    let has_result = match &text {
        Some(text) => !text.trim().is_empty() || kind.as_deref() == Some("str"),
        None => false,
    };
    let stored = match (kind.as_deref().unwrap_or("n"), text) {
        ("inlineStr", _) => match tree.child(cell, "is") {
            Some(text) => Stored::Text(rich_text(tree, text)?),
            None => Stored::Nothing,
        },
        (_, None) => Stored::Nothing,
        ("s", Some(number)) => {
            let number = number.trim().parse();
            Stored::Shared(number.map_err(|_| OfficeError::Unreadable)?)
        }
        ("str" | "d", Some(text)) => Stored::Text(unescaped(&text)),
        ("b", Some(text)) => Stored::Bool(matches!(text.trim(), "1" | "true")),
        ("e", Some(text)) => Stored::Error(text),
        (_, Some(text)) if text.trim().is_empty() => Stored::Nothing,
        (_, Some(text)) => {
            let number = text.trim().parse::<f64>().ok();
            let number = number.filter(|number| number.is_finite());
            Stored::Number(number.ok_or(OfficeError::Unreadable)?)
        }
    };
    Ok(Cell {
        place,
        element: cell,
        look: look_of(tree, cell),
        formula,
        stored,
        has_result,
    })
}

fn read_formula<'t>(
    tree: &'t Tree,
    formula: &'t Element,
    place: Place,
    groups: &mut Groups,
) -> Result<CellFormula<'t>, OfficeError> {
    let mut text = text_of(tree, formula)?;
    let spread = match tree.attribute(formula, "t").as_deref() {
        Some("shared") => {
            let number = tree
                .attribute(formula, "si")
                .ok_or(OfficeError::Unreadable)?;
            if text.trim().is_empty() {
                let group = *groups.current.get(&number).ok_or(OfficeError::Unreadable)?;
                let (first, shared) = &groups.firsts[group];
                text = formula::moved(
                    shared,
                    i64::from(place.row) - i64::from(first.row),
                    i64::from(place.column) - i64::from(first.column),
                );
                Spread::Member(group)
            } else {
                let group = groups.firsts.len();
                groups.firsts.push((place, text.clone()));
                groups.current.insert(number, group);
                Spread::First(group)
            }
        }
        Some("array" | "dataTable") => {
            let area = tree.attribute(formula, "ref");
            let area = area.and_then(|area| Area::parse(&area));
            Spread::Over(area.unwrap_or(place.into()))
        }
        _ => Spread::Own,
    };
    Ok(CellFormula {
        text,
        spread,
        element: formula,
    })
}

fn look_of(tree: &Tree, element: &Element) -> Option<usize> {
    tree.attribute(element, "s")?.parse().ok()
}

pub fn is_true(attribute: Option<String>) -> bool {
    matches!(attribute.as_deref(), Some("1" | "true"))
}

fn text_of(tree: &Tree, element: &Element) -> Result<String, OfficeError> {
    let text = tree.text(element).ok_or(OfficeError::Unreadable)?;
    Ok(text.into_owned())
}

/// The text of a shared or inline string: in one piece, or in several of different looks.
pub fn rich_text(tree: &Tree, element: &Element) -> Result<String, OfficeError> {
    let mut text = String::new();
    for child in &element.children {
        match tree.name(child) {
            "t" => text += &text_of(tree, child)?,
            "r" => {
                for piece in tree.children(child, "t") {
                    text += &text_of(tree, piece)?;
                }
            }
            // How it is pronounced, in Japanese files.
            _ => {}
        }
    }
    Ok(unescaped(&text))
}

/// What stands in a string whose text has pieces of different looks; `None` for one in one piece.
pub fn pieces(tree: &Tree, element: &Element) -> Option<Arc<str>> {
    tree.child(element, "r")?;
    Some(tree.source[element.inner.clone()].into())
}

/// Excel writes a character XML can't hold as `_x000D_`.
fn unescaped(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("_x") {
        plain.push_str(&rest[..at]);
        match escape_at(&rest[at..]) {
            Some(c) => {
                plain.push(c);
                rest = &rest[at + 7..];
            }
            None => {
                plain.push_str("_x");
                rest = &rest[at + 2..];
            }
        }
    }
    plain + rest
}

fn escape_at(text: &str) -> Option<char> {
    let digits = text.get(2..6).filter(|_| text.get(6..7) == Some("_"))?;
    if !digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        return None;
    }
    char::from_u32(u32::from_str_radix(digits, 16).ok()?)
}

/// The opposite of [`unescaped`], for a text that happens to look like such a character.
pub fn escaped(text: &str) -> Cow<'_, str> {
    if !text.contains("_x") {
        return text.into();
    }
    let mut written = String::with_capacity(text.len());
    for (at, c) in text.char_indices() {
        if c == '_' && escape_at(&text[at..]).is_some() {
            written.push_str("_x005F");
        }
        written.push(c);
    }
    written.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(rows: &str) -> String {
        format!("<worksheet><sheetData>{rows}</sheetData></worksheet>")
    }

    fn refused(rows: &str) -> Option<OfficeError> {
        let xml = sheet(rows);
        let tree = Tree::parse(&xml).unwrap();
        let read = Grid::read(&tree).err();
        read
    }

    #[test]
    fn every_kind_of_cell_is_read() {
        let xml = sheet(
            "<row r=\"2\"><c r=\"A2\" s=\"3\"><v>1.5E3</v></c><c r=\"B2\" t=\"s\"><v>4</v></c>\
             <c r=\"C2\" t=\"b\"><v>1</v></c><c r=\"D2\" t=\"e\"><v>#N/A</v></c>\
             <c r=\"E2\" t=\"inlineStr\"><is><r><rPr><b/></rPr><t>a &amp; </t></r><r><t>b</t></r>\
             <rPh><t>no</t></rPh></is></c><c r=\"F2\" t=\"str\"><f>A2&amp;\"x\"</f><v>a_x000D_b</v>\
             </c><c r=\"G2\" s=\"1\"/><c r=\"H2\"><f>A2</f></c>\
             <c r=\"I2\"><f>A2</f><v></v></c><c r=\"J2\" t=\"str\"><f>A2</f><v></v></c></row>",
        );
        let tree = Tree::parse(&xml).unwrap();
        let grid = Grid::read(&tree).unwrap();
        let stored: Vec<_> = grid.cells().map(|cell| cell.stored.clone()).collect();
        assert_eq!(
            stored,
            [
                Stored::Number(1500.0),
                Stored::Shared(4),
                Stored::Bool(true),
                Stored::Error("#N/A".to_string()),
                Stored::Text("a & b".to_string()),
                Stored::Text("a\rb".to_string()),
                Stored::Nothing,
                Stored::Nothing,
                Stored::Nothing,
                Stored::Text(String::new()),
            ]
        );
        let cell = |name| grid.cell(Place::parse(name).unwrap());
        assert_eq!(cell("A2").unwrap().look, Some(3));
        assert_eq!(
            cell("F2").unwrap().formula.as_ref().unwrap().text,
            "A2&\"x\""
        );
        assert!(cell("F2").unwrap().has_result && !cell("H2").unwrap().has_result);
        assert!(!cell("I2").unwrap().has_result && cell("J2").unwrap().has_result);
        assert!(cell("A1").is_none() && cell("K2").is_none());
        assert!(grid.has_addresses);
    }

    #[test]
    fn a_formula_written_once_is_read_in_every_cell_it_fills() {
        let xml = sheet(
            "<row r=\"1\"><c r=\"C1\"><f t=\"shared\" ref=\"C1:C2\" si=\"0\">A1*$B$1</f></c></row>\
             <row r=\"2\"><c r=\"C2\"><f t=\"shared\" si=\"0\"/></c></row>\
             <row r=\"3\"><c r=\"C3\"><f t=\"shared\" ref=\"C3:C4\" si=\"0\">A3+1</f></c></row>\
             <row r=\"4\"><c r=\"C4\"><f t=\"shared\" si=\"0\"/></c>\
             <c r=\"D4\"><f t=\"array\" ref=\"D4:D6\">A1:A3</f></c></row>",
        );
        let tree = Tree::parse(&xml).unwrap();
        let grid = Grid::read(&tree).unwrap();
        let formulas: Vec<_> = grid
            .cells()
            .filter_map(|cell| cell.formula.as_ref())
            .map(|formula| (formula.text.as_str(), formula.spread))
            .collect();
        assert_eq!(
            formulas,
            [
                ("A1*$B$1", Spread::First(0)),
                ("A2*$B$1", Spread::Member(0)),
                ("A3+1", Spread::First(1)),
                ("A4+1", Spread::Member(1)),
                ("A1:A3", Spread::Over(Area::parse("D4:D6").unwrap())),
            ]
        );
    }

    #[test]
    fn cells_without_an_address_stand_in_order() {
        let xml = sheet("<row><c><v>1</v></c><c/></row><row r=\"5\"><c r=\"C5\"/><c/></row>");
        let tree = Tree::parse(&xml).unwrap();
        let grid = Grid::read(&tree).unwrap();
        let places: Vec<_> = grid.cells().map(|cell| cell.place.to_string()).collect();
        assert_eq!(places, ["A1", "B1", "C5", "D5"]);
        assert!(!grid.has_addresses);
    }

    #[test]
    fn a_damaged_sheet_is_refused() {
        for rows in [
            "<row r=\"2\"/><row r=\"1\"/>",
            "<row r=\"1\"/><row r=\"1\"/>",
            "<row r=\"0\"/>",
            "<row r=\"1048577\"/>",
            "<row r=\"1\"><c r=\"B1\"/><c r=\"A1\"/></row>",
            "<row r=\"1\"><c r=\"A2\"/></row>",
            "<row r=\"1\"><c r=\"A1\"><v>NaN</v></c></row>",
            "<row r=\"1\"><c r=\"A1\"><v>x</v></c></row>",
            "<row r=\"1\"><c r=\"A1\" t=\"s\"><v>-1</v></c></row>",
            "<row r=\"1\"><c r=\"A1\"><f t=\"shared\" si=\"0\"/></c></row>",
        ] {
            assert_eq!(refused(rows), Some(OfficeError::Unreadable), "{rows}");
        }
        let tree = Tree::parse("<worksheet/>").unwrap();
        assert!(Grid::read(&tree).is_err());
    }

    #[test]
    fn a_text_that_looks_like_an_escape_comes_back() {
        for text in [
            "_x000D_",
            "a_x0041_b_x",
            "_x",
            "plain",
            "__x0041_",
            "_xäöü_",
            "_x005F_",
        ] {
            assert_eq!(unescaped(&escaped(text)), text);
        }
        assert_eq!(unescaped("_x000D_"), "\r");
        assert_eq!(unescaped("_x00zz_ä"), "_x00zz_ä");
    }
}
