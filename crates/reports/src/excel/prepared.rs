//! A formula made ready to be calculated: names and tables replaced by the cells they stand for,
//! and refused wherever the library would answer something else than Excel.

use super::{
    address::{Area, Place, MAX_COLUMN, MAX_ROW},
    formula::{Formula, Kind},
    functions::{Argument, Function},
};

/// Functions whose result is one of the cells they read.
const LOOKUPS: [&str; 5] = ["HLOOKUP", "INDEX", "LOOKUP", "VLOOKUP", "XLOOKUP"];
/// Functions that count a text's characters: an emoji is two in Excel and one in the library.
const COUNTING: [&str; 7] = ["FIND", "LEFT", "LEN", "MID", "REPLACE", "RIGHT", "SEARCH"];
const MAKING: [&str; 11] = [
    "CONCAT",
    "CONCATENATE",
    "LEFT",
    "MID",
    "REPLACE",
    "REPT",
    "RIGHT",
    "SUBSTITUTE",
    "TEXTJOIN",
    "TRIM",
    "EXACT",
];
/// Functions that take in an error: one the library alone makes would go by unseen.
const HIDING: [&str; 7] = [
    "COUNT", "COUNTA", "IFERROR", "IFNA", "ISERR", "ISERROR", "ISNA",
];
/// About how many cells a sum reads in the time these go through the most days there are.
const DAYS_COST: u64 = 1_000_000;

/// A name of the workbook, and the formula it stands for.
#[derive(Debug, Clone)]
pub struct Name {
    pub name: String,
    /// The one sheet that knows it.
    pub sheet: Option<usize>,
    pub formula: String,
}

#[derive(Debug, Clone)]
pub struct Table {
    pub name: String,
    pub sheet: usize,
    pub area: Area,
    pub header_rows: u32,
    pub totals_rows: u32,
    pub columns: Vec<String>,
}

/// What the formulas of a workbook are read with.
#[derive(Debug, Default)]
pub struct Scope {
    pub sheets: Vec<String>,
    pub names: Vec<Name>,
    pub tables: Vec<Table>,
    /// The last row and column with anything in them on any sheet: where a whole column or row
    /// ends.
    pub used: (u32, u32),
    /// Today, and the time of the day, as Excel counts them.
    pub now: (f64, f64),
}

/// How long the texts a formula makes can get.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Length {
    /// Of what stands in the formula, its numbers' digits included.
    pub own: usize,
    /// How often one of the cells it looks through can be in it.
    pub looked_up: usize,
    /// Areas whose texts are all put together.
    pub joined: Vec<(usize, Area)>,
    /// Texts are put in between, or in place of others.
    pub multiplied: bool,
    /// It repeats a text, which is as long as a cell takes at most.
    pub repeated: bool,
}

#[derive(Debug, Default, Clone)]
pub struct Prepared {
    /// For the library, whose sheets are called as [`sheet_name`] does.
    pub text: String,
    /// All it reads.
    pub areas: Vec<(usize, Area)>,
    /// Of `areas`, those of one cell.
    pub cells: Vec<(usize, Place)>,
    pub cost: u64,
    pub length: Length,
    /// Whether it puts texts together or takes them apart.
    pub makes_text: bool,
    pub counts_letters: bool,
    pub changes_case: bool,
    /// The texts that stand in it.
    pub texts: Vec<String>,
    /// Cells taken for a day, and for a number.
    pub days: Vec<(usize, Place)>,
    pub numbers: Vec<(usize, Place)>,
    pub makes_day: bool,
    pub hides_errors: bool,
    /// Areas of which hidden rows would be left out.
    pub filtered: Vec<(usize, Area)>,
    /// It has another result every day, or every moment.
    pub is_volatile: bool,
}

pub fn sheet_name(sheet: usize) -> String {
    format!("Sheet{}", sheet + 1)
}

