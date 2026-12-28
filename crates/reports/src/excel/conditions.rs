//! Conditional formatting: a sheet's rules read, what they are true of, and the rules written anew.

use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashMap, HashSet},
};

use quick_xml::escape::{escape, partial_escape};

use super::{
    address::{Area, Place, MAX_COLUMN, MAX_ROW},
    frame::end_of,
    model::{
        Hidden, Operator, Paint, Rule, RuleContent, RuleEntry, RuleLook, ScaleAt, ScalePoint, Test,
        TextPart, Value,
    },
    patch::number_text,
    shown::{serial_of, Language},
    source::{is_true, Stored},
    styles::Styles,
};
use crate::office::{
    xml::{with_attribute, Element, Tree},
    OfficeError,
};

/// The app lists each, and asks each about every cell it draws.
const MAX_RULES: usize = 1_000;
const MAX_AREAS: usize = 5_000;

/// How many cells all rules of a sheet are asked about together: a file can have a rule on every
/// cell many times over.
const MAX_ASKED: usize = 2_000_000;

/// Excel's own limits.
const MAX_TEXT: usize = 255;
const MAX_TOP: u32 = 1_000;

const LIST: &str = "conditionalFormatting";

/// A rule as it stands in the file.
struct Found<'t> {
    /// Its areas as the file writes them.
    areas: String,
    element: &'t Element,
    /// The list it stands in, with the others for the same areas.
    list: &'t Element,
    priority: i64,
    /// It stands among the extensions, which have the kinds Excel got later.
    is_extension: bool,
}

/// The sheet's rules, by their `id`, and whether they can only be read.
fn found<'t>(tree: &'t Tree) -> (Vec<Found<'t>>, bool) {
    let mut found = Vec::new();
    let mut is_locked = false;
    let priority = |rule: &Element| tree.attribute(rule, "priority")?.parse().ok();
    for list in tree.children(&tree.root, LIST) {
        // A pivot table names its rules by their priority.
        is_locked |= is_true(tree.attribute(list, "pivot"));
        let areas = tree.attribute(list, "sqref").unwrap_or_default();
        for rule in tree.children(list, "cfRule") {
            found.push(Found {
                areas: areas.clone(),
                element: rule,
                list,
                priority: priority(rule).unwrap_or(i64::MAX),
                is_extension: false,
            });
        }
    }
    // Their prefix is each program's own choice.
    let local = |element: &Element| tree.name(element).rsplit(':').next().unwrap_or_default();
    let extensions = tree.child(&tree.root, "extLst");
    let mut lists = Vec::new();
    for extension in extensions.iter().flat_map(|all| &all.children) {
        tree.walk(extension, &mut |element| {
            if local(element) == LIST {
                lists.push(element);
            }
        });
    }
    for list in lists {
        is_locked |= is_true(tree.attribute(list, "pivot"));
        let areas = list.children.iter().find(|child| local(child) == "sqref");
        let areas = areas.and_then(|areas| tree.text(areas)).unwrap_or_default();
        for rule in list.children.iter().filter(|c| local(c) == "cfRule") {
            // One without a priority only adds to a rule of the first kind.
            if let Some(priority) = priority(rule) {
                found.push(Found {
                    areas: areas.to_string(),
                    element: rule,
                    list,
                    priority,
                    is_extension: true,
                });
            }
        }
    }
    (found, is_locked)
}

fn areas_of(areas: &str) -> Vec<&str> {
    areas.split_ascii_whitespace().collect()
}

/// The `id`s of `found`, the rule that counts most first.
fn order(found: &[Found]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..found.len()).collect();
    order.sort_by_key(|id| found[*id].priority);
    order
}

/// The sheet's rules, the one that counts most first, and whether they can only be read. What they
/// are true of is for [`work_out`] to say.
pub fn rules(tree: &Tree, styles: &Styles) -> (Vec<Rule>, bool) {
    let (found, mut is_locked) = found(tree);
    let mut rules = Vec::new();
    let mut count = 0;
    for id in order(&found) {
        let content = content_of(tree, &found[id], styles);
        count += content.areas.len();
        if rules.len() == MAX_RULES || count > MAX_AREAS {
            is_locked = true;
            break;
        }
        rules.push(Rule {
            id,
            hidden: content.test.is_none().then_some(Hidden::Unknown),
            fits_empty: false,
            content,
        });
    }
    (rules, is_locked)
}

fn content_of(tree: &Tree, found: &Found, styles: &Styles) -> RuleContent {
    let names = areas_of(&found.areas);
    let areas: Option<Vec<Area>> = names.iter().map(|area| Area::parse(area)).collect();
    let areas = areas.filter(|areas| !areas.is_empty() && !found.is_extension);
    let dressing = dressing_of(tree, found.element);
    let look = styles.rule_look(dressing);
    // Only what is understood as a whole is offered: a change would lose the rest.
    let test = match (&areas, &look) {
        (Some(areas), Some(_)) => test_of(tree, found.element, areas, styles),
        _ => None,
    };
    RuleContent {
        areas: names.into_iter().map(str::to_string).collect(),
        test: test.filter(is_fit),
        stop: is_true(tree.attribute(found.element, "stopIfTrue")),
        look: look.unwrap_or_default(),
    }
}

fn dressing_of(tree: &Tree, rule: &Element) -> Option<usize> {
    tree.attribute(rule, "dxfId")?.parse().ok()
}

fn test_of(tree: &Tree, rule: &Element, areas: &[Area], styles: &Styles) -> Option<Test> {
    let attribute = |name| tree.attribute(rule, name);
    let formulas: Option<Vec<_>> = tree
        .children(rule, "formula")
        .map(|formula| tree.text(formula))
        .collect();
    let formulas = formulas?;
    let text = |part| {
        let text = attribute("text")?;
        // Excel goes by the formula alone; the rest only tells its dialog what to show.
        let is_so = |corner| text_formulas(part, &text, corner).contains(&formulas[0].to_string());
        let fits = formulas.len() == 1 && (is_so(corner(areas)) || is_so(areas[0].first));
        fits.then_some(Test::Text { part, text })
    };
    match attribute("type")?.as_str() {
        "cellIs" => {
            let operator = attribute("operator")?;
            let (operator, _) = OPERATORS.iter().find(|(_, name)| *name == operator)?;
            let mut values = formulas.iter().map(|formula| constant(formula));
            Some(Test::Compare {
                operator: *operator,
                value: values.next()??,
                to: match values.next() {
                    Some(to) => Some(to?),
                    None => None,
                },
            })
        }
        "containsText" => text(TextPart::Contains),
        "notContainsText" => text(TextPart::NotContains),
        "beginsWith" => text(TextPart::Begins),
        "endsWith" => text(TextPart::Ends),
        "duplicateValues" => Some(Test::Duplicate),
        "uniqueValues" => Some(Test::Unique),
        "top10" => Some(Test::Top {
            count: attribute("rank")?.parse().ok()?,
            percent: is_true(attribute("percent")),
            lowest: is_true(attribute("bottom")),
        }),
        "colorScale" => {
            let scale = tree.child(rule, "colorScale")?;
            let stops: Vec<_> = tree.children(scale, "cfvo").collect();
            let colors: Vec<_> = tree.children(scale, "color").collect();
            if stops.len() != colors.len() {
                return None;
            }
            let points = stops.into_iter().zip(colors).map(|(stop, color)| {
                let kind = tree.attribute(stop, "type")?;
                let (at, _) = SCALE_POINTS.iter().find(|(_, name)| *name == kind)?;
                Some(ScalePoint {
                    at: *at,
                    value: match at {
                        ScaleAt::Lowest | ScaleAt::Highest => None,
                        _ => Some(number(&tree.attribute(stop, "val")?)?),
                    },
                    color: styles.color(tree, color)?,
                })
            });
            Some(Test::Scale {
                points: points.collect::<Option<_>>()?,
            })
        }
        _ => None,
    }
}

