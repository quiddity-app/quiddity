//! Starting again from the others' latest, for a replica that is behind where
//! their history starts, keeping what it changed while it was away. See
//! [Compaction](../../docs/Compaction.md).

use crate::error::{Error, Result};
use crate::graph::{Graph, Version};
use crate::rebase::Rebased;

/// Whether what a returning replica changed could be told from what it had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Changes {
    /// Everything it had changed that the others lacked was replayed.
    Known,
    /// The others hold more of its own edits than it does, so it was put back
    /// to an earlier state, by a restored backup perhaps. Edits it made since
    /// have the same names as the ones it lost, and so may have been missed.
    Uncertain,
}

/// What [`Graph::rejoin`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejoined {
    /// What replaying the changes did.
    pub rebased: Rebased,
    pub changes: Changes,
}

impl Graph {
    /// Replays onto this graph, a fresh replica of the others' latest, what
    /// `stranded` changed that they never received. `stranded` is left as it
    /// was, and this graph takes its place: under a node ID of its own, since
    /// the edits are made again and the others never had the old ones.
    ///
    /// What the two last had in common is what both their versions include,
    /// rebuilt from the history `stranded` still has. If it has dropped that,
    /// because it too compacted while it was away, this is
    /// [`Error::BeforeHistory`] and nothing is changed.
    ///
    /// Only a replica that is behind where this graph's history starts needs
    /// this: any other can sync, and is refused with [`Error::NotBehind`].
    pub fn rejoin(&self, stranded: &Graph) -> Result<Rejoined> {
        if let Some(ours) = stranded.graph_id()
            && self.graph_id() != Some(ours)
        {
            return Err(Error::AnotherGraph);
        }
        let (was, now) = (stranded.version(), self.version());
        if was == Version::default() || was.includes(&self.history_start()) {
            return Err(Error::NotBehind);
        }
        let node = stranded.node_id();
        let changes = if now.count_of(node) > was.count_of(node) {
            Changes::Uncertain
        } else {
            Changes::Known
        };
        let base = stranded.at(&was.meet(&now))?.scan()?;
        let rebased = self.rebase(&base, &stranded.scan()?)?;
        self.commit();
        Ok(Rejoined { rebased, changes })
    }
}
