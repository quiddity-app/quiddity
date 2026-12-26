//! Journals written on devices that were offline from each other, merged in
//! arbitrary orders.
#![expect(clippy::unwrap_used, reason = "a test failing to set up should panic")]

mod common;

use std::collections::BTreeSet;

use common::{sync, sync_all};
use jiff::civil::Date;
use proptest::collection::vec;
use proptest::prelude::*;
use quiddity_core::files::export_dir;
use quiddity_core::{
    BlockId, Graph, Identity, Index, NodeId, ensure_journal, join_properties_blocks, left_to_merge,
    merge_duplicates,
};

const REPLICAS: usize = 3;

fn dates() -> [Date; 2] {
    ["2026-10-25".parse().unwrap(), "2026-10-26".parse().unwrap()]
}

#[derive(Debug, Clone)]
enum Step {
    /// Write to the day's journal, as the app would: find it through the
    /// replica's own index, creating it if that index has none.
    Write {
        replica: usize,
        day: usize,
    },
    Sync(usize, usize),
    Merge(usize),
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        4 => (0..REPLICAS, 0..2usize).prop_map(|(replica, day)| Step::Write { replica, day }),
        2 => (0..REPLICAS, 0..REPLICAS).prop_map(|(a, b)| Step::Sync(a, b)),
        2 => (0..REPLICAS).prop_map(Step::Merge),
    ]
}

proptest! {
    #![proptest_config(common::config(64))]

    #[test]
    fn journals_merge_without_losing_writes(steps in vec(step(), 1..40)) {
        let replicas: Vec<Graph> = (0..REPLICAS).map(|_| Graph::blank()).collect();
        let mut written: [Vec<String>; 2] = Default::default();
        for step in &steps {
            match *step {
                Step::Write { replica, day } => {
                    let graph = &replicas[replica];
                    let journal = ensure_journal(graph, &Index::build(graph).unwrap(), dates()[day]).unwrap();
                    let text = format!("entry {day}.{}", written[day].len());
                    graph.create_block(Some(journal), None, &text).unwrap();
                    graph.commit();
                    written[day].push(text);
                }
                Step::Sync(a, b) => sync(&replicas[a], &replicas[b]).unwrap(),
                Step::Merge(r) => {
                    let graph = &replicas[r];
                    let before = common::layout(graph);
                    let moved = merge_duplicates(graph, &Index::build(graph).unwrap(), &[]).unwrap();
                    // The node relies on this to know whether to tell peers.
                    prop_assert_eq!(moved > 0, common::layout(graph) != before);
                }
            }
        }

        // Before merging is finished, an export still has every write, in
        // whichever duplicate it is.
        let dir = tempfile::tempdir().unwrap();
        export_dir(&replicas[0], dir.path()).unwrap();
        let mut exported = String::new();
        if let Ok(files) = std::fs::read_dir(dir.path().join("journals")) {
            for file in files {
                exported += &std::fs::read_to_string(file.unwrap().path()).unwrap();
            }
        }
        let held: Vec<String> = replicas[0].blocks().into_iter().map(|b| replicas[0].text(b).unwrap()).collect();
        for text in written.iter().flatten().filter(|t| held.contains(t)) {
            prop_assert!(exported.contains(&format!("- {text}\n")), "{} missing from\n{}", text, exported);
        }

        // As the app does after every sync: merge until there's nothing left.
        for _ in 0..4 {
            sync_all(&replicas).unwrap();
            let mut moved = 0;
            for graph in &replicas {
                moved += merge_duplicates(graph, &Index::build(graph).unwrap(), &[]).unwrap();
            }
            if moved == 0 {
                break;
            }
        }
        sync_all(&replicas).unwrap();

        let expected = common::layout(&replicas[0]);
        for graph in &replicas {
            prop_assert_eq!(&common::layout(graph), &expected);
            let index = Index::build(graph).unwrap();
            for (day, date) in dates().into_iter().enumerate() {
                let visible = index.entities().filter(|e| e.identity() == Some(Identity::Journal(date))).count();
                prop_assert_eq!(visible, usize::from(!written[day].is_empty()));
                let Some(journal) = index.journal(date) else { continue };
                let props = graph.properties_block(journal).unwrap();
                let mut texts: Vec<_> = graph
                    .children(journal)
                    .into_iter()
                    .filter(|&b| Some(b) != props)
                    .map(|b| graph.text(b).unwrap())
                    .collect();
                texts.sort();
                let mut want = written[day].clone();
                want.sort();
                prop_assert_eq!(texts, want);
            }
        }

        // Fully merged duplicates are left out of exports: one file per day.
        let dir = tempfile::tempdir().unwrap();
        export_dir(&replicas[0], &dir.path().join("out")).unwrap();
        let files = std::fs::read_dir(dir.path().join("out/journals")).unwrap().count();
        prop_assert_eq!(files, written.iter().filter(|w| !w.is_empty()).count());
    }
}