const OPERATORS: [(Operator, &str); 8] = [
    (Operator::Less, "lessThan"),
    (Operator::LessOrEqual, "lessThanOrEqual"),
    (Operator::Equal, "equal"),
    (Operator::NotEqual, "notEqual"),
    (Operator::GreaterOrEqual, "greaterThanOrEqual"),
    (Operator::Greater, "greaterThan"),
    (Operator::Between, "between"),
    (Operator::NotBetween, "notBetween"),
];

const SCALE_POINTS: [(ScaleAt, &str); 5] = [
    (ScaleAt::Lowest, "min"),
    (ScaleAt::Highest, "max"),
    (ScaleAt::Number, "num"),
    (ScaleAt::Percent, "percent"),
    (ScaleAt::Percentile, "percentile"),
];

/// The cell a rule's formula is written for; for the others it moves along.
fn corner(areas: &[Area]) -> Place {
    let row = areas.iter().map(|area| area.first.row).min();
    let column = areas.iter().map(|area| area.first.column).min();
    Place {
        row: row.unwrap_or(1),
        column: column.unwrap_or(1),
    }
}

fn number(text: &str) -> Option<f64> {
    let is_number = |c: char| c.is_ascii_digit() || matches!(c, '+' | '-' | '.' | 'e' | 'E');
    let number = text.trim();
    let number = number.chars().all(is_number).then(|| number.parse().ok())?;
    number.filter(|number: &f64| number.is_finite())
}

/// What `formula` stands for when it is one fixed value.
fn constant(formula: &str) -> Option<Value> {
    let formula = formula.trim();
    if let Some(number) = number(formula) {
        return Some(Value::Number {
            number,
            percent: false,
        });
    }
    if let "TRUE" | "FALSE" = formula {
        return Some(Value::Bool {
            bool: formula == "TRUE",
        });
    }
    let text = formula.strip_prefix('"')?.strip_suffix('"')?;
    (!text.replace("\"\"", "").contains('"')).then(|| Value::Text {
        text: text.replace("\"\"", "\""),
    })
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}

/// The ways Excel writes that a cell has `text`, the one it writes today first.
fn text_formulas(part: TextPart, text: &str, corner: Place) -> Vec<String> {
    let length = text.encode_utf16().count();
    let text = quoted(text);
    let side = |side: &str| {
        vec![
            format!("{side}({corner},LEN({text}))={text}"),
            format!("{side}({corner},{length})={text}"),
        ]
    };
    match part {
        TextPart::Contains => vec![format!("NOT(ISERROR(SEARCH({text},{corner})))")],
        TextPart::NotContains => vec![format!("ISERROR(SEARCH({text},{corner}))")],
        TextPart::Begins => side("LEFT"),
        TextPart::Ends => side("RIGHT"),
    }
}

/// Whether the server knows what `test` is true of, and Excel takes it.
fn is_fit(test: &Test) -> bool {
    let is_text = |text: &str| {
        !text.is_empty()
            && text.encode_utf16().count() <= MAX_TEXT
            && !text.contains(|c: char| c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}'))
    };
    match test {
        Test::Compare {
            operator,
            value,
            to,
        } => match (value, to) {
            (Value::Number { number, .. }, None) => {
                !matches!(operator, Operator::Between | Operator::NotBetween) && number.is_finite()
            }
            (Value::Number { number, .. }, Some(Value::Number { number: to, .. })) => {
                matches!(operator, Operator::Between | Operator::NotBetween)
                    && number.is_finite()
                    && to.is_finite()
                    && number <= to
            }
            // Which text comes first is for the user's language to say.
            (Value::Text { text }, None) => {
                matches!(operator, Operator::Equal | Operator::NotEqual)
                    && (text.is_empty() || is_text(text))
            }
            (Value::Bool { .. }, None) => {
                matches!(operator, Operator::Equal | Operator::NotEqual)
            }
            _ => false,
        },
        Test::Text { part, text } => {
            // In a search, these stand for other characters.
            let has_wildcard = text.contains(['*', '?', '~']);
            is_text(text) && (!has_wildcard || matches!(part, TextPart::Begins | TextPart::Ends))
        }
        Test::Duplicate | Test::Unique => true,
        Test::Top { count, percent, .. } => {
            (1..=if *percent { 100 } else { MAX_TOP }).contains(count)
        }
        Test::Scale { points } => {
            let is_point = |(at, point): (usize, &ScalePoint)| {
                let fits = match (point.at, point.value) {
                    (ScaleAt::Lowest, None) => at == 0,
                    (ScaleAt::Highest, None) => at == points.len() - 1,
                    (ScaleAt::Number, Some(value)) => value.is_finite(),
                    (ScaleAt::Percent | ScaleAt::Percentile, Some(value)) => {
                        (0.0..=100.0).contains(&value)
                    }
                    _ => false,
                };
                fits && matches!(Paint::try_from(point.color.clone()), Ok(Paint::Rgb(_)))
            };
            (2..=3).contains(&points.len()) && points.iter().enumerate().all(is_point)
        }
    }
}

/// A cell that isn't empty, as the rules see it.
pub struct Known {
    pub place: Place,
    pub stored: Stored,
    /// Its result has to be worked out by a program that calculates.
    pub is_outdated: bool,
}

/// What the rules say about one cell.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Hits {
    pub rules: Vec<usize>,
    pub scales: Vec<(usize, String)>,
}

