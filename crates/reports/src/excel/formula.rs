//! Formulas as Excel files hold them: English function names, commas between arguments, no `=` in
//! front. Nothing is calculated; what one refers to is found, moved, and checked.

use std::ops::Range;

use super::address::{column_name, column_of, row_of, Area, Place, MAX_COLUMN, MAX_ROW};

/// Excel's own limits.
const MAX_LENGTH: usize = 8_192;
const MAX_TEXT: usize = 255;
const MAX_NESTING: usize = 64;

/// Functions whose name in a file differs from the one shown: without this prefix Excel doesn't
/// know them.
const PREFIX: &str = "_xlfn.";
const PREFIXED: [&str; 14] = [
    "CONCAT",
    "DAYS",
    "IFNA",
    "IFS",
    "ISOWEEKNUM",
    "MAXIFS",
    "MINIFS",
    "NUMBERVALUE",
    "SWITCH",
    "TEXTAFTER",
    "TEXTBEFORE",
    "TEXTJOIN",
    "XLOOKUP",
    "XMATCH",
];

const ERRORS: [&str; 10] = [
    "#REF!",
    "#N/A",
    "#DIV/0!",
    "#VALUE!",
    "#NAME?",
    "#NUM!",
    "#NULL!",
    "#SPILL!",
    "#CALC!",
    "#GETTING_DATA",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Number,
    Text,
    Error,
    /// A cell, a column, a name, a function or a sheet, by what stands beside it.
    Word,
    /// A sheet's name in quotes.
    Quoted,
    /// `[…]`: a table's column, or another file.
    Bracket,
    Operator,
    Percent,
    Hash,
    At,
    Open,
    Close,
    BraceOpen,
    BraceClose,
    Comma,
    Semicolon,
    Colon,
    Bang,
    Space,
}

#[derive(Debug, Clone)]
struct Token {
    kind: Kind,
    range: Range<usize>,
}

/// `None` for a text or a bracket that doesn't end, or a character no formula has.
fn tokens(formula: &str) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut at = 0;
    while let Some(first) = formula[at..].chars().next() {
        let rest = &formula[at..];
        let (kind, length) = match first {
            '"' => (Kind::Text, quoted_length(rest, '"')?),
            '\'' => (Kind::Quoted, quoted_length(rest, '\'')?),
            '[' => (Kind::Bracket, bracket_length(rest)?),
            '#' => match ERRORS.iter().find(|error| rest.starts_with(**error)) {
                Some(error) => (Kind::Error, error.len()),
                None => (Kind::Hash, 1),
            },
            '<' if rest.starts_with("<>") || rest.starts_with("<=") => (Kind::Operator, 2),
            '>' if rest.starts_with(">=") => (Kind::Operator, 2),
            '+' | '-' | '*' | '/' | '^' | '&' | '=' | '<' | '>' => (Kind::Operator, 1),
            '%' => (Kind::Percent, 1),
            '@' => (Kind::At, 1),
            '(' => (Kind::Open, 1),
            ')' => (Kind::Close, 1),
            '{' => (Kind::BraceOpen, 1),
            '}' => (Kind::BraceClose, 1),
            ',' => (Kind::Comma, 1),
            ';' => (Kind::Semicolon, 1),
            ':' => (Kind::Colon, 1),
            '!' => (Kind::Bang, 1),
            ' ' | '\n' | '\r' | '\t' => (
                Kind::Space,
                rest.len() - rest.trim_start_matches([' ', '\n', '\r', '\t']).len(),
            ),
            '0'..='9' | '.' => (Kind::Number, number_length(rest)),
            c if is_word(c) => (Kind::Word, rest.find(|c| !is_word(c)).unwrap_or(rest.len())),
            _ => return None,
        };
        tokens.push(Token {
            kind,
            range: at..at + length,
        });
        at += length;
    }
    Some(tokens)
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '.' | '$' | '\\' | '?')
}

