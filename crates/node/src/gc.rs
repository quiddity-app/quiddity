//! Collecting the files nothing refers to any more.
//!
//! A file may be deleted only when it is unreferenced now; has been seen
//! unreferenced for the whole grace period; and was first seen unreferenced at
//! a version of the graph that every device compaction waits for has since
//! stored, measured as this device's save would (see
//! `Graph::compaction_point_by`). The last
//! is what keeps a file whose last reference was removed on one device from
//! going while another, that has not heard of the removal, is making a new
//! reference to it: either that device has stored what we saw, and so knew,
//! or it is not yet counted as having, and the file waits.
//!
//! What the graph's history keeps is referenced too: the blobs holding the
//! contents of the commits still in it, or in the previous generation the store
//! falls back to (see `kept_by_history`).
//!
//! When the rule cannot be applied, nothing is deleted: no compaction point
//! (this replica lacks something another device has stored), a ledger that
//! cannot be read (the clocks start again), and a graph that has never joined
//! one.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::Path;

use rusqlite::params;

use jiff::{SignedDuration, Timestamp};
use quiddity_core::{Content, Graph, Index, Version};

use crate::blobs::{BlobError, Blobs, Hash};
use crate::history_blobs::hash_of;
use crate::store::{ACTIVE, Store, evict_beyond};

/// How long a file must have gone unreferenced before it may be deleted: as
/// long as a device may be silent before it stops holding back compaction.
pub const GRACE: SignedDuration = ACTIVE;

