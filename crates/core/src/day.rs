//! A day of the year, without a year: a birthday or a feast.
//!
//! It is written `1st March` and read from any unambiguous spelling of that:
//! `March 1`, `1st Mar`, `1/Mar`, `Mar-1`, `1st of March` or `--03-01`. The
//! month has to be a name, so that `1/3` (the 1st of March, or the 3rd of
//! January?) is refused rather than guessed.

use std::fmt;
use std::str::FromStr;

use jiff::civil::Date;

/// A month and a day in it, as a year with any number of days in February
/// would have them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Day {
    month: i8,
    day: i8,
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// The longest each month gets, so February has its 29th.
const LENGTHS: [i8; 12] = [31, 29, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];

impl Day {
    /// The day, if the month is 1 to 12 and it has that many days.
    #[must_use]
    pub fn new(month: i8, day: i8) -> Option<Self> {
        let longest = *LENGTHS.get(usize::try_from(month.checked_sub(1)?).ok()?)?;
        (1..=longest).contains(&day).then_some(Self { month, day })
    }

    /// The day a date falls on, in its own year.
    #[must_use]
    pub fn of(date: Date) -> Self {
        Self {
            month: date.month(),
            day: date.day(),
        }
    }

    /// Whether `date` is this day. The 29th of February is kept on the 28th
    /// in a year that has no 29th, so that it is never skipped, and on the
    /// 29th in a year that has one.
    #[must_use]
    pub fn falls_on(self, date: Date) -> bool {
        let leapling = self == Self { month: 2, day: 29 };
        Self::of(date) == self
            || (leapling && !date.in_leap_year() && Self::of(date) == Self { month: 2, day: 28 })
    }
}

impl fmt::Display for Day {
    /// The canonical form, `1st March`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}{} {}",
            self.day,
            ordinal(self.day),
            MONTHS[usize::try_from(self.month - 1).expect("a month")]
        )
    }
}

/// What a text can't be read as a day for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("expected a day of the year such as 1st March, with the month in words")]
pub struct NotADay;

impl FromStr for Day {
    type Err = NotADay;

    fn from_str(text: &str) -> Result<Self, NotADay> {
        let lower = text.trim().to_lowercase();
        if let Some(iso) = lower.strip_prefix("--") {
            let (month, day) = iso.split_once('-').ok_or(NotADay)?;
            return Self::new(number(month, 2)?, number(day, 2)?).ok_or(NotADay);
        }
        let words: Vec<&str> = lower
            .split(|c: char| c.is_whitespace() || matches!(c, '/' | '-' | ',' | '.'))
            .filter(|w| !w.is_empty() && *w != "of")
            .collect();
        let [a, b] = words.as_slice() else {
            return Err(NotADay);
        };
        let (month, day) = match (month_of(a), month_of(b)) {
            (Some(m), None) => (m, day_of(b)?),
            (None, Some(m)) => (m, day_of(a)?),
            _ => return Err(NotADay),
        };
        Self::new(month, day).ok_or(NotADay)
    }
}

/// The suffix of a day of the month: `st` for 1 and 21, `th` for 11.
fn ordinal(day: i8) -> &'static str {
    match (day % 10, day / 10) {
        (_, 1) | (0 | 4.., _) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        _ => "rd",
    }
}

/// A number of exactly `digits` digits.
fn number(text: &str, digits: usize) -> Result<i8, NotADay> {
    if text.len() == digits && text.bytes().all(|b| b.is_ascii_digit()) {
        text.parse().map_err(|_| NotADay)
    } else {
        Err(NotADay)
    }
}

/// A day of the month, with the ordinal suffix it would have if it has one.
fn day_of(word: &str) -> Result<i8, NotADay> {
    let digits = word.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let day: i8 = digits
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| digits.parse().ok())
        .flatten()
        .ok_or(NotADay)?;
    let suffix = &word[digits.len()..];
    // The suffix must be the right one: `1th` is a typo, not a day.
    if suffix.is_empty() || suffix == ordinal(day) {
        Ok(day)
    } else {
        Err(NotADay)
    }
}

