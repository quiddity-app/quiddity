//! The bytes of a graph's binaries, kept by their BLAKE3 hash.
//!
//! The graph names a binary by hash and describes it in text; the bytes live
//! here, in the graph's own file, in iroh-blobs' storage protocol served from
//! `SQLite` ([`crate::blob_store`]), so that devices can exchange them on
//! iroh-blobs' own protocol. Every device keeps every blob for now.

use parking_lot::{Mutex, MutexGuard};
use std::borrow::Borrow;
use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::sync::Arc;

use iroh::EndpointId;
use iroh::endpoint::Connection;
use iroh_blobs::BlobsProtocol;
use iroh_blobs::HashAndFormat;
use iroh_blobs::provider::events::{
    AbortReason, ConnectMode, EventMask, EventSender, ProviderMessage,
};
use quiddity_core::{Asset, BlockId, Graph, Index};
use quiddity_offload::offload;

use crate::blob_store::{self, SqliteBlobs};
use crate::store::Store;

pub use iroh_blobs::Hash;

/// The name of the protocol blobs travel on, negotiated when connecting.
pub use iroh_blobs::ALPN;

#[derive(Debug, thiserror::Error)]
pub enum BlobError {
    #[error("blob store: {0}")]
    Store(String),
    #[error("no blob with hash {0}")]
    Missing(Hash),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Graph(#[from] quiddity_core::Error),
}

/// The binaries `graph` names, found on Rayon since it takes an index.
pub async fn assets_of<G>(graph: &G) -> quiddity_core::Result<Vec<Asset>>
where
    G: Borrow<Graph> + Clone + Send + 'static,
{
    let graph = graph.clone();
    offload(move || {
        let index = Index::build(graph.borrow())?;
        Ok(index.assets().map(|(_, asset)| asset.clone()).collect())
    })
    .await
}

/// What [`Blobs::export_assets`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Exported {
    /// Files written to `assets/`.
    pub written: usize,
    /// Assets the graph names whose bytes are not on this device yet, so
    /// they are not in the export.
    pub missing: usize,
}

/// What [`Blobs::import_assets`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Imported {
    /// Files kept.
    pub stored: usize,
    /// The names of the files in `assets/` that are not named for the hash of
    /// what is in them, and so are not Quiddity's: left alone.
    pub skipped: Vec<String>,
}

impl BlobError {
    pub(crate) fn store(e: impl std::fmt::Display) -> Self {
        Self::Store(e.to_string())
    }
}

/// The blobs of one graph. Cheap to clone: clones share the store.
#[derive(Debug, Clone)]
pub struct Blobs {
    store: SqliteBlobs,
    /// The manifests of [History](../../docs/History.md) found to be here with
    /// every chunk they list, and to be a content that can be read. A manifest
    /// never changes and only [`Blobs::delete`] takes a blob away, so one that
    /// was whole still is.
    whole: Arc<Mutex<HashSet<Hash>>>,
    /// The chunks found to be here and to hold the entity they are listed for,
    /// so that one that many commits share is read once.
    sound: Arc<Mutex<HashSet<(BlockId, Hash)>>>,
}

impl Blobs {
    /// Opens the blob store in a graph's file, creating the file if need be.
    /// The graph is named as [`Store::new`] takes it: a directory, or the file.
    /// It starts a task, so it panics outside a Tokio runtime.
    pub fn open(graph_dir: &Path) -> Result<Self, BlobError> {
        let graph = Store::file_only(graph_dir);
        let store = blob_store::open(&graph).map_err(BlobError::store)?;
        Ok(Self {
            store,
            whole: Arc::default(),
            sound: Arc::default(),
        })
    }

    /// Keeps `bytes` and returns their hash. Putting the same bytes again
    /// changes nothing.
    pub async fn put(&self, bytes: impl Into<bytes::Bytes>) -> Result<Hash, BlobError> {
        let tag = self
            .store
            .blobs()
            .add_bytes(bytes)
            .await
            .map_err(BlobError::store)?;
        Ok(tag.hash)
    }

    /// The bytes with this hash. They are checked against it as they are read.
    pub async fn get(&self, hash: Hash) -> Result<bytes::Bytes, BlobError> {
        if !self.has(hash).await? {
            return Err(BlobError::Missing(hash));
        }
        self.store
            .blobs()
            .get_bytes(hash)
            .await
            .map_err(BlobError::store)
    }

