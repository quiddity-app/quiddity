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

use quiddity_core::{BlockId, Chunk, ChunkBlock, Commit, Content, Digest, Error, Graph};

use crate::blobs::{BlobError, Blobs, Hash};

pub(crate) fn hash_of(digest: Digest) -> Hash {
    Hash::from_bytes(*digest.as_bytes())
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
    /// manifest goes last, so one that is here has all its chunks.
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
        graph.record_content(commit.key, digest)?;
        done.written += 1;
    }
    Ok(done)
}