#[derive(Debug, thiserror::Error)]
pub enum CollectError {
    #[error(transparent)]
    Blob(#[from] BlobError),
    #[error(transparent)]
    Graph(#[from] quiddity_core::Error),
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Store(#[from] crate::StoreError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    at: Timestamp,
    version: Version,
}

/// When each file that nothing refers to was first seen so, and at which
/// version of the graph. Kept between runs.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Ledger {
    seen: BTreeMap<Hash, Seen>,
}

impl Ledger {
    /// Notes which files are unreferenced as of `now`, at `version`. A file
    /// already waiting keeps its first sighting; one that is referenced again
    /// is forgotten, so its clock starts again if it is ever dropped.
    pub fn observe(&mut self, unreferenced: &BTreeSet<Hash>, now: Timestamp, version: &Version) {
        self.seen.retain(|hash, _| unreferenced.contains(hash));
        for hash in unreferenced {
            self.seen.entry(*hash).or_insert_with(|| Seen {
                at: now,
                version: version.clone(),
            });
        }
    }

    /// The files that may go: first seen unreferenced at least `grace` ago, at
    /// a version `stored_by_all` includes.
    #[must_use]
    pub fn due(
        &self,
        now: Timestamp,
        grace: SignedDuration,
        stored_by_all: &Version,
    ) -> BTreeSet<Hash> {
        self.seen
            .iter()
            .filter(|(_, s)| {
                now.duration_since(s.at) >= grace && stored_by_all.includes(&s.version)
            })
            .map(|(hash, _)| *hash)
            .collect()
    }

    /// Lets go of files that have been dealt with.
    pub fn forget(&mut self, hashes: &BTreeSet<Hash>) {
        self.seen.retain(|hash, _| !hashes.contains(hash));
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.seen.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.seen.is_empty()
    }

    /// The ledger in the graph's file. A row that can't be read is left out,
    /// which only starts that file's clock again: waiting longer is the safe
    /// mistake.
    pub fn load(graph_dir: &Path) -> Result<Self, CollectError> {
        let store = Store::file_only(graph_dir);
        let db = store.connection()?;
        let rows: Vec<(Vec<u8>, i64, Vec<u8>)> = db
            .prepare("SELECT hash, seen, version FROM unreferenced")
            .and_then(|mut rows| {
                rows.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .collect()
            })
            .map_err(crate::StoreError::from)?;
        let seen = rows
            .into_iter()
            .filter_map(|(hash, at, version)| {
                let hash = Hash::from_bytes(<[u8; 32]>::try_from(hash).ok()?);
                let at = Timestamp::from_second(at).ok()?;
                let version = Version::decode(&version).ok()?;
                Some((hash, Seen { at, version }))
            })
            .collect();
        Ok(Self { seen })
    }

    /// Saves in one transaction, as the graph's snapshot is, replacing what
    /// was kept.
    pub fn save(&self, graph_dir: &Path) -> Result<(), CollectError> {
        let mut db = Store::file_only(graph_dir).connection()?;
        let saved = (|| {
            let tx = db.transaction()?;
            tx.execute("DELETE FROM unreferenced", [])?;
            for (hash, seen) in &self.seen {
                tx.execute(
                    "INSERT INTO unreferenced (hash, seen, version) VALUES (?1, ?2, ?3)",
                    params![
                        hash.as_bytes().as_slice(),
                        seen.at.as_second(),
                        seen.version.encode()
                    ],
                )?;
            }
            tx.commit()
        })();
        Ok(saved.map_err(crate::StoreError::from)?)
    }
}

/// What a collection found.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Collected {
    /// Stored files the graph refers to.
    pub in_use: usize,
    /// Stored files it doesn't, that are not yet due.
    pub waiting: usize,
    /// The files deleted, or with `dry_run`, that would be.
    pub removed: BTreeSet<Hash>,
}

/// The hashes the graph refers to. A `##blob` line that can't be read as a
/// whole still counts for the hash it begins with: a damaged line is a reason
/// to look, not to delete. What is in the trash counts, since putting it back
/// is no use without its files.
fn referenced(graph: &Graph) -> Result<BTreeSet<Hash>, quiddity_core::Error> {
    let mut hashes = BTreeSet::new();
    let index = Index::build(graph)?;
    let trashed = graph.trashed_blob_lines()?;
    for parameter in index.blob_lines().chain(trashed.iter().map(String::as_str)) {
        let first = parameter.split(',').next().unwrap_or("");
        // `Hash` reads lower-case hex only, and a 64-character name only as
        // hex, so a line written in capitals is lowered first, and a name of
        // another length, which it would try as base32, is not tried.
        let first = first.trim().to_ascii_lowercase();
        if first.len() == 64
            && let Ok(hash) = first.parse::<Hash>()
        {
            hashes.insert(hash);
        }
    }
    Ok(hashes)
}

/// The blobs history's contents are in: the manifest of each commit that has
/// one, and the chunks it lists. Nothing in the graph's text names them, so
/// they would be collected otherwise.
///
/// `graphs` are every graph the store might come back as: the one in hand and
/// the previous generation, which `Store::load` falls back to when the current
/// snapshot can't be decoded, and which may still list a commit the current one
/// has folded away. Each distinct manifest is read once, however many commits
/// name it.
///
/// A manifest that isn't here lists nothing that can be protected, and one that
/// can't be read protects only itself: like a damaged `##blob` line, that is a
/// reason to look, not to delete. A commit folded away from every graph is no
/// longer in history, and its blobs go once nothing else shares them.
async fn kept_by_history(graphs: &[&Graph], blobs: &Blobs) -> Result<BTreeSet<Hash>, CollectError> {
    let digests: BTreeSet<_> = graphs
        .iter()
        .flat_map(|graph| graph.commits())
        .filter_map(|c| c.content)
        .collect();
    let mut kept = BTreeSet::new();
    for digest in digests {
        let manifest = hash_of(digest);
        kept.insert(manifest);
        if blobs.has(manifest).await?
            && let Ok(bytes) = blobs.get(manifest).await
            && let Ok(entities) = Content::read_manifest(&bytes)
        {
            kept.extend(entities.into_iter().map(|(_, chunk)| hash_of(chunk)));
        }
    }
    Ok(kept)
}

/// Deletes the stored files nothing refers to any more, by the rule in the
/// module's description, and keeps the ledger. With `dry_run` it only says what
/// it would do, and keeps nothing.
///
/// The graph's file is opened here and the graph is saved by the caller, so a
/// serving node must be stopped first: what it saved since the graph was loaded
/// would be written over. Nothing enforces that.
pub async fn collect(
    graph_dir: &Path,
    graph: &Graph,
    device: &str,
    now: Timestamp,
    grace: SignedDuration,
    dry_run: bool,
) -> Result<Collected, CollectError> {
    let blobs = Blobs::open(graph_dir)?;
    let stored = blobs.stored().await?;
    let mut referenced = referenced(graph)?;
    let previous = Store::file_only(graph_dir).previous().await?;
    let graphs: Vec<&Graph> = std::iter::once(graph).chain(previous.as_ref()).collect();
    referenced.extend(kept_by_history(&graphs, &blobs).await?);
    let unreferenced: BTreeSet<Hash> = stored.difference(&referenced).copied().collect();

    let mut ledger = Ledger::load(graph_dir)?;
    ledger.observe(&unreferenced, now, &graph.version());
    let due = match graph.compaction_point_by(evict_beyond(graph), device) {
        Some(point) => ledger.due(now, grace, &point),
        None => BTreeSet::new(),
    };
    // Whatever else is true, nothing referenced, and nothing not stored, goes.
    let due: BTreeSet<Hash> = due.intersection(&unreferenced).copied().collect();

    let report = Collected {
        in_use: stored.len() - unreferenced.len(),
        waiting: unreferenced.len() - due.len(),
        removed: due.clone(),
    };
    if dry_run {
        blobs.shutdown().await?;
        return Ok(report);
    }
    // The sightings first, so they are kept even if deleting fails.
    ledger.save(graph_dir)?;
    blobs.delete(&due).await?;
    blobs.shutdown().await?;
    ledger.forget(&due);
    ledger.save(graph_dir)?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A device that was away for a few weeks may yet bring a reference back.
    #[test]
    fn a_file_is_kept_a_month_after_it_is_last_referred_to() {
        let seen = Timestamp::UNIX_EPOCH;
        let hash = Hash::new(b"file");
        let version = Version::default();
        let mut ledger = Ledger::default();
        ledger.observe(&BTreeSet::from([hash]), seen, &version);
        let due = |days: i64| {
            let now = seen + SignedDuration::from_hours(24 * days);
            ledger.due(now, GRACE, &version)
        };
        assert!(due(29).is_empty());
        assert_eq!(due(30), BTreeSet::from([hash]));
    }
}
