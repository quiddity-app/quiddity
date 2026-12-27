//! Keeping [History](../../docs/History.md)'s contents as blobs, so that a
//! commit's state can still be read once the op log that would rebuild it has
//! been dropped.
//!
//! A chunk's or manifest's digest is the BLAKE3 hash of its bytes, which is
//! what the blob store is addressed by, so each is kept under its own digest
//! and a commit's record needs only the manifest's. A commit shares every
//! chunk it didn't change with the one before, so writing one adds the
//! chunks that are new and a manifest.
//!
//! Nothing here decides *which* commits to write: that is for whatever
//! tidies history, since rebuilding a commit's state costs about a second on
//! a graph of tens of thousands of blocks and its manifest lists every entity.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use quiddity_core::{
    AvailabilityTier, BlockId, Chunk, ChunkBlock, Commit, CommitKey, Content, Digest, Error, Graph,
    Scanned, Version, parents,
};
use serde::Serialize;
use tracing::warn;

use crate::blobs::{BlobError, Blobs, Hash};

pub(crate) fn hash_of(digest: Digest) -> Hash {
    Hash::from_bytes(*digest.as_bytes())
}

/// What a commit's content says happened to one block, from the content before
/// it. A block that only moved is not a change here: content records a block's
/// depth, not its parent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockChange {
    Added {
        entity: BlockId,
        text: String,
    },
    Removed {
        entity: BlockId,
        text: String,
    },
    Edited {
        entity: BlockId,
        from: String,
        to: String,
    },
}

impl BlockChange {
    /// The entity the block was in: after the change, unless it was removed.
    fn entity(&self) -> BlockId {
        match self {
            Self::Added { entity, .. }
            | Self::Removed { entity, .. }
            | Self::Edited { entity, .. } => *entity,
        }
    }
}

/// What went wrong reading what a commit changed.
#[derive(Debug, thiserror::Error)]
pub enum CommitChangesError {
    #[error("the graph has no commit {0}: tidying may have folded it away")]
    NoSuchCommit(CommitKey),
    /// The content hasn't been written for it yet, or it hasn't reached this
    /// device.
    #[error("commit {0} has no content written on this device yet")]
    NoContent(CommitKey),
    #[error("{0:?} is not a commit")]
    NotACommit(String),
    #[error("this device keeps no binaries")]
    NoBlobs,
    /// The content is written, but not here, and no device connected now gave
    /// all of it. A phone fetches history only when it is opened, so there this
    /// is how being offline looks.
    #[error(
        "the content of commit {0} isn't on this device, and no connected device gave it: \
         try again when a computer that has it is connected"
    )]
    Elsewhere(CommitKey),
    #[error(transparent)]
    Blob(#[from] BlobError),
}

/// What a commit changed from the commit before it: [`commit_changes`].
#[derive(Debug, PartialEq, Eq)]
pub struct CommitChanges {
    /// The commit it was measured from, or `None` where the commit has no
    /// commit before it, so that it adds everything it holds.
    pub from: Option<CommitKey>,
    pub changes: Vec<(BlockId, BlockChange)>,
    /// What each entity in `changes` was called then: it may since have been
    /// deleted, and then nothing else says.
    pub names: BTreeMap<BlockId, String>,
}

/// [`CommitChanges`] as the UI reads it: IDs as strings, and each change
/// tagged with what happened to the block.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CommitChangesReport {
    /// The commit it was measured from, as [`CommitKey`] writes it.
    pub from: Option<String>,
    pub changes: Vec<ChangeReport>,
    /// What each entity was called then, by ID.
    pub names: BTreeMap<String, String>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ChangeReport {
    Added {
        block: String,
        entity: String,
        text: String,
    },
    Removed {
        block: String,
        entity: String,
        text: String,
    },
    Edited {
        block: String,
        entity: String,
        from: String,
        to: String,
    },
}

