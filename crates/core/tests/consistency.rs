//! The consistency check reports what earlier versions could have left in a
//! graph, and changes nothing.

use quiddity_core::{BlockId, Finding, Graph, Result, check_consistency};

fn entity(graph: &Graph, name: &str, props: &str) -> Result<BlockId> {
    let id = graph.create_block(None, None, name)?;
    graph.create_block(Some(id), None, props)?;
    Ok(id)
}

#[test]
fn a_tidy_graph_has_nothing_to_report() -> Result<()> {
    let graph = Graph::new();
    entity(&graph, "2026-10-25", "##journal(2026-10-25)")?;
    entity(&graph, "Skye", "type:: place")?;
    graph.commit();
    assert_eq!(check_consistency(&graph)?, []);
    Ok(())
}

#[test]
fn a_page_with_a_journal_line_for_another_name_is_reported() -> Result<()> {
    let graph = Graph::new();
    entity(&graph, "2026-10-25", "##journal(2026-10-25)")?;
    let diary = entity(&graph, "Trip diary", "##journal(2026-10-25)")?;
    graph.commit();
    assert_eq!(
        check_consistency(&graph)?,
        [Finding::JournalNotNamedForDay {
            page: diary,
            name: "Trip diary".into(),
            day: "2026-10-25".parse().unwrap(),
        }]
    );
    Ok(())
}

/// Two journals for one day that nothing has merged yet: the later one holds
/// a block the kept one doesn't, so the report says so rather than letting it
/// pass for tidy. Once merged, it has nothing left.
#[test]
fn a_hidden_duplicate_that_still_holds_blocks_is_reported() -> Result<()> {
    let graph = Graph::new();
    let kept = entity(&graph, "2026-10-25", "##journal(2026-10-25)")?;
    let copy = entity(&graph, "2026-10-25", "##journal(2026-10-25)")?;
    graph.create_block(Some(copy), None, "Walked up the hill")?;
    graph.commit();
    let found = check_consistency(&graph)?;
    assert_eq!(
        found,
        [Finding::DuplicateWithContent {
            page: copy,
            name: "2026-10-25".into(),
            kept: "2026-10-25".into(),
        }]
    );
    assert!(found[0].to_string().contains("holds content"));

    let index = quiddity_core::Index::build(&graph)?;
    quiddity_core::merge_duplicates(&graph, &index, &[graph.node_id()])?;
    graph.commit();
    assert_eq!(check_consistency(&graph)?, [], "kept: {kept:?}");
    Ok(())
}

/// The index names a page by its first line, so a copy with more text there is
/// hidden along with it, though nothing else about it differs.
#[test]
fn a_hidden_copy_with_more_text_on_its_own_line_is_reported() -> Result<()> {
    let graph = Graph::new();
    entity(&graph, "2026-10-25", "##journal(2026-10-25)")?;
    let copy = entity(
        &graph,
        "2026-10-25\nProse only here",
        "##journal(2026-10-25)",
    )?;
    graph.commit();
    let found = check_consistency(&graph)?;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].page(), copy);
    Ok(())
}
