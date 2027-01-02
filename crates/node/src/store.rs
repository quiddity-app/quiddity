//! A graph on disk: one `SQLite` file holding the graph's snapshot, the log of
//! updates saved since it, and the device's endpoint key.
//!
//! The device's own key is not in it (see [`Keyring`]), so copying the file
//! doesn't copy the device. A new graph's endpoint key is derived from that
//! key and a random salt kept in the file. A graph made before then holds its
//! endpoint key itself, which is kept so that its device ID is the same.
//!
//! `SQLite` is the file format because it is one file that other tools can
//! open, it commits atomically, and more of what a device keeps (the bytes
//! of binaries, the update log) can join it as tables. See
//! <https://sqlite.org/appfileformat.html>.
//!
//! **The file is treated as untrusted input**, because a graph may arrive by
//! copy from somewhere else (<https://sqlite.org/security.html>): it must carry
//! our `application_id` and a schema version we know, its schema must be
//! exactly ours (no triggers, views or tables we didn't make), and the
//! connection runs with defensive mode on and with triggers, views and
//! schema-defined functions off. An old graph's file holds its secret key, so
//! it is created readable by its owner only.

use parking_lot::{Mutex, MutexGuard};
use std::borrow::Borrow;
use std::collections::HashSet;
use std::fs;
use std::io;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use iroh::SecretKey;
use jiff::{SignedDuration, Timestamp};
use quiddity_core::{BlockId, Commit, Digest, Graph, Version};
use quiddity_offload::offload;
use rusqlite::config::DbConfig;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use tracing::{debug, info, instrument, warn};

use crate::StoreError;
use crate::history_blobs;
use crate::keyring::Keyring;
use crate::link_new::link_new;
use crate::places::{Claim, Places};
use quiddity_core::NodeId;
use quiddity_identity::{Salt, SealedNodeId};

/// The graph, inside the graph's directory.
const FILE: &str = "graph.quiddity";
/// Where a graph was before it was one file. 0.1.0 was the last to read it.
const OLD_SNAPSHOT: &str = "graph.loro";
/// The device's secret key, in such a graph.
const OLD_KEY: &str = "device.key";
/// What such a graph kept beside its snapshot.
const OLD_REST: [&str; 3] = ["graph.loro.bak", OLD_KEY, "blobs"];

/// Makes the names a file is built under unique within the process; the
/// process ID covers other processes sharing a directory.
static STAGING: AtomicU64 = AtomicU64::new(0);

/// Renames `from`, saying whether there was anything to rename.
fn rename_if_there(from: &Path, to: &Path) -> io::Result<bool> {
    match fs::rename(from, to) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Flushes a directory's entries, so a rename or a new link survives power
/// loss. Windows can't open a directory to do so, and doesn't need it to.
fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// `SQLite`'s `application_id`, "QDDY": says what the file is for, so that
/// `file(1)` can tell and another application's database is refused.
/// The rows of the `snapshot` table.
const CURRENT: i64 = 1;
const PREVIOUS: i64 = 2;

/// Said when a graph's node ID was sealed with another device key than ours.
const FOREIGN_KEY: &str = "this graph was last edited with a different device key from the one in \
    `keys`, so it is now edited under a new node ID. That is expected of a graph copied from \
    another device. If this is the app's graph on this device, run the command again with \
    --config-dir set to the app's configuration directory";

const APPLICATION_ID: i32 = 0x5144_4459;
/// `SQLite`'s `user_version`: the layout of the tables below.
///
/// 1: the snapshot, and the device's endpoint key. 2: and the blobs. 3: and the
/// salt that a new graph's endpoint key is derived with. 4: and this replica's
/// node ID. 5: and the record of which files nothing refers to. 6: and the log
/// of updates that follow the snapshot.
const LAYOUT: i32 = 6;
/// The first layout that has the `node` table.
const NODE_SINCE: i32 = 4;

/// Exactly the schema, as `SQLite` stores it (its `sql` column is the statement
/// as written), so that a file with anything else in it is refused. One row
/// each, enforced by the key, so there is no question which is current.
/// The snapshot has two: row 1 is the current one, and row 2 the one before
/// it, which `load` falls back to if row 1 can't be decoded. Each has its own
/// run of the update log.
const TABLES: [(&str, &str); 7] = [
    BLOB_TABLE,
    UNREFERENCED_TABLE,
    SNAPSHOT_TABLE,
    ENDPOINT_KEY_TABLE,
    SLOT_TABLE,
    NODE_TABLE,
    LOG_TABLE,
];

/// Complete blobs by BLAKE3 hash. `outboard` (the hashes iroh-blobs needs to
/// prove parts of the blob) comes before `data` so that reading it never walks
/// the pages `data` overflows into.
const BLOB_TABLE: (&str, &str) = (
    "blob",
    "CREATE TABLE blob (id INTEGER PRIMARY KEY, hash BLOB NOT NULL UNIQUE CHECK (length(hash) = 32), size INTEGER NOT NULL CHECK (size >= 0), outboard BLOB NOT NULL, data BLOB NOT NULL CHECK (length(data) = size)) STRICT",
);
/// When each file nothing refers to was first seen so, and at which version of
/// the graph, for deciding which may be deleted (`gc`). One row a file.
const UNREFERENCED_TABLE: (&str, &str) = (
    "unreferenced",
    "CREATE TABLE unreferenced (id INTEGER PRIMARY KEY, hash BLOB NOT NULL UNIQUE CHECK (length(hash) = 32), seen INTEGER NOT NULL, version BLOB NOT NULL) STRICT",
);
const SNAPSHOT_TABLE: (&str, &str) = (
    "snapshot",
    "CREATE TABLE snapshot (id INTEGER PRIMARY KEY CHECK (id IN (1, 2)), data BLOB NOT NULL) STRICT",
);
/// Only a graph made before the device's key was kept apart has a row here,
/// and keeps it so that its device ID doesn't change.
const ENDPOINT_KEY_TABLE: (&str, &str) = (
    "endpoint_key",
    "CREATE TABLE endpoint_key (id INTEGER PRIMARY KEY CHECK (id = 1), secret BLOB NOT NULL CHECK (length(secret) = 32)) STRICT",
);
/// One row: random, and not secret. What a derived key is specific to.
const SLOT_TABLE: (&str, &str) = (
    "slot",
    "CREATE TABLE slot (id INTEGER PRIMARY KEY CHECK (id = 1), salt BLOB NOT NULL CHECK (length(salt) = 16)) STRICT",
);

/// The replica's node ID, sealed (see [`SealedNodeId`]): readable only on the
/// device that made it, so that a file taken to another is known to have been.
const NODE_TABLE: (&str, &str) = (
    "node",
    "CREATE TABLE node (id INTEGER PRIMARY KEY CHECK (id = 1), sealed BLOB NOT NULL CHECK (length(sealed) = 12)) STRICT",
);

/// What a save has written since the snapshot of the same generation, one
/// chunk of updates a row, in order. Loading is the snapshot and then each
/// chunk, so a save that changed little writes little. A save that would make
/// the log rival the snapshot, or run to many chunks, writes a new snapshot instead (see
/// [`Store::save`]), and the old generation's chunks go with its snapshot.
const LOG_TABLE: (&str, &str) = (
    "update_log",
    "CREATE TABLE update_log (generation INTEGER NOT NULL CHECK (generation IN (1, 2)), seq INTEGER NOT NULL, data BLOB NOT NULL, PRIMARY KEY (generation, seq)) STRICT",
);

/// How many chunks the log may hold before a save writes a snapshot afresh.
/// Loading replays them, at a cost that depends on the graph's history more
/// than on their size (see [`Store::save`]).
const MAX_LOG_CHUNKS: i64 = 64;

/// What earlier layouts held, which are converted when they are opened.
const TABLES_V1: [(&str, &str); 2] = [SNAPSHOT_TABLE, ENDPOINT_KEY_TABLE];
const TABLES_V2: [(&str, &str); 3] = [BLOB_TABLE, SNAPSHOT_TABLE, ENDPOINT_KEY_TABLE];
const TABLES_V3: [(&str, &str); 4] = [BLOB_TABLE, SNAPSHOT_TABLE, ENDPOINT_KEY_TABLE, SLOT_TABLE];
const TABLES_V4: [(&str, &str); 5] = [
    BLOB_TABLE,
    SNAPSHOT_TABLE,
    ENDPOINT_KEY_TABLE,
    SLOT_TABLE,
    NODE_TABLE,
];
const TABLES_V5: [(&str, &str); 6] = [
    BLOB_TABLE,
    UNREFERENCED_TABLE,
    SNAPSHOT_TABLE,
    ENDPOINT_KEY_TABLE,
    SLOT_TABLE,
    NODE_TABLE,
];

/// How long to wait for another process that has the file open before saying
/// so: a node that is serving, and a command run beside it.
#[cfg(not(test))]
const BUSY: Duration = Duration::from_secs(5);
/// Short in tests, which make a save wait for a lock that is never let go.
#[cfg(test)]
const BUSY: Duration = Duration::from_millis(100);

/// A month: how long an unreferenced file is kept before it can be deleted.
/// Devices are no longer let go of by silence: see [`evict_beyond`].
pub const ACTIVE: SignedDuration = SignedDuration::from_hours(24 * 30);

/// How many changes a device can be behind before it stops holding back other
/// devices' compaction, when the graph's settings don't say. Holding it back
/// costs the op log, which grows with changes whatever the clock says, so a
/// busy graph lets go sooner than a quiet one. A first guess, to be tuned.
const EVICT_BEYOND: u64 = 50_000;

/// The budget `graph` evicts by: its `evict_beyond` setting, else
/// `EVICT_BEYOND`.
pub fn evict_beyond(graph: &Graph) -> u64 {
    graph
        .settings()
        .evict_beyond
        .map_or(EVICT_BEYOND, u64::from)
}

/// `path` with `suffix` after its whole name: `graph.quiddity` and `-journal`
/// make `graph.quiddity-journal`, which `Path::with_extension` can't say.
pub(crate) fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// A synced hash can arrive before its bytes, or name bytes that aren't a
/// content. Only compact past a commit once this file contains its manifest and
/// every chunk it names, and they can be read: what compaction drops is what
/// would rebuild them. `sound` is the chunks already found to be, as reading
/// them all is a good deal in a big graph. The caller must check that the export
/// has not picked up changes since before the scan.
fn local_content_point(
    db: &Connection,
    commits: Vec<Commit>,
    mut point: Version,
    sound: &mut HashSet<(BlockId, Digest)>,
) -> Result<Version, StoreError> {
    let mut blob = db.prepare("SELECT data FROM blob WHERE hash = ?1")?;
    let mut read = |digest: Digest| {
        blob.query_row([digest.as_bytes()], |row| row.get::<_, Vec<u8>>(0))
            .optional()
            // One that has been damaged is as good as absent.
            .map(|bytes| {
                bytes.filter(|b| crate::blobs::Hash::new(b) == history_blobs::hash_of(digest))
            })
    };
    let mut has = db.prepare("SELECT 1 FROM blob WHERE hash = ?1")?;
    for commit in commits {
        if commit.version.includes(&point) {
            continue;
        }
        if let Some(hash) = commit.content
            && let Some(bytes) = read(hash)?
            && let Ok(entries) = quiddity_core::Content::read_manifest(&bytes)
        {
            let mut complete = true;
            for (entity, chunk) in entries {
                complete = if sound.contains(&(entity, chunk)) {
                    has.exists([chunk.as_bytes()])?
                } else {
                    read(chunk)?.is_some_and(|bytes| history_blobs::is_chunk_of(entity, &bytes))
                };
                if !complete {
                    break;
                }
                sound.insert((entity, chunk));
            }
            if complete {
                continue;
            }
        }
        point = point.meet(&commit.version);
    }
    Ok(point)
}

/// Fall back to keeping history if the graph changed during the scan or
/// export. A new commit record can name a version older than the point.
fn snapshot_after_content_scan(
    graph: &Graph,
    point: &Version,
    scanned: &Version,
) -> Result<Vec<u8>, StoreError> {
    let snapshot = graph.shallow_snapshot(point)?;
    // Export commits pending changes. Check afterwards so a record picked
    // up by the export cannot slip between the check and the export.
    if graph.version() == *scanned {
        debug!(at = ?point, "compacting history");
        Ok(snapshot)
    } else {
        debug!("graph changed during compaction; keeping history");
        Ok(graph.snapshot()?)
    }
}

/// Whether a save compacts past commits whose contents aren't kept anywhere
/// else. Compacting takes the means of rebuilding a commit's content, so a
/// store that is to keep history's contents holds compaction back until each
/// commit it would lose has its content here, or, on a phone, on a device that
/// keeps all of history (see `history_blobs::keepers`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Contents {
    Ignored,
    Kept,
}

#[derive(Debug, Clone)]
pub struct Store {
    /// Where the graph is, as it was named: a directory that holds the graph's
    /// file, or the file itself. See [`Store::file`].
    dir: PathBuf,
    /// Where this device's key is, for a graph that derives its endpoint key.
    keyring: Keyring,
    /// Serialises saves, which come from the command thread and the
    /// save-on-change task at once, and holds the version the snapshot in the
    /// file is known to hold: what a save may say this device has stored.
    /// Clones share it.
    durable: Arc<Mutex<Version>>,
    /// The lock on the graph, once [`Store::load`] has taken it: kept for as long
    /// as any clone of this store lives, with where it is. Clones share it, so
    /// that the save-on-change task and the command that started it are one
    /// holder, not two.
    lock: Arc<Mutex<Option<(PathBuf, fs::File)>>>,
    contents: Contents,
    /// The chunks of history's contents that a save has found can be read: see
    /// [`local_content_point`]. Clones share it.
    sound: Arc<Mutex<HashSet<(BlockId, Digest)>>>,
    /// Set once another graph has been put in this one's place
    /// ([`Store::replace`]), after which this store and its clones save
    /// nothing: what they would save is the graph that was replaced.
    replaced: Arc<AtomicBool>,
}

impl Store {
    pub fn new(dir: impl Into<PathBuf>, keyring: Keyring) -> Self {
        Self {
            dir: dir.into(),
            keyring,
            durable: Arc::default(),
            lock: Arc::default(),
            contents: Contents::Ignored,
            sound: Arc::default(),
            replaced: Arc::default(),
        }
    }

    /// This store, with compaction held back by [`Contents::Kept`] or not.
    #[must_use]
    pub fn with_contents(mut self, contents: Contents) -> Self {
        self.contents = contents;
        self
    }

    /// A `Store` to reach the file and nothing else: for what is kept in it
    /// beside the graph (the blobs, the record of unreferenced files), which
    /// never needs the device's key. Its keyring is never asked, so it points
    /// at the graph's own directory rather than at a place of its own.
    pub(crate) fn file_only(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        Self::new(dir.clone(), Keyring::new(dir))
    }

    /// Makes a graph here and saves it: see `init_blocking`.
    pub async fn init(&self, blank: bool) -> Result<Graph, StoreError> {
        let store = self.clone();
        offload(move || store.init_blocking(blank)).await
    }

    /// The graph, to edit and save: see `load_blocking`.
    pub async fn load(&self) -> Result<Graph, StoreError> {
        let store = self.clone();
        offload(move || store.load_blocking()).await
    }

    /// The graph, to look at: see `load_to_read_blocking`.
    pub async fn load_to_read(&self) -> Result<Graph, StoreError> {
        let store = self.clone();
        offload(move || store.load_to_read_blocking()).await
    }

    /// The previous generation: see `previous_blocking`.
    pub async fn previous(&self) -> Result<Option<Graph>, StoreError> {
        let store = self.clone();
        offload(move || store.previous_blocking()).await
    }

