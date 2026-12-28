//! Workbooks made in memory, as a German Excel would write them.

use std::io::{Cursor, Read};

use zip::ZipArchive;

use super::{
    model::{Change, Edits, SheetView, Value},
    patch,
    results::{self, Results},
    shown::Language,
    workbook::Workbook,
    NAMESPACE,
};
use crate::office::{
    package::{Changes, Package},
    OfficeError,
};
pub use crate::word::test_files::zip_of;

pub const SHEET: &str = "xl/worksheets/sheet1.xml";
pub const SECOND: &str = "xl/worksheets/sheet4.xml";

const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// Looks: 0 plain, 1 a header, 2 a date, 3 euros, 4 text, 5 percent.
pub fn styles() -> String {
    format!(
        "<styleSheet xmlns=\"{NAMESPACE}\"><numFmts count=\"1\"><numFmt numFmtId=\"164\" \
         formatCode=\"#,##0.00\\ &quot;€&quot;\"/></numFmts><fonts count=\"2\"><font><sz val=\"11\"/>\
         <color theme=\"1\"/><name val=\"Calibri\"/></font><font><b/><sz val=\"11\"/>\
         <color rgb=\"FFFF0000\"/><name val=\"Calibri\"/></font></fonts><fills count=\"3\"><fill>\
         <patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill>\
         <fill><patternFill patternType=\"solid\"><fgColor theme=\"4\" tint=\"0.5\"/>\
         </patternFill></fill></fills><borders count=\"1\"><border/></borders>\
         <cellStyleXfs count=\"1\"><xf/></cellStyleXfs><cellXfs count=\"6\">\
         <xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/>\
         <xf numFmtId=\"0\" fontId=\"1\" fillId=\"2\" borderId=\"0\" xfId=\"0\" applyAlignment=\"1\">\
         <alignment horizontal=\"center\"/></xf>\
         <xf numFmtId=\"14\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/>\
         <xf numFmtId=\"164\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/>\
         <xf numFmtId=\"49\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/>\
         <xf numFmtId=\"9\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/>\
         </cellXfs></styleSheet>"
    )
}

pub fn theme() -> String {
    let color =
        |name: &str, value: &str| format!("<a:{name}><a:srgbClr val=\"{value}\"/></a:{name}>");
    format!(
        "<a:theme><a:themeElements><a:clrScheme><a:dk1><a:sysClr val=\"windowText\" \
         lastClr=\"000000\"/></a:dk1>{}{}{}{}</a:clrScheme></a:themeElements></a:theme>",
        color("lt1", "FFFFFF"),
        color("dk2", "44546A"),
        color("lt2", "E7E6E6"),
        color("accent1", "4472C4"),
    )
}

/// A sheet with `rows`, and what stands before and after them.
pub fn sheet_xml(before: &str, rows: &str, after: &str) -> String {
    format!(
        "<?xml version=\"1.0\"?>\r\n<worksheet xmlns=\"{NAMESPACE}\">{before}\
         <sheetData>{rows}</sheetData>{after}</worksheet>"
    )
}

/// `Kosten` with `rows`, a hidden sheet, a chart on a sheet of its own, and an empty one.
pub fn workbook(rows: &str) -> Vec<u8> {
    workbook_with(&[(SHEET, &sheet_xml("", rows, ""))])
}