    /// Puts right a blob that couldn't be read, or deletes it if it is past that,
    /// so that it is missed and got again. Returns whether it is here.
    pub(crate) async fn mend(&self, hash: Hash) -> Result<bool, BlobError> {
        self.store.mend(hash).await.map_err(BlobError::store)
    }

    /// Whether the whole blob is here, not just part of it.
    pub async fn has(&self, hash: Hash) -> Result<bool, BlobError> {
        self.store.blobs().has(hash).await.map_err(BlobError::store)
    }

    /// The protocol handler that gives blobs to devices that ask, if
    /// `permit` lets them: it is asked for each connection's device before
    /// anything is read. Nothing can be written through it.
    pub fn provider(
        &self,
        permit: impl Fn(&EndpointId) -> bool + Send + Sync + 'static,
    ) -> BlobsProtocol {
        let mask = EventMask {
            connected: ConnectMode::Intercept,
            ..EventMask::DEFAULT
        };
        let (events, mut requests) = EventSender::channel(32, mask);
        tokio::spawn(async move {
            while let Some(message) = requests.recv().await {
                if let ProviderMessage::ClientConnected(connected) = message {
                    let allowed = connected.inner.endpoint_id.as_ref().is_some_and(&permit);
                    let answer = if allowed {
                        Ok(())
                    } else {
                        Err(AbortReason::Permission)
                    };
                    connected.tx.send(answer).await.ok();
                }
            }
        });
        BlobsProtocol::new(&self.store, Some(events))
    }

    /// Fetches a blob from the device at the other end of `connection`,
    /// keeping only what matches `hash`: the bytes are verified as they
    /// arrive, so a device can't give another's blob in its place.
    pub async fn fetch(&self, connection: Connection, hash: Hash) -> Result<(), BlobError> {
        self.store
            .remote()
            .fetch(connection, HashAndFormat::raw(hash))
            .await
            .map_err(BlobError::store)?;
        Ok(())
    }

    /// Writes the bytes of the graph's assets to `<dir>/assets/<hash>.<ext>`
    /// (see `Asset::file_name`), once for each hash, so a text export can
    /// refer to them by path and be read by anything. An asset whose bytes
    /// are not here yet is counted, not written. Whole files are read into
    /// memory, one at a time.
    pub async fn export_assets<G>(&self, graph: &G, dir: &Path) -> Result<Exported, BlobError>
    where
        G: Borrow<Graph> + Clone + Send + 'static,
    {
        let named = assets_of(graph).await?;
        let assets = dir.join("assets");
        let mut seen = HashSet::new();
        let mut done = Exported::default();
        for asset in named {
            let Ok(hash) = asset.hash.parse::<Hash>() else {
                continue;
            };
            if !seen.insert(hash) {
                continue;
            }
            if !self.has(hash).await? {
                done.missing += 1;
                continue;
            }
            let bytes = self.get(hash).await?;
            tokio::fs::create_dir_all(&assets).await?;
            tokio::fs::write(assets.join(asset.file_name()), bytes).await?;
            done.written += 1;
        }
        Ok(done)
    }

    /// Keeps the files in `<dir>/assets/` that are named for the BLAKE3 hash
    /// of what is in them, as an export names them. Others are skipped: a
    /// Logseq graph's `assets/` is full of files nothing in Quiddity refers
    /// to by hash, and one whose name doesn't match its contents is damaged or
    /// not ours. There being no `assets/` is not an error.
    pub async fn import_assets(&self, dir: &Path) -> Result<Imported, BlobError> {
        let mut done = Imported::default();
        let assets = dir.join("assets");
        // A link to a directory isn't followed: it may lead outside `dir`.
        match tokio::fs::symlink_metadata(&assets).await {
            Ok(meta) if meta.is_symlink() => return Ok(done),
            _ => {}
        }
        let entries = match tokio::fs::read_dir(&assets).await {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(done),
            Err(e) => return Err(e.into()),
        };
        let mut entries = entries;
        while let Some(entry) = entries.next_entry().await? {
            if !entry.file_type().await?.is_file() {
                continue;
            }
            let path = entry.path();
            let name = || entry.file_name().to_string_lossy().into_owned();
            let named = path
                .file_stem()
                .and_then(std::ffi::OsStr::to_str)
                // Only a name of 64 characters, which `Hash` reads as lower-case hex
                // and nothing else: any other length it would try as base32.
                .filter(|s| s.len() == 64)
                .and_then(|s| s.parse::<Hash>().ok());
            let Some(named) = named else {
                done.skipped.push(name());
                continue;
            };
            let bytes = tokio::fs::read(&path).await?;
            if Hash::new(&bytes) != named {
                done.skipped.push(name());
                continue;
            }
            self.put(bytes).await?;
            done.stored += 1;
        }
        done.skipped.sort();
        Ok(done)
    }