/// Lines a device might add to a journal's properties block: properties, a
/// tag, and `##` lines (including ones that disagree).
const LINES: [&str; 5] = [
    "weather:: rain",
    "weather:: sun",
    "#holiday",
    "##tag(trip)",
    "mood:: calm",
];

fn journal_with(graph: &Graph, lines: &[&str]) -> BlockId {
    let journal = quiddity_core::create_journal(graph, "2026-11-12".parse().unwrap()).unwrap();
    let props = graph.properties_block(journal).unwrap().unwrap();
    let mut text = graph.text(props).unwrap();
    for line in lines {
        text.push('\n');
        text.push_str(line);
    }
    graph.set_text(props, &text).unwrap();
    graph.commit();
    journal
}

fn exported(graph: &Graph) -> String {
    let dir = tempfile::tempdir().unwrap();
    export_dir(graph, dir.path()).unwrap();
    let mut out = String::new();
    for file in std::fs::read_dir(dir.path().join("journals")).unwrap() {
        out += &std::fs::read_to_string(file.unwrap().path()).unwrap();
    }
    out
}

#[test]
fn a_duplicates_properties_survive_the_merge() {
    let (a, b) = (Graph::blank(), Graph::blank());
    journal_with(&a, &["mood:: calm"]);
    journal_with(&b, &["weather:: rain", "#holiday"]);
    sync(&a, &b).unwrap();
    // Whichever made the kept journal moves the lines.
    for graph in [&a, &b] {
        merge_duplicates(graph, &Index::build(graph).unwrap(), &[]).unwrap();
    }
    sync(&a, &b).unwrap();

    let index = Index::build(&a).unwrap();
    let journal = index.journal("2026-11-12".parse().unwrap()).unwrap();
    let props: Vec<_> = a
        .entity_properties(journal)
        .unwrap()
        .into_iter()
        .map(|p| p.key)
        .collect();
    assert!(props.iter().any(|k| k == "mood"), "{props:?}");
    assert!(props.iter().any(|k| k == "weather"), "{props:?}");
    assert!(props.iter().any(|k| k == "holiday"), "{props:?}");
    // One file, with everything in it.
    let files = exported(&a);
    assert_eq!(files.matches("##journal").count(), 1, "{files}");
    assert!(
        files.contains("weather:: rain") && files.contains("#holiday"),
        "{files}"
    );
}

#[test]
fn a_duplicate_differing_only_in_a_meta_line_is_not_spent() {
    let (a, b) = (Graph::blank(), Graph::blank());
    journal_with(&a, &["##tag(one)"]);
    journal_with(&b, &["##tag(two)"]);
    sync(&a, &b).unwrap();
    // Before merging, the export still holds both lines, whichever is kept.
    let files = exported(&a);
    assert!(
        files.contains("##tag(one)") && files.contains("##tag(two)"),
        "{files}"
    );
}