/// Which of `rules` are true of each of `cells`; those that can't be told become hidden.
pub fn work_out(rules: &mut [Rule], cells: &[Known], language: Language) -> Vec<Hits> {
    let mut hits = vec![Hits::default(); cells.len()];
    let mut columns: BTreeMap<u32, Vec<(u32, usize)>> = BTreeMap::new();
    for (at, cell) in cells.iter().enumerate() {
        let column = columns.entry(cell.place.column).or_default();
        column.push((cell.place.row, at));
    }
    for column in columns.values_mut() {
        column.sort_unstable();
    }
    let mut asked = 0;
    for rule in rules {
        let Some(test) = &rule.content.test else {
            continue;
        };
        let areas = rule.content.areas.iter();
        let areas = areas.filter_map(|area| Area::parse(area));
        let mut inside: Vec<usize> = Vec::new();
        for area in areas {
            for column in columns.range(area.first.column..=area.last.column) {
                let from = column.1.partition_point(|(row, _)| *row < area.first.row);
                let to = column.1.partition_point(|(row, _)| *row <= area.last.row);
                asked += 1 + to - from;
                if asked > MAX_ASKED {
                    break;
                }
                inside.extend(column.1[from..to].iter().map(|(_, at)| *at));
            }
        }
        if asked > MAX_ASKED {
            rule.hidden = Some(Hidden::TooMany);
            continue;
        }
        // Areas can overlap.
        inside.sort_unstable();
        inside.dedup();
        let is_known = |at: &usize| !cells[*at].is_outdated;
        let compares_cells = !matches!(test, Test::Compare { .. } | Test::Text { .. });
        if compares_cells && !inside.iter().all(is_known) {
            rule.hidden = Some(Hidden::Outdated);
            continue;
        }
        inside.retain(is_known);
        rule.fits_empty = match test {
            Test::Compare { .. } | Test::Text { .. } => {
                is_true_of(test, &Stored::Nothing, language)
            }
            _ => false,
        };
        let numbers = || {
            let numbers = inside.iter().filter_map(|at| match cells[*at].stored {
                Stored::Number(number) => Some(number),
                _ => None,
            });
            let mut numbers: Vec<f64> = numbers.collect();
            numbers.sort_unstable_by(f64::total_cmp);
            numbers
        };
        match test {
            Test::Compare { .. } | Test::Text { .. } => {
                for at in inside {
                    if is_true_of(test, &cells[at].stored, language) {
                        hits[at].rules.push(rule.id);
                    }
                }
            }
            Test::Duplicate | Test::Unique => {
                let mut counts: HashMap<String, usize> = HashMap::new();
                for at in &inside {
                    if let Some(key) = same_as(&cells[*at].stored) {
                        *counts.entry(key).or_default() += 1;
                    }
                }
                for at in inside {
                    let count = same_as(&cells[at].stored).map(|key| counts[&key]);
                    if count.is_some_and(|count| (count == 1) == (*test == Test::Unique)) {
                        hits[at].rules.push(rule.id);
                    }
                }
            }
            Test::Top {
                count,
                percent,
                lowest,
            } => {
                let mut numbers = numbers();
                if !lowest {
                    numbers.reverse();
                }
                let count = match percent {
                    true => (numbers.len() * *count as usize / 100).max(1),
                    false => (*count as usize).min(numbers.len()),
                };
                let Some(last) = count.checked_sub(1).and_then(|last| numbers.get(last)) else {
                    continue;
                };
                for at in inside {
                    // Those equal to the last one count too.
                    let is_in = match cells[at].stored {
                        Stored::Number(number) if *lowest => number <= *last,
                        Stored::Number(number) => number >= *last,
                        _ => false,
                    };
                    if is_in {
                        hits[at].rules.push(rule.id);
                    }
                }
            }
            Test::Scale { points } => {
                let numbers = numbers();
                if numbers.is_empty() {
                    continue;
                }
                let stops: Vec<(f64, [f64; 3])> = points
                    .iter()
                    .map(|point| (stop_of(point, &numbers), parts_of(&point.color)))
                    .collect();
                for at in inside {
                    if let Stored::Number(number) = cells[at].stored {
                        let color = color_between(&stops, number);
                        hits[at].scales.push((rule.id, color));
                    }
                }
            }
        }
    }
    hits
}

/// What Excel takes for the same value; `None` for what it takes for none.
fn same_as(stored: &Stored) -> Option<String> {
    match stored {
        Stored::Text(text) if !text.is_empty() => Some(format!("t{}", text.to_lowercase())),
        Stored::Number(number) => Some(format!("n{number}")),
        Stored::Bool(value) => Some(format!("b{value}")),
        _ => None,
    }
}

fn is_true_of(test: &Test, stored: &Stored, language: Language) -> bool {
    match test {
        Test::Compare {
            operator,
            value,
            to,
        } => {
            let Some(to_value) = compared(stored, value) else {
                return false;
            };
            let to_other = to.as_ref().and_then(|to| compared(stored, to));
            let is_between = to_value.is_ge() && to_other.is_some_and(Ordering::is_le);
            match operator {
                Operator::Less => to_value.is_lt(),
                Operator::LessOrEqual => to_value.is_le(),
                Operator::Equal => to_value.is_eq(),
                Operator::NotEqual => to_value.is_ne(),
                Operator::GreaterOrEqual => to_value.is_ge(),
                Operator::Greater => to_value.is_gt(),
                Operator::Between => is_between,
                Operator::NotBetween => !is_between,
            }
        }
        Test::Text { part, text } => {
            let own = match stored {
                Stored::Text(text) => text.to_lowercase(),
                Stored::Number(number) => plain(*number, language),
                Stored::Bool(value) => language.truth(*value).to_lowercase(),
                Stored::Nothing => String::new(),
                // The search for a text fails in it, which is all this one asks.
                Stored::Error(_) => return *part == TextPart::NotContains,
                Stored::Shared(_) => return false,
            };
            let text = text.to_lowercase();
            match part {
                TextPart::Contains => own.contains(&text),
                TextPart::NotContains => !own.contains(&text),
                TextPart::Begins => own.starts_with(&text),
                TextPart::Ends => own.ends_with(&text),
            }
        }
        _ => false,
    }
}

/// As a formula sees the number: to 15 digits, whatever its cell's format.
fn plain(number: f64, language: Language) -> String {
    let number = to_15_digits(number).to_string();
    match language {
        Language::German => number.replace('.', ","),
        Language::English => number,
    }
}

/// Excel reckons with no more, so that 0.1 + 0.2 is 0.3.
fn to_15_digits(number: f64) -> f64 {
    format!("{number:.14e}").parse().unwrap_or(number)
}

/// How `stored` compares with `value`: any number comes before any text, and that before TRUE and
/// FALSE. `None` for an error.
fn compared(stored: &Stored, value: &Value) -> Option<Ordering> {
    let rank = |stored: &Stored| match stored {
        Stored::Number(_) => Some(0),
        Stored::Text(_) => Some(1),
        Stored::Bool(_) => Some(2),
        _ => None,
    };
    let value = match value {
        Value::Number { number, .. } => Stored::Number(*number),
        Value::Text { text } => Stored::Text(text.clone()),
        Value::Bool { bool } => Stored::Bool(*bool),
        _ => return None,
    };
    let empty = match value {
        Stored::Number(_) => Stored::Number(0.0),
        Stored::Text(_) => Stored::Text(String::new()),
        _ => Stored::Bool(false),
    };
    let stored = match stored {
        Stored::Nothing => &empty,
        stored => stored,
    };
    match (stored, &value) {
        (Stored::Number(one), Stored::Number(other)) => {
            to_15_digits(*one).partial_cmp(&to_15_digits(*other))
        }
        (Stored::Text(one), Stored::Text(other)) => {
            Some(one.to_lowercase().cmp(&other.to_lowercase()))
        }
        (Stored::Bool(one), Stored::Bool(other)) => Some(one.cmp(other)),
        (one, other) => Some(rank(one)?.cmp(&rank(other)?)),
    }
}

/// The number `point` stands for among `numbers`, which are sorted and at least one.
fn stop_of(point: &ScalePoint, numbers: &[f64]) -> f64 {
    let (lowest, highest) = (numbers[0], numbers[numbers.len() - 1]);
    let value = point.value.unwrap_or_default();
    match point.at {
        ScaleAt::Lowest => lowest,
        ScaleAt::Highest => highest,
        ScaleAt::Number => value,
        ScaleAt::Percent => lowest + (highest - lowest) * value / 100.0,
        ScaleAt::Percentile => {
            let at = (numbers.len() - 1) as f64 * value / 100.0;
            let below = numbers[at.floor() as usize];
            let above = numbers[at.ceil() as usize];
            below + (above - below) * at.fract()
        }
    }
}

fn parts_of(color: &str) -> [f64; 3] {
    let value = u32::from_str_radix(color.trim_start_matches('#'), 16).unwrap_or(0);
    [16, 8, 0].map(|shift| f64::from((value >> shift) & 0xff))
}

fn color_between(stops: &[(f64, [f64; 3])], number: f64) -> String {
    let mut color = stops[0].1;
    for pair in stops.windows(2) {
        let ((from, one), (to, other)) = (pair[0], pair[1]);
        if number <= from {
            break;
        }
        let way = match to > from {
            true => ((number - from) / (to - from)).min(1.0),
            false => 1.0,
        };
        color = [0, 1, 2].map(|part| one[part] + (other[part] - one[part]) * way);
    }
    let [red, green, blue] = color.map(|part| part.round() as u8);
    format!("#{red:02x}{green:02x}{blue:02x}")
}