    /// Saves the graph: see `save_blocking`. On a blocking thread rather than
    /// Rayon's pool, since it is mostly disk.
    ///
    /// # Panics
    ///
    /// If the save does.
    pub async fn save<G: Borrow<Graph> + Send + 'static>(
        &self,
        graph: G,
    ) -> Result<(), StoreError> {
        let store = self.clone();
        match tokio::task::spawn_blocking(move || store.save_blocking(graph.borrow())).await {
            Ok(saved) => saved,
            Err(e) => std::panic::resume_unwind(e.into_panic()),
        }
    }

    /// The graph's path as it was named, which is what to give anything else
    /// that opens the same graph.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The graph's file. The path names a directory, which holds
    /// `graph.quiddity`, or the file itself: an existing directory is one, an
    /// existing file is the other whatever it is called (so a copied graph can
    /// be renamed), and a path that is not there yet is a file if it ends in
    /// `.quiddity` and a directory if not, so that a path that has always named
    /// a directory still does.
    pub(crate) fn file(&self) -> PathBuf {
        if self.names_the_file() {
            self.dir.clone()
        } else {
            self.dir.join(FILE)
        }
    }

    fn names_the_file(&self) -> bool {
        if self.dir.is_dir() {
            return false;
        }
        self.dir.is_file() || self.dir.extension().is_some_and(|e| e == "quiddity")
    }

    /// The directory the graph's file is in, which is where it is made and
    /// where what is made beside it goes.
    fn folder(&self) -> PathBuf {
        match self.file().parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.to_owned(),
            _ => PathBuf::from("."),
        }
    }

    /// Creates the directory with an empty graph (or, with `blank`, an empty
    /// replica for a device that will sync an existing graph). A file that
    /// holds only the device's key, because something asked for the key first
    /// or a graph was set aside, is filled.
    ///
    /// It takes the graph's lock, as [`Store::load`] does, before it looks for a
    /// graph and until this store is dropped: another process that is making
    /// one here, or has made and opened one, is not written over.
    #[instrument(level = "debug", skip_all, fields(dir = %self.dir.display()))]
    pub(crate) fn init_blocking(&self, blank: bool) -> Result<Graph, StoreError> {
        if self.holds_graph() {
            return Err(StoreError::Exists(self.dir.clone()));
        }
        self.ensure()?;
        self.lock()?;
        // Again, as another process may have made one before the lock was ours.
        if self.holds_graph() {
            return Err(StoreError::Exists(self.dir.clone()));
        }
        let node = self.node_id()?;
        let graph = if blank {
            let graph = Graph::blank();
            graph.set_node_id(node)?;
            graph
        } else {
            Graph::new_as(node)
        };
        self.save_blocking(&graph)?;
        Ok(graph)
    }

    /// Whether there is a graph here, readable or not: a file that can't be
    /// opened is somebody's graph, and not for `init` to replace.
    fn holds_graph(&self) -> bool {
        if !self.file().exists() {
            return false;
        }
        match self.open() {
            Ok(db) => db
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM snapshot WHERE id = 1)",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(true),
            Err(_) => true,
        }
    }

    /// The graph, to edit and save. Takes an exclusive lock on the graph (see
    /// `Store::lock`) and keeps it until the last clone of this store is dropped, so that no
    /// other process edits it meanwhile; a graph another process has open is
    /// [`StoreError::InUse`].
    #[instrument(level = "debug", skip_all, fields(dir = %self.dir.display()))]
    pub(crate) fn load_blocking(&self) -> Result<Graph, StoreError> {
        self.lock()?;
        let graph = self.read()?;
        // The replica that is kept edits as the node it has always been, so that
        // opening a graph a hundred times doesn't add a hundred peers to it.
        let node = self.node_id()?;
        graph.set_node_id(node)?;
        *self.durable() = graph.version();
        Ok(graph)
    }

    /// The graph, to look at: it takes no lock, so it works while another
    /// process has the graph open. It isn't the replica this device edits, so
    /// it has a node ID of its own, which nothing keeps, and must not be saved.
    #[instrument(level = "debug", skip_all, fields(dir = %self.dir.display()))]
    pub(crate) fn load_to_read_blocking(&self) -> Result<Graph, StoreError> {
        self.read()
    }

    /// Takes the graph's lock, if this store doesn't hold it already. Where
    /// the path has come to stand for another file (it was a symlink, and
    /// [`Store::set_aside`] moved it), the lock is the new one's.
    ///
    /// Two processes editing one graph would edit as the same node, which a
    /// merge can't tell from one node editing twice: the saves of one would
    /// shadow the other's. So one process at a time edits a graph, and the lock
    /// is a file beside it, held from loading to the end of the process (the
    /// operating system lets go of it if the process dies, so it is never left
    /// stale). It fails at once rather than wait: the other process may run for
    /// as long as the machine does.
    fn lock(&self) -> Result<(), StoreError> {
        let mut held = self.lock.lock();
        let opened = self.lock_path().and_then(|path| {
            if held.as_ref().is_some_and(|(held, _)| *held == path) {
                return Ok(None);
            }
            let file = fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(&path)?;
            Ok(Some((path, file)))
        });
        let (path, file) = match opened {
            Ok(Some(opened)) => opened,
            Ok(None) => return Ok(()),
            // No directory, so no graph, and nothing to lock.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(StoreError::Missing(self.dir.clone()));
            }
            Err(e) => return Err(e.into()),
        };
        match file.try_lock() {
            Ok(()) => {
                *held = Some((path, file));
                Ok(())
            }
            Err(fs::TryLockError::WouldBlock) => Err(StoreError::InUse(self.dir.clone())),
            Err(fs::TryLockError::Error(e)) => Err(e.into()),
        }
    }

    /// The lock's file: beside the graph's file as it is really called, so that
    /// a path through a symlink is locked as the path it stands for is.
    fn lock_path(&self) -> io::Result<PathBuf> {
        Ok(with_suffix(&self.real_file()?, ".lock"))
    }

    /// The graph's file as it is really called, where a symlink leads to it or
    /// to its directory: one name for what is kept beside it, however the graph
    /// is reached. A graph yet to be made has no file to resolve, so its
    /// directory is.
    pub(crate) fn real_file(&self) -> io::Result<PathBuf> {
        let file = self.file();
        match fs::canonicalize(&file) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(
                fs::canonicalize(self.folder())?.join(file.file_name().unwrap_or(FILE.as_ref()))
            ),
            real => real,
        }
    }

    /// The graph the file holds, as a replica with a new node ID.
    fn read(&self) -> Result<Graph, StoreError> {
        let db = self.open()?;
        // The cheap checks ran on opening; this reads every page, which is
        // what a file from elsewhere deserves once, on being read.
        let verdict: String = db.pragma_query_value(None, "quick_check", |r| r.get(0))?;
        if verdict != "ok" {
            return Err(self.not_ours(format!("it is damaged: {verdict}")));
        }
        // A file with a key and no graph is a device that has none yet.
        let current =
            read_generation(&db, CURRENT)?.ok_or_else(|| StoreError::Missing(self.dir.clone()))?;
        debug!(
            bytes = current.base.len(),
            updates = current.log.len(),
            "loading the snapshot"
        );
        match assemble(&current) {
            Ok(graph) => Ok(graph),
            Err(e) => {
                // A snapshot that can't be decoded is never replaced by an
                // empty graph, but the previous generation is better than
                // refusing to start. It may be behind what peers know this
                // device stored: they will say so.
                let Some(previous) = read_generation(&db, PREVIOUS)? else {
                    return Err(e.into());
                };
                let graph = assemble(&previous).map_err(|_| e)?;
                warn!("the snapshot couldn't be loaded: using the previous one");
                Ok(graph)
            }
        }
    }

    /// The previous generation as a graph, if there is one and it can be read:
    /// what [`Store::load`] falls back to when the current snapshot can't be
    /// decoded. Nothing is kept of it, and it isn't the graph this device edits.
    pub(crate) fn previous_blocking(&self) -> Result<Option<Graph>, StoreError> {
        let db = self.open()?;
        Ok(read_generation(&db, PREVIOUS)?.and_then(|held| assemble(&held).ok()))
    }

    /// Whether the file holds all that `graph` has, so that there is nothing
    /// for a save to add. A save under way is waited for.
    pub fn has_saved(&self, graph: &Graph) -> bool {
        *self.durable() == graph.version()
    }

    fn durable(&self) -> MutexGuard<'_, Version> {
        self.durable.lock()
    }

    /// Saves in one transaction, and durably: a crash mid-save, even a power
    /// loss, leaves the previous snapshot, which is also kept as the
    /// previous generation.
    ///
    /// The saved graph records that this device has stored what the snapshot
    /// held before this save, and keeps only the history some device might
    /// still need. Recording what is being written instead would tell other
    /// devices, which act on it at once, about a version this device might
    /// never have if the write fails. The record lags one save, then; the
    /// history kept doesn't. A blank replica records nothing: it has yet to
    /// join.
    ///
    /// **A save writes what changed, not the graph.** The file holds a
    /// snapshot and a log of the updates saved since, so a save appends the
    /// updates made since the last one and leaves the snapshot alone. Only when
    /// the log would grow past half the snapshot's size (or there is no snapshot
    /// to follow, or this replica can't say what the file holds) is the snapshot
    /// written afresh, with the log folded into it, and it is only then that
    /// history is compacted. The snapshot and the log it replaces are kept
    /// together as the previous generation.
    #[instrument(level = "debug", skip_all, fields(dir = %self.dir.display()))]
    pub(crate) fn save_blocking(&self, graph: &Graph) -> Result<(), StoreError> {
        self.write(graph, false)
    }

    /// Puts `graph` in place of the one the file holds, which it didn't come
    /// from: a fresh replica that a stranded device's edits have been replayed
    /// onto (see [`crate::rejoin`]). The device edits as `graph`'s node from
    /// now on, its key and its files stay, and the graph it replaces is kept as
    /// the previous generation.
    ///
    /// Returns the store to save `graph` with. This one and its clones refuse to
    /// save from then on ([`StoreError::Replaced`]), so that a save of the old
    /// graph that was already on its way can't undo this.
    pub(crate) fn replace(&self, graph: &Graph) -> Result<Self, StoreError> {
        // Held throughout, so that no save of the old graph is under way.
        let _saving = self.durable();
        // A new one, since the file holds nothing of this graph yet, but under
        // the lock this one took.
        let mut store =
            Self::new(self.dir.clone(), self.keyring.clone()).with_contents(self.contents);
        store.lock = Arc::clone(&self.lock);
        // First, since a new node ID on the old graph does no harm if the rest
        // fails, and the old one on the new graph would.
        store.set_node_id(&mut store.open()?, graph.node_id())?;
        store.write(graph, true)?;
        self.replaced.store(true, Ordering::Relaxed);
        // Again, to say that this device has stored what was just written. The
        // next save says it if this one can't.
        if let Err(e) = store.save_blocking(graph) {
            warn!(error = %e, "couldn't record what this device has stored");
        }
        Ok(store)
    }

    /// [`Store::save`], or with `fold` the snapshot written afresh whatever the
    /// log's size: for tests, which want to say which they are checking.
    fn write(&self, graph: &Graph, fold: bool) -> Result<(), StoreError> {
        let mut durable = self.durable();
        if self.replaced.load(Ordering::Relaxed) {
            return Err(StoreError::Replaced);
        }
        let mut db = self.open()?;
        if !graph.retired_node_ids().is_empty() {
            self.keep_node_id(&mut db, graph.node_id())?;
        }
        let blank = graph.version() == Version::default();
        let now = Timestamp::now();
        // A blank replica has joined nothing, and records nothing, so needs no key.
        let id = if blank {
            String::new()
        } else {
            self.key_in(&db)?.public().to_string()
        };
        if !blank {
            graph.record_stored_at(&id, &durable, now)?;
        }
        // The version before anything is exported: what is written holds at
        // least that, and holds the record just made.
        let saved = if blank {
            Version::default()
        } else {
            graph.version()
        };
        let appended = if fold || blank {
            None
        } else {
            Self::updates_to_append(&db, graph, &durable)?
        };
        // Where a fold compacts to, and how far the contents kept here allow
        // it. Both are worked out before the transaction, so that reading
        // every manifest (a second each to rebuild, and as many megabytes as
        // there are commits) doesn't hold the write lock against blob writes
        // and the other saves. The scan reads only blobs, which are never
        // removed while a graph is saved (`gc` must not run beside a save), so
        // one written since can only make it hold history back a little longer.
        //
        // Only a save that writes a snapshot has anywhere to compact to: one
        // that appends, or a blank replica's, saves what it has.
        let compaction = match (appended.is_some(), blank) {
            (false, false) => graph.compaction_point_as(evict_beyond(graph), &id, &saved),
            _ => None,
        };
        let kept = match (&compaction, self.contents) {
            (Some(at), Contents::Kept) => {
                // A phone leaves old history to the devices that keep it all.
                let keepers = history_blobs::keepers(graph, &id);
                let mut commits = graph.commits();
                commits.retain(|c| !history_blobs::kept_elsewhere(c, &keepers));
                Some(local_content_point(
                    &db,
                    commits,
                    at.clone(),
                    &mut self.sound.lock(),
                )?)
            }
            _ => None,
        };
        // Immediate, so that the save takes the write lock when it begins,
        // not by upgrading a read that another connection's commit could
        // have made stale.
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(updates) = appended {
            debug!(bytes = updates.len(), "appending to the log");
            tx.execute(
                "INSERT INTO update_log (generation, seq, data)
                 SELECT ?1, COALESCE(MAX(seq), 0) + 1, ?2 FROM update_log WHERE generation = ?1",
                params![CURRENT, updates],
            )?;
        } else {
            let snapshot = match (compaction, kept) {
                (None, _) => graph.snapshot()?,
                (Some(at), None) => {
                    debug!(?at, "compacting history");
                    graph.shallow_snapshot(&at)?
                }
                (Some(_), Some(point)) => snapshot_after_content_scan(graph, &point, &saved)?,
            };
            debug!(bytes = snapshot.len(), "saving the snapshot");
            // The generation before this one goes, and this one becomes it,
            // with the chunks that followed its snapshot.
            tx.execute("DELETE FROM update_log WHERE generation = ?1", [PREVIOUS])?;
            tx.execute(
                "UPDATE update_log SET generation = ?1 WHERE generation = ?2",
                params![PREVIOUS, CURRENT],
            )?;
            tx.execute(
                "INSERT INTO snapshot (id, data) SELECT ?1, data FROM snapshot WHERE id = ?2
                 ON CONFLICT (id) DO UPDATE SET data = excluded.data",
                params![PREVIOUS, CURRENT],
            )?;
            tx.execute(
                "INSERT INTO snapshot (id, data) VALUES (?1, ?2)
                 ON CONFLICT (id) DO UPDATE SET data = excluded.data",
                params![CURRENT, snapshot],
            )?;
        }
        tx.commit()?;
        *durable = saved;
        Ok(())
    }

    /// The updates a save should append to the log, if it should: those made
    /// since the file was known to hold the graph, as long as there is a
    /// snapshot for them to follow, they apply to it, and the log stays small
    /// beside it. `None` is for a save to write the snapshot afresh.
    fn updates_to_append(
        db: &Connection,
        graph: &Graph,
        durable: &Version,
    ) -> Result<Option<Vec<u8>>, StoreError> {
        let held: Option<i64> = db
            .query_row(
                "SELECT length(data) FROM snapshot WHERE id = ?1",
                [CURRENT],
                |r| r.get(0),
            )
            .optional()?;
        let Some(base) = held else {
            return Ok(None);
        };
        if !graph.can_update(durable) {
            return Ok(None);
        }
        let updates = graph.updates_since(durable)?;
        let (log, chunks): (i64, i64) = db.query_row(
            "SELECT COALESCE(SUM(length(data)), 0), COUNT(*) FROM update_log WHERE generation = ?1",
            [CURRENT],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let after = log.saturating_add(i64::try_from(updates.len()).unwrap_or(i64::MAX));
        // Many small chunks cost more to load than their size says: Loro
        // rebuilds the history of every text block they change, and that
        // grows with the whole history. A big graph's log could otherwise
        // stay far under half the snapshot for thousands of saves.
        let short = chunks < MAX_LOG_CHUNKS;
        Ok((short && after.saturating_mul(2) <= base).then_some(updates))
    }

    /// The device's endpoint key for this graph, made on first use. Its public
    /// half is the device's ID.
    ///
    /// A graph made before the device's key was kept apart has its own, in its
    /// file. Any other derives it from the device's key and the file's salt, so
    /// each graph has an ID of its own, and a copy of the file taken to another
    /// device has another.
    #[instrument(level = "debug", skip_all, fields(dir = %self.dir.display()))]
    pub fn key(&self) -> Result<SecretKey, StoreError> {
        self.ensure()?;
        self.key_in(&self.open()?)
    }

    /// The node ID this replica edits as, made on first use and kept.
    ///
    /// It is stored sealed with a mask derived from the device's key and the
    /// file's salt, so it only opens on the device that made it. A file that
    /// was made on another device, or that has lost its device's key, has one
    /// that doesn't open: the replica is not that one, and gets a node ID of its
    /// own. Edits made under the old ID stay as they are, and are the other
    /// device's.
    #[instrument(level = "debug", skip_all, fields(dir = %self.dir.display()))]
    pub fn node_id(&self) -> Result<NodeId, StoreError> {
        self.ensure()?;
        let mut db = self.open()?;
        let node = self.node_id_in(&mut db)?;
        self.placed(&mut db, node)
    }

    /// Checks `node` against where this device has seen it. A graph that is a
    /// copy of another on this device, which still has it, would edit as the
    /// same node, so it takes one of its own, before anything is edited.
    ///
    /// The table is a safeguard and not a precondition: one that can't be used
    /// is reported and the graph opened, since refusing to open a graph is worse
    /// than not noticing a copy.
    fn placed(&self, db: &mut Connection, node: NodeId) -> Result<NodeId, StoreError> {
        let places = Places::new(self.keyring.dir());
        let here = match fs::canonicalize(&self.dir) {
            Ok(here) => here,
            Err(e) => {
                warn!(error = %e, "can't tell where this graph is, so can't tell if it is a copy");
                return Ok(node);
            }
        };
        match places.claim(node, &here, |other| self.holds(other, node)) {
            Ok(Claim::Copy { of }) => {
                warn!(of = %of.display(), here = %here.display(), "this graph is a copy of another on this device: it takes a node ID of its own");
                let forked = self.fork_node_id(db, node)?;
                if let Err(e) = places.record(forked, &here) {
                    warn!(error = %e, "couldn't record where this graph is");
                }
                Ok(forked)
            }
            Ok(Claim::Moved) => {
                info!(here = %here.display(), "this graph was moved");
                Ok(node)
            }
            Ok(Claim::New | Claim::Same) => Ok(node),
            Err(e) => {
                warn!(error = %e, "can't use the table of where this device's graphs are, so can't tell if this one is a copy");
                Ok(node)
            }
        }
    }

    /// Whether the graph in `dir` edits, or may edit, as `node`: it does, or
    /// there is a file there that can't be read to say. A graph that is not
    /// there, or has another node ID, or none, doesn't. Reading it changes
    /// nothing: it may be a graph of any layout, and another process's.
    fn holds(&self, dir: &Path, node: NodeId) -> bool {
        let other = Self::new(dir, self.keyring.clone());
        match other.peek_node_id() {
            Peek::Holds(held) => held == node,
            Peek::Neither => false,
            Peek::Unknown => true,
        }
    }

    /// The node ID in this file as this device would read it, without changing
    /// anything.
    fn peek_node_id(&self) -> Peek {
        if !self.file().exists() {
            return Peek::Neither;
        }
        let read = || -> Option<Peek> {
            let db = Self::connect_read_only(&self.file())?;
            let layout: i32 = db
                .pragma_query_value(None, "user_version", |r| r.get(0))
                .ok()?;
            if layout < NODE_SINCE {
                return Some(Peek::Neither);
            }
            let sealed: Option<Vec<u8>> = db
                .query_row("SELECT sealed FROM node WHERE id = 1", [], |r| r.get(0))
                .optional()
                .ok()?;
            let Some(sealed) = sealed else {
                return Some(Peek::Neither);
            };
            let salt = salt_in(&db).ok()?;
            let mask = self.keyring.key().ok()?.node_mask(&salt);
            let sealed = SealedNodeId::from_bytes(sealed.try_into().ok()?);
            Some(sealed.open(&mask).map_or(Peek::Neither, Peek::Holds))
        };
        read().unwrap_or(Peek::Unknown)
    }

    /// Keeps `node` as the one this replica edits as, because the graph gave up
    /// the one it had: changes arrived under it from another replica that edits
    /// as it too (see `Graph::refuse_twins`). Without this the next run would
    /// load the old one and clash again. Sealed as any other, and recorded as
    /// being here.
    fn keep_node_id(&self, db: &mut Connection, node: NodeId) -> Result<(), StoreError> {
        self.set_node_id(db, node)?;
        warn!(%node, "this replica gave up its node ID: another replica edits as it");
        Ok(())
    }

    /// Has this replica edit as `node` from the next time it is loaded, and
    /// records it as being here.
    fn set_node_id(&self, db: &mut Connection, node: NodeId) -> Result<(), StoreError> {
        let mask = self.keyring.key()?.node_mask(&salt_in(db)?);
        db.execute(
            "INSERT INTO node (id, sealed) VALUES (1, ?1)
             ON CONFLICT (id) DO UPDATE SET sealed = excluded.sealed",
            params![node.seal(&mask).to_bytes().as_slice()],
        )?;
        if let Ok(here) = fs::canonicalize(&self.dir)
            && let Err(e) = Places::new(self.keyring.dir()).record(node, &here)
        {
            warn!(error = %e, "couldn't record where this graph is");
        }
        Ok(())
    }

    /// Gives this replica a node ID other than `copied`, which it shares with
    /// another. Under a write lock, looking again first: a process that got
    /// there before, in the same directory, has already done it.
    fn fork_node_id(&self, db: &mut Connection, copied: NodeId) -> Result<NodeId, StoreError> {
        let mask = self.keyring.key()?.node_mask(&salt_in(db)?);
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let stored: Option<Vec<u8>> = tx
            .query_row("SELECT sealed FROM node WHERE id = 1", [], |r| r.get(0))
            .optional()?;
        let stored = stored
            .and_then(|b| b.try_into().ok())
            .map(SealedNodeId::from_bytes)
            .and_then(|sealed| sealed.open(&mask));
        if let Some(id) = stored.filter(|&id| id != copied) {
            return Ok(id);
        }
        let id = Graph::fresh_node_id();
        tx.execute(
            "INSERT INTO node (id, sealed) VALUES (1, ?1)
             ON CONFLICT (id) DO UPDATE SET sealed = excluded.sealed",
            params![id.seal(&mask).to_bytes().as_slice()],
        )?;
        tx.commit()?;
        Ok(id)
    }

    fn node_id_in(&self, db: &mut Connection) -> Result<NodeId, StoreError> {
        let mask = self.keyring.key()?.node_mask(&salt_in(db)?);
        let read = |db: &Connection| -> Result<Option<SealedNodeId>, StoreError> {
            let sealed: Option<Vec<u8>> = db
                .query_row("SELECT sealed FROM node WHERE id = 1", [], |r| r.get(0))
                .optional()?;
            Ok(sealed.and_then(|bytes| Some(SealedNodeId::from_bytes(bytes.try_into().ok()?))))
        };
        if let Some(id) = read(db)?.and_then(|sealed| sealed.open(&mask)) {
            return Ok(id);
        }
        // None, or not made here. Made under a write lock, looking again first,
        // so that two processes asking together agree on one.
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let stored = read(&tx)?;
        if let Some(id) = stored.and_then(|sealed| sealed.open(&mask)) {
            return Ok(id);
        }
        let id = Graph::fresh_node_id();
        tx.execute(
            "INSERT INTO node (id, sealed) VALUES (1, ?1)
             ON CONFLICT (id) DO UPDATE SET sealed = excluded.sealed",
            params![id.seal(&mask).to_bytes().as_slice()],
        )?;
        tx.commit()?;
        if stored.is_some() {
            let keys = self.keyring.dir().display();
            warn!(%keys, "{FOREIGN_KEY}");
        } else {
            info!("making this replica's node ID");
        }
        Ok(id)
    }

    fn key_in(&self, db: &Connection) -> Result<SecretKey, StoreError> {
        let own: Option<Vec<u8>> = db
            .query_row("SELECT secret FROM endpoint_key WHERE id = 1", [], |r| {
                r.get(0)
            })
            .optional()?;
        if let Some(bytes) = own {
            let bytes: [u8; 32] = bytes
                .try_into()
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad endpoint key"))?;
            return Ok(SecretKey::from_bytes(&bytes));
        }
        let salt = salt_in(db).map_err(|e| match e {
            StoreError::Sqlite(_) => self.not_ours("it has no salt".into()),
            e => e,
        })?;
        let seed = self.keyring.key()?.endpoint_seed(&salt);
        Ok(SecretKey::from_bytes(&seed))
    }

    /// Moves the graph's file out of the way, without deleting it, so a new
    /// graph can be made where it was. Returns where it went (nothing, if
    /// there was none). For a graph that can't be loaded, when someone has
    /// chosen to start again: the bytes stay, for anyone who can still make
    /// use of them.
    ///
    /// The device's identity isn't part of the graph that is set aside, so its
    /// key is carried into the new file if the old one will give it up. A file
    /// too damaged to read has no key to give, and the device gets a new one.
    #[instrument(level = "debug", skip_all, fields(dir = %self.dir.display()))]
    pub fn set_aside(&self) -> io::Result<Vec<PathBuf>> {
        // Not from under a process that is editing it.
        match self.lock() {
            Ok(()) => {}
            // No folder, so nothing to move; and nothing here to hold the lock
            // that a graph made meanwhile would need respecting.
            Err(StoreError::Missing(_)) => return Ok(Vec::new()),
            Err(StoreError::Io(e)) => return Err(e),
            Err(e) => return Err(io::Error::other(e)),
        }
        let mut durable = self.durable();
        let mut moved = Vec::new();
        let old = self.is_old();
        if old || self.file().exists() {
            let mut kept = self.salvage();
            let stamp = Timestamp::now().as_millisecond();
            // One from before there was one file can't be read, but would
            // still stop a new one being made. All of it goes, so that 0.1.0
            // can read it if the names are put back.
            if old {
                kept.key = kept
                    .key
                    .or_else(|| fs::read(self.dir.join(OLD_KEY)).ok()?.try_into().ok());
                // The snapshot goes last: it is what says the rest are here,
                // if this is interrupted and tried again.
                for name in OLD_REST.into_iter().chain([OLD_SNAPSHOT]) {
                    let from = self.dir.join(name);
                    if from.exists() {
                        let to = with_suffix(&from, &format!(".damaged-{stamp}"));
                        fs::rename(from, &to)?;
                        moved.push(to);
                    }
                }
            }
            // SQLite pairs a journal with its file by name, so one left beside
            // the new file would be rolled back into it: they go together. So do
            // the picks, which would be shared with the new graph's devices.
            for suffix in ["", "-journal", "-wal", "-shm", ".picks"] {
                let from = with_suffix(&self.file(), suffix);
                let to = with_suffix(&self.file(), &format!(".damaged-{stamp}{suffix}"));
                if rename_if_there(&from, &to)? && suffix.is_empty() {
                    moved.push(to);
                }
            }
            sync_dir(&self.folder())?;
            if kept.key.is_some() || kept.salt.is_some() {
                self.ensure().map_err(io::Error::other)?;
                let db = self.open().map_err(io::Error::other)?;
                if let Some(key) = kept.key {
                    db.execute(
                        "INSERT OR IGNORE INTO endpoint_key (id, secret) VALUES (1, ?1)",
                        params![key.as_slice()],
                    )
                    .map_err(io::Error::other)?;
                }
                if let Some(salt) = kept.salt {
                    db.execute(
                        "UPDATE slot SET salt = ?1 WHERE id = 1",
                        params![salt.as_slice()],
                    )
                    .map_err(io::Error::other)?;
                }
            }
        }
        *durable = Version::default();
        Ok(moved)
    }

    /// What gives the device its identity, in a file that may be damaged, if it
    /// will give it up: the endpoint key of a graph that has its own, and the
    /// salt. The file is opened read-only, which can't change it: a writer that
    /// finds a journal beside it would roll the journal back and delete it, and
    /// what is set aside is meant to be as it was found.
    fn salvage(&self) -> Salvaged {
        (|| {
            let db = Self::connect_read_only(&self.file())?;
            let blob = |sql: &str| -> Option<Vec<u8>> { db.query_row(sql, [], |r| r.get(0)).ok() };
            Some(Salvaged {
                key: blob("SELECT secret FROM endpoint_key WHERE id = 1")
                    .and_then(|b| b.try_into().ok()),
                salt: blob("SELECT salt FROM slot WHERE id = 1").and_then(|b| b.try_into().ok()),
            })
        })()
        .unwrap_or_default()
    }

    /// A connection that can't change the file, with the protections on, for
    /// reading one that is untrusted or someone else's.
    fn connect_read_only(path: &Path) -> Option<Connection> {
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY.union(OpenFlags::SQLITE_OPEN_NO_MUTEX),
        )
        .ok()?;
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)
            .ok()?;
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)
            .ok()?;
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER, false)
            .ok()?;
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_VIEW, false)
            .ok()?;
        Some(db)
    }

    /// Makes the file, with its schema and nothing in it, if there is none.
    /// It is built under another name and linked into place, so that it is
    /// never seen half made, and so that two making it at once agree: the
    /// first to link wins, and the other's is dropped. None is made where a
    /// graph from before there was one file is, which would hide it.
    fn ensure(&self) -> Result<(), StoreError> {
        if self.file().exists() {
            return Ok(());
        }
        self.check_not_old()?;
        fs::create_dir_all(self.folder())?;
        let staged = self.build()?;
        self.link(&staged)
    }

    /// Whether the directory holds a graph from before it was one file. A
    /// graph named by its file is not in one, whatever is beside it.
    fn is_old(&self) -> bool {
        !self.names_the_file() && self.dir.join(OLD_SNAPSHOT).exists()
    }

    /// Refuses a directory that holds a graph from before it was one file.
    fn check_not_old(&self) -> Result<(), StoreError> {
        if self.is_old() {
            return Err(StoreError::OldLayout(self.dir.clone()));
        }
        Ok(())
    }

    /// Makes a file with the schema, under a name of its own. It is made
    /// before `SQLite` sees it so that it is never readable by anyone else:
    /// `SQLite` creates its journal with the file's own mode.
    fn build(&self) -> Result<PathBuf, StoreError> {
        let n = STAGING.fetch_add(1, Ordering::Relaxed);
        let staged = with_suffix(&self.file(), &format!(".{}.{n}.new", std::process::id()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        options.open(&staged)?;
        let made = (|| {
            let db = Self::connect_at(&staged)?;
            let mut statements = format!(
                "PRAGMA application_id = {APPLICATION_ID}; PRAGMA user_version = {LAYOUT}; BEGIN;"
            );
            for (_, sql) in TABLES {
                statements.push_str(sql);
                statements.push(';');
            }
            statements.push_str("COMMIT;");
            db.execute_batch(&statements)?;
            db.execute(
                "INSERT INTO slot (id, salt) VALUES (1, ?1)",
                params![new_salt()?.as_slice()],
            )?;
            Ok::<(), StoreError>(())
        })();
        if let Err(e) = made {
            drop(fs::remove_file(&staged));
            return Err(e);
        }
        Ok(staged)
    }

    /// Puts a built file in the graph's place, unless one is there already.
    fn link(&self, staged: &Path) -> Result<(), StoreError> {
        let linked = link_new(staged, &self.file());
        drop(fs::remove_file(staged));
        match linked {
            Ok(()) => Ok(sync_dir(&self.folder())?),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            Err(e) => Err(e.into()),
        }
    }

    /// A connection to the checked file, for what else is kept in it.
    /// The file is made, with no graph in it yet, if there is none: what
    /// keeps blobs may be opened before the graph is.
    pub(crate) fn connection(&self) -> Result<Connection, StoreError> {
        self.ensure()?;
        self.open()
    }

    /// Opens the file, checking that it is ours.
    fn open(&self) -> Result<Connection, StoreError> {
        if !self.file().exists() {
            self.check_not_old()?;
            return Err(StoreError::Missing(self.dir.clone()));
        }
        let mut db = self.connect()?;
        let id: i32 = db.pragma_query_value(None, "application_id", |r| r.get(0))?;
        let layout: i32 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if id != APPLICATION_ID {
            return Err(self.not_ours("it is not a Quiddity graph".into()));
        }
        match layout {
            LAYOUT => {}
            1..=5 => self.upgrade(&mut db)?,
            _ => {
                return Err(self.not_ours(format!(
                    "its layout is version {layout}, and this build reads version {LAYOUT}"
                )));
            }
        }
        self.check_schema(&db, &TABLES)?;
        Ok(db)
    }

    /// Whether the file's schema is exactly `tables`. Each statement is stored
    /// as written, and names its own kind and name, so the statements alone
    /// say whether this is exactly our schema. Those `SQLite` makes itself, for
    /// a `UNIQUE`, have none and are left out.
    fn check_schema(&self, db: &Connection, tables: &[(&str, &str)]) -> Result<(), StoreError> {
        let found: Vec<String> = db
            .prepare("SELECT sql FROM sqlite_schema WHERE sql IS NOT NULL ORDER BY name")?
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let mut expected: Vec<_> = tables.iter().collect();
        expected.sort();
        if !found.iter().eq(expected.iter().map(|(_, sql)| sql)) {
            return Err(self.not_ours(
                "it holds more than a graph does (tables, views, triggers or indexes of another's)"
                    .into(),
            ));
        }
        Ok(())
    }

    /// Converts a file of an earlier layout: layout 1 gains the blob table;
    /// layouts 1 and 2 gain the salt, which only a graph that derives its key
    /// uses (one made before keeps its own endpoint key); and all gain a place
    /// for the node ID, which is made when it is first wanted.
    ///
    /// The layout is read again, and the file's schema checked against exactly
    /// what that layout held, under the write lock and not before it. Another
    /// process opening the file at the same moment may convert it between a
    /// read and a lock, and a check made outside would then find its tables and
    /// call the file damaged. Whoever gets the lock second finds it done.
    fn upgrade(&self, db: &mut Connection) -> Result<(), StoreError> {
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let layout: i32 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        match layout {
            LAYOUT => {}
            1..=5 => {
                let held: &[(&str, &str)] = match layout {
                    1 => &TABLES_V1,
                    2 => &TABLES_V2,
                    3 => &TABLES_V3,
                    4 => &TABLES_V4,
                    _ => &TABLES_V5,
                };
                self.check_schema(&tx, held)?;
                info!(layout, "converting the graph's file to layout {LAYOUT}");
                if layout == 1 {
                    tx.execute_batch(BLOB_TABLE.1)?;
                }
                if layout <= 2 {
                    tx.execute_batch(SLOT_TABLE.1)?;
                    tx.execute(
                        "INSERT INTO slot (id, salt) VALUES (1, ?1)",
                        params![new_salt()?.as_slice()],
                    )?;
                }
                if layout < NODE_SINCE {
                    tx.execute_batch(NODE_TABLE.1)?;
                }
                if layout < 5 {
                    tx.execute_batch(UNREFERENCED_TABLE.1)?;
                }
                // The snapshot already in the file is the snapshot the log
                // follows, with nothing yet after it.
                tx.execute_batch(LOG_TABLE.1)?;
                tx.pragma_update(None, "user_version", LAYOUT)?;
            }
            _ => {
                return Err(self.not_ours(format!(
                    "its layout is version {layout}, and this build reads version {LAYOUT}"
                )));
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// A connection with the file's protections on, whatever is in it.
    fn connect(&self) -> Result<Connection, StoreError> {
        Self::connect_at(&self.file())
    }

    fn connect_at(path: &Path) -> Result<Connection, StoreError> {
        // No `CREATE` (the file exists), no URI (a path is a path) and no
        // shared cache.
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE.union(OpenFlags::SQLITE_OPEN_NO_MUTEX),
        )?;
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false)?;
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER, false)?;
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_VIEW, false)?;
        db.busy_timeout(BUSY)?;
        // Write-ahead logging, so that a reader doesn't hold up a save and a
        // save doesn't hold up a reader. It is a property of the file, so it
        // sticks once set. The last connection to close checkpoints and
        // removes `-wal` and `-shm`, which are made with the file's own mode.
        // Overwriting what is deleted matters for a file with a key in it.
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "FULL")?;
        db.pragma_update(None, "secure_delete", "ON")?;
        Ok(db)
    }

    fn not_ours(&self, why: String) -> StoreError {
        StoreError::Unreadable(self.file(), why)
    }
}

