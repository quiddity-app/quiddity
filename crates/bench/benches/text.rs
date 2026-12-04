//! The parsers, which every import, every edit and every index build goes
//! through, and which nothing else (not Loro, not the index) takes part in.
#![expect(
    clippy::unwrap_used,
    reason = "a benchmark failing to set up should panic"
)]

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use quiddity_bench::{PAGES, block_text, graph};
use quiddity_core::outline::{Indent, export_entity, format_outline, parse_outline};
use quiddity_core::syntax::{parse_block, parse_properties_block};

fn blocks(c: &mut Criterion) {
    // What a graph is mostly made of: ordinary blocks with links and a tag.
    let ordinary: Vec<String> = (0..1000)
        .map(|n| block_text(PAGES, 5, n / 5, n % 5))
        .collect();
    let properties: Vec<String> = (0..1000)
        .map(|n| format!("type:: note\nalias:: Alias {n}\nbroader:: [[Chain {n}]]"))
        .collect();
    let mut group = c.benchmark_group("parse");
    group.bench_function("1000 ordinary blocks", |b| {
        b.iter(|| {
            for text in &ordinary {
                black_box(parse_block(black_box(text)));
            }
        });
    });
    group.bench_function("1000 properties blocks", |b| {
        b.iter(|| {
            for text in &properties {
                black_box(parse_properties_block(black_box(text)));
            }
        });
    });
    group.finish();
}

/// A page as the file it is exported to, which is what an import reads.
fn outlines(c: &mut Criterion) {
    let graph = graph(200, 20);
    let page = graph.roots()[0];
    let file = export_entity(&graph, page).unwrap();
    let outline = parse_outline(&file, Indent::Tabs);
    let mut group = c.benchmark_group("outline");
    group.bench_function("parse a page", |b| {
        b.iter(|| black_box(parse_outline(black_box(&file), Indent::Tabs)));
    });
    group.bench_function("parse a page from another tool", |b| {
        b.iter(|| black_box(parse_outline(black_box(&file), Indent::Auto)));
    });
    group.bench_function("format a page", |b| {
        b.iter(|| black_box(format_outline(black_box(&outline))));
    });
    group.finish();
}

criterion_group!(benches, blocks, outlines);
criterion_main!(benches);
