//! What an export says about itself, in `quiddity.json`: which graph it is
//! of, and which entity each file is.
//!
//! An entity has no identity in its text: its name may be another's too, and
//! changes. The IDs are kept here and not in the pages, so that nothing is
//! written into the graph for the sake of its exports.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use quiddity_identity::GraphId;
use serde::{Deserialize, Serialize};

use crate::merge::is_spent_duplicate;
use crate::outline::{Indent, export_entity, format_outline, parse_outline};
use crate::{BlockId, Graph, Index, Result};

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Manifest {
    format: String,
    version: u32,
    /// `None` for a graph from before graphs had IDs.
    #[serde(skip_serializing_if = "Option::is_none")]
    graph: Option<String>,
    /// The entity each file holds, by the file's path with `/` between its
    /// parts. Sorted, for a backup kept in version control.
    entities: BTreeMap<String, String>,
}

impl Manifest {
    pub(crate) fn of(graph: &Graph) -> Self {
        Self {
            format: "quiddity".to_owned(),
            version: 1,
            graph: graph.graph_id().map(|id| id.to_string()),
            entities: BTreeMap::new(),
        }
    }

    pub(crate) fn add(&mut self, file: &Path, entity: BlockId) {
        self.entities.insert(key(file), entity.to_string());
    }

    pub(crate) fn to_json(&self) -> String {
        let json = serde_json::to_string_pretty(self);
        json.expect("strings and numbers can be written as JSON") + "\n"
    }

    /// The manifest in `file`. One that can't be read says nothing, as one
    /// from before there was anything in it does.
    pub(crate) fn read(file: &Path) -> Self {
        std::fs::read_to_string(file)
            .ok()
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default()
    }

    /// Whether this is of `graph`, and so its IDs mean something there.
    fn is_of(&self, graph: &Graph) -> bool {
        let id = self
            .graph
            .as_ref()
            .and_then(|id| id.parse::<GraphId>().ok());
        id.is_some() && id == graph.graph_id()
    }
}

/// A file's path as the manifest has it, the same on every platform.
fn key(file: &Path) -> String {
    let parts: Vec<_> = file.iter().map(|p| p.to_string_lossy()).collect();
    parts.join("/")
}

/// Whether a graph has the entity a file holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Held {
    No,
    Same,
    Different,
    Trashed,
}

/// An entity as [`Known::find`] is given it: written as an export has it, then
/// read and written again. A properties block with a line of prose in it is
/// exported at the head of the page and read as an ordinary first block, which
/// makes the same graph but isn't written the same way.
fn as_imported(graph: &Graph, entity: BlockId) -> Result<String> {
    let exported = export_entity(graph, entity)?;
    Ok(format_outline(&parse_outline(&exported, Indent::Tabs)))
}

/// What a graph had before an import.
#[derive(Debug, Default)]
pub(crate) struct Known {
    /// The entity each file is, if it says and the graph has it: its text, or
    /// `None` if it is in the trash.
    named: HashMap<String, Option<String>>,
    /// How many other entities there are with each text.
    others: HashMap<String, usize>,
}

impl Known {
    pub(crate) fn of(graph: &Graph, manifest: &Manifest) -> Result<Self> {
        let mut known = Self::default();
        let mut claimed = HashSet::new();
        if manifest.is_of(graph) {
            for (file, id) in &manifest.entities {
                let Ok(id) = id.parse::<BlockId>() else {
                    continue;
                };
                if graph.is_trashed(id) {
                    known.named.insert(file.clone(), None);
                } else if graph.contains(id) {
                    let text = as_imported(graph, id)?;
                    known.named.insert(file.clone(), Some(text));
                    claimed.insert(id);
                }
            }
        }
        let index = Index::build(graph)?;
        for entity in graph.roots() {
            if !claimed.contains(&entity) && !is_spent_duplicate(graph, &index, entity)? {
                *known.others.entry(as_imported(graph, entity)?).or_default() += 1;
            }
        }
        Ok(known)
    }

    /// Whether the graph has the entity that `file` holds as `text`. Each
    /// entity the manifest doesn't name answers for one file only.
    pub(crate) fn find(&mut self, file: &Path, text: &str) -> Held {
        match self.named.get(&key(file)) {
            Some(None) => return Held::Trashed,
            Some(Some(here)) if here == text => return Held::Same,
            Some(Some(_)) => return Held::Different,
            None => {}
        }
        match self.others.get_mut(text) {
            Some(left @ 1..) => {
                *left -= 1;
                Held::Same
            }
            _ => Held::No,
        }
    }
}
