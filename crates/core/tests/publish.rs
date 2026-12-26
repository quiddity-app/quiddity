use jiff::Timestamp;
use quiddity_core::{Graph, NodeId, PublishError, Result, Version, page_names};

fn graph(names: &[&str]) -> Result<Graph> {
    let graph = Graph::new();
    for name in names {
        graph.create_entity(name, &[])?;
    }
    graph.commit();
    Ok(graph)
}

#[test]
fn names_are_listed_in_order() -> Result<()> {
    let names = page_names(&graph(&["Zebra", "apple", "Café"])?).unwrap();
    assert_eq!(names, ["Café", "Zebra", "apple"]);
    Ok(())
}

/// Names that links treat as one are one page's worth of file, so they clash
/// however they differ: case, spacing or Unicode form.
#[test]
fn names_that_compare_equal_clash() -> Result<()> {
    let clash = |names: &[&str]| match page_names(&graph(names).unwrap()) {
        Err(PublishError::Clashes(groups)) => groups,
        other => panic!("expected a clash, got {other:?}"),
    };
    assert_eq!(clash(&["Jane", "jane", "Other"]), [["Jane", "jane"]]);
    assert_eq!(
        clash(&["Jane  Doe", "jane doe"]),
        [["Jane  Doe", "jane doe"]]
    );
    assert_eq!(clash(&["Caf\u{e9}", "Cafe\u{301}"]).len(), 1);
    Ok(())
}