/// One rule of a sheet's new list.
#[derive(Debug, Clone, PartialEq)]
pub struct Planned {
    /// The one it was.
    id: Option<usize>,
    /// What it is from now on, and as the file has it; `None` when it stays.
    new: Option<(RuleContent, String)>,
}

/// The rules as a save is to leave them, as far as the file has them: areas and element, without
/// the priority, which their order says.
pub type Lines = Vec<(String, String)>;

pub fn lines(tree: &Tree) -> Result<Lines, OfficeError> {
    let (found, _) = found(tree);
    let lines = order(&found).into_iter().map(|id| {
        let rule = &found[id];
        Ok((rule.areas.clone(), without_priority(tree, rule.element)?))
    });
    lines.collect()
}

fn without_priority(tree: &Tree, rule: &Element) -> Result<String, OfficeError> {
    let start = tree.start_tag(rule);
    let rest = &tree.raw(rule)[start.len()..];
    Ok(with_attribute(start, "priority", None)? + rest)
}

/// The new list `sent` for the sheet, `None` when it has it already. A list that lacks a rule the
/// app can't show is refused: nobody saw that it goes.
pub fn planned(
    tree: &Tree,
    styles: &mut Styles,
    sent: Vec<RuleEntry>,
    from_1904: bool,
) -> Result<Option<Vec<Planned>>, OfficeError> {
    let (old, is_locked) = rules(tree, styles);
    let (found, _) = found(tree);
    if is_locked || sent.len() > MAX_RULES {
        return Err(OfficeError::Misfit);
    }
    let old_order: Vec<usize> = old.iter().map(|rule| rule.id).collect();
    let by_id: HashMap<usize, &Rule> = old.iter().map(|rule| (rule.id, rule)).collect();
    let mut left = HashSet::new();
    let mut planned = Vec::new();
    let mut count = 0;
    for RuleEntry { id, content } in sent {
        let old = match id {
            Some(id) if left.insert(id) => Some(*by_id.get(&id).ok_or(OfficeError::Misfit)?),
            Some(_) => return Err(OfficeError::Misfit),
            None => None,
        };
        let new = match content {
            Some(content) => {
                let base = old.and_then(|old| dressing_of(tree, found[old.id].element));
                let content = checked(content, old, from_1904)?;
                count += content.areas.len();
                let is_new = old.is_none_or(|old| old.content != content);
                let raw = is_new
                    .then(|| written(&content, base, styles))
                    .transpose()?;
                raw.map(|raw| (content, raw))
            }
            None => {
                count += old.ok_or(OfficeError::Misfit)?.content.areas.len();
                None
            }
        };
        planned.push(Planned { id, new });
    }
    let is_lost = |rule: &&Rule| rule.content.test.is_none() && !left.contains(&rule.id);
    if count > MAX_AREAS || old.iter().any(|rule| is_lost(&rule)) {
        return Err(OfficeError::Misfit);
    }
    let is_same = planned.iter().all(|rule| rule.new.is_none())
        && planned
            .iter()
            .map(|rule| rule.id)
            .eq(old_order.into_iter().map(Some));
    Ok((!is_same).then_some(planned))
}

/// `sent` as [`rules`] would read it; refused when Excel couldn't have it, or `old` can't be changed.
fn checked(
    mut sent: RuleContent,
    old: Option<&Rule>,
    from_1904: bool,
) -> Result<RuleContent, OfficeError> {
    if old.is_some_and(|old| old.content.test.is_none()) {
        return Err(OfficeError::Misfit);
    }
    let test = sent.test.as_mut().ok_or(OfficeError::Misfit)?;
    if let Test::Compare { value, to, .. } = test {
        for value in std::iter::once(value).chain(to) {
            match value {
                Value::Date { date } => {
                    let (number, _) = serial_of(date, from_1904).ok_or(OfficeError::Misfit)?;
                    *value = Value::Number {
                        number,
                        percent: false,
                    };
                }
                Value::Number { percent, .. } => *percent = false,
                _ => {}
            }
        }
    }
    if !is_fit(test) || sent.areas.is_empty() {
        return Err(OfficeError::Misfit);
    }
    if let Test::Scale { points } = test {
        for point in points {
            point.color.make_ascii_lowercase();
        }
        // It has its colours, and lets the next rule go on.
        sent.stop = false;
        sent.look = RuleLook::default();
    } else {
        let borders = old.map(|old| old.content.look.borders.clone());
        sent.look.borders = borders.unwrap_or_default();
    }
    let colors = [&mut sent.look.color, &mut sent.look.fill];
    for color in colors.into_iter().flatten() {
        color.make_ascii_lowercase();
    }
    for area in &mut sent.areas {
        let parsed = Area::parse(area).ok_or(OfficeError::Misfit)?;
        if parsed.last.row > MAX_ROW || parsed.last.column > MAX_COLUMN {
            return Err(OfficeError::Misfit);
        }
        *area = parsed.to_string();
    }
    Ok(sent)
}

/// The rule's element, without a priority.
fn written(
    content: &RuleContent,
    base: Option<usize>,
    styles: &mut Styles,
) -> Result<String, OfficeError> {
    let areas: Option<Vec<Area>> = content.areas.iter().map(|area| Area::parse(area)).collect();
    let corner = corner(&areas.ok_or(OfficeError::Misfit)?);
    let formula = |formula: String| format!("<formula>{}</formula>", partial_escape(formula));
    let constant = |value: &Value| match value {
        Value::Number { number, .. } => number_text(*number),
        Value::Bool { bool } => bool.to_string().to_uppercase(),
        Value::Text { text } => quoted(text),
        // Turned into a number, or refused.
        _ => String::new(),
    };
    let switch = |name: &str, on: bool| match on {
        true => format!(" {name}=\"1\""),
        false => String::new(),
    };
    let (kind, more, inner) = match content.test.as_ref().ok_or(OfficeError::Misfit)? {
        Test::Compare {
            operator,
            value,
            to,
        } => {
            let name = OPERATORS.iter().find(|(own, _)| own == operator);
            let name = name.ok_or(OfficeError::Misfit)?.1;
            let values = std::iter::once(value).chain(to);
            (
                "cellIs",
                format!(" operator=\"{name}\""),
                values.map(|value| formula(constant(value))).collect(),
            )
        }
        Test::Text { part, text } => {
            let (kind, operator) = match part {
                TextPart::Contains => ("containsText", "containsText"),
                TextPart::NotContains => ("notContainsText", "notContains"),
                TextPart::Begins => ("beginsWith", "beginsWith"),
                TextPart::Ends => ("endsWith", "endsWith"),
            };
            (
                kind,
                format!(
                    " operator=\"{operator}\" text=\"{}\"",
                    escape(text.as_str())
                ),
                formula(text_formulas(*part, text, corner).swap_remove(0)),
            )
        }
        Test::Duplicate => ("duplicateValues", String::new(), String::new()),
        Test::Unique => ("uniqueValues", String::new(), String::new()),
        Test::Top {
            count,
            percent,
            lowest,
        } => (
            "top10",
            switch("percent", *percent)
                + &switch("bottom", *lowest)
                + &format!(" rank=\"{count}\""),
            String::new(),
        ),
        Test::Scale { points } => {
            let mut stops = String::new();
            let mut colors = String::new();
            for point in points {
                let kind = SCALE_POINTS.iter().find(|(at, _)| *at == point.at);
                let kind = kind.ok_or(OfficeError::Misfit)?.1;
                let value = point.value.map(|value| format!(" val=\"{value}\""));
                stops += &format!("<cfvo type=\"{kind}\"{}/>", value.unwrap_or_default());
                let color = point.color.trim_start_matches('#').to_uppercase();
                colors += &format!("<color rgb=\"FF{color}\"/>");
            }
            (
                "colorScale",
                String::new(),
                format!("<colorScale>{stops}{colors}</colorScale>"),
            )
        }
    };
    let dressing = match kind {
        "colorScale" => None,
        _ => styles.dressing_like(base, &content.look)?,
    };
    let dressing = dressing.map(|dressing| format!(" dxfId=\"{dressing}\""));
    let start = format!(
        "<cfRule type=\"{kind}\"{}{}{more}",
        dressing.unwrap_or_default(),
        switch("stopIfTrue", content.stop)
    );
    Ok(match inner.is_empty() {
        true => format!("{start}/>"),
        false => format!("{start}>{inner}</cfRule>"),
    })
}

