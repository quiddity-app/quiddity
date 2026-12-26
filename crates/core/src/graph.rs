use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::str::FromStr;
use std::sync::{Mutex, MutexGuard};

use jiff::Timestamp;
use loro::cursor::Side;
use loro::event::Diff;
use loro::{
    Container, ContainerID, ContainerType, ExportMode, Frontiers, ID, Index, LoroDoc, LoroText,
    LoroTree, LoroValue, TreeExternalDiff, TreeID, TreeParentId, UndoManager, UpdateOptions,
    ValueOrContainer, VersionVector,
};

use crate::devices::{DEVICES, REMOVED};
use crate::history::{FOLDED, HISTORY};
use crate::horizon::{HORIZONS, NODE_DEVICES};
use crate::syntax::nfc;
use crate::trash::is_trash;
use crate::{Error, NodeId, Result};

pub(crate) const BLOCKS: &str = "blocks";
pub(crate) const GRAPH: &str = "graph";
pub(crate) const TEXT: &str = "text";
/// Entity ID to when it was made and last changed, as seconds since the epoch
/// separated by a space: dates that were set rather than recorded.
pub(crate) const DATES: &str = "dates";
const SCHEMA_VERSION_KEY: &str = "schemaVersion";

/// The storage schema version written by this build.
pub const SCHEMA_VERSION: i64 = 1;

/// A block's identity: its node ID in the graph's tree.
///
/// This is internal to a graph and doesn't survive export and import; a block
/// that others refer to with `((…))` gets an `id` property instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlockId(pub(crate) TreeID);

impl BlockId {
    /// The ID with this node and counter: the other way from [`BlockId::parts`].
    pub(crate) fn from_parts(node: u64, counter: i32) -> Self {
        Self(TreeID::new(node, counter))
    }

    /// The node that made the block.
    #[must_use]
    pub fn node(self) -> NodeId {
        NodeId::new(self.0.peer)
    }

    /// The node that made the block and its counter there: what the ID is,
    /// without Loro's types, for encodings that must not change with them.
    pub(crate) fn parts(self) -> (u64, i32) {
        (self.0.peer, self.0.counter)
    }
}

impl fmt::Display for BlockId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for BlockId {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Ok(Self(TreeID::try_from(s)?))
    }
}

/// What a replica has seen: for each peer, how many of its edits.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Version(pub(crate) VersionVector);

impl Version {
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        self.0.encode()
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        Ok(Self(VersionVector::decode(bytes)?))
    }

    /// Extends this version to include everything in `other`.
    pub fn merge(&mut self, other: &Version) {
        self.0.merge(&other.0);
    }

    /// Whether everything in `other` is included in this version.
    #[must_use]
    pub fn includes(&self, other: &Version) -> bool {
        self.0.includes_vv(&other.0)
    }

    /// What both versions include.
    #[must_use]
    pub fn meet(&self, other: &Version) -> Version {
        Version(self.0.intersection(&other.0))
    }

    /// Every replica that made an edit this version includes, in order.
    #[must_use]
    pub fn nodes(&self) -> Vec<NodeId> {
        let mut nodes: Vec<_> = self.0.keys().map(|&peer| NodeId::new(peer)).collect();
        nodes.sort();
        nodes
    }

    /// How many edits by `node` this version includes.
    #[must_use]
    pub fn count_of(&self, node: NodeId) -> u64 {
        self.0
            .get(&node.get())
            .map_or(0, |&counter| u64::try_from(counter).unwrap_or(0))
    }

    /// How many edits this version includes that `base` doesn't: how far ahead
    /// of it this is.
    #[must_use]
    pub fn changes_beyond(&self, base: &Version) -> u64 {
        self.nodes()
            .into_iter()
            .map(|node| self.count_of(node).saturating_sub(base.count_of(node)))
            .sum()
    }
}

/// The maps that say something about the graph rather than being part of it.
/// Nothing that reads blocks reads them, so a new one belongs here only if
/// that is so of it.
const RECORDS: [&str; 6] = [HISTORY, FOLDED, DEVICES, REMOVED, HORIZONS, NODE_DEVICES];

/// How what was written since a version was written: see
/// [`Graph::written_since`].
#[derive(Debug, PartialEq)]
pub enum Turns {
    /// Each change by this device knowing all before it. Holds what the next
    /// change has to have known.
    InTurn(Version),
    /// Something was written not knowing of something else, or could need
    /// merging anyway.
    Apart,
}

/// What [`Graph::arrived_since`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Arrived {
    /// Nothing that changes a block: records about the graph, or nothing.
    Records,
    /// Only the text of these blocks, and records.
    Text(BTreeSet<BlockId>),
    /// Something else, so whatever was read may no longer be true.
    Anything,
}

/// The origin of the commits that undo skips: see [`Graph::commit_apart`].
const APART: &str = "apart";

/// One replica of a graph.
#[derive(Debug)]
pub struct Graph {
    doc: LoroDoc,
    /// Present once [`Graph::enable_undo`] has been called.
    undo: Mutex<Option<UndoManager>>,
    /// The node IDs this replica has been set to edit as, each with how many of
    /// its edits the graph held when it took it. What it has made since is its
    /// own, and is what another replica's edits under the same ID would clash
    /// with. See `node_id.rs`.
    pub(crate) nodes: Mutex<HashMap<u64, u64>>,
    /// Node IDs given up because another replica was found editing as them too.
    pub(crate) retired: Mutex<Vec<NodeId>>,
}

impl Default for Graph {
    fn default() -> Self {
        Self::new()
    }
}

impl Graph {
    /// Creates a new, empty graph, as a replica with a node ID of its own that
    /// nothing keeps: the next one will have another.
    #[must_use]
    pub fn new() -> Self {
        Self::new_as(Self::fresh_node_id())
    }

    /// Creates a new, empty graph, as the replica `node`, so that what it
    /// writes to begin with is by that replica and not by one that is never
    /// heard of again.
    #[must_use]
    pub fn new_as(node: NodeId) -> Self {
        let graph = Self::blank();
        graph
            .set_node_id(node)
            .expect("a node ID this build made is valid");
        graph
            .doc
            .get_map(GRAPH)
            .insert(SCHEMA_VERSION_KEY, SCHEMA_VERSION)
            .expect("inserting into a fresh map can't fail");
        graph.write_graph_id(Self::fresh_graph_id());
        graph.doc.commit();
        graph
    }

    /// Creates a replica with no content at all, for a device that is about
    /// to receive an existing graph by syncing.
    #[must_use]
    pub fn blank() -> Self {
        let doc = LoroDoc::new();
        doc.get_tree(BLOCKS).enable_fractional_index(0);
        // Recording is per replica and isn't synced, so every one turns it on.
        // Loro joins a replica's consecutive edits into one change, and the
        // change keeps the time of its first edit, so a merge interval of
        // zero keeps times to the second rather than to the quarter hour.
        doc.set_record_timestamp(true);
        doc.set_change_merge_interval(0);
        Self {
            doc,
            undo: Mutex::new(None),
            nodes: Mutex::default(),
            retired: Mutex::default(),
        }
    }

