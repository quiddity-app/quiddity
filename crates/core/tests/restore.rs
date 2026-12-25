//! Importing an export into a graph that has some of it already.
#![expect(clippy::unwrap_used, reason = "a test failing to set up should panic")]

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use common::{apply, forest, op};
use proptest::collection::vec;
use proptest::prelude::*;
use quiddity_core::files::{ImportedDir, export_dir, import_dir};
use quiddity_core::{BlockId, Graph, Index, NodeId};

/// A graph with a page for each name, holding a note, and its export.
fn exported(names: &[&str]) -> (Graph, Vec<BlockId>, tempfile::TempDir) {
    let graph = Graph::new_as(NodeId::new(1));
    let pages = names
        .iter()
        .map(|name| {
            let page = graph.create_entity(name, &[]).unwrap();
            graph.create_block(Some(page), None, "a note").unwrap();
            page
        })
        .collect();
    graph.commit();
    let dir = export(&graph);
    (graph, pages, dir)
}

fn export(graph: &Graph) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    export_dir(graph, dir.path()).unwrap();
    dir
}

fn import(graph: &Graph, dir: &Path) -> ImportedDir {
    let done = import_dir(graph, dir).unwrap();
    graph.commit();
    done
}

fn sorted_names(graph: &Graph) -> Vec<String> {
    let mut names: Vec<_> = (graph.roots().into_iter())
        .map(|page| graph.entity_name(page).unwrap())
        .collect();
    names.sort();
    names
}

fn trash(graph: &Graph, page: BlockId) {
    let index = Index::build(graph).unwrap();
    graph.trash(&index, &BTreeSet::from([page]), None).unwrap();
}

proptest! {
    #![proptest_config(common::config(64))]

    /// Whatever is in it, importing an export adds nothing the second time:
    /// not to the graph it came from, nor to one made from it.
    #[test]
    fn nothing_is_made_twice(ops in vec(op(), 1..40)) {
        let graph = Graph::new();
        for op in &ops {
            apply(&graph, op);
        }
        let dir = export(&graph);
        let copy = Graph::new();
        prop_assert_eq!(import(&copy, dir.path()).entities.len(), graph.roots().len());
        for graph in [&graph, &copy] {
            let before = forest(graph);
            let done = import(graph, dir.path());
            prop_assert_eq!(done, ImportedDir { present: before.len(), ..ImportedDir::default() });
            prop_assert_eq!(forest(graph), before);
        }
    }
}

#[test]
fn what_has_gone_comes_back_and_the_rest_is_left() {
    let names = ["Changed", "Gone", "Kept", "Renamed", "Trashed"];
    let (graph, pages, dir) = exported(&names);
    let [changed, gone, _, renamed, trashed] = pages[..] else {
        panic!("a page for each name")
    };
    graph.create_block(Some(changed), None, "more").unwrap();
    graph.delete_block(gone).unwrap();
    graph.rename_entity(renamed, "New name").unwrap();
    trash(&graph, trashed);
    graph.commit();

    let done = import(&graph, dir.path());
    assert_eq!(done.entities.len(), 1);
    assert_eq!(graph.entity_name(done.entities[0]).unwrap(), "Gone");
    assert_eq!(done.present, 1);
    let file = |name: &str| PathBuf::from(format!("entities/{name}.md"));
    assert_eq!(done.differing, [file("Changed"), file("Renamed")]);
    assert_eq!(done.trashed, [file("Trashed")]);
    assert_eq!(
        sorted_names(&graph),
        ["Changed", "Gone", "Kept", "New name"]
    );
    assert_eq!(graph.children(changed).len(), 2, "as it was");
}

