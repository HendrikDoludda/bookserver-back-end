//! What a number shows as, by its cell's format and the reader's language, and dates as numbers.

use std::panic::{catch_unwind, AssertUnwindSafe};

use super::model::{Currency, NumberKind, NumberLook};
use ssfmt::{
    date_serial::{date_to_serial, serial_to_date, serial_to_time},
    format_code_from_id, DateSystem, FormatOptions, Locale, NumberFormat,
};

const TEXT: u32 = 49;
pub const DATE: u32 = 14;
pub const DATE_AND_TIME: u32 = 22;
pub const TIME: u32 = 20;
pub const TIME_WITH_SECONDS: u32 = 21;
/// The most decimals the app offers.
const MAX_DECIMALS: u8 = 10;

pub const PERCENT: u32 = 9;
pub const PERCENT_WITH_DECIMALS: u32 = 10;

/// Excel's own limit.
const MAX_CODE: usize = 255;

/// The last day Excel knows, 31 December 9999.
const MAX_SERIAL: f64 = 2_958_466.0;

/// The language numbers and dates are shown in; English for any other than these.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Language {
    #[default]
    English,
    German,
}

impl Language {
    pub fn of(code: Option<&str>) -> Language {
        match code.and_then(|code| code.split(['-', '_']).next()) {
            Some("de") => Language::German,
            _ => Language::English,
        }
    }

    fn locale(self) -> Locale {
        match self {
            Language::English => Locale::en_us(),
            Language::German => Locale {
                decimal_separator: ',',
                thousands_separator: '.',
                currency_symbol: "€",
                month_names_short: [
                    "Jan", "Feb", "Mrz", "Apr", "Mai", "Jun", "Jul", "Aug", "Sep", "Okt", "Nov",
                    "Dez",
                ],
                month_names_full: [
                    "Januar",
                    "Februar",
                    "März",
                    "April",
                    "Mai",
                    "Juni",
                    "Juli",
                    "August",
                    "September",
                    "Oktober",
                    "November",
                    "Dezember",
                ],
                day_names_short: ["So", "Mo", "Di", "Mi", "Do", "Fr", "Sa"],
                day_names_full: [
                    "Sonntag",
                    "Montag",
                    "Dienstag",
                    "Mittwoch",
                    "Donnerstag",
                    "Freitag",
                    "Samstag",
                ],
                ..Locale::en_us()
            },
        }
    }

    /// How a yes or no shows.
    pub fn truth(self, value: bool) -> &'static str {
        match (self, value) {
            (Language::English, true) => "TRUE",
            (Language::English, false) => "FALSE",
            (Language::German, true) => "WAHR",
            (Language::German, false) => "FALSCH",
        }
    }

    /// How an error shows, which files hold in English; one Excel writes alike stays.
    pub fn error(self, error: &str) -> &str {
        match (self, error) {
            (Language::German, "#CALC!") => "#KALK!",
            (Language::German, "#N/A") => "#NV",
            (Language::German, "#NUM!") => "#ZAHL!",
            (Language::German, "#REF!") => "#BEZUG!",
            (Language::German, "#SPILL!") => "#ÜBERLAUF!",
            (Language::German, "#VALUE!") => "#WERT!",
            _ => error,
        }
    }

    /// The code of a format a file names by its number alone: dates among them follow the system.
    fn code(self, id: u32) -> &'static str {
        match (self, id) {
            (Language::English, 14 | 27..=36 | 50..=58) => "m/d/yyyy",
            (Language::English, 22) => "m/d/yyyy h:mm",
            (Language::German, 14 | 27..=36 | 50..=58) => "dd.mm.yyyy",
            (Language::German, 15) => "dd. mmm yy",
            (Language::German, 16) => "dd. mmm",
            (Language::German, 17) => "mmm yy",
            (Language::German, 20) => "hh:mm",
            (Language::German, 21) => "hh:mm:ss",
            (Language::German, 22) => "dd.mm.yyyy hh:mm",
            _ => format_code_from_id(id).unwrap_or("General"),
        }
    }
}

impl NumberLook {
    fn of(kind: NumberKind, decimals: u8) -> NumberLook {
        NumberLook {
            kind,
            decimals,
            currency: None,
        }
    }

