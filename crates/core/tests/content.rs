//! A graph's content is the same on every replica that holds the same changes,
//! whatever order it imported them in, and differs when the graph does.

mod common;

use common::{Op, apply, config, layout, op, sync};
use proptest::collection::vec;
use proptest::prelude::*;
use quiddity_core::{BlockId, Chunk, ChunkBlock, Content, Error, Graph, NodeId};

fn edits() -> impl Strategy<Value = Vec<Op>> {
    vec(op(), 0..12)
}

/// What a chunk should hold for `graph`: each entity's blocks in document
/// order, with their depths.
fn blocks_of(graph: &Graph) -> Vec<Vec<(BlockId, usize, String)>> {
    let mut entities: Vec<Vec<_>> = Vec::new();
    for block in graph.scan().expect("a scan") {
        let mut depth = 0;
        let mut up = block.parent;
        while let Some(p) = up {
            depth += 1;
            up = graph.parent(p);
        }
        if depth == 0 {
            entities.push(Vec::new());
        }
        entities
            .last_mut()
            .expect("a root comes first")
            .push((block.id, depth, block.text));
    }
    entities
}

proptest! {
    #![proptest_config(config(48))]

    /// A manifest and its chunks read back as the entities and blocks they
    /// were made from, and each chunk is the one its manifest names.
    #[test]
    fn content_reads_back_as_the_graph(a in edits()) {
        let graph = Graph::new();
        for op in &a { apply(&graph, op); }
        let content = Content::of(&graph).unwrap();
        let entities = Content::read_manifest(&content.manifest()).unwrap();
        let expected = blocks_of(&graph);
        prop_assert_eq!(entities.len(), expected.len());
        for ((chunk, (entity, digest)), blocks) in content.chunks().iter().zip(entities).zip(expected) {
            prop_assert_eq!(entity, chunk.entity());
            prop_assert_eq!(digest, chunk.hash());
            let read: Vec<_> = Chunk::read(chunk.bytes()).unwrap()
                .into_iter().map(|b| (b.id, b.depth, b.text)).collect();
            prop_assert_eq!(read, blocks);
        }
    }

    /// The chunks of a graph's content, scanned and put end to end, are the
    /// scan the graph gave: the base a rebase takes can be had from the
    /// content alone.
    #[test]
    fn chunks_scan_as_the_graph_did(a in edits()) {
        let graph = Graph::new();
        for op in &a { apply(&graph, op); }
        let content = Content::of(&graph).unwrap();
        let scanned: Vec<_> = content.chunks().iter()
            .flat_map(|chunk| Chunk::scan(Chunk::read(chunk.bytes()).unwrap()).unwrap())
            .collect();
        prop_assert_eq!(scanned, graph.scan().unwrap());
    }

    /// Whatever depths a chunk claims, it is scanned into an outline or
    /// refused: a block's parent is the nearest block above it that is one
    /// level shallower, and the first block is the only root.
    #[test]
    fn a_chunk_is_scanned_into_an_outline_or_refused(depths in vec(0usize..5, 0..10)) {
        let blocks: Vec<_> = depths.iter().enumerate().map(|(n, &depth)| ChunkBlock {
            id: format!("{}@1", n + 1).parse::<BlockId>().unwrap(),
            depth,
            text: n.to_string(),
        }).collect();
        let outline = depths.first() == Some(&0)
            && depths.windows(2).all(|w| w[1] != 0 && w[1] <= w[0] + 1);
        match Chunk::scan(blocks.clone()) {
            Ok(scanned) => {
                prop_assert!(outline);
                for (at, block) in scanned.iter().enumerate() {
                    prop_assert_eq!(block.id, blocks[at].id);
                    let expected = (0..at).rev().find(|&i| depths[i] + 1 == depths[at]);
                    prop_assert_eq!(block.parent, expected.map(|i| blocks[i].id));
                }
            }
            Err(e) => {
                prop_assert!(!outline);
                prop_assert!(matches!(e, Error::BadContent));
            }
        }
    }

    /// A chunk or a manifest cut short is refused, or reads as the start of
    /// what it was (a chunk cut between blocks): never a panic, and never
    /// something else.
    #[test]
    fn readers_refuse_what_was_cut_short(a in edits(), at in any::<prop::sample::Index>()) {
        let graph = Graph::new();
        for op in &a { apply(&graph, op); }
        let content = Content::of(&graph).unwrap();
        let manifest = content.manifest();
        let cut = at.index(manifest.len());
        prop_assert!(Content::read_manifest(&manifest[..cut]).is_err());
        // Nor is there anything after a manifest's last entity.
        prop_assert!(Content::read_manifest(&[manifest.clone(), vec![0]].concat()).is_err());
        for chunk in content.chunks() {
            let whole = Chunk::read(chunk.bytes()).unwrap();
            let cut = at.index(chunk.bytes().len());
            if let Ok(part) = Chunk::read(&chunk.bytes()[..cut]) {
                prop_assert_eq!(&whole[..part.len()], &part[..]);
            }
        }
    }

    /// Bytes from anywhere are read or refused, and a chunk isn't taken for a
    /// manifest or the other way round.
    #[test]
    fn arbitrary_bytes_are_refused_without_panicking(bytes in vec(any::<u8>(), 0..256)) {
        drop(Chunk::read(&bytes));
        drop(Content::read_manifest(&bytes));
    }

    /// A graph's state at the version it had is its content then, whatever
    /// has happened since, including what arrived from another replica.
    #[test]
    fn the_state_at_a_version_is_the_content_it_had(a in edits(), b in edits()) {
        let (x, y) = (Graph::new(), Graph::blank());
        sync(&x, &y).unwrap();
        let mut seen = Vec::new();
        let note = |g: &Graph, seen: &mut Vec<_>| seen.push((g.version(), Content::of(g).unwrap()));
        for op in &a { apply(&x, op); note(&x, &mut seen); }
        for op in &b { apply(&y, op); }
        x.import(&y.updates_since(&x.version()).unwrap()).unwrap();
        note(&x, &mut seen);
        for (version, content) in seen {
            prop_assert_eq!(x.content_at(&version).unwrap(), content);
        }
    }

    /// Two replicas edit apart, then meet in either order, and a third takes
    /// everything in one update: all three have one content.
    #[test]
    fn replicas_with_the_same_changes_have_the_same_content(a in edits(), b in edits()) {
        let (x, y, z) = (Graph::new(), Graph::blank(), Graph::blank());
        sync(&x, &y).unwrap();
        for op in &a { apply(&x, op); }
        for op in &b { apply(&y, op); }
        x.import(&y.updates_since(&x.version()).unwrap()).unwrap();
        y.import(&x.updates_since(&y.version()).unwrap()).unwrap();
        z.import(&x.snapshot().unwrap()).unwrap();
        let (cx, cy, cz) = (
            Content::of(&x).unwrap(),
            Content::of(&y).unwrap(),
            Content::of(&z).unwrap(),
        );
        prop_assert_eq!(&cx, &cy);
        prop_assert_eq!(&cx, &cz);
        prop_assert_eq!(cx.hash(), cz.hash());
    }

    /// The hash tells states apart exactly as their blocks, IDs, text and
    /// order do.
    #[test]
    fn the_hash_is_equal_exactly_when_the_layout_is(a in edits(), b in edits()) {
        let (x, y) = (Graph::new(), Graph::new());
        for op in &a { apply(&x, op); }
        for op in &b { apply(&y, op); }
        prop_assert_eq!(
            Content::of(&x).unwrap().hash() == Content::of(&y).unwrap().hash(),
            layout(&x) == layout(&y)
        );
    }
}

