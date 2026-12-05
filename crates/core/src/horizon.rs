//! What each device is known to have seen, and which node IDs belong to which
//! device.
//!
//! Both are sync metadata, kept in maps of their own in the document and never
//! exported. Every entry has one writer, so entries never conflict: a horizon
//! is written by the device whose knowledge it is, and a node ID is claimed
//! once, by the device that made it.

use std::fmt;
use std::str::FromStr;

use loro::{Container, Frontiers, ID, LoroValue, ValueOrContainer};

use crate::{Graph, NodeId, Result, Version};

pub(crate) const HORIZONS: &str = "horizons";
pub(crate) const NODE_DEVICES: &str = "node_devices";

/// A point in the graph's history named by its heads: the newest change from
/// each node that no other change in it comes after. Unlike a [`Version`],
/// which has an entry for every node that ever edited, heads stay small, but
/// a replica can only turn them back into a version if it has the changes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Heads(Vec<(NodeId, i32)>);

impl Heads {
    /// The heads as pairs of node and counter, in order.
    #[must_use]
    pub fn entries(&self) -> &[(NodeId, i32)] {
        &self.0
    }

    fn from_frontiers(frontiers: &Frontiers) -> Self {
        let mut heads: Vec<_> = frontiers
            .iter()
            .map(|id| (NodeId::new(id.peer), id.counter))
            .collect();
        heads.sort_unstable();
        Self(heads)
    }

    fn to_frontiers(&self) -> Frontiers {
        self.0
            .iter()
            .map(|&(node, counter)| ID::new(node.get(), counter))
            .collect()
    }
}

/// Written as `node:counter` pairs in order, separated by spaces, which is how
/// it is stored.
impl fmt::Display for Heads {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, (node, counter)) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(" ")?;
            }
            write!(f, "{}:{counter}", node.get())?;
        }
        Ok(())
    }
}

impl FromStr for Heads {
    type Err = ();

    fn from_str(s: &str) -> std::result::Result<Self, ()> {
        let heads = s
            .split_whitespace()
            .map(|pair| {
                let (node, counter) = pair.split_once(':').ok_or(())?;
                Ok((
                    NodeId::new(node.parse().map_err(drop)?),
                    counter.parse().map_err(drop)?,
                ))
            })
            .collect::<std::result::Result<Vec<_>, ()>>()?;
        Ok(Self(heads))
    }
}

impl Graph {
    /// The heads of everything this replica has seen.
    #[must_use]
    pub fn heads(&self) -> Heads {
        Heads::from_frontiers(&self.doc().oplog_frontiers())
    }

    /// The version `heads` names, if this replica has all of it: `None` for
    /// heads it hasn't received, or that are older than the history it kept.
    #[must_use]
    pub fn version_of_heads(&self, heads: &Heads) -> Option<Version> {
        let version = Version(self.doc().frontiers_to_vv(&heads.to_frontiers())?);
        // Loro places no heads at all as the empty version even after
        // compaction, but a version that doesn't reach where history starts is
        // one this replica can't tell apart from what it threw away.
        self.can_update(&version).then_some(version)
    }

    /// How many changes this replica has that are not in `heads`, which is
    /// what holding a device that is at `heads` back has cost. `None` if
    /// `version_of_heads` is.
    #[must_use]
    pub fn changes_beyond(&self, heads: &Heads) -> Option<u64> {
        Some(self.changes_beyond_version(&self.version_of_heads(heads)?))
    }

    /// How many changes this replica has that are not in `theirs`.
    #[must_use]
    pub fn changes_beyond_version(&self, theirs: &Version) -> u64 {
        self.version().changes_beyond(theirs)
    }

    /// The heads of `version`, which this replica must hold: what to record
    /// for a device known to have seen exactly that.
    #[must_use]
    pub fn heads_of(&self, version: &Version) -> Heads {
        Heads::from_frontiers(&self.doc().vv_to_frontiers(&version.0))
    }

    /// Records that device `by` knows device `about` has seen `heads`. Only
    /// `by` writes its own entries, and it overwrites its own earlier ones.
    pub fn record_horizon(&self, by: &str, about: &str, heads: &Heads) -> Result<()> {
        // Edits not yet committed are the user's, and stay undoable.
        self.commit();
        let entry = self.doc().get_map(HORIZONS).ensure_mergeable_map(by)?;
        entry.insert(about, heads.to_string())?;
        self.commit_history();
        Ok(())
    }

    /// The heads device `by` last recorded for device `about`.
    #[must_use]
    pub fn horizon(&self, by: &str, about: &str) -> Option<Heads> {
        let Some(ValueOrContainer::Container(Container::Map(entry))) =
            self.doc().get_map(HORIZONS).get(by)
        else {
            return None;
        };
        match entry.get(about) {
            Some(ValueOrContainer::Value(LoroValue::String(heads))) => heads.parse().ok(),
            _ => None,
        }
    }

    /// Records that `node` is one of `device`'s, unless some device has
    /// already claimed it. Returns whether it wrote anything. A node belongs to
    /// one device for good: the same device starting under a new node ID
    /// claims that one too, and a device has as many node IDs as it has
    /// replicas that have edited.
    pub fn claim_node(&self, node: NodeId, device: &str) -> Result<bool> {
        let claims = self.doc().get_map(NODE_DEVICES);
        let key = node.get().to_string();
        if claims.get(&key).is_some() {
            return Ok(false);
        }
        self.commit();
        claims.insert(&key, device)?;
        self.commit_history();
        Ok(true)
    }

    /// The device `node` belongs to, if anyone has claimed it.
    #[must_use]
    pub fn device_of(&self, node: NodeId) -> Option<String> {
        match self
            .doc()
            .get_map(NODE_DEVICES)
            .get(&node.get().to_string())
        {
            Some(ValueOrContainer::Value(LoroValue::String(device))) => Some(device.to_string()),
            _ => None,
        }
    }

    /// Every node that belongs to `device`, in order.
    #[must_use]
    pub fn nodes_of(&self, device: &str) -> Vec<NodeId> {
        let mut nodes = Vec::new();
        self.doc().get_map(NODE_DEVICES).for_each(|key, value| {
            if let (Ok(node), ValueOrContainer::Value(LoroValue::String(d))) = (key.parse(), value)
                && *d == *device
            {
                nodes.push(NodeId::new(node));
            }
        });
        nodes.sort_unstable();
        nodes
    }
}