/// The sheet `xml` with the rules `planned`, and what [`lines`] then says of it.
pub fn with_rules(xml: &str, planned: &[Planned]) -> Result<(String, Lines), OfficeError> {
    let tree = Tree::parse(xml)?;
    let (found, _) = found(&tree);
    let mut lines = Lines::new();
    let mut added = String::new();
    // What takes the place of each old rule.
    let mut replaced: Vec<Option<String>> = vec![None; found.len()];
    for (at, Planned { id, new }) in planned.iter().enumerate() {
        let priority = (at + 1).to_string();
        let numbered = |raw: &str| -> Result<String, OfficeError> {
            let end = raw.find('>').ok_or(OfficeError::Unreadable)? + 1;
            Ok(with_attribute(&raw[..end], "priority", Some(&priority))? + &raw[end..])
        };
        let old = id.and_then(|id| Some((id, found.get(id)?)));
        match (old, new) {
            (Some((id, old)), None) => {
                let raw = tree.raw(old.element);
                let start = tree.start_tag(old.element);
                let new = with_attribute(start, "priority", Some(&priority))?;
                replaced[id] = Some(match old.priority == at as i64 + 1 {
                    true => raw.to_string(),
                    false => new + &raw[start.len()..],
                });
                lines.push((old.areas.clone(), without_priority(&tree, old.element)?));
            }
            (Some((id, old)), Some((content, raw))) if areas_of(&old.areas) == content.areas => {
                replaced[id] = Some(numbered(raw)?);
                lines.push((old.areas.clone(), raw.clone()));
            }
            (_, Some((content, raw))) => {
                let areas = content.areas.join(" ");
                let raw_numbered = numbered(raw)?;
                added += &format!("<{LIST} sqref=\"{areas}\">{raw_numbered}</{LIST}>");
                lines.push((areas, raw.clone()));
            }
            (None, None) => return Err(OfficeError::Misfit),
        }
    }

    let mut written = String::with_capacity(xml.len() + added.len());
    let mut from = 0;
    let end = end_of(&tree, LIST);
    let mut put = |range: std::ops::Range<usize>, new: &str| {
        written.push_str(&xml[from..range.start]);
        written.push_str(new);
        from = range.end;
    };
    let mut is_added = false;
    let mut at = 0;
    while at < found.len() {
        let list = found[at].list;
        let count = found[at..]
            .iter()
            .take_while(|rule| std::ptr::eq(rule.list, list))
            .count();
        let own = at..at + count;
        at += count;
        if !is_added && list.range.start >= end {
            put(end..end, &added);
            is_added = true;
        }
        if replaced[own.clone()].iter().all(Option::is_none) {
            // Excel takes a list without a rule for damage.
            put(list.range.clone(), "");
            continue;
        }
        for id in own {
            let new = replaced[id].as_deref().unwrap_or_default();
            put(found[id].element.range.clone(), new);
        }
    }
    if !is_added {
        put(end..end, &added);
    }
    written.push_str(&xml[from..]);
    Ok((written, lines))
}

