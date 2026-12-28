//! Which formulas of a workbook need a result: those without one, and those with `TODAY` or `NOW`,
//! whose last one was another day's.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::{Read, Seek},
};

use super::{
    address::{Area, Place},
    calculate::{calculated, Asked, Given, Values},
    formula::{self, Needs},
    model::Edits,
    outdated::{outdated, Cells, Node},
    patch::{self, Patch, MAX_READ},
    prepared::{self, Name, Prepared, Scope, Table},
    shown::{serial_of, Language},
    source::{is_true, Grid, Spread, Stored},
    workbook::Workbook,
};
use crate::office::{
    package::{Changes, Package},
    xml::Tree,
    OfficeError,
};

/// What came of calculating.
#[derive(Default)]
pub struct Results {
    pub found: Values,
    /// Formulas whose stored result is another day's, and which couldn't be calculated.
    pub lost: HashMap<usize, Cells>,
}

struct Found {
    sheet: usize,
    place: Place,
    spread: Spread,
    text: String,
    has_result: bool,
}

/// The results missing in the workbook as `changes` leave it, or those the sheet `only` needs.
/// Without any when it can't be read for them: it opens all the same.
pub fn missing<R: Read + Seek>(
    package: &mut Package<R>,
    workbook: &Workbook,
    changes: &Changes,
    only: Option<usize>,
    language: Language,
) -> Results {
    let results = find(package, workbook, changes, only, language);
    results.unwrap_or_default()
}

/// `edits` made on `workbook`, with the results they lead to: on all sheets, or on the one asked
/// for and those it needs. Changed looks alone lead to none.
pub fn patched<R: Read + Seek>(
    package: &mut Package<R>,
    workbook: &mut Workbook,
    edits: impl Into<Edits>,
    (only, language): (Option<usize>, Language),
) -> Result<(Patch, Results), OfficeError> {
    let mut patch = patch::patch(package, workbook, edits)?;
    if only.is_none() && !patch.changes_content {
        return Ok((patch, Results::default()));
    }
    let results = missing(package, workbook, &patch.changes, only, language);
    if only.is_none() {
        patch.take_in(package, workbook, &results.found)?;
    }
    Ok((patch, results))
}

fn find<R: Read + Seek>(
    package: &mut Package<R>,
    workbook: &Workbook,
    changes: &Changes,
    only: Option<usize>,
    language: Language,
) -> Result<Results, OfficeError> {
    // Its days are other numbers.
    if workbook.from_1904 {
        return Ok(Results::default());
    }
    let mut formulas = Vec::new();
    let mut read = 0;
    for (number, sheet) in workbook.sheets.iter().enumerate() {
        let Some(part) = &sheet.part else {
            continue;
        };
        let xml = package.changed(part, changes)?;
        let xml = xml.ok_or(OfficeError::Unreadable)?;
        read += xml.len();
        if read > MAX_READ {
            return Err(OfficeError::TooLarge);
        }
        if !xml.contains("<f") {
            continue;
        }
        let tree = Tree::parse(&xml)?;
        for cell in Grid::read(&tree)?.cells() {
            if let Some(formula) = &cell.formula {
                formulas.push(Found {
                    sheet: number,
                    place: cell.place,
                    spread: formula.spread,
                    text: formula.text.clone(),
                    has_result: cell.has_result,
                });
            }
        }
    }
    let is_wanted = |sheet: usize| only.is_none_or(|only| only == sheet);
    let is_missing = |found: &Found| !found.has_result && is_wanted(found.sheet);
    let is_volatile: Vec<bool> = formulas
        .iter()
        .map(|found| prepared::is_volatile(&found.text))
        .collect();
    if !formulas.iter().any(is_missing) && !is_volatile.contains(&true) {
        return Ok(Results::default());
    }

    let mut values = Values::new();
    let mut hidden: HashMap<usize, Vec<u32>> = HashMap::new();
    let mut unknown: HashMap<usize, Cells> = HashMap::new();
    let mut scope = scope_of(package, workbook)?;
    let holders: HashSet<(usize, Place)> = formulas
        .iter()
        .filter(|found| !matches!(found.spread, Spread::Over(_)))
        .map(|found| (found.sheet, found.place))
        .collect();
    for (number, sheet) in workbook.sheets.iter().enumerate() {
        let Some(part) = &sheet.part else {
            continue;
        };
        let xml = package.changed(part, changes)?;
        let xml = xml.ok_or(OfficeError::Unreadable)?;
        let tree = Tree::parse(&xml)?;
        let grid = Grid::read(&tree)?;
        let mut cells = BTreeMap::new();
        for row in &grid.rows {
            if is_true(tree.attribute(row.element, "hidden")) {
                hidden.entry(number).or_default().push(row.number);
            }
            for cell in &row.cells {
                let stored = workbook.resolved(&cell.stored)?;
                if stored != Stored::Nothing || holders.contains(&(number, cell.place)) {
                    scope.used.0 = scope.used.0.max(cell.place.row);
                    scope.used.1 = scope.used.1.max(cell.place.column);
                }
                if stored != Stored::Nothing {
                    cells.insert(cell.place, stored);
                }
            }
        }
        values.insert(number, cells);
    }

    let prepared: Vec<Option<Prepared>> = formulas
        .iter()
        .map(|found| match found.spread {
            // It may mean several cells at once, and fill them.
            Spread::Over(_) => None,
            _ => prepared::prepared(&found.text, found.sheet, found.place, &scope),
        })
        .collect();
    let old = another_day(workbook, &formulas, &prepared, &is_volatile);
    let is_old = |found: &Found| {
        let cells = old.get(&found.sheet);
        cells.is_some_and(|cells| cells.contains(found.place))
    };
    let mut asked = Vec::new();
    for (found, formula) in formulas.iter().zip(prepared) {
        if found.has_result && !is_old(found) {
            continue;
        }
        if let Spread::Over(area) = found.spread {
            unknown.entry(found.sheet).or_default().add(area);
            continue;
        }
        if let Some(cells) = values.get_mut(&found.sheet) {
            cells.remove(&found.place);
        }
        asked.push(Asked {
            sheet: found.sheet,
            place: found.place,
            formula,
        });
    }
    if let Some(only) = only {
        asked = needed(asked, only);
    }
    let given = Given {
        values: &values,
        unknown,
        hidden,
        sheets: workbook.sheets.len(),
        language,
    };
    let found = calculated(&asked, given);
    let mut lost: HashMap<usize, Cells> = HashMap::new();
    for old in formulas.iter().filter(|found| is_old(found)) {
        let result = found
            .get(&old.sheet)
            .and_then(|cells| cells.get(&old.place));
        if result.is_none() {
            lost.entry(old.sheet).or_default().add(old.place.into());
        }
    }
    Ok(Results { found, lost })
}

