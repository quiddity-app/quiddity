//! What a static site needs from a graph: a page for each entity, addressed
//! by its name.
//!
//! An entity's ID changes whenever a graph is imported afresh, so a link
//! made with it breaks when the site is rebuilt. A name survives, as long as
//! no two entities share one, which a site can't tell apart: every page is a
//! file, and two names that compare equal (see [`normalise_name`]) would be
//! the same file on a file system that ignores case.

use std::collections::BTreeMap;

use loro::{ContainerType, LoroDoc, LoroValue};
use quiddity_syntax::normalise_name;

use crate::graph::{BLOCKS, DATES, GRAPH};
use crate::settings::SETTINGS;
use crate::{Error, Graph, Index};

/// The parts of the document that are content, and so are published. Anything
/// else in it is left out, so a part added to the document is private until
/// it is named here. A name alone isn't enough, since a document can hold a
/// container of each kind under one name.
const PUBLISHED: [(&str, ContainerType); 4] = [
    (BLOCKS, ContainerType::Tree),
    (GRAPH, ContainerType::Map),
    (DATES, ContainerType::Map),
    (SETTINGS, ContainerType::Map),
];

/// Every kind of container a document can hold, as far as we know.
const KINDS: [ContainerType; 5] = [
    ContainerType::Map,
    ContainerType::Text,
    ContainerType::List,
    ContainerType::MovableList,
    ContainerType::Tree,
];

impl Graph {
    /// The graph as it can be published: its content (`PUBLISHED`), without
    /// the sync metadata that says who edited it and when (the records of
    /// history, what each device has seen, which device owns which node, the
    /// blocks a rebase made again, and the devices themselves).
    ///
    /// Clearing that metadata from a copy isn't enough. The history of the
    /// clearing still holds it, so the copy is compacted to its present. And
    /// an entry in these maps is a mergeable child map, which Loro keeps at an
    /// ID worked out from its key after the key is deleted, so anyone who
    /// knows a device's ID could read its name back from what is published:
    /// each child is emptied before the key goes. What is in the trash is
    /// emptied and deleted likewise: it was deleted, so it isn't content.
    /// What is published can be read as a replica, but not brought up to date
    /// with anything.
    pub fn publishable_snapshot(&self) -> crate::Result<Vec<u8>> {
        let copy = Graph::from_snapshot(&self.snapshot()?)?;
        copy.empty_trash()?;
        for (name, read_as) in roots(copy.doc()) {
            // Reading the document shows one container for each name, and
            // hides any of another kind, which would be published unseen.
            for kind in KINDS.into_iter().chain([read_as]) {
                if PUBLISHED.contains(&(name.as_str(), kind)) {
                    continue;
                }
                // Every other part is a map today. One that isn't would need
                // emptying in its own way, so publishing stops rather than let
                // it through.
                if kind == ContainerType::Map {
                    empty(&copy.doc().get_map(name.as_str()))?;
                } else if !is_empty(copy.doc(), &name, kind) {
                    return Err(Error::Unpublishable(name));
                }
            }
        }
        copy.commit();
        copy.shallow_snapshot(&copy.version())
    }
}

/// The name of each of the document's top-level containers, and the kind it
/// is read as.
fn roots(doc: &LoroDoc) -> Vec<(String, ContainerType)> {
    let LoroValue::Map(roots) = doc.get_value() else {
        return Vec::new();
    };
    roots
        .iter()
        .filter_map(|(name, value)| match value {
            LoroValue::Container(id) => Some((name.clone(), id.container_type())),
            _ => None,
        })
        .collect()
}

/// Whether the top-level container of this name and kind holds nothing. A kind
/// that can't be looked into is taken to hold something.
fn is_empty(doc: &LoroDoc, name: &str, kind: ContainerType) -> bool {
    match kind {
        ContainerType::Text => doc.get_text(name).is_empty(),
        ContainerType::List => doc.get_list(name).is_empty(),
        ContainerType::MovableList => doc.get_movable_list(name).is_empty(),
        ContainerType::Tree => doc.get_tree(name).is_empty(),
        _ => false,
    }
}

/// Empties `map` and every map inside it, children first, since deleting a
/// key leaves a mergeable child's state where it was.
fn empty(map: &loro::LoroMap) -> crate::Result<()> {
    let mut children = Vec::new();
    map.for_each(|_, entry| {
        if let loro::ValueOrContainer::Container(loro::Container::Map(child)) = entry {
            children.push(child);
        }
    });
    for child in &children {
        empty(child)?;
    }
    map.clear()?;
    Ok(())
}

