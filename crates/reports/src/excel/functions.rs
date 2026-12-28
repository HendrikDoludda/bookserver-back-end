//! The functions a result is calculated with: those the library was tried on against Excel's own
//! results, in what its arguments may be. A formula with any other keeps waiting for Excel.

/// What may stand as an argument.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Argument {
    /// One value: where a file has several cells, Excel takes the one beside the formula.
    One,
    /// One day, which the library counts differently before March 1900.
    Day,
    /// One number, which Excel reads from a text as well and the library doesn't.
    Number,
    /// Several cells, or one.
    Cells,
}

pub struct Function {
    pub name: &'static str,
    /// A letter for each: `n` [`Argument::One`], `d` a day, `x` a number, `r` cells. After `|`
    /// come those that can be left out, after `*` those that repeat from there on.
    arguments: &'static str,
    /// How long each cell read takes, a plain sum's being 1.
    pub weight: u64,
    /// Its areas have to be alike: Excel stretches one that isn't, or refuses it.
    pub alike: bool,
}

const fn f(name: &'static str, arguments: &'static str) -> Function {
    Function {
        name,
        arguments,
        weight: 1,
        alike: false,
    }
}

const fn alike(name: &'static str, arguments: &'static str, weight: u64) -> Function {
    Function {
        name,
        arguments,
        weight,
        alike: true,
    }
}

const fn slow(name: &'static str, arguments: &'static str, weight: u64) -> Function {
    Function {
        name,
        arguments,
        weight,
        alike: false,
    }
}

/// By name, for the search.
pub const FUNCTIONS: [Function; 145] = [
    f("ABS", "n"),
    f("ACOS", "n"),
    f("AND", "r*r"),
    f("ASIN", "n"),
    f("ATAN", "n"),
    f("ATAN2", "nn"),
    f("AVERAGE", "r*r"),
    alike("AVERAGEIF", "rn|r", 4),
    alike("AVERAGEIFS", "rrn*rn", 4),
    f("CEILING", "nn"),
    f("CHOOSE", "nn*n"),
    f("COLUMN", "|n"),
    f("COLUMNS", "r"),
    slow("CONCAT", "r*r", 4),
    f("CONCATENATE", "n*n"),
    f("COS", "n"),
    f("COUNT", "r*r"),
    f("COUNTA", "r*r"),
    f("COUNTBLANK", "r"),
    slow("COUNTIF", "rn", 4),
    alike("COUNTIFS", "rn*rn", 4),
    f("DATE", "nnn"),
    f("DATEDIF", "ddn"),
    f("DAY", "d"),
    f("DAYS", "dd"),
    f("DAYS360", "dd|n"),
    f("DEGREES", "n"),
    f("EDATE", "dn"),
    f("EOMONTH", "dn"),
    f("EVEN", "n"),
    f("EXACT", "nn"),
    f("EXP", "n"),
    f("FALSE", ""),
    f("FIND", "nn|n"),
    f("FLOOR", "nn"),
    f("FV", "nnn|nn"),
    f("GEOMEAN", "r*r"),
    f("HARMEAN", "r*r"),
    f("HLOOKUP", "nrn|n"),
    f("HOUR", "n"),
    f("IF", "nn|n"),
    f("IFERROR", "nn"),
    f("IFNA", "nn"),
    f("IFS", "nn*nn"),
    f("INDEX", "rn|n"),
    f("INT", "n"),
    f("IPMT", "nnnn|nn"),
    f("IRR", "r|n"),
    f("ISBLANK", "n"),
    f("ISERR", "n"),
    f("ISERROR", "n"),
    f("ISEVEN", "n"),
    f("ISLOGICAL", "n"),
    f("ISNA", "n"),
    f("ISNONTEXT", "n"),
    f("ISNUMBER", "n"),
    f("ISODD", "n"),
    f("ISOWEEKNUM", "d"),
    f("ISTEXT", "n"),
    slow("LARGE", "rn", 2),
    f("LEFT", "n|n"),
    f("LEN", "n"),
    f("LN", "n"),
    f("LOG", "n|n"),
    f("LOG10", "n"),
    alike("LOOKUP", "nr|r", 4),
    f("LOWER", "n"),
    slow("MATCH", "nr|n", 4),
    f("MAX", "r*r"),
    alike("MAXIFS", "rrn*rn", 4),
    f("MEDIAN", "r*r"),
    f("MID", "nnn"),
    f("MIN", "r*r"),
    alike("MINIFS", "rrn*rn", 4),
    f("MINUTE", "n"),
    f("MOD", "nn"),
    slow("MODE", "r*r", 4),
    slow("MODE.SNGL", "r*r", 4),
    f("MONTH", "d"),
    f("MROUND", "nn"),
    f("NA", ""),
    // The most days there are take as long as a million cells.
    f("NETWORKDAYS", "dd|r"),
    f("NOT", "n"),
    f("NPER", "nnn|nn"),
    f("NPV", "nr*r"),
    f("ODD", "n"),
    f("OR", "r*r"),
    slow("PERCENTILE", "rn", 2),
    slow("PERCENTILE.INC", "rn", 2),
    f("PI", ""),
    f("PMT", "nnn|nn"),
    f("POWER", "nn"),
    f("PPMT", "nnnn|nn"),
    f("PRODUCT", "r*r"),
    f("PROPER", "n"),
    f("PV", "nnn|nn"),
    slow("QUARTILE", "rn", 2),
    slow("QUARTILE.INC", "rn", 2),
    f("QUOTIENT", "nn"),
    f("RADIANS", "n"),
    slow("RANK", "nr|n", 2),
    slow("RANK.EQ", "nr|n", 2),
    f("RATE", "nnn|nnn"),
    f("REPLACE", "nnnn"),
    f("REPT", "nn"),
    f("RIGHT", "n|n"),
    f("ROUND", "nn"),
    f("ROUNDDOWN", "nn"),
    f("ROUNDUP", "nn"),
    f("ROW", "|n"),
    f("ROWS", "r"),
    f("SEARCH", "nn|n"),
    f("SECOND", "n"),
    f("SIGN", "n"),
    f("SIN", "n"),
    f("SLN", "nnn"),
    slow("SMALL", "rn", 2),
    f("SQRT", "n"),
    f("STDEV", "r*r"),
    f("STDEV.P", "r*r"),
    f("STDEV.S", "r*r"),
    f("STDEVP", "r*r"),
    f("SUBSTITUTE", "nnn|n"),
    slow("SUBTOTAL", "nr*r", 2),
    f("SUM", "r*r"),
    alike("SUMIF", "rn|r", 4),
    alike("SUMIFS", "rrn*rn", 4),
    alike("SUMPRODUCT", "r*r", 20),
    f("SUMSQ", "r*r"),
    f("SWITCH", "nnn*n"),
    f("TAN", "n"),
    f("TEXT", "xn"),
    slow("TEXTJOIN", "nnr*r", 4),
    f("TIME", "nnn"),
    f("TRIM", "n"),
    f("TRUE", ""),
    f("TRUNC", "n|n"),
    f("UPPER", "n"),
    f("VAR", "r*r"),
    f("VLOOKUP", "nrn|n"),
    f("WEEKDAY", "d|n"),
    f("WEEKNUM", "d|n"),
    f("WORKDAY", "dn|r"),
    slow("XLOOKUP", "nrr|nnn", 15),
    f("YEAR", "d"),
];