    /// Loads a replica from a snapshot.
    pub fn from_snapshot(bytes: &[u8]) -> Result<Self> {
        let graph = Self::blank();
        // A blank replica stays truly blank: a Loro document that has
        // imported anything, even nothing, ignores a compacted snapshot.
        let end = Self::version_of_updates(bytes)?;
        if end != Version::default() {
            graph.import_ending_at(bytes, &end)?;
        }
        Ok(graph)
    }

    /// When the block was created, if that was recorded and is still in the
    /// history this replica holds.
    pub fn created_at(&self, id: BlockId) -> Option<Timestamp> {
        if let Some((created, _)) = self.dates(id) {
            return Some(created);
        }
        self.recorded(ID::new(id.0.peer, id.0.counter))
    }

    /// When the entity was last changed, if [`Graph::set_dates`] was told.
    /// Otherwise the answer is in the changes to its blocks, which this
    /// doesn't read.
    pub fn modified_at(&self, id: BlockId) -> Option<Timestamp> {
        self.dates(id).map(|(_, modified)| modified)
    }

    /// Says when an entity was made and last changed, where history can't:
    /// a page imported from a file, whose own history is in git, say. They
    /// are data in the graph, so unlike the times Loro records they survive
    /// compaction.
    pub fn set_dates(&self, id: BlockId, created: Timestamp, modified: Timestamp) -> Result<()> {
        self.check(id)?;
        let dates = format!("{} {}", created.as_second(), modified.as_second());
        self.doc.get_map(DATES).insert(&id.to_string(), dates)?;
        Ok(())
    }

    fn dates(&self, id: BlockId) -> Option<(Timestamp, Timestamp)> {
        let value = self.doc.get_map(DATES).get(&id.to_string())?;
        let text = value.into_value().ok()?.into_string().ok()?;
        let (created, modified) = text.split_once(' ')?;
        Some((
            Timestamp::from_second(created.parse().ok()?).ok()?,
            Timestamp::from_second(modified.parse().ok()?).ok()?,
        ))
    }

    /// When the block was created or last moved (indented, say, or put under
    /// another parent), if that was recorded.
    pub fn placed_at(&self, id: BlockId) -> Option<Timestamp> {
        let op = self.tree().get_last_move_id(&id.0)?;
        self.recorded(op)
    }

    /// The time of the change containing `op`. Edits made before recording was
    /// on, or in history a compaction dropped, have none.
    fn recorded(&self, op: ID) -> Option<Timestamp> {
        let change = self.doc.get_change(op)?;
        (change.timestamp > 0)
            .then(|| Timestamp::from_second(change.timestamp).ok())
            .flatten()
    }

    /// Which blocks' text was edited since `since`, and when. A block appears
    /// once for each change that touched its text, so take the latest. Edits
    /// with no recorded time, or from before a compaction, are left out.
    pub fn text_edits_since(&self, since: &Version) -> Result<Vec<(BlockId, Timestamp)>> {
        // Loro's `find_id_spans_between` panics when a compaction cut the
        // history it is asked about, so walk each peer's changes instead,
        // starting no earlier than where the history starts.
        let mut from = since.clone();
        from.merge(&self.history_start());
        let to = self.doc.oplog_vv();
        if from.0.includes_vv(&to) {
            return Ok(Vec::new());
        }
        let mut edits = Vec::new();
        self.each_change(&from, |id, len, _, _| {
            if let Some(at) = self.recorded(id) {
                let containers = self.doc.get_changed_containers_in(id, len);
                edits.extend(
                    containers
                        .iter()
                        .filter_map(|c| self.block_with_text(c))
                        .map(|b| (b, at)),
                );
            }
        });
        Ok(edits)
    }

    /// Calls `visit` with where each change after `from` begins and how many
    /// operations it has. `from` must reach to where history starts.
    fn each_change(&self, from: &Version, mut visit: impl FnMut(ID, usize, u32, &Frontiers)) {
        for &peer in self.doc.oplog_vv().keys() {
            let mut counter = from.0.get(&peer).copied().unwrap_or(0);
            // A peer's changes end where its history does, which stops this.
            while let Some(change) = self.doc.get_change(ID::new(peer, counter)) {
                let until = change.id.counter
                    + i32::try_from(change.len).expect("Loro counts operations in an i32");
                visit(
                    ID::new(peer, counter),
                    usize::try_from(until - counter).expect("a change is not empty"),
                    change.lamport,
                    &change.deps,
                );
                counter = until;
            }
        }
    }

    /// What arrived after `before`, as far as anything read from the blocks
    /// goes, for a reader that keeps what it has read and would rather not
    /// read it all again.
    ///
    /// Most of what one device sends another is records about the graph
    /// (commits of history, what each device has seen), which change no block.
    pub fn arrived_since(&self, before: &Version) -> Arrived {
        // Nothing to compare with, or changes that compaction has swallowed.
        if *before == Version::default() || !before.0.includes_vv(&self.history_start().0) {
            return Arrived::Anything;
        }
        let mut blocks = BTreeSet::new();
        let mut other = false;
        self.each_change(before, |id, len, _, _| {
            for container in self.doc.get_changed_containers_in(id, len) {
                if let Some(block) = self.block_with_text(&container) {
                    blocks.insert(block);
                } else if !self.holds_records(&container) {
                    other = true;
                }
            }
        });
        match (other, blocks.is_empty()) {
            (true, _) => Arrived::Anything,
            (false, false) => Arrived::Text(blocks),
            (false, true) => Arrived::Records,
        }
    }

    /// Whether what was written since `seen` was all written in turn, so that
    /// nothing can have been made twice, or written where another replica had
    /// deleted.
    ///
    /// It was if each change was made by one of `mine` knowing everything that
    /// `known` holds and every change before it. Records about the graph never
    /// matter. `mine` are the nodes of this device, whose UI is a replica of
    /// its own that can lag. Writing in a block of `watched`, or in an entity
    /// of it, counts as apart, being what is left to merge.
    pub fn written_since(
        &self,
        seen: &Version,
        known: &Version,
        mine: &[NodeId],
        watched: &BTreeSet<BlockId>,
    ) -> Turns {
        // Nothing to compare with, or changes that compaction has swallowed.
        if *seen == Version::default() || !seen.0.includes_vv(&self.history_start().0) {
            return Turns::Apart;
        }
        let mut changes = Vec::new();
        let mut apart = false;
        self.each_change(seen, |id, len, lamport, deps| {
            let containers = self.doc.get_changed_containers_in(id, len);
            if containers.iter().all(|c| self.holds_records(c)) {
                return;
            }
            apart |= !watched.is_empty()
                && containers
                    .iter()
                    .filter_map(|c| self.block_with_text(c))
                    .any(|b| watched.contains(&b) || watched.contains(&self.entity_of(b)));
            let end = id.counter + i32::try_from(len).expect("Loro counts operations in an i32");
            changes.push((lamport, id.peer, end, deps.clone()));
        });
        // A change comes after everything it knew, in this order.
        changes.sort_by_key(|&(lamport, peer, ..)| (lamport, peer));
        let mut known = known.clone();
        for (_, peer, end, deps) in changes {
            let knew = self.doc.frontiers_to_vv(&deps);
            apart |= !mine.contains(&NodeId::new(peer))
                || knew.is_none_or(|knew| {
                    known
                        .0
                        .iter()
                        .any(|(&other, &to)| other != peer && knew.get(&other).copied() < Some(to))
                });
            let so_far = known.0.get(&peer).copied().unwrap_or(0);
            known.0.insert(peer, so_far.max(end));
        }
        if apart {
            Turns::Apart
        } else {
            Turns::InTurn(known)
        }
    }

