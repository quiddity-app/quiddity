//! Journals: an entity with `##journal(2026-10-25)` in its properties block is
//! that day's journal, and the day is what identifies it.

use jiff::civil::Date;
use quiddity_syntax::{MetaProperty, format_meta_line, normalise_name};

use crate::{BlockId, Graph, Index, Result};

/// The `##` property that makes an entity a day's journal.
pub const KEY: &str = "journal";

/// Whether a `##` line is a `##journal` line.
#[must_use]
pub fn is_journal(meta: &MetaProperty) -> bool {
    normalise_name(&meta.key) == KEY
}

/// The day of the first `##journal` line, if it reads as one.
#[must_use]
pub fn date(meta: &[MetaProperty]) -> Option<Date> {
    let first = meta.iter().find(|m| is_journal(m))?;
    first.parameter.as_deref()?.parse().ok()
}

/// Whether `name` is the name a journal for `day` has.
pub(crate) fn is_named_for(name: &str, day: Date) -> bool {
    name.trim() == day.to_string()
}

/// What is wrong with a `##journal` line that reads as a day on an entity
/// that isn't named for it. Such an entity isn't that day's journal, so it
/// is never merged into it.
pub(crate) fn problems_named(name: &str, meta: &[MetaProperty]) -> Option<&'static str> {
    date(meta)
        .filter(|day| !is_named_for(name, *day))
        .map(|_| "a journal is named for its day, so this page isn't merged into it")
}

/// What is wrong with an entity's `##journal` lines, in words.
pub(crate) fn problems(meta: &[MetaProperty]) -> Vec<&'static str> {
    let mut lines = meta.iter().filter(|m| is_journal(m));
    let mut problems = Vec::new();
    if let Some(first) = lines.next() {
        match first.parameter.as_deref() {
            None => problems.push("needs a day: ##journal(2026-10-25)"),
            Some(p) if p.parse::<Date>().is_err() => {
                problems.push("must be a day written like 2026-10-25");
            }
            Some(_) => {}
        }
    }
    if lines.next().is_some() {
        problems.push("an entity is the journal of one day only");
    }
    problems
}

/// The day written in `format`, as the UI writes a journal's title: `dddd`
/// and `ddd` are the weekday, `Do`, `DD` and `D` the day of the month, `MMMM`,
/// `MMM`, `MM` and `M` the month and `YYYY` the year, and `[text]` is kept as
/// written. Names are English. Anything else is copied.
#[must_use]
pub fn format_day(date: Date, format: &str) -> String {
    const WEEKDAYS: [&str; 7] = [
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
    ];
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
    let day = date.day();
    let month = usize::try_from(date.month() - 1).unwrap_or(0);
    let weekday = WEEKDAYS[usize::try_from(date.weekday().to_monday_zero_offset()).unwrap_or(0)];
    let ordinal = match (day % 10, day / 10 == 1) {
        (1, false) => "st",
        (2, false) => "nd",
        (3, false) => "rd",
        _ => "th",
    };
    // Longest first, so that `dddd` isn't read as `ddd` and a `d`.
    let tokens: [(&str, String); 10] = [
        ("dddd", weekday.to_owned()),
        ("ddd", weekday[..3].to_owned()),
        ("Do", format!("{day}{ordinal}")),
        ("DD", format!("{day:02}")),
        ("D", day.to_string()),
        ("MMMM", MONTHS[month].to_owned()),
        ("MMM", MONTHS[month][..3].to_owned()),
        ("MM", format!("{:02}", month + 1)),
        ("M", (month + 1).to_string()),
        ("YYYY", format!("{:04}", date.year())),
    ];
    let mut out = String::new();
    let mut rest = format;
    'next: while !rest.is_empty() {
        if let Some(inner) = rest.strip_prefix('[')
            && let Some(end) = inner.find(']')
        {
            out.push_str(&inner[..end]);
            rest = &inner[end + 1..];
            continue;
        }
        for (name, text) in &tokens {
            if let Some(after) = rest.strip_prefix(name) {
                out.push_str(text);
                rest = after;
                continue 'next;
            }
        }
        let mut chars = rest.chars();
        out.extend(chars.next());
        rest = chars.as_str();
    }
    out
}