/// `formula`, which stands at `place` of the sheet `sheet`; `None` when it can't be calculated.
pub fn prepared(formula: &str, sheet: usize, place: Place, scope: &Scope) -> Option<Prepared> {
    let read = Formula::read(formula)?;
    let mut reader = Reader {
        read: &read,
        scope,
        sheet,
        place,
        at: 0,
        open: Vec::new(),
        made: Prepared::default(),
        joins: 0,
    };
    reader.read()?;
    let mut made = reader.made;
    made.cost += 5;
    // One that only repeats a text ends where a cell does; put together with more, it may not.
    let repeats_alone = reader.joins == 1 && made.length.own < 200;
    (!made.length.repeated || repeats_alone).then_some(made)
}

/// Whether `formula` has another result every day, or every moment.
pub fn is_volatile(formula: &str) -> bool {
    let Some(read) = Formula::read(formula) else {
        return false;
    };
    (0..read.len()).any(|at| {
        read.kind(at) == Some(Kind::Word)
            && read.kind(at + 1) == Some(Kind::Open)
            && matches!(read.word(at).to_ascii_uppercase().as_str(), "TODAY" | "NOW")
    })
}

/// A bracket that is open.
struct Open {
    /// `None` for a plain one.
    function: Option<&'static Function>,
    argument: usize,
    is_empty: bool,
    /// Of the areas in it, when they have to be alike.
    shape: Option<(u32, u32)>,
}

struct Reader<'r, 's> {
    read: &'r Formula<'s>,
    scope: &'r Scope,
    sheet: usize,
    place: Place,
    at: usize,
    open: Vec<Open>,
    made: Prepared,
    /// How many functions and signs put texts together.
    joins: usize,
}

/// Whether the library counts the letters of `text`, or writes them in capitals, unlike Excel.
pub fn is_odd(text: &str) -> bool {
    text.contains(|c: char| c > '\u{ffff}' || c == 'ß')
}

fn starts_operand(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Number | Kind::Text | Kind::Error | Kind::Word | Kind::Quoted | Kind::Open
    )
}