proptest! {
    #![proptest_config(common::config(64))]

    #[test]
    fn journal_lines_are_kept_once_and_converge(
        written in vec(proptest::collection::btree_set(0..LINES.len(), 0..4), 2..=REPLICAS),
        merges in vec(0..REPLICAS, 0..4),
    ) {
        let replicas: Vec<Graph> = written.iter().map(|_| Graph::blank()).collect();
        for (graph, picks) in replicas.iter().zip(&written) {
            let lines: Vec<&str> = picks.iter().map(|&i| LINES[i]).collect();
            journal_with(graph, &lines);
        }
        sync_all(&replicas).unwrap();
        // Some replicas merge on their own before the rest see it.
        for &r in merges.iter().filter(|&&r| r < replicas.len()) {
            merge_duplicates(&replicas[r], &Index::build(&replicas[r]).unwrap(), &[]).unwrap();
            sync_all(&replicas).unwrap();
        }
        for _ in 0..4 {
            let mut moved = 0;
            for graph in &replicas {
                moved += merge_duplicates(graph, &Index::build(graph).unwrap(), &[]).unwrap();
            }
            sync_all(&replicas).unwrap();
            if moved == 0 {
                break;
            }
        }

        let expected = common::layout(&replicas[0]);
        for graph in &replicas {
            prop_assert_eq!(&common::layout(graph), &expected);
        }
        let graph = &replicas[0];
        let index = Index::build(graph).unwrap();
        let journal = index.journal("2026-11-12".parse().unwrap()).unwrap();
        let props = graph.properties_block(journal).unwrap().unwrap();
        let text = graph.text(props).unwrap();
        let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        for &pick in written.iter().flatten() {
            prop_assert_eq!(
                lines.iter().filter(|&&l| l == LINES[pick]).count(),
                1,
                "{} in\n{}",
                LINES[pick],
                text
            );
        }
        prop_assert_eq!(lines.iter().filter(|l| l.starts_with("##journal")).count(), 1);
        prop_assert_eq!(exported(graph).matches("##journal").count(), 1);
    }
}

/// Two journals, the second with `lines` appended to its properties block as
/// written, and the first holding `kept`; synced to both.
fn pair(kept: &str, dup: &str) -> (Graph, Graph) {
    // The lowest block ID is kept, and IDs go by node first.
    let (mut a, mut b) = (Graph::blank(), Graph::blank());
    if a.node_id() > b.node_id() {
        std::mem::swap(&mut a, &mut b);
    }
    for (graph, text) in [(&a, kept), (&b, dup)] {
        let journal = quiddity_core::create_journal(graph, "2026-11-12".parse().unwrap()).unwrap();
        let props = graph.properties_block(journal).unwrap().unwrap();
        graph
            .set_text(props, &format!("##journal(2026-11-12)\n{text}"))
            .unwrap();
        graph.commit();
    }
    sync(&a, &b).unwrap();
    (a, b)
}

fn merge_all(a: &Graph, b: &Graph) {
    // `a` made the kept copy (see `pair`), so only it moves lines.
    for graph in [a, b] {
        merge_duplicates(graph, &Index::build(graph).unwrap(), &[]).unwrap();
    }
    sync(a, b).unwrap();
}

/// Texts of every properties block, for the journal's copies.
fn blocks(graph: &Graph) -> Vec<String> {
    let index = Index::build(graph).unwrap();
    graph
        .roots()
        .into_iter()
        .filter(|&r| index.entity(r).is_some())
        .filter_map(|r| graph.properties_block(r).unwrap())
        .map(|b| graph.text(b).unwrap())
        .collect()
}

#[test]
fn a_fenced_line_is_not_the_property_an_unfenced_one_is() {
    // The kept copy only shows `weather:: rain` as an example in a fence.
    for kept_is_a in [true, false] {
        let fenced = "```\nweather:: rain\n```";
        let (a, b) = if kept_is_a {
            pair(fenced, "weather:: rain")
        } else {
            pair("weather:: rain", fenced)
        };
        merge_all(&a, &b);
        // The one real `weather` property is still read from some copy.
        let live = a
            .roots()
            .into_iter()
            .map(|r| a.entity_properties(r).unwrap().len())
            .sum::<usize>();
        assert_eq!(live, 1, "{:?}", blocks(&a));
    }
}

#[test]
fn nothing_is_added_inside_an_open_fence() {
    for _ in 0..2 {
        let (a, b) = pair("```", "weather:: rain");
        merge_all(&a, &b);
        // The line is still active somewhere, and still exported.
        assert!(
            blocks(&a)
                .iter()
                .any(|t| t.contains("weather:: rain") && !t.contains("```")),
            "{:?}",
            blocks(&a)
        );
        assert!(exported(&a).contains("weather:: rain"));
    }
}