    /// Whether `container` is one of those that only keep records about the
    /// graph, or is inside one.
    fn holds_records(&self, container: &ContainerID) -> bool {
        let Some(path) = self.doc.get_path_to_container(container) else {
            return false;
        };
        matches!(
            path.first(),
            Some((ContainerID::Root { name, .. }, _)) if RECORDS.contains(&name.as_str())
        )
    }

    /// The live block whose text is this container, if it is one. Found by
    /// asking Loro where the container is, which costs what the container's
    /// depth does, rather than by reading every block's: this is called for
    /// each container a change touched, and a graph has tens of thousands.
    pub(crate) fn block_with_text(&self, container: &ContainerID) -> Option<BlockId> {
        if !matches!(
            container,
            ContainerID::Normal {
                container_type: ContainerType::Text,
                ..
            }
        ) {
            return None;
        }
        // The tree, then the block's node, then its text under a key. Loro has
        // no path to a container whose block has been deleted, which is how a
        // block edited and then deleted is left out (`graph_model` checks).
        let path = self.doc.get_path_to_container(container)?;
        let [.., (_, Index::Node(node)), (_, Index::Key(_))] = path.as_slice() else {
            return None;
        };
        Some(BlockId(*node))
    }

    /// The schema version the graph was created with, if known yet.
    pub fn schema_version(&self) -> Option<i64> {
        match self.doc.get_map(GRAPH).get(SCHEMA_VERSION_KEY) {
            Some(ValueOrContainer::Value(LoroValue::I64(v))) => Some(v),
            _ => None,
        }
    }

    /// Exports the whole graph, history included.
    pub fn snapshot(&self) -> Result<Vec<u8>> {
        // Exporting a snapshot spoils a blank document: afterwards it ignores
        // a compacted snapshot, which is how a blank replica joins one. So a
        // blank replica's is exported from a document of no consequence.
        if self.version() == Version::default() {
            return Ok(LoroDoc::new().export(ExportMode::Snapshot)?);
        }
        Ok(self.doc.export(ExportMode::Snapshot)?)
    }

    /// Everything this replica has seen.
    pub fn version(&self) -> Version {
        Version(self.doc.oplog_vv())
    }

    /// The updates a replica at `version` is missing. A replica whose version
    /// predates this one's history can't be brought up to date with updates
    /// (they would never apply), so that is an error.
    pub fn updates_since(&self, version: &Version) -> Result<Vec<u8>> {
        if !self.can_update(version) {
            return Err(Error::BeforeHistory);
        }
        Ok(self.doc.export(ExportMode::updates(&version.0))?)
    }

    /// The version this replica's history starts at: empty if it has all of
    /// it, or where it was compacted by [`Graph::shallow_snapshot`].
    pub fn history_start(&self) -> Version {
        Version(self.doc.shallow_since_vv().to_vv())
    }

    /// Whether two blocks were made apart: neither by a replica that had the
    /// other. False if it can't be told, because the history that says so has
    /// been compacted away.
    pub fn made_apart(&self, a: BlockId, b: BlockId) -> bool {
        self.written_apart(a.0.id(), b.0.id())
    }

    /// [`Graph::made_apart`], for any two operations.
    pub(crate) fn written_apart(&self, a: ID, b: ID) -> bool {
        // There is no version to be had for one older than the history.
        let knew = |of: ID, other: ID| {
            self.doc
                .frontiers_to_vv(&Frontiers::from_id(of))
                .is_none_or(|had| had.includes_id(other))
        };
        !knew(a, b) && !knew(b, a)
    }

    /// Whether [`Graph::updates_since`] can bring a replica at `version` up
    /// to date.
    pub fn can_update(&self, version: &Version) -> bool {
        version.includes(&self.history_start())
    }

    /// A snapshot that keeps history only from `at` on (or from as close to
    /// it as this replica can). Loading it gives a replica that can only
    /// update peers that have reached `at`, and can only apply edits made on
    /// top of `at`.
    ///
    /// So it is safe to compact at a version every replica has reached once
    /// this replica has everything any replica has: whatever arrives later
    /// was made on top of `at`.
    pub fn shallow_snapshot(&self, at: &Version) -> Result<Vec<u8>> {
        let start = self.history_start();
        let mut at = at.meet(&self.version());
        at.merge(&start);
        if at == start {
            // Nothing more to drop.
            return self.snapshot();
        }
        let frontiers = self.doc.vv_to_frontiers(&at.0);
        Ok(self
            .doc
            .export(ExportMode::ShallowSnapshot(Cow::Owned(frontiers)))?)
    }

    /// The version a replica reaches by applying `updates` (as made by
    /// [`Graph::updates_since`], or a snapshot), as far as they say.
    pub fn version_of_updates(updates: &[u8]) -> Result<Version> {
        Ok(Version(
            LoroDoc::decode_import_blob_meta(updates, false)?.partial_end_vv,
        ))
    }

    /// Where a blob of updates, or a snapshot, starts: a replica can apply
    /// it once it has reached this. (A blank replica can start from any
    /// snapshot.)
    pub fn start_of(blob: &[u8]) -> Result<Version> {
        Ok(Version(
            LoroDoc::decode_import_blob_meta(blob, false)?.partial_start_vv,
        ))
    }

    /// Applies updates or a snapshot from another replica.
    ///
    /// A compacted replica can't apply edits made on history it has dropped:
    /// that is [`Error::BeforeHistory`]. Anything else that can't be applied
    /// here (updates whose causes this replica hasn't seen, which Loro would
    /// hold back without saying) is [`Error::NotApplied`].
    ///
    /// Changes under a node ID this replica has edited as, when it has made edits
    /// of its own under it and the changes carry more under it than it has, are
    /// [`Error::Twin`], and nothing is applied: another replica is editing as the
    /// same node, and Loro would take some of its edits and drop others, leaving
    /// the two replicas different and each believing they agree.
    pub fn import(&self, bytes: &[u8]) -> Result<()> {
        self.import_ending_at(bytes, &Self::version_of_updates(bytes)?)
    }