/// Of the text in `quote`s that `rest` starts with; a doubled quote stands for one.
fn quoted_length(rest: &str, quote: char) -> Option<usize> {
    let mut characters = rest.char_indices().skip(1).peekable();
    while let Some((at, c)) = characters.next() {
        if c == quote && characters.next_if(|(_, next)| *next == quote).is_none() {
            return Some(at + 1);
        }
    }
    None
}

fn bracket_length(rest: &str) -> Option<usize> {
    let mut depth = 0;
    let mut characters = rest.char_indices();
    while let Some((at, c)) = characters.next() {
        match c {
            // Escapes the next one in a column's name.
            '\'' => {
                characters.next();
            }
            '[' => depth += 1,
            ']' if depth == 1 => return Some(at + 1),
            ']' => depth -= 1,
            _ => {}
        }
    }
    None
}

fn number_length(rest: &str) -> usize {
    let digits = |from: usize| {
        rest[from..]
            .find(|c: char| !c.is_ascii_digit())
            .map_or(rest.len(), |length| from + length)
    };
    let mut end = digits(0);
    if rest[end..].starts_with('.') {
        end = digits(end + 1);
    }
    if rest[end..].starts_with(['e', 'E']) {
        let sign = usize::from(rest[end + 1..].starts_with(['+', '-']));
        let exponent = digits(end + 1 + sign);
        if exponent > end + 1 + sign {
            end = exponent;
        }
    }
    end
}

/// One end of a reference: a cell, a whole column or a whole row, each with whether `$` holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct End {
    column: Option<(u32, bool)>,
    row: Option<(u32, bool)>,
}

fn end_of(word: &str) -> Option<End> {
    let (column_held, rest) = match word.strip_prefix('$') {
        Some(rest) => (true, rest),
        None => (false, word),
    };
    let letters = rest
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(rest.len());
    let (letters, rest) = rest.split_at(letters);
    if letters.is_empty() {
        let row = (row_of(rest).filter(|_| !rest.is_empty())?, column_held);
        return Some(End {
            column: None,
            row: Some(row),
        });
    }
    let column = Some((column_of(letters)?, column_held));
    if rest.is_empty() {
        return Some(End { column, row: None });
    }
    let (row_held, digits) = match rest.strip_prefix('$') {
        Some(digits) => (true, digits),
        None => (false, rest),
    };
    let row = row_of(digits).filter(|_| !digits.is_empty())?;
    Some(End {
        column,
        row: Some((row, row_held)),
    })
}

impl End {
    fn is_cell(&self) -> bool {
        self.column.is_some() && self.row.is_some()
    }

    fn moved(&self, rows: i64, columns: i64) -> String {
        // Past an edge Excel goes on at the other one.
        let shifted = |value: u32, by: i64, held: bool, most: u32| match held {
            true => value,
            false => ((i64::from(value) - 1 + by).rem_euclid(i64::from(most)) + 1) as u32,
        };
        let dollar = |held: bool| if held { "$" } else { "" };
        let mut text = String::new();
        if let Some((column, held)) = self.column {
            text += dollar(held);
            text += &column_name(shifted(column, columns, held, MAX_COLUMN));
        }
        if let Some((row, held)) = self.row {
            text += dollar(held);
            text += &shifted(row, rows, held, MAX_ROW).to_string();
        }
        text
    }
}

/// A reference in a formula, in one or two tokens around a colon.
struct Reference {
    /// The tokens it takes up.
    tokens: Range<usize>,
    first: End,
    last: End,
}

impl Reference {
    fn area(&self) -> Area {
        let corner = |end: &End, row: u32, column: u32| Place {
            row: end.row.map_or(row, |(row, _)| row),
            column: end.column.map_or(column, |(column, _)| column),
        };
        Area::between(
            corner(&self.first, 1, 1),
            corner(&self.last, MAX_ROW, MAX_COLUMN),
        )
    }
}