    /// Its format's code, and its number where every workbook knows it; `None` for one no app
    /// offers.
    pub fn code(&self) -> Option<(String, Option<u32>)> {
        use NumberKind::*;
        let has_decimals = matches!(self.kind, Number | Thousands | Currency | Percent);
        let is_fit = match has_decimals {
            true => self.decimals <= MAX_DECIMALS,
            false => self.decimals == 0,
        };
        if !is_fit || (self.kind == Currency) != self.currency.is_some() {
            return None;
        }
        let zeros = match self.decimals {
            0 => String::new(),
            decimals => format!(".{}", "0".repeat(usize::from(decimals))),
        };
        let known = |whole, with_two| match self.decimals {
            0 => Some(whole),
            2 => Some(with_two),
            _ => None,
        };
        Some(match (self.kind, self.currency) {
            (Number, _) => (format!("0{zeros}"), known(1, 2)),
            (Thousands, _) => (format!("#,##0{zeros}"), known(3, 4)),
            (Percent, _) => (
                format!("0{zeros}%"),
                known(self::PERCENT, PERCENT_WITH_DECIMALS),
            ),
            (Date, _) => ("mm-dd-yy".to_string(), Some(self::DATE)),
            (Text, _) => ("@".to_string(), Some(TEXT)),
            (_, Some(self::Currency::Euro)) => (format!("#,##0{zeros}\\ \"€\""), None),
            (_, Some(self::Currency::Dollar)) => (format!("\"$\"#,##0{zeros}"), None),
            (_, Some(self::Currency::Pound)) => (format!("\"£\"#,##0{zeros}"), None),
            (Standard | Currency, None) => ("General".to_string(), Some(0)),
        })
    }

    /// What the format with the number `id` is, or `code` where the file spells it out.
    pub fn read(id: u32, code: Option<&str>) -> Option<NumberLook> {
        let Some(code) = code else {
            return Some(match id {
                0 => NumberLook::STANDARD,
                1 => NumberLook::of(NumberKind::Number, 0),
                2 => NumberLook::of(NumberKind::Number, 2),
                3 => NumberLook::of(NumberKind::Thousands, 0),
                4 => NumberLook::of(NumberKind::Thousands, 2),
                PERCENT => NumberLook::of(NumberKind::Percent, 0),
                PERCENT_WITH_DECIMALS => NumberLook::of(NumberKind::Percent, 2),
                DATE => NumberLook::of(NumberKind::Date, 0),
                TEXT => NumberLook::of(NumberKind::Text, 0),
                _ => return None,
            });
        };
        if code.eq_ignore_ascii_case("general") {
            return Some(NumberLook::STANDARD);
        }
        if code == "@" {
            return Some(NumberLook::of(NumberKind::Text, 0));
        }
        let decimals_of = |code: &str, whole: &str| -> Option<u8> {
            let rest = code.strip_prefix(whole)?;
            if rest.is_empty() {
                return Some(0);
            }
            let zeros = rest.strip_prefix('.')?;
            let fits = (1..=usize::from(MAX_DECIMALS)).contains(&zeros.len())
                && zeros.bytes().all(|zero| zero == b'0');
            fits.then_some(zeros.len() as u8)
        };
        if let Some(percent) = code.strip_suffix('%') {
            let decimals = decimals_of(percent, "0")?;
            return Some(NumberLook::of(NumberKind::Percent, decimals));
        }
        if let Some(decimals) = decimals_of(code, "0") {
            return Some(NumberLook::of(NumberKind::Number, decimals));
        }
        if let Some(decimals) = decimals_of(code, "#,##0") {
            return Some(NumberLook::of(NumberKind::Thousands, decimals));
        }
        // Programs write a currency's sign in many ways: `"€"`, `\\€`, `[$€-407]`.
        for (sign, currency) in [
            ('€', Currency::Euro),
            ('$', Currency::Dollar),
            ('£', Currency::Pound),
        ] {
            let number = code.find("#,##0").and_then(|at| {
                let rest = &code[at..];
                let length = rest.find(|c| !"#,0.".contains(c)).unwrap_or(rest.len());
                Some((
                    &code[..at],
                    decimals_of(&rest[..length], "#,##0")?,
                    &rest[length..],
                ))
            });
            let (before, decimals, after) = number?;
            let is_sign = |text: &str| {
                let text = text.trim_matches([' ', '\\', '"']);
                let named = text
                    .strip_prefix("[$")
                    .and_then(|text| text.strip_suffix(']'));
                let named = named.map(|text| text.split_once('-').map_or(text, |(sign, _)| sign));
                named.unwrap_or(text).chars().eq([sign])
            };
            let is_blank = |text: &str| text.is_empty();
            if is_sign(before) && is_blank(after) || is_blank(before) && is_sign(after) {
                return Some(NumberLook {
                    kind: NumberKind::Currency,
                    decimals,
                    currency: Some(currency),
                });
            }
        }
        None
    }
}