#[test]
fn a_clash_is_reported_with_every_name_in_it() -> Result<()> {
    let Err(error) = page_names(&graph(&["A", "a", "B", "b", "C"])?) else {
        panic!("expected a clash");
    };
    let message = error.to_string();
    assert!(message.contains(r#"["A", "a"]"#) && message.contains(r#"["B", "b"]"#));
    assert!(!message.contains('C'));
    Ok(())
}

#[test]
fn a_name_must_be_one_path_segment() -> Result<()> {
    for bad in ["Places/Scotland", "a\\b", "..", ".", "tab\there"] {
        match page_names(&graph(&["Fine", bad])?) {
            Err(PublishError::Unroutable(names)) => assert_eq!(names, [bad]),
            other => panic!("{bad:?}: {other:?}"),
        }
    }
    Ok(())
}

#[test]
fn an_empty_graph_has_no_names() {
    assert!(page_names(&Graph::new()).unwrap().is_empty());
}

mod common;

/// What a site is built from says nothing of who edited the graph, or when.
#[test]
fn a_publishable_snapshot_has_no_sync_metadata() -> Result<()> {
    let graph = Graph::new_as(NodeId::new(1));
    graph.create_entity("Page", &[])?;
    graph.commit();
    graph.record_stored("laptop", Timestamp::UNIX_EPOCH)?;
    assert!(graph.name_device("laptop", "secret-laptop-name")?);
    graph.record_stored("phone", Timestamp::UNIX_EPOCH)?;
    assert!(graph.name_device("phone", "removed-phone-name")?);
    assert!(graph.remove_device("phone")?);
    graph.claim_node(graph.node_id(), "laptop")?;
    graph.record_horizon("laptop", "laptop", &graph.heads())?;
    let commit = common::commit_of(&graph, 0);
    graph.record_commit(&commit)?;
    graph.fold_commits(&[commit.key])?;
    let old = Graph::new_as(NodeId::new(9)).create_block(None, None, "old")?;
    graph.rebase(
        &[],
        &[quiddity_core::Scanned {
            id: old,
            parent: None,
            text: "again".to_owned(),
        }],
    )?;
    assert!(graph.rewrite_of(old).is_some());
    let published = graph.publishable_snapshot()?;
    // The history of the clearing would still hold what was cleared, so what
    // is published starts after it.
    assert_ne!(Graph::start_of(&published)?, Version::default());
    let read = Graph::from_snapshot(&published)?;
    assert!(read.devices().is_empty());
    assert!(!read.is_removed("phone"));
    assert!(read.nodes_of("laptop").is_empty());
    assert_eq!(read.horizon("laptop", "laptop"), None);
    assert_eq!(read.rewrite_of(old), None);
    assert!(read.commits().is_empty());
    // Nor can a device be read back by its ID: its entry is a mergeable
    // child map, which survives its key unless it was emptied first.
    // Recording the same ID again must not bring the name back.
    read.record_stored("laptop", Timestamp::UNIX_EPOCH)?;
    assert_eq!(read.devices().len(), 1);
    assert_eq!(read.devices()[0].name, None);
    read.record_stored("phone", Timestamp::UNIX_EPOCH)?;
    assert!(read.devices().iter().all(|d| d.name.is_none()));
    // Nor is anything left of what was folded: the same record shows again.
    read.record_commit(&commit)?;
    assert_eq!(read.commits().len(), 1);
    // And the content is all there.
    assert_eq!(page_names(&read).unwrap(), ["Page", "again"]);
    // The graph it was made from is as it was.
    assert_eq!(graph.devices().len(), 1);
    assert_eq!(graph.nodes_of("laptop").len(), 1);
    assert!(graph.horizon("laptop", "laptop").is_some());
    assert!(graph.rewrite_of(old).is_some());
    assert_eq!(graph.commits().len(), 0, "folded stays folded");
    Ok(())
}

/// What was deleted isn't published, though the graph can still put it back.
#[test]
fn a_publishable_snapshot_has_nothing_from_the_trash() -> Result<()> {
    let graph = graph(&["Page", "zqxjhidden"])?;
    let secret = graph.roots()[1];
    graph.create_block(Some(secret), None, "wvkpbury")?;
    let index = quiddity_core::Index::build(&graph)?;
    graph.trash(&index, &[secret].into(), Some(Timestamp::UNIX_EPOCH))?;
    graph.commit();
    // Neither shares a run of letters with anything, or it would be stored
    // compressed and not found.
    let holds = |bytes: &[u8], text: &str| bytes.windows(text.len()).any(|w| w == text.as_bytes());
    let published = graph.publishable_snapshot()?;
    for text in ["zqxjhidden", "wvkpbury"] {
        assert!(holds(&graph.snapshot()?, text), "or the next says nothing");
        assert!(!holds(&published, text));
    }
    let read = Graph::from_snapshot(&published)?;
    assert!(!read.contains(secret));
    assert!(read.trashed()?.is_empty());
    assert_eq!(page_names(&read).unwrap(), ["Page"]);
    assert_eq!(graph.trashed()?.len(), 1, "and it is still in the original");
    Ok(())
}

/// A journal goes to the trash with the copies merged into it, and emptying the
/// trash takes them together. Whichever of them comes first, it all goes.
#[test]
fn a_journal_in_the_trash_with_its_copies_can_be_published() -> Result<()> {
    let graph = graph(&["Page"])?;
    let day = "2026-10-26".parse().unwrap();
    let copies = ["zqxjone", "wvkptwo", "bfghthree"].map(|text| {
        let copy = quiddity_core::create_journal(&graph, day).unwrap();
        graph.create_block(Some(copy), None, text).unwrap();
        copy
    });
    let index = quiddity_core::Index::build(&graph)?;
    let kept = index.canonical(copies[0]);
    graph.trash(&index, &[kept].into(), None)?;
    graph.commit();
    // The order the trash is read in differs each time.
    for _ in 0..16 {
        let published = graph.publishable_snapshot()?;
        for text in ["zqxjone", "wvkptwo", "bfghthree"] {
            let mut windows = published.windows(text.len());
            assert!(!windows.any(|w| w == text.as_bytes()));
        }
        assert_eq!(Graph::from_snapshot(&published)?.blocks().len(), 1);
    }
    Ok(())
}
