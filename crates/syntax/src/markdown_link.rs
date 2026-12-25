//! Markdown's own links, `[label](target)`, as other programs write them.

use std::ops::Range;

use crate::parse::{Scanner, advance_fence, skip_code_span};

/// A Markdown link, `[label](target)`, or an image, `![label](target)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkdownLink {
    /// Where it is in the text, in bytes, with an image's `!`.
    pub span: Range<usize>,
    /// The label, as written.
    pub label: String,
    /// Where it goes, without the title that may follow, or the `<>` that may
    /// be round it.
    pub target: String,
}

/// The Markdown links in a block's text, in order: not those in code, nor one
/// inside another's label. The label's brackets have to balance, and so do the
/// target's parentheses, which may have spaces in it: [Logseq] writes a
/// file's name as it is.
///
/// [Logseq]: https://logseq.com
#[must_use]
pub fn markdown_links(text: &str) -> Vec<MarkdownLink> {
    let mut out = Vec::new();
    let mut fence = None;
    let mut start = 0;
    for line in text.split('\n') {
        if !advance_fence(&mut fence, line) {
            links_in_line(line, start, &mut out);
        }
        start += line.len() + 1;
    }
    out
}

fn links_in_line(line: &str, start: usize, out: &mut Vec<MarkdownLink>) {
    let mut sc = Scanner::new(line);
    while let Some(c) = sc.peek() {
        let at = sc.pos;
        match c {
            '`' => skip_code_span(&mut sc),
            '!' | '[' => match markdown_link(sc.rest()) {
                Some((written, label, target)) => {
                    sc.eat(written);
                    out.push(MarkdownLink {
                        span: start + at..start + sc.pos,
                        label: label.to_owned(),
                        target: target.to_owned(),
                    });
                }
                None => {
                    sc.bump();
                }
            },
            _ => {
                if sc.eat_escape().is_none() {
                    sc.bump();
                }
            }
        }
    }
}

/// Reads a link from the start of `text`: all of it, its label and its target.
fn markdown_link(text: &str) -> Option<(&str, &str, &str)> {
    let body = text.strip_prefix('!').unwrap_or(text).strip_prefix('[')?;
    let (label, rest) = closed(body, '[', ']')?;
    let (target, rest) = closed(rest.strip_prefix('(')?, '(', ')')?;
    let target = target.trim();
    // `(cat.png "The cat")`.
    let target = match target.split_once(" \"") {
        Some((path, title)) if title.ends_with('"') => path.trim_end(),
        _ => target,
    };
    let target = target
        .strip_prefix('<')
        .and_then(|t| t.strip_suffix('>'))
        .unwrap_or(target);
    let written = &text[..text.len() - rest.len()];
    Some((written, label, target))
}

/// What is before and after the bracket that closes one opened just before
/// `text`.
fn closed(text: &str, open: char, close: char) -> Option<(&str, &str)> {
    let mut depth = 0;
    let mut sc = Scanner::new(text);
    while let Some(c) = sc.peek() {
        if sc.eat_escape().is_some() {
            continue;
        }
        let at = sc.pos;
        sc.bump();
        if c == open {
            depth += 1;
        } else if c == close && depth == 0 {
            return Some((&text[..at], sc.rest()));
        } else if c == close {
            depth -= 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn links(text: &str) -> Vec<(String, String, String)> {
        markdown_links(text)
            .into_iter()
            .map(|l| (text[l.span].to_owned(), l.label, l.target))
            .collect()
    }

    fn one(span: &str, label: &str, target: &str) -> Vec<(String, String, String)> {
        vec![(span.to_owned(), label.to_owned(), target.to_owned())]
    }

    #[test]
    fn a_link_or_an_image() {
        assert_eq!(
            links("see [a cat](cat.png)!"),
            one("[a cat](cat.png)", "a cat", "cat.png")
        );
        assert_eq!(links("é ![](cat.png)"), one("![](cat.png)", "", "cat.png"));
        assert_eq!(links("one\n[b](c)"), one("[b](c)", "b", "c"));
        assert_eq!(links("[a](b)[c](d)").len(), 2);
    }

    #[test]
    fn brackets_balance_and_titles_are_left_out() {
        for (text, label, target) in [
            ("[a [b] c](my cat (1).png)", "a [b] c", "my cat (1).png"),
            (r"[a \] b](c\).png)", r"a \] b", r"c\).png"),
            ("[a](<b c.png>)", "a", "b c.png"),
            ("[a]( b.png  \"The b\" )", "a", "b.png"),
            ("[a](b \"c.png)", "a", "b \"c.png"),
            ("[![a](b)](c)", "![a](b)", "c"),
        ] {
            assert_eq!(links(text), one(text, label, target), "{text}");
        }
    }

    #[test]
    fn what_is_not_a_link() {
        for text in [
            "[[Page]]",
            "[a] (b)",
            "[a](b",
            "[a",
            "(b)",
            "`[a](b)`",
            r"\[a](b)",
            "```\n[a](b)\n```",
            "~~~\n[a](b)",
        ] {
            assert_eq!(links(text), [], "{text}");
        }
        assert_eq!(links("[a [b](c)"), one("[b](c)", "b", "c"));
        assert_eq!(links("```\nx\n```\n[b](c)"), one("[b](c)", "b", "c"));
    }

    proptest! {
        /// Links come in order, each written where it says.
        #[test]
        fn links_are_where_they_say(text in r#"([\[\]()!`\\" <>~aé]|\n|\[a\]\(b\)|```){0,24}"#) {
            let mut end = 0;
            for link in markdown_links(&text) {
                prop_assert!(link.span.start >= end);
                end = link.span.end;
                let written = &text[link.span];
                prop_assert!(!written.contains('\n'));
                let (label, rest) = written
                    .trim_start_matches('!')[1..]
                    .split_at(link.label.len());
                prop_assert_eq!(label, link.label);
                prop_assert!(rest.starts_with("](") && rest.ends_with(')'));
                prop_assert!(rest.contains(&link.target));
            }
        }
    }
}