struct Formula<'a> {
    text: &'a str,
    tokens: Vec<Token>,
}

impl<'a> Formula<'a> {
    fn read(text: &'a str) -> Option<Formula<'a>> {
        Some(Formula {
            text,
            tokens: tokens(text)?,
        })
    }

    fn kind(&self, at: usize) -> Option<Kind> {
        self.tokens.get(at).map(|token| token.kind)
    }

    fn word(&self, at: usize) -> &'a str {
        &self.text[self.tokens[at].range.clone()]
    }

    /// The reference that starts with the token `at`.
    fn reference(&self, at: usize) -> Option<Reference> {
        let end = |at: usize| match self.kind(at)? {
            // `LOG10(` is a function, and `A1!` a sheet.
            Kind::Word if matches!(self.kind(at + 1), Some(Kind::Open | Kind::Bang)) => None,
            Kind::Word | Kind::Number => end_of(self.word(at)),
            _ => None,
        };
        let first = end(at)?;
        if self.kind(at + 1) == Some(Kind::Colon) {
            if let Some(last) = end(at + 2) {
                let alike = first.column.is_some() == last.column.is_some()
                    && first.row.is_some() == last.row.is_some();
                if alike {
                    return Some(Reference {
                        tokens: at..at + 3,
                        first,
                        last,
                    });
                }
            }
        }
        first.is_cell().then_some(Reference {
            tokens: at..at + 1,
            first,
            last: first,
        })
    }

    /// The sheet the token `at` names in front of its `!`.
    fn sheet(&self, at: usize) -> Option<String> {
        if self.kind(at + 1) != Some(Kind::Bang) {
            return None;
        }
        let word = self.word(at);
        match self.kind(at)? {
            Kind::Word => Some(word.to_string()),
            Kind::Quoted => Some(word[1..word.len() - 1].replace("''", "'")),
            _ => None,
        }
    }
}

/// What a formula's result comes from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Needs {
    /// Areas with the name of their sheet; `None` for the formula's own.
    pub areas: Vec<(Option<String>, Area)>,
    /// It may need more than these: a name, a table, another file, or cells worked out on the way.
    pub unsure: bool,
}

pub fn needs(formula: &str) -> Needs {
    let mut needs = Needs::default();
    let Some(formula) = Formula::read(formula) else {
        needs.unsure = true;
        return needs;
    };
    let mut at = 0;
    let mut sheet = None;
    while let Some(kind) = formula.kind(at) {
        if let Some(name) = formula.sheet(at) {
            // `'[Other.xlsx]Sheet'`, or the last of several sheets, as in `One:Three!A1`.
            let several = at > 0 && formula.kind(at - 1) == Some(Kind::Colon);
            needs.unsure |= name.contains(['[', ':']) || several;
            sheet = Some(name);
            at += 2;
            continue;
        }
        if let Some(reference) = formula.reference(at) {
            needs.areas.push((sheet.take(), reference.area()));
            at = reference.tokens.end;
            continue;
        }
        sheet = None;
        match kind {
            Kind::Word => {
                let word = formula.word(at).to_ascii_uppercase();
                needs.unsure |= match formula.kind(at + 1) {
                    Some(Kind::Open) => matches!(word.as_str(), "INDIRECT" | "OFFSET"),
                    _ => !matches!(word.as_str(), "TRUE" | "FALSE"),
                };
            }
            Kind::Bracket | Kind::Hash => needs.unsure = true,
            _ => {}
        }
        at += 1;
    }
    needs
}

