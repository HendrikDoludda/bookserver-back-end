//! Results of formulas, worked out with IronCalc's engine. It can't be stopped once it runs, and
//! some of its answers aren't Excel's: what it is given is counted beforehand, what it answers
//! checked, and whatever isn't certain has no result.

use std::{
    collections::{BTreeMap, HashMap},
    sync::Mutex,
    thread,
};

use ironcalc_base::{
    types::{Cell, FormulaValue},
    Model,
};

use super::{
    address::{Area, Place},
    outdated::Cells,
    prepared::{is_odd, sheet_name, Prepared},
    shown::Language,
    source::Stored,
};

/// Cells to read for one answer, as a plain sum reads them: a few seconds at most.
const MAX_COST: u64 = 100_000_000;
/// Formulas each formula waits for, all counted.
const MAX_WAITS: usize = 5_000_000;
/// Excel's own limit for a cell.
const MAX_TEXT: usize = 32_767;
/// Formulas in a file aren't checked for how deep they go, as typed ones are.
const STACK: usize = 32 * 1024 * 1024;
/// The first day the library counts as Excel does, 1 March 1900.
const FIRST_DAY: f64 = 61.0;
const ERRORS: [&str; 5] = ["#DIV/0!", "#N/A", "#NUM!", "#REF!", "#VALUE!"];

/// One at a time, so that several can't take all of the machine.
static RUNNING: Mutex<()> = Mutex::new(());

pub type Values = HashMap<usize, BTreeMap<Place, Stored>>;

pub struct Asked {
    pub sheet: usize,
    pub place: Place,
    /// `None` for a formula that can't be calculated.
    pub formula: Option<Prepared>,
}

/// What the formulas are calculated from.
pub struct Given<'g> {
    /// What cells hold that aren't among the formulas asked for.
    pub values: &'g Values,
    /// Cells without a certain value.
    pub unknown: HashMap<usize, Cells>,
    /// Rows a filter or the user hides, by sheet.
    pub hidden: HashMap<usize, Vec<u32>>,
    pub sheets: usize,
    pub language: Language,
}

/// The results of the formulas `asked` for that are certain.
pub fn calculated(asked: &[Asked], mut given: Given) -> Values {
    let Some(order) = ordered(asked) else {
        return Values::new();
    };
    let longest = given
        .values
        .values()
        .flat_map(BTreeMap::values)
        .map(length_of)
        .max();
    let mut lengths = Lengths {
        values: given.values,
        longest: longest.unwrap_or(0),
        made: HashMap::new(),
    };
    let mut cost = 0;
    let mut fit = Vec::new();
    let mut is_asked = vec![false; asked.len()];
    for at in order {
        is_asked[at] = true;
        let asked = &asked[at];
        let formula = asked.formula.as_ref();
        let formula = formula.filter(|formula| {
            let is_known = |(sheet, area): &(usize, Area)| {
                *sheet < given.sheets
                    && !given
                        .unknown
                        .get(sheet)
                        .is_some_and(|cells| cells.meets(area))
            };
            let hides = |(sheet, area): &(usize, Area)| {
                let hidden = given.hidden.get(sheet);
                hidden.is_some_and(|rows| {
                    rows.iter()
                        .any(|row| (area.first.row..=area.last.row).contains(row))
                })
            };
            formula.areas.iter().all(is_known) && !formula.filtered.iter().any(hides)
        });
        // Counted before the lengths, as those of an area are looked up one by one.
        cost += formula.map_or(0, |formula| formula.cost);
        if cost > MAX_COST {
            return Values::new();
        }
        let length = formula.map(|formula| lengths.of(formula));
        match (formula, length) {
            (Some(formula), Some(length)) if length <= MAX_TEXT => {
                lengths.made.insert((asked.sheet, asked.place), length);
                lengths.longest = lengths.longest.max(length);
                fit.push((asked, formula));
            }
            _ => unknown(&mut given.unknown, asked),
        }
    }
    // Those in a circle, and those behind one.
    for (at, _) in is_asked.iter().enumerate().filter(|(_, is)| !**is) {
        unknown(&mut given.unknown, &asked[at]);
    }
    if fit.is_empty() {
        return Values::new();
    }
    let answers = worked_out(&fit, &given).unwrap_or_default();
    let mut found = Values::new();
    for ((asked, formula), answer) in fit.iter().zip(answers) {
        let is_known = |(sheet, area): &(usize, Area)| {
            let cells = given.unknown.get(sheet);
            !cells.is_some_and(|cells| cells.meets(area))
        };
        let answer = answer.filter(|answer| {
            let held = |(sheet, place): &(usize, Place)| {
                let of = |values: &Values| values.get(sheet)?.get(place).cloned();
                of(&found).or_else(|| of(given.values)).unwrap_or_default()
            };
            formula.areas.iter().all(is_known) && is_certain(formula, answer, held)
        });
        match answer {
            Some(answer) => {
                let sheet = found.entry(asked.sheet).or_default();
                sheet.insert(asked.place, answer);
            }
            None => unknown(&mut given.unknown, asked),
        }
    }
    found
}

