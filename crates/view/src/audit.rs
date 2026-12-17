//! The audit log: what the graph's retained history says happened, by node
//! and by entity, and how much of it compaction has thrown away.
//!
//! Read-only. [`View::audit`] names what [`quiddity_core::Graph::audit`]
//! counts: entities by title, nodes by the device that claimed them and the
//! name a person gave it.

use quiddity_core::Audit;
use serde::Serialize;

use crate::{Result, View};

/// How many changes [`View::audit`] lists. A long-lived graph holds hundreds of
/// thousands, and the page only shows the newest.
pub const EVENT_LIMIT: usize = 500;

/// The report.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuditLog {
    /// Whether compaction has thrown away any of the op log.
    pub compacted: bool,
    pub nodes: Vec<AuditNode>,
    pub entities: Vec<AuditEntity>,
    /// The newest changes, at most [`EVENT_LIMIT`].
    pub events: Vec<AuditEvent>,
    /// How many changes there are in all, bookkeeping not counted.
    pub events_total: usize,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuditNode {
    /// The node's ID, as a string since a JavaScript number can't hold it.
    pub node: String,
    /// The device that claimed the node, and what a person calls it.
    pub device: Option<String>,
    pub device_name: Option<String>,
    pub retained_ops: u64,
    /// Operations compaction threw away, so what this node did before the
    /// first change listed is gone.
    pub dropped_ops: u64,
    pub text: usize,
    pub structure: usize,
    pub bookkeeping: usize,
    pub untimed: usize,
    pub first: Option<String>,
    pub last: Option<String>,
    pub commits_kept: usize,
    pub commits_folded: usize,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuditEntity {
    pub id: String,
    pub title: String,
    /// Whether the entity is still in the graph. A commit kept in history can
    /// be of one that has since been deleted.
    pub live: bool,
    pub edits: usize,
    pub nodes: Vec<String>,
    pub first: Option<String>,
    pub last: Option<String>,
    pub commits_kept: usize,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuditEvent {
    pub node: String,
    pub counter: i32,
    pub ops: usize,
    pub at: Option<String>,
    pub entities: Vec<crate::EntityRef>,
    pub structure: bool,
}

impl View {
    /// The retained history by node and by entity.
    pub fn audit(&self) -> Result<AuditLog> {
        self.audit_listing(EVENT_LIMIT)
    }

    fn audit_listing(&self, limit: usize) -> Result<AuditLog> {
        let Audit {
            compacted,
            nodes,
            entities,
            events,
        } = self.graph.audit();
        let devices = self.graph.devices();
        let when = |t: Option<jiff::Timestamp>| t.map(|t| t.to_string());
        let entity_ref = |id| {
            self.entity_ref(id).unwrap_or_else(|_| crate::EntityRef {
                id: id.to_string(),
                title: id.to_string(),
            })
        };
        Ok(AuditLog {
            compacted,
            nodes: nodes
                .into_iter()
                .map(|n| AuditNode {
                    node: n.node.get().to_string(),
                    device_name: n
                        .device
                        .as_ref()
                        .and_then(|d| devices.iter().find(|x| x.id == *d))
                        .and_then(|d| d.name.clone()),
                    device: n.device,
                    retained_ops: n.retained_ops,
                    dropped_ops: n.dropped_ops,
                    text: n.text,
                    structure: n.structure,
                    bookkeeping: n.bookkeeping,
                    untimed: n.untimed,
                    first: when(n.first),
                    last: when(n.last),
                    commits_kept: n.commits_kept,
                    commits_folded: n.commits_folded,
                })
                .collect(),
            entities: entities
                .into_iter()
                .map(|e| {
                    let r = entity_ref(e.entity);
                    AuditEntity {
                        id: r.id,
                        title: r.title,
                        live: self.graph.contains(e.entity),
                        edits: e.edits,
                        nodes: e.nodes.iter().map(|n| n.get().to_string()).collect(),
                        first: when(e.first),
                        last: when(e.last),
                        commits_kept: e.commits_kept,
                    }
                })
                .collect(),
            events_total: events.len(),
            events: events
                .into_iter()
                .take(limit)
                .map(|e| AuditEvent {
                    node: e.node.get().to_string(),
                    counter: e.counter,
                    ops: e.ops,
                    at: when(e.at),
                    entities: e.entities.into_iter().map(entity_ref).collect(),
                    structure: e.structure,
                })
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use quiddity_core::{Graph, NodeId, Version};

    use crate::tests::view_with;

    #[test]
    fn entities_are_named_and_events_capped_newest_first() {
        let v = view_with(|g| {
            g.create_block(None, None, "Page").unwrap();
        });
        let log = v.audit().unwrap();
        assert!(!log.compacted);
        assert_eq!(log.entities.len(), 1);
        assert_eq!(log.entities[0].title, "Page");
        assert_eq!(log.entities[0].nodes, [log.nodes[0].node.clone()]);
        assert_eq!(log.events_total, log.events.len());
        assert_eq!(log.events[0].entities[0].title, "Page");
        assert!(log.nodes[0].device.is_none());
    }

    /// Changes by different nodes are never joined, so each is an event.
    #[test]
    fn only_the_newest_events_are_listed() {
        let v = view_with(|g| {
            for node in 1..=5 {
                let other = Graph::new_as(NodeId::new(node + 1000));
                other.create_block(None, None, "x").unwrap();
                other.commit();
                g.import(&other.updates_since(&Version::default()).unwrap())
                    .unwrap();
            }
        });
        let log = v.audit_listing(3).unwrap();
        assert_eq!(log.events.len(), 3);
        assert_eq!(log.events_total, 5);
    }

    /// A node is named for its device if the graph lists it and someone named
    /// it, and not otherwise.
    #[test]
    fn a_node_carries_the_name_of_its_device() {
        let v = view_with(|g| {
            g.claim_node(g.node_id(), "named").unwrap();
            g.vouch_for(
                "named",
                &Version::default(),
                "2026-10-01T00:00:00Z".parse().unwrap(),
            )
            .unwrap();
            g.name_device("named", "Laptop").unwrap();
            g.vouch_for(
                "other",
                &Version::default(),
                "2026-10-01T00:00:00Z".parse().unwrap(),
            )
            .unwrap();
            g.create_block(None, None, "x").unwrap();
        });
        let log = v.audit().unwrap();
        assert_eq!(log.nodes[0].device.as_deref(), Some("named"));
        assert_eq!(log.nodes[0].device_name.as_deref(), Some("Laptop"));
    }
}