/// A generation is its snapshot and the chunks of updates saved since. Both
/// are read in one transaction: a save between them could fold the log into a
/// new snapshot, and the old one without its log is an older graph.
fn read_generation(db: &Connection, id: i64) -> Result<Option<Generation>, StoreError> {
    let db = db.unchecked_transaction()?;
    let Some(base) = db
        .query_row("SELECT data FROM snapshot WHERE id = ?1", [id], |r| {
            r.get(0)
        })
        .optional()?
    else {
        return Ok(None);
    };
    let log = db
        .prepare("SELECT data FROM update_log WHERE generation = ?1 ORDER BY seq")?
        .query_map([id], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(Some(Generation { base, log }))
}

/// The graph a generation holds.
fn assemble(held: &Generation) -> Result<Graph, quiddity_core::Error> {
    let graph = Graph::from_snapshot(&held.base)?;
    graph.import_all(&held.log)?;
    Ok(graph)
}

/// A snapshot and the chunks of updates saved after it, as read.
struct Generation {
    base: Vec<u8>,
    log: Vec<Vec<u8>>,
}

/// What [`Store::peek_node_id`] found.
#[derive(Debug, PartialEq, Eq)]
enum Peek {
    /// The node ID this device reads there.
    Holds(NodeId),
    /// A graph that is not there, or has no node ID, or one that is not this
    /// device's: it is not editing as any node this device can compare.
    Neither,
    /// Something is there that couldn't be read to say.
    Unknown,
}

/// What [`Store::salvage`] found.
#[derive(Debug, Default)]
struct Salvaged {
    key: Option<[u8; 32]>,
    salt: Option<[u8; 16]>,
}

/// The salt in the file.
fn salt_in(db: &Connection) -> Result<Salt, StoreError> {
    let bytes: Vec<u8> = db.query_row("SELECT salt FROM slot WHERE id = 1", [], |r| r.get(0))?;
    let bytes: [u8; 16] = bytes
        .try_into()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad salt"))?;
    Ok(Salt::from_bytes(bytes))
}

/// A salt for a new file.
fn new_salt() -> Result<[u8; 16], StoreError> {
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).map_err(|e| io::Error::other(e.to_string()))?;
    Ok(salt)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;

    #[test]
    fn the_graphs_setting_overrides_the_default_budget() {
        let graph = Graph::new();
        assert_eq!(evict_beyond(&graph), EVICT_BEYOND);
        graph
            .apply_settings(&quiddity_core::Settings {
                evict_beyond: Some(7),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(evict_beyond(&graph), 7);
    }
    #[cfg(unix)]
    use std::os::unix::fs::symlink;

    /// The store of the graph in `dir`, for a device whose key is in `dir/keys`
    /// (so that two stores of one directory are one device).
    fn store_at(dir: impl AsRef<Path>) -> Store {
        let dir = dir.as_ref();
        Store::new(dir, Keyring::new(dir.join("keys")))
    }

    /// The store of the graph named `graph`, for a device whose key is in `keys`:
    /// a folder of its own, so that a test of what is made beside the graph's
    /// file doesn't find the device's key there.
    fn store_named(graph: impl Into<PathBuf>, keys: &Path) -> Store {
        Store::new(graph, Keyring::new(keys.join("keys")))
    }

    /// Makes the file what an earlier build made: layout 1 had no blobs, layouts
    /// 1 and 2 had no salt, layouts 1 to 3 had no node ID, layouts 1 to 4 had
    /// no record of unreferenced files, and none had the update log.
    fn as_layout(store: &Store, layout: i32) {
        let tables = match layout {
            1 => {
                "DROP TABLE update_log; DROP TABLE unreferenced; DROP TABLE node; DROP TABLE slot; DROP TABLE blob;"
            }
            2 => {
                "DROP TABLE update_log; DROP TABLE unreferenced; DROP TABLE node; DROP TABLE slot;"
            }
            3 => "DROP TABLE update_log; DROP TABLE unreferenced; DROP TABLE node;",
            4 => "DROP TABLE update_log; DROP TABLE unreferenced;",
            5 => "DROP TABLE update_log;",
            _ => panic!("no such earlier layout"),
        };
        store
            .connect()
            .unwrap()
            .execute_batch(&format!("{tables} PRAGMA user_version = {layout};"))
            .unwrap();
    }

    /// Runs `f` again while the file is busy. Processes starting together make it
    /// so for a moment, and `BUSY` is short in tests: what the tests of what they
    /// agree on check is that they agree and none finds the file damaged, not
    /// how long a lock is held.
    fn patiently<T>(mut f: impl FnMut() -> Result<T, StoreError>) -> T {
        let start = std::time::Instant::now();
        loop {
            match f() {
                Ok(value) => return value,
                Err(StoreError::Sqlite(rusqlite::Error::SqliteFailure(e, _)))
                    if e.code == rusqlite::ErrorCode::DatabaseBusy
                        && start.elapsed() < Duration::from_secs(30) =>
                {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => panic!("{e:?}"),
            }
        }
    }

    fn layout(store: &Store) -> i32 {
        store
            .connect()
            .unwrap()
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap()
    }

    /// A device on its own needs no history: once it has saved, what it
    /// stores is compacted, and records that it stored it.
    #[test]
    fn saving_records_the_device_and_compacts() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        let graph = store.init_blocking(false).unwrap();
        let id = store.key().unwrap().public().to_string();
        let block = graph.create_block(None, None, "").unwrap();
        for i in 0..300 {
            graph
                .set_text(block, &format!("draft {i} ").repeat(10))
                .unwrap();
            graph.commit();
        }
        store.write(&graph, true).unwrap();

        let saved: Vec<u8> = store
            .open()
            .unwrap()
            .query_row("SELECT data FROM snapshot", [], |r| r.get(0))
            .unwrap();
        assert!(saved.len() * 4 < graph.snapshot().unwrap().len());
        let loaded = store.load_blocking().unwrap();
        assert_eq!(loaded.text(block).unwrap(), graph.text(block).unwrap());
        assert_ne!(loaded.history_start(), Version::default());
        let devices = loaded.devices();
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].id, id);
    }

    /// Another device holds compaction back however long ago it was last
    /// heard of: only how far behind it falls lets it go, so a quiet graph
    /// waits for a device that has been away for a year.
    #[test]
    fn silent_devices_hold_compaction_back_however_long() {
        for days in [29, 400] {
            let tmp = tempfile::tempdir().unwrap();
            let store = store_at(tmp.path());
            let graph = store.init_blocking(false).unwrap();
            let seen = Timestamp::now() - SignedDuration::from_hours(24 * days);
            graph
                .vouch_for("silent", &Version::default(), seen)
                .unwrap();
            graph.create_block(None, None, "since").unwrap();
            graph.commit();
            store.write(&graph, true).unwrap();
            let start = store.load_blocking().unwrap().history_start();
            assert_eq!(start, Version::default(), "after {days} days");
        }
    }

    /// A device that is further behind than the graph's `evict_beyond` stops
    /// holding compaction back.
    #[test]
    fn a_device_too_far_behind_is_let_go() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        let graph = store.init_blocking(false).unwrap();
        graph
            .vouch_for("behind", &Version::default(), Timestamp::now())
            .unwrap();
        graph
            .apply_settings(&quiddity_core::Settings {
                evict_beyond: Some(1),
                ..Default::default()
            })
            .unwrap();
        for text in ["one", "two", "three"] {
            graph.create_block(None, None, text).unwrap();
            graph.commit();
        }
        store.write(&graph, true).unwrap();
        let start = store.load_blocking().unwrap().history_start();
        assert_ne!(start, Version::default());
    }

    /// A store that keeps history's contents compacts no further than the
    /// oldest commit that has no content recorded, so that it can still be
    /// written; once it has, compaction goes on past it.
    #[tokio::test]
    async fn compaction_stops_at_the_commits_that_have_no_content() {
        for (contents, kept) in [(Contents::Ignored, false), (Contents::Kept, true)] {
            let tmp = tempfile::tempdir().unwrap();
            let store = store_at(tmp.path()).with_contents(contents);
            let graph = store.init_blocking(false).unwrap();
            let block = graph.create_block(None, None, "one").unwrap();
            graph.commit();
            let node = graph.node_id();
            let cut = graph
                .cut_commits(node, quiddity_core::Session::Begins, Timestamp::now())
                .unwrap();
            for commit in &cut {
                graph.record_commit(commit).unwrap();
            }
            graph.set_text(block, "two").unwrap();
            graph.commit();
            let version = cut[0].version.clone();
            store.write(&graph, true).unwrap();
            let loaded = store.load_blocking().unwrap();
            assert_eq!(
                loaded.content_at(&version).is_ok(),
                kept,
                "{contents:?}: the commit can be rebuilt"
            );
            assert_ne!(loaded.history_start(), Version::default(), "{contents:?}");

            let blobs = crate::blobs::Blobs::open(tmp.path()).unwrap();
            for commit in &cut {
                let content = graph.content_at(&commit.version).unwrap();
                graph.record_content(commit.key, content.hash()).unwrap();
                blobs.put(content.manifest()).await.unwrap();
            }
            store.write(&graph, true).unwrap();
            assert_eq!(
                store.load_blocking().unwrap().content_at(&version).is_ok(),
                kept,
                "a manifest alone does not keep the chunks"
            );
            for commit in &cut {
                blobs
                    .put_content(&graph.content_at(&commit.version).unwrap())
                    .await
                    .unwrap();
            }
            store.write(&graph, true).unwrap();
            assert!(
                store.load_blocking().unwrap().content_at(&version).is_err(),
                "{contents:?} once its content is recorded"
            );
        }
    }

    /// Having something under a content's hashes isn't enough to compact past the
    /// commit: it has to be able to be read, or the changes that would rebuild
    /// it would go for nothing.
    #[tokio::test]
    async fn compaction_stops_at_a_content_that_cannot_be_read() {
        #[derive(Debug, PartialEq)]
        enum Spoilt {
            Nothing,
            Chunk,
            Manifest,
            Record,
        }
        for spoilt in [
            Spoilt::Nothing,
            Spoilt::Chunk,
            Spoilt::Manifest,
            Spoilt::Record,
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let store = store_at(tmp.path()).with_contents(Contents::Kept);
            let graph = store.init_blocking(false).unwrap();
            let block = graph.create_block(None, None, "one").unwrap();
            graph.create_block(None, None, "another").unwrap();
            graph.commit();
            let commit = graph
                .cut_commits(
                    graph.node_id(),
                    quiddity_core::Session::Begins,
                    Timestamp::now(),
                )
                .unwrap()
                .remove(0);
            graph.record_commit(&commit).unwrap();
            graph.set_text(block, "two").unwrap();
            graph.commit();

            let content = graph.content_at(&commit.version).unwrap();
            let blobs = crate::blobs::Blobs::open(tmp.path()).unwrap();
            blobs.put_content(&content).await.unwrap();
            let damage = |digest: Digest| {
                Connection::open(store.file())
                    .unwrap()
                    .execute(
                        "UPDATE blob SET data = zeroblob(length(data)) WHERE hash = ?1",
                        [digest.as_bytes()],
                    )
                    .unwrap()
            };
            let recorded = match spoilt {
                Spoilt::Nothing => content.hash(),
                Spoilt::Chunk => {
                    assert_eq!(damage(content.chunks()[1].hash()), 1);
                    content.hash()
                }
                Spoilt::Manifest => {
                    assert_eq!(damage(content.hash()), 1);
                    content.hash()
                }
                Spoilt::Record => {
                    let wrong = blobs.put("not a content").await.unwrap();
                    Digest::from_bytes(*wrong.as_bytes())
                }
            };
            graph.record_content(commit.key, recorded).unwrap();
            store.write(&graph, true).unwrap();
            assert_eq!(
                store
                    .load_blocking()
                    .unwrap()
                    .content_at(&commit.version)
                    .is_ok(),
                spoilt != Spoilt::Nothing,
                "{spoilt:?}"
            );
        }
    }

    /// A phone drops the changes behind a commit whose content isn't here if a
    /// desktop or server has it, and only then: not on another phone's word, nor
    /// on that of a device that hasn't said what it is, hasn't stored the commit
    /// or doesn't say it holds it, nor before its content is recorded. A desktop leaves it to nobody.
    #[test]
    fn a_phone_leaves_old_history_to_a_device_that_keeps_it() {
        use quiddity_core::AvailabilityTier::{Always, Mains, Phone};
        #[derive(Debug, PartialEq)]
        enum Content {
            Recorded,
            Unwritten,
        }
        #[derive(Debug, PartialEq)]
        enum Other {
            HasStored,
            IsBehind,
            HasNotSaid,
        }
        use Content::{Recorded, Unwritten};
        use Other::{HasNotSaid, HasStored, IsBehind};
        for (own, other, stored, content, dropped) in [
            (Phone, Some(Mains), HasStored, Recorded, true),
            (Phone, Some(Always), HasStored, Recorded, true),
            (Phone, Some(Mains), IsBehind, Recorded, false),
            (Phone, Some(Mains), HasNotSaid, Recorded, false),
            (Phone, Some(Mains), HasStored, Unwritten, false),
            (Phone, Some(Phone), HasStored, Recorded, false),
            (Phone, None, HasStored, Recorded, false),
            (Mains, Some(Always), HasStored, Recorded, false),
        ] {
            let case = format!("{own:?}, {other:?} {stored:?}, {content:?}");
            let tmp = tempfile::tempdir().unwrap();
            let store = store_at(tmp.path()).with_contents(Contents::Kept);
            let graph = store.init_blocking(false).unwrap();
            let id = store.key().unwrap().public().to_string();
            graph.record_tier(&id, own).unwrap();
            let before = graph.version();
            let block = graph.create_block(None, None, "one").unwrap();
            graph.commit();
            let cut = graph
                .cut_commits(
                    graph.node_id(),
                    quiddity_core::Session::Begins,
                    Timestamp::now(),
                )
                .unwrap();
            let commit = &cut[0];
            graph.record_commit(commit).unwrap();
            if content == Recorded {
                let hash = graph.content_at(&commit.version).unwrap().hash();
                graph.record_content(commit.key, hash).unwrap();
            }
            graph.set_text(block, "two").unwrap();
            graph.commit();
            let version = match stored {
                HasStored | HasNotSaid => graph.version(),
                IsBehind => before,
            };
            graph
                .record_stored_at("other", &version, Timestamp::now())
                .unwrap();
            if let Some(tier) = other {
                graph.record_tier("other", tier).unwrap();
            }
            if stored != HasNotSaid {
                let held = graph.version();
                graph.record_held("other", Some(&held)).unwrap();
            }
            // A device that is behind holds compaction back by itself, so ask
            // what the contents allow rather than what the save did.
            let keepers = history_blobs::keepers(&graph, &id);
            assert_eq!(
                history_blobs::kept_elsewhere(&graph.commits()[0], &keepers),
                dropped,
                "{case}"
            );
            store.write(&graph, true).unwrap();
            assert_eq!(
                store
                    .load_blocking()
                    .unwrap()
                    .content_at(&commit.version)
                    .is_err(),
                dropped,
                "{case}: the saved graph"
            );
        }
    }

    #[test]
    fn a_commit_recorded_after_the_scan_keeps_its_history() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path()).with_contents(Contents::Kept);
        let graph = store.init_blocking(false).unwrap();
        let block = graph.create_block(None, None, "one").unwrap();
        graph.commit();
        let cut = graph
            .cut_commits(
                graph.node_id(),
                quiddity_core::Session::Begins,
                Timestamp::now(),
            )
            .unwrap();
        let commit = &cut[0];
        graph.set_text(block, "two").unwrap();
        graph.commit();
        let scanned = graph.version();
        let id = store.key().unwrap().public().to_string();
        let at = graph
            .compaction_point_as(evict_beyond(&graph), &id, &scanned)
            .unwrap();
        let kept = local_content_point(
            &store.open().unwrap(),
            graph.commits(),
            at,
            &mut HashSet::new(),
        )
        .unwrap();
        graph.record_commit(commit).unwrap();

        let snapshot = snapshot_after_content_scan(&graph, &kept, &scanned).unwrap();
        let loaded = Graph::from_snapshot(&snapshot).unwrap();
        assert_eq!(loaded.commits(), vec![commit.clone()]);
        assert!(loaded.content_at(&commit.version).is_ok());
    }

    /// What a device says it has stored is only ever what is already on disk,
    /// so a save that fails can't leave the graph (and so other devices)
    /// believing in a version this device doesn't have.
    #[test]
    fn a_failed_save_claims_nothing_new() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        let graph = store.init_blocking(false).unwrap();
        let id = store.key().unwrap().public().to_string();
        let claim = |graph: &Graph| {
            graph
                .devices()
                .into_iter()
                .find(|d| d.id == id)
                .unwrap()
                .stored
        };
        let on_disk = store.load_blocking().unwrap().version();

        // Make the commit fail: another connection holds the write lock, which
        // readers don't, with write-ahead logging.
        let reader = Connection::open(store.file()).unwrap();
        reader
            .execute_batch("BEGIN IMMEDIATE; SELECT * FROM snapshot;")
            .unwrap();
        graph.create_block(None, None, "unsaved").unwrap();
        graph.commit();
        let edited = graph.version();
        store.save_blocking(&graph).unwrap_err();

        assert!(!claim(&graph).includes(&edited));
        assert_eq!(claim(&graph), on_disk);
        // And once the reader is done, the save goes through.
        drop(reader);
        store.save_blocking(&graph).unwrap();
        assert_eq!(store.load_blocking().unwrap().version(), graph.version());
    }

    #[test]
    fn a_save_leaves_nothing_to_add_until_the_graph_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        let graph = store.init_blocking(false).unwrap();
        store.save_blocking(&graph).unwrap();
        assert!(store.has_saved(&graph));
        graph.create_block(None, None, "new").unwrap();
        graph.commit();
        assert!(!store.has_saved(&graph));
    }

    /// A save records what the snapshot held before it, whether that was
    /// written by the previous save or found by `load`.
    #[test]
    fn a_save_records_what_the_file_held_before() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        let graph = store.init_blocking(false).unwrap();
        let id = store.key().unwrap().public().to_string();
        let claim = |graph: &Graph| {
            graph
                .devices()
                .into_iter()
                .find(|d| d.id == id)
                .unwrap()
                .stored
        };
        let first = store.load_blocking().unwrap().version();
        graph.create_block(None, None, "second").unwrap();
        graph.commit();
        store.save_blocking(&graph).unwrap();
        assert_eq!(claim(&graph), first);

        // A fresh handle that loads the file records what it found there. The
        // first lets go of the graph, which only one handle at a time edits.
        drop(store);
        let loaded = store_at(tmp.path());
        let graph = loaded.load_blocking().unwrap();
        let found = graph.version();
        graph.create_block(None, None, "third").unwrap();
        graph.commit();
        loaded.save_blocking(&graph).unwrap();
        assert_eq!(claim(&graph), found);
    }

    /// Each new snapshot leaves the one before it as the previous generation,
    /// and a snapshot that can't be decoded falls back to it.
    #[test]
    fn a_save_keeps_the_previous_snapshot() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        let graph = store.init_blocking(false).unwrap();
        let block = graph.create_block(None, None, "first").unwrap();
        graph.commit();
        store.write(&graph, true).unwrap();
        graph.set_text(block, "second").unwrap();
        graph.commit();
        store.write(&graph, true).unwrap();

        store
            .connect()
            .unwrap()
            .execute("UPDATE snapshot SET data = x'' WHERE id = 1", [])
            .unwrap();
        let loaded = store.load_blocking().unwrap();
        assert_eq!(loaded.text(block).unwrap(), "first");
    }

    /// A graph with a lot in it, and a save of a small edit to it: the save
    /// appends to the log and leaves the snapshot's bytes as they were, so that
    /// what is unchanged is not written again. Loading gives the edit.
    #[test]
    fn a_small_edit_is_appended_and_the_snapshot_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        let graph = store.init_blocking(false).unwrap();
        let first = graph.create_block(None, None, "first").unwrap();
        for i in 0..200 {
            graph
                .create_block(None, None, &format!("block {i} ").repeat(20))
                .unwrap();
        }
        graph.commit();
        store.write(&graph, true).unwrap();
        let rows = |sql: &str| -> i64 {
            store
                .connect()
                .unwrap()
                .query_row(sql, [], |r| r.get(0))
                .unwrap()
        };
        let base = || -> Vec<u8> {
            store
                .connect()
                .unwrap()
                .query_row("SELECT data FROM snapshot WHERE id = 1", [], |r| r.get(0))
                .unwrap()
        };
        let written = base();
        assert_eq!(rows("SELECT count(*) FROM update_log"), 0);

        for (i, text) in ["one", "two", "three"].into_iter().enumerate() {
            graph.set_text(first, text).unwrap();
            graph.commit();
            store.save_blocking(&graph).unwrap();
            assert_eq!(base(), written, "the snapshot is not rewritten");
            assert_eq!(
                rows("SELECT count(*) FROM update_log WHERE generation = 1"),
                i64::try_from(i).unwrap() + 1
            );
        }
        let loaded = store.load_blocking().unwrap();
        assert_eq!(loaded.text(first).unwrap(), "three");
        assert_eq!(loaded.version(), graph.version());
    }

    /// Once the log would rival the snapshot it is folded into a new one, and
    /// the snapshot and log it replaces are the previous generation, which is
    /// what loading falls back to if the new snapshot is bad.
    #[test]
    fn a_log_that_outgrows_the_snapshot_is_folded_into_a_new_one() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        let graph = store.init_blocking(false).unwrap();
        let block = graph.create_block(None, None, "first").unwrap();
        graph.commit();
        store.write(&graph, true).unwrap();
        graph.set_text(block, "second").unwrap();
        graph.commit();
        store.write(&graph, true).unwrap();
        // Appended to the log of the snapshot that holds "second".
        graph.create_block(None, None, "grown").unwrap();
        graph.set_text(block, "third").unwrap();
        graph.commit();
        let db = store.connect().unwrap();
        db.execute(
            "INSERT INTO update_log (generation, seq, data) VALUES (1, 1, ?1)",
            [graph
                .updates_since(&store.load_blocking().unwrap().version())
                .unwrap()],
        )
        .unwrap();
        assert_eq!(store.load_blocking().unwrap().text(block).unwrap(), "third");

        // A save that is larger than half the (small) snapshot folds.
        for i in 0..50 {
            graph
                .create_block(None, None, &format!("{i}").repeat(50))
                .unwrap();
        }
        graph.commit();
        store.save_blocking(&graph).unwrap();
        let log: i64 = db
            .query_row(
                "SELECT count(*) FROM update_log WHERE generation = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(log, 0, "folded");
        let previous: i64 = db
            .query_row(
                "SELECT count(*) FROM update_log WHERE generation = 2",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(previous, 1, "the old log goes with the old snapshot");
        assert_eq!(store.load_blocking().unwrap().version(), graph.version());

        db.execute("UPDATE snapshot SET data = x'' WHERE id = 1", [])
            .unwrap();
        assert_eq!(store.load_blocking().unwrap().text(block).unwrap(), "third");
    }

    /// However small its chunks, a log that has grown long is folded, because
    /// loading replays every chunk and that costs more than their size says.
    #[test]
    fn a_long_log_is_folded_however_small_its_chunks() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        let graph = store.init_blocking(false).unwrap();
        let block = graph.create_block(None, None, "first").unwrap();
        for i in 0..200 {
            graph
                .create_block(None, None, &format!("block {i} ").repeat(400))
                .unwrap();
        }
        graph.commit();
        store.write(&graph, true).unwrap();
        let db = store.connect().unwrap();
        let chunks = || -> i64 {
            db.query_row(
                "SELECT count(*) FROM update_log WHERE generation = 1",
                [],
                |r| r.get(0),
            )
            .unwrap()
        };
        for i in 0..MAX_LOG_CHUNKS {
            graph.set_text(block, &format!("edit {i}")).unwrap();
            graph.commit();
            store.save_blocking(&graph).unwrap();
            assert_eq!(chunks(), i + 1, "appended");
        }
        graph.set_text(block, "one more").unwrap();
        graph.commit();
        store.save_blocking(&graph).unwrap();
        assert_eq!(chunks(), 0, "folded");
        assert_eq!(
            store.load_blocking().unwrap().text(block).unwrap(),
            "one more"
        );
    }

    /// A chunk of the log that can't be applied is a bad generation, like a
    /// bad snapshot: loading falls back to the previous one.
    #[test]
    fn a_bad_log_chunk_falls_back_to_the_previous_generation() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        let graph = store.init_blocking(false).unwrap();
        let block = graph.create_block(None, None, "first").unwrap();
        for i in 0..200 {
            graph
                .create_block(None, None, &format!("block {i} ").repeat(20))
                .unwrap();
        }
        graph.commit();
        store.write(&graph, true).unwrap();
        store.write(&graph, true).unwrap();
        graph.set_text(block, "second").unwrap();
        graph.commit();
        store.save_blocking(&graph).unwrap();
        assert_eq!(
            store.load_blocking().unwrap().text(block).unwrap(),
            "second"
        );

        store
            .connect()
            .unwrap()
            .execute(
                "UPDATE update_log SET data = x'00' WHERE generation = 1",
                [],
            )
            .unwrap();
        assert_eq!(store.load_blocking().unwrap().text(block).unwrap(), "first");
    }

    /// A graph is edited by one store at a time (stores stand in for processes:
    /// the lock is the operating system's, which doesn't tell them apart), and
    /// a second says so at once, naming the graph, rather than waiting or
    /// carrying on. Reading takes no lock, and the lock goes with the holder.
    #[test]
    fn a_graph_is_edited_by_one_store_at_a_time() {
        let tmp = tempfile::tempdir().unwrap();
        let first = store_at(tmp.path());
        first.init_blocking(false).unwrap();
        first.load_blocking().unwrap();
        // The clone is the same holder: the save-on-change task has one.
        first.clone().load_blocking().unwrap();

        let second = store_at(tmp.path());
        assert!(matches!(second.load_blocking(), Err(StoreError::InUse(dir)) if dir == tmp.path()));
        second.load_to_read_blocking().unwrap();

        drop(first);
        second.load_blocking().unwrap();
    }

    /// Making a graph takes its lock too, from before looking for one, so a
    /// second process that is making one there doesn't write over the first's.
    #[test]
    fn a_graph_is_made_by_one_store_at_a_time() {
        let tmp = tempfile::tempdir().unwrap();
        let (first, second) = (store_at(tmp.path()), store_at(tmp.path()));
        // The first has asked for the key, so there is a file, and has the
        // lock, but no graph is in it yet.
        first.key().unwrap();
        first.lock().unwrap();
        assert!(matches!(
            second.init_blocking(false),
            Err(StoreError::InUse(_))
        ));
        let made = first.init_blocking(false).unwrap().graph_id();
        assert!(matches!(second.load_blocking(), Err(StoreError::InUse(_))));
        assert!(matches!(
            second.init_blocking(false),
            Err(StoreError::Exists(_))
        ));
        drop(first);
        assert_eq!(second.load_blocking().unwrap().graph_id(), made);
    }

    /// Looking at a graph writes nothing, even one that this device has never
    /// edited, and what is read isn't the replica that is edited.
    #[test]
    fn reading_a_graph_places_no_node_id() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        store.init_blocking(false).unwrap();
        let db = store.connect().unwrap();
        db.execute("DELETE FROM node", []).unwrap();
        let read = store.load_to_read_blocking().unwrap();
        let kept: i64 = db
            .query_row("SELECT COUNT(*) FROM node", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, 0);
        assert_ne!(read.node_id(), store.node_id().unwrap());
        assert_eq!(
            store.load_blocking().unwrap().node_id(),
            store.node_id().unwrap()
        );
    }

    /// Reading beside a process that saves gives the graph as it was at some
    /// save, and never a snapshot without the log that went with it.
    #[test]
    fn reading_beside_a_save_never_goes_back() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        let graph = store.init_blocking(false).unwrap();
        for i in 0..100 {
            graph
                .create_block(None, None, &format!("block {i}"))
                .unwrap();
        }
        store.write(&graph, true).unwrap();
        let done = AtomicBool::new(false);
        std::thread::scope(|threads| {
            threads.spawn(|| {
                for i in 0..200 {
                    graph.create_block(None, None, "more").unwrap();
                    patiently(|| store.write(&graph, i % 2 == 0));
                }
                done.store(true, Ordering::Relaxed);
            });
            let mut last = 0;
            while !done.load(Ordering::Relaxed) {
                let read = patiently(|| store.load_to_read_blocking()).roots().len();
                assert!(read >= last, "{read} after {last}");
                last = read;
            }
        });
    }

    /// A graph in use isn't set aside, and a path through a symlink is the
    /// same graph as the path it stands for.
    #[cfg(unix)]
    #[test]
    fn a_graph_in_use_is_not_set_aside_and_a_symlink_is_the_same_graph() {
        let tmp = tempfile::tempdir().unwrap();
        let (real, alias) = (tmp.path().join("real.quiddity"), tmp.path().join("alias"));
        let store = store_named(&real, tmp.path());
        store.init_blocking(false).unwrap();
        store.load_blocking().unwrap();
        symlink(&real, &alias).unwrap();

        let through = store_named(&alias, tmp.path());
        assert!(matches!(through.load_blocking(), Err(StoreError::InUse(_))));
        assert!(through.set_aside().is_err());
        assert!(real.exists(), "it was not moved");

        let (folder, link) = (tmp.path().join("folder"), tmp.path().join("link"));
        let inside = store_at(&folder);
        fs::create_dir(&folder).unwrap();
        inside.init_blocking(false).unwrap();
        inside.load_blocking().unwrap();
        symlink(&folder, &link).unwrap();
        assert!(matches!(
            store_at(&link).load_blocking(),
            Err(StoreError::InUse(_))
        ));
    }

    /// Only a file that isn't there is one yet to be made.
    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_resolved_has_no_real_name() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        assert_eq!(
            store.real_file().unwrap(),
            fs::canonicalize(tmp.path()).unwrap().join(FILE)
        );
        symlink(store.file(), store.file()).unwrap();
        assert!(store.real_file().is_err());
    }

    /// Setting a graph aside moves a symlink and not what it leads to, so the
    /// graph made in its place is another file, and is locked as one.
    #[cfg(unix)]
    #[test]
    fn a_graph_made_where_a_symlink_was_is_locked() {
        let tmp = tempfile::tempdir().unwrap();
        let (real, alias) = (
            tmp.path().join("real.quiddity"),
            tmp.path().join("alias.quiddity"),
        );
        let old = store_named(&real, tmp.path()).init_blocking(false).unwrap();
        symlink(&real, &alias).unwrap();
        let store = store_named(&alias, tmp.path());
        store.load_blocking().unwrap();
        store.set_aside().unwrap();
        let new = store.init_blocking(false).unwrap();
        assert_ne!(new.graph_id(), old.graph_id());

        let other = store_named(&alias, tmp.path());
        assert!(matches!(other.load_blocking(), Err(StoreError::InUse(_))));
        // The old graph is nobody's now.
        let left = store_named(&real, tmp.path()).load_blocking().unwrap();
        assert_eq!(left.graph_id(), old.graph_id());
    }

    /// A graph that isn't there is missing, not in use.
    #[test]
    fn loading_a_graph_that_is_not_there_is_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("nowhere");
        assert!(matches!(
            store_at(&dir).load_blocking(),
            Err(StoreError::Missing(_))
        ));
        assert!(!dir.exists());
    }

    /// A graph named by its file is locked by a file beside it, and two such
    /// graphs in one folder don't share it.
    #[test]
    fn graphs_named_by_their_files_have_locks_of_their_own() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = (tmp.path().join("a.quiddity"), tmp.path().join("b.quiddity"));
        let (a, b) = (store_named(&a, tmp.path()), store_named(&b, tmp.path()));
        a.init_blocking(false).unwrap();
        b.init_blocking(false).unwrap();
        a.load_blocking().unwrap();
        b.load_blocking().unwrap();
    }

    /// Several processes' saves each add to the log, none replacing another's.
    #[test]
    fn concurrent_saves_each_add_to_the_log() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        let graph = store.init_blocking(false).unwrap();
        for i in 0..200 {
            graph
                .create_block(None, None, &format!("block {i} ").repeat(20))
                .unwrap();
        }
        graph.commit();
        store.write(&graph, true).unwrap();
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    for _ in 0..5 {
                        patiently(|| store.save_blocking(&graph));
                    }
                });
            }
        });
        let seqs: Vec<i64> = store
            .connect()
            .unwrap()
            .prepare("SELECT seq FROM update_log WHERE generation = 1 ORDER BY seq")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(seqs, (1..=20).collect::<Vec<_>>());
        assert_eq!(store.load_blocking().unwrap().version(), graph.version());
    }

    /// Without a previous generation a bad snapshot is an error, not an
    /// empty graph.
    /// A save of the old graph that was on its way when it was replaced must
    /// not land on the new one.
    #[test]
    fn a_replaced_graph_is_saved_no_more() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        store.init_blocking(false).unwrap();
        let old = store.load_blocking().unwrap();
        old.create_block(None, None, "Old").unwrap();
        let saver = store.clone();

        let new = Graph::new();
        new.create_block(None, None, "New").unwrap();
        let renewed = store.replace(&new).unwrap();
        for store in [&store, &saver] {
            assert!(matches!(
                store.save_blocking(&old),
                Err(StoreError::Replaced)
            ));
        }
        new.create_block(None, None, "Newer").unwrap();
        renewed.save_blocking(&new).unwrap();
        // Loaded as the graph that was put there, under the lock already held.
        let loaded = renewed.load_blocking().unwrap();
        assert_eq!(loaded.version(), new.version());
        assert_eq!(loaded.node_id(), new.node_id());
    }

    #[test]
    fn a_bad_snapshot_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        store.init_blocking(false).unwrap();
        store
            .connect()
            .unwrap()
            .execute("UPDATE snapshot SET data = x'' WHERE id = 1", [])
            .unwrap();
        assert!(store.load_blocking().is_err());
    }

    /// Savers on separate threads don't trample each other.
    #[test]
    fn concurrent_saves_all_succeed() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        let graph = store.init_blocking(false).unwrap();
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    for _ in 0..10 {
                        store.save_blocking(&graph).unwrap();
                    }
                });
            }
        });
        store.load_blocking().unwrap();
    }

    /// A blank replica saves as it is, and doesn't record itself: that
    /// would be an edit made before it has joined.
    #[test]
    fn a_blank_replica_records_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        store.init_blocking(true).unwrap();
        assert_eq!(store.load_blocking().unwrap().version(), Version::default());
    }

    /// A directory with no graph says so, and where, rather than reporting
    /// a missing file.
    #[test]
    fn loading_where_there_is_no_graph_names_the_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let err = store_at(tmp.path()).load_blocking().unwrap_err();
        assert!(matches!(err, StoreError::Missing(_)), "{err:?}");
        let message = err.to_string();
        assert!(message.contains(&tmp.path().display().to_string()));
        assert!(message.contains("init"));
    }

    /// The key is made once and then kept, and a stored key of the wrong
    /// length is reported rather than replaced.
    #[test]
    fn the_endpoint_key_is_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        store.init_blocking(true).unwrap();
        let key = store.key().unwrap();
        assert_eq!(store.key().unwrap().public(), key.public());
        assert_eq!(store_at(tmp.path()).key().unwrap().public(), key.public());
    }

    /// The file holds the secret key, so nobody else may read it, nor the
    /// journal `SQLite` keeps beside it while saving.
    #[cfg(unix)]
    #[test]
    fn the_file_is_private_to_its_owner() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        store.init_blocking(false).unwrap();
        let mode = fs::metadata(store.file()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    /// The names of files, less the empty ones that are only there to be locked.
    fn without_lock(mut names: Vec<String>) -> Vec<String> {
        names.retain(|name| !name.contains(".lock"));
        names
    }

    /// Once nothing has the graph open, saving leaves one file and nothing
    /// else beside it but its lock: the write-ahead log is checkpointed away on
    /// close.
    #[test]
    fn a_saved_graph_is_one_file() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("graph");
        let store = Store::new(&dir, Keyring::new(tmp.path().join("keys")));
        let graph = store.init_blocking(false).unwrap();
        graph.create_block(None, None, "text").unwrap();
        graph.commit();
        store.save_blocking(&graph).unwrap();
        let names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(without_lock(names), [FILE]);
    }

    /// What is not a graph of ours is refused, whatever else it is: another
    /// application's database, a layout from the future, and one with
    /// triggers or tables we didn't make.
    #[test]
    fn a_file_that_is_not_ours_is_refused() {
        let cases: [(&str, &str); 6] = [
            ("another application", "PRAGMA application_id = 7"),
            ("a later layout", "PRAGMA user_version = 7"),
            (
                "a trigger",
                "CREATE TRIGGER t AFTER UPDATE ON snapshot BEGIN SELECT 1; END",
            ),
            ("an extra table", "CREATE TABLE extra (x)"),
            // The same number of tables, with the right names, but not ours.
            (
                "a redefined table",
                "DROP TABLE endpoint_key; CREATE TABLE endpoint_key (id INTEGER PRIMARY KEY, secret BLOB)",
            ),
            (
                "a view where a table was",
                "DROP TABLE endpoint_key; CREATE VIEW endpoint_key AS SELECT 1 AS id, 2 AS secret",
            ),
        ];
        for (what, sql) in cases {
            let tmp = tempfile::tempdir().unwrap();
            let store = store_at(tmp.path());
            store.init_blocking(false).unwrap();
            store.connect().unwrap().execute_batch(sql).unwrap();
            let err = store.load_blocking().unwrap_err();
            assert!(matches!(err, StoreError::Unreadable(..)), "{what}: {err:?}");
            assert!(store.save_blocking(&Graph::new()).is_err(), "{what}");
        }
    }

    /// A file that is not `SQLite` at all says so too.
    #[test]
    fn a_file_that_is_not_sqlite_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(
            tmp.path().join(FILE),
            b"not a database, but long enough to look like one",
        )
        .unwrap();
        assert!(store_at(tmp.path()).load_blocking().is_err());
    }

    /// Setting a graph aside keeps every byte, and leaves nothing to load,
    /// and the device keeps its identity.
    #[test]
    fn setting_aside_keeps_the_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        assert!(store.set_aside().unwrap().is_empty());

        let graph = store.init_blocking(false).unwrap();
        store.save_blocking(&graph).unwrap();
        let key = store.key().unwrap();
        let before = fs::read(store.file()).unwrap();
        let moved = store.set_aside().unwrap();

        assert_eq!(moved.len(), 1);
        assert_eq!(fs::read(&moved[0]).unwrap(), before);
        assert!(matches!(
            store.load_blocking().unwrap_err(),
            StoreError::Missing(_)
        ));
        // The device's identity isn't part of the graph that was set aside.
        assert_eq!(store.key().unwrap().public(), key.public());

        // What the old file held says nothing about the new one: a graph
        // started now has stored nothing yet.
        let fresh = store.init_blocking(false).unwrap();
        let id = store.key().unwrap().public().to_string();
        let own = fresh.devices().into_iter().find(|d| d.id == id).unwrap();
        assert_eq!(own.stored, Version::default());
    }

    /// A file too damaged to read is set aside as it is, with its journal (or
    /// the next file of that name would have it rolled back into it), and the
    /// device starts again with a graph and an identity of its own.
    #[test]
    fn a_damaged_file_is_set_aside_whole() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        fs::write(
            store.file(),
            b"not a database, and long enough to look like one",
        )
        .unwrap();
        assert!(store.load_blocking().is_err());
        assert!(matches!(
            store.init_blocking(false),
            Err(StoreError::Exists(_))
        ));
        // Opening the file for real is SQLite's to do as it likes with a
        // journal, so the journal is put there after.
        fs::write(tmp.path().join(format!("{FILE}-journal")), b"a hot journal").unwrap();
        fs::write(tmp.path().join(format!("{FILE}.picks")), b"some picks").unwrap();

        let moved = store.set_aside().unwrap();
        assert_eq!(moved.len(), 1);
        assert_eq!(
            fs::read(&moved[0]).unwrap(),
            b"not a database, and long enough to look like one"
        );
        let journal = format!("{}-journal", moved[0].display());
        assert_eq!(fs::read(journal).unwrap(), b"a hot journal");
        assert!(!tmp.path().join(format!("{FILE}-journal")).exists());
        // Nor do the new graph's devices hear what was picked in the old one.
        let picks = format!("{}.picks", moved[0].display());
        assert_eq!(fs::read(picks).unwrap(), b"some picks");
        assert!(!tmp.path().join(format!("{FILE}.picks")).exists());

        store.init_blocking(false).unwrap();
        store.load_blocking().unwrap();
    }

    /// The device's ID can be asked for before there is a graph, and is the
    /// same one afterwards.
    #[test]
    fn a_key_asked_for_first_is_kept_by_init() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        let key = store.key().unwrap();
        assert!(matches!(
            store.load_blocking().unwrap_err(),
            StoreError::Missing(_)
        ));
        store.init_blocking(false).unwrap();
        assert_eq!(store.key().unwrap().public(), key.public());
    }

    /// Two processes asking for the key of a new device at once agree on it.
    #[test]
    fn simultaneous_first_uses_agree_on_the_key() {
        for _ in 0..8 {
            let tmp = tempfile::tempdir().unwrap();
            let keys: Vec<_> = std::thread::scope(|s| {
                let handles: Vec<_> = (0..4)
                    .map(|_| s.spawn(|| store_at(tmp.path()).key().unwrap().to_bytes()))
                    .collect();
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });
            assert!(keys.windows(2).all(|pair| pair[0] == pair[1]));
        }
    }

    /// A file of an earlier layout, which lacked the tables added since, is
    /// upgraded in place: what it held is kept and it gains the tables, however
    /// many layouts behind it was.
    #[test]
    fn an_older_layout_gains_the_tables_it_lacks() {
        for layout in 1..=5 {
            let tmp = tempfile::tempdir().unwrap();
            let store = store_at(tmp.path());
            let graph = store.init_blocking(false).unwrap();
            let block = graph.create_block(None, None, "kept").unwrap();
            graph.commit();
            store.write(&graph, true).unwrap();
            as_layout(&store, layout);

            assert_eq!(store.load_blocking().unwrap().text(block).unwrap(), "kept");
            let db = store.connection().unwrap();
            let now: i32 = db
                .pragma_query_value(None, "user_version", |r| r.get(0))
                .unwrap();
            assert_eq!(now, LAYOUT, "from layout {layout}");
            db.execute(
                "INSERT INTO blob (hash, size, outboard, data) VALUES (zeroblob(32), 1, x'', x'00')",
                [],
            )
            .unwrap();
            db.execute(
                "INSERT INTO unreferenced (hash, seen, version) VALUES (zeroblob(32), 1, x'')",
                [],
            )
            .unwrap();
            assert!(salt_in(&db).is_ok(), "from layout {layout}");
        }
    }

    /// A graph can be named by its file, which is then the one file there is,
    /// made with whatever folders lead to it.
    #[test]
    fn a_graph_can_be_named_by_its_file() {
        let tmp = tempfile::tempdir().unwrap();
        let keys = tempfile::tempdir().unwrap();
        let file = tmp.path().join("deeper/still/notes.quiddity");
        let store = store_named(&file, keys.path());
        let graph = store.init_blocking(false).unwrap();
        let key = store.key().unwrap();
        store.save_blocking(&graph).unwrap();

        let beside: Vec<_> = fs::read_dir(file.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(without_lock(beside), ["notes.quiddity"]);
        assert!(matches!(
            store.init_blocking(false),
            Err(StoreError::Exists(_))
        ));
        drop(store);
        let again = store_named(&file, keys.path());
        assert_eq!(again.load_blocking().unwrap().version(), graph.version());
        assert_eq!(again.key().unwrap().public(), key.public());
    }

    /// A graph that exists as a file is that file, whatever it is called, so
    /// that a copy can be renamed; and a directory is a directory, whatever it
    /// is called, so a path that has always named one still does.
    #[test]
    fn the_name_of_what_exists_decides_what_it_is() {
        let tmp = tempfile::tempdir().unwrap();
        let keys = tempfile::tempdir().unwrap();
        let original = tmp.path().join("graph.quiddity");
        let graph = store_named(&original, keys.path())
            .init_blocking(false)
            .unwrap();
        let renamed = tmp.path().join("my notes");
        fs::rename(&original, &renamed).unwrap();
        assert_eq!(
            store_named(&renamed, keys.path())
                .load_blocking()
                .unwrap()
                .version(),
            graph.version()
        );

        let odd = tmp.path().join("odd.quiddity");
        fs::create_dir(&odd).unwrap();
        store_named(&odd, keys.path()).init_blocking(false).unwrap();
        assert!(odd.join("graph.quiddity").is_file());
    }

    /// Where the file is made and what is made beside it follow the file, and a
    /// bare file name is in the current folder.
    #[test]
    fn the_folder_is_where_the_file_is() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(Store::file_only(tmp.path()).folder(), tmp.path());
        let file = tmp.path().join("a.quiddity");
        assert_eq!(Store::file_only(&file).folder(), tmp.path());
        assert_eq!(Store::file_only("g.quiddity").folder(), PathBuf::from("."));
    }

    /// A graph from before there was one file isn't read, or passed over as if
    /// there were none, or hidden by a new one. A graph named by its file is
    /// not in a directory of that layout, whatever is beside it.
    #[test]
    fn a_graph_of_the_old_layout_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join(OLD_SNAPSHOT);
        fs::write(&old, b"a graph").unwrap();
        let store = store_at(tmp.path());
        assert!(matches!(
            store.load_blocking(),
            Err(StoreError::OldLayout(_))
        ));
        assert!(matches!(
            store.init_blocking(false),
            Err(StoreError::OldLayout(_))
        ));
        assert!(!store.file().exists());

        let keys = tempfile::tempdir().unwrap();
        let beside = store_named(tmp.path().join("mine.quiddity"), keys.path());
        assert!(matches!(
            beside.load_blocking(),
            Err(StoreError::Missing(_))
        ));
        beside.init_blocking(false).unwrap();
        assert_eq!(fs::read(&old).unwrap(), b"a graph");
        beside.set_aside().unwrap();
        assert!(old.exists());
    }

    /// Someone who chooses to start again where such a graph is can, as the
    /// same device, and the old files are all kept.
    #[test]
    fn a_graph_of_the_old_layout_is_set_aside_whole() {
        let tmp = tempfile::tempdir().unwrap();
        let key = SecretKey::generate();
        fs::write(tmp.path().join(OLD_SNAPSHOT), b"a graph").unwrap();
        fs::write(tmp.path().join(OLD_KEY), key.to_bytes()).unwrap();
        fs::create_dir(tmp.path().join("blobs")).unwrap();
        let store = store_at(tmp.path());

        let moved = store.set_aside().unwrap();
        let names: Vec<_> = moved
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap())
            .map(|name| name.split_once(".damaged-").unwrap().0)
            .collect();
        assert_eq!(names, [OLD_KEY, "blobs", OLD_SNAPSHOT]);
        assert_eq!(fs::read(&moved[2]).unwrap(), b"a graph");

        store.init_blocking(false).unwrap();
        assert_eq!(store.key().unwrap().public(), key.public());
    }

    /// Setting a graph aside names what it moves for the file, beside it.
    #[test]
    fn a_graph_named_by_its_file_is_set_aside_beside_it() {
        let tmp = tempfile::tempdir().unwrap();
        let keys = tempfile::tempdir().unwrap();
        let store = store_named(tmp.path().join("mine.quiddity"), keys.path());
        store.init_blocking(false).unwrap();
        let moved = store.set_aside().unwrap();
        assert_eq!(moved.len(), 1);
        let name = moved[0].file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("mine.quiddity.damaged-"), "{name}");
        assert_eq!(moved[0].parent().unwrap(), tmp.path());
        store.init_blocking(false).unwrap();
    }

    /// Making a graph where one is already refuses.
    #[test]
    fn init_does_not_replace_a_graph() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        store.init_blocking(false).unwrap();
        assert!(matches!(
            store.init_blocking(false),
            Err(StoreError::Exists(_))
        ));
    }

    /// What each way of getting a key gives: the derived key is exactly what
    /// the device's key and the file's salt say, and nothing of it is kept in
    /// the file.
    #[test]
    fn a_new_graphs_key_is_derived_from_the_device_key_and_the_files_salt() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        store.init_blocking(false).unwrap();
        let key = store.key().unwrap();

        let db = store.connect().unwrap();
        let held: i64 = db
            .query_row("SELECT count(*) FROM endpoint_key", [], |r| r.get(0))
            .unwrap();
        assert_eq!(held, 0, "no key of its own");
        let salt = salt_in(&db).unwrap();
        let device = store.keyring.key().unwrap();
        assert_eq!(
            key.to_bytes(),
            *device.endpoint_seed(&salt),
            "it is what the device key and the salt say"
        );
        assert_ne!(key.to_bytes(), salt.to_bytes().repeat(2)[..32]);

        // And neither it nor the device's key is in the file.
        store.save_blocking(&Graph::new()).unwrap();
        let file = fs::read(store.file()).unwrap();
        let contains = |needle: &[u8]| file.windows(needle.len()).any(|w| w == needle);
        assert!(
            !contains(&key.to_bytes()),
            "the endpoint key is in the file"
        );
        assert!(contains(&salt.to_bytes()), "the salt is");
        assert!(!contains(device.to_token().as_bytes()));
        assert_eq!(
            store.key().unwrap().to_bytes(),
            key.to_bytes(),
            "and is stable"
        );
    }

    /// Each graph a device holds is a device of its own, and a file taken to
    /// another device is another device: neither copies the one that made it.
    #[test]
    fn graphs_are_devices_of_their_own_and_a_copy_on_another_device_is_another() {
        let tmp = tempfile::tempdir().unwrap();
        let keys = Keyring::new(tmp.path().join("keys"));
        let at = |name: &str, keys: &Keyring| Store::new(tmp.path().join(name), keys.clone());

        let (one, two) = (at("one", &keys), at("two", &keys));
        one.init_blocking(false).unwrap();
        two.init_blocking(false).unwrap();
        assert_ne!(one.key().unwrap().public(), two.key().unwrap().public());

        // The file copied beside it, for the same device: the same device,
        // which is what the map of where graphs are exists to notice.
        let copy = at("copy", &keys);
        fs::create_dir_all(copy.dir()).unwrap();
        fs::copy(one.file(), copy.file()).unwrap();
        assert_eq!(copy.key().unwrap().public(), one.key().unwrap().public());

        // The file copied to a device with another key: another device.
        let elsewhere = at("elsewhere", &Keyring::new(tmp.path().join("other keys")));
        fs::create_dir_all(elsewhere.dir()).unwrap();
        fs::copy(one.file(), elsewhere.file()).unwrap();
        assert_ne!(
            elsewhere.key().unwrap().public(),
            one.key().unwrap().public()
        );
    }

    /// The device's key is shared by every graph, and made once.
    #[test]
    fn every_graph_on_a_device_uses_its_one_key() {
        let tmp = tempfile::tempdir().unwrap();
        let keys = Keyring::new(tmp.path().join("keys"));
        for name in ["a", "b", "c"] {
            let store = Store::new(tmp.path().join(name), keys.clone());
            store.init_blocking(false).unwrap();
            store.key().unwrap();
        }
        let mut names: Vec<_> = fs::read_dir(keys.dir())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["device.key", "places.sqlite3"],
            "one key, and the table"
        );
    }

    /// The file's own salts differ, or the graphs would be one device.
    #[test]
    fn each_file_has_a_salt_of_its_own() {
        let tmp = tempfile::tempdir().unwrap();
        let salts: Vec<_> = (0..8)
            .map(|i| {
                let store = store_at(tmp.path().join(format!("g{i}")));
                store.init_blocking(false).unwrap();
                salt_in(&store.connect().unwrap()).unwrap().to_bytes()
            })
            .collect();
        let distinct: HashSet<_> = salts.iter().collect();
        assert_eq!(distinct.len(), salts.len());
        assert!(salts.iter().all(|s| s != &[0; 16]));
    }

    /// A graph made before the device's key was kept apart (layout 1 or 2) keeps
    /// its own key, and so its device ID, and doesn't ask for the device's to say
    /// what it is: it is only given a salt. (Loading it does ask, for what the
    /// replica edits as.)
    #[test]
    fn a_file_of_an_earlier_layout_keeps_its_key_and_gains_a_salt() {
        for old in [1, 2, 3, 4, 5] {
            let tmp = tempfile::tempdir().unwrap();
            let store = store_at(tmp.path());
            let graph = Graph::new();
            let block = graph.create_block(None, None, "kept").unwrap();
            graph.commit();
            // Made by another device, so that this one's key is not made on the way.
            let maker = Store::new(tmp.path(), Keyring::new(tmp.path().join("maker's keys")));
            maker.init_blocking(false).unwrap();
            maker.write(&graph, true).unwrap();
            drop(maker);
            // Make the file what the last build made: no salt, and its own key.
            as_layout(&store, old);
            let own = SecretKey::generate();
            store
                .connect()
                .unwrap()
                .execute(
                    "INSERT INTO endpoint_key (id, secret) VALUES (1, ?1)",
                    params![own.to_bytes().as_slice()],
                )
                .unwrap();
            assert_eq!(layout(&store), old);

            assert_eq!(store.key().unwrap().public(), own.public(), "layout {old}");
            assert_eq!(layout(&store), LAYOUT);
            assert!(salt_in(&store.connect().unwrap()).is_ok());
            assert!(
                !store.keyring.dir().exists(),
                "the device's key was not asked for"
            );
            // Loading it does ask: what the replica edits as is tied to the device.
            assert_eq!(store.load_blocking().unwrap().text(block).unwrap(), "kept");
            assert!(store.keyring.dir().exists());
            // And a blob can be kept in it, which layout 1 couldn't.
            store
                .connect()
                .unwrap()
                .execute(
                    "INSERT INTO blob (hash, size, outboard, data) VALUES (zeroblob(32), 1, x'', x'00')",
                    [],
                )
                .unwrap();
        }
    }

    /// A file of layout 3 has a salt already, which it keeps: the key a graph
    /// derived from it is the same after.
    #[test]
    fn a_file_of_layout_3_keeps_its_salt() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        store.init_blocking(false).unwrap();
        let (key, salt) = (
            store.key().unwrap().public(),
            salt_in(&store.connect().unwrap()).unwrap(),
        );
        as_layout(&store, 3);
        assert_eq!(store.key().unwrap().public(), key);
        assert_eq!(layout(&store), LAYOUT);
        assert_eq!(salt_in(&store.connect().unwrap()).unwrap(), salt);
        assert!(store.load_blocking().is_ok());
    }

    /// Opening a file of an earlier layout from several threads at once: the
    /// check that it is exactly that layout is made under the lock, so whoever
    /// is second finds it converted and not damaged. (It was made before the
    /// lock, and failed about one time in twelve under load.) Done over and over,
    /// since it is a race.
    #[test]
    fn an_earlier_layout_is_converted_once_however_many_open_it() {
        for round in 0..20 {
            for old in [1, 2, 3, 4, 5] {
                let tmp = tempfile::tempdir().unwrap();
                let store = store_at(tmp.path());
                store.init_blocking(false).unwrap();
                as_layout(&store, old);
                let salts: Vec<_> = std::thread::scope(|s| {
                    (0..6)
                        .map(|_| {
                            s.spawn(|| {
                                let store = store_at(tmp.path());
                                let db = patiently(|| store.open());
                                salt_in(&db).unwrap().to_bytes()
                            })
                        })
                        .collect::<Vec<_>>()
                        .into_iter()
                        .map(|t| t.join().unwrap())
                        .collect()
                });
                assert!(
                    salts.windows(2).all(|w| w[0] == w[1]),
                    "round {round}, layout {old}: {salts:?}"
                );
                assert_eq!(layout(&store), LAYOUT);
            }
        }
    }

    /// A process that read the layout before another converted the file finds
    /// it converted when it takes the lock, and carries on: the race above,
    /// made to happen every time.
    #[test]
    fn a_stale_reading_of_the_layout_is_not_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        store.init_blocking(false).unwrap();
        as_layout(&store, 1);
        let mut late = store.connect().unwrap();
        // Another process converts the file; this one is about to as well.
        store.open().unwrap();
        assert_eq!(layout(&store), LAYOUT);
        let salt = salt_in(&store.connect().unwrap()).unwrap();
        store.upgrade(&mut late).unwrap();
        assert_eq!(
            salt_in(&store.connect().unwrap()).unwrap(),
            salt,
            "not done twice"
        );
    }

    /// An earlier layout is only converted if it is exactly that layout.
    #[test]
    fn an_earlier_layout_with_more_in_it_is_refused_and_left_alone() {
        for old in [1, 2, 3, 4, 5] {
            let tmp = tempfile::tempdir().unwrap();
            let store = store_at(tmp.path());
            store.init_blocking(false).unwrap();
            as_layout(&store, old);
            store
                .connect()
                .unwrap()
                .execute_batch("CREATE TABLE extra (x)")
                .unwrap();
            assert!(matches!(
                store.load_blocking().unwrap_err(),
                StoreError::Unreadable(..)
            ));
            assert_eq!(layout(&store), old, "not converted");
        }
    }

    /// A key that can't be read is reported before anything is written, and
    /// the graph is as it was.
    #[test]
    fn saving_without_a_usable_device_key_changes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        let graph = store.init_blocking(false).unwrap();
        graph.create_block(None, None, "before").unwrap();
        graph.commit();
        store.save_blocking(&graph).unwrap();
        let before = fs::read(store.file()).unwrap();

        fs::write(store.keyring.dir().join("device.key"), "damaged\n").unwrap();
        graph.create_block(None, None, "after").unwrap();
        graph.commit();
        assert!(matches!(
            store.save_blocking(&graph).unwrap_err(),
            StoreError::DeviceKey(..)
        ));
        assert!(matches!(
            store.key().unwrap_err(),
            StoreError::DeviceKey(..)
        ));
        assert_eq!(fs::read(store.file()).unwrap(), before);
    }

    /// The replica that is kept is one node, however often the graph is opened:
    /// opening a graph a hundred times doesn't add a hundred peers to it.
    #[test]
    fn a_replica_edits_as_one_node_however_often_it_is_opened() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        let graph = store.init_blocking(false).unwrap();
        let node = store.node_id().unwrap();
        assert_eq!(graph.node_id(), node);
        for i in 0..5 {
            let graph = store.load_blocking().unwrap();
            assert_eq!(graph.node_id(), node);
            graph
                .create_block(None, None, &format!("round {i}"))
                .unwrap();
            graph.commit();
            store.save_blocking(&graph).unwrap();
        }
        let graph = store.load_blocking().unwrap();
        assert_eq!(graph.version().nodes(), [node], "one peer, not six");
        assert_eq!(graph.roots().len(), 5);
        assert_eq!(store.node_id().unwrap(), node);
    }

    #[test]
    fn a_blank_replica_edits_as_its_node_too() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        let graph = store.init_blocking(true).unwrap();
        assert_eq!(graph.node_id(), store.node_id().unwrap());
        assert_eq!(graph.version().nodes(), []);
    }

    /// The node ID is what loading applies, from either generation.
    #[test]
    fn loading_from_the_previous_generation_applies_it_too() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        let graph = store.init_blocking(false).unwrap();
        graph.create_block(None, None, "x").unwrap();
        graph.commit();
        store.write(&graph, true).unwrap();
        store.write(&graph, true).unwrap();
        store
            .connect()
            .unwrap()
            .execute("UPDATE snapshot SET data = X'00' WHERE id = 1", [])
            .unwrap();
        let loaded = store.load_blocking().unwrap();
        assert_eq!(loaded.node_id(), store.node_id().unwrap());
    }

    /// A file taken to another device is not that device's replica: it gets a
    /// node ID of its own, and keeps it, while what the first device wrote
    /// under its own stays.
    #[test]
    fn a_graph_taken_to_another_device_gets_a_node_id_of_its_own() {
        let tmp = tempfile::tempdir().unwrap();
        let (first, second) = (tmp.path().join("first"), tmp.path().join("second"));
        let on_first = Store::new(&first, Keyring::new(tmp.path().join("keys 1")));
        let graph = on_first.init_blocking(false).unwrap();
        graph.create_block(None, None, "from the first").unwrap();
        graph.commit();
        on_first.save_blocking(&graph).unwrap();
        let original = on_first.node_id().unwrap();

        fs::create_dir_all(&second).unwrap();
        fs::copy(on_first.file(), second.join(FILE)).unwrap();
        let on_second = Store::new(&second, Keyring::new(tmp.path().join("keys 2")));
        let moved = on_second.node_id().unwrap();
        assert_ne!(moved, original);
        assert_eq!(on_second.node_id().unwrap(), moved, "and it keeps it");
        assert_eq!(
            on_first.node_id().unwrap(),
            original,
            "the first is as it was"
        );

        let graph = on_second.load_blocking().unwrap();
        assert_eq!(graph.node_id(), moved);
        graph.create_block(None, None, "from the second").unwrap();
        graph.commit();
        assert_eq!(graph.version().nodes().len(), 2);
        assert!(graph.version().nodes().contains(&original));
        assert!(graph.version().nodes().contains(&moved));
    }

    /// The file alone can't tell a copy beside the original from the original:
    /// it holds the same sealed ID, which opens with the same mask. What can is
    /// the table of where this device has seen each node.
    #[test]
    fn the_file_of_a_copy_on_the_same_device_holds_the_same_sealed_id() {
        let tmp = tempfile::tempdir().unwrap();
        let keys = Keyring::new(tmp.path().join("keys"));
        let one = Store::new(tmp.path().join("one"), keys.clone());
        one.init_blocking(false).unwrap();
        let copy = Store::new(tmp.path().join("copy"), keys);
        fs::create_dir_all(copy.dir()).unwrap();
        fs::copy(one.file(), copy.file()).unwrap();
        let sealed = |store: &Store| -> Vec<u8> {
            store
                .connect()
                .unwrap()
                .query_row("SELECT sealed FROM node WHERE id = 1", [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(sealed(&copy), sealed(&one));
        assert_eq!(copy.peek_node_id(), one.peek_node_id());
        assert!(matches!(one.peek_node_id(), Peek::Holds(_)));
    }

    /// What is in the file is the sealed form: the ID isn't in it as it is.
    #[test]
    fn the_node_id_is_kept_sealed() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        store.init_blocking(false).unwrap();
        let node = store.node_id().unwrap();
        let stored: Vec<u8> = store
            .connect()
            .unwrap()
            .query_row("SELECT sealed FROM node WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(stored.len(), 12);
        assert!(!stored.windows(8).any(|w| w == node.get().to_be_bytes()));
        let mask = store
            .keyring
            .key()
            .unwrap()
            .node_mask(&salt_in(&store.connect().unwrap()).unwrap());
        assert_eq!(
            SealedNodeId::from_bytes(stored.try_into().unwrap()).open(&mask),
            Some(node)
        );
    }

    /// A stored value that doesn't open, however it came to be, is not a node
    /// ID to edit as.
    #[test]
    fn a_damaged_node_id_is_replaced_once() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        store.init_blocking(false).unwrap();
        let before = store.node_id().unwrap();
        store
            .connect()
            .unwrap()
            .execute(
                "UPDATE node SET sealed = X'000102030405060708090a0b' WHERE id = 1",
                [],
            )
            .unwrap();
        let after = store.node_id().unwrap();
        assert_ne!(after, before);
        assert_eq!(store.node_id().unwrap(), after);
    }

    /// Processes asking for it together agree on one.
    #[test]
    fn processes_asking_together_agree_on_a_node_id() {
        let tmp = tempfile::tempdir().unwrap();
        store_at(tmp.path()).init_blocking(false).unwrap();
        store_at(tmp.path())
            .connect()
            .unwrap()
            .execute("DELETE FROM node", [])
            .unwrap();
        let ids: Vec<_> = std::thread::scope(|s| {
            (0..6)
                .map(|_| s.spawn(|| patiently(|| store_at(tmp.path()).node_id())))
                .collect::<Vec<_>>()
                .into_iter()
                .map(|t| t.join().unwrap())
                .collect()
        });
        assert!(ids.windows(2).all(|w| w[0] == w[1]), "{ids:?}");
    }

    /// A graph made before has one too: it needs the device's key for it, and
    /// still keeps its own endpoint key.
    #[test]
    fn a_graph_with_its_own_endpoint_key_has_a_node_id() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        store.init_blocking(false).unwrap();
        let own = SecretKey::generate();
        store
            .connect()
            .unwrap()
            .execute(
                "INSERT INTO endpoint_key (id, secret) VALUES (1, ?1)",
                params![own.to_bytes().as_slice()],
            )
            .unwrap();
        let node = store.node_id().unwrap();
        assert_eq!(store.load_blocking().unwrap().node_id(), node);
        assert_eq!(store.key().unwrap().public(), own.public());
    }

    /// Real directories on one device: the key and the table of places are
    /// shared, each graph is a directory under `tmp`.
    struct Device {
        tmp: tempfile::TempDir,
    }

    impl Device {
        fn new() -> Self {
            Self {
                tmp: tempfile::tempdir().unwrap(),
            }
        }

        fn keys(&self) -> Keyring {
            Keyring::new(self.tmp.path().join("keys"))
        }

        fn graph(&self, name: &str) -> Store {
            Store::new(self.tmp.path().join(name), self.keys())
        }

        fn places(&self) -> Places {
            Places::new(self.keys().dir())
        }

        /// `from`'s graph copied to `to`, as a person or a backup would.
        fn copy(&self, from: &Store, to: &str) -> Store {
            let copy = self.graph(to);
            fs::create_dir_all(copy.dir()).unwrap();
            fs::copy(from.file(), copy.file()).unwrap();
            copy
        }

        #[expect(clippy::unused_self, reason = "reads as the device's view of a store")]
        fn canonical(&self, store: &Store) -> PathBuf {
            fs::canonicalize(store.dir()).unwrap()
        }
    }

    fn edit(store: &Store, text: &str) -> Graph {
        let graph = store.load_blocking().unwrap();
        graph.create_block(None, None, text).unwrap();
        graph.commit();
        store.save_blocking(&graph).unwrap();
        graph
    }

    /// The case this exists for. Before, the copy and the original would have
    /// edited as one node.
    #[test]
    fn a_copy_beside_the_original_edits_as_another_node() {
        let device = Device::new();
        let original = device.graph("original");
        original.init_blocking(false).unwrap();
        edit(&original, "before the copy");
        let node = original.node_id().unwrap();
        assert_eq!(
            device.places().lookup(node).unwrap(),
            Some(device.canonical(&original))
        );

        let copy = device.copy(&original, "copy");
        let forked = copy.node_id().unwrap();
        assert_ne!(forked, node, "the copy is not the original's node");
        assert_eq!(original.node_id().unwrap(), node, "and the original is");
        assert_eq!(copy.node_id().unwrap(), forked, "the copy keeps its own");
        assert_eq!(
            device.places().lookup(node).unwrap(),
            Some(device.canonical(&original))
        );
        assert_eq!(
            device.places().lookup(forked).unwrap(),
            Some(device.canonical(&copy))
        );

        // Both go on editing, and then meet: nothing is lost or confused,
        // because no two edits share an ID.
        let (a, b) = (
            edit(&original, "in the original"),
            edit(&copy, "in the copy"),
        );
        assert_eq!(a.node_id(), node);
        assert_eq!(b.node_id(), forked);
        a.import(&b.updates_since(&a.version()).unwrap()).unwrap();
        b.import(&a.updates_since(&b.version()).unwrap()).unwrap();
        let texts = |g: &Graph| {
            let mut t: Vec<_> = g.roots().into_iter().map(|r| g.text(r).unwrap()).collect();
            t.sort();
            t
        };
        assert_eq!(texts(&a), texts(&b));
        assert_eq!(texts(&a).len(), 3);
    }

    /// A graph named by its file is copied by copying the file, which is the
    /// common way to copy one, so a copy is noticed there too.
    #[test]
    fn a_copy_of_a_graph_named_by_its_file_edits_as_another_node() {
        let device = Device::new();
        let named = |name: &str| device.graph(&format!("{name}.quiddity"));
        let original = named("original");
        original.init_blocking(false).unwrap();
        let node = original.node_id().unwrap();
        assert!(original.file().is_file(), "named by its file");

        let copy = named("copy");
        fs::copy(original.file(), copy.file()).unwrap();
        let forked = copy.node_id().unwrap();
        assert_ne!(forked, node, "the copy is not the original's node");
        assert_eq!(original.node_id().unwrap(), node, "and the original is");
        assert_eq!(copy.node_id().unwrap(), forked, "the copy keeps its own");
    }

    #[test]
    fn a_graph_that_is_moved_is_the_same_node_at_its_new_place() {
        let device = Device::new();
        let before = device.graph("before");
        before.init_blocking(false).unwrap();
        let node = before.node_id().unwrap();
        fs::rename(before.dir(), device.tmp.path().join("after")).unwrap();
        drop(before);
        let after = device.graph("after");
        assert_eq!(after.node_id().unwrap(), node);
        assert_eq!(
            device.places().lookup(node).unwrap(),
            Some(device.canonical(&after)),
            "and the table has followed it"
        );
        assert_eq!(after.load_blocking().unwrap().node_id(), node);
    }

    /// A copy whose original has since been deleted is what is left of it.
    #[test]
    fn a_copy_whose_original_has_gone_is_the_same_node() {
        let device = Device::new();
        let original = device.graph("original");
        original.init_blocking(false).unwrap();
        let node = original.node_id().unwrap();
        let copy = device.copy(&original, "copy");
        fs::remove_dir_all(original.dir()).unwrap();
        assert_eq!(copy.node_id().unwrap(), node);
    }

    /// The graph the table saw first keeps the node: which is the original is
    /// whichever it was opened as first.
    #[test]
    fn the_one_opened_first_keeps_the_node() {
        let device = Device::new();
        let original = device.graph("original");
        original.init_blocking(false).unwrap();
        let node = original.node_id().unwrap();
        // The table loses what it knew, and a copy is opened before the original.
        fs::remove_file(
            device
                .places()
                .lookup(node)
                .map(|_| device.keys().dir().join("places.sqlite3"))
                .unwrap(),
        )
        .unwrap();
        let copy = device.copy(&original, "copy");
        assert_eq!(copy.node_id().unwrap(), node);
        assert_ne!(
            original.node_id().unwrap(),
            node,
            "now the original is the copy"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_graph_is_the_same_graph() {
        let device = Device::new();
        let original = device.graph("original");
        original.init_blocking(false).unwrap();
        let node = original.node_id().unwrap();
        let link = device.tmp.path().join("link");
        symlink(original.dir(), &link).unwrap();
        assert_eq!(device.graph("link").node_id().unwrap(), node);
        assert_eq!(original.node_id().unwrap(), node);
    }

    /// Looking at the other place changes nothing there, whatever its layout:
    /// it may be another process's graph.
    #[test]
    fn looking_at_the_other_place_does_not_change_it() {
        let device = Device::new();
        let original = device.graph("original");
        original.init_blocking(false).unwrap();
        let node = original.node_id().unwrap();
        let copy = device.copy(&original, "copy");
        as_layout(&original, 3);
        let before = fs::read(original.file()).unwrap();
        // The original is of an older layout, which has no node ID to compare:
        // it is not editing as that node, so the copy is the node's now.
        assert_eq!(copy.node_id().unwrap(), node);
        assert_eq!(fs::read(original.file()).unwrap(), before);
        assert_eq!(layout(&original), 3, "not converted by being looked at");
    }

    /// If it can't be said whether the other place holds the node, it is taken
    /// to: forking a graph that didn't need it costs a peer, and not forking one
    /// that did costs the graph.
    #[test]
    fn an_other_place_that_cannot_be_read_is_taken_to_hold_the_node() {
        let device = Device::new();
        let original = device.graph("original");
        original.init_blocking(false).unwrap();
        let node = original.node_id().unwrap();
        let copy = device.copy(&original, "copy");
        fs::write(
            original.file(),
            b"in use by something that is not sqlite at all",
        )
        .unwrap();
        assert_ne!(copy.node_id().unwrap(), node);
    }

    /// A table that can't be used is not a reason to refuse a graph.
    #[test]
    fn a_table_of_places_that_cannot_be_used_does_not_stop_a_graph_opening() {
        let device = Device::new();
        let original = device.graph("original");
        original.init_blocking(false).unwrap();
        let node = original.node_id().unwrap();
        fs::write(
            device.keys().dir().join("places.sqlite3"),
            b"not a table of anything, but long",
        )
        .unwrap();
        assert_eq!(original.node_id().unwrap(), node);
        assert_eq!(original.load_blocking().unwrap().node_id(), node);
        // (It also can't notice a copy: that is what is lost.)
        assert_eq!(device.copy(&original, "copy").node_id().unwrap(), node);
    }

    /// Several processes opening a copy together agree on the node it forks to.
    #[test]
    fn copies_opened_together_fork_once() {
        let device = Device::new();
        let original = device.graph("original");
        original.init_blocking(false).unwrap();
        let node = original.node_id().unwrap();
        let copy = device.copy(&original, "copy");
        let ids: Vec<_> = std::thread::scope(|s| {
            (0..6)
                .map(|_| s.spawn(|| patiently(|| device.graph("copy").node_id())))
                .collect::<Vec<_>>()
                .into_iter()
                .map(|t| t.join().unwrap())
                .collect()
        });
        assert!(ids.windows(2).all(|w| w[0] == w[1]), "{ids:?}");
        assert_ne!(ids[0], node);
        assert_eq!(copy.node_id().unwrap(), ids[0]);
    }

    /// A graph that gave up its node ID, because a twin was found, keeps the new
    /// one when it is saved: the next run must not load the old and clash again.
    #[test]
    fn a_retired_node_id_is_kept_by_saving() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        store.init_blocking(false).unwrap();
        edit(&store, "before");
        let node = store.node_id().unwrap();

        // Another replica that edits as the same node, and has made more.
        let twin = store.load_blocking().unwrap();
        let twin = Graph::from_snapshot(&twin.snapshot().unwrap()).unwrap();
        twin.set_node_id(node).unwrap();
        for text in ["t1", "t2"] {
            twin.create_block(None, None, text).unwrap();
        }
        twin.commit();

        let graph = store.load_blocking().unwrap();
        graph.create_block(None, None, "mine").unwrap();
        graph.commit();
        let refused = graph.import(&twin.updates_since(&graph.version()).unwrap());
        assert!(matches!(refused, Err(quiddity_core::Error::Twin(n)) if n == node));
        let new = graph.node_id();
        assert_ne!(new, node);

        store.save_blocking(&graph).unwrap();
        assert_eq!(store.node_id().unwrap(), new);
        assert_eq!(store.load_blocking().unwrap().node_id(), new);
        let places = Places::new(store.keyring.dir());
        assert_eq!(
            places.lookup(new).unwrap(),
            Some(fs::canonicalize(store.dir()).unwrap())
        );
    }

    /// Only a graph that gave one up changes it: a graph handed to `save` that
    /// happens to edit as another node is saved, and the node ID is left alone.
    #[test]
    fn saving_a_graph_that_retired_nothing_leaves_the_node_id_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_at(tmp.path());
        store.init_blocking(false).unwrap();
        let node = store.node_id().unwrap();
        let other = Graph::new();
        assert_ne!(other.node_id(), node);
        store.save_blocking(&other).unwrap();
        assert_eq!(store.node_id().unwrap(), node);
    }

    /// What isn't there is passed over; what can't be moved is said.
    #[test]
    fn only_a_missing_file_is_passed_over() {
        let tmp = tempfile::tempdir().unwrap();
        let [from, to] = ["from", "to"].map(|name| tmp.path().join(name));
        assert!(!rename_if_there(&from, &to).unwrap());
        fs::write(&from, "").unwrap();
        fs::create_dir_all(to.join("in the way")).unwrap();
        assert!(rename_if_there(&from, &to).is_err());
        assert!(rename_if_there(&from, &tmp.path().join("free")).unwrap());
    }

    /// Only finding the graph made already is as good as making it.
    /// That the flush reaches the disk can't be tested, but that a directory
    /// is there to flush can.
    #[cfg(unix)]
    #[test]
    fn a_directory_that_is_not_there_cannot_be_flushed() {
        let tmp = tempfile::tempdir().unwrap();
        sync_dir(tmp.path()).unwrap();
        assert!(sync_dir(&tmp.path().join("nothing")).is_err());
    }

    #[test]
    fn linking_a_file_that_is_not_there_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_named(tmp.path().join("graph"), tmp.path());
        fs::create_dir_all(store.dir()).unwrap();
        assert!(store.link(&tmp.path().join("never built")).is_err());
    }

    /// The first layout to have a node ID is one to read it from.
    #[test]
    fn a_node_id_is_read_from_the_first_layout_to_have_one() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store_named(tmp.path().join("graph"), tmp.path());
        store.init_blocking(false).unwrap();
        as_layout(&store, NODE_SINCE);
        assert!(matches!(store.peek_node_id(), Peek::Holds(_)));
    }
}