#[test]
fn a_fenced_journal_marker_stays_inert() {
    let (a, b) = pair(
        "mood:: calm",
        "```\n##journal(2030-01-01)\n```\nweather:: rain",
    );
    merge_all(&a, &b);
    let index = Index::build(&a).unwrap();
    assert!(index.journal("2030-01-01".parse().unwrap()).is_none());
    assert!(index.journal("2026-11-12".parse().unwrap()).is_some());
}

#[test]
fn a_node_the_device_claimed_may_move_the_lines() {
    let (a, b) = pair("mood:: calm", "weather:: rain");
    // The lowest block ID is kept, and IDs go by node first.
    let maker = a.node_id().min(b.node_id());
    // A replica that isn't the maker, but speaks for it.
    let other = if a.node_id() == maker { &b } else { &a };
    merge_duplicates(other, &Index::build(other).unwrap(), &[]).unwrap();
    let before = exported(other);
    assert!(before.matches("##journal").count() == 2, "{before}");
    merge_duplicates(other, &Index::build(other).unwrap(), &[maker]).unwrap();
    assert_eq!(exported(other).matches("##journal").count(), 1);
}

#[test]
fn a_move_that_would_unread_the_duplicates_block_is_deferred() {
    // Without its leading property, the prose would come first and the block
    // would stop being one, taking the journal marker with it.
    let (a, b) = pair(
        "mood:: calm",
        "weather:: rain\nnotes\n##journal(2026-11-12)",
    );
    // `pair` writes the marker first; rewrite the copy's block as above.
    for graph in [&a, &b] {
        for root in graph.roots() {
            if let Some(props) = graph.properties_block(root).unwrap()
                && graph.text(props).unwrap().contains("weather")
            {
                graph
                    .set_text(props, "weather:: rain\nnotes\n##journal(2026-11-12)")
                    .unwrap();
            }
        }
        graph.commit();
    }
    sync(&a, &b).unwrap();
    merge_all(&a, &b);
    merge_all(&a, &b);
    for graph in [&a, &b] {
        let index = Index::build(graph).unwrap();
        assert_eq!(index.duplicates().count(), 1);
        assert!(exported(graph).contains("weather:: rain"));
    }
}

#[test]
fn a_duplicate_with_an_id_the_kept_copy_lacks_is_not_spent() {
    let (a, b) = pair("mood:: calm", "##id(0192f0aa-0000-7000-8000-000000000000)");
    let files = exported(&a);
    assert!(files.contains("##id(0192f0aa"), "{files}");
    merge_all(&a, &b);
    assert!(exported(&a).contains("##id(0192f0aa"));
}

#[test]
fn lines_that_differ_by_more_than_spaces_are_both_kept() {
    // A no-break space is part of a value, not spacing.
    let (a, b) = pair("mood:: a b", "mood:: a\u{a0}b");
    merge_all(&a, &b);
    let index = Index::build(&a).unwrap();
    let journal = index.journal("2026-11-12".parse().unwrap()).unwrap();
    let props = a
        .text(a.properties_block(journal).unwrap().unwrap())
        .unwrap();
    assert!(
        props.contains("a\u{a0}b") && props.contains("a b"),
        "{props:?}"
    );
}

#[test]
fn what_stays_in_the_copy_is_left_and_what_moves_is_cut_out() {
    let (a, b) = pair("mood:: calm", "weather:: rain\n#holiday\nmood:: calm");
    merge_all(&a, &b);
    let mut texts = blocks(&a);
    texts.sort();
    assert_eq!(
        texts,
        [
            "##journal(2026-11-12)\nmood:: calm",
            "##journal(2026-11-12)\nmood:: calm\nweather:: rain\n#holiday"
        ]
    );
}

#[test]
fn a_duplicate_with_blocks_under_its_properties_is_not_spent() {
    let (a, b) = pair("mood:: calm", "weather:: rain");
    for graph in [&a, &b] {
        for root in graph.roots() {
            if let Some(props) = graph.properties_block(root).unwrap()
                && graph.text(props).unwrap().contains("weather")
            {
                graph
                    .create_block(Some(props), None, "nested note")
                    .unwrap();
            }
        }
        graph.commit();
    }
    sync(&a, &b).unwrap();
    merge_all(&a, &b);
    assert!(exported(&a).contains("nested note"), "{}", exported(&a));
}