impl From<CommitChanges> for CommitChangesReport {
    fn from(read: CommitChanges) -> Self {
        Self {
            from: read.from.map(|k| k.to_string()),
            names: read
                .names
                .into_iter()
                .map(|(id, name)| (id.to_string(), name))
                .collect(),
            changes: read
                .changes
                .into_iter()
                .map(|(id, change)| {
                    let block = id.to_string();
                    match change {
                        BlockChange::Added { entity, text } => ChangeReport::Added {
                            block,
                            entity: entity.to_string(),
                            text,
                        },
                        BlockChange::Removed { entity, text } => ChangeReport::Removed {
                            block,
                            entity: entity.to_string(),
                            text,
                        },
                        BlockChange::Edited { entity, from, to } => ChangeReport::Edited {
                            block,
                            entity: entity.to_string(),
                            from,
                            to,
                        },
                    }
                })
                .collect(),
        }
    }
}

/// What the commit `key` changed, read from the blobs alone, so that it works
/// once the op log that made the commit is gone.
///
/// It is measured from the commit's parent in history (see [`parents`]); a
/// commit that merges two has the first by key. Tidying folds commits into the
/// one after, so the parent is the newest kept commit before this one, and what
/// was folded between them is counted as this commit's.
///
/// Only the chunks the two don't share are read, so only those need be here:
/// see `lacking`.
pub async fn commit_changes(
    graph: &Graph,
    blobs: &Blobs,
    key: CommitKey,
) -> Result<CommitChanges, CommitChangesError> {
    let compared = compared(graph, key)?;
    let from = compared.from;
    let (before, after) = unshared(blobs, &compared).await?;
    let (before, after) = (
        blobs.read_entities(before).await?,
        blobs.read_entities(after).await?,
    );
    let changes = compare(&before, &after);
    // The later name is the one to have, so the later content goes last.
    let mut names: BTreeMap<BlockId, String> = before
        .iter()
        .chain(&after)
        .filter_map(|e| Some((e.entity, name_of(&e.blocks.first()?.text))))
        .collect();
    let touched: BTreeSet<BlockId> = changes.iter().map(|(_, c)| c.entity()).collect();
    names.retain(|entity, _| touched.contains(entity));
    Ok(CommitChanges {
        from,
        changes,
        names,
    })
}

/// The contents that say what a commit changed, by their manifests' digests.
struct Compared {
    /// The commit it is measured from, if it has one before it.
    from: Option<CommitKey>,
    before: Option<Digest>,
    after: Digest,
}

/// Which contents to compare for what the commit `key` changed.
fn compared(graph: &Graph, key: CommitKey) -> Result<Compared, CommitChangesError> {
    let commits = graph.commits();
    let commit = commits
        .iter()
        .find(|c| c.key == key)
        .ok_or(CommitChangesError::NoSuchCommit(key))?;
    let from = parents(&commits, commit).first().copied();
    let content_of = |wanted: CommitKey| {
        commits
            .iter()
            .find(|c| c.key == wanted)
            .and_then(|c| c.content)
            .ok_or(CommitChangesError::NoContent(wanted))
    };
    Ok(Compared {
        from,
        before: from.map(content_of).transpose()?,
        after: content_of(key)?,
    })
}

/// Entities and the digests of their chunks, as a manifest lists them.
type Entries = Vec<(BlockId, Digest)>;

/// What the manifests of the two contents list that the other doesn't, before
/// and after. An entity whose chunk is the same in both has not changed.
async fn unshared(blobs: &Blobs, compared: &Compared) -> Result<(Entries, Entries), BlobError> {
    let after = blobs.read_entries(compared.after).await?;
    let before = match compared.before {
        Some(digest) => blobs.read_entries(digest).await?,
        None => Vec::new(),
    };
    let except = |of: &Entries, other: &Entries| -> Entries {
        let other: BTreeMap<BlockId, Digest> = other.iter().copied().collect();
        of.iter()
            .filter(|(entity, chunk)| other.get(entity) != Some(chunk))
            .copied()
            .collect()
    };
    Ok((except(&before, &after), except(&after, &before)))
}