/// A month's number from its name, in full or by its first three letters (or
/// `sept`).
fn month_of(word: &str) -> Option<i8> {
    let at = MONTHS.iter().position(|m| {
        let m = m.to_lowercase();
        word == m
            || (word.len() == 3 && m.starts_with(word))
            || (word == "sept" && m == "september")
    })?;
    i8::try_from(at + 1).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn day(text: &str) -> Option<String> {
        text.parse::<Day>().ok().map(|d| d.to_string())
    }

    #[test]
    fn unambiguous_spellings_are_one_day() {
        for text in [
            "1st March",
            "March 1",
            "march 1st",
            "1st Mar",
            "1/Mar",
            "Mar/1",
            "1 mar",
            "1-MAR",
            "1st of March",
            "March 1,",
            "  1st   March ",
            "--03-01",
        ] {
            assert_eq!(day(text).as_deref(), Some("1st March"), "{text}");
        }
        assert_eq!(day("Sept 2").as_deref(), Some("2nd September"));
    }

    #[test]
    fn ordinals_are_written_as_english_has_them() {
        let written = |d| Day::new(1, d).unwrap().to_string();
        for (d, expected) in [
            (1, "1st"),
            (2, "2nd"),
            (3, "3rd"),
            (4, "4th"),
            (10, "10th"),
            (11, "11th"),
            (12, "12th"),
            (13, "13th"),
            (20, "20th"),
            (21, "21st"),
            (22, "22nd"),
            (23, "23rd"),
            (24, "24th"),
            (30, "30th"),
            (31, "31st"),
        ] {
            assert_eq!(written(d), format!("{expected} January"));
        }
    }

    #[test]
    fn ambiguous_or_impossible_ones_are_refused() {
        for text in [
            "1/3",
            "3/1",
            "01-03",
            "1 March 2026",
            "March",
            "1",
            "",
            "1th March",
            "2st March",
            "31st April",
            "30th February",
            "0 March",
            "32 March",
            "Marc 1",
            "1 March March",
            "--3-1",
            "--02-30",
            "1.5",
        ] {
            assert_eq!(day(text), None, "{text}");
        }
    }

    #[test]
    fn the_29th_of_february_is_a_day_and_is_kept_on_the_28th_when_there_is_none() {
        let leap: Day = "29 February".parse().unwrap();
        let d = |s: &str| s.parse::<Date>().unwrap();
        assert!(leap.falls_on(d("2028-02-29")));
        assert!(!leap.falls_on(d("2028-02-28")));
        assert!(leap.falls_on(d("2027-02-28")));
        assert!(!leap.falls_on(d("2027-03-01")));
        let plain: Day = "28 February".parse().unwrap();
        assert!(plain.falls_on(d("2027-02-28")) && plain.falls_on(d("2028-02-28")));
    }

    proptest! {
        /// The canonical form reads back as the same day, and every other
        /// order and abbreviation of it does too.
        #[test]
        fn every_day_reads_back(month in 1i8..=12, d in 1i8..=31) {
            let Some(it) = Day::new(month, d) else { return Ok(()) };
            let canonical = it.to_string();
            prop_assert_eq!(canonical.parse::<Day>(), Ok(it));
            let name = MONTHS[usize::try_from(month - 1).unwrap()];
            for text in [
                format!("{name} {d}"),
                format!("{d}/{}", &name[..3]),
                format!("{} {d}", name[..3].to_uppercase()),
                format!("--{month:02}-{d:02}"),
            ] {
                prop_assert_eq!(text.parse::<Day>(), Ok(it), "{}", text);
            }
        }

        /// Text never panics, and what is read is a real day.
        #[test]
        fn arbitrary_text_is_a_day_or_isnt(text in "[0-9a-zA-Z /,.-]{0,16}") {
            if let Ok(it) = text.parse::<Day>() {
                prop_assert_eq!(it.to_string().parse::<Day>(), Ok(it));
            }
        }
    }
}
