//! The outline text format, independent of the graph.

mod common;

use std::fmt::Write as _;

use proptest::collection::vec;
use proptest::option;
use proptest::prelude::*;
use quiddity_core::outline::{Indent, Outline, OutlineBlock, format_outline, parse_outline};

fn blocks(
    text: impl Strategy<Value = String> + Clone + 'static,
) -> impl Strategy<Value = Vec<OutlineBlock>> {
    let leaf = text.clone().prop_map(|text| OutlineBlock {
        text,
        children: Vec::new(),
    });
    let block = leaf.prop_recursive(3, 24, 4, move |inner| {
        (text.clone(), vec(inner, 0..4))
            .prop_map(|(text, children)| OutlineBlock { text, children })
    });
    vec(block, 0..5)
}

fn outline(
    text: impl Strategy<Value = String> + Clone + 'static,
) -> impl Strategy<Value = Outline> {
    (
        any::<String>(),
        option::of(common::property_lines()),
        blocks(text),
    )
        .prop_map(|(title, properties, blocks)| Outline {
            title: Some(title),
            properties,
            blocks,
        })
}

/// Writes an outline as another tool might: spaces rather than tabs.
fn with_spaces(outline: &Outline, per_level: usize) -> String {
    fn write(out: &mut String, block: &OutlineBlock, depth: usize, per_level: usize) {
        let indent = " ".repeat(depth * per_level);
        for (i, line) in block.text.split('\n').enumerate() {
            let marker = if i == 0 { "- " } else { "  " };
            writeln!(out, "{indent}{marker}{line}").expect("formatting into a String failed");
        }
        for child in &block.children {
            write(out, child, depth + 1, per_level);
        }
    }
    let mut out = String::new();
    if let Some(title) = &outline.title {
        writeln!(out, "title:: {title}").expect("formatting into a String failed");
    }
    if let Some(props) = &outline.properties {
        writeln!(out, "{props}").expect("formatting into a String failed");
    }
    out.push('\n');
    for block in &outline.blocks {
        write(&mut out, block, 0, per_level);
    }
    out
}

proptest! {
    /// Quiddity's own format is lossless for any text at all.
    #[test]
    fn own_format_round_trips(outline in outline(common::text())) {
        let text = format_outline(&outline);
        prop_assert_eq!(parse_outline(&text, Indent::Tabs), outline, "{}", text);
    }

    /// Files indented with spaces nest by width. Their text is limited to
    /// lines a person might write, since a continuation line starting with
    /// `- ` is a bullet in such files.
    #[test]
    fn space_indented_files_nest_by_width(
        outline in outline("[a-z#:()\\[\\]][a-z#:()\\[\\] ]{0,8}(\n[a-z#:()\\[\\]][a-z ]{0,8}){0,2}"),
        title in "[A-Za-z]([A-Za-z ]{0,8}[A-Za-z])?",
        per_level in 2usize..5,
    ) {
        let outline = Outline { title: Some(title), ..outline };
        let text = with_spaces(&outline, per_level);
        prop_assert_eq!(parse_outline(&text, Indent::Auto), outline, "{}", text);
    }
}

#[test]
fn a_byte_order_mark_is_not_part_of_the_text() {
    for indent in [Indent::Tabs, Indent::Auto] {
        let outline = parse_outline(
            "\u{FEFF}title:: Bom Page\ntype:: person\n\n- hello\n",
            indent,
        );
        assert_eq!(outline.title.as_deref(), Some("Bom Page"));
        assert_eq!(outline.properties.as_deref(), Some("type:: person"));
        assert_eq!(outline.blocks.len(), 1);
    }
}

#[test]
fn a_file_with_crlf_throughout_reads_as_if_it_had_lf() {
    let lf = "title:: Crlf\n\n- one\n-\n- two\n\t- child\n";
    let crlf = lf.replace('\n', "\r\n");
    assert_eq!(
        parse_outline(&crlf, Indent::Tabs),
        parse_outline(lf, Indent::Tabs)
    );
}

#[test]
fn a_carriage_return_among_bare_line_feeds_is_the_blocks_own() {
    let outline = parse_outline("- one\r\n  more\n- two\n", Indent::Tabs);
    assert_eq!(outline.blocks[0].text, "one\r\nmore");
}

#[test]
fn text_ending_in_a_carriage_return_is_not_mistaken_for_crlf() {
    // Found by fuzzing: the only line break in the file is `\r\n`.
    let outline = Outline {
        blocks: vec![OutlineBlock {
            text: "one\r".to_owned(),
            children: Vec::new(),
        }],
        ..Outline::default()
    };
    let text = format_outline(&outline);
    assert_eq!(parse_outline(&text, Indent::Tabs), outline);
    assert_eq!(format_outline(&parse_outline(&text, Indent::Tabs)), text);
}