/// [`workbook`] with `more`, which replaces a part of the same name.
pub fn workbook_with(more: &[(&str, &str)]) -> Vec<u8> {
    let relation = |id: usize, kind: &str, target: &str| {
        format!("<Relationship Id=\"rId{id}\" Type=\"{OFFICE}/{kind}\" Target=\"{target}\"/>")
    };
    let relations = |inner: String| format!("<Relationships>{inner}</Relationships>");
    let mut parts: Vec<(&str, String)> = vec![
        (
            "[Content_Types].xml",
            "<Types><Override PartName=\"/xl/styles.xml\" ContentType=\"a\"/>\
             <Override PartName=\"/xl/calcChain.xml\" ContentType=\"b\"/></Types>"
                .to_string(),
        ),
        (
            "_rels/.rels",
            relations(relation(1, "officeDocument", "xl/workbook.xml")),
        ),
        (
            "xl/workbook.xml",
            format!(
                "<workbook xmlns=\"{NAMESPACE}\" xmlns:r=\"{OFFICE}\"><workbookPr/><sheets>\
                 <sheet name=\"Kosten\" sheetId=\"1\" r:id=\"rId1\"/>\
                 <sheet name=\"Versteckt\" sheetId=\"2\" state=\"hidden\" r:id=\"rId2\"/>\
                 <sheet name=\"Diagramm\" sheetId=\"3\" r:id=\"rId3\"/>\
                 <sheet name=\"Zweites &amp; Blatt\" sheetId=\"9\" r:id=\"rId4\"/></sheets>\
                 <calcPr calcId=\"191029\"/></workbook>"
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels",
            relations(
                relation(1, "worksheet", "worksheets/sheet1.xml")
                    + &relation(2, "worksheet", "/xl/worksheets/sheet2.xml")
                    + &relation(3, "chartsheet", "chartsheets/sheet1.xml")
                    + &relation(4, "worksheet", "worksheets/sheet4.xml")
                    + &relation(5, "styles", "styles.xml")
                    + &relation(6, "sharedStrings", "sharedStrings.xml")
                    + &relation(7, "theme", "theme/theme1.xml")
                    + &relation(8, "calcChain", "calcChain.xml"),
            ),
        ),
        (SHEET, sheet_xml("", "", "")),
        ("xl/worksheets/sheet2.xml", sheet_xml("", "", "")),
        (SECOND, sheet_xml("", "", "")),
        ("xl/styles.xml", styles()),
        (
            "xl/sharedStrings.xml",
            "<sst><si><t>Größe</t></si></sst>".to_string(),
        ),
        ("xl/theme/theme1.xml", theme()),
        ("xl/calcChain.xml", "<calcChain/>".to_string()),
        ("xl/media/image1.png", "no picture".to_string()),
    ];
    for (name, xml) in more {
        match parts.iter_mut().find(|(part, _)| part == name) {
            Some((_, part)) => *part = xml.to_string(),
            None => parts.push((name, xml.to_string())),
        }
    }
    let parts: Vec<(&str, &[u8])> = parts
        .iter()
        .map(|(name, xml)| (*name, xml.as_bytes()))
        .collect();
    zip_of(&parts)
}

pub type Opened = (Package<Cursor<Vec<u8>>>, Workbook);

pub fn opened(file: &[u8]) -> Result<Opened, OfficeError> {
    let mut package = Package::open(Cursor::new(file.to_vec()))?;
    let workbook = Workbook::read(&mut package)?;
    Ok((package, workbook))
}

pub fn view(file: &[u8], sheet: usize, language: Language) -> SheetView {
    let (mut package, workbook) = opened(file).unwrap();
    let no_changes = Changes::new();
    let none = Results::default();
    let view = workbook.view(&mut package, (sheet, language), &no_changes, &none);
    view.unwrap().unwrap()
}

/// A sheet as [`view`] has it, or why not.
pub fn seen(
    workbook: &Workbook,
    package: &mut Package<Cursor<Vec<u8>>>,
    sheet: usize,
) -> Result<Option<SheetView>, OfficeError> {
    let none = Results::default();
    workbook.view(package, (sheet, Language::German), &Changes::new(), &none)
}

/// [`view`] with the results that are missing in the file.
pub fn calculated_view(file: &[u8], sheet: usize, language: Language) -> SheetView {
    let (mut package, workbook) = opened(file).unwrap();
    let none = Changes::new();
    let found = results::missing(&mut package, &workbook, &none, Some(sheet), language);
    let view = workbook.view(&mut package, (sheet, language), &none, &found);
    view.unwrap().unwrap()
}

/// `file` with `changes`, which it was checked to say.
pub fn written(file: &[u8], changes: impl Into<Edits>) -> Result<Vec<u8>, OfficeError> {
    let (mut package, mut workbook) = opened(file)?;
    let patch = patch::patch(&mut package, &mut workbook, changes)?;
    checked(package, &patch)
}

/// [`written`] with the results the changes lead to, as a save does it.
pub fn saved(file: &[u8], changes: impl Into<Edits>) -> Result<Vec<u8>, OfficeError> {
    let (mut package, mut workbook) = opened(file)?;
    let whole = (None, Language::German);
    let (patch, _) = results::patched(&mut package, &mut workbook, changes, whole)?;
    checked(package, &patch)
}

fn checked(
    mut package: Package<Cursor<Vec<u8>>>,
    patch: &patch::Patch,
) -> Result<Vec<u8>, OfficeError> {
    let mut target = Cursor::new(Vec::new());
    package.write(&patch.changes, &mut target).unwrap();
    let written = target.into_inner();
    assert!(patch::says(&mut opened(&written)?.0, patch)?);
    Ok(written)
}

/// The part `name` of `file`; empty when it has none.
pub fn part(file: &[u8], name: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut archive = ZipArchive::new(Cursor::new(file)).unwrap();
    if let Ok(mut entry) = archive.by_name(name) {
        entry.read_to_end(&mut bytes).unwrap();
    }
    bytes
}

fn change(cell: &str, value: Value) -> Change {
    Change {
        sheet: 0,
        cell: cell.to_string(),
        value: Some(value),
        ..Change::default()
    }
}

pub fn number(cell: &str, number: f64) -> Change {
    let percent = false;
    change(cell, Value::Number { number, percent })
}

pub fn text(cell: &str, text: &str) -> Change {
    let text = text.to_string();
    change(cell, Value::Text { text })
}

pub fn date(cell: &str, date: &str) -> Change {
    let date = date.to_string();
    change(cell, Value::Date { date })
}

pub fn formula(cell: &str, formula: &str) -> Change {
    let formula = formula.to_string();
    change(cell, Value::Formula { formula })
}

pub fn cleared(cell: &str) -> Change {
    change(cell, Value::Empty)
}