    /// Applies a run of updates, as [`Graph::import`] would one at a time, but
    /// as a single import. Loro rebuilds its picture of the text blocks'
    /// history for every import it applies, which for a large graph costs
    /// about as much as loading the snapshot did, so a log of many small
    /// chunks applied one by one takes minutes. Applied together they cost
    /// one rebuild.
    ///
    /// One difference from importing them one at a time: the twin check
    /// (see [`Graph::import`]) compares every chunk with the replica as it was
    /// before the batch, so successive chunks from a node this replica has
    /// claimed are all accepted where the second would have been refused. A
    /// replica that has claimed no node, as when a generation is loaded, can't
    /// tell the difference.
    pub fn import_all(&self, chunks: &[Vec<u8>]) -> Result<()> {
        let ends = chunks
            .iter()
            .map(|chunk| Self::version_of_updates(chunk))
            .collect::<Result<Vec<_>>>()?;
        for end in &ends {
            self.refuse_twins(end)?;
        }
        match self.doc.import_batch(chunks) {
            Ok(_) => {}
            Err(loro::LoroError::ImportUpdatesThatDependsOnOutdatedVersion) => {
                return Err(Error::BeforeHistory);
            }
            Err(e) => return Err(e.into()),
        }
        let version = self.version();
        if ends.iter().any(|end| !version.includes(end)) {
            return Err(Error::NotApplied);
        }
        Ok(())
    }

    /// [`Graph::import`], for a caller that has already read where `bytes`
    /// end. Reading it means decoding the blob's metadata, which for a large
    /// snapshot costs as much as applying it, so it is done once.
    fn import_ending_at(&self, bytes: &[u8], end: &Version) -> Result<()> {
        self.refuse_twins(end)?;
        match self.doc.import(bytes) {
            Ok(_) => {}
            Err(loro::LoroError::ImportUpdatesThatDependsOnOutdatedVersion) => {
                return Err(Error::BeforeHistory);
            }
            Err(e) => return Err(e.into()),
        }
        if !self.version().includes(end) {
            return Err(Error::NotApplied);
        }
        Ok(())
    }

