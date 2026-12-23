//! What an import of a Logseq graph reads differently from one of Quiddity's
//! own exports.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use jiff::civil::Date;
use quiddity_syntax::{
    PropertyStyle, Value, format_property_line, normalise_name, parse_block, parse_line_value,
    parse_property_line,
};
use tracing::warn;

use crate::files::read_unless_link;
use crate::journal::format_day;
use crate::outline::{Outline, OutlineBlock};

/// How a graph that doesn't say writes a day in a link: `Oct 25th, 2026`.
const DEFAULT_FORMAT: &str = "MMM Do, YYYY";

/// Another common one, read whatever the graph says: `25th October 2026`.
const LONG_FORMAT: &str = "Do MMMM YYYY";

/// The days that are linked to, with the names they are linked to by.
pub(crate) type LinkedDays = BTreeMap<Date, BTreeSet<String>>;

/// The days that the pages of the Logseq graph in `dir` link to by a name for
/// the day, in a link or as a tag (`#[[Oct 25th, 2026]]`, which is a link
/// too), written as the graph's own date format has it.
pub(crate) fn linked_days<'a>(
    dir: &Path,
    outlines: impl Iterator<Item = &'a Outline>,
) -> LinkedDays {
    let mut names = Names::new([date_format(dir), LONG_FORMAT.to_owned()]);
    let mut days = LinkedDays::new();
    for outline in outlines {
        if let Some(properties) = &outline.properties {
            read_links(properties, &mut names, &mut days);
        }
        walk(&outline.blocks, &mut names, &mut days);
    }
    days
}

fn walk(blocks: &[OutlineBlock], names: &mut Names, days: &mut LinkedDays) {
    for block in blocks {
        read_links(&block.text, names, days);
        walk(&block.children, names, days);
    }
}

fn read_links(text: &str, names: &mut Names, days: &mut LinkedDays) {
    let block = parse_block(text);
    let tags = block
        .properties
        .iter()
        .filter(|p| p.style == PropertyStyle::Inline)
        .map(|p| &p.key);
    for name in block.links.iter().map(|l| &l.name).chain(tags) {
        if let Some((day, name)) = names.read(name) {
            days.entry(day).or_default().insert(name);
        }
    }
}

/// The `alias` line that lets links by these names find a day's journal.
/// There is always at least one name.
pub(crate) fn alias_line(names: &BTreeSet<String>) -> String {
    let names = names.iter().cloned().map(Value::Text).collect();
    format_property_line("alias", one_or_list(names).as_ref())
}

/// Reads names of days in any of some formats, by writing every day of the
/// years a name might be about, so that a name that isn't quite one (`1th
/// January 2026`) isn't taken for it.
struct Names {
    formats: BTreeSet<String>,
    /// Each day of the years looked at so far, by its normalised name, with
    /// how the format writes it. `None` is a name that two days have.
    years: HashMap<i16, HashMap<String, Option<(Date, String)>>>,
}

impl Names {
    fn new(formats: impl IntoIterator<Item = String>) -> Self {
        Self {
            formats: formats.into_iter().collect(),
            years: HashMap::new(),
        }
    }

    /// The day `name` is a name for, whatever its case, and the name as the
    /// format writes it. A day written `2026-10-25` needs no other name.
    fn read(&mut self, name: &str) -> Option<(Date, String)> {
        let name = normalise_name(name);
        let years: BTreeSet<i16> = name
            .as_bytes()
            .windows(4)
            .filter(|w| w.iter().all(u8::is_ascii_digit))
            .filter_map(|w| str::from_utf8(w).ok()?.parse().ok())
            .collect();
        years
            .into_iter()
            .find_map(|year| self.year(year).get(&name).cloned().flatten())
            .filter(|(day, _)| name != day.to_string())
    }

    fn year(&mut self, year: i16) -> &HashMap<String, Option<(Date, String)>> {
        self.years.entry(year).or_insert_with(|| {
            let mut names = HashMap::new();
            let first = Date::constant(year, 1, 1);
            for day in first.series(jiff::Span::new().days(1)) {
                if day.year() != year {
                    break;
                }
                for format in &self.formats {
                    let name = format_day(day, format);
                    names
                        .entry(normalise_name(&name))
                        .and_modify(|taken| *taken = None)
                        .or_insert(Some((day, name)));
                }
            }
            names
        })
    }
}