/// The cells whose results are another day's: the formulas that say so, and all that need them.
fn another_day(
    workbook: &Workbook,
    formulas: &[Found],
    prepared: &[Option<Prepared>],
    is_volatile: &[bool],
) -> HashMap<usize, Cells> {
    let mut changed: HashMap<usize, Cells> = HashMap::new();
    let mut nodes = Vec::new();
    for ((found, formula), is_volatile) in formulas.iter().zip(prepared).zip(is_volatile) {
        let fills: Area = match found.spread {
            Spread::Over(area) => area,
            _ => found.place.into(),
        };
        if *is_volatile {
            changed.entry(found.sheet).or_default().add(fills);
            continue;
        }
        let areas = match formula {
            Some(formula) => {
                let areas = formula.areas.iter();
                areas
                    .map(|(sheet, area)| (Some(workbook.sheets[*sheet].name.clone()), *area))
                    .collect()
            }
            None => formula::needs(&found.text).areas,
        };
        nodes.push(Node {
            sheet: found.sheet,
            fills,
            // What isn't certain to need them keeps its result, which was right once.
            needs: Needs {
                areas,
                unsure: false,
            },
        });
    }
    if changed.is_empty() {
        return changed;
    }
    let names: Vec<_> = workbook.sheets.iter().map(|s| s.name.clone()).collect();
    let mut old = outdated(&names, &nodes, changed);
    for (found, _) in formulas.iter().zip(is_volatile).filter(|(_, is)| **is) {
        old.entry(found.sheet).or_default().add(found.place.into());
    }
    old
}

/// Of `asked`, those on the sheet `only` and those they need.
fn needed(asked: Vec<Asked>, only: usize) -> Vec<Asked> {
    let mut wanted: HashMap<usize, Cells> = HashMap::new();
    let mut rest = asked;
    let mut kept = Vec::new();
    loop {
        let (now, later): (Vec<Asked>, Vec<Asked>) = rest.into_iter().partition(|asked| {
            let cells = wanted.get(&asked.sheet);
            asked.sheet == only || cells.is_some_and(|cells| cells.contains(asked.place))
        });
        if now.is_empty() {
            return kept;
        }
        for (sheet, area) in now
            .iter()
            .filter_map(|asked| asked.formula.as_ref())
            .flat_map(|formula| &formula.areas)
            .filter(|(sheet, _)| *sheet != only)
        {
            wanted.entry(*sheet).or_default().add(*area);
        }
        kept.extend(now);
        rest = later;
    }
}

/// What the formulas can name, the last row and column in use left open.
fn scope_of<R: Read + Seek>(
    package: &mut Package<R>,
    workbook: &Workbook,
) -> Result<Scope, OfficeError> {
    let tree = Tree::parse(&workbook.xml)?;
    let list = tree.child(&tree.root, "definedNames");
    let names = list
        .iter()
        .flat_map(|list| tree.children(list, "definedName"))
        .filter_map(|name| {
            let sheet = tree.attribute(name, "localSheetId");
            Some(Name {
                name: tree.attribute(name, "name")?,
                sheet: sheet.map(|sheet| sheet.parse()).transpose().ok()?,
                formula: tree.text(name)?.into_owned(),
            })
        })
        .collect();
    let mut tables = Vec::new();
    for (number, sheet) in workbook.sheets.iter().enumerate() {
        let Some(part) = &sheet.part else {
            continue;
        };
        for relation in package.relations(part)? {
            if relation.kind != "table" {
                continue;
            }
            if let Some(xml) = package.part(&relation.target)? {
                tables.extend(table_of(&Tree::parse(&xml)?, number));
            }
        }
    }
    let now = jiff::Zoned::now();
    let of = |text: String| serial_of(&text, false).map_or(0.0, |(serial, _)| serial);
    Ok(Scope {
        sheets: workbook.sheets.iter().map(|s| s.name.clone()).collect(),
        names,
        tables,
        used: (1, 1),
        now: (
            of(now.strftime("%Y-%m-%d").to_string()),
            of(now.strftime("%H:%M:%S").to_string()),
        ),
    })
}