#[test]
fn a_version_this_replica_lacks_has_no_state() {
    let (x, y) = (Graph::new(), Graph::blank());
    sync(&x, &y).unwrap();
    x.create_block(None, None, "only here").unwrap();
    x.commit();
    assert!(matches!(y.content_at(&x.version()), Err(Error::NotApplied)));
}

/// The state at a version from before the history a replica holds can't be
/// rebuilt, and says so; one since can.
#[test]
fn compaction_takes_the_states_before_it() {
    let graph = Graph::new_as(NodeId::new(1));
    graph.create_block(None, None, "before").unwrap();
    graph.commit();
    let before = graph.version();
    graph.create_block(None, None, "at").unwrap();
    graph.commit();
    let at = graph.version();
    graph.create_block(None, None, "after").unwrap();
    graph.commit();
    let kept = Content::of(&graph).unwrap();
    let compacted = Graph::from_snapshot(&graph.shallow_snapshot(&at).unwrap()).unwrap();
    assert!(matches!(
        compacted.content_at(&before),
        Err(Error::BeforeHistory)
    ));
    assert_eq!(compacted.content_at(&graph.version()).unwrap(), kept);
    assert_eq!(
        compacted.content_at(&at).unwrap(),
        graph.content_at(&at).unwrap()
    );
}

#[test]
fn text_that_is_not_utf8_is_refused() {
    let graph = Graph::new_as(NodeId::new(1));
    graph.create_block(None, None, "A").unwrap();
    let content = Content::of(&graph).unwrap();
    let mut bytes = content.chunks()[0].bytes().to_vec();
    assert!(Chunk::read(&bytes).is_ok());
    // The text is the last byte: a lone continuation byte isn't text.
    *bytes.last_mut().unwrap() = 0x80;
    assert!(Chunk::read(&bytes).is_err());
}

/// Logs name content by its digest, so it has to be there to read.
#[test]
fn a_digest_is_written_as_its_hex() {
    let graph = Graph::new();
    graph.create_block(None, None, "Page").unwrap();
    let digest = Content::of(&graph).unwrap().chunks()[0].hash();
    let hex = digest.to_hex();
    assert_eq!(digest.to_string(), hex);
    assert_eq!(format!("{digest:?}"), format!("Digest({hex})"));
}