/// The format in which the graph in `dir` writes a day, from its
/// `logseq/config.edn`, as [`format_day`] reads it. Logseq's default if it
/// doesn't say, or says something `format_day` can't write.
fn date_format(dir: &Path) -> String {
    let logseq = dir.join("logseq");
    let written = (!logseq.is_symlink())
        .then(|| read_unless_link(&logseq.join("config.edn")).ok())
        .flatten()
        .and_then(|config| title_format(&config).map(str::to_owned));
    let Some(written) = written else {
        return DEFAULT_FORMAT.to_owned();
    };
    translate(&written).unwrap_or_else(|| {
        warn!(format = written, "links to days in this format aren't read");
        DEFAULT_FORMAT.to_owned()
    })
}

/// The value of `:journal/page-title-format` in a `config.edn`. Comments,
/// from a `;` at the start of a line, are how the file Logseq makes shows
/// what else could be set.
fn title_format(config: &str) -> Option<&str> {
    config
        .lines()
        .filter(|line| !line.trim_start().starts_with(';'))
        .find_map(|line| {
            let (_, value) = line.split_once(":journal/page-title-format")?;
            let (format, _) = value.trim_start().strip_prefix('"')?.split_once('"')?;
            Some(format)
        })
}

/// Logseq's pattern for a date (`MMM do, yyyy`) as [`format_day`]'s
/// (`MMM Do, YYYY`), or `None` if it asks for something that has no equal
/// there.
fn translate(pattern: &str) -> Option<String> {
    // Longest first, so that `dd` isn't read as two of `d`.
    const TOKENS: [(&str, &str); 12] = [
        ("EEEE", "dddd"),
        ("EEE", "ddd"),
        ("EE", "ddd"),
        ("E", "ddd"),
        ("do", "Do"),
        ("dd", "DD"),
        ("d", "D"),
        ("MMMM", "MMMM"),
        ("MMM", "MMM"),
        ("MM", "MM"),
        ("M", "M"),
        ("yyyy", "YYYY"),
    ];
    let mut out = String::new();
    let mut rest = pattern;
    'next: while let Some(c) = rest.chars().next() {
        if let Some(quoted) = rest.strip_prefix('\'') {
            let (text, after) = quoted.split_once('\'')?;
            out.extend(["[", text, "]"]);
            rest = after;
            continue;
        }
        for (theirs, ours) in TOKENS {
            if let Some(after) = rest.strip_prefix(theirs) {
                out.push_str(ours);
                rest = after;
                continue 'next;
            }
        }
        if c.is_ascii_alphabetic() {
            return None;
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    Some(out)
}

/// Rewrites the lines of a page's properties that hold several values where
/// Logseq reads them so: `alias` and `tags`, whose values it separates with
/// commas. Here a comma on a property line means nothing, and tags are written
/// `##tag`. Any other line, and one whose brackets don't balance, is kept.
pub(crate) fn read_lists(properties: &str) -> String {
    properties
        .lines()
        .map(|line| list_line(line).unwrap_or_else(|| line.to_owned()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The line written for Quiddity, if it is one to rewrite.
fn list_line(line: &str) -> Option<String> {
    let (key, _) = parse_property_line(line)?;
    let (_, written) = line.split_once("::")?;
    match normalise_name(&key).as_str() {
        "alias" => {
            let names = items(written)?;
            Some(format_property_line(&key, Some(&one_or_list(names)?)))
        }
        "tags" => {
            let tags = items(written)?.into_iter().map(untagged).collect();
            let line = format_property_line("tag", Some(&one_or_list(tags)?));
            Some(format!("##{line}"))
        }
        _ => None,
    }
}

/// The values between the commas, or in the brackets if it is a list already.
/// Commas in links and in quotes separate nothing.
fn items(written: &str) -> Option<Vec<Value>> {
    let written = written.trim();
    let list = match parse_line_value(written) {
        list @ Value::List(_) => list,
        // The space is so that a link at the start isn't read as `[[[`.
        _ => parse_line_value(&format!("[ {written}]")),
    };
    let Value::List(mut items) = list else {
        return None;
    };
    items.retain(|item| !matches!(item, Value::Text(text) if text.trim().is_empty()));
    Some(items)
}

fn one_or_list(mut items: Vec<Value>) -> Option<Value> {
    match items.len() {
        0 => None,
        1 => items.pop(),
        _ => Some(Value::List(items)),
    }
}

/// `#tag` and `#[[a tag]]` without the `#`, which Logseq allows in `tags`.
fn untagged(value: Value) -> Value {
    match &value {
        Value::Text(text) => match text.strip_prefix('#') {
            Some(tag) => parse_line_value(tag),
            None => value,
        },
        _ => value,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        /// Whatever day it is, each format's name for it reads back as that
        /// day, in any case.
        #[test]
        fn a_days_name_reads_back(
            days in -600_000i32..2_000_000,
            format in prop::sample::select(vec![DEFAULT_FORMAT, LONG_FORMAT, "dddd, DD/MM/YYYY", "YYYYMMDD"]),
        ) {
            let day = Date::constant(1970, 1, 1) + jiff::Span::new().days(days);
            let name = format_day(day, format);
            let mut names = Names::new([DEFAULT_FORMAT.to_owned(), format.to_owned()]);
            prop_assert_eq!(names.read(&name.to_uppercase()), Some((day, name)));
        }
    }

    #[test]
    fn only_a_day_written_as_the_format_writes_it_is_one() {
        let mut names = Names::new([LONG_FORMAT, "DMYYYY", "YYYY-MM-DD"].map(str::to_owned));
        let mut day = |name| names.read(name).map(|(day, _)| day.to_string());
        assert_eq!(day("1st  January 2026").as_deref(), Some("2026-01-01"));
        assert_eq!(day("3012026").as_deref(), Some("2026-01-30"));
        for name in [
            "1th January 2026",
            "31st June 2026",
            "1st January",
            "1st January 26",
            "Jan 1st, 2026",
            "2026",
            "2026-01-01",
            // The 1st of November, or the 11th of January.
            "1112026",
            "",
        ] {
            assert_eq!(day(name), None, "{name}");
        }
    }

    #[test]
    fn the_format_is_the_one_set_in_the_config() {
        let config = "{:meta/version 1\n ;; :journal/page-title-format \"yyyy\"\n \
                      :journal/page-title-format \"EEE, dd/MM/yyyy\" ; ours\n}";
        assert_eq!(title_format(config), Some("EEE, dd/MM/yyyy"));
        assert_eq!(title_format("{:journal/page-title-format nil}"), None);
        for (theirs, ours) in [
            ("MMM do, yyyy", Some("MMM Do, YYYY")),
            ("EEEE d MMMM yyyy", Some("dddd D MMMM YYYY")),
            ("E, dd-MM-yyyy", Some("ddd, DD-MM-YYYY")),
            ("EE M", Some("ddd M")),
            ("d 'of' MMMM", Some("D [of] MMMM")),
            ("d 'of", None),
            ("dd.MM.yy", None),
        ] {
            assert_eq!(translate(theirs).as_deref(), ours, "{theirs}");
        }
    }

    #[test]
    fn commas_separate_the_values_of_alias_and_tags_alone() {
        for (logseq, quiddity) in [
            ("alias:: Mine, Other", "alias:: [Mine, Other]"),
            ("Alias:: Mine, Other,", "Alias:: [Mine, Other]"),
            ("alias:: Mine", "alias:: Mine"),
            ("alias:: [[Mine, all]], b", "alias:: [ [[Mine, all]], b]"),
            ("alias:: [Mine, Other]", "alias:: [Mine, Other]"),
            ("alias::", "alias::"),
            ("tags:: a, #b, #[[c d]]", "##tag:: [a, b, [[c d]]]"),
            ("tags:: [[a]], [[b]]", "##tag:: [ [[a]], [[b]]]"),
            ("tags:: a", "##tag:: a"),
            ("tags:: ,", "tags:: ,"),
            // Brackets that don't balance could mean anything.
            ("tags:: a], b", "tags:: a], b"),
            ("place:: Leith, Edinburgh", "place:: Leith, Edinburgh"),
            ("#a", "#a"),
        ] {
            assert_eq!(read_lists(logseq), quiddity);
        }
        assert_eq!(read_lists("x:: y\ntags:: a"), "x:: y\n##tag:: a");
    }
}