/// The blobs [`commit_changes`] needs for `key` that aren't here: the manifests
/// or, once those are, the chunks they don't share. So a device that keeps no
/// history fetches what changed, not the whole graph as it was, twice.
pub(crate) async fn lacking(
    graph: &Graph,
    blobs: &Blobs,
    key: CommitKey,
) -> Result<Vec<Hash>, CommitChangesError> {
    let compared = compared(graph, key)?;
    let manifests = absent(blobs, compared.before.into_iter().chain([compared.after])).await?;
    if !manifests.is_empty() {
        return Ok(manifests);
    }
    let (before, after) = unshared(blobs, &compared).await?;
    let chunks = before.into_iter().chain(after).map(|(_, chunk)| chunk);
    Ok(absent(blobs, chunks).await?)
}

/// Which of `digests` `blobs` doesn't have.
async fn absent(
    blobs: &Blobs,
    digests: impl Iterator<Item = Digest>,
) -> Result<Vec<Hash>, BlobError> {
    let mut absent = Vec::new();
    for hash in digests.map(hash_of) {
        if !blobs.has(hash).await? {
            absent.push(hash);
        }
    }
    Ok(absent)
}

/// What an entity whose own block has this text is called.
fn name_of(text: &str) -> String {
    text.lines().next().unwrap_or("").trim().to_owned()
}

/// What changed from one content to another, an entity at a time, in the order
/// of their IDs and then of the blocks'.
fn compare(before: &[EntityContent], after: &[EntityContent]) -> Vec<(BlockId, BlockChange)> {
    fn texts(content: &[EntityContent]) -> BTreeMap<BlockId, (BlockId, &str)> {
        content
            .iter()
            .flat_map(|e| e.blocks.iter().map(|b| (b.id, (e.entity, b.text.as_str()))))
            .collect()
    }
    let (before, after) = (texts(before), texts(after));
    let mut changes = Vec::new();
    for (id, &(entity, text)) in &after {
        match before.get(id) {
            None => changes.push((
                *id,
                BlockChange::Added {
                    entity,
                    text: text.to_owned(),
                },
            )),
            Some(&(_, was)) if was != text => changes.push((
                *id,
                BlockChange::Edited {
                    entity,
                    from: was.to_owned(),
                    to: text.to_owned(),
                },
            )),
            Some(_) => {}
        }
    }
    for (id, &(entity, text)) in &before {
        if !after.contains_key(id) {
            changes.push((
                *id,
                BlockChange::Removed {
                    entity,
                    text: text.to_owned(),
                },
            ));
        }
    }
    changes.sort_by_key(|(id, change)| (change.entity(), *id));
    changes
}

/// One entity's blocks, as a commit's content holds them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityContent {
    pub entity: BlockId,
    pub blocks: Vec<ChunkBlock>,
}

impl Blobs {
    /// Keeps `content`'s chunks and then its manifest, and returns the
    /// manifest's digest. A chunk already here is not written again. The
    /// manifest goes last when writing; recovery can fetch it before its chunks,
    /// and a chunk can be collected or lost, so [`write_contents`] checks.
    pub async fn put_content(&self, content: &Content) -> Result<Digest, BlobError> {
        for chunk in content.chunks() {
            if !self.has(hash_of(chunk.hash())).await? {
                self.put(chunk.bytes().to_vec()).await?;
            }
        }
        self.put(content.manifest()).await?;
        Ok(content.hash())
    }

    /// The content whose manifest has this digest, or [`BlobError::Missing`]
    /// for whichever of its parts isn't here.
    pub async fn read_content(&self, digest: Digest) -> Result<Vec<EntityContent>, BlobError> {
        self.read_entities(self.read_entries(digest).await?).await
    }

    /// What the manifest with this digest lists.
    async fn read_entries(&self, digest: Digest) -> Result<Entries, BlobError> {
        let manifest = self.get(hash_of(digest)).await?;
        Ok(Content::read_manifest(&manifest)?)
    }

    async fn read_entities(&self, entries: Entries) -> Result<Vec<EntityContent>, BlobError> {
        let mut entities = Vec::new();
        for (entity, chunk) in entries {
            let bytes = self.get(hash_of(chunk)).await?;
            entities.push(EntityContent {
                entity,
                blocks: Chunk::read(&bytes)?,
            });
        }
        Ok(entities)
    }