/// How the numbers of a cell show.
pub struct Format {
    /// `None` for a code that can't be read: its numbers show plain.
    format: Option<NumberFormat>,
    options: FormatOptions,
    pub is_date: bool,
    pub is_percent: bool,
    pub is_text: bool,
}

impl Format {
    /// The format with the number `id`, or `code` where the file spells it out.
    pub fn new(id: u32, code: Option<&str>, language: Language, from_1904: bool) -> Format {
        let code = code.unwrap_or_else(|| language.code(id));
        // The file is untrusted and the crate young: a panic costs one format, not the answer.
        let format = catch_unwind(|| match code.len() <= MAX_CODE {
            true => NumberFormat::parse(code).ok(),
            false => None,
        })
        .unwrap_or_default();
        let is = |what: fn(&NumberFormat) -> bool| format.as_ref().is_some_and(what);
        // `[h]:mm` counts hours past a day: a number, not a time.
        let counts_up = code.contains("[h") || code.contains("[m") || code.contains("[s");
        let mut locale = language.locale();
        if is(NumberFormat::is_date_format) {
            // The crate writes these for every dot and comma of a date as well.
            (locale.decimal_separator, locale.thousands_separator) = ('.', ',');
        }
        Format {
            is_date: is(NumberFormat::is_date_format) && !counts_up,
            is_percent: is(NumberFormat::is_percentage),
            is_text: is(NumberFormat::is_text_format),
            format,
            options: FormatOptions {
                date_system: system(from_1904),
                locale,
            },
        }
    }

    pub fn show(&self, number: f64) -> String {
        let format = self.format.as_ref().filter(|format| {
            let is_general = format.sections().iter().all(|s| s.parts.is_empty());
            !is_general && !self.is_text
        });
        let shown = format.and_then(|format| {
            catch_unwind(AssertUnwindSafe(|| {
                format.try_format(number, &self.options).ok()
            }))
            .ok()?
        });
        shown.unwrap_or_else(|| {
            let separator = self.options.locale.decimal_separator;
            ssfmt::format_default(number, "General")
                .unwrap_or_else(|_| number.to_string())
                .replace('.', &separator.to_string())
        })
    }
}

fn system(from_1904: bool) -> DateSystem {
    match from_1904 {
        true => DateSystem::Date1904,
        false => DateSystem::Date1900,
    }
}

/// The day, the time or both that `serial` stands for: `2026-12-24`, `10:30:00` or
/// `2026-12-24T10:30:00`; `None` for a number that is no date.
pub fn date_of(serial: f64, from_1904: bool) -> Option<String> {
    if !(0.0..MAX_SERIAL).contains(&serial) {
        return None;
    }
    // To the second, so that 23:59:59.9 doesn't become midnight of the same day.
    let serial = (serial * 86_400.0).round() / 86_400.0;
    let (hours, minutes, seconds) = serial_to_time(serial);
    let time = format!("{hours:02}:{minutes:02}:{seconds:02}");
    if serial < 1.0 {
        return Some(time);
    }
    let (year, month, day) = serial_to_date(serial, system(from_1904))?;
    let date = format!("{year:04}-{month:02}-{day:02}");
    Some(match (hours, minutes, seconds) {
        (0, 0, 0) => date,
        _ => format!("{date}T{time}"),
    })
}

