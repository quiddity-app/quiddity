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

use std::collections::{BTreeMap, HashSet};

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
}

/// [`CommitChanges`] as the UI reads it: IDs as strings, and each change
/// tagged with what happened to the block.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CommitChangesReport {
    /// The commit it was measured from, as [`CommitKey`] writes it.
    pub from: Option<String>,
    pub changes: Vec<ChangeReport>,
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
    let changes = blobs.changes_between(before, content_of(key)?).await?;
    Ok(CommitChanges { from, changes })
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

    /// What changed from `before` to `after`, block by block, in block ID
    /// order, read from the blobs alone, so that it works for a commit whose op
    /// log has been compacted away. `before` is the content of the commit's
    /// parent in its lane, or `None` for a lane's first commit, which then adds
    /// everything it holds.
    pub async fn changes_between(
        &self,
        before: Option<Digest>,
        after: Digest,
    ) -> Result<Vec<(BlockId, BlockChange)>, BlobError> {
        let texts = |content: Vec<EntityContent>| -> BTreeMap<BlockId, (BlockId, String)> {
            content
                .into_iter()
                .flat_map(|e| {
                    let entity = e.entity;
                    e.blocks.into_iter().map(move |b| (b.id, (entity, b.text)))
                })
                .collect()
        };
        let before = match before {
            Some(digest) => texts(self.read_content(digest).await?),
            None => BTreeMap::new(),
        };
        let after = texts(self.read_content(after).await?);
        let mut changes = Vec::new();
        for (id, (entity, text)) in &after {
            match before.get(id) {
                None => changes.push((
                    *id,
                    BlockChange::Added {
                        entity: *entity,
                        text: text.clone(),
                    },
                )),
                Some((_, was)) if was != text => changes.push((
                    *id,
                    BlockChange::Edited {
                        entity: *entity,
                        from: was.clone(),
                        to: text.clone(),
                    },
                )),
                Some(_) => {}
            }
        }
        for (id, (entity, text)) in &before {
            if !after.contains_key(id) {
                changes.push((
                    *id,
                    BlockChange::Removed {
                        entity: *entity,
                        text: text.clone(),
                    },
                ));
            }
        }
        changes.sort_by_key(|(id, _)| *id);
        Ok(changes)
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
    let manifest = blobs.get(hash_of(digest)).await?;
    let Ok(chunks) = Content::read_manifest(&manifest) else {
        return Ok(false);
    };
    for (_, chunk) in chunks {
        if !blobs.has(hash_of(chunk)).await? {
            return Ok(false);
        }
    }
    Ok(true)
}
