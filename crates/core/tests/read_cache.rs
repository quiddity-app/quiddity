//! Building the index again from a cache of what each block read as is the
//! same as building it from nothing, whatever changed in between.

use proptest::prelude::*;
use quiddity_core::{BlockId, Graph, Index, ReadCache, Result};

/// Text weighted towards what the index reads: links, tags, properties, a
/// schema line, a block id, and plain words.
fn text() -> impl Strategy<Value = String> {
    prop_oneof![
        3 => proptest::sample::select(vec![
            "plain words",
            "see [[Alpha]] and [[Beta #key(v)]]",
            "a #tag and [[Gamma]]",
            "type:: Alpha",
            "type:: Beta\nalias:: Bee",
            "key:: [[Alpha]], plain",
            "alias:: Alpha",
            "##value-type(ref)\nkey:: Gamma",
            "##id\nmore words",
            "",
        ]).prop_map(str::to_owned),
        1 => "[a-zA-Z#:\\[\\]() \n]{0,24}",
    ]
}

/// Three entities, each a name, a first child that may be a properties block
/// and a note, so edits can land on a root, a first child or a note.
fn graph() -> Result<(Graph, Vec<BlockId>)> {
    let graph = Graph::new();
    let mut blocks = Vec::new();
    for name in ["Alpha", "Beta", "Gamma"] {
        let page = graph.create_block(None, None, name)?;
        blocks.push(page);
        blocks.push(graph.create_block(Some(page), None, "type:: Alpha")?);
        blocks.push(graph.create_block(Some(page), None, "a note")?);
    }
    graph.commit();
    Ok((graph, blocks))
}

/// What the index says, in an order that doesn't depend on how it was built.
fn said(index: &Index) -> Vec<String> {
    let mut out: Vec<String> = index
        .entities()
        .map(|e| format!("{e:?} {:?}", index.backlinks(e.id)))
        .collect();
    out.sort();
    let mut mentions: Vec<String> = index
        .mentions()
        .map(|(name, found)| format!("{name} {found:?}"))
        .collect();
    mentions.sort();
    out.extend(mentions);
    out
}

proptest! {
    #[test]
    fn a_cache_that_has_seen_other_text_builds_the_same_index(
        edits in proptest::collection::vec((0usize..9, text()), 1..8),
    ) {
        let (graph, blocks) = graph().unwrap();
        let mut cache = ReadCache::default();
        // Warm, with the text as it was.
        drop(Index::from_scan_cached(&graph.scan().unwrap(), &mut cache));
        for (at, text) in edits {
            graph.set_text(blocks[at], &text).unwrap();
            graph.commit();
            let scan = graph.scan().unwrap();
            let warm = Index::from_scan_cached(&scan, &mut cache);
            prop_assert_eq!(said(&warm), said(&Index::from_scan(&scan)));
        }
    }
}

/// A block that has gone is forgotten, so a cache doesn't hold the text of
/// every block there ever was.
#[test]
fn a_cache_forgets_the_blocks_that_have_gone() -> Result<()> {
    let (graph, blocks) = graph()?;
    let mut cache = ReadCache::default();
    drop(Index::from_scan_cached(&graph.scan()?, &mut cache));
    let held = format!("{cache:?}").matches("Cached").count();
    graph.delete_block(blocks[2])?;
    graph.commit();
    drop(Index::from_scan_cached(&graph.scan()?, &mut cache));
    assert_eq!(format!("{cache:?}").matches("Cached").count(), held - 1);
    Ok(())
}

/// The same text reads differently as a page's first child than further down,
/// so a block that is moved without being edited isn't read from the cache.
#[test]
fn a_block_that_stops_being_a_first_child_is_read_again() -> Result<()> {
    let (graph, blocks) = graph()?;
    let mut cache = ReadCache::default();
    drop(Index::from_scan_cached(&graph.scan()?, &mut cache));
    let before = graph.scan()?;
    // Alpha's "type:: Alpha" goes below its note.
    graph.move_block(blocks[1], Some(blocks[0]), Some(1))?;
    graph.commit();
    let scan = graph.scan()?;
    let warm = Index::from_scan_cached(&scan, &mut cache);
    let fresh = Index::from_scan(&scan);
    assert_eq!(said(&warm), said(&fresh));
    assert!(!warm.is_properties_block(blocks[1]));
    assert!(Index::from_scan(&before).is_properties_block(blocks[1]));
    Ok(())
}