/// An entity on two replicas, each of which has given it a first block that
/// the other hasn't seen, and then both have both. Returns the replica that
/// made the block that comes first, the other, and the entity.
fn apart(one: &str, two: &str) -> (Graph, Graph, BlockId) {
    let (a, b) = (Graph::new(), Graph::blank());
    let page = a.create_entity("Page", &[]).unwrap();
    a.create_block(Some(page), None, "a note").unwrap();
    sync(&a, &b).unwrap();
    let made = a.create_block(Some(page), Some(0), one).unwrap();
    b.create_block(Some(page), Some(0), two).unwrap();
    sync(&a, &b).unwrap();
    if a.children(page)[0] == made {
        (a, b, page)
    } else {
        // Loro chose the other: say it the other way about.
        a.set_text(made, two).unwrap();
        b.set_text(b.children(page)[0], one).unwrap();
        sync(&a, &b).unwrap();
        (b, a, page)
    }
}

fn join(graph: &Graph) -> usize {
    join_properties_blocks(graph, &graph.scan().unwrap(), &[], |_| false).unwrap()
}

fn texts(graph: &Graph, page: BlockId) -> Vec<String> {
    let children = graph.children(page).into_iter();
    children.map(|b| graph.text(b).unwrap()).collect()
}

#[test]
fn properties_blocks_made_apart_are_joined_by_one_replica() {
    let (first, second, page) = apart("born:: 1970\nshared:: x", "#person\nshared::  x\n##id(b)");
    assert_eq!(join(&second), 0, "the other's to do");
    assert_eq!(join(&first), 2);
    sync(&first, &second).unwrap();
    for graph in [&first, &second] {
        assert_eq!(
            texts(graph, page),
            ["born:: 1970\nshared:: x\n#person", "##id(b)", "a note"]
        );
        assert_eq!(join(graph), 0, "and only once");
    }
    // The device that made the second goes on writing in it.
    let theirs = second.children(page)[1];
    second.set_text(theirs, "").unwrap();
    second.splice_text(theirs, 0, 0, "died:: 2020").unwrap();
    sync(&first, &second).unwrap();
    assert_eq!(join(&first), 1);
    let properties = first.entity_properties(page).unwrap();
    let keys: Vec<_> = properties.iter().map(|p| p.key.as_str()).collect();
    assert_eq!(keys, ["born", "shared", "person", "died"]);
}

/// Three devices at once: what the first join empties doesn't hide the third.
#[test]
fn an_emptied_block_does_not_hide_the_next() {
    let replicas = [Graph::new(), Graph::blank(), Graph::blank()];
    // Blocks made at once in one place are in order of who made them.
    for (graph, node) in replicas.iter().zip(1..) {
        graph.set_node_id(NodeId::new(node)).unwrap();
    }
    let page = replicas[0].create_entity("Page", &[]).unwrap();
    sync_all(&replicas).unwrap();
    for (graph, text) in replicas.iter().zip(["a:: 1", "b:: 2", "c:: 3"]) {
        graph.create_block(Some(page), Some(0), text).unwrap();
    }
    sync_all(&replicas[..2]).unwrap();
    assert_eq!(join(&replicas[0]) + join(&replicas[1]), 1);
    sync_all(&replicas).unwrap();
    assert_eq!(texts(&replicas[0], page)[1..], ["", "c:: 3"]);
    for _ in 0..2 {
        for graph in &replicas {
            join(graph);
        }
        sync_all(&replicas).unwrap();
    }
    for graph in &replicas {
        assert_eq!(graph.entity_properties(page).unwrap().len(), 3);
        assert_eq!(
            texts(graph, page).iter().filter(|t| t.is_empty()).count(),
            2
        );
    }
}

