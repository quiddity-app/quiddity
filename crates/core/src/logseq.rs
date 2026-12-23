//! What an import of a Logseq graph reads differently from one of Quiddity's
//! own exports.

use quiddity_syntax::{
    Value, format_property_line, normalise_name, parse_line_value, parse_property_line,
};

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