    /// The blocks of the content with this digest, as a scan of the graph
    /// that made it read them: the base for [`Graph::rebase`], which needs no
    /// op log, only what a device that wrote the commit's content left here.
    ///
    /// The blobs may have come from another device, and `Graph::rebase` looks
    /// blocks up by ID, so content that would make two blocks one is refused:
    /// an entity whose chunk doesn't begin with that entity, and an ID that
    /// appears twice, within a chunk or across chunks.
    pub async fn read_base(&self, digest: Digest) -> Result<Vec<Scanned>, BlobError> {
        let mut base = Vec::new();
        let mut seen = HashSet::new();
        for entity in self.read_content(digest).await? {
            let blocks = Chunk::scan(entity.blocks)?;
            if blocks.first().map(|root| root.id) != Some(entity.entity) {
                return Err(Error::BadContent.into());
            }
            for block in &blocks {
                if !seen.insert(block.id) {
                    return Err(Error::BadContent.into());
                }
            }
            base.extend(blocks);
        }
        Ok(base)
    }
}

/// Whether a device of this tier downloads all of history's contents, and so
/// can be relied on for those it says it holds, rather than only what is
/// opened. Every tier is named, so that adding one means deciding.
pub(crate) fn keeps_all_history(tier: AvailabilityTier) -> bool {
    match tier {
        // An MCP server lasts only as long as an assistant's session: too short
        // to be relied on, or to spend downloading what nobody has opened.
        AvailabilityTier::Phone | AvailabilityTier::McpServer => false,
        AvailabilityTier::Battery | AvailabilityTier::Mains | AvailabilityTier::Always => true,
    }
}

/// What `device` can leave the keeping of history's contents to: the version
/// up to which each desktop or server in the graph's device list says it holds
/// them, as far as it has stored, if `device` is
/// a phone, or an MCP server that lasts as long as its session. Those download
/// all of history, or keep the op log until they have, and these don't have to.
/// For any other device it is empty, and so it is where there are only these: with nobody to leave it to, each keeps its own.
/// A device that hasn't said what it is may be a phone, so isn't counted.
pub(crate) fn keepers(graph: &Graph, device: &str) -> Vec<Version> {
    let devices = graph.devices();
    let tier = devices.iter().find(|d| d.id == device).and_then(|d| d.tier);
    if tier.is_none_or(keeps_all_history) {
        return Vec::new();
    }
    devices
        .into_iter()
        .filter(|d| d.tier.is_some_and(keeps_all_history))
        .filter_map(|d| Some(d.held?.meet(&d.stored)))
        .collect()
}

/// Whether `commit`'s content is safe without this device: some device has
/// written it, and one of the `keepers` holds it.
pub(crate) fn kept_elsewhere(commit: &Commit, keepers: &[Version]) -> bool {
    commit.content.is_some() && keepers.iter().any(|v| v.includes(&commit.version))
}

/// What a device that keeps all of history should change in what the graph says
/// it holds.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Claim {
    /// It is right as it is.
    Stands,
    /// It holds everything up to this version.
    Now(Version),
    /// It lacks something it said it held.
    Withdrawn,
}

/// Whether what `device` says it holds is still right, given `here`: whether
/// the content with this hash is whole on this device. A commit is held if its
/// content is, or if the op log reaches back to it, since a save keeps those
/// changes until the content is here.
///
/// A device that has only just joined, or that was an MCP server until now, may
/// have neither for old commits until it has fetched them. Commits with no
/// content yet don't matter, since nobody drops one that hasn't.
pub(crate) fn claim(graph: &Graph, device: &str, here: impl Fn(Digest) -> bool) -> Claim {
    // Before the commits are read, so that it never covers one that wasn't.
    let now = graph.version();
    let said = graph
        .devices()
        .into_iter()
        .find(|d| d.id == device)
        .and_then(|d| d.held);
    let covered = |c: &Commit| said.as_ref().is_some_and(|v| v.includes(&c.version));
    let mut commits = graph.commits();
    commits.retain(|c| c.content.is_some());
    let (held, lacking): (Vec<_>, Vec<_>) = commits
        .iter()
        .partition(|c| graph.can_update(&c.version) || c.content.is_some_and(&here));
    if lacking.iter().any(|c| covered(c)) {
        Claim::Withdrawn
    } else if lacking.is_empty() && !held.iter().all(|c| covered(c)) {
        Claim::Now(now)
    } else {
        Claim::Stands
    }
}