fn unknown(cells: &mut HashMap<usize, Cells>, asked: &Asked) {
    let cells = cells.entry(asked.sheet).or_default();
    cells.add(asked.place.into());
}

/// The numbers of the formulas, each behind those it needs; without those in a circle and those
/// that need one of them. `None` when there is too much to follow.
fn ordered(asked: &[Asked]) -> Option<Vec<usize>> {
    let mut places: HashMap<usize, BTreeMap<u32, BTreeMap<u32, usize>>> = HashMap::new();
    for (at, asked) in asked.iter().enumerate() {
        let columns = places.entry(asked.sheet).or_default();
        let column = columns.entry(asked.place.column).or_default();
        column.insert(asked.place.row, at);
    }
    let mut waiting = vec![0_usize; asked.len()];
    let mut needed_by: Vec<Vec<usize>> = vec![Vec::new(); asked.len()];
    let mut waits = 0;
    for (at, asked) in asked.iter().enumerate() {
        for (sheet, area) in asked.formula.iter().flat_map(|formula| &formula.areas) {
            let Some(columns) = places.get(sheet) else {
                continue;
            };
            for (_, column) in columns.range(area.first.column..=area.last.column) {
                for (_, needed) in column.range(area.first.row..=area.last.row) {
                    waits += 1;
                    if waits > MAX_WAITS {
                        return None;
                    }
                    needed_by[*needed].push(at);
                    waiting[at] += 1;
                }
            }
        }
    }
    let mut order: Vec<usize> = (0..asked.len()).filter(|at| waiting[*at] == 0).collect();
    let mut next = 0;
    while let Some(at) = order.get(next).copied() {
        next += 1;
        for behind in std::mem::take(&mut needed_by[at]) {
            waiting[behind] -= 1;
            if waiting[behind] == 0 {
                order.push(behind);
            }
        }
    }
    Some(order)
}

/// The most characters cells can hold.
struct Lengths<'g> {
    values: &'g Values,
    longest: usize,
    made: HashMap<(usize, Place), usize>,
}

fn length_of(stored: &Stored) -> usize {
    match stored {
        Stored::Text(text) => text.len(),
        Stored::Nothing => 0,
        _ => 25,
    }
}

impl Lengths<'_> {
    /// Texts that double from cell to cell would fill the memory within a few dozen cells.
    fn of(&self, formula: &Prepared) -> usize {
        let held = |sheet: usize, place: Place| {
            let made = self.made.get(&(sheet, place));
            made.copied().unwrap_or_else(|| {
                let value = self.values.get(&sheet).and_then(|cells| cells.get(&place));
                value.map_or(0, length_of)
            })
        };
        let length = &formula.length;
        let cells = formula
            .cells
            .iter()
            .map(|(sheet, place)| held(*sheet, *place));
        let mut sum = length.own.saturating_add(cells.sum());
        sum = sum.saturating_add(length.looked_up.saturating_mul(self.longest));
        for (sheet, area) in &length.joined {
            for row in area.first.row..=area.last.row {
                for column in area.first.column..=area.last.column {
                    let one = usize::from(length.multiplied) + held(*sheet, Place { row, column });
                    sum = sum.saturating_add(one);
                    if sum > MAX_TEXT {
                        return sum;
                    }
                }
            }
        }
        match (length.multiplied, length.repeated) {
            (true, _) => sum.saturating_mul(sum),
            (false, true) => MAX_TEXT,
            _ => sum,
        }
    }
}

/// What the library answers for each of the formulas, which stand in the order they need each
/// other; `None` when it fails.
fn worked_out(formulas: &[(&Asked, &Prepared)], given: &Given) -> Option<Vec<Option<Stored>>> {
    let _one = RUNNING.lock().unwrap_or_else(|broken| broken.into_inner());
    thread::scope(|scope| {
        let work = || run(formulas, given).ok();
        let thread = thread::Builder::new().stack_size(STACK);
        // A panic in it ends the thread alone.
        thread.spawn_scoped(scope, work).ok()?.join().ok()?
    })
}