/// `formula` as it reads `rows` further down and `columns` further right, as filling it there does.
pub fn moved(formula: &str, rows: i64, columns: i64) -> String {
    let Some(read) = Formula::read(formula) else {
        return formula.to_string();
    };
    let mut text = String::with_capacity(formula.len());
    let mut at = 0;
    while at < read.tokens.len() {
        match read.reference(at) {
            Some(reference) => {
                text += &reference.first.moved(rows, columns);
                if reference.tokens.len() > 1 {
                    text.push(':');
                    text += &reference.last.moved(rows, columns);
                }
                at = reference.tokens.end;
            }
            None => {
                text += read.word(at);
                at += 1;
            }
        }
    }
    text
}

/// What the formulas of a workbook can name.
pub struct Names {
    pub sheets: Vec<String>,
    pub tables: Vec<String>,
}

/// `formula`, as a user typed it without its `=`, as a file holds it; `None` for one Excel would
/// take for damage: it then deletes the formula on opening the file.
pub fn checked(formula: &str, names: &Names) -> Option<String> {
    let formula = formula.trim();
    if formula.encode_utf16().count() > MAX_LENGTH {
        return None;
    }
    let read = Formula::read(formula)?;
    let mut check = Check {
        formula: &read,
        names,
        at: 0,
        depth: 0,
    };
    check.expression()?;
    if check.at < read.tokens.len() {
        return None;
    }
    let mut text = String::with_capacity(formula.len());
    for (at, _) in read.tokens.iter().enumerate() {
        let word = read.word(at);
        let is_function = read.kind(at + 1) == Some(Kind::Open);
        if is_function && PREFIXED.contains(&word.to_ascii_uppercase().as_str()) {
            text += PREFIX;
        }
        text += word;
    }
    Some(text)
}

/// Goes through a formula's grammar; each step answers whether what it read can be a reference,
/// and `None` at what doesn't belong there.
struct Check<'f, 'a> {
    formula: &'f Formula<'a>,
    names: &'f Names,
    at: usize,
    depth: usize,
}

impl Check<'_, '_> {
    fn peek(&self) -> Option<Kind> {
        self.formula.kind(self.at)
    }

    fn take(&mut self, kind: Kind) -> bool {
        let is_next = self.peek() == Some(kind);
        self.at += usize::from(is_next);
        is_next
    }

    fn expression(&mut self) -> Option<bool> {
        self.depth += 1;
        if self.depth > MAX_NESTING {
            return None;
        }
        let mut reference = self.operand()?;
        loop {
            let spaced = self.take(Kind::Space);
            match self.peek() {
                Some(Kind::Percent) => {
                    self.at += 1;
                    reference = false;
                }
                Some(Kind::Hash) if reference => self.at += 1,
                Some(Kind::Colon) if reference => {
                    self.at += 1;
                    self.take(Kind::Space);
                    self.primary()?.then_some(())?;
                }
                Some(Kind::Operator) => {
                    self.at += 1;
                    self.operand()?;
                    reference = false;
                }
                // Between two references a space means what they share.
                Some(Kind::Word | Kind::Quoted | Kind::Open) if spaced && reference => {
                    self.primary()?.then_some(())?;
                }
                _ => break,
            }
        }
        self.depth -= 1;
        Some(reference)
    }

    fn operand(&mut self) -> Option<bool> {
        loop {
            match self.peek()? {
                Kind::Space | Kind::At => self.at += 1,
                Kind::Operator if matches!(self.formula.word(self.at), "+" | "-") => self.at += 1,
                _ => return self.primary(),
            }
        }
    }