/// Returns the journal page for `date`, creating it if the index has none.
///
/// Two devices doing this offline will each create a page; once they sync,
/// [`crate::merge_duplicates`] folds them together.
pub fn ensure_journal(graph: &Graph, index: &Index, date: Date) -> Result<BlockId> {
    if let Some(id) = index.journal(date) {
        return Ok(id);
    }
    create_journal(graph, date)
}

/// Makes the journal page for `date`, whether or not there is one already.
pub fn create_journal(graph: &Graph, date: Date) -> Result<BlockId> {
    let date = date.to_string();
    let day = graph.create_entity(&date, &[])?;
    graph.create_block(Some(day), None, &format_meta_line(KEY, Some(&date)))?;
    Ok(day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_written_in_a_format() {
        let day: Date = "2026-12-03".parse().unwrap();
        let said = |format| format_day(day, format);
        assert_eq!(said("dddd, Do MMMM YYYY"), "Thursday, 3rd December 2026");
        assert_eq!(said("ddd D MMM"), "Thu 3 Dec");
        assert_eq!(said("DD/MM/YYYY"), "03/12/2026");
        assert_eq!(said("M/D/YYYY"), "12/3/2026");
        assert_eq!(said("[Day] D [of] MMMM"), "Day 3 of December");
        assert_eq!(said("[unclosed D"), "[unclosed 3");
        assert_eq!(said(""), "");
        assert_eq!(said("[a [b] [c D"), "a [b [c 3", "the first `]` closes");
        assert_eq!(said("[[ [ D"), "[[ [ 3", "none to close them");
        // The ordinal's suffix goes by the last digit, except for 11 to 13.
        let ordinals: Vec<String> = (1..=31)
            .map(|d| {
                let day: Date = format!("2026-12-{d:02}").parse().unwrap();
                format_day(day, "Do")
            })
            .collect();
        assert_eq!(
            ordinals.join(" "),
            "1st 2nd 3rd 4th 5th 6th 7th 8th 9th 10th 11th 12th 13th 14th 15th \
             16th 17th 18th 19th 20th 21st 22nd 23rd 24th 25th 26th 27th 28th \
             29th 30th 31st"
        );
        assert_eq!(format_day("0099-01-02".parse().unwrap(), "YYYY"), "0099");
    }

    #[test]
    fn creates_once() -> Result<()> {
        let graph = Graph::new();
        let date: Date = "2026-10-25".parse().unwrap();
        let day = ensure_journal(&graph, &Index::build(&graph)?, date)?;
        assert_eq!(graph.entity_name(day)?, "2026-10-25");
        assert_eq!(graph.text(graph.children(day)[0])?, "##journal(2026-10-25)");
        assert_eq!(ensure_journal(&graph, &Index::build(&graph)?, date)?, day);
        Ok(())
    }

    fn meta(text: &str) -> Vec<MetaProperty> {
        quiddity_syntax::parse_block(text).meta
    }

    #[test]
    fn the_first_journal_line_gives_the_day() {
        let day: Date = "2026-10-25".parse().unwrap();
        assert_eq!(date(&meta("##journal(2026-10-25)")), Some(day));
        assert_eq!(date(&meta("##Journal( 2026-10-25 )")), Some(day));
        assert_eq!(
            date(&meta("##journal(2026-10-25)\n##journal(2026-10-26)")),
            Some(day)
        );
        for not in [
            "",
            "##journal",
            "##journal(soon)",
            "##journal(2026-02-30)",
            "##journal:: 2026-10-25",
            "##journals(2026-10-25)",
        ] {
            assert_eq!(date(&meta(not)), None, "{not:?}");
        }
        assert_eq!(
            date(&meta("##journal(soon)\n##journal(2026-10-25)")),
            None,
            "only the first counts, so what is flagged is what is read"
        );
    }

    #[test]
    fn problems_are_said() {
        assert!(problems(&meta("##journal(2026-10-25)")).is_empty());
        assert!(problems(&meta("##tag:: [a]")).is_empty());
        assert_eq!(
            problems(&meta("##journal")),
            ["needs a day: ##journal(2026-10-25)"]
        );
        assert_eq!(
            problems(&meta("##journal(soon)")),
            ["must be a day written like 2026-10-25"]
        );
        assert_eq!(
            problems(&meta("##journal(2026-10-25)\n##journal(2026-10-26)")),
            ["an entity is the journal of one day only"]
        );
        assert_eq!(problems(&meta("##journal\n##journal(2026-10-26)")).len(), 2);
    }
}