impl Function {
    /// The function `name`, in any case and with or without the prefix files give newer ones.
    pub fn named(name: &str) -> Option<&'static Function> {
        let name = name.to_ascii_uppercase();
        let name = name.strip_prefix("_XLFN.").unwrap_or(&name);
        let at = FUNCTIONS.binary_search_by(|function| function.name.cmp(name));
        at.ok().map(|at| &FUNCTIONS[at])
    }

    /// Those it must have, those it may have, and those that repeat.
    fn parts(&self) -> (&'static [u8], &'static [u8], &'static [u8]) {
        let (rest, repeated) = self
            .arguments
            .split_once('*')
            .unwrap_or((self.arguments, ""));
        let (first, optional) = rest.split_once('|').unwrap_or((rest, ""));
        (first.as_bytes(), optional.as_bytes(), repeated.as_bytes())
    }

    /// What its argument `number`, from 0, may be; `None` when it takes none there.
    pub fn argument(&self, number: usize) -> Option<Argument> {
        let (first, optional, repeated) = self.parts();
        let fixed = first.len() + optional.len();
        let letter = match first.iter().chain(optional).nth(number) {
            Some(letter) => letter,
            None => repeated.get((number - fixed) % repeated.len().max(1))?,
        };
        Some(match letter {
            b'r' => Argument::Cells,
            b'd' => Argument::Day,
            b'x' => Argument::Number,
            _ => Argument::One,
        })
    }

    pub fn takes(&self, count: usize) -> bool {
        let (first, optional, repeated) = self.parts();
        let fixed = first.len() + optional.len();
        match count.checked_sub(fixed) {
            None | Some(0) => count >= first.len(),
            Some(more) => !repeated.is_empty() && more % repeated.len() == 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn functions_are_found_by_name_and_know_their_arguments() {
        assert!(FUNCTIONS.windows(2).all(|two| two[0].name < two[1].name));
        let named = |name| Function::named(name).unwrap();
        assert_eq!(named("sum").name, "SUM");
        assert_eq!(named("_xlfn.XLOOKUP").name, "XLOOKUP");
        for unknown in ["LAMBDA", "OFFSET", "INDIRECT", "FACT", "SEQUENCE", ""] {
            assert!(Function::named(unknown).is_none(), "{unknown}");
        }
        let takes = |name, counts: &[usize]| {
            let all: Vec<usize> = (0..8).filter(|count| named(name).takes(*count)).collect();
            assert_eq!(all, counts, "{name}");
        };
        takes("PI", &[0]);
        takes("SUM", &[1, 2, 3, 4, 5, 6, 7]);
        takes("IF", &[2, 3]);
        takes("SUMIFS", &[3, 5, 7]);
        takes("COUNTIFS", &[2, 4, 6]);
        takes("ROW", &[0, 1]);
        let kinds = |name| (0..6).map(|n| named(name).argument(n)).collect::<Vec<_>>();
        let (one, cells) = (Some(Argument::One), Some(Argument::Cells));
        assert_eq!(kinds("SUMIFS"), [cells, cells, one, cells, one, cells]);
        assert_eq!(kinds("VLOOKUP"), [one, cells, one, one, None, None]);
        assert_eq!(kinds("PI"), [None; 6]);
    }
}