/// Why a graph can't be published by name.
#[derive(Debug, thiserror::Error)]
pub enum PublishError {
    #[error(transparent)]
    Graph(#[from] Error),
    /// Groups of names that compare equal, each group two or more.
    #[error("these names are used more than once: {}", join_groups(.0))]
    Clashes(Vec<Vec<String>>),
    /// Names that can't be one segment of a path.
    #[error("these names can't be in a path: {}", quote_all(.0))]
    Unroutable(Vec<String>),
}

fn quote_all(names: &[String]) -> String {
    names
        .iter()
        .map(|n| format!("{n:?}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn join_groups(groups: &[Vec<String>]) -> String {
    groups
        .iter()
        .map(|g| format!("[{}]", quote_all(g)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Whether `name` is one segment of a URL path, with nothing a server or file
/// system would read as moving about.
fn routable(name: &str) -> bool {
    !(name.contains(['/', '\\'])
        || name == "."
        || name == ".."
        || name.chars().any(char::is_control))
}

/// The name of every entity, sorted, if each is a path segment of its own.
/// Entities merged into another as duplicates aren't counted.
pub fn page_names(graph: &Graph) -> Result<Vec<String>, PublishError> {
    let index = Index::build(graph)?;
    let mut by_key: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for entity in index.entities() {
        by_key
            .entry(normalise_name(&entity.name))
            .or_default()
            .push(entity.name.clone());
    }
    let mut clashes: Vec<Vec<String>> = by_key
        .values()
        .filter(|names| names.len() > 1)
        .cloned()
        .collect();
    if !clashes.is_empty() {
        for g in &mut clashes {
            g.sort();
        }
        return Err(PublishError::Clashes(clashes));
    }
    let mut names: Vec<String> = by_key.into_values().flatten().collect();
    let bad: Vec<String> = names.iter().filter(|n| !routable(n)).cloned().collect();
    if !bad.is_empty() {
        return Err(PublishError::Unroutable(bad));
    }
    names.sort();
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a later feature adds to the document isn't published for want of
    /// anyone remembering to leave it out.
    #[test]
    fn a_part_that_nobody_said_to_publish_is_left_out() {
        let graph = Graph::new();
        graph.create_entity("Page", &[]).unwrap();
        let private = graph.doc().get_map("contacts");
        private.insert("name", "secret").unwrap();
        let nested = private.ensure_mergeable_map("someone").unwrap();
        nested.insert("name", "secret").unwrap();
        graph.commit();
        let published = graph.publishable_snapshot().unwrap();
        let read = Graph::from_snapshot(&published).unwrap();
        assert_eq!(page_names(&read).unwrap(), ["Page"]);
        let left = read.doc().get_map("contacts");
        assert!(left.is_empty());
        assert!(left.ensure_mergeable_map("someone").unwrap().is_empty());
    }

    #[test]
    fn a_part_that_cannot_be_left_out_stops_publishing() {
        let graph = Graph::new();
        graph.doc().get_list("log").push("secret").unwrap();
        graph.commit();
        assert!(matches!(
            graph.publishable_snapshot(),
            Err(Error::Unpublishable(name)) if name == "log"
        ));
    }

    /// Reading a document shows one container for each name, so one of another
    /// kind has to be looked for, beside what is left out and beside what is
    /// published.
    #[test]
    fn a_container_that_shares_a_name_stops_publishing() {
        type Fill = fn(&LoroDoc, &str);
        let map: Fill = |doc, name| doc.get_map(name).insert("key", "value").unwrap();
        let tree: Fill = |doc, name| {
            doc.get_tree(name).create(None).unwrap();
        };
        let text: Fill = |doc, name| doc.get_text(name).insert(0, "secret").unwrap();
        let list: Fill = |doc, name| doc.get_list(name).push("secret").unwrap();
        let movable: Fill = |doc, name| doc.get_movable_list(name).push("secret").unwrap();
        for (name, expected, others) in [
            ("contacts", map, vec![text, list, movable, tree]),
            (SETTINGS, map, vec![text, list, movable, tree]),
            (BLOCKS, tree, vec![text, list, movable]),
        ] {
            for other in others {
                let graph = Graph::new();
                expected(graph.doc(), name);
                other(graph.doc(), name);
                graph.commit();
                assert!(matches!(
                    graph.publishable_snapshot(),
                    Err(Error::Unpublishable(found)) if found == name
                ));
            }
        }
    }

    #[test]
    fn a_map_that_shares_a_name_with_the_blocks_is_left_out() {
        let graph = Graph::new();
        graph.create_entity("Page", &[]).unwrap();
        graph.doc().get_map(BLOCKS).insert("key", "secret").unwrap();
        graph.commit();
        let read = Graph::from_snapshot(&graph.publishable_snapshot().unwrap()).unwrap();
        assert_eq!(page_names(&read).unwrap(), ["Page"]);
        assert!(read.doc().get_map(BLOCKS).is_empty());
    }

    /// The blocks, dates, ID and settings that are published are the graph's
    /// own, and there is nothing else in a graph with no sync metadata.
    #[test]
    fn everything_named_as_published_is_kept() {
        let graph = Graph::new();
        let page = graph.create_entity("Page", &[]).unwrap();
        let day = jiff::Timestamp::UNIX_EPOCH;
        graph.set_dates(page, day, day).unwrap();
        let settings = crate::Settings {
            evict_beyond: Some(7),
            ..crate::Settings::default()
        };
        graph.apply_settings(&settings).unwrap();
        // Loro keeps a mergeable child apart from the map it is in.
        let nested = graph.doc().get_map(SETTINGS).ensure_mergeable_map("more");
        nested.unwrap().insert("key", "value").unwrap();
        graph.commit();
        let mut names: Vec<_> = roots(graph.doc()).into_iter().map(|r| r.0).collect();
        names.sort();
        assert_eq!(names, ["blocks", "dates", "graph", "settings"]);
        let read = Graph::from_snapshot(&graph.publishable_snapshot().unwrap()).unwrap();
        for name in names {
            assert_eq!(
                read.doc().get_by_str_path(&name).unwrap().get_deep_value(),
                graph.doc().get_by_str_path(&name).unwrap().get_deep_value(),
            );
        }
    }
}