impl<'r> Reader<'r, '_> {
    fn read(&mut self) -> Option<()> {
        while let Some(kind) = self.read.kind(self.at) {
            self.token(kind)?;
        }
        self.open.is_empty().then_some(())
    }

    /// The kind of the token before, or behind, those from `at` to `end`, spaces left out.
    fn beside(&self, at: usize, end: usize) -> (Option<Kind>, Option<Kind>) {
        let space = Some(Kind::Space);
        let before = (0..at).rev().map(|at| self.read.kind(at));
        let behind = (end..self.read.len()).map(|at| self.read.kind(at));
        (
            before.into_iter().find(|kind| *kind != space).flatten(),
            behind.into_iter().find(|kind| *kind != space).flatten(),
        )
    }

    /// Whether what stands from `at` to `end` is an argument, or the formula, by itself.
    fn is_alone(&self, at: usize, end: usize) -> bool {
        let (before, behind) = self.beside(at, end);
        matches!(before, None | Some(Kind::Open | Kind::Comma))
            && matches!(behind, None | Some(Kind::Close | Kind::Comma))
    }

    fn argument(&self) -> Option<(&'static Function, Argument)> {
        let open = self.open.last()?;
        let function = open.function?;
        Some((function, function.argument(open.argument)?))
    }

    fn emit(&mut self, text: &str) {
        self.made.text += text;
        self.at += 1;
    }

    fn token(&mut self, kind: Kind) -> Option<()> {
        let at = self.at;
        let word = self.read.word(at);
        if !matches!(kind, Kind::Space | Kind::Close) {
            if let Some(open) = self.open.last_mut() {
                open.is_empty = false;
            }
        }
        let is_code = |open: &Open| {
            open.function
                .is_some_and(|function| function.name == "TEXT")
                && open.argument == 1
        };
        if self.open.last().is_some_and(is_code) {
            match kind {
                Kind::Close | Kind::Space => {}
                // Any other sign means something else in another country's Excel.
                Kind::Text if self.is_alone(at, at + 1) => word[1..word.len() - 1]
                    .chars()
                    .all(|c| matches!(c, '0' | '#' | '%'))
                    .then_some(())?,
                _ => return None,
            }
        }
        if let Some(name) = self.read.sheet(at) {
            let (before, _) = self.beside(at, at);
            if before == Some(Kind::Colon) || name.contains(['[', ':']) {
                return None;
            }
            let sheet = self.sheet_number(&name)?;
            self.at += 2;
            return self.reference(sheet, at);
        }
        if self.read.reference(at).is_some() {
            return self.reference(self.sheet, at);
        }
        match kind {
            Kind::Number => {
                self.made.length.own += word.len().max(25);
                self.emit(word);
            }
            Kind::Text => {
                self.made.length.own += word.len();
                self.made.texts.push(word.to_string());
                self.emit(word);
            }
            Kind::Operator => {
                if word == "&" {
                    self.made.makes_text = true;
                    self.joins += 1;
                    self.made.length.own += 25;
                }
                self.emit(word);
            }
            Kind::Percent => self.emit(word),
            Kind::Space => {
                let (before, behind) = self.beside(at, at + 1);
                let ends = |kind: Kind| {
                    matches!(
                        kind,
                        Kind::Number | Kind::Text | Kind::Word | Kind::Close | Kind::Bracket
                    )
                };
                // Between two references it means what they share.
                if before.is_some_and(ends) && behind.is_some_and(starts_operand) {
                    return None;
                }
                self.at += 1;
            }
            Kind::Open => {
                self.open.push(Open {
                    function: None,
                    argument: 0,
                    is_empty: true,
                    shape: None,
                });
                self.emit("(");
            }
            Kind::Close => {
                let open = self.open.pop()?;
                if let Some(function) = open.function {
                    let count = match open.is_empty {
                        true => 0,
                        false => open.argument + 1,
                    };
                    function.takes(count).then_some(())?;
                }
                self.emit(")");
            }
            Kind::Comma => {
                let open = self.open.last_mut()?;
                open.function?.argument(open.argument + 1)?;
                open.argument += 1;
                self.emit(",");
            }
            Kind::BraceOpen => return self.constants(),
            Kind::Word if self.read.kind(at + 1) == Some(Kind::Open) => return self.function(word),
            Kind::Word if self.read.kind(at + 1) == Some(Kind::Bracket) => {
                let (sheet, area) = self.of_table(word, self.read.word(at + 1))?;
                self.area(sheet, area, (at, at + 2))?;
                self.at = at + 2;
            }
            Kind::Word if matches!(word.to_ascii_uppercase().as_str(), "TRUE" | "FALSE") => {
                self.emit(word);
            }
            Kind::Word => return self.name(word),
            Kind::Error
            | Kind::Quoted
            | Kind::Bracket
            | Kind::Hash
            | Kind::At
            | Kind::BraceClose
            | Kind::Semicolon
            | Kind::Colon
            | Kind::Bang => return None,
        }
        Some(())
    }

    fn sheet_number(&self, name: &str) -> Option<usize> {
        let name = name.to_lowercase();
        let mut sheets = self.scope.sheets.iter();
        sheets.position(|sheet| sheet.to_lowercase() == name)
    }

    fn function(&mut self, word: &str) -> Option<()> {
        let at = self.at;
        let upper = word.to_ascii_uppercase();
        if matches!(upper.as_str(), "TODAY" | "NOW") {
            (self.read.kind(at + 2) == Some(Kind::Close)).then_some(())?;
            let (day, time) = self.scope.now;
            let number = if upper == "NOW" { day + time } else { day };
            self.made.text += &number.to_string();
            self.made.length.own += 25;
            self.made.is_volatile = true;
            self.at += 3;
            return Some(());
        }
        let function = Function::named(word)?;
        let is = |names: &[&str]| names.contains(&function.name);
        let made = &mut self.made;
        made.makes_text |= is(&MAKING) || function.name == "TEXT";
        made.counts_letters |= is(&COUNTING);
        made.changes_case |= is(&["UPPER", "PROPER"]);
        made.hides_errors |= is(&HIDING);
        made.makes_day |= function.name == "DATE";
        made.length.multiplied |= is(&["SUBSTITUTE", "TEXTJOIN"]);
        made.length.repeated |= function.name == "REPT";
        // A number of a few hundred digits is written out.
        made.length.own += if function.name == "TEXT" { 400 } else { 0 };
        self.joins += usize::from(is(&MAKING));
        if is(&["NETWORKDAYS", "WORKDAY"]) {
            made.cost += DAYS_COST;
        }
        made.text += function.name;
        made.text.push('(');
        self.open.push(Open {
            function: Some(function),
            argument: 0,
            is_empty: true,
            shape: None,
        });
        self.at += 2;
        Some(())
    }

    /// The reference at the token now, on `sheet`; its sheet's name starts at `start`.
    fn reference(&mut self, sheet: usize, start: usize) -> Option<()> {
        let reference = self.read.reference(self.at)?;
        let area = reference.area();
        let end = reference.tokens.end;
        let is_whole = area.first.row == 1 && area.last.row == MAX_ROW
            || area.first.column == 1 && area.last.column == MAX_COLUMN;
        let area = match is_whole {
            true => self.ending(area)?,
            false => area,
        };
        self.area(sheet, area, (start, end))?;
        self.at = end;
        Some(())
    }

    /// Whole columns or rows as far as anything stands in them.
    fn ending(&self, area: Area) -> Option<Area> {
        let (function, _) = self.argument()?;
        if matches!(function.name, "ROWS" | "COLUMNS" | "COUNTBLANK") {
            return None;
        }
        let (row, column) = self.scope.used;
        let mut area = area;
        area.last.row = area.last.row.min(row.max(area.first.row));
        area.last.column = area.last.column.min(column.max(area.first.column));
        Some(area)
    }

    /// Puts in `area`, which stands in the tokens from `start` to `end`.
    fn area(&mut self, sheet: usize, area: Area, (start, end): (usize, usize)) -> Option<()> {
        let is_alone = self.is_alone(start, end);
        let argument = self.argument();
        let size = |area: Area| {
            (
                area.last.row - area.first.row + 1,
                area.last.column - area.first.column + 1,
            )
        };
        let (rows, columns) = size(area);
        let is_one = area.first == area.last;
        // `SUMPRODUCT` alone works with whole areas between signs, through plain brackets.
        let product = self.open.iter().rposition(|open| open.function.is_some());
        let product = product.filter(|at| {
            let function = self.open[*at].function;
            function.is_some_and(|function| function.name == "SUMPRODUCT")
        });
        let is_product = product.is_some();
        let takes_cells = is_alone && matches!(argument, Some((_, Argument::Cells)));
        if !is_one && !takes_cells && !is_product {
            return None;
        }
        let alike = match (product, takes_cells) {
            (Some(at), _) if !is_one || takes_cells => Some(at),
            (None, true) => self.open.len().checked_sub(1),
            _ => None,
        };
        let alike = alike.map(|at| &mut self.open[at]);
        if let Some(open) = alike.filter(|open| open.function.is_some_and(|f| f.alike)) {
            let shape = *open.shape.get_or_insert((rows, columns));
            (shape == (rows, columns)).then_some(())?;
        }
        let weight = match (is_product, argument) {
            (true, _) => 20,
            (false, Some((function, _))) => function.weight,
            _ => 1,
        };
        let made = &mut self.made;
        made.cost += u64::from(rows) * u64::from(columns) * weight;
        if is_one {
            made.cells.push((sheet, area.first));
        }
        if let (Some((function, kind)), true) = (argument, is_alone) {
            match kind {
                Argument::Day if is_one => made.days.push((sheet, area.first)),
                Argument::Number if is_one => made.numbers.push((sheet, area.first)),
                Argument::Cells if matches!(function.name, "CONCAT" | "TEXTJOIN") => {
                    made.length.joined.push((sheet, area));
                }
                Argument::Cells if LOOKUPS.contains(&function.name) => made.length.looked_up += 1,
                Argument::Cells if function.name == "SUBTOTAL" => made.filtered.push((sheet, area)),
                _ => {}
            }
        }
        made.areas.push((sheet, area));
        made.text += &format!("{}!{area}", sheet_name(sheet));
        Some(())
    }

    /// `{1,2;3,4}`.
    fn constants(&mut self) -> Option<()> {
        let start = self.at;
        let end = (start..self.read.len()).find(|at| self.read.kind(*at) == Some(Kind::BraceClose));
        let end = end? + 1;
        let is_fit = matches!(self.argument(), Some((function, Argument::Cells)) if function.name != "SUMPRODUCT")
            && self.is_alone(start, end);
        is_fit.then_some(())?;
        while self.at < end {
            let word = self.read.word(self.at);
            self.made.length.own += word.len();
            if self.read.kind(self.at) == Some(Kind::Error) {
                return None;
            }
            self.emit(word);
        }
        Some(())
    }

    /// What the name `word` stands for: cells that are always the same, or a number or a text.
    fn name(&mut self, word: &str) -> Option<()> {
        let lower = word.to_lowercase();
        let scope = self.scope;
        let known = |sheet: Option<usize>| {
            let mut names = scope.names.iter();
            names.find(|name| name.sheet == sheet && name.name.to_lowercase() == lower)
        };
        let start = self.at;
        let Some(name) = known(Some(self.sheet)).or_else(|| known(None)) else {
            let table = self.table(word)?;
            let area = table.body()?;
            self.area(table.sheet, area, (start, start + 1))?;
            self.at += 1;
            return Some(());
        };
        let formula = name.formula.trim();
        let read = Formula::read(formula)?;
        if read.len() == 1 && matches!(read.kind(0), Some(Kind::Number | Kind::Text)) {
            self.made.length.own += formula.len().max(25);
            if read.kind(0) == Some(Kind::Text) {
                self.made.texts.push(formula.to_string());
            }
            self.emit(formula);
            return Some(());
        }
        let sheet = self.sheet_number(&read.sheet(0)?)?;
        let reference = read.reference(2)?;
        (reference.tokens.end == read.len() && reference.is_held()).then_some(())?;
        self.area(sheet, reference.area(), (start, start + 1))?;
        self.at += 1;
        Some(())
    }

    fn table(&self, name: &str) -> Option<&'r Table> {
        let name = name.to_lowercase();
        let mut tables = self.scope.tables.iter();
        tables.find(|table| table.name.to_lowercase() == name)
    }

    /// The cells of `Table[Column]` and its like.
    fn of_table(&self, name: &str, bracket: &str) -> Option<(usize, Area)> {
        let table = self.table(name)?;
        let inner = bracket.strip_prefix('[')?.strip_suffix(']')?.trim();
        let column = |name: &str| {
            let name = name.to_lowercase();
            let mut columns = table.columns.iter();
            let at = columns.position(|column| column.to_lowercase() == name)?;
            Some(table.area.first.column + at as u32)
        };
        // A `'` in front of a sign that is part of a column's name; such a one waits for Excel.
        if inner.contains('\'') {
            return None;
        }
        let of_column = |area: Area, name: &str| {
            let column = column(name)?;
            let mut area = area;
            (area.first.column, area.last.column) = (column, column);
            Some(area)
        };
        let area = match inner {
            "" | "#Data" => table.body()?,
            "#All" => table.area,
            _ if inner.starts_with('[') => {
                let parts: Vec<&str> = inner
                    .split(',')
                    .map(|part| part.trim().strip_prefix('[')?.strip_suffix(']'))
                    .collect::<Option<_>>()?;
                let [what, name] = parts[..] else {
                    return None;
                };
                let body = table.body()?;
                let area = match what {
                    "#This Row" => {
                        let row = self.place.row;
                        let is_in = self.sheet == table.sheet
                            && (body.first.row..=body.last.row).contains(&row);
                        is_in.then_some(())?;
                        let mut area = body;
                        (area.first.row, area.last.row) = (row, row);
                        area
                    }
                    "#Data" => body,
                    "#All" => table.area,
                    _ => return None,
                };
                of_column(area, name)?
            }
            _ if inner.starts_with(['#', '@']) => return None,
            name => of_column(table.body()?, name)?,
        };
        Some((table.sheet, area))
    }
}

impl Table {
    /// Its cells without the header and the totals.
    fn body(&self) -> Option<Area> {
        let mut area = self.area;
        area.first.row = area.first.row.checked_add(self.header_rows)?;
        area.last.row = area.last.row.checked_sub(self.totals_rows)?;
        (area.first.row <= area.last.row).then_some(area)
    }
}
