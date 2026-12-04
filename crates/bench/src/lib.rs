//! A made-up graph about the size of a large Logseq import, and what the
//! benchmarks do to it. The numbers it produces are in `docs/Performance.md`.
//!
//! `cargo bench -p quiddity-bench` runs them, and `docs/Benchmarks.md` says
//! how CI tracks them.
#![expect(
    clippy::unwrap_used,
    reason = "a benchmark failing to set up should panic"
)]

use std::sync::OnceLock;

use quiddity_core::{BlockId, Graph};
use quiddity_view::View;

/// Pages in the graph the Criterion benchmarks run on: the size of the Logseq
/// import that prompted `docs/Performance.md`.
pub const PAGES: usize = 3150;

/// Blocks under each page, each with a child.
pub const PER_PAGE: usize = 5;

/// How long the chain of entities each broader than the last is.
const CHAIN: usize = 300;

/// Seven pages in ten are journals; each has a properties block and
/// `per_page` blocks with a child, linking to other pages and to a name nobody
/// has made (so the index keeps a mention of each).
#[must_use]
pub fn graph(pages: usize, per_page: usize) -> Graph {
    let graph = Graph::new();
    for page in 0..pages {
        let name = if page % 10 < 7 {
            format!("2020-{:02}-{:02} #{page}", page % 12 + 1, page % 28 + 1)
        } else {
            format!("Topic {page}")
        };
        let root = graph.create_block(None, None, &name).unwrap();
        let props = format!("type:: note\nalias:: Alias {page}");
        graph.create_block(Some(root), None, &props).unwrap();
        for b in 0..per_page {
            let text = block_text(pages, per_page, page, b);
            let parent = graph.create_block(Some(root), None, &text).unwrap();
            graph
                .create_block(Some(parent), None, "a nested child with words")
                .unwrap();
        }
    }
    // A transitive property over a long chain, which is the worst case for
    // working out what each entity effectively has.
    let broader = graph.create_block(None, None, "broader").unwrap();
    graph
        .create_block(Some(broader), None, "type:: property\n##transitive")
        .unwrap();
    let mut previous = None;
    for link in 0..CHAIN {
        let root = graph
            .create_block(None, None, &format!("Chain {link}"))
            .unwrap();
        let props = previous.map_or_else(
            || "type:: note".to_owned(),
            |p| format!("type:: note\nbroader:: [[Chain {p}]]"),
        );
        graph.create_block(Some(root), None, &props).unwrap();
        previous = Some(link);
    }
    graph.commit();
    graph
}

/// The text of block `b` of page `page`: ordinary words, links to a page, an
/// alias and a name nobody has, and a tag.
#[must_use]
pub fn block_text(pages: usize, per_page: usize, page: usize, b: usize) -> String {
    format!(
        "Block {b} of page {page} mentioning [[Topic {}]] and [[Alias {}]] and [[Missing {}]] with some ordinary words to search for #tag{}",
        (page * 7 + b) % pages,
        (page * 13 + b) % pages,
        page * per_page + b,
        b % 5
    )
}

/// The graph as a snapshot, which is how the app starts.
#[must_use]
pub fn snapshot(pages: usize, per_page: usize) -> Vec<u8> {
    graph(pages, per_page).snapshot().unwrap()
}

/// The snapshot of the graph that the `scale` benchmarks all start from, made
/// once, since making it takes seconds.
#[must_use]
pub fn scale_snapshot() -> &'static [u8] {
    static SNAPSHOT: OnceLock<Vec<u8>> = OnceLock::new();
    SNAPSHOT.get_or_init(|| snapshot(PAGES, PER_PAGE))
}

/// A view over a graph as the app has it: loaded from a snapshot, indexed,
/// and with undo on.
#[must_use]
pub fn indexed(snapshot: &[u8]) -> View {
    let view = View::new(Graph::from_snapshot(snapshot).unwrap()).unwrap();
    view.graph().enable_undo();
    view
}

/// The first ordinary block of the first page, which is what the benchmarks
/// type in. (The page's own first block is its properties, which is the
/// slower case.)
#[must_use]
pub fn typed_in(view: &View) -> String {
    view.graph().children(first_page(view))[1].to_string()
}

/// The first page, as the view names it.
#[must_use]
pub fn first_page(view: &View) -> BlockId {
    view.graph().roots()[0]
}
