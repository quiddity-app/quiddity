//! The audit log: what the graph's retained history says happened, by node
//! and by entity, and how much of it compaction has thrown away.
//!
//! Read-only. [`View::audit`] names what [`quiddity_core::Graph::audit`]
//! counts: entities by title, nodes by the device that claimed them and the
//! name a person gave it.

use quiddity_core::{
    Audit, BlockChange, BlockId, BlockThen, ChangedBlock, CommitAudit, Device, EntityAudit,
    EntityHistory, Event, NodeAudit, NodeId, Place, Session,
};
use serde::Serialize;

use crate::{Error, Result, View};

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
    /// The commits still in history, newest first, at most [`EVENT_LIMIT`].
    /// Each is a record in the document, so the list survives compaction.
    pub commits: Vec<AuditCommit>,
    pub commits_total: usize,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AuditCommit {
    /// The commit's key as the shell reads it, for asking what it changed.
    pub key: String,
    pub node: String,
    pub device: Option<String>,
    pub device_name: Option<String>,
    pub at: String,
    /// The entity it touched, if only one.
    pub entity: Option<crate::EntityRef>,
    /// Whether it starts a session of its device's work.
    pub begins_session: bool,
    /// Whether its content has been written down, so that what it held can be
    /// read once the op log is gone.
    pub has_content: bool,
    /// Whether the op log no longer holds its changes.
    pub dropped: bool,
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

/// What the retained history says about one entity. Unlike [`AuditLog`] it
/// lists every change, so none is lost to [`EVENT_LIMIT`].
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EntityHistoryLog {
    pub compacted: bool,
    /// Operations compaction threw away, over every node.
    pub dropped_ops: u64,
    /// The entity's row, if any change or commit of it is retained.
    pub entity: Option<AuditEntity>,
    /// The nodes that edited it.
    pub nodes: Vec<AuditNode>,
    /// Every retained change that edited it, newest first.
    pub events: Vec<AuditEvent>,
    pub commits: Vec<AuditCommit>,
}

/// How many blocks [`View::change_contents`] lists: an import is one change that
/// makes tens of thousands.
pub const CONTENTS_LIMIT: usize = 500;

/// What one retained change did: a row of [`AuditLog::events`], opened.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChangeContents {
    /// In document order, at most [`CONTENTS_LIMIT`].
    pub changes: Vec<BlockChanged>,
    /// How many there are in all.
    pub total: usize,
    /// How many more were in other entities, if one was asked about.
    pub elsewhere: usize,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BlockChanged {
    pub block: String,
    pub entity: EntityThen,
    pub change: Changed,
}

/// An entity a change was in, by the name it has now, or the one it had then if
/// it has gone.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EntityThen {
    pub id: String,
    pub title: String,
    pub live: bool,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Changed {
    Added {
        text: String,
    },
    Removed {
        text: String,
    },
    Edited {
        from: String,
        to: String,
    },
    Moved {
        text: String,
        from: PlaceThen,
        to: PlaceThen,
    },
    Trashed {
        text: String,
    },
    Restored {
        text: String,
    },
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PlaceThen {
    pub entity: EntityThen,
    /// The block it was under, or `None` for an entity.
    pub parent: Option<ParentThen>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ParentThen {
    pub id: String,
    pub text: String,
}

impl View {
    /// What a change did, named as an [`AuditEvent`] names it, or only what it
    /// did in one entity: to its blocks, to those that were in it then, and to
    /// those that left it.
    ///
    /// This goes back through history, so it can take a second for an old
    /// change to a big graph: ask when someone opens one.
    pub fn change_contents(
        &self,
        node: &str,
        counter: i32,
        ops: usize,
        only: Option<&str>,
    ) -> Result<ChangeContents> {
        self.contents_listing(node, counter, ops, only, CONTENTS_LIMIT)
    }

    fn contents_listing(
        &self,
        node: &str,
        counter: i32,
        ops: usize,
        only: Option<&str>,
        limit: usize,
    ) -> Result<ChangeContents> {
        let node = node
            .parse()
            .map(NodeId::new)
            .map_err(|_| Error::NotANode(node.to_owned()))?;
        let only = only
            .map(|id| {
                id.parse::<BlockId>()
                    .map_err(|_| Error::NotAnEntity(id.to_owned()))
            })
            .transpose()?;
        let mut changes = self.graph.change_contents(node, counter, ops)?;
        let all = changes.len();
        if let Some(entity) = only {
            changes.retain(|c| self.concerns(c, entity));
        }
        Ok(ChangeContents {
            total: changes.len(),
            elsewhere: all - changes.len(),
            changes: changes
                .into_iter()
                .take(limit)
                .map(|c| self.block_changed(c))
                .collect(),
        })
    }

    fn concerns(&self, changed: &ChangedBlock, entity: BlockId) -> bool {
        changed.entity.id == entity
            || matches!(&changed.change, BlockChange::Moved { from, .. } if from.entity.id == entity)
            || self.graph.entity_of(changed.block) == entity
    }

    fn block_changed(&self, changed: ChangedBlock) -> BlockChanged {
        BlockChanged {
            block: changed.block.to_string(),
            entity: self.entity_then(&changed.entity),
            change: match changed.change {
                BlockChange::Added { text } => Changed::Added { text },
                BlockChange::Removed { text } => Changed::Removed { text },
                BlockChange::Edited { from, to } => Changed::Edited { from, to },
                BlockChange::Moved { text, from, to } => Changed::Moved {
                    text,
                    from: self.place_then(from),
                    to: self.place_then(to),
                },
                BlockChange::Trashed { text } => Changed::Trashed { text },
                BlockChange::Restored { text } => Changed::Restored { text },
            },
        }
    }

    fn entity_then(&self, then: &BlockThen) -> EntityThen {
        // One in the trash still has a name, but no page to link to.
        let now = self
            .entity_ref(then.id)
            .ok()
            .filter(|_| !self.graph.is_trashed(then.id));
        EntityThen {
            id: then.id.to_string(),
            live: now.is_some(),
            title: now.map_or_else(|| first_line(&then.text), |e| e.title),
        }
    }

    fn place_then(&self, place: Place) -> PlaceThen {
        PlaceThen {
            entity: self.entity_then(&place.entity),
            parent: place.parent.map(|p| ParentThen {
                id: p.id.to_string(),
                text: p.text,
            }),
        }
    }

    /// The retained history of one entity.
    pub fn entity_audit(&self, id: &str) -> Result<EntityHistoryLog> {
        let id: BlockId = id.parse().map_err(|_| Error::NotAnEntity(id.to_owned()))?;
        let EntityHistory {
            compacted,
            dropped_ops,
            entity,
            nodes,
            events,
            commits,
        } = self.graph.entity_audit(id);
        let devices = self.graph.devices();
        Ok(EntityHistoryLog {
            compacted,
            dropped_ops,
            entity: entity.map(|e| self.audit_entity(e)),
            nodes: nodes.into_iter().map(|n| audit_node(&devices, n)).collect(),
            events: events.into_iter().map(|e| self.audit_event(e)).collect(),
            commits: commits
                .into_iter()
                .map(|c| self.audit_commit(&devices, c))
                .collect(),
        })
    }

    fn entity_ref_or_id(&self, id: BlockId) -> crate::EntityRef {
        self.entity_ref(id).unwrap_or_else(|_| crate::EntityRef {
            id: id.to_string(),
            title: id.to_string(),
        })
    }

    fn audit_entity(&self, e: EntityAudit) -> AuditEntity {
        let r = self.entity_ref_or_id(e.entity);
        AuditEntity {
            id: r.id,
            title: r.title,
            live: self.graph.contains(e.entity) && !self.graph.is_trashed(e.entity),
            edits: e.edits,
            nodes: e.nodes.iter().map(|n| n.get().to_string()).collect(),
            first: when(e.first),
            last: when(e.last),
            commits_kept: e.commits_kept,
        }
    }

    fn audit_event(&self, e: Event) -> AuditEvent {
        AuditEvent {
            node: e.node.get().to_string(),
            counter: e.counter,
            ops: e.ops,
            at: when(e.at),
            entities: e
                .entities
                .into_iter()
                .map(|id| self.entity_ref_or_id(id))
                .collect(),
            structure: e.structure,
        }
    }

    fn audit_commit(&self, devices: &[Device], c: CommitAudit) -> AuditCommit {
        AuditCommit {
            key: c.key.to_string(),
            node: c.key.node.get().to_string(),
            device_name: device_name(devices, c.device.as_ref()),
            device: c.device,
            at: c.at.to_string(),
            entity: c.entity.map(|id| self.entity_ref_or_id(id)),
            begins_session: c.session == Session::Begins,
            has_content: c.content.is_some(),
            dropped: c.dropped,
        }
    }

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
            commits,
        } = self.graph.audit();
        let devices = self.graph.devices();
        Ok(AuditLog {
            compacted,
            nodes: nodes.into_iter().map(|n| audit_node(&devices, n)).collect(),
            entities: entities.into_iter().map(|e| self.audit_entity(e)).collect(),
            commits_total: commits.len(),
            commits: commits
                .into_iter()
                .take(limit)
                .map(|c| self.audit_commit(&devices, c))
                .collect(),
            events_total: events.len(),
            events: events
                .into_iter()
                .take(limit)
                .map(|e| self.audit_event(e))
                .collect(),
        })
    }
}

/// What an entity with this text is called.
fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or("").trim().to_owned()
}