    fn primary(&mut self) -> Option<bool> {
        if let Some(sheet) = self.formula.sheet(self.at) {
            if !is_among(&sheet, &self.names.sheets) {
                return None;
            }
            self.at += 2;
            return matches!(self.peek()?, Kind::Word | Kind::Number | Kind::Error)
                .then(|| self.primary())?;
        }
        if let Some(reference) = self.formula.reference(self.at) {
            self.at = reference.tokens.end;
            return Some(true);
        }
        let word = self.formula.word(self.at);
        let kind = self.peek()?;
        self.at += 1;
        match kind {
            Kind::Number => word.parse::<f64>().ok().map(|_| false),
            Kind::Text => {
                (word[1..word.len() - 1].encode_utf16().count() <= MAX_TEXT).then_some(false)
            }
            Kind::Error => Some(true),
            Kind::Word if self.take(Kind::Open) => self.arguments(),
            Kind::Word if self.take(Kind::Bracket) => {
                is_among(word, &self.names.tables).then_some(true)
            }
            Kind::Word => {
                let starts_well = !word.starts_with(['$', '?']) && !word.contains('$');
                starts_well.then_some(true)
            }
            Kind::Open => {
                self.expression()?;
                while self.take(Kind::Comma) {
                    self.expression()?;
                }
                self.take(Kind::Close).then_some(true)
            }
            Kind::BraceOpen => self.array(),
            _ => None,
        }
    }

    fn arguments(&mut self) -> Option<bool> {
        loop {
            self.take(Kind::Space);
            match self.peek()? {
                Kind::Close => {
                    self.at += 1;
                    return Some(true);
                }
                Kind::Comma => self.at += 1,
                _ => {
                    self.expression()?;
                    if !matches!(self.peek()?, Kind::Close | Kind::Comma) {
                        return None;
                    }
                    if self.take(Kind::Comma) {
                        continue;
                    }
                }
            }
        }
    }

    /// `{1,2;3,4}`, which holds nothing but constants.
    fn array(&mut self) -> Option<bool> {
        loop {
            self.take(Kind::Space);
            if self.peek()? == Kind::Operator && matches!(self.formula.word(self.at), "+" | "-") {
                self.at += 1;
            }
            let is_constant = match self.peek()? {
                Kind::Number | Kind::Text | Kind::Error => true,
                Kind::Word => {
                    let word = self.formula.word(self.at).to_ascii_uppercase();
                    matches!(word.as_str(), "TRUE" | "FALSE")
                }
                _ => false,
            };
            if !is_constant {
                return None;
            }
            self.at += 1;
            self.take(Kind::Space);
            match self.peek()? {
                Kind::Comma | Kind::Semicolon => self.at += 1,
                Kind::BraceClose => {
                    self.at += 1;
                    return Some(false);
                }
                _ => return None,
            }
        }
    }
}