fn run(formulas: &[(&Asked, &Prepared)], given: &Given) -> Result<Vec<Option<Stored>>, String> {
    let mut model = Model::new_empty("book", "en", "UTC", "en")?;
    for sheet in 1..given.sheets {
        model.add_sheet(&sheet_name(sheet))?;
    }
    for (sheet, cells) in given.values {
        let sheet = u32::try_from(*sheet).map_err(|_| "too many sheets")?;
        for (place, stored) in cells {
            let (row, column) = (place.row as i32, place.column as i32);
            match stored {
                Stored::Number(number) => {
                    model.update_cell_with_number(sheet, row, column, *number)?;
                }
                Stored::Text(text) => model.update_cell_with_text(sheet, row, column, text)?,
                Stored::Bool(value) => model.update_cell_with_bool(sheet, row, column, *value)?,
                Stored::Error(error) => {
                    model.set_user_input(sheet, row, column, error.clone())?;
                }
                Stored::Nothing | Stored::Shared(_) => {}
            }
        }
    }
    for (asked, formula) in formulas {
        let (row, column) = (asked.place.row as i32, asked.place.column as i32);
        let text = format!("={}", formula.text);
        model.update_cell_with_formula(asked.sheet as u32, row, column, text)?;
    }
    // Only now: a formula is read as the locale writes it, and a text as a number too.
    if given.language == Language::German {
        model.set_locale("de")?;
    }
    model.evaluate();
    let answers = formulas.iter().map(|(asked, _)| {
        let sheet = model.workbook.worksheets.get(asked.sheet)?;
        let cell = sheet.cell(asked.place.row as i32, asked.place.column as i32)?;
        let value = match &*cell {
            Cell::CellFormula { v, .. } => v,
            // Any other would fill several cells.
            Cell::ArrayFormula { v, r: (1, 1), .. } => v,
            _ => return None,
        };
        Some(match value {
            // Excel has no -0.
            FormulaValue::Number(number) if *number == 0.0 => Stored::Number(0.0),
            FormulaValue::Number(number) => Stored::Number(*number),
            FormulaValue::Boolean(value) => Stored::Bool(*value),
            FormulaValue::Text(text) => Stored::Text(text.clone()),
            FormulaValue::Error { ei, .. } => Stored::Error(ei.to_string()),
            FormulaValue::Unevaluated => return None,
        })
    });
    Ok(answers.collect())
}

/// Whether Excel would answer the same, by what the trial of the library showed.
fn is_certain(
    formula: &Prepared,
    answer: &Stored,
    held: impl Fn(&(usize, Place)) -> Stored,
) -> bool {
    let is_fit = match answer {
        Stored::Number(number) => number.is_finite(),
        Stored::Error(error) => ERRORS.contains(&error.as_str()),
        Stored::Text(text) => {
            text.encode_utf16().count() <= MAX_TEXT
                && !text.contains(|c: char| {
                    c.is_control() && !matches!(c, '\t' | '\n')
                        || matches!(c, '\u{fffe}' | '\u{ffff}')
                })
        }
        _ => true,
    };
    if !is_fit {
        return false;
    }
    if formula.counts_letters || formula.changes_case {
        let holds_odd =
            |cell: &(usize, Place)| matches!(held(cell), Stored::Text(text) if is_odd(&text));
        if formula.texts.iter().any(|text| is_odd(text)) || formula.cells.iter().any(holds_odd) {
            return false;
        }
    }
    if formula
        .numbers
        .iter()
        .any(|cell| matches!(held(cell), Stored::Text(_)))
    {
        return false;
    }
    // Before March 1900 the library is a day off, and it knows no day 0, an empty cell's.
    let shows_no_day = matches!(answer, Stored::Text(_) | Stored::Bool(_)) && !formula.hides_errors;
    for cell in &formula.days {
        let is_early = match held(cell) {
            Stored::Number(day) => (0.0..FIRST_DAY).contains(&day),
            Stored::Nothing => true,
            _ => false,
        };
        if is_early && !shows_no_day {
            return false;
        }
    }
    if formula.makes_day && !shows_no_day {
        let is_empty = |cell: &(usize, Place)| held(cell) == Stored::Nothing;
        let is_early = matches!(answer, Stored::Number(day) if *day < FIRST_DAY);
        if is_early || formula.cells.iter().any(is_empty) {
            return false;
        }
    }
    match answer {
        Stored::Text(text) if formula.makes_text => {
            let mut held = formula.cells.iter().map(held).collect::<Vec<_>>();
            held.extend(formula.texts.iter().cloned().map(Stored::Text));
            written_alike(text, &held)
        }
        _ => true,
    }
}

/// Whether the numbers in a text put together are written as in any Excel: a decimal comma or
/// point follows the country, and so does a yes or no; and digits end after the 15th. Those that
/// were in the texts already are fine.
fn written_alike(text: &str, held: &[Stored]) -> bool {
    let was_there = |part: &str| {
        held.iter()
            .any(|held| matches!(held, Stored::Text(text) if text.contains(part)))
    };
    let numbers = text.split(|c: char| !c.is_ascii_digit() && c != '.');
    let is_odd = |part: &&str| {
        let has_point = part.trim_matches('.').contains('.');
        has_point || part.bytes().filter(u8::is_ascii_digit).count() > 15
    };
    numbers.filter(is_odd).all(was_there)
        && ["TRUE", "FALSE"]
            .iter()
            .all(|word| !text.contains(word) || was_there(word))
}