fn when(t: Option<jiff::Timestamp>) -> Option<String> {
    t.map(|t| t.to_string())
}

/// What a person calls the device, if the graph lists it and someone named it.
fn device_name(devices: &[Device], device: Option<&String>) -> Option<String> {
    device
        .and_then(|d| devices.iter().find(|x| x.id == *d))
        .and_then(|d| d.name.clone())
}

fn audit_node(devices: &[Device], n: NodeAudit) -> AuditNode {
    AuditNode {
        node: n.node.get().to_string(),
        device_name: device_name(devices, n.device.as_ref()),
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
    }
}

#[cfg(test)]
mod tests {
    use quiddity_core::{Graph, NodeId, Version};

    use super::{AuditEvent, BlockChanged, Changed, EntityThen, ParentThen, PlaceThen};
    use crate::View;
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
        let at = log.events[0].at.as_deref().expect("a timed change");
        assert!(at.parse::<jiff::Timestamp>().is_ok(), "{at}");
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

    /// A kept commit is listed with its entity's title, whether its content
    /// is written down, and whether the op log has lost its changes.
    #[test]
    fn kept_commits_are_listed() {
        let v = view_with(|g| {
            g.claim_node(g.node_id(), "named").unwrap();
            for device in ["named", "other"] {
                g.vouch_for(
                    device,
                    &Version::default(),
                    "2026-10-01T00:00:00Z".parse().unwrap(),
                )
                .unwrap();
            }
            g.name_device("named", "Laptop").unwrap();
            g.name_device("other", "Phone").unwrap();
            let record = |session| {
                for c in g
                    .cut_commits(
                        g.node_id(),
                        session,
                        "2026-10-01T00:00:00Z".parse().unwrap(),
                    )
                    .unwrap()
                {
                    g.record_commit(&c).unwrap();
                }
            };
            let page = g.create_block(None, None, "Page").unwrap();
            g.commit();
            record(quiddity_core::Session::Begins);
            g.set_text(page, "Page edited").unwrap();
            g.commit();
            record(quiddity_core::Session::Continues);
        });
        let log = v.audit().unwrap();
        assert_eq!(log.commits_total, log.commits.len());
        let commit = log
            .commits
            .iter()
            .find(|c| c.entity.is_some())
            .expect("the edit touched one entity");
        assert_eq!(commit.entity.as_ref().unwrap().title, "Page edited");
        assert!(commit.at.parse::<jiff::Timestamp>().is_ok());
        let key: quiddity_core::CommitKey = commit.key.parse().expect("the shell reads this form");
        assert_eq!(key.node.get().to_string(), commit.node);
        assert_eq!(commit.device.as_deref(), Some("named"));
        assert_eq!(
            commit.device_name.as_deref(),
            Some("Laptop"),
            "named for its own device, not another's"
        );
        assert!(!commit.begins_session && !commit.has_content && !commit.dropped);
        assert!(
            log.commits.iter().any(|c| c.begins_session),
            "the first one began a session"
        );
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

    /// An entity's history is named, and holds every one of its changes, past
    /// the limit that the whole log's listing keeps to.
    #[test]
    fn an_entity_lists_all_its_changes() {
        let mut page = None;
        let v = view_with(|g| {
            page = Some(g.create_block(None, None, "Page").unwrap());
            for node in 1..=5 {
                let other = Graph::new_as(NodeId::new(node + 1000));
                other
                    .import(&g.updates_since(&Version::default()).unwrap())
                    .unwrap();
                other
                    .set_text(page.unwrap(), &format!("Page edited {node}"))
                    .unwrap();
                other.commit();
                g.import(&other.updates_since(&g.version()).unwrap())
                    .unwrap();
            }
        });
        let id = page.unwrap().to_string();
        let log = v.audit_listing(3).unwrap();
        assert_eq!(log.events.len(), 3, "the page's listing is cut");

        let history = v.entity_audit(&id).unwrap();
        assert!(!history.compacted);
        assert_eq!(history.dropped_ops, 0);
        assert_eq!(history.events.len(), 6, "made once, edited five times");
        assert_eq!(history.events[0].entities[0].title, "Page edited 5");
        let row = history.entity.unwrap();
        assert_eq!((row.id, row.edits, row.live), (id, 6, true));
        assert_eq!(history.nodes.len(), 6);
    }

    /// A page renamed, one deleted and a block taken from one to the other, in
    /// one change that another node then follows with a deletion.
    fn view_of_a_busy_change() -> (View, AuditEvent, [String; 3]) {
        let mut ids = Vec::new();
        let v = view_with(|g| {
            let kept = g.create_block(None, None, "Kept").unwrap();
            let gone = g.create_block(None, None, " Gone \nmore").unwrap();
            let moved = g.create_block(Some(gone), None, "moved").unwrap();
            g.commit();
            let mut last = Graph::from_snapshot(&g.snapshot().unwrap()).unwrap();
            for edit in [
                &(|g: &Graph| {
                    g.set_text(kept, "Kept on").unwrap();
                    g.move_block(moved, Some(kept), None).unwrap();
                    g.create_block(Some(gone), None, "new").unwrap();
                }) as &dyn Fn(&Graph),
                &|g: &Graph| g.delete_block(gone).unwrap(),
            ] {
                last = Graph::from_snapshot(&last.snapshot().unwrap()).unwrap();
                let node = 1000 + last.version().nodes().len() as u64;
                last.set_node_id(NodeId::new(node)).unwrap();
                edit(&last);
                last.commit();
            }
            g.import(&last.updates_since(&g.version()).unwrap())
                .unwrap();
            ids = [kept, gone, moved].map(|b| b.to_string()).to_vec();
        });
        let events = v.audit().unwrap().events;
        let busy = events
            .into_iter()
            .find(|e| {
                v.change_contents(&e.node, e.counter, e.ops, None)
                    .unwrap()
                    .total
                    == 3
            })
            .expect("the change that did three things");
        (v, busy, ids.try_into().unwrap())
    }

    /// A change opens on what it did, naming entities as they are now, or were
    /// then if they have gone.
    #[test]
    fn a_change_says_what_it_did() {
        let (v, e, [kept, gone, moved]) = view_of_a_busy_change();
        let read = v.change_contents(&e.node, e.counter, e.ops, None).unwrap();
        assert_eq!((read.total, read.elsewhere), (3, 0));
        let kept_then = || EntityThen {
            id: kept.clone(),
            title: "Kept on".to_owned(),
            live: true,
        };
        let gone_then = || EntityThen {
            id: gone.clone(),
            title: "Gone".to_owned(),
            live: false,
        };
        let [renamed, taken, new] = read.changes.as_slice() else {
            panic!("{read:?}");
        };
        assert_eq!(
            renamed,
            &BlockChanged {
                block: kept.clone(),
                entity: kept_then(),
                change: Changed::Edited {
                    from: "Kept".to_owned(),
                    to: "Kept on".to_owned(),
                },
            }
        );
        assert_eq!(
            taken,
            &BlockChanged {
                block: moved.clone(),
                entity: kept_then(),
                change: Changed::Moved {
                    text: "moved".to_owned(),
                    from: PlaceThen {
                        entity: gone_then(),
                        parent: Some(ParentThen {
                            id: gone.clone(),
                            text: " Gone \nmore".to_owned(),
                        }),
                    },
                    to: PlaceThen {
                        entity: kept_then(),
                        parent: Some(ParentThen {
                            id: kept.clone(),
                            text: "Kept on".to_owned(),
                        }),
                    },
                },
            }
        );
        assert_eq!(new.entity, gone_then());
        assert_eq!(
            new.change,
            Changed::Added {
                text: "new".to_owned()
            }
        );
    }

    /// Asked about one entity, it says only what was done there, and how much
    /// was done elsewhere. A block that moved concerns both ends.
    #[test]
    fn a_change_can_be_read_for_one_entity() {
        let (v, e, [kept, gone, _]) = view_of_a_busy_change();
        let read = |only: &str| {
            let read = v
                .change_contents(&e.node, e.counter, e.ops, Some(only))
                .unwrap();
            let kinds: Vec<_> = read
                .changes
                .iter()
                .map(|c| match c.change {
                    Changed::Added { .. } => "added",
                    Changed::Removed { .. } => "removed",
                    Changed::Edited { .. } => "edited",
                    Changed::Moved { .. } => "moved",
                    Changed::Trashed { .. } => "trashed",
                    Changed::Restored { .. } => "restored",
                })
                .collect();
            assert_eq!(kinds.len(), read.total);
            (kinds, read.elsewhere)
        };
        assert_eq!(read(&kept), (vec!["edited", "moved"], 1));
        assert_eq!(read(&gone), (vec!["moved", "added"], 1));
        assert_eq!(read("9@9"), (vec![], 3));
    }

    /// The audit log counts an edit for the entity its block is in now, so a
    /// block that has moved since is still found from there.
    #[test]
    fn a_change_to_a_block_that_has_since_moved_is_read_for_where_it_is() {
        let mut page = None;
        let v = view_with(|g| {
            let first = g.create_block(None, None, "First").unwrap();
            let block = g.create_block(Some(first), None, "block").unwrap();
            let second = g.create_block(None, None, "Second").unwrap();
            g.commit();
            let other = Graph::from_snapshot(&g.snapshot().unwrap()).unwrap();
            other.set_node_id(NodeId::new(1001)).unwrap();
            other.move_block(block, Some(second), None).unwrap();
            other.commit();
            g.import(&other.updates_since(&g.version()).unwrap())
                .unwrap();
            page = Some(second.to_string());
        });
        let events = v.audit().unwrap().events;
        let made = events.iter().find(|e| e.node != "1001").unwrap();
        let read = v
            .change_contents(&made.node, made.counter, made.ops, page.as_deref())
            .unwrap();
        assert_eq!((read.total, read.elsewhere), (2, 1), "it, and its new page");
    }

    /// A page in the trash is still in the graph, but not to be linked to.
    #[test]
    fn deleting_a_page_and_undoing_it_are_each_read() {
        let v = view_with(|g| {
            g.create_block(None, None, "Page").unwrap();
        });
        let id = v.entities().unwrap()[0].id.clone();
        let newest = || {
            let log = v.audit().unwrap();
            let e = &log.events[0];
            let mut read = v.change_contents(&e.node, e.counter, e.ops, None).unwrap();
            assert_eq!(read.total, 1);
            read.changes.remove(0)
        };
        let text = "Page".to_owned();
        // A node's changes within a second are one, so each edit has its own.
        v.graph.set_node_id(NodeId::new(1001)).unwrap();
        v.delete_entities(std::slice::from_ref(&id), jiff::Timestamp::UNIX_EPOCH)
            .unwrap();
        let deleted = newest();
        assert_eq!(deleted.change, Changed::Trashed { text: text.clone() });
        assert_eq!(
            (deleted.entity.title.as_str(), deleted.entity.live),
            ("Page", false)
        );
        v.graph.set_node_id(NodeId::new(1002)).unwrap();
        v.restore_entities(std::slice::from_ref(&id)).unwrap();
        let restored = newest();
        assert_eq!(restored.change, Changed::Restored { text });
        assert!(restored.entity.live);
    }

    #[test]
    fn a_long_change_is_cut_short() {
        let (v, e, _) = view_of_a_busy_change();
        let read = v
            .contents_listing(&e.node, e.counter, e.ops, None, 2)
            .unwrap();
        assert_eq!((read.changes.len(), read.total), (2, 3));
    }

    #[test]
    fn an_entity_in_the_trash_is_not_live() {
        let v = view_with(|g| {
            g.create_block(None, None, "Page").unwrap();
        });
        let id = v.entities().unwrap()[0].id.clone();
        v.delete_entities(std::slice::from_ref(&id), jiff::Timestamp::UNIX_EPOCH)
            .unwrap();
        assert!(!v.entity_audit(&id).unwrap().entity.unwrap().live);
    }

    #[test]
    fn something_that_is_not_an_entity_id_is_refused() {
        let v = view_with(|_| {});
        assert!(v.entity_audit("not an id").is_err());
        assert!(matches!(
            v.change_contents("1", 0, 1, Some("not an id")),
            Err(crate::Error::NotAnEntity(_))
        ));
        assert!(matches!(
            v.change_contents("not a node", 0, 1, None),
            Err(crate::Error::NotANode(_))
        ));
    }
}