/// What the replica that wrote them could see, or prose, is left alone.
#[test]
fn a_block_written_as_text_is_not_joined() {
    let graph = Graph::new();
    let page = graph.create_entity("Page", &[]).unwrap();
    for text in ["born:: 1970", "#todo #work"] {
        graph.create_block(Some(page), None, text).unwrap();
    }
    assert_eq!(join(&graph), 0);

    for (one, two) in [
        ("born:: 1970", "met #jane"),
        // Its own properties are the block's, and not the entity's.
        ("born:: 1970", "met someone\nwhere:: Leith"),
        ("a note", "#person"),
    ] {
        let (first, second, page) = apart(one, two);
        let before = texts(&first, page);
        assert_eq!(join(&first) + join(&second), 0, "{one:?} and {two:?}");
        assert_eq!(texts(&first, page), before);
    }

    // Written under a note on the device that made it, so as text there too.
    let (first, second) = (Graph::new(), Graph::blank());
    first.set_node_id(NodeId::new(1)).unwrap();
    second.set_node_id(NodeId::new(2)).unwrap();
    let page = first.create_entity("Page", &[]).unwrap();
    sync(&first, &second).unwrap();
    first.create_block(Some(page), None, "born:: 1970").unwrap();
    for text in ["a note of theirs", "#todo"] {
        second.create_block(Some(page), None, text).unwrap();
    }
    sync(&first, &second).unwrap();
    let all = ["born:: 1970", "a note of theirs", "#todo"];
    assert_eq!(texts(&first, page), all);
    assert_eq!(join(&first) + join(&second), 0);

    // Lines that would be swallowed by a fence stay where they are.
    let (first, _, page) = apart("born:: 1970\n```", "#person");
    assert_eq!(join(&first), 0);
    assert_eq!(texts(&first, page)[1], "#person");
}

/// Once history doesn't say whether they were made apart, nothing is moved.
#[test]
fn blocks_older_than_the_history_are_left() {
    let (first, _, page) = apart("born:: 1970", "#person");
    let maker = first.node_id();
    // Compacting keeps whatever is still concurrent, so something has to have
    // been written with both blocks known, and written on.
    for text in ["both are here", "and time has passed"] {
        first.create_block(Some(page), None, text).unwrap();
        first.commit();
    }
    let compacted =
        Graph::from_snapshot(&first.shallow_snapshot(&first.version()).unwrap()).unwrap();
    let scan = compacted.scan().unwrap();
    let joined = join_properties_blocks(&compacted, &scan, &[maker], |_| false).unwrap();
    assert_eq!(joined, 0);
    assert_eq!(texts(&compacted, page)[1], "#person");
}

/// What a later write could give a merge something to move: the blocks made
/// apart, the entities merged away, and whatever is too broken to merge into.
#[test]
fn what_is_left_to_merge() {
    let left = |graph: &Graph| {
        let (scan, index) = (graph.scan().unwrap(), Index::build(graph).unwrap());
        left_to_merge(graph, &scan, &index).unwrap()
    };
    for (one, mended) in [("born:: 1970", true), ("born:: 1970\n```", false)] {
        let (graph, _, page) = apart(one, "#person");
        let children = graph.children(page);
        let (first, second) = (children[0], children[1]);
        let mut expected = BTreeSet::from([second]);
        if !mended {
            expected.insert(first);
        }
        assert_eq!(left(&graph), expected, "{one:?}");
        // Emptied, it is still watched.
        join(&graph);
        assert_eq!(left(&graph), expected, "{one:?} joined");
    }

    for (lines, broken) in [(&["mood:: calm"][..], false), (&["```"][..], true)] {
        let graph = Graph::new();
        let made = [(); 2].map(|()| journal_with(&graph, lines));
        let index = Index::build(&graph).unwrap();
        let group = index.duplicates().next().unwrap().to_vec();
        assert!(made.contains(&group[1]));
        let mut expected = BTreeSet::from([group[1]]);
        if broken {
            expected.insert(graph.properties_block(group[0]).unwrap().unwrap());
        }
        assert_eq!(left(&graph), expected, "{lines:?}");
    }
}

/// A block someone is in isn't edited under them.
#[test]
fn an_open_block_is_left_until_it_is_closed() {
    let (graph, _, page) = apart("born:: 1970", "#person");
    for open in &graph.children(page)[..2] {
        let scan = graph.scan().unwrap();
        let joined = join_properties_blocks(&graph, &scan, &[], |b| b == *open).unwrap();
        assert_eq!(joined, 0);
    }
    assert_eq!(join(&graph), 1);
}