/// The number `date`, written as [`date_of`] does, and the format it shows best in.
pub fn serial_of(date: &str, from_1904: bool) -> Option<(f64, u32)> {
    let numbers = |text: &str, separator: char, lengths: &[usize]| -> Option<Vec<u32>> {
        let parts: Vec<&str> = text.split(separator).collect();
        let fits = parts.len() == lengths.len()
            && parts.iter().zip(lengths).all(|(part, length)| {
                part.len() == *length && part.bytes().all(|digit| digit.is_ascii_digit())
            });
        fits.then(|| parts.iter().filter_map(|part| part.parse().ok()).collect())
    };
    let (day, time) = match date.split_once('T') {
        Some((day, time)) => (Some(day), Some(time)),
        None if date.contains(':') => (None, Some(date)),
        None => (Some(date), None),
    };
    let mut serial = 0.0;
    if let Some(day) = day {
        let [year, month, day] = numbers(day, '-', &[4, 2, 2])?[..] else {
            return None;
        };
        if !(1900..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day)
        {
            return None;
        }
        let system = system(from_1904);
        serial = date_to_serial(year as i32, month, day, system);
        // The 31st of a month without one comes back as another day.
        if serial_to_date(serial, system) != Some((year as i32, month, day)) {
            return None;
        }
    }
    let mut with_seconds = false;
    if let Some(time) = time {
        let [hours, minutes, seconds] = numbers(time, ':', &[2, 2, 2])?[..] else {
            return None;
        };
        if hours > 23 || minutes > 59 || seconds > 59 {
            return None;
        }
        with_seconds = seconds > 0;
        serial += f64::from(hours * 3_600 + minutes * 60 + seconds) / 86_400.0;
    }
    let format = match (day, time) {
        (Some(_), None) => DATE,
        (Some(_), Some(_)) => DATE_AND_TIME,
        (None, _) if with_seconds => TIME_WITH_SECONDS,
        (None, _) => TIME,
    };
    Some((serial, format))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(id: u32, code: Option<&str>, number: f64) -> (String, String) {
        let show = |language| Format::new(id, code, language, false).show(number);
        (show(Language::English), show(Language::German))
    }

    #[test]
    fn errors_show_in_the_readers_language() {
        for (error, german) in [
            ("#CALC!", "#KALK!"),
            ("#DIV/0!", "#DIV/0!"),
            ("#N/A", "#NV"),
            ("#NAME?", "#NAME?"),
            ("#NUM!", "#ZAHL!"),
            ("#REF!", "#BEZUG!"),
            ("#SPILL!", "#ÜBERLAUF!"),
            ("#VALUE!", "#WERT!"),
        ] {
            assert_eq!(Language::German.error(error), german);
            assert_eq!(Language::English.error(error), error);
        }
    }

    #[test]
    fn numbers_show_as_their_format_says_in_the_readers_language() {
        for (id, code, number, english, german) in [
            (0, None, 1234.5, "1234.5", "1234,5"),
            (0, None, 0.1 + 0.2, "0.3", "0,3"),
            (0, None, -7.0, "-7", "-7"),
            (4, None, 1234.5, "1,234.50", "1.234,50"),
            (10, None, 0.125, "12.50%", "12,50%"),
            (14, None, 46_380.0, "12/24/2026", "24.12.2026"),
            (
                22,
                None,
                46_380.437_5,
                "12/24/2026 10:30",
                "24.12.2026 10:30",
            ),
            (
                164,
                Some("#,##0.00\\ \"€\""),
                1234.5,
                "1,234.50 €",
                "1.234,50 €",
            ),
            (164, Some("#,##0.00\\ [$€-407]"), -2.0, "-2.00 €", "-2,00 €"),
            (
                164,
                Some("dd. mmmm yyyy"),
                46_094.0,
                "13. March 2026",
                "13. März 2026",
            ),
            (
                164,
                Some("dddd, d. mmmm"),
                46_380.0,
                "Thursday, 24. December",
                "Donnerstag, 24. Dezember",
            ),
            (164, Some("[h]:mm"), 1.5, "36:00", "36:00"),
            (49, None, 12.5, "12.5", "12,5"),
            (99, None, 12.5, "12.5", "12,5"),
        ] {
            let expected = (english.to_string(), german.to_string());
            assert_eq!(shown(id, code, number), expected, "{id} {code:?}");
        }
    }

    #[test]
    fn every_format_offered_is_recognized_again_and_shows_as_it_says() {
        use NumberKind::*;
        let show = |kind, decimals, currency| {
            let look = NumberLook {
                kind,
                decimals,
                currency,
            };
            let (code, known) = look.code().unwrap();
            assert_eq!(NumberLook::read(164, Some(&code)).is_some(), kind != Date);
            if kind != Date {
                assert_eq!(NumberLook::read(164, Some(&code)), Some(look), "{code}");
            }
            if let Some(known) = known {
                assert_eq!(NumberLook::read(known, None), Some(look));
                return shown(known, None, 1234.5).1;
            }
            shown(164, Some(&code), 1234.5).1
        };
        assert_eq!(show(Standard, 0, None), "1234,5");
        assert_eq!(show(Number, 1, None), "1234,5");
        assert_eq!(show(Number, 2, None), "1234,50");
        assert_eq!(show(Thousands, 3, None), "1.234,500");
        assert_eq!(show(Percent, 1, None), "123450,0%");
        assert_eq!(show(Date, 0, None), "18.05.1903");
        assert_eq!(show(Text, 0, None), "1234,5");
        let euro = Some(self::Currency::Euro);
        let dollar = Some(self::Currency::Dollar);
        let pound = Some(self::Currency::Pound);
        assert_eq!(show(Currency, 2, euro), "1.234,50 €");
        assert_eq!(show(Currency, 2, dollar), "$1.234,50");
        assert_eq!(show(Currency, 10, pound), "£1.234,5000000000");
    }

    #[test]
    fn a_currency_is_known_however_a_program_writes_it() {
        for (code, currency) in [
            ("#,##0.00\\ [$€-407]", Some(Currency::Euro)),
            ("[$€-2]\\ #,##0.00", Some(Currency::Euro)),
            ("[$$-409]#,##0.00", Some(Currency::Dollar)),
            ("\\$#,##0.00", Some(Currency::Dollar)),
            ("[$£-809]#,##0.00", Some(Currency::Pound)),
            ("#,##0.00\\ [$CHF-807]", None),
            ("#,##0.00\\ \"€\";[Red]\\-#,##0.00\\ \"€\"", None),
            ("\"€\"#,##0.00\"€\"", None),
            ("€", None),
            ("#,##0.0#\\ €", None),
            ("dd.mm.yyyy", None),
            ("", None),
        ] {
            let read = NumberLook::read(164, Some(code));
            assert_eq!(read.and_then(|look| look.currency), currency, "{code}");
            assert_eq!(read.is_some(), currency.is_some(), "{code}");
        }
    }

    #[test]
    fn a_format_that_cant_be_read_shows_the_number() {
        let long = "0".repeat(300);
        for code in ["[", "\"", "[$", "yyyy[", "?/", "\\", &long, "[>", "E+"] {
            let (shown, _) = shown(164, Some(code), 12.5);
            assert!(shown.len() < 20, "{code}: {shown}");
        }
        for number in [f64::MAX, f64::MIN, -5.0, 1e12] {
            for id in 0..60 {
                shown(id, None, number);
            }
        }
    }

    #[test]
    fn dates_percent_and_text_are_told_apart() {
        let kind = |id, code| {
            let format = Format::new(id, code, Language::German, false);
            (format.is_date, format.is_percent, format.is_text)
        };
        assert_eq!(kind(14, None), (true, false, false));
        assert_eq!(kind(164, Some("hh:mm")), (true, false, false));
        assert_eq!(kind(164, Some("[h]:mm")), (false, false, false));
        assert_eq!(kind(9, None), (false, true, false));
        assert_eq!(kind(49, None), (false, false, true));
        assert_eq!(kind(0, None), (false, false, false));
        assert_eq!(kind(164, Some("0.0 \"days\"")), (false, false, false));
    }

    #[test]
    fn dates_come_back_as_they_were_in_both_systems() {
        for (date, serial, format) in [
            ("2026-12-24", 46_380.0, DATE),
            ("2026-12-24T10:30:00", 46_380.437_5, DATE_AND_TIME),
            ("1900-01-01", 1.0, DATE),
            ("1900-03-01", 61.0, DATE),
            ("9999-12-31", 2_958_465.0, DATE),
            ("10:30:00", 0.4375, TIME),
        ] {
            assert_eq!(serial_of(date, false), Some((serial, format)), "{date}");
            assert_eq!(date_of(serial, false).as_deref(), Some(date));
        }
        assert_eq!(serial_of("2026-12-24", true), Some((44_918.0, DATE)));
        assert_eq!(date_of(44_918.0, true).as_deref(), Some("2026-12-24"));
        let (late, format) = serial_of("23:59:59", false).unwrap();
        assert_eq!(date_of(late, false).as_deref(), Some("23:59:59"));
        assert_eq!(format, TIME_WITH_SECONDS);
    }

    #[test]
    fn what_is_no_date_is_refused() {
        for date in [
            "",
            "2026-02-30",
            "2026-13-01",
            "26-01-01",
            "2026-1-1",
            "1899-12-31",
            "24:00:00",
            "10:30",
            "2026-12-24T",
            "2026-12-24 10:30:00",
            "2026-04-31",
            "+026-01-01",
            "x",
        ] {
            assert_eq!(serial_of(date, false), None, "{date}");
        }
        assert_eq!(
            serial_of("1903-01-01", true),
            None,
            "before that system starts"
        );
        for serial in [-1.0, 3e6, f64::NAN, f64::INFINITY] {
            assert_eq!(date_of(serial, false), None);
        }
    }
}
