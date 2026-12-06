//! The small paths that run on every keystroke, counted in instructions by
//! Gungraun (Valgrind's Callgrind) rather than timed.
//!
//! An instruction count is the same on every run and every machine, so a
//! shared CI runner's noise can't hide, or fake, a change of a few percent in
//! something that takes microseconds. The setup of each case runs under
//! Valgrind too, and is slow there, so the graph is small: what these show
//! is that typing costs the same in a graph of any size, not how much a large
//! one costs (`scale` does).
#![expect(
    clippy::unwrap_used,
    reason = "a benchmark failing to set up should panic"
)]
// Not `expect`: only some toolchains' Clippy sees the `exit` in what `main!`
// writes.
#![allow(
    clippy::exit,
    reason = "the harness that Gungraun's `main!` writes ends the process"
)]

use std::hint::black_box;

use gungraun::{library_benchmark, library_benchmark_group, main};
use quiddity_bench::{block_text, indexed, snapshot, typed_in};
use quiddity_core::outline::{Indent, Outline, format_outline, parse_outline};
use quiddity_core::syntax::{Block, parse_block};
use quiddity_view::View;

fn typing_view() -> (View, String) {
    let view = indexed(&snapshot(100, 5));
    let block = typed_in(&view);
    // The first edit and the first query after it do work that no later one
    // does, and the benchmark is a keystroke in a graph already being typed
    // in: one is made and undone here.
    view.splice_text(&block, 0, 0, "x").unwrap();
    view.link_matches("Topic 1").unwrap();
    view.splice_text(&block, 0, 1, "").unwrap();
    view.link_matches("Topic 1").unwrap();
    (view, block)
}

#[library_benchmark]
#[bench::ordinary(block_text(100, 5, 7, 3))]
#[bench::properties("type:: note\nalias:: Alias 7\nbroader:: [[Chain 6]]".to_owned())]
fn parse_one_block(text: String) -> Block {
    black_box(parse_block(black_box(&text)))
}

#[library_benchmark]
#[bench::five_blocks("- one #tag\n\t- two [[Link]]\n- three\n\t- four\n- five".to_owned())]
fn parse_one_outline(src: String) {
    black_box(parse_outline(black_box(&src), Indent::Tabs));
}

/// A page as the file it is exported to, which is what an import reads: the
/// title and properties, a blank line, then twenty blocks with a child each,
/// like `graph`'s.
fn page_file() -> String {
    let mut file = vec!["title:: Topic 7\ntype:: note\nalias:: Alias 7\n\n".to_owned()];
    for b in 0..20 {
        file.push("- ".to_owned());
        file.push(block_text(100, 20, 7, b));
        file.push("\n\t- a nested child with words\n".to_owned());
    }
    file.concat()
}

fn page_outline() -> Outline {
    parse_outline(&page_file(), Indent::Tabs)
}

#[library_benchmark]
#[bench::page(page_file())]
fn parse_a_page(file: String) -> Outline {
    black_box(parse_outline(black_box(&file), Indent::Tabs))
}

// What an import of another tool's files does: it has to work out the indent.
#[library_benchmark]
#[bench::page(page_file())]
fn parse_a_page_from_another_tool(file: String) -> Outline {
    black_box(parse_outline(black_box(&file), Indent::Auto))
}

// The outline is returned, so that it is dropped after the count stops: freeing
// every block would otherwise be counted as part of writing the page.
#[library_benchmark(setup = page_outline)]
#[bench::page()]
fn format_a_page(outline: Outline) -> (String, Outline) {
    let file = black_box(format_outline(black_box(&outline)));
    (file, outline)
}

// The view is returned, so that it is dropped after the count stops: freeing
// a whole graph is most of what the benchmark would otherwise measure.
#[library_benchmark(setup = typing_view)]
#[bench::in_place()]
fn typing_in_an_ordinary_block((view, block): (View, String)) -> (View, Vec<String>) {
    view.splice_text(black_box(&block), 0, 0, "x").unwrap();
    let matches = black_box(view.link_matches("Topic 1").unwrap());
    (view, matches)
}

library_benchmark_group!(
    name = hot;
    benchmarks = parse_one_block, parse_one_outline, parse_a_page, parse_a_page_from_another_tool, format_a_page, typing_in_an_ordinary_block
);

main!(library_benchmark_groups = hot);
