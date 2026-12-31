//! An index is built in parallel, and must say the same however many threads
//! it was built by.

use quiddity_core::{Graph, Index, Result};

/// Enough blocks to be shared out, with what depends on the order things are
/// read in: two entities of one name, links nobody has a page for, and a
/// chain of values each derived from the one before.
fn graph() -> Result<Graph> {
    let graph = Graph::new();
    let broader = graph.create_block(None, None, "broader")?;
    graph.create_block(Some(broader), None, "type:: property\n##transitive")?;
    for n in 0..200 {
        // Every fiftieth name is used again, so links to it are ambiguous.
        let name = format!("Page {}", n % 150);
        let page = graph.create_block(None, None, &name)?;
        let properties = format!("broader:: [[Page {}]]\nalias:: A{n}", (n + 1) % 40);
        graph.create_block(Some(page), None, &properties)?;
        for b in 0..3 {
            let text = format!("[[Page {}]] [[Missing {}]] #tag{b}", n * 7 % 150, n % 9);
            graph.create_block(Some(page), None, &text)?;
        }
    }
    graph.commit();
    Ok(graph)
}

/// What an index says, in the order it says it.
fn said(index: &Index) -> String {
    let entities: Vec<_> = index
        .entities()
        .map(|e| {
            (
                e.id,
                &e.name,
                index.canonical(e.id),
                index.backlinks(e.id),
                index.effective_properties(e.id),
            )
        })
        .collect();
    let mentions: Vec<_> = index.mentions().collect();
    let keys: Vec<_> = index.undefined_keys().collect();
    format!("{entities:?}\n{mentions:?}\n{keys:?}")
}

#[test]
fn the_number_of_threads_changes_nothing() -> Result<()> {
    let blocks = graph()?.scan()?;
    let built = |threads| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .expect("a pool")
            .install(|| said(&Index::from_scan(&blocks)))
    };
    let alone = built(1);
    for _ in 0..5 {
        assert_eq!(built(8), alone);
    }
    Ok(())
}
