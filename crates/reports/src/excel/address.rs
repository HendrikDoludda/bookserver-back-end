//! Where a cell stands: `B7`, and areas such as `A1:C9`.

use std::fmt;

pub const MAX_ROW: u32 = 1_048_576;
pub const MAX_COLUMN: u32 = 16_384;

/// Ordered as a sheet's XML lists its cells: row by row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Place {
    /// From 1, as `column`.
    pub row: u32,
    pub column: u32,
}

impl Place {
    /// The place `text` names, in capitals and without `$`.
    pub fn parse(text: &str) -> Option<Place> {
        let digits = text.find(|c: char| c.is_ascii_digit())?;
        let (letters, digits) = text.split_at(digits);
        let place = Place {
            row: row_of(digits)?,
            column: column_of(letters)?,
        };
        letters
            .bytes()
            .all(|letter| letter.is_ascii_uppercase())
            .then_some(place)
    }
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}{}", column_name(self.column), self.row)
    }
}

/// The number of the column `letters`, in any case.
pub fn column_of(letters: &str) -> Option<u32> {
    if letters.is_empty() || letters.len() > 3 {
        return None;
    }
    let mut column = 0;
    for letter in letters.bytes() {
        if !letter.is_ascii_alphabetic() {
            return None;
        }
        column = column * 26 + u32::from(letter.to_ascii_uppercase() - b'A') + 1;
    }
    (column <= MAX_COLUMN).then_some(column)
}

pub fn row_of(digits: &str) -> Option<u32> {
    if digits.starts_with('0') || !digits.bytes().all(|digit| digit.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|row| *row <= MAX_ROW)
}

pub fn column_name(mut column: u32) -> String {
    let mut letters = Vec::new();
    while column > 0 {
        column -= 1;
        letters.push(char::from(b'A' + (column % 26) as u8));
        column /= 26;
    }
    letters.iter().rev().collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Area {
    pub first: Place,
    pub last: Place,
}

impl Area {
    pub fn parse(text: &str) -> Option<Area> {
        let (first, last) = text.split_once(':').unwrap_or((text, text));
        Some(Area::between(Place::parse(first)?, Place::parse(last)?))
    }

    /// The area with these two corners.
    pub fn between(one: Place, other: Place) -> Area {
        Area {
            first: Place {
                row: one.row.min(other.row),
                column: one.column.min(other.column),
            },
            last: Place {
                row: one.row.max(other.row),
                column: one.column.max(other.column),
            },
        }
    }

    pub fn contains(&self, place: Place) -> bool {
        (self.first.row..=self.last.row).contains(&place.row)
            && (self.first.column..=self.last.column).contains(&place.column)
    }

    /// Whether all of `other` lies in it.
    pub fn holds(&self, other: &Area) -> bool {
        self.contains(other.first) && self.contains(other.last)
    }

    /// Whether they have a cell in common.
    pub fn meets(&self, other: &Area) -> bool {
        self.first.row <= other.last.row
            && other.first.row <= self.last.row
            && self.first.column <= other.last.column
            && other.first.column <= self.last.column
    }
}

impl From<Place> for Area {
    fn from(place: Place) -> Area {
        Area {
            first: place,
            last: place,
        }
    }
}

impl fmt::Display for Area {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self.first == self.last {
            true => write!(f, "{}", self.first),
            false => write!(f, "{}:{}", self.first, self.last),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_are_read_and_written_as_excel_names_them() {
        for (name, row, column) in [
            ("A1", 1, 1),
            ("Z9", 9, 26),
            ("AA10", 10, 27),
            ("AZ1", 1, 52),
            ("BA1", 1, 53),
            ("ZZ1", 1, 702),
            ("AAA1", 1, 703),
            ("XFD1048576", MAX_ROW, MAX_COLUMN),
        ] {
            assert_eq!(Place::parse(name), Some(Place { row, column }), "{name}");
            assert_eq!(Place { row, column }.to_string(), name);
        }
        for name in [
            "",
            "A",
            "1",
            "A0",
            "A01",
            "a1",
            "XFE1",
            "A1048577",
            "$A$1",
            "A1B",
            "AAAA1",
            "Ä1",
            "A-1",
            "A1 ",
            "A99999999999",
        ] {
            assert_eq!(Place::parse(name), None, "{name}");
        }
    }

    #[test]
    fn an_area_holds_what_lies_between_its_corners() {
        let area = Area::parse("C5:B2").unwrap();
        assert_eq!(area.to_string(), "B2:C5");
        for (name, inside) in [("B2", true), ("C5", true), ("A3", false), ("B6", false)] {
            assert_eq!(area.contains(Place::parse(name).unwrap()), inside);
        }
        assert_eq!(Area::parse("B2").unwrap().to_string(), "B2");
    }
}