/// Whether the rules the sheet has are as `planned`, read as the app will get them.
pub fn are(tree: &Tree, styles: &Styles, planned: &[Planned]) -> bool {
    let (rules, _) = rules(tree, styles);
    rules.len() == planned.len()
        && rules.iter().zip(planned).all(|(rule, planned)| {
            let new = planned.new.as_ref();
            new.is_none_or(|(content, _)| rule.content == *content)
        })
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::excel::{
        model::{Edits, RuleLook, RulesChange, SheetView},
        test_files::{self, number, opened, part, sheet_xml, view, workbook_with, written, SHEET},
    };

    const LOOKS: &str = "<dxfs count=\"3\"><dxf><font><b/><color rgb=\"FF9C0006\"/></font><fill>\
        <patternFill><bgColor rgb=\"FFFFC7CE\"/></patternFill></fill></dxf><dxf><font><i/></font>\
        <border><left style=\"thin\"/></border></dxf><dxf><numFmt numFmtId=\"9\" \
        formatCode=\"0%\"/></dxf></dxfs>";

    /// A sheet with `rows` and `after` them, and the three looks for rules above.
    fn file(rows: &str, after: &str) -> Vec<u8> {
        let styles =
            test_files::styles().replace("</styleSheet>", &format!("{LOOKS}</styleSheet>"));
        workbook_with(&[
            (SHEET, &sheet_xml("", rows, after)),
            ("xl/styles.xml", &styles),
        ])
    }

    /// `A1`, `A2` and so on, each with what stands in its element: `<v>1</v>`.
    fn column(cells: &[&str]) -> String {
        let row = |(at, cell): (usize, &&str)| {
            let kind = match cell.split_once('|') {
                Some((kind, cell)) => format!(" t=\"{kind}\">{cell}"),
                None => format!(">{cell}"),
            };
            format!("<row r=\"{0}\"><c r=\"A{0}\"{kind}</c></row>", at + 1)
        };
        cells.iter().enumerate().map(row).collect()
    }

    fn numbers(numbers: &[f64]) -> String {
        let cells: Vec<String> = numbers.iter().map(|n| format!("<v>{n}</v>")).collect();
        column(&cells.iter().map(String::as_str).collect::<Vec<_>>())
    }

    fn list(areas: &str, rules: &str) -> String {
        format!("<{LIST} sqref=\"{areas}\">{rules}</{LIST}>")
    }

    fn seen(rows: &str, after: &str) -> SheetView {
        view(&file(rows, after), 0, Language::German)
    }

    /// The cells rule `id` is true of.
    fn hit(view: &SheetView, id: usize) -> Vec<&str> {
        let cells = view.cells.iter().filter(|cell| cell.rules.contains(&id));
        cells.map(|cell| cell.cell.as_str()).collect()
    }

    fn compare(operator: Operator, value: Value, to: Option<Value>) -> Test {
        Test::Compare {
            operator,
            value,
            to,
        }
    }

    fn of(number: f64) -> Value {
        Value::Number {
            number,
            percent: false,
        }
    }

    fn word(text: &str) -> Value {
        Value::Text {
            text: text.to_string(),
        }
    }

    fn content(area: &str, test: Test) -> RuleContent {
        RuleContent {
            areas: vec![area.to_string()],
            test: Some(test),
            stop: false,
            look: RuleLook {
                bold: Some(true),
                fill: Some("#ffff00".to_string()),
                ..RuleLook::default()
            },
        }
    }

    fn kept(id: usize) -> RuleEntry {
        RuleEntry {
            id: Some(id),
            content: None,
        }
    }

    fn new(content: RuleContent) -> RuleEntry {
        RuleEntry {
            id: None,
            content: Some(content),
        }
    }

    fn save(file: &[u8], rules: Vec<RuleEntry>) -> Result<Vec<u8>, OfficeError> {
        let edits = Edits {
            rules: vec![RulesChange { sheet: 0, rules }],
            ..Edits::default()
        };
        written(file, edits)
    }

    fn xml(file: &[u8], name: &str) -> String {
        String::from_utf8(part(file, name)).unwrap()
    }

    /// The cells of a sheet with `rows`, and whether empty ones, that `test` is true of once saved.
    fn found_by(rows: &str, test: Test) -> (Vec<String>, bool) {
        let saved = save(&file(rows, ""), vec![new(content("A1:B20", test))]).unwrap();
        let view = view(&saved, 0, Language::German);
        assert_eq!(view.rules.len(), 1);
        assert_eq!(view.rules[0].hidden, None);
        let cells = hit(&view, 0).into_iter().map(str::to_string).collect();
        (cells, view.rules[0].fits_empty)
    }

    fn cells(names: &[&str], fits_empty: bool) -> (Vec<String>, bool) {
        (
            names.iter().map(|name| name.to_string()).collect(),
            fits_empty,
        )
    }

    #[test]
    fn comparisons_find_what_excel_finds() {
        // 5, 10, 0.1 + 0.2, a text, TRUE, an error, and an empty cell with a look.
        let rows = column(&[
            "<v>5</v>",
            "<v>10</v>",
            "<v>0.30000000000000004</v>",
            "str|<v>Offen</v>",
            "b|<v>1</v>",
            "e|<v>#N/A</v>",
        ]);
        let found = |operator, value, to| found_by(&rows, compare(operator, value, to));
        use Operator::*;
        assert_eq!(found(Less, of(5.0), None), cells(&["A3"], true));
        assert_eq!(
            found(LessOrEqual, of(5.0), None),
            cells(&["A1", "A3"], true)
        );
        assert_eq!(found(Equal, of(0.3), None), cells(&["A3"], false));
        assert_eq!(found(Equal, of(0.0), None), cells(&[], true));
        // Texts and TRUE come after every number; an error is never anything.
        assert_eq!(
            found(Greater, of(5.0), None),
            cells(&["A2", "A4", "A5"], false)
        );
        assert_eq!(
            found(GreaterOrEqual, of(5.0), None),
            cells(&["A1", "A2", "A4", "A5"], false)
        );
        assert_eq!(
            found(NotEqual, of(5.0), None),
            cells(&["A2", "A3", "A4", "A5"], true)
        );
        assert_eq!(
            found(Between, of(5.0), Some(of(10.0))),
            cells(&["A1", "A2"], false)
        );
        assert_eq!(
            found(NotBetween, of(5.0), Some(of(10.0))),
            cells(&["A3", "A4", "A5"], true)
        );
        assert_eq!(found(Equal, word("oFFEN"), None), cells(&["A4"], false));
        assert_eq!(
            found(NotEqual, word("offen"), None),
            cells(&["A1", "A2", "A3", "A5"], true)
        );
        assert_eq!(
            found(Equal, Value::Bool { bool: true }, None),
            cells(&["A5"], false)
        );
        assert_eq!(found(Equal, word(""), None), cells(&[], true));
    }

    #[test]
    fn texts_are_found_in_any_case_and_in_numbers() {
        let rows = column(&[
            "str|<v>Rechnung OFFEN</v>",
            "str|<v>offen seit Mai</v>",
            "<v>1.5</v>",
            "e|<v>#N/A</v>",
            "b|<v>1</v>",
        ]);
        let found = |part, text: &str| {
            let text = text.to_string();
            found_by(&rows, Test::Text { part, text })
        };
        assert_eq!(
            found(TextPart::Contains, "Offen"),
            cells(&["A1", "A2"], false)
        );
        assert_eq!(found(TextPart::Contains, "1,5"), cells(&["A3"], false));
        assert_eq!(found(TextPart::Begins, "offen"), cells(&["A2"], false));
        assert_eq!(found(TextPart::Ends, "offen"), cells(&["A1"], false));
        assert_eq!(found(TextPart::Begins, "wahr"), cells(&["A5"], false));
        assert_eq!(
            found(TextPart::NotContains, "offen"),
            cells(&["A3", "A4", "A5"], true)
        );
        assert_eq!(
            found(TextPart::Begins, "of*"),
            cells(&[], false),
            "no wildcard"
        );
    }

    #[test]
    fn duplicates_highest_and_lowest_are_found() {
        let rows = column(&[
            "<v>7</v>",
            "str|<v>a</v>",
            "<v>7</v>",
            "str|<v>A</v>",
            "<v>3</v>",
            "str|<v></v>",
            "str|<v></v>",
            "<v>9</v>",
        ]);
        assert_eq!(
            found_by(&rows, Test::Duplicate),
            cells(&["A1", "A2", "A3", "A4"], false)
        );
        assert_eq!(found_by(&rows, Test::Unique), cells(&["A5", "A8"], false));
        let top = |count, percent, lowest| {
            let test = Test::Top {
                count,
                percent,
                lowest,
            };
            found_by(&rows, test).0
        };
        assert_eq!(top(1, false, false), ["A8"]);
        assert_eq!(
            top(2, false, false),
            ["A1", "A3", "A8"],
            "a tie for the second place"
        );
        assert_eq!(top(1, false, true), ["A5"]);
        assert_eq!(top(100, false, true), ["A1", "A3", "A5", "A8"]);
        assert_eq!(top(10, true, false), ["A8"], "at least one");
        assert_eq!(top(50, true, true), ["A1", "A3", "A5"]);
        let none = column(&["str|<v>a</v>"]);
        let test = Test::Top {
            count: 3,
            percent: false,
            lowest: false,
        };
        assert_eq!(found_by(&none, test).0, [""; 0]);
    }

    #[test]
    fn a_scale_colours_numbers_by_where_they_lie() {
        let point = |at, value, color: &str| ScalePoint {
            at,
            value,
            color: color.to_string(),
        };
        let colors = |rows: &str, points| {
            let rule = content("A1:A20", Test::Scale { points });
            let saved = save(&file(rows, ""), vec![new(rule)]).unwrap();
            let view = view(&saved, 0, Language::German);
            assert_eq!(view.rules[0].content.look, RuleLook::default());
            let color = |cell: &crate::excel::model::Cell| {
                let scale = cell.scales.first();
                scale.map_or(String::new(), |(_, color)| color.clone())
            };
            view.cells.iter().map(color).collect::<Vec<_>>()
        };
        let two = vec![
            point(ScaleAt::Lowest, None, "#000000"),
            point(ScaleAt::Highest, None, "#FF6400"),
        ];
        let rows = column(&["<v>0</v>", "<v>5</v>", "<v>10</v>", "str|<v>a</v>"]);
        assert_eq!(
            colors(&rows, two.clone()),
            ["#000000", "#803200", "#ff6400", ""]
        );
        assert_eq!(colors(&numbers(&[4.0, 4.0]), two), ["#000000", "#000000"]);
        let three = |at, value| {
            vec![
                point(ScaleAt::Number, Some(1.0), "#000000"),
                point(at, Some(value), "#0000c8"),
                point(ScaleAt::Highest, None, "#c800c8"),
            ]
        };
        // The median of 0, 1, 2 and 10 is 1.5; half the way is 5.
        let rows = numbers(&[0.0, 1.0, 2.0, 10.0]);
        assert_eq!(
            colors(&rows, three(ScaleAt::Percentile, 50.0)),
            ["#000000", "#000000", "#0c00c8", "#c800c8"]
        );
        assert_eq!(
            colors(&rows, three(ScaleAt::Percent, 50.0)),
            ["#000000", "#000000", "#000032", "#c800c8"]
        );
    }

    #[test]
    fn rules_are_listed_by_priority_with_what_isnt_offered() {
        let after = list(
            "A1:A2 C1",
            "<cfRule type=\"cellIs\" dxfId=\"0\" priority=\"4\" stopIfTrue=\"1\" operator=\"greaterThan\">\
             <formula>1</formula></cfRule><cfRule type=\"expression\" dxfId=\"1\" priority=\"2\">\
             <formula>A1=B1</formula></cfRule>",
        ) + &list(
            "B1",
            "<cfRule type=\"cellIs\" dxfId=\"0\" priority=\"3\" operator=\"equal\"><formula>$C$1</formula>\
             </cfRule><cfRule type=\"duplicateValues\" dxfId=\"2\" priority=\"5\"/>\
             <cfRule type=\"containsText\" dxfId=\"1\" priority=\"6\" operator=\"containsText\" text=\"a?\">\
             <formula>NOT(ISERROR(SEARCH(\"a?\",B1)))</formula></cfRule>\
             <cfRule type=\"beginsWith\" dxfId=\"1\" priority=\"7\" operator=\"beginsWith\" text=\"ab\">\
             <formula>LEFT(B1,2)=\"ab\"</formula></cfRule>\
             <cfRule type=\"dataBar\" priority=\"8\"/>",
        ) + "<extLst><ext xmlns:x14=\"y\"><x14:conditionalFormattings><x14:conditionalFormatting>\
             <x14:cfRule type=\"iconSet\" priority=\"1\"/><x14:cfRule type=\"dataBar\" id=\"{1}\"/>\
             <xm:sqref>B7:B9</xm:sqref></x14:conditionalFormatting></x14:conditionalFormattings></ext></extLst>";
        let view = seen(&numbers(&[1.0, 2.0]), &after);
        let listed: Vec<_> = view
            .rules
            .iter()
            .map(|rule| (rule.id, rule.content.test.is_some(), rule.hidden))
            .collect();
        let unknown = Some(Hidden::Unknown);
        assert_eq!(
            listed,
            [
                (7, false, unknown),
                (1, false, unknown),
                (2, false, unknown),
                (0, true, None),
                (3, false, unknown),
                (4, false, unknown),
                (5, true, None),
                (6, false, unknown),
            ]
        );
        assert!(!view.rules_locked);
        assert_eq!(view.rules[0].content.areas, ["B7:B9"]);
        let first = &view.rules[3].content;
        assert_eq!(first.areas, ["A1:A2", "C1"]);
        assert!(first.stop);
        assert_eq!(first.look.bold, Some(true));
        assert_eq!(first.look.color.as_deref(), Some("#9c0006"));
        assert_eq!(first.look.fill.as_deref(), Some("#ffc7ce"));
        assert_eq!(hit(&view, 0), ["A2"]);
        assert!(view.rules[6].content.look.borders.left.is_some());
    }

    #[test]
    fn dates_and_percentages_show_as_their_cells_do() {
        let rows = "<row r=\"1\"><c r=\"A1\" s=\"2\"><v>46380</v></c><c r=\"B1\" s=\"5\"><v>0.5</v></c></row>";
        let rule = |priority: u32, value: &str| {
            format!(
                "<cfRule type=\"cellIs\" dxfId=\"0\" priority=\"{priority}\" operator=\"equal\">\
                 <formula>{value}</formula></cfRule>"
            )
        };
        let after = list("A1:A9", &rule(1, "46380")) + &list("B1", &rule(2, "0.5"));
        let before = file(rows, &after);
        let values: Vec<_> = view(&before, 0, Language::German)
            .rules
            .into_iter()
            .map(|rule| match rule.content.test {
                Some(Test::Compare { value, .. }) => value,
                other => panic!("{other:?}"),
            })
            .collect();
        let date = |date: &str| Value::Date {
            date: date.to_string(),
        };
        let half = Value::Number {
            number: 0.5,
            percent: true,
        };
        assert_eq!(values, [date("2026-12-24"), half]);
        let later = content("A1:A9", compare(Operator::Less, date("2026-12-25"), None));
        let saved = save(&before, vec![new(later), kept(0), kept(1)]).unwrap();
        assert!(xml(&saved, SHEET).contains("<formula>46381</formula>"));
        let view = view(&saved, 0, Language::German);
        assert_eq!(hit(&view, view.rules[0].id), ["A1"]);
    }

    #[test]
    fn a_result_not_worked_out_decides_nothing() {
        let rows = "<row r=\"1\"><c r=\"A1\"><v>5</v></c><c r=\"B1\"><f>A1</f></c><c r=\"C1\"><v>5</v></c></row>";
        let after = list(
            "A1:C1",
            "<cfRule type=\"cellIs\" dxfId=\"0\" priority=\"1\" operator=\"lessThan\"><formula>9</formula>\
             </cfRule><cfRule type=\"duplicateValues\" dxfId=\"1\" priority=\"2\"/>",
        );
        let view = seen(rows, &after);
        assert_eq!(hit(&view, 0), ["A1", "C1"]);
        assert_eq!(view.rules[1].hidden, Some(Hidden::Outdated));
        assert_eq!(hit(&view, 1), [""; 0]);
        assert!(
            view.rules[1].content.test.is_some(),
            "it can still be changed"
        );
    }

    #[test]
    fn overlapping_areas_count_a_cell_once() {
        let after = list(
            "A1:A2 A2:A3",
            "<cfRule type=\"uniqueValues\" dxfId=\"0\" priority=\"1\"/>",
        );
        assert_eq!(hit(&seen(&numbers(&[1.0, 2.0, 1.0]), &after), 0), ["A2"]);
    }

    #[test]
    fn rules_are_added_changed_moved_and_deleted() {
        let before = file(
            &numbers(&[1.0, 5.0]),
            &("<mergeCells><mergeCell ref=\"D1:E1\"/></mergeCells>".to_string()
                + &list(
                    "A1:A2",
                    "<cfRule type=\"cellIs\" dxfId=\"1\" priority=\"1\" operator=\"lessThan\">\
                     <formula>3</formula></cfRule><cfRule type=\"expression\" dxfId=\"0\" priority=\"2\">\
                     <formula>A1&gt;3</formula></cfRule>",
                )
                + &list("B1:B2", "<cfRule type=\"uniqueValues\" dxfId=\"0\" priority=\"3\"/>")
                + "<pageMargins left=\"1\"/>"),
        );
        let mut changed = content("A1:A2", compare(Operator::Greater, of(4.0), None));
        changed.look = RuleLook {
            italic: Some(true),
            color: Some("#FF0000".to_string()),
            ..RuleLook::default()
        };
        let changed = RuleEntry {
            id: Some(0),
            content: Some(changed),
        };
        let added = content("C1:C4", Test::Duplicate);
        let saved = save(&before, vec![kept(1), new(added), changed]).unwrap();
        let sheet = xml(&saved, SHEET);
        assert!(
            sheet.contains(
                "<conditionalFormatting sqref=\"A1:A2\"><cfRule type=\"cellIs\" dxfId=\"4\" \
                 operator=\"greaterThan\" priority=\"3\"><formula>4</formula></cfRule>\
                 <cfRule type=\"expression\" dxfId=\"0\" priority=\"1\"><formula>A1&gt;3</formula></cfRule>\
                 </conditionalFormatting><conditionalFormatting sqref=\"C1:C4\"><cfRule \
                 type=\"duplicateValues\" dxfId=\"3\" priority=\"2\"/></conditionalFormatting>\
                 <pageMargins left=\"1\"/>"
            ),
            "{sheet}"
        );
        assert!(!sheet.contains("B1:B2"), "its last rule is gone");
        let styles = xml(&saved, "xl/styles.xml");
        assert!(styles.contains("<dxfs count=\"5\">"), "{styles}");
        assert!(styles.contains(&LOOKS["<dxfs count=\"3\">".len()..LOOKS.len() - 7]));
        let view = view(&saved, 0, Language::German);
        let last = &view.rules[2];
        assert!(last.content.look.borders.left.is_some(), "kept");
        assert_eq!(last.content.look.color.as_deref(), Some("#ff0000"));
        assert_eq!(hit(&view, last.id), ["A2"]);

        // Two rules with one look name the same.
        let same = || new(content("F1", Test::Unique));
        let twice = save(&file("", ""), vec![same(), same()]).unwrap();
        assert!(xml(&twice, "xl/styles.xml").contains("<dxfs count=\"4\">"));
        assert_eq!(xml(&twice, SHEET).matches("dxfId=\"3\"").count(), 2);
    }

    #[test]
    fn a_list_as_it_was_changes_nothing() {
        let after = list(
            "A1:A2",
            "<cfRule type=\"uniqueValues\" dxfId=\"0\" priority=\"7\"/>\
             <cfRule type=\"expression\" priority=\"3\"><formula>TRUE</formula></cfRule>",
        );
        let before = file(&numbers(&[1.0]), &after);
        let (mut package, mut book) = opened(&before).unwrap();
        let rules = view(&before, 0, Language::German).rules;
        let sent = rules.into_iter().map(|rule| RuleEntry {
            id: Some(rule.id),
            content: rule.content.test.is_some().then_some(rule.content),
        });
        let edits = Edits {
            rules: vec![RulesChange {
                sheet: 0,
                rules: sent.collect(),
            }],
            ..Edits::default()
        };
        let patch = crate::excel::patch::patch(&mut package, &mut book, edits).unwrap();
        assert!(patch.changes.is_empty());
        // Another save leaves the rules alone.
        let saved = written(&before, vec![number("A1", 2.0)]).unwrap();
        assert!(xml(&saved, SHEET).contains(&after));
    }

    #[test]
    fn deleting_the_last_rule_leaves_no_empty_list() {
        let after = list(
            "A1",
            "<cfRule type=\"uniqueValues\" dxfId=\"0\" priority=\"1\"/>",
        );
        let saved = save(&file("", &after), Vec::new()).unwrap();
        assert!(!xml(&saved, SHEET).contains(LIST));
    }

    #[test]
    fn lists_excel_or_the_app_couldnt_mean_are_refused() {
        let unknown = "<cfRule type=\"expression\" priority=\"1\"><formula>A1</formula></cfRule>";
        let known = "<cfRule type=\"uniqueValues\" dxfId=\"0\" priority=\"2\"/>";
        let before = file("", &list("A1", &format!("{unknown}{known}")));
        let misfit = Err(OfficeError::Misfit);
        let refused = |rules| save(&before, rules).map(|_| ());
        assert_eq!(
            refused(vec![kept(1)]),
            misfit,
            "the app can't delete it unseen"
        );
        assert_eq!(refused(vec![kept(0), kept(0)]), misfit);
        assert_eq!(refused(vec![kept(0), kept(5)]), misfit);
        assert_eq!(refused(vec![kept(0), RuleEntry::default()]), misfit);
        let mut hidden = content("A1", Test::Unique);
        let changes_it = RuleEntry {
            id: Some(0),
            content: Some(hidden.clone()),
        };
        assert_eq!(refused(vec![changes_it]), misfit);
        assert_eq!(refused(vec![kept(0)]), Ok(()));
        assert_eq!(refused(vec![kept(1), kept(0)]), Ok(()), "but it moves");

        hidden.look.fill = Some("red".to_string());
        let mut nowhere = content("A1", Test::Unique);
        nowhere.areas.clear();
        let mut beyond = nowhere.clone();
        beyond.areas.push("A1:A1048577".to_string());
        let mut nothing = content("A1", Test::Unique);
        nothing.test = None;
        for wrong in [hidden, nowhere, beyond, nothing] {
            assert_eq!(refused(vec![kept(0), new(wrong)]), misfit);
        }
        let text = |part, text: &str| Test::Text {
            part,
            text: text.to_string(),
        };
        let top = |count, percent| Test::Top {
            count,
            percent,
            lowest: false,
        };
        let point = |at, value| ScalePoint {
            at,
            value,
            color: "#000000".to_string(),
        };
        let lowest = point(ScaleAt::Lowest, None);
        for wrong in [
            compare(Operator::Between, of(2.0), Some(of(1.0))),
            compare(Operator::Between, of(2.0), None),
            compare(Operator::Less, of(2.0), Some(of(3.0))),
            compare(Operator::Less, of(f64::INFINITY), None),
            compare(Operator::Less, word("a"), None),
            compare(Operator::Equal, Value::Empty, None),
            text(TextPart::Contains, "a*"),
            text(TextPart::Contains, ""),
            text(TextPart::Begins, "a\nb"),
            text(TextPart::Ends, &"a".repeat(MAX_TEXT + 1)),
            top(0, false),
            top(1_001, false),
            top(101, true),
            Test::Scale {
                points: vec![lowest.clone()],
            },
            Test::Scale {
                points: vec![lowest.clone(), lowest.clone()],
            },
            Test::Scale {
                points: vec![lowest.clone(), point(ScaleAt::Percent, Some(101.0))],
            },
            Test::Scale {
                points: vec![lowest, point(ScaleAt::Number, None)],
            },
        ] {
            let sent = vec![kept(0), new(content("A1", wrong.clone()))];
            assert_eq!(refused(sent), misfit, "{wrong:?}");
        }
    }

    #[test]
    fn rules_of_a_pivot_table_can_only_be_read() {
        let rule = "<cfRule type=\"uniqueValues\" dxfId=\"0\" priority=\"1\"/>";
        let after = list("A1", rule).replace(" sqref", " pivot=\"1\" sqref");
        let before = file(&numbers(&[1.0]), &after);
        let view = view(&before, 0, Language::German);
        assert!(view.rules_locked);
        assert_eq!(hit(&view, 0), ["A1"]);
        assert_eq!(save(&before, Vec::new()).err(), Some(OfficeError::Misfit));
    }

    #[test]
    fn a_file_with_far_too_many_rules_answers_quickly() {
        let rows: String = (1..=2_000)
            .map(|row| format!("<row r=\"{row}\">{}</row>", "<c><v>1</v></c>".repeat(10)))
            .collect();
        let rule = |priority: usize| {
            format!("<cfRule type=\"duplicateValues\" dxfId=\"0\" priority=\"{priority}\"/>")
        };
        let rules: String = (1..=5_000).map(rule).collect();
        let start = Instant::now();
        let view = seen(&rows, &list("A1:J2000", &rules));
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
        assert!(view.rules_locked);
        assert_eq!(view.rules.len(), MAX_RULES);
        assert_eq!(view.rules[0].hidden, None);
        assert_eq!(view.rules[MAX_RULES - 1].hidden, Some(Hidden::TooMany));
    }
}