    fn undoer(&self) -> MutexGuard<'_, Option<UndoManager>> {
        self.undo.lock().expect("undo lock poisoned")
    }

    /// Starts recording this replica's own edits so that they can be undone.
    /// Edits made before this, and other replicas' edits, are never undone.
    /// Each commit is one step, unless grouped (see
    /// [`Graph::begin_undo_group`]), so a multi-block operation done in one
    /// commit undoes as one unit.
    pub fn enable_undo(&self) {
        self.undoer().get_or_insert_with(|| {
            let mut undo = UndoManager::new(&self.doc);
            // History's own records are never undone: they say what
            // happened, and what is folded stays folded. Nor is who may
            // connect, which nobody undoing an edit would mean to change.
            undo.add_exclude_origin_prefix(APART);
            undo
        });
    }

    /// Commits what was written to history's records or the list of devices,
    /// apart from the edits before it, so that undo leaves it alone.
    ///
    /// Loro merges an undo group's edits only while their counters run on, and
    /// this transaction takes some, so a write to history between two edits
    /// of one group splits it into two undo steps. Write history between
    /// groups, not inside one.
    pub(crate) fn commit_apart(&self) {
        self.doc
            .commit_with(loro::CommitOptions::new().origin(APART));
    }

    /// Undoes the latest step. False if there was nothing to undo, or undo
    /// isn't enabled.
    pub fn undo(&self) -> Result<bool> {
        self.commit();
        self.undoer().as_mut().map_or(Ok(false), |u| Ok(u.undo()?))
    }

    /// Redoes the step last undone. False if there is none.
    pub fn redo(&self) -> Result<bool> {
        self.commit();
        self.undoer().as_mut().map_or(Ok(false), |u| Ok(u.redo()?))
    }

    /// The entities, of those there are now, that something in has changed
    /// since `before`: text edited, or blocks made, moved or deleted. What an
    /// undo changed, say, which may be nowhere near what is being looked at.
    pub fn entities_changed_since(&self, before: &Version) -> Result<BTreeSet<BlockId>> {
        self.commit();
        let frontiers = self.doc.vv_to_frontiers(&before.0);
        let mut blocks = BTreeSet::new();
        for (container, diff) in self
            .doc
            .diff(&frontiers, &self.doc.state_frontiers())?
            .iter()
        {
            blocks.extend(self.block_with_text(container));
            // Put in the trash or taken out of it.
            if let Diff::Map(map) = diff
                && is_trash(container)
            {
                blocks.extend(
                    map.updated
                        .keys()
                        .filter_map(|id| id.parse::<BlockId>().ok()),
                );
            }
            let Diff::Tree(tree) = diff else {
                continue;
            };
            for item in &tree.diff {
                blocks.insert(BlockId(item.target));
                // Where a block went from has changed too.
                if let TreeExternalDiff::Move { old_parent, .. }
                | TreeExternalDiff::Delete { old_parent, .. } = &item.action
                    && let TreeParentId::Node(parent) = old_parent
                {
                    blocks.insert(BlockId(*parent));
                }
            }
        }
        Ok(blocks
            .into_iter()
            .filter(|&block| self.contains(block) && !self.is_trashed(block))
            .map(|block| self.entity_of(block))
            .collect())
    }

    /// Forgets everything that could be undone or redone.
    pub fn clear_undo(&self) {
        self.commit();
        if let Some(undo) = self.undoer().as_ref() {
            undo.clear();
        }
    }

    /// Until [`Graph::end_undo_group`], the commits made are one undo step:
    /// a burst of typing, say.
    pub fn begin_undo_group(&self) -> Result<()> {
        self.commit();
        if let Some(undo) = self.undoer().as_mut() {
            undo.group_start()?;
        }
        Ok(())
    }

    pub fn end_undo_group(&self) {
        self.commit();
        if let Some(undo) = self.undoer().as_mut() {
            undo.group_end();
        }
    }

    /// Ends the current transaction. Edits made since the last commit sync
    /// and undo as one unit.
    pub fn commit(&self) {
        self.doc.commit();
    }

    pub(crate) fn doc(&self) -> &LoroDoc {
        &self.doc
    }

    fn tree(&self) -> LoroTree {
        self.doc.get_tree(BLOCKS)
    }

    /// The root blocks, which are the graph's entities, in order, apart from
    /// those in the trash.
    pub fn roots(&self) -> Vec<BlockId> {
        let trashed = self.trashed_roots();
        let mut roots = self.all_roots();
        roots.retain(|root| !trashed.contains(root));
        roots
    }

    /// The root blocks, those in the trash included: what an index among them
    /// counts.
    pub(crate) fn all_roots(&self) -> Vec<BlockId> {
        self.children_of(TreeParentId::Root)
    }

    /// A block's children, in order.
    pub fn children(&self, id: BlockId) -> Vec<BlockId> {
        self.children_of(TreeParentId::Node(id.0))
    }

    fn children_of(&self, parent: TreeParentId) -> Vec<BlockId> {
        self.tree()
            .children(parent)
            .unwrap_or_default()
            .into_iter()
            .map(BlockId)
            .collect()
    }

    /// A block's parent, or `None` for a root block.
    pub fn parent(&self, id: BlockId) -> Option<BlockId> {
        match self.tree().parent(id.0) {
            Some(TreeParentId::Node(p)) => Some(BlockId(p)),
            _ => None,
        }
    }

    /// Whether the block exists and hasn't been deleted. One in the trash is
    /// still here: see [`Graph::is_trashed`].
    pub fn contains(&self, id: BlockId) -> bool {
        let tree = self.tree();
        tree.contains(id.0) && !tree.is_node_deleted(&id.0).unwrap_or(true)
    }

    /// Every live block, depth first, in document order.
    pub fn blocks(&self) -> Vec<BlockId> {
        let mut out = Vec::new();
        let mut stack: Vec<BlockId> = self.roots().into_iter().rev().collect();
        while let Some(id) = stack.pop() {
            out.push(id);
            stack.extend(self.children(id).into_iter().rev());
        }
        out
    }

    /// Every live block with its parent and text, depth first in document
    /// order, as [`Graph::blocks`] and [`Graph::text`] would give them, but
    /// reading the tree once rather than asking for each block in turn, which
    /// costs several times as much. Whole-graph work (the index, the list of
    /// entities, search) uses this, so what is in the trash is left out.
    pub fn scan(&self) -> Result<Vec<Scanned>> {
        self.scan_reusing(&mut HashMap::new())
    }

    /// As [`Graph::scan`], but a block whose text is in `known` takes it from
    /// there (removing it) instead of asking Loro, which is where most of the
    /// time goes. The caller says which texts are still true.
    pub fn scan_reusing(&self, known: &mut HashMap<BlockId, String>) -> Result<Vec<Scanned>> {
        let tree = self.tree();
        let mut nodes = tree.get_nodes(false);
        // Before any text is read, so that what is in the trash costs little.
        let mut hidden: HashSet<TreeID> = HashSet::new();
        let mut unvisited: Vec<TreeID> = self.trashed_roots().into_iter().map(|b| b.0).collect();
        if !unvisited.is_empty() {
            let mut under: HashMap<TreeID, Vec<TreeID>> = HashMap::new();
            for node in &nodes {
                if let TreeParentId::Node(parent) = node.parent {
                    under.entry(parent).or_default().push(node.id);
                }
            }
            while let Some(id) = unvisited.pop() {
                hidden.insert(id);
                unvisited.extend(under.remove(&id).unwrap_or_default());
            }
            nodes.retain(|node| !hidden.contains(&node.id));
        }
        // Texts are read in the order Loro stores the nodes in, which is much
        // faster than document order.
        let mut texts = Vec::with_capacity(nodes.len());
        for node in &nodes {
            texts.push(match known.remove(&BlockId(node.id)) {
                Some(text) => text,
                None => match tree.get_meta(node.id)?.get(TEXT) {
                    Some(ValueOrContainer::Container(Container::Text(text))) => text.to_string(),
                    _ => return Err(Error::MissingText(BlockId(node.id))),
                },
            });
        }
        let mut texts: Vec<Option<String>> = texts.into_iter().map(Some).collect();
        let mut children: HashMap<Option<TreeID>, Vec<(usize, usize)>> = HashMap::new();
        for (at, node) in nodes.iter().enumerate() {
            let parent = match node.parent {
                TreeParentId::Node(p) => Some(p),
                TreeParentId::Root => None,
                // Deleted nodes were left out, but nothing else is a block.
                _ => continue,
            };
            children.entry(parent).or_default().push((node.index, at));
        }
        for siblings in children.values_mut() {
            siblings.sort_unstable();
        }
        let mut out = Vec::with_capacity(nodes.len());
        let mut stack: Vec<(Option<TreeID>, usize)> = children
            .get(&None)
            .into_iter()
            .flatten()
            .rev()
            .map(|&(_, at)| (None, at))
            .collect();
        while let Some((parent, at)) = stack.pop() {
            let id = nodes[at].id;
            out.push(Scanned {
                id: BlockId(id),
                parent: parent.map(BlockId),
                text: texts[at].take().unwrap_or_default(),
            });
            stack.extend(
                children
                    .get(&Some(id))
                    .into_iter()
                    .flatten()
                    .rev()
                    .map(|&(_, child)| (Some(id), child)),
            );
        }
        Ok(out)
    }

    /// The root block above `id`, or `id` itself if it is a root.
    pub fn entity_of(&self, mut id: BlockId) -> BlockId {
        while let Some(parent) = self.parent(id) {
            id = parent;
        }
        id
    }

    fn check(&self, id: BlockId) -> Result<()> {
        if self.contains(id) {
            Ok(())
        } else {
            Err(Error::NoSuchBlock(id))
        }
    }

    fn text_container(&self, id: BlockId) -> Result<LoroText> {
        self.check(id)?;
        match self.tree().get_meta(id.0)?.get(TEXT) {
            Some(ValueOrContainer::Container(Container::Text(text))) => Ok(text),
            _ => Err(Error::MissingText(id)),
        }
    }

    /// A block's Markdown text.
    pub fn text(&self, id: BlockId) -> Result<String> {
        Ok(self.text_container(id)?.to_string())
    }

    /// Replaces a block's text, recorded as a minimal character-level diff so
    /// that it merges cleanly with concurrent edits.
    pub fn set_text(&self, id: BlockId, text: &str) -> Result<()> {
        self.text_container(id)?
            .update(&nfc(text), UpdateOptions::default())?;
        Ok(())
    }

    /// Replaces `len` UTF-16 code units of a block's text, starting at `pos`,
    /// with `insert`: the unit `CodeMirror` and JavaScript strings count in, so
    /// an editor's changes apply as they were made rather than as a diff.
    pub fn splice_text(&self, id: BlockId, pos: usize, len: usize, insert: &str) -> Result<()> {
        let text = self.text_container(id)?;
        let end = pos.saturating_add(len);
        if end > text.len_utf16() {
            return Err(Error::OutOfRange(id));
        }
        text.splice_utf16(pos, len, &nfc(insert))?;
        Ok(())
    }

    /// The operation that wrote the character at `pos`, counted in characters,
    /// of a block's text. `None` if there is no such character.
    pub(crate) fn written_by(&self, id: BlockId, pos: usize) -> Result<Option<ID>> {
        let text = self.text_container(id)?;
        if pos >= text.len_unicode() {
            return Ok(None);
        }
        Ok(text.get_cursor(pos, Side::Middle).and_then(|c| c.id))
    }

    /// The length of a block's text in UTF-16 code units.
    pub fn text_len_utf16(&self, id: BlockId) -> Result<usize> {
        Ok(self.text_container(id)?.len_utf16())
    }

    /// Creates a block under `parent` (or as a new root), at `index` among its
    /// siblings or at the end.
    pub fn create_block(
        &self,
        parent: Option<BlockId>,
        index: Option<usize>,
        text: &str,
    ) -> Result<BlockId> {
        if let Some(p) = parent {
            self.check(p)?;
        }
        let tree = self.tree();
        let parent = parent_id(parent);
        let node = match index {
            Some(i) => tree.create_at(parent, i)?,
            None => tree.create(parent)?,
        };
        let meta = tree.get_meta(node)?;
        meta.insert_container(TEXT, LoroText::new())?
            .insert(0, &nfc(text))?;
        Ok(BlockId(node))
    }

    /// Moves a block, with its children, under `parent` (or to the roots), at
    /// `index` among its new siblings or at the end. The index is the block's
    /// final position, so when moving within the same parent it counts the
    /// siblings other than the block itself.
    pub fn move_block(
        &self,
        id: BlockId,
        parent: Option<BlockId>,
        index: Option<usize>,
    ) -> Result<()> {
        self.check(id)?;
        let tree = self.tree();
        let parent = parent_id(parent);
        match index {
            Some(i) => tree.mov_to(id.0, parent, i)?,
            None => tree.mov(id.0, parent)?,
        }
        Ok(())
    }

    /// Deletes a block and its children, for good. An entity goes to the trash
    /// instead: see [`Graph::trash`]. What another device puts under the block
    /// or types in it without knowing is found by [`Graph::rescue`].
    pub fn delete_block(&self, id: BlockId) -> Result<()> {
        self.check(id)?;
        self.tree().delete(id.0)?;
        Ok(())
    }
}

