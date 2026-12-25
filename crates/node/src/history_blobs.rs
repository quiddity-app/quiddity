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
    BlockId, Chunk, ChunkBlock, Commit, CommitKey, Content, Digest, Error, Graph, Scanned, parents,
};
use serde::Serialize;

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
pub async fn commit_changes(
    graph: &Graph,
    blobs: &Blobs,
    key: CommitKey,
) -> Result<CommitChanges, CommitChangesError> {
    let commits = graph.commits();
    let commit = commits
        .iter()
        .find(|c| c.key == key)
        .ok_or(CommitChangesError::NoSuchCommit(key))?;
    let parents = parents(&commits, commit);
    let from = parents.first().copied();
    let content_of = |wanted: CommitKey| {
        commits
            .iter()
            .find(|c| c.key == wanted)
            .and_then(|c| c.content)
            .ok_or(CommitChangesError::NoContent(wanted))
    };
    let before = from.map(content_of).transpose()?;
    let after = blobs.read_content(content_of(key)?).await?;
    let before = match before {
        Some(digest) => blobs.read_content(digest).await?,
        None => Vec::new(),
    };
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
        let manifest = self.get(hash_of(digest)).await?;
        let mut entities = Vec::new();
        for (entity, chunk) in Content::read_manifest(&manifest)? {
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
        if let Some(digest) = commit.content
            && blobs.has(hash_of(digest)).await?
            && holds_all(blobs, digest).await?
        {
            done.kept += 1;
            continue;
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

/// Whether `blobs` has the manifest under `digest` and every chunk it lists. A
/// manifest that can't be read counts as not held, so that the commit is
/// written again rather than one bad blob stopping the rest of the batch.
async fn holds_all(blobs: &Blobs, digest: Digest) -> Result<bool, BlobError> {
    let hash = hash_of(digest);
    if blobs.whole_manifests().contains(&hash) {
        return Ok(true);
    }
    let manifest = blobs.get(hash).await?;
    let Ok(chunks) = Content::read_manifest(&manifest) else {
        return Ok(false);
    };
    for (_, chunk) in chunks {
        if !blobs.has(hash_of(chunk)).await? {
            return Ok(false);
        }
    }
    blobs.whole_manifests().insert(hash);
    Ok(true)
}