/// What [`write_contents`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Written {
    /// Commits whose content was written here.
    pub written: usize,
    /// Commits whose content was here already.
    pub kept: usize,
    /// Commits this replica can no longer rebuild: it lacks changes they hold,
    /// or its history has been compacted past them. Their content has to come
    /// from a device that wrote it.
    pub unavailable: usize,
    /// Commits whose record names other content than this replica rebuilt.
    /// Their blobs are written but the record is left as it is: one of the
    /// two is wrong, and nothing here can say which.
    pub disagreed: usize,
}

/// Writes the content of each of `commits` that isn't kept, and records its
/// hash in the commit's record if it hasn't one. Every device that holds a
/// commit's changes makes the same content, so a commit another device has
/// recorded the hash of is written here too, without anything being sent.
///
/// Rebuilding is slow and runs on the calling task, so call this from a task of
/// its own, never from one that serves the network.
pub async fn write_contents(
    graph: &Graph,
    blobs: &Blobs,
    commits: &[Commit],
) -> Result<Written, BlobError> {
    let mut done = Written::default();
    for commit in commits {
        let mut nonsense = None;
        if let Some(digest) = commit.content {
            match held(blobs, digest).await? {
                Held::Whole => {
                    done.kept += 1;
                    continue;
                }
                Held::Lacking(_) => {}
                Held::Nonsense => nonsense = Some(digest),
            }
        }
        let content = match graph.content_at(&commit.version) {
            Ok(content) => content,
            Err(Error::BeforeHistory | Error::NotApplied) => {
                done.unavailable += 1;
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        let digest = blobs.put_content(&content).await?;
        if let Some(wrong) = nonsense {
            warn!(commit = %commit.key, "what was recorded as this commit's content isn't one: recording it again");
            if graph.correct_content(commit.key, wrong, digest)? {
                done.written += 1;
                continue;
            }
        }
        if commit.content.is_some_and(|recorded| recorded != digest) {
            done.disagreed += 1;
            continue;
        }
        // Another task may have recorded it since `commits` was read, and
        // recorded something else.
        if commit.content.is_none()
            && !graph.record_content(commit.key, digest)?
            && graph
                .commits()
                .iter()
                .any(|now| now.key == commit.key && now.content.is_some_and(|r| r != digest))
        {
            done.disagreed += 1;
            continue;
        }
        done.written += 1;
    }
    Ok(done)
}

/// Whether `bytes` are a chunk that holds `entity`: an outline that begins with
/// it.
pub(crate) fn is_chunk_of(entity: BlockId, bytes: &[u8]) -> bool {
    Chunk::read(bytes)
        .and_then(Chunk::scan)
        .is_ok_and(|blocks| blocks.first().is_some_and(|root| root.id == entity))
}

/// Whether a commit's content is on this device.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Held {
    /// All of it is, and it can be read.
    Whole,
    /// These parts of it aren't, as far as can be told: a manifest has to be
    /// here before its chunks can be missed.
    Lacking(Vec<Hash>),
    /// What was recorded as the commit's content isn't one, so there is nothing
    /// to fetch.
    Nonsense,
}

/// Whether `blobs` has the content whose manifest is under `digest`: not only
/// that there is something under each hash, but that it can be read, since the
/// changes that would rebuild the commit are dropped on the strength of it.
///
/// A blob that is damaged is deleted, so that it is missed, and fetched or
/// written again like any other.
pub(crate) async fn held(blobs: &Blobs, digest: Digest) -> Result<Held, BlobError> {
    let hash = hash_of(digest);
    if blobs.whole_manifests().contains(&hash) {
        return Ok(Held::Whole);
    }
    let Some(manifest) = part(blobs, hash).await? else {
        return Ok(Held::Lacking(vec![hash]));
    };
    let Ok(entries) = Content::read_manifest(&manifest) else {
        return Ok(Held::Nonsense);
    };
    let mut lacking = Vec::new();
    for (entity, chunk) in entries {
        let chunk = hash_of(chunk);
        if blobs.sound_chunks().contains(&(entity, chunk)) {
            continue;
        }
        match part(blobs, chunk).await? {
            None => lacking.push(chunk),
            Some(bytes) if is_chunk_of(entity, &bytes) => {
                blobs.sound_chunks().insert((entity, chunk));
            }
            Some(_) => return Ok(Held::Nonsense),
        }
    }
    if lacking.is_empty() {
        blobs.whole_manifests().insert(hash);
        Ok(Held::Whole)
    } else {
        Ok(Held::Lacking(lacking))
    }
}

/// The bytes of a part of a content, or nothing if they aren't here or are too
/// damaged to be read.
async fn part(blobs: &Blobs, hash: Hash) -> Result<Option<bytes::Bytes>, BlobError> {
    match blobs.get(hash).await {
        Ok(bytes) => Ok(Some(bytes)),
        Err(BlobError::Missing(_)) => Ok(None),
        Err(e) => {
            warn!(%hash, "part of history can't be read, so it is being checked: {e}");
            if blobs.mend(hash).await? {
                blobs.get(hash).await.map(Some)
            } else {
                Ok(None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use jiff::Timestamp;
    use quiddity_core::Session;

    use super::*;

    /// A graph of one commit, listing `me`, and the content of the commit.
    fn one_commit() -> (Graph, Commit, Digest) {
        let graph = Graph::new();
        graph.create_block(None, None, "one").unwrap();
        graph.commit();
        let commit = graph
            .cut_commits(graph.node_id(), Session::Begins, Timestamp::now())
            .unwrap()
            .remove(0);
        graph.record_commit(&commit).unwrap();
        graph.record_stored("me", Timestamp::now()).unwrap();
        let content = graph.content_at(&commit.version).unwrap().hash();
        (graph, commit, content)
    }

    /// The same graph with no history from before now, as a device gets it that
    /// joins one that has been compacted.
    fn compacted(graph: &Graph) -> Graph {
        Graph::from_snapshot(&graph.shallow_snapshot(&graph.version()).unwrap()).unwrap()
    }

    /// The changes that made a commit are as good as its content, since they
    /// are kept until the content is here. It is said once.
    #[test]
    fn a_device_holds_what_it_can_rebuild() {
        let (graph, commit, content) = one_commit();
        assert_eq!(claim(&graph, "me", |_| false), Claim::Stands, "no content");

        graph.record_content(commit.key, content).unwrap();
        let now = graph.version();
        assert_eq!(claim(&graph, "me", |_| false), Claim::Now(now.clone()));
        graph.record_held("me", Some(&now)).unwrap();
        assert_eq!(claim(&graph, "me", |_| false), Claim::Stands);
    }

    /// A device that joined after compaction holds nothing until it has fetched
    /// it, and takes back a claim that turns out to be wrong.
    #[test]
    fn a_device_that_joined_late_holds_only_what_it_has_fetched() {
        let (graph, commit, content) = one_commit();
        let unwritten = compacted(&graph);
        assert_eq!(claim(&unwritten, "me", |_| false), Claim::Stands);

        graph.record_content(commit.key, content).unwrap();
        let late = compacted(&graph);
        let fetched = |hash| hash == content;
        assert_eq!(claim(&late, "me", |_| false), Claim::Stands);
        let now = late.version();
        assert_eq!(claim(&late, "me", fetched), Claim::Now(now.clone()));

        late.record_held("me", Some(&now)).unwrap();
        assert_eq!(claim(&late, "me", fetched), Claim::Stands);
        assert_eq!(claim(&late, "me", |_| false), Claim::Withdrawn);
    }

    #[test]
    fn a_block_that_is_as_it_was_is_no_change() {
        let graph = Graph::new();
        let entity = graph.create_block(None, None, "one").unwrap();
        let content = [EntityContent {
            entity,
            blocks: vec![ChunkBlock {
                id: entity,
                depth: 0,
                text: "one".to_owned(),
            }],
        }];
        assert!(compare(&content, &content).is_empty());
    }
}