/// It is exported at the head of the page, where only properties are read as a
/// properties block, and that alone doesn't make it another page.
#[test]
fn prose_among_the_properties_is_not_a_difference() {
    let graph = Graph::new_as(NodeId::new(1));
    let page = graph.create_entity("Page", &[]).unwrap();
    graph
        .create_block(Some(page), None, "#tag\nand prose")
        .unwrap();
    graph.commit();
    let dir = export(&graph);
    let copy = Graph::new();
    import(&copy, dir.path());
    for graph in [&graph, &copy] {
        assert_eq!(import(graph, dir.path()).present, 1);
        assert_eq!(graph.roots().len(), 1);
    }
}

/// What another graph has under an ID is not the page that ID was here.
#[test]
fn ids_mean_nothing_in_another_graph() {
    let (_, pages, dir) = exported(&["Mine"]);
    let other = Graph::new_as(NodeId::new(1));
    assert_eq!(other.create_entity("Theirs", &[]).unwrap(), pages[0]);
    other.commit();
    assert_eq!(import(&other, dir.path()).entities.len(), 1);
    assert_eq!(sorted_names(&other), ["Mine", "Theirs"]);
}

/// Pages that are alike are counted, not taken for one another.
#[test]
fn a_twin_does_not_stand_in_for_a_page_that_has_gone() {
    let (graph, pages, dir) = exported(&["Twin", "Twin"]);
    graph.delete_block(pages[1]).unwrap();
    graph.commit();
    let done = import(&graph, dir.path());
    assert_eq!((done.entities.len(), done.present), (1, 1));

    let copy = Graph::new();
    assert_eq!(import(&copy, dir.path()).entities.len(), 2);
    copy.delete_block(copy.roots()[0]).unwrap();
    let done = import(&copy, dir.path());
    assert_eq!((done.entities.len(), done.present), (1, 1));
}

/// An export from before the manifest said anything, or one somebody has
/// edited, is matched by what is in it.
#[test]
fn a_manifest_that_says_nothing_is_done_without() {
    let (graph, pages, dir) = exported(&["Changed", "Kept"]);
    graph.create_block(Some(pages[0]), None, "more").unwrap();
    graph.commit();
    let manifest = dir.path().join("quiddity.json");
    let written = fs::read_to_string(&manifest).unwrap();
    let unknown = written.replace("@1\"", "@?\"");
    assert_ne!(unknown, written);
    for says in [
        "",
        "{}",
        "{\"format\": \"quiddity\", \"version\": 1}\n",
        &unknown,
    ] {
        fs::write(&manifest, says).unwrap();
        let graph = Graph::from_snapshot(&graph.snapshot().unwrap()).unwrap();
        let done = import(&graph, dir.path());
        assert_eq!((done.entities.len(), done.present), (1, 1), "{says}");
    }
}

/// A Logseq graph has its pages made each time, as nothing says they are ours.
#[test]
fn only_an_export_is_matched() {
    let (graph, _, dir) = exported(&["Page"]);
    fs::remove_file(dir.path().join("quiddity.json")).unwrap();
    assert_eq!(import(&graph, dir.path()).entities.len(), 1);
}

#[test]
fn the_manifest_says_which_graph_and_which_page() {
    let (graph, pages, dir) = exported(&["Jane"]);
    let written = fs::read_to_string(dir.path().join("quiddity.json")).unwrap();
    assert_eq!(
        written,
        format!(
            "{{\n  \"format\": \"quiddity\",\n  \"version\": 1,\n  \"graph\": \"{}\",\n  \
             \"entities\": {{\n    \"entities/Jane.md\": \"{}\"\n  }}\n}}\n",
            graph.graph_id().unwrap(),
            pages[0]
        )
    );
}

/// A day's page is matched like any other, or its entries would be doubled.
#[test]
fn a_journal_is_not_written_twice() {
    let graph = Graph::new();
    let index = Index::build(&graph).unwrap();
    let day = quiddity_core::ensure_journal(&graph, &index, "2026-10-25".parse().unwrap()).unwrap();
    graph.create_block(Some(day), None, "an entry").unwrap();
    graph.commit();
    let dir = export(&graph);
    let done = import(&graph, dir.path());
    assert_eq!((done.entities.len(), done.present), (0, 1));
}