/// A block as [`Graph::scan`] reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scanned {
    pub id: BlockId,
    /// `None` for a root block, which is an entity.
    pub parent: Option<BlockId>,
    pub text: String,
}

fn parent_id(parent: Option<BlockId>) -> TreeParentId {
    parent.map_or(TreeParentId::Root, |p| TreeParentId::Node(p.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Tree operations are checked against a model in tests/graph_model.rs,
    // and snapshots and updates in tests/sync.rs.

    #[test]
    fn text_is_stored_composed() -> Result<()> {
        let graph = Graph::new();
        let page = graph.create_block(None, None, "Cafe\u{301}")?;
        assert_eq!(graph.text(page)?, "Caf\u{e9}");
        graph.set_text(page, "Nin\u{303}o")?;
        assert_eq!(graph.text(page)?, "Ni\u{f1}o");
        let len = graph.text_len_utf16(page)?;
        graph.splice_text(page, len, 0, " re\u{301}sume\u{301}")?;
        assert_eq!(graph.text(page)?, "Ni\u{f1}o r\u{e9}sum\u{e9}");
        Ok(())
    }

    #[test]
    fn deleted_blocks_are_gone() -> Result<()> {
        let graph = Graph::new();
        let page = graph.create_block(None, None, "Page")?;
        let child = graph.create_block(Some(page), None, "child")?;
        let grandchild = graph.create_block(Some(child), None, "grandchild")?;
        assert_eq!(graph.entity_of(grandchild), page);
        graph.delete_block(child)?;
        for gone in [child, grandchild] {
            assert!(!graph.contains(gone));
            assert!(matches!(graph.text(gone), Err(Error::NoSuchBlock(_))));
            assert!(graph.create_block(Some(gone), None, "x").is_err());
        }
        Ok(())
    }

    #[test]
    fn splicing_counts_utf16_units() -> Result<()> {
        let graph = Graph::new();
        let block = graph.create_block(None, None, "a😀b")?;
        // The emoji is two UTF-16 units, so `b` starts at 3.
        assert_eq!(graph.text_len_utf16(block)?, 4);
        graph.splice_text(block, 3, 1, "B!")?;
        graph.splice_text(block, 1, 2, "-")?;
        assert_eq!(graph.text(block)?, "a-B!");
        assert!(graph.splice_text(block, 3, 2, "").is_err(), "past the end");
        assert!(graph.splice_text(block, 9, 0, "x").is_err());
        assert_eq!(
            graph.text(block)?,
            "a-B!",
            "a rejected splice changes nothing"
        );
        Ok(())
    }

    #[test]
    fn scanning_takes_known_texts_instead_of_asking() -> Result<()> {
        let graph = Graph::new();
        let page = graph.create_block(None, None, "Page")?;
        let kept = graph.create_block(Some(page), None, "kept")?;
        let other = graph.create_block(Some(page), None, "other")?;
        let mut known = HashMap::from([(kept, "remembered".to_owned())]);
        let scanned = graph.scan_reusing(&mut known)?;
        let texts: Vec<_> = scanned.iter().map(|b| b.text.as_str()).collect();
        assert_eq!(texts, ["Page", "remembered", "other"]);
        assert_eq!(scanned[2].id, other);
        assert!(known.is_empty(), "what was used is taken");
        Ok(())
    }

    fn texts(graph: &Graph, parent: BlockId) -> Result<Vec<String>> {
        graph
            .children(parent)
            .into_iter()
            .map(|b| graph.text(b))
            .collect()
    }

    /// A graph with undo on and one entity with a block, ready to edit.
    fn undoable() -> Result<(Graph, BlockId)> {
        let graph = Graph::new();
        let page = graph.create_block(None, None, "Page")?;
        let block = graph.create_block(Some(page), None, "one")?;
        graph.commit();
        graph.enable_undo();
        Ok((graph, block))
    }

    #[test]
    fn each_commit_is_a_step_and_redo_replays_it() -> Result<()> {
        let (graph, block) = undoable()?;
        graph.splice_text(block, 3, 0, " two")?;
        graph.commit();
        graph.splice_text(block, 7, 0, " three")?;
        graph.commit();
        assert!(graph.undo()?);
        assert_eq!(graph.text(block)?, "one two");
        assert!(graph.undo()?);
        assert_eq!(graph.text(block)?, "one");
        assert!(!graph.undo()?, "nothing left");
        assert!(graph.redo()?);
        assert!(graph.redo()?);
        assert_eq!(graph.text(block)?, "one two three");
        assert!(!graph.redo()?);
        Ok(())
    }

    #[test]
    fn a_group_is_one_step() -> Result<()> {
        let (graph, block) = undoable()?;
        graph.begin_undo_group()?;
        for (i, c) in ["a", "b", "c"].iter().enumerate() {
            graph.splice_text(block, 3 + i, 0, c)?;
            graph.commit();
        }
        graph.end_undo_group();
        graph.splice_text(block, 6, 0, "!")?;
        graph.commit();
        assert!(graph.undo()?);
        assert_eq!(graph.text(block)?, "oneabc", "the bang was its own step");
        assert!(graph.undo()?);
        assert_eq!(graph.text(block)?, "one", "and the group came away whole");
        Ok(())
    }

    #[test]
    fn structure_undoes_too() -> Result<()> {
        let (graph, block) = undoable()?;
        let page = graph.parent(block).unwrap();
        let second = graph.create_block(Some(page), None, "two")?;
        graph.commit();
        graph.move_block(second, Some(block), None)?;
        graph.commit();
        assert_eq!(graph.parent(second), Some(block));
        assert!(graph.undo()?);
        assert_eq!(graph.parent(second), Some(page), "moved back");
        assert!(graph.undo()?);
        assert!(!graph.contains(second), "creation undone");
        assert_eq!(texts(&graph, page)?, ["one"]);
        assert!(graph.redo()?);
        assert_eq!(
            texts(&graph, page)?,
            ["one", "two"],
            "and redone, text and all"
        );
        Ok(())
    }

    #[test]
    fn deleting_a_block_undoes_with_its_text() -> Result<()> {
        let (graph, block) = undoable()?;
        graph.splice_text(block, 3, 0, "!")?;
        graph.commit();
        graph.delete_block(block)?;
        graph.commit();
        assert!(!graph.contains(block));
        assert!(graph.undo()?);
        // Loro brings the block back, text and all, under its old id (before
        // 1.21 it was a new block, and an id held across the undo was dead).
        let page = graph.roots()[0];
        assert_eq!(texts(&graph, page)?, ["one!"]);
        assert!(graph.contains(block));
        assert_eq!(graph.text(block)?, "one!");
        Ok(())
    }

    #[test]
    fn only_this_replicas_edits_are_undone() -> Result<()> {
        let (graph, block) = undoable()?;
        let other = Graph::blank();
        other.import(&graph.snapshot()?)?;
        other.splice_text(block, 0, 0, "their ")?;
        other.commit();
        graph.import(&other.updates_since(&Version::default())?)?;
        graph.splice_text(block, graph.text_len_utf16(block)?, 0, " mine")?;
        graph.commit();
        assert_eq!(graph.text(block)?, "their one mine");
        assert!(graph.undo()?);
        assert_eq!(graph.text(block)?, "their one");
        assert!(!graph.undo()?, "theirs is not ours to undo");
        Ok(())
    }

    /// Whatever kind of step it was, the entities it was in are the ones that
    /// changed, unless they have gone with it.
    #[test]
    fn what_a_step_changed_is_the_entities_it_was_in() -> Result<()> {
        let (graph, block) = undoable()?;
        let page = graph.entity_of(block);
        let other = graph.create_block(None, None, "Other")?;
        let there = graph.create_block(Some(other), None, "there")?;
        graph.commit();
        let changed = |edit: &dyn Fn() -> Result<()>| -> Result<[Vec<BlockId>; 2]> {
            let mut before = graph.version();
            edit()?;
            let done = graph.entities_changed_since(&before)?;
            before = graph.version();
            assert!(graph.undo()?);
            let undone = graph.entities_changed_since(&before)?;
            Ok([done, undone].map(|ids| ids.into_iter().collect()))
        };
        let both = [vec![page, other], vec![page, other]];
        let one = |id| [vec![id], vec![id]];
        assert_eq!(changed(&|| graph.set_text(block, "x"))?, one(page));
        assert_eq!(changed(&|| graph.set_text(other, "x"))?, one(other));
        assert_eq!(changed(&|| graph.delete_block(there))?, one(other));
        assert_eq!(
            changed(&|| graph.create_block(Some(page), None, "new").map(drop))?,
            one(page)
        );
        assert_eq!(
            changed(&|| graph.move_block(there, Some(page), None))?,
            both
        );
        // Gone, and then back.
        assert_eq!(
            changed(&|| graph.delete_block(other))?,
            [vec![], vec![other]]
        );
        let now = graph.version();
        assert!(graph.entities_changed_since(&now)?.is_empty());
        Ok(())
    }

    #[test]
    fn undo_can_be_cleared_and_is_off_until_enabled() -> Result<()> {
        let (graph, block) = undoable()?;
        graph.splice_text(block, 3, 0, "!")?;
        graph.commit();
        graph.clear_undo();
        assert!(!graph.undo()?);
        assert_eq!(graph.text(block)?, "one!");

        let plain = Graph::new();
        let page = plain.create_block(None, None, "P")?;
        plain.commit();
        assert!(!plain.undo()? && !plain.redo()?);
        plain.begin_undo_group()?;
        plain.end_undo_group();
        plain.clear_undo();
        assert!(plain.contains(page));
        Ok(())
    }

    #[test]
    fn block_ids_round_trip_as_text() -> Result<()> {
        let graph = Graph::new();
        let block = graph.create_block(None, None, "x")?;
        assert_eq!(block.to_string().parse::<BlockId>()?, block);
        Ok(())
    }

    mod times {
        use super::*;

        fn now() -> Timestamp {
            Timestamp::now()
        }

        #[test]
        fn creation_and_moves_are_stamped_to_the_second() -> Result<()> {
            let before = now().as_second();
            let graph = Graph::new();
            let page = graph.create_block(None, None, "Page")?;
            let a = graph.create_block(Some(page), None, "a")?;
            let b = graph.create_block(Some(page), None, "b")?;
            graph.commit();
            graph.move_block(b, Some(a), None)?;
            graph.commit();
            let after = now().as_second();
            let within = |t: Option<Timestamp>| {
                let t = t.expect("recorded").as_second();
                // Loro rounds to the nearest second.
                (before - 1..=after + 1).contains(&t)
            };
            assert!(within(graph.created_at(page)));
            assert!(within(graph.created_at(b)));
            assert!(within(graph.placed_at(b)), "a move is stamped");
            Ok(())
        }

        /// The shell hands its snapshot to the UI before anything has been
        /// synced; that must not stop the replica joining a compacted graph.
        #[test]
        fn a_blank_replica_can_be_snapshotted_and_still_join_a_compacted_graph() -> Result<()> {
            let source = Graph::new();
            source.create_block(None, None, "a")?;
            source.commit();
            let at = source.version();
            source.create_block(None, None, "b")?;
            source.commit();
            let compacted = Graph::from_snapshot(&source.shallow_snapshot(&at)?)?;

            let blank = Graph::blank();
            assert_eq!(
                Graph::version_of_updates(&blank.snapshot()?)?,
                Version::default()
            );
            blank.import(&compacted.snapshot()?)?;
            assert_eq!(blank.version(), compacted.version());
            Ok(())
        }

        #[test]
        fn edits_made_while_not_recording_have_no_time() -> Result<()> {
            // A replica that never recorded times. It must have nothing
            // earlier: Loro joins an unstamped change onto the one before it,
            // which would lend it that one's time.
            let graph = Graph::blank();
            graph.doc.set_record_timestamp(false);
            let page = graph.create_block(None, None, "Page")?;
            graph.commit();
            assert_eq!(graph.created_at(page), None);
            assert_eq!(graph.placed_at(page), None);
            Ok(())
        }

        #[test]
        fn text_edits_since_names_only_the_blocks_edited_after() -> Result<()> {
            let graph = Graph::new();
            let page = graph.create_block(None, None, "Page")?;
            let a = graph.create_block(Some(page), None, "a")?;
            let b = graph.create_block(Some(page), None, "b")?;
            graph.commit();
            let seen = graph.version();
            graph.splice_text(b, 1, 0, "!")?;
            graph.commit();
            let edits = graph.text_edits_since(&seen)?;
            assert!(edits.iter().all(|(block, _)| *block == b), "{edits:?}");
            assert!(!edits.is_empty());
            let everything = graph.text_edits_since(&Version::default())?;
            for block in [page, a, b] {
                assert!(everything.iter().any(|(e, _)| *e == block));
            }
            assert_eq!(graph.text_edits_since(&graph.version())?, []);
            Ok(())
        }

        #[test]
        fn text_edits_since_names_each_edit_once_when_a_peer_has_several_changes() -> Result<()> {
            // Loro joins a peer's consecutive edits into one change, and starts
            // another only when what it depends on changes: an import does.
            let graph = Graph::new();
            let page = graph.create_block(None, None, "Page")?;
            let a = graph.create_block(Some(page), None, "a")?;
            let b = graph.create_block(Some(page), None, "b")?;
            graph.commit();
            let seen = graph.version();
            let other = Graph::from_snapshot(&graph.snapshot()?)?;

            graph.splice_text(a, 1, 0, "!")?;
            graph.commit();
            let before = other.version();
            other.splice_text(page, 0, 0, "?")?;
            other.commit();
            graph.import(&other.updates_since(&before)?)?;
            graph.splice_text(b, 1, 0, "!")?;
            graph.commit();

            // Each block once, though the walk starts part-way through the
            // history and a later change follows the first it reads.
            let edits = graph.text_edits_since(&seen)?;
            for block in [page, a, b] {
                let named = edits.iter().filter(|(e, _)| *e == block).count();
                assert_eq!(named, 1, "{block:?} in {edits:?}");
            }
            assert_eq!(edits.len(), 3, "{edits:?}");
            Ok(())
        }
    }

    #[test]
    fn what_arrived_is_records_text_or_anything() {
        let ours = Graph::new();
        let block = ours.create_block(None, None, "a page").unwrap();
        ours.commit();
        let theirs = Graph::from_snapshot(&ours.snapshot().unwrap()).unwrap();
        let arrive = |write: &dyn Fn()| {
            write();
            theirs.commit();
            let before = ours.version();
            ours.import(&theirs.updates_since(&before).unwrap())
                .unwrap();
            ours.arrived_since(&before)
        };
        assert_eq!(arrive(&|| {}), Arrived::Records);
        assert_eq!(
            arrive(&|| {
                let heads = theirs.heads_of(&theirs.version());
                theirs.record_horizon("theirs", "ours", &heads).unwrap();
            }),
            Arrived::Records
        );
        assert_eq!(
            arrive(&|| theirs.set_text(block, "their page").unwrap()),
            Arrived::Text(BTreeSet::from([block]))
        );
        assert_eq!(
            arrive(&|| {
                theirs.create_block(Some(block), None, "new").unwrap();
            }),
            Arrived::Anything
        );
        assert_eq!(ours.arrived_since(&Version::default()), Arrived::Anything);

        // Compacted past where the reader was, nothing says what it missed.
        let old = theirs.version();
        theirs.set_text(block, "changed").unwrap();
        theirs.commit();
        let compacted =
            Graph::from_snapshot(&theirs.shallow_snapshot(&theirs.version()).unwrap()).unwrap();
        assert_eq!(compacted.arrived_since(&old), Arrived::Anything);
    }

    /// Only another device's writing, or our own made without having seen it,
    /// is apart. Records never are.
    #[test]
    fn what_was_written_apart() {
        let ours = Graph::new();
        let ui = Graph::from_snapshot(&ours.snapshot().unwrap()).unwrap();
        let mine = [ours.node_id(), ui.node_id()];
        let send = |from: &Graph, to: &Graph| {
            to.import(&from.updates_since(&to.version()).unwrap())
                .unwrap();
        };
        let known = ours.version();
        let apart = |ours: &Graph, seen: &Version, known: &Version| {
            ours.written_since(seen, known, &mine, &BTreeSet::new()) == Turns::Apart
        };
        assert!(
            apart(&ours, &Version::default(), &known),
            "nothing to go by"
        );
        assert!(!apart(&ours, &known, &known), "nothing new");

        ui.create_block(None, None, "typed").unwrap();
        ui.commit();
        send(&ui, &ours);
        assert!(!apart(&ours, &known, &known), "our UI, up to date");

        // What it goes on to type needn't know what it typed before as a
        // separate thing: Loro may join the two.
        let typed = ours.version();
        ui.create_block(None, None, "typed on").unwrap();
        ui.commit();
        send(&ui, &ours);
        assert!(!apart(&ours, &typed, &typed), "our UI, typing on");

        let theirs = Graph::from_snapshot(&ours.snapshot().unwrap()).unwrap();
        let heads = theirs.heads_of(&theirs.version());
        theirs.record_horizon("theirs", "ours", &heads).unwrap();
        theirs.commit();
        let before = ours.version();
        send(&theirs, &ours);
        assert!(!apart(&ours, &before, &before), "their records");

        theirs.create_block(None, None, "theirs").unwrap();
        theirs.commit();
        let before = ours.version();
        send(&theirs, &ours);
        assert!(apart(&ours, &before, &before), "their writing");

        // Our UI writes before it has been sent that.
        let after = ours.version();
        ui.create_block(None, None, "not knowing").unwrap();
        ui.commit();
        send(&ui, &ours);
        assert!(apart(&ours, &after, &after), "our UI, behind");

        // Two of our own replicas writing at once, both knowing what was last
        // read whole.
        send(&ours, &ui);
        let known = ours.version();
        ours.create_block(None, None, "here").unwrap();
        ours.commit();
        ui.create_block(None, None, "there").unwrap();
        ui.commit();
        send(&ui, &ours);
        assert!(apart(&ours, &known, &known), "at once");

        // And where the first of the two had already been looked at.
        send(&ours, &ui);
        let known = ours.version();
        // A single operation, so that where it ends matters.
        let gone = ours.roots()[0];
        ours.delete_block(gone).unwrap();
        ours.commit();
        let Turns::InTurn(looked) = ours.written_since(&known, &known, &mine, &BTreeSet::new())
        else {
            panic!("in turn");
        };
        let seen = ours.version();
        ui.create_block(None, None, "there again").unwrap();
        ui.commit();
        send(&ui, &ours);
        assert!(
            apart(&ours, &seen, &looked),
            "after the other was looked at"
        );
    }

    #[test]
    fn writing_in_what_is_watched_counts_as_apart() {
        let graph = Graph::new();
        let entity = graph.create_block(None, None, "a page").unwrap();
        let child = graph.create_block(Some(entity), None, "a line").unwrap();
        let other = graph.create_block(None, None, "another").unwrap();
        graph.commit();
        let known = graph.version();
        graph.set_text(child, "our line").unwrap();
        graph.commit();
        let apart = |watched: BlockId| {
            graph.written_since(
                &known,
                &known,
                &[graph.node_id()],
                &BTreeSet::from([watched]),
            ) == Turns::Apart
        };
        assert!(apart(child), "the block");
        assert!(apart(entity), "its entity");
        assert!(!apart(other), "another");
    }
}