fn table_of(tree: &Tree, sheet: usize) -> Option<Table> {
    let root = &tree.root;
    let rows = |name: &str, usual: u32| match tree.attribute(root, name) {
        Some(count) => count.parse().ok(),
        None => Some(usual),
    };
    let columns = tree.child(root, "tableColumns")?;
    Some(Table {
        name: tree.attribute(root, "displayName")?,
        sheet,
        area: Area::parse(&tree.attribute(root, "ref")?)?,
        header_rows: rows("headerRowCount", 1)?,
        totals_rows: rows("totalsRowCount", 0)?,
        columns: tree
            .children(columns, "tableColumn")
            .map(|column| tree.attribute(column, "name"))
            .collect::<Option<_>>()?,
    })
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::excel::{
        functions::FUNCTIONS,
        model::Change,
        test_files::{
            calculated_view, formula, number, opened, part, saved, sheet_xml, text, view, workbook,
            workbook_with, SECOND, SHEET,
        },
    };

    const DATA: &str = "<row r=\"1\"><c r=\"A1\"><v>10</v></c><c r=\"B1\" t=\"str\"><v>apple</v></c>\
        <c r=\"C1\" t=\"b\"><v>1</v></c><c r=\"D1\" s=\"2\"><v>46380</v></c><c r=\"E1\"><v>1</v></c></row>\
        <row r=\"2\"><c r=\"A2\"><v>20</v></c><c r=\"B2\" t=\"str\"><v>banana</v></c>\
        <c r=\"D2\" s=\"2\"><v>59</v></c><c r=\"E2\"><v>2</v></c></row>\
        <row r=\"3\"><c r=\"A3\"><v>30</v></c><c r=\"B3\" t=\"str\"><v>cherry</v></c>\
        <c r=\"C3\" t=\"e\"><v>#N/A</v></c><c r=\"D3\" t=\"str\"><v>1,5</v></c><c r=\"E3\"><v>3</v></c></row>\
        <row r=\"4\"><c r=\"A4\"><v>40</v></c><c r=\"B4\" t=\"str\"><v>apple</v></c>\
        <c r=\"D4\" t=\"str\"><v>\u{1f600}a</v></c><c r=\"E4\"><v>4</v></c></row>\
        <row r=\"5\"><c r=\"A5\"><v>50</v></c><c r=\"B5\" t=\"str\"><v>date</v></c>\
        <c r=\"D5\" t=\"str\"><v>Straße</v></c><c r=\"E5\"><v>5</v></c></row>";

    fn escaped(text: &str) -> String {
        let text = text.replace('&', "&amp;").replace('<', "&lt;");
        text.replace('>', "&gt;")
    }

    /// `DATA`, and `formulas` without results in column T from row 11 on.
    fn rows(formulas: &[&str]) -> String {
        let row = |(at, formula): (usize, &&str)| {
            let (row, formula) = (at + 11, escaped(formula));
            format!("<row r=\"{row}\"><c r=\"T{row}\"><f>{formula}</f></c></row>")
        };
        let formulas = formulas.iter().enumerate().map(row);
        DATA.to_string() + &formulas.collect::<String>()
    }

    fn found(file: &[u8], language: Language) -> Results {
        let (mut package, workbook) = opened(file).unwrap();
        missing(&mut package, &workbook, &Changes::new(), None, language)
    }

    /// What each of `formulas` comes to in `file`, made of [`rows`].
    fn in_file(file: &[u8], count: usize, language: Language) -> Vec<Option<Stored>> {
        let found = found(file, language).found;
        let of = |row: usize| {
            let place = Place {
                row: row as u32 + 11,
                column: 20,
            };
            found.get(&0)?.get(&place).cloned()
        };
        (0..count).map(of).collect()
    }

    fn results(formulas: &[&str]) -> Vec<Option<Stored>> {
        let file = workbook(&rows(formulas));
        in_file(&file, formulas.len(), Language::German)
    }

    fn assert_all(expected: &[(&str, Stored)]) {
        let formulas: Vec<&str> = expected.iter().map(|(formula, _)| *formula).collect();
        for ((formula, expected), result) in expected.iter().zip(results(&formulas)) {
            let is_same = match (&result, expected) {
                (Some(Stored::Number(is)), Stored::Number(should)) => {
                    (is - should).abs() <= 1e-9 * should.abs().max(1.0)
                }
                (Some(is), should) => is == should,
                (None, _) => false,
            };
            assert!(is_same, "{formula}: {result:?} instead of {expected:?}");
        }
    }

    fn assert_none(formulas: &[&str]) {
        for (formula, result) in formulas.iter().zip(results(formulas)) {
            assert_eq!(result, None, "{formula}");
        }
    }

    fn n(number: f64) -> Stored {
        Stored::Number(number)
    }

    fn t(text: &str) -> Stored {
        Stored::Text(text.to_string())
    }

    fn e(error: &str) -> Stored {
        Stored::Error(error.to_string())
    }

    #[test]
    fn numbers_come_out_as_in_excel() {
        assert_all(&[
            ("1+2*3", n(7.0)),
            ("-2^2", n(4.0)),
            ("2^3^2", n(64.0)),
            ("50%*A1", n(5.0)),
            ("(A1+A2)/A3", n(1.0)),
            ("A1/0", e("#DIV/0!")),
            ("C3+1", e("#N/A")),
            ("B1+1", e("#VALUE!")),
            ("SUM(A1:A5)", n(150.0)),
            ("SUM(A1:A5,E1,2)", n(153.0)),
            ("SUM(A:A)", n(150.0)),
            ("SUM(1:1)", n(46391.0)),
            ("SUM($A$1:B$5)", n(150.0)),
            ("AVERAGE(A1:A5)", n(30.0)),
            ("MIN(A1:A5)", n(10.0)),
            ("MAX(A1:A5)", n(50.0)),
            ("MEDIAN(A1:A4)", n(25.0)),
            ("COUNT(A1:D5)", n(7.0)),
            ("COUNTA(B1:C5)", n(7.0)),
            ("COUNTBLANK(C1:C5)", n(3.0)),
            ("PRODUCT(E1:E5)", n(120.0)),
            ("SUMSQ(E1:E3)", n(14.0)),
            ("LARGE(A1:A5,2)", n(40.0)),
            ("SMALL(A1:A5,2)", n(20.0)),
            ("RANK(A2,A1:A5)", n(4.0)),
            ("STDEV(E1:E5)", n(2.5_f64.sqrt())),
            ("STDEV.P(E1:E5)", n(2_f64.sqrt())),
            ("VAR(E1:E5)", n(2.5)),
            ("QUARTILE(A1:A5,1)", n(20.0)),
            ("ROUND(2.5,0)", n(3.0)),
            ("ROUND(-2.5,0)", n(-3.0)),
            ("ROUND(1234.5,-2)", n(1200.0)),
            ("ROUNDUP(2.1,0)", n(3.0)),
            ("ROUNDDOWN(-2.9,0)", n(-2.0)),
            ("INT(-2.5)", n(-3.0)),
            ("TRUNC(-2.5)", n(-2.0)),
            ("MOD(-3,2)", n(1.0)),
            ("ABS(-4)", n(4.0)),
            ("SQRT(16)", n(4.0)),
            ("SQRT(-1)", e("#NUM!")),
            ("POWER(2,10)", n(1024.0)),
            ("PMT(0.01,12,-1000)", n(88.848_788_678_341_7)),
            ("SUBTOTAL(9,A1:A5)", n(150.0)),
        ]);
    }

    #[test]
    fn conditions_and_lookups_come_out_as_in_excel() {
        assert_all(&[
            ("IF(A1>5,\"yes\",\"no\")", t("yes")),
            ("IF(A1>50,1)", Stored::Bool(false)),
            ("AND(A1>5,A2>50)", Stored::Bool(false)),
            ("OR(A1>5,A2>50)", Stored::Bool(true)),
            ("NOT(C1)", Stored::Bool(false)),
            ("IFERROR(A1/0,\"none\")", t("none")),
            ("IFERROR(C3,7)", n(7.0)),
            ("ISNUMBER(B1)", Stored::Bool(false)),
            ("ISBLANK(C2)", Stored::Bool(true)),
            ("SUMIF(B1:B5,\"apple\",A1:A5)", n(50.0)),
            ("SUMIF(A1:A5,\">20\")", n(120.0)),
            ("SUMIFS(A1:A5,B1:B5,\"apple\",E1:E5,\">1\")", n(40.0)),
            ("COUNTIF(B1:B5,\"a*\")", n(2.0)),
            ("COUNTIF(A1:A5,\"<>10\")", n(4.0)),
            ("COUNTIFS(B1:B5,\"apple\",A1:A5,\">=40\")", n(1.0)),
            ("AVERAGEIF(B1:B5,\"apple\",A1:A5)", n(25.0)),
            ("MAXIFS(A1:A5,B1:B5,\"apple\")", n(40.0)),
            ("SUMPRODUCT(A1:A5,E1:E5)", n(550.0)),
            ("SUMPRODUCT((B1:B5=\"apple\")*A1:A5)", n(50.0)),
            ("VLOOKUP(20,A1:B5,2,FALSE)", t("banana")),
            ("VLOOKUP(25,A1:B5,2)", t("banana")),
            ("VLOOKUP(5,A1:B5,2,FALSE)", e("#N/A")),
            ("INDEX(A1:B5,3,2)", t("cherry")),
            ("INDEX(A1:A5,MATCH(\"cherry\",B1:B5,0))", n(30.0)),
            ("_xlfn.XLOOKUP(\"date\",B1:B5,A1:A5)", n(50.0)),
            ("CHOOSE(2,\"a\",\"b\")", t("b")),
            ("MATCH(4,{1,4,9},0)", n(2.0)),
            ("ROWS(A1:A5)", n(5.0)),
        ]);
    }

    #[test]
    fn texts_and_days_come_out_as_in_excel() {
        assert_all(&[
            ("B1&\" \"&B2", t("apple banana")),
            ("A1&\" €\"", t("10 €")),
            ("CONCATENATE(B1,A1)", t("apple10")),
            (
                "_xlfn.TEXTJOIN(\", \",TRUE,B1:B3)",
                t("apple, banana, cherry"),
            ),
            ("LEN(B2)", n(6.0)),
            ("LEFT(B2,3)", t("ban")),
            ("RIGHT(B2)", t("a")),
            ("MID(B2,2,3)", t("ana")),
            ("FIND(\"n\",B2)", n(3.0)),
            ("SUBSTITUTE(B2,\"a\",\"o\")", t("bonono")),
            ("UPPER(B1)", t("APPLE")),
            ("PROPER(\"red apple\")", t("Red Apple")),
            ("TRIM(\"  a   b \")", t("a b")),
            ("TEXT(7,\"000\")", t("007")),
            ("TEXT(0.25,\"0%\")", t("25%")),
            ("REPT(\"ab\",3)", t("ababab")),
            ("EXACT(B1,\"Apple\")", Stored::Bool(false)),
            ("B1=\"APPLE\"", Stored::Bool(true)),
            ("DATE(2026,12,24)", n(46380.0)),
            ("DATE(2026,14,1)", n(46419.0)),
            ("YEAR(D1)", n(2026.0)),
            ("MONTH(D1)", n(12.0)),
            ("DAY(D1)", n(24.0)),
            ("WEEKDAY(D1,2)", n(4.0)),
            ("ISOWEEKNUM(D1)", n(52.0)),
            ("EDATE(D1,2)", n(46442.0)),
            ("EOMONTH(D1,0)", n(46387.0)),
            ("DAYS(D1,46370)", n(10.0)),
            ("NETWORKDAYS(D1,46387)", n(6.0)),
            ("HOUR(0.75)", n(18.0)),
        ]);
    }

    #[test]
    fn the_other_functions_come_out_as_in_excel() {
        use std::f64::consts::{E, FRAC_PI_2, FRAC_PI_4, PI};
        let growth = 1.01_f64.powi(12);
        assert_all(&[
            ("PI()", n(PI)),
            ("SIN(PI()/2)+COS(0)+TAN(0)", n(2.0)),
            ("ASIN(1)", n(FRAC_PI_2)),
            ("ACOS(0)", n(FRAC_PI_2)),
            ("ATAN(1)", n(FRAC_PI_4)),
            ("ATAN2(1,2)", n(2_f64.atan())),
            ("DEGREES(PI())", n(180.0)),
            ("RADIANS(180)", n(PI)),
            ("EXP(1)", n(E)),
            ("LN(EXP(2))", n(2.0)),
            ("LOG(8,2)", n(3.0)),
            ("LOG10(1000)", n(3.0)),
            ("SIGN(-3)", n(-1.0)),
            ("CEILING(2.5,1)", n(3.0)),
            ("FLOOR(2.5,1)", n(2.0)),
            ("EVEN(1.5)", n(2.0)),
            ("ODD(1.5)", n(3.0)),
            ("MROUND(10,3)", n(9.0)),
            ("QUOTIENT(7,2)", n(3.0)),
            ("GEOMEAN(2,8)", n(4.0)),
            ("HARMEAN(2,6)", n(3.0)),
            ("MODE(1,2,2)", n(2.0)),
            ("MODE.SNGL(1,2,2)", n(2.0)),
            ("PERCENTILE(A1:A5,0.25)", n(20.0)),
            ("PERCENTILE.INC(A1:A5,0.25)", n(20.0)),
            ("QUARTILE.INC(A1:A5,3)", n(40.0)),
            ("RANK.EQ(A2,A1:A5,1)", n(2.0)),
            ("STDEV.S(E1:E5)", n(2.5_f64.sqrt())),
            ("STDEVP(E1:E5)", n(2_f64.sqrt())),
            ("FV(0.01,12,-100)", n((growth - 1.0) * 10_000.0)),
            ("PV(0.01,12,-100)", n((1.0 - 1.0 / growth) * 10_000.0)),
            ("IPMT(0.01,1,12,-1000)", n(10.0)),
            ("PPMT(0.01,1,12,-1000)", n(78.848_788_678_341_7)),
            (
                "NPER(0.01,-100,1000)",
                n((1.0_f64 / 0.9).ln() / 1.01_f64.ln()),
            ),
            ("ROUND(RATE(12,-88.8487886783417,1000),6)", n(0.01)),
            ("ROUND(IRR({-100,110}),6)", n(0.1)),
            ("NPV(0.1,110,121)", n(200.0)),
            ("SLN(1000,100,9)", n(100.0)),
            ("TIME(6,0,0)", n(0.25)),
            ("MINUTE(0.26)", n(14.0)),
            ("SECOND(0.26)", n(24.0)),
            ("DATEDIF(D1,46442,\"m\")", n(2.0)),
            ("DAYS360(D1,46442)", n(60.0)),
            ("WEEKNUM(D1)", n(52.0)),
            ("WORKDAY(D1,3)", n(46385.0)),
            ("ROW(A3)", n(3.0)),
            ("COLUMN(C1)", n(3.0)),
            ("COLUMNS(A1:C1)", n(3.0)),
            ("HLOOKUP(10,A1:B5,2,FALSE)", n(20.0)),
            ("LOOKUP(25,A1:A5,B1:B5)", t("banana")),
            ("AVERAGEIFS(A1:A5,B1:B5,\"apple\")", n(25.0)),
            ("_xlfn.MINIFS(A1:A5,B1:B5,\"apple\")", n(10.0)),
            ("_xlfn.IFS(A1>50,1,A1>5,2)", n(2.0)),
            ("_xlfn.SWITCH(E2,1,\"a\",2,\"b\",\"c\")", t("b")),
            ("IFNA(C3,1)", n(1.0)),
            ("NA()", e("#N/A")),
            ("AND(TRUE(),NOT(FALSE()))", Stored::Bool(true)),
            ("ISERR(C3)", Stored::Bool(false)),
            ("ISERROR(C3)", Stored::Bool(true)),
            ("ISNA(C3)", Stored::Bool(true)),
            ("ISEVEN(A1)", Stored::Bool(true)),
            ("ISODD(A1)", Stored::Bool(false)),
            ("ISLOGICAL(C1)", Stored::Bool(true)),
            ("ISTEXT(B1)", Stored::Bool(true)),
            ("ISNONTEXT(B1)", Stored::Bool(false)),
            ("_xlfn.CONCAT(B1:B2)", t("applebanana")),
            ("LOWER(\"ABC\")", t("abc")),
            ("REPLACE(B1,1,1,\"A\")", t("Apple")),
            ("SEARCH(\"N\",B2)", n(3.0)),
        ]);
    }

    #[test]
    fn every_calculated_function_is_tried_here() {
        let tests = include_str!("results.rs");
        for function in &FUNCTIONS {
            let call = format!("{}(", function.name);
            let is_whole = |at: usize| {
                let before = tests[..at].chars().next_back();
                !before.is_some_and(|c| c.is_ascii_alphanumeric())
            };
            let is_tried = tests.match_indices(&call).any(|(at, _)| is_whole(at));
            assert!(is_tried, "{} has no test", function.name);
        }
    }

    /// Each kind the library answers otherwise than Excel, or can't be trusted with.
    #[test]
    fn what_isnt_certain_keeps_waiting_for_excel() {
        assert_none(&[
            // Not on the list.
            "LAMBDA(x,x)(1)",
            "OFFSET(A1,1,0)",
            "INDIRECT(\"A1\")",
            "RAND()",
            "SEQUENCE(3)",
            "FACT(5)",
            "WHATEVER(1)",
            // Several cells where one belongs.
            "A1:A5",
            "A1:A5*2",
            "IF(A1:A5>5,1,2)",
            "SUM(A1:A5*2)",
            "COUNTIF(A1:A5,A1:A2)",
            // Areas that aren't alike.
            "SUMIF(B1:B5,\"apple\",A1:A2)",
            "SUMPRODUCT(A1:A5,E1:E2)",
            // References of another kind.
            "SUM(Kosten:Versteckt!A1)",
            "SUM(A1:B2 B1:B3)",
            "[1]Sheet!A1",
            "Nowhere!A1",
            "unknown_name",
            "#REF!+1",
            "A1#",
            "@A1:A5",
            // Days before March 1900.
            "DAY(D2)",
            "YEAR(C2)",
            "DATE(1900,1,31)",
            // Written as another country, or for more than 15 digits.
            "1/3&\"\"",
            "0.5&\" m\"",
            "C1&\"\"",
            "TEXT(D1,\"DD.MM.YYYY\")",
            "TEXT(1234.5,\"0.00\")",
            "TEXT(B1,\"0\")",
            // Counted or changed letter by letter.
            "LEN(D4)",
            "LEFT(D4,1)",
            "UPPER(D5)",
            "UPPER(\"ß\")",
        ]);
    }

    #[test]
    fn a_text_is_read_as_a_number_the_way_the_language_writes_it() {
        let file = workbook(&rows(&["D3+1"]));
        assert_eq!(in_file(&file, 1, Language::German), [Some(n(2.5))]);
        let english = in_file(&file, 1, Language::English);
        assert_ne!(english, [Some(n(2.5))]);
    }

    #[test]
    fn formulas_that_need_each_other_are_worked_out_in_order() {
        // T11 needs T12, which needs T13; T14 and T15 go round, T16 needs one of them.
        let formulas = [
            "T12+1",
            "T13*2",
            "A1",
            "T15",
            "T14",
            "T14+1",
            "SUM(T11:T13)",
        ];
        let expected = [
            Some(21.0),
            Some(20.0),
            Some(10.0),
            None,
            None,
            None,
            Some(51.0),
        ];
        assert_eq!(results(&formulas), expected.map(|number| number.map(n)));
        assert_none(&["T11", "T11+T12", "OFFSET(A1,0,0)", "SUM(T11:T13)+T13"]);
    }

    #[test]
    fn names_tables_and_other_sheets_are_followed() {
        let formulas = [
            "SUM(Prices)",
            "Rate*2",
            "SUM(Fruit[Amount])",
            "SUM(Fruit[[#Data],[Amount]])",
            "COUNTA(Fruit[#All])",
            "'Zweites & Blatt'!B2+1",
            "Moving",
            "Fruit[[#This Row],[Amount]]",
        ];
        let (_, book) = opened(&workbook("")).unwrap();
        let names = "<definedNames><definedName name=\"Prices\">Kosten!$A$1:$A$5</definedName>\
            <definedName name=\"Rate\">0.5</definedName><definedName name=\"Moving\">Kosten!A1\
            </definedName></definedNames><calcPr";
        let book = book.xml.replace("<calcPr", names);
        let sheet = "<row r=\"1\"><c r=\"A1\" t=\"str\"><v>Name</v></c><c r=\"B1\" t=\"str\">\
            <v>Amount</v></c></row><row r=\"2\"><c r=\"A2\" t=\"str\"><v>Pear</v></c><c r=\"B2\">\
            <v>4</v></c></row><row r=\"3\"><c r=\"A3\" t=\"str\"><v>Plum</v></c><c r=\"B3\"><v>6</v>\
            </c></row><row r=\"4\"><c r=\"B4\"><v>10</v></c></row>";
        let relations = "<Relationships><Relationship Id=\"rId1\" Type=\"http://schemas.\
            openxmlformats.org/officeDocument/2006/relationships/table\" \
            Target=\"../tables/table1.xml\"/></Relationships>";
        let table =
            "<table displayName=\"Fruit\" ref=\"A1:B4\" totalsRowCount=\"1\"><tableColumns>\
            <tableColumn name=\"Name\"/><tableColumn name=\"Amount\"/></tableColumns></table>";
        let file = workbook_with(&[
            ("xl/workbook.xml", &book),
            (SHEET, &sheet_xml("", &rows(&formulas), "")),
            (SECOND, &sheet_xml("", sheet, "")),
            ("xl/worksheets/_rels/sheet4.xml.rels", relations),
            ("xl/tables/table1.xml", table),
        ]);
        let expected = [150.0, 1.0, 10.0, 10.0, 7.0, 5.0].map(|number| Some(n(number)));
        let results = in_file(&file, formulas.len(), Language::German);
        assert_eq!(results[..6], expected);
        assert_eq!(
            results[6..],
            [None, None],
            "one moves, one is outside its table"
        );
    }

    #[test]
    fn hidden_rows_leave_a_subtotal_to_excel() {
        let formulas = ["SUBTOTAL(9,A1:A5)", "SUBTOTAL(9,A3:A5)", "SUM(A1:A5)"];
        let rows = rows(&formulas).replace("<row r=\"2\">", "<row r=\"2\" hidden=\"1\">");
        let results = in_file(&workbook(&rows), 3, Language::German);
        assert_eq!(results, [None, Some(n(120.0)), Some(n(150.0))]);
    }

    #[test]
    fn results_that_are_there_stay_and_those_of_another_day_go() {
        let more = "<row r=\"11\"><c r=\"T11\"><f>1+1</f><v>99</v></c><c r=\"U11\"><f>T11+1</f></c></row>\
            <row r=\"12\"><c r=\"T12\"><f>TODAY()</f><v>1</v></c><c r=\"U12\"><f>T12+1</f><v>2</v></c>\
            <c r=\"V12\"><f>RAND()+TODAY()</f><v>3</v></c><c r=\"W12\"><f>V12</f><v>3</v></c>\
            <c r=\"X12\"><f>NOW()-TODAY()&lt;1</f><v>0</v></c></row>";
        let file = workbook(&(DATA.to_string() + more));
        let results = found(&file, Language::German);
        let at = |name: &str| results.found[&0].get(&Place::parse(name).unwrap()).cloned();
        assert_eq!(at("T11"), None, "Excel's own");
        assert_eq!(at("U11"), Some(n(100.0)));
        let Some(Stored::Number(today)) = at("T12") else {
            panic!("no day");
        };
        assert!(today > 46_000.0 && today.fract() == 0.0);
        assert_eq!(at("U12"), Some(n(today + 1.0)));
        assert_eq!(at("X12"), Some(Stored::Bool(true)));
        let lost = &results.lost[&0];
        assert!(["V12", "W12"]
            .iter()
            .all(|name| lost.contains(Place::parse(name).unwrap())));
        assert!(!lost.contains(Place::parse("T12").unwrap()));

        let view = calculated_view(&file, 0, Language::German);
        let outdated = view.cells.iter().filter(|cell| cell.outdated);
        assert_eq!(
            outdated.map(|cell| cell.cell.as_str()).collect::<Vec<_>>(),
            ["V12", "W12"]
        );
    }

    #[test]
    fn array_formulas_and_another_calendar_wait_for_excel() {
        let array = "<row r=\"11\"><c r=\"T11\"><f t=\"array\" ref=\"T11:T12\">A1:A2*2</f></c>\
            <c r=\"U11\"><f>T12+1</f></c><c r=\"V11\"><f>A1</f></c></row>";
        let results = found(&workbook(&(DATA.to_string() + array)), Language::German);
        let places: Vec<String> = results.found[&0].keys().map(Place::to_string).collect();
        assert_eq!(places, ["V11"]);

        let (_, book) = opened(&workbook("")).unwrap();
        let book = book
            .xml
            .replace("<workbookPr/>", "<workbookPr date1904=\"1\"/>");
        let sheet = sheet_xml("", &rows(&["1+1"]), "");
        let file = workbook_with(&[("xl/workbook.xml", &book), (SHEET, &sheet)]);
        assert_eq!(in_file(&file, 1, Language::German), [None]);
    }

    /// The library can't be stopped, so each has to end by itself; unlimited, most take minutes or
    /// all of the memory.
    #[test]
    fn hostile_formulas_end_soon() {
        let doubled: Vec<String> = (0..60)
            .map(|at| match at {
                0 => "B1&B1".to_string(),
                _ => format!("T{0}&T{0}", at + 10),
            })
            .collect();
        let joined: Vec<String> = (0..60)
            .map(|at| {
                format!(
                    "_xlfn.CONCAT(B1,T{0},T{0})",
                    (at + 10).max(11) - usize::from(at == 0)
                )
            })
            .collect();
        let many = vec!["SUMPRODUCT((A1:Z100000=1)*(A1:Z100000=2))".to_string(); 50];
        let waiting: Vec<String> = (0..4_000)
            .map(|at| format!("SUM(T{}:T5000)", at + 12))
            .collect();
        let deep = "(".repeat(3_000) + "1" + &")".repeat(3_000);
        let one = [
            "FACT(1E300)",
            "EDATE(1,1E300)",
            "EDATE(D1,1E300)",
            "REPT(\"a\",1E9)",
            "REPT(B1,1E9)&REPT(B1,1E9)",
            "SUBSTITUTE(REPT(\"a\",32000),\"a\",REPT(\"b\",32000))",
            "COUNTBLANK(A:XFD)",
            "SUMPRODUCT(A1:XFD1048576)",
            "DATE(1E300,1,1)",
            "NETWORKDAYS(1,2958465)",
            "ROUND(1,1E300)",
            "TEXT(1E300,\"0\")",
            &deep,
        ];
        let one: Vec<String> = one.map(str::to_string).to_vec();
        for formulas in [doubled, joined, many, waiting, one] {
            let formulas: Vec<&str> = formulas.iter().map(String::as_str).collect();
            let file = workbook(&rows(&formulas));
            let start = Instant::now();
            in_file(&file, formulas.len(), Language::German);
            let took = start.elapsed();
            assert!(took < Duration::from_secs(5), "{}: {took:?}", formulas[0]);
        }
    }

    #[test]
    fn a_text_never_gets_longer_than_a_cell_takes() {
        let doubled: Vec<String> = (0..20)
            .map(|at| match at {
                0 => "B1&B1".to_string(),
                _ => format!("T{0}&T{0}", at + 10),
            })
            .collect();
        let formulas: Vec<&str> = doubled.iter().map(String::as_str).collect();
        let results = results(&formulas);
        assert_eq!(results[1], Some(t(&"apple".repeat(4))));
        assert!(results[3].is_some());
        assert_eq!(results[19], None);
    }

    #[test]
    fn a_save_writes_the_results_into_the_file() {
        let file = workbook(DATA);
        let after = saved(
            &file,
            vec![
                formula("F1", "SUM(A1:A5)"),
                formula("F2", "B1&\" <&> \"&B2"),
                formula("F3", "A1>5"),
                formula("F4", "A1/0"),
                formula("F5", "OFFSET(A1,0,0)"),
                Change {
                    sheet: 3,
                    ..formula("A1", "Kosten!F1*2")
                },
            ],
        );
        let after = after.unwrap();
        let sheet = String::from_utf8(part(&after, SHEET)).unwrap();
        for expected in [
            "<c r=\"F1\"><f>SUM(A1:A5)</f><v>150</v></c>",
            "<c r=\"F2\" t=\"str\"><f>B1&amp;\" &lt;&amp;&gt; \"&amp;B2</f><v>apple &lt;&amp;&gt; banana</v></c>",
            "<c r=\"F3\" t=\"b\"><f>A1&gt;5</f><v>1</v></c>",
            "<c r=\"F4\" t=\"e\"><f>A1/0</f><v>#DIV/0!</v></c>",
            "<c r=\"F5\"><f>OFFSET(A1,0,0)</f></c>",
        ] {
            assert!(sheet.contains(expected), "{expected}\n{sheet}");
        }
        assert_eq!(
            view(&after, 3, Language::German).cells[0].shown.as_deref(),
            Some("300")
        );

        // What needs the change follows it, on a sheet nobody touched as well.
        let after = saved(&after, vec![number("A1", 110.0)]).unwrap();
        assert_eq!(
            view(&after, 3, Language::German).cells[0].shown.as_deref(),
            Some("500")
        );
        let book = String::from_utf8(part(&after, "xl/workbook.xml")).unwrap();
        assert!(
            book.contains("fullCalcOnLoad=\"1\""),
            "Excel still has the last word"
        );
        let after = saved(&after, vec![text("A1", "x")]).unwrap();
        assert_eq!(
            view(&after, 3, Language::German).cells[0].shown.as_deref(),
            Some("280")
        );
    }

    #[test]
    fn changed_looks_alone_write_no_results() {
        let file = workbook(&rows(&["1+1"]));
        let bold = Change {
            value: None,
            bold: Some(true),
            ..number("A1", 0.0)
        };
        let after = saved(&file, vec![bold]).unwrap();
        let sheet = String::from_utf8(part(&after, SHEET)).unwrap();
        assert!(sheet.contains("<f>1+1</f></c>"), "{sheet}");
    }

    #[test]
    fn a_sheet_gets_what_it_needs_from_others_alone() {
        let second = "<row r=\"1\"><c r=\"A1\"><f>1+1</f></c><c r=\"B1\"><f>5+5</f></c></row>";
        let file = workbook_with(&[
            (
                SHEET,
                &sheet_xml("", &rows(&["'Zweites & Blatt'!A1+1"]), ""),
            ),
            (SECOND, &sheet_xml("", second, "")),
        ]);
        let (mut package, workbook) = opened(&file).unwrap();
        let none = Changes::new();
        let found = missing(&mut package, &workbook, &none, Some(0), Language::German).found;
        assert_eq!(found[&0].len(), 1);
        assert_eq!(found[&3].len(), 1, "not the cell nothing needs");
    }
}