    /// Every blob that is wholly here.
    pub async fn stored(&self) -> Result<BTreeSet<Hash>, BlobError> {
        let hashes = self
            .store
            .blobs()
            .list()
            .hashes()
            .await
            .map_err(BlobError::store)?;
        // iroh-blobs lists the empty blob first, as it is always present.
        Ok(hashes.into_iter().filter(|h| *h != Hash::EMPTY).collect())
    }

    /// Deletes these blobs, and no others. Naming one that isn't stored is not
    /// an error, and neither is naming the empty blob, which is always there.
    pub async fn delete(&self, doomed: &BTreeSet<Hash>) -> Result<(), BlobError> {
        let doomed = doomed.iter().copied().collect();
        let deleted = self.store.delete(doomed).await.map_err(BlobError::store);
        self.whole_manifests().clear();
        self.sound_chunks().clear();
        deleted
    }

    /// The manifests known to be whole: see `whole`.
    pub(crate) fn whole_manifests(&self) -> MutexGuard<'_, HashSet<Hash>> {
        self.whole.lock()
    }

    /// The chunks known to be sound: see `sound`.
    pub(crate) fn sound_chunks(&self) -> MutexGuard<'_, HashSet<(BlockId, Hash)>> {
        self.sound.lock()
    }

    /// Stops the store's background tasks, once everything is written.
    pub async fn shutdown(&self) -> Result<(), BlobError> {
        self.store.shutdown().await.map_err(BlobError::store)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What goes in comes out, under the BLAKE3 hash of its bytes, and a
    /// store opened again later still has it.
    #[tokio::test]
    async fn bytes_are_kept_by_their_hash() {
        let tmp = tempfile::tempdir().unwrap();
        let blobs = Blobs::open(tmp.path()).unwrap();
        let hash = blobs.put(&b"hello"[..]).await.unwrap();
        assert_eq!(hash, Hash::new(b"hello"));
        assert_eq!(blobs.put(&b"hello"[..]).await.unwrap(), hash);
        assert_eq!(&blobs.get(hash).await.unwrap()[..], b"hello");
        blobs.shutdown().await.unwrap();

        let again = Blobs::open(tmp.path()).unwrap();
        assert!(again.has(hash).await.unwrap());
        assert_eq!(&again.get(hash).await.unwrap()[..], b"hello");
    }

    /// An `assets` that is a link to a directory isn't read: it may lead
    /// outside the directory being imported.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_linked_assets_directory_is_not_read() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let (from, outside) = (tmp.path().join("from"), tmp.path().join("outside"));
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let hash = Hash::new(b"hello");
        std::fs::write(outside.join(hash.to_string()), b"hello").unwrap();
        symlink(&outside, from.join("assets")).unwrap();
        let blobs = Blobs::open(&tmp.path().join("store")).unwrap();
        let done = blobs.import_assets(&from).await.unwrap();
        assert_eq!(done, Imported::default());
        assert!(!blobs.has(hash).await.unwrap());
        blobs.shutdown().await.unwrap();
    }

    /// Empty files and large ones, which iroh-blobs keeps differently
    /// (inline in its database, or in a file of their own).
    #[tokio::test]
    async fn empty_and_large_blobs_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let blobs = Blobs::open(tmp.path()).unwrap();
        for len in [0usize, 1, 16 * 1024, 5 * 1024 * 1024 + 3] {
            let data: Vec<u8> = (0..len)
                .map(|i| u8::try_from(i * 31 % 251).unwrap())
                .collect();
            let hash = blobs.put(data.clone()).await.unwrap();
            assert_eq!(blobs.get(hash).await.unwrap().to_vec(), data, "{len} bytes");
        }
    }

    /// Asking for what isn't there says so, rather than failing in the store.
    #[tokio::test]
    async fn a_missing_blob_is_reported_as_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let blobs = Blobs::open(tmp.path()).unwrap();
        let hash = Hash::new(b"absent");
        assert!(!blobs.has(hash).await.unwrap());
        assert!(matches!(blobs.get(hash).await, Err(BlobError::Missing(h)) if h == hash));
    }
}
