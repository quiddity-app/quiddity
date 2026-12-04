//! What a person waits for in a large graph, timed on the made-up graph in
//! `quiddity_bench`. Each is a whole-graph answer or the first one after an
//! edit, so a change that makes any of them worse shows.
//!
//! Wall-clock time, so Bencher compares it with a statistical threshold. The
//! cases are slow enough (tens of milliseconds) that a small sample is
//! enough.
#![expect(
    clippy::unwrap_used,
    reason = "a benchmark failing to set up should panic"
)]

use std::hint::black_box;
use std::time::Duration;

use criterion::measurement::WallTime;
use criterion::{BatchSize, BenchmarkGroup, Criterion, criterion_group, criterion_main};
use quiddity_bench::{first_page, indexed, scale_snapshot, typed_in};
use quiddity_core::Graph;
use quiddity_view::View;

/// The cases that cost hundreds of milliseconds can't afford Criterion's
/// default hundred samples.
fn slow<'a>(c: &'a mut Criterion, name: &str) -> BenchmarkGroup<'a, WallTime> {
    let mut group = c.benchmark_group(name);
    group
        .sample_size(10)
        .measurement_time(Duration::from_secs(8));
    group
}

/// Which way the next edit goes.
enum Keystroke {
    Type,
    Delete,
}

/// Types a character into a block, and the next time deletes it again, so
/// that the text, and so the graph, stays the same size however many times a
/// benchmark runs.
struct Typist {
    block: String,
    next: Keystroke,
}

impl Typist {
    fn new(block: String) -> Self {
        Self {
            block,
            next: Keystroke::Type,
        }
    }

    fn press(&mut self, view: &View) {
        match self.next {
            Keystroke::Type => view.splice_text(&self.block, 0, 0, "x").unwrap(),
            Keystroke::Delete => view.splice_text(&self.block, 0, 1, "").unwrap(),
        };
        self.next = match self.next {
            Keystroke::Type => Keystroke::Delete,
            Keystroke::Delete => Keystroke::Type,
        };
    }
}

fn startup(c: &mut Criterion) {
    let snapshot = scale_snapshot();
    let mut group = slow(c, "startup");
    // `iter` drops what the routine returns inside the timing, and a graph
    // that size takes a while to free: `iter_batched` drops it after.
    group.bench_function("load snapshot", |b| {
        b.iter_batched(
            || (),
            |()| Graph::from_snapshot(black_box(snapshot)).unwrap(),
            BatchSize::PerIteration,
        );
    });
    group.bench_function("first index", |b| {
        b.iter_batched(
            || Graph::from_snapshot(snapshot).unwrap(),
            |graph| View::new(graph).unwrap(),
            BatchSize::PerIteration,
        );
    });
    group.finish();
}

/// The first query after an edit, which is when the index is brought up to
/// date, for each kind of edit.
fn editing(c: &mut Criterion) {
    let snapshot = scale_snapshot();
    let mut group = slow(c, "after an edit");

    // In place: no scan and no rebuild.
    let view = indexed(snapshot);
    let mut typist = Typist::new(typed_in(&view));
    group.bench_function("typing in an ordinary block", |b| {
        b.iter(|| {
            typist.press(&view);
            black_box(view.link_matches("Topic 1").unwrap())
        });
    });

    // The index is built again: the case Enter and Tab hit, and the likeliest
    // cause of their lag in the app.
    let view = indexed(snapshot);
    let page = first_page(&view).to_string();
    group.bench_function("making a block", |b| {
        b.iter(|| {
            view.create_block(&page, None, "new").unwrap();
            black_box(view.search_titles("a", 5).unwrap())
        });
    });

    // The name is what the index is made of, so this rebuilds it too.
    let view = indexed(snapshot);
    let mut typist = Typist::new(first_page(&view).to_string());
    group.bench_function("typing in a name", |b| {
        b.iter(|| {
            typist.press(&view);
            black_box(view.search_titles("a", 5).unwrap())
        });
    });
    group.finish();
}

/// What the All entities page and the search panel ask for.
fn queries(c: &mut Criterion) {
    let snapshot = scale_snapshot();
    let view = indexed(snapshot);
    let mut typist = Typist::new(typed_in(&view));
    let mut group = slow(c, "queries");
    // The first `summaries()` reads the whole history, once; after that it
    // answers an edit, which is what the page asks for.
    view.summaries().unwrap();
    group.bench_function("summaries after typing", |b| {
        b.iter(|| {
            typist.press(&view);
            black_box(view.summaries().unwrap())
        });
    });
    group.bench_function("search text", |b| {
        b.iter(|| black_box(view.search_text("ordinary words", 20).unwrap()));
    });
    group.bench_function("search titles", |b| {
        b.iter(|| black_box(view.search_titles("topic 12", 20).unwrap()));
    });
    group.finish();
}

/// Sync: a device that is behind takes what another has done since.
fn syncing(c: &mut Criterion) {
    let snapshot = scale_snapshot();
    let behind = Graph::from_snapshot(snapshot).unwrap();
    let ahead = Graph::from_snapshot(snapshot).unwrap();
    // A burst of typing and a few new blocks, as a minute of someone's work.
    let page = ahead.roots()[0];
    let typed_in = ahead.children(page)[1];
    for _ in 0..200 {
        ahead.splice_text(typed_in, 0, 0, "x").unwrap();
    }
    for _ in 0..50 {
        ahead.create_block(Some(page), None, "new").unwrap();
    }
    ahead.commit();
    let updates = ahead.updates_since(&behind.version()).unwrap();
    let mut group = slow(c, "sync");
    // The graph is borrowed, so that it is freed after the timing.
    group.bench_function("import an update", |b| {
        b.iter_batched_ref(
            || Graph::from_snapshot(snapshot).unwrap(),
            |graph| graph.import(black_box(&updates)).unwrap(),
            BatchSize::PerIteration,
        );
    });
    group.finish();
}

criterion_group!(benches, startup, editing, queries, syncing);
criterion_main!(benches);