fn is_among(name: &str, names: &[String]) -> bool {
    let name = name.to_lowercase();
    names.iter().any(|known| known.to_lowercase() == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn needed(formula: &str) -> (Vec<String>, bool) {
        let needs = needs(formula);
        let areas = needs.areas.iter().map(|(sheet, area)| match sheet {
            Some(sheet) => format!("{sheet}!{area}"),
            None => area.to_string(),
        });
        (areas.collect(), needs.unsure)
    }

    #[test]
    fn what_a_formula_needs_is_found() {
        for (formula, areas, unsure) in [
            ("SUM(B2:B6)*2", vec!["B2:B6"], false),
            ("$A$1+b$2", vec!["A1", "B2"], false),
            (
                "Costs!C3-'My ''own'' costs'!C3:D4",
                vec!["Costs!C3", "My 'own' costs!C3:D4"],
                false,
            ),
            ("SUM(A:B)", vec!["A1:B1048576"], false),
            ("SUM(2:3)", vec!["A2:XFD3"], false),
            ("SUM($2:$3)", vec!["A2:XFD3"], false),
            ("\"A1\"&LOG10(C1)&\"say \"\"B2\"\"\"", vec!["C1"], false),
            ("IF(TRUE,1.5E3,2)", vec![], false),
            ("Tax*A1", vec!["A1"], true),
            ("SUM(Sales[Net])", vec![], true),
            ("OFFSET(A1,1,1)", vec!["A1"], true),
            ("indirect(\"A1\")", vec![], true),
            ("SUM(One:Three!A1)", vec!["Three!A1"], true),
            ("[1]Sheet1!A1", vec!["Sheet1!A1"], true),
            ("'[Other.xlsx]S'!A1", vec!["[Other.xlsx]S!A1"], true),
            ("A1#", vec!["A1"], true),
            ("\"never ends", vec![], true),
        ] {
            let (found, sure) = needed(formula);
            assert_eq!(
                (found, sure),
                (areas.iter().map(|a| a.to_string()).collect(), unsure),
                "{formula}"
            );
        }
    }

    #[test]
    fn a_formula_filled_down_takes_its_free_references_along() {
        for (formula, rows, columns, expected) in [
            ("B2*C2", 3, 0, "B5*C5"),
            ("B2*$C$1", 1, 1, "C3*$C$1"),
            ("$B2+B$2", 1, 1, "$B3+C$2"),
            ("SUM(B$2:B2)", 2, 0, "SUM(B$2:B4)"),
            ("SUM(A:A)+SUM(2:2)", 1, 1, "SUM(B:B)+SUM(3:3)"),
            ("'A1'!A1&\"A1\"&LOG10(A1)", 1, 0, "'A1'!A2&\"A1\"&LOG10(A2)"),
            ("Sales[A1]+Tax", 1, 1, "Sales[A1]+Tax"),
            ("A2", -2, 0, "A1048576"),
        ] {
            assert_eq!(moved(formula, rows, columns), expected);
        }
    }

    fn check(formula: &str) -> Option<String> {
        let names = Names {
            sheets: vec!["Costs".to_string(), "Übersicht 1".to_string()],
            tables: vec!["Sales".to_string()],
        };
        checked(formula, &names)
    }

    #[test]
    fn formulas_excel_reads_are_taken() {
        for formula in [
            "1",
            "-A1+(B2*3)^2%",
            "SUM(A1:B2,C3,,4)",
            "NOW()",
            "IF(A1>=2,\"yes; no\",\"\")",
            "IF( A1 <> B1 , 1 , 2 )",
            "Costs!A1+costs!B$2",
            "'übersicht 1'!A1:B2",
            "SUM(A:A) + SUM(1:3)",
            "SUM(Sales[Net]) + SUM(Sales[[#All],[a]:[b]])",
            "{1,2;-3,\"x\"}",
            "A1:C3 B2:B9",
            "SUM((A1,B2))",
            "INDEX(A:A,1):B5",
            "#REF!+1",
            "MyTax*2",
            "@A1:A9",
            "A1#",
            "_xlfn.XLOOKUP(A1,B:B,C:C)",
        ] {
            assert_eq!(check(formula).as_deref(), Some(formula));
        }
        assert_eq!(check(" A1 ").as_deref(), Some("A1"));
        assert_eq!(
            check("xlookup(1,A:A,B:B)&TEXTJOIN(\",\",TRUE,A1)").as_deref(),
            Some("_xlfn.xlookup(1,A:A,B:B)&_xlfn.TEXTJOIN(\",\",TRUE,A1)")
        );
    }

    #[test]
    fn formulas_excel_takes_for_damage_are_refused() {
        let deep = format!("{}1{}", "(".repeat(200), ")".repeat(200));
        let long_text = format!("\"{}\"", "x".repeat(256));
        let long = "1+".repeat(5_000) + "1";
        for formula in [
            "",
            "1+",
            "*2",
            "SUM(A1",
            "SUM A1)",
            "SUM(A1;B1)",
            "A1 2",
            "1 2",
            "1,5",
            "\"open",
            "()",
            "Missing!A1",
            "Other[Net]",
            "[1]Costs!A1",
            "'[Other.xlsx]Costs'!A1",
            "Costs!",
            "{A1}",
            "{1",
            "1..2",
            "A1:2",
            "$",
            "1#",
            "A1\u{0}",
            "~",
            &deep,
            &long_text,
            &long,
        ] {
            assert_eq!(check(formula), None, "{formula:.40}");
        }
    }
}
