//! The open graph on disk, and on the network.
//!
//! The UI holds its own replica and answers its own queries (see
//! `quiddity-wasm`). The shell's part is to hand over the graph at startup,
//! apply the updates the UI's edits make, keep the result safe, and share it
//! with the user's other devices: the graph lives in a [`Peer`], which
//! `lib.rs` puts on the network. It knows nothing about Tauri, so it can be
//! tested on its own; `lib.rs` exposes it as commands.

use parking_lot::Mutex;
use std::collections::{BTreeMap, HashSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use iroh::EndpointAddr;
use jiff::Timestamp;
use quiddity_contacts::Source as _;
use quiddity_core::{Changes, Graph, Index, NodeId, Version};
use quiddity_node::events::Level;
use quiddity_node::keyring::Keyring;
use quiddity_node::picks::{Choice, Picks};
use quiddity_node::store::Store;
use quiddity_node::{Allowed, Peer, SyncState};
use quiddity_offload::offload;

use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use tracing::{error, warn};

/// How this device stands with the others, for the UI. `state` is `alone` (no
/// other device), `connecting` (others, none connected, and no attempt to connect
/// has failed), `offline` (as `connecting`, after one has), `refused` (as
/// those, but a device refused to sync, and waiting won't mend it: `refused`
/// says who and why), `behind` (connected, and
/// either side is missing something), `synced`, or `present` (synced, and
/// another device has a block open); the rest is what it was worked out from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SyncDetails {
    pub state: &'static str,
    /// Other devices the graph lists, connected or not.
    pub listed: usize,
    pub connected: Vec<Connected>,
    /// Blocks with typing held back until someone can see it.
    pub held: usize,
    /// Devices with a block open.
    pub watching: usize,
    /// Why the graph couldn't be saved, if the last try failed: the cloud
    /// can be green while nothing is being kept.
    #[serde(rename = "saveProblem")]
    pub save_problem: Option<String>,
    /// Devices that refused to sync, or were refused, since they last
    /// connected: see `Refusal` in `quiddity_node`.
    pub refused: Vec<Refused>,
    /// Graphs that devices have sent, on a device that has none, waiting for a
    /// person to say whether to take one.
    pub offers: Vec<Offer>,
    /// This device's own ID, which the others must list.
    pub device: String,
    /// What the network has lately done, oldest first: for working out why
    /// devices don't sync. It is about devices and connections only.
    pub log: Vec<Event>,
}

/// One thing the network did, for the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Event {
    /// Milliseconds since the Unix epoch.
    pub at: i64,
    /// `info`, or `problem` for what stops devices syncing.
    pub level: &'static str,
    pub device: Option<String>,
    pub message: String,
}

/// A graph that a device has offered this one, which has none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Offer {
    /// The device that sent it.
    pub device: String,
    /// The graph's ID as it is written, or null for one that has none.
    pub graph: Option<String>,
    pub pages: usize,
    /// What the graph's devices are called, for those that have a name.
    pub names: Vec<String>,
}

/// A device that refused to sync with this one, or that this one refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Refused {
    pub device: String,
    /// `behind`, `peer-behind`, `other-graph`, `twin` or `removed`.
    pub reason: &'static str,
}

/// A device this one is connected to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Connected {
    pub device: String,
    /// Whether it is known to have something this device lacks.
    pub ahead: bool,
}

/// Something the person picked from a list, as the UI says it.
#[derive(Debug, Clone, Deserialize)]
pub struct Pick {
    /// The entity picked, by its ID.
    pub entity: Option<String>,
    /// The keys it was told apart by, if there were others to pick.
    pub qualifiers: Vec<String>,
}

/// How much each thing has been picked, for the UI to rank by: `Picked` in
/// `quiddity_view`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Picked {
    pub entities: BTreeMap<String, f64>,
    pub qualifiers: BTreeMap<String, f64>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Store(#[from] quiddity_node::StoreError),
    #[error("{0}")]
    Core(#[from] quiddity_core::Error),
    #[error("{0}")]
    Device(#[from] quiddity_node::AllowError),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("expected the updates as raw bytes")]
    NotBytes,
    #[error("{0}")]
    Blob(#[from] quiddity_node::blobs::BlobError),
    #[error("{0}")]
    CommitChanges(#[from] quiddity_node::CommitChangesError),
    #[error("this device keeps no binaries")]
    NoBlobs,
    #[error("the graph opened, so there is nothing to recover from")]
    NothingToRecover,
    #[error("this device already has a graph, so there is nothing to start")]
    NotFirstRun,
    /// There is nowhere to keep this device's key.
    #[error("this device has nowhere to keep its key: {0}")]
    Keys(String),
    #[error("{0:?} is not a hash")]
    NotAHash(String),
    #[error("{0:?} can't be the name of a graph")]
    BadGraphName(String),
    #[error("there is already a graph called {0:?}")]
    GraphExists(String),
    #[error("there is no graph called {0:?}")]
    NoSuchGraph(String),
    /// Edits from a page whose graph has been left, and has stopped since.
    #[error("the graph these edits were made in isn't open")]
    NotItsGraph,
    #[error("this app was told which graph to open, so it has only that one")]
    OneGraph,
    #[error("{0}")]
    Rejoin(#[from] quiddity_node::rejoin::Error),
    #[error("couldn't use the network: {0}")]
    Network(String),
    #[error("{0}")]
    NotADevice(String),
    #[error("contacts: {0}")]
    Contacts(String),
}

impl Serialize for Error {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

/// What to do when the graph on disk can't be opened. The damaged files are
/// never deleted: starting again sets them aside first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Recovery {
    /// Try again as it is, for a file that has been put right meanwhile.
    Retry,
    /// Start with nothing, to be filled by syncing with another device that
    /// has the graph.
    Blank,
    /// Start a new graph of its own, which is not the same graph as the
    /// other devices' and won't merge with it.
    Fresh,
}

/// What starting again from another device's graph did, for the page to say.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Rejoined {
    /// Blocks the others never received, made again.
    pub made: usize,
    /// Blocks whose text was merged with what the others had made of it.
    pub merged: usize,
    /// Blocks that couldn't be put where this device had moved them.
    pub unplaced: usize,
    /// Whether some edits may have been missed, because this device was put
    /// back to an earlier state.
    pub uncertain: bool,
    /// Where the graph as it was is, as Markdown.
    pub copy: PathBuf,
}

/// How to begin on a device that has no graph yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Start {
    /// A graph of its own: the first device's choice.
    New,
    /// Nothing, to be filled by another device that has the graph. Starting
    /// a graph of its own instead would never merge with it.
    Join,
}

/// A store of contacts that has the graph saved before it is written to.
///
/// Writing a row says that what was on it is the graph's now. Were the app to
/// die before the graph reached the disk, the next run would take that off the
/// phone, as something the graph no longer has, and it would be nowhere. A
/// graph that can't be saved therefore leaves the row as it was.
struct SavingFirst<'a, S> {
    store: &'a mut S,
    session: &'a Session,
    /// The rows read as made on the phone, which have no page yet.
    arriving: HashSet<String>,
    /// The graph as it was, to tell a page made since from one joined.
    before: Index,
}

/// The page made for each contact made on the phone, by its row, for as long
/// as the row is yet to be written. Until then nothing on the phone says so,
/// and asking again for a new page would make a second.
///
/// Kept beside the graph, to outlast the app. A disk that won't take it leaves
/// it known until the app closes.
#[derive(Debug, Clone)]
struct Given {
    file: PathBuf,
    rows: Arc<Mutex<BTreeMap<String, String>>>,
}

impl Given {
    fn open(dir: &Path) -> Self {
        let file = dir.join("contact-pages.json");
        let rows = std::fs::read(&file)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            file,
            rows: Arc::new(Mutex::new(rows)),
        }
    }

    fn rows(&self) -> parking_lot::MutexGuard<'_, BTreeMap<String, String>> {
        self.rows.lock()
    }

    /// A row is named `id:version`, and the version moves on with each edit.
    fn key(row: &str) -> &str {
        row.split_once(':').map_or(row, |(id, _)| id)
    }

    fn page(&self, row: &str) -> Option<String> {
        self.rows().get(Self::key(row)).cloned()
    }

    fn remember(&self, row: &str, page: &str) {
        let mut rows = self.rows();
        rows.insert(Self::key(row).to_owned(), page.to_owned());
        self.write(&rows);
    }

    fn forget(&self, row: &str) {
        let mut rows = self.rows();
        if rows.remove(Self::key(row)).is_some() {
            self.write(&rows);
        }
    }

    fn write(&self, rows: &BTreeMap<String, String>) {
        // Written aside and renamed, so that a write cut short loses nothing
        // that was kept.
        let aside = self.file.with_extension("json.tmp");
        let written = serde_json::to_vec(rows)
            .map_err(std::io::Error::from)
            .and_then(|bytes| std::fs::write(&aside, bytes))
            .and_then(|()| std::fs::rename(&aside, &self.file));
        if let Err(e) = written {
            warn!(error = %e, "which pages the phone's new contacts have couldn't be kept");
        }
    }
}

impl<S: Send> SavingFirst<'_, S> {
    async fn save(&mut self) -> Result<(), Error> {
        let (store, peer) = (&self.session.store, &self.session.peer);
        peer.graph().commit();
        // A row the graph gave nothing new costs no save.
        if !store.has_saved(peer.graph()) {
            store.save(peer.clone()).await?;
        }
        Ok(())
    }
}

/// The open graph as reconciling needs it: indexed on Rayon's pool.
struct Indexed(Peer);

impl quiddity_contacts::Source for Indexed {
    fn graph(&self) -> &Graph {
        self.0.graph()
    }

    fn index(&self) -> impl Future<Output = quiddity_core::Result<Index>> + Send {
        let peer = self.0.clone();
        offload(move || Index::build(peer.graph()))
    }
}

/// Why a store that has the graph saved first failed.
#[derive(Debug, thiserror::Error)]
enum Unwritten<E: std::error::Error + 'static> {
    #[error("{0}")]
    Store(#[from] E),
    #[error("the graph couldn't be saved: {0}")]
    Unsaved(String),
}

impl<S: quiddity_contacts::Store> quiddity_contacts::Store for SavingFirst<'_, S> {
    type Error = Unwritten<S::Error>;

    async fn edited(&mut self) -> Result<Vec<quiddity_contacts::Edited>, Self::Error> {
        let edited = self.store.edited().await?;
        let made = edited.iter().filter(|e| e.id.is_none());
        self.arriving.extend(made.map(|e| e.row.clone()));
        Ok(edited)
    }

    async fn held(&mut self) -> Result<Vec<quiddity_contacts::Held>, Self::Error> {
        Ok(self.store.held().await?)
    }

    async fn waiting(&mut self) -> Result<Vec<quiddity_contacts::Waiting>, Self::Error> {
        let waiting = self.store.waiting().await?;
        self.arriving.extend(waiting.iter().map(|w| w.row.clone()));
        Ok(waiting)
    }

    async fn hold(&mut self, row: &str) -> Result<(), Self::Error> {
        Ok(self.store.hold(row).await?)
    }

    async fn merge(&mut self, from: &str, into: &str) -> Result<(), Self::Error> {
        Ok(self.store.merge(from, into).await?)
    }

    async fn put(
        &mut self,
        row: Option<&str>,
        contact: &quiddity_contacts::Contact,
    ) -> Result<(), Self::Error> {
        let arriving = row.filter(|&row| self.arriving.contains(row));
        // Before the save and the write, either of which can fail.
        let made = contact.id.parse().ok();
        let made = made.is_some_and(|id| self.before.entity(id).is_none());
        if let Some(row) = arriving.filter(|_| made) {
            self.session.given.remember(row, &contact.id);
        }
        self.save()
            .await
            .map_err(|e| Unwritten::Unsaved(e.to_string()))?;
        self.store.put(row, contact).await?;
        if let Some(row) = arriving {
            self.session.given.forget(row);
        }
        Ok(())
    }

    async fn release(&mut self, row: &str) -> Result<(), Self::Error> {
        self.save()
            .await
            .map_err(|e| Unwritten::Unsaved(e.to_string()))?;
        Ok(self.store.release(row).await?)
    }

    async fn remove(&mut self, row: &str) -> Result<(), Self::Error> {
        self.save()
            .await
            .map_err(|e| Unwritten::Unsaved(e.to_string()))?;
        Ok(self.store.remove(row).await?)
    }
}

/// Where a waiting contact would go, and the pages of its name, as their IDs
/// and names.
pub type Place = (quiddity_contacts::Match, Vec<(String, String)>);

/// The graph as it was before a change to the contacts in it.
struct Changing {
    unsaved: bool,
    before: Version,
}

/// The open graph. Cloning shares it.
#[derive(Debug, Clone)]
pub struct Session {
    store: Store,
    peer: Peer,
    /// What the UI is known to have: the snapshot it started from, what it
    /// has pushed, and what has been sent it since. What the graph has beyond
    /// this is what the UI lacks.
    ui: Arc<Mutex<Version>>,
    picks: Arc<Picks>,
    #[cfg_attr(
        not(target_os = "android"),
        allow(dead_code, reason = "only Android has contacts to keep")
    )]
    given: Given,
}

/// What the UI calls a sync state.
pub fn state_name(state: SyncState) -> &'static str {
    match state {
        SyncState::Alone => "alone",
        SyncState::Connecting => "connecting",
        SyncState::Offline => "offline",
        SyncState::Refused => "refused",
        SyncState::Behind => "behind",
        SyncState::Synced => "synced",
        SyncState::Present => "present",
    }
}

impl Session {
    /// Opens the graph in `dir`, creating an empty one if there is none. `keys`
    /// is where this device keeps its key, which is not in the graph.
    ///
    /// Nobody may connect yet except the devices the graph lists, and the
    /// ones [`Session::allow`] lets in.
    pub async fn open(dir: &Path, keys: Keyring) -> Result<Self, Error> {
        let store = Store::new(dir, keys);
        let graph = match store.load().await {
            Ok(graph) => graph,
            Err(quiddity_node::StoreError::Missing(_)) => store.init(false).await?,
            Err(e) => return Err(e.into()),
        };
        Self::from_graph(store, graph)
    }

    /// The session for `graph`, which `store` holds.
    fn from_graph(store: Store, graph: Graph) -> Result<Self, Error> {
        let device = store.key()?.public().to_string();
        let picks = Arc::new(Picks::open(&store, device.as_str()));
        let peer = Peer::new(graph, Allowed::Only(HashSet::new()), device);
        peer.set_picks(Arc::clone(&picks));
        // A person is here to ask.
        peer.ask_before_joining();
        Ok(Self {
            given: Given::open(store.dir()),
            picks,
            store: store.with_contents(quiddity_node::store::Contents::Kept),
            peer,
            ui: Arc::default(),
        })
    }

    /// Makes a graph in `dir`, which must not hold one, and opens it. With
    /// `blank` it is empty and waits to be filled by syncing with another
    /// device that has the graph; otherwise it is a graph of its own.
    pub async fn create(dir: &Path, keys: Keyring, blank: bool) -> Result<Self, Error> {
        let store = Store::new(dir, keys);
        let graph = store.init(blank).await?;
        Self::from_graph(store, graph)
    }

    /// Writes the graph out now, rather than a moment after it last changed.
    pub async fn save(&self) -> Result<(), Error> {
        Ok(self.store.save(self.peer.clone()).await?)
    }

    /// Opens the graph in `dir`, or says there is none (`None`) without making
    /// one: a device with no graph has to be told whether to start one or join
    /// another's, and starting one by default is how two devices end up with
    /// graphs that will never merge.
    pub async fn find(dir: &Path, keys: Keyring) -> Result<Option<Self>, Error> {
        let store = Store::new(dir, keys);
        match store.load().await {
            Ok(graph) => Self::from_graph(store, graph).map(Some),
            Err(quiddity_node::StoreError::Missing(_)) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Whether this device is waiting for a graph: it has joined none yet, and
    /// has nothing of its own.
    pub fn joining(&self) -> bool {
        self.peer.graph().version() == Version::default()
    }

    /// Opens the graph in `dir` after it couldn't be opened, as `how` says.
    pub async fn recover(dir: &Path, keys: Keyring, how: Recovery) -> Result<Self, Error> {
        if how == Recovery::Retry {
            return Self::open(dir, keys).await;
        }
        // One store throughout, so that the lock is held throughout: nobody
        // else can open or make a graph here in between.
        let store = Store::new(dir, keys);
        store.set_aside()?;
        let graph = store.init(how == Recovery::Blank).await?;
        Self::from_graph(store, graph)
    }

    /// Starts again from the graph the device at `from` holds, keeping what
    /// this one changed that the others never received, and returns the session
    /// to go on with. See [`quiddity_node::rejoin`]. The graph as it was is
    /// written to `copy` first.
    ///
    /// The peer must be off the network, since this takes its endpoint's key
    /// (with `local`, bound to that address). This session is then of a graph
    /// that has been replaced, and can't be saved; if this fails, it is as it
    /// was.
    pub async fn rejoin(
        &self,
        from: EndpointAddr,
        local: Option<SocketAddr>,
        copy: PathBuf,
    ) -> Result<(Self, Rejoined), Error> {
        let endpoint = quiddity_node::bind(self.store.key()?, local)
            .await
            .map_err(|e| Error::Network(e.to_string()))?;
        let graph = self.peer.graph();
        let result =
            quiddity_node::rejoin::rejoin(&self.store, graph, &endpoint, from, &copy).await;
        endpoint.close().await;
        let (store, done) = result?;
        let graph = store.load().await?;
        let session = Self::from_graph(store, graph)?;
        // The same file's, which is open already.
        if let Some(blobs) = self.peer.blobs() {
            session.peer.set_blobs(blobs);
        }
        let rejoined = Rejoined {
            made: done.rebased.renamed.len(),
            merged: done.rebased.merged.len(),
            unplaced: done.rebased.unplaced.len(),
            uncertain: done.changes == Changes::Uncertain,
            copy,
        };
        Ok((session, rejoined))
    }

    /// Opens the store for the bytes of the graph's binaries and has the peer
    /// keep them: it gives them to the devices that may connect, and fetches
    /// those the graph names that it lacks, once it is on the network. Call it
    /// before putting the peer on the network.
    pub fn keep_blobs(&self) -> Result<(), Error> {
        let blobs = quiddity_node::blobs::Blobs::open(self.store.dir())?;
        self.peer.set_blobs(blobs);
        Ok(())
    }

    /// Whether the graph keeps its binaries: a background run on a metered
    /// network leaves that off, and a window needs it on.
    pub fn keeps_blobs(&self) -> bool {
        self.peer.blobs().is_some()
    }

    fn blobs(&self) -> Result<quiddity_node::blobs::Blobs, Error> {
        self.peer.blobs().ok_or(Error::NoBlobs)
    }

    /// Keeps the bytes of a file and returns their hash, in hex, which is
    /// what the graph refers to them by. The UI then says in the graph what
    /// the file is, as an edit like any other.
    pub async fn put_blob(&self, bytes: Vec<u8>) -> Result<String, Error> {
        Ok(self.blobs()?.put(bytes).await?.to_string())
    }

    /// Which of these files, by hash, aren't on this device (yet).
    pub async fn lacking(&self, hashes: Vec<String>) -> Result<Vec<String>, Error> {
        let blobs = self.blobs()?;
        let mut lacking = Vec::new();
        for hash in hashes {
            let here = match hash.parse() {
                Ok(hash) => blobs.has(hash).await?,
                Err(_) => return Err(Error::NotAHash(hash)),
            };
            if !here {
                lacking.push(hash);
            }
        }
        Ok(lacking)
    }

    /// The bytes with this hash, if this device has them (yet).
    pub async fn blob(&self, hash: &str) -> Result<Vec<u8>, Error> {
        let hash = hash.parse().map_err(|_| Error::NotAHash(hash.to_owned()))?;
        Ok(self.blobs()?.get(hash).await?.to_vec())
    }

    /// This device's ID, which another device needs to let it in.
    pub fn device_id(&self) -> Result<String, Error> {
        Ok(self.store.key()?.public().to_string())
    }

    /// The peer that shares the graph, for putting on the network.
    pub fn peer(&self) -> &Peer {
        &self.peer
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    fn ui(&self) -> parking_lot::MutexGuard<'_, Version> {
        self.ui.lock()
    }

    /// The whole graph, for the UI to start its replica from. A UI that asks
    /// again has started over, so what it has is this and nothing else.
    pub async fn snapshot(&self) -> Result<Vec<u8>, Error> {
        let session = self.clone();
        offload(move || {
            let snapshot = session.peer.graph().snapshot()?;
            *session.ui() = Graph::version_of_updates(&snapshot)?;
            Ok(snapshot)
        })
        .await
    }

    /// The UI says what it has, as an encoded version: what it is sent next
    /// starts from there, whatever it was sent before.
    pub fn ui_is_at(&self, version: &[u8]) -> Result<(), Error> {
        *self.ui() = Version::decode(version)?;
        Ok(())
    }

    /// What the graph has changed to that the UI has not been told of: edits
    /// from other devices, and the shell's own (merging duplicates, say).
    /// None if there is nothing. What it returns, the UI is taken to have.
    pub async fn ui_updates(&self) -> Result<Option<Vec<u8>>, Error> {
        let session = self.clone();
        offload(move || session.ui_updates_blocking()).await
    }

    fn ui_updates_blocking(&self) -> Result<Option<Vec<u8>>, Error> {
        let graph = self.peer.graph();
        let mut ui = self.ui();
        let now = graph.version();
        if ui.includes(&now) {
            return Ok(None);
        }
        // A graph that has been compacted past what the UI has can't update
        // it, and the UI is blank then: it is given the graph whole.
        let updates = if graph.can_update(&ui) {
            graph.updates_since(&ui)?
        } else {
            graph.snapshot()?
        };
        ui.merge(&now);
        Ok(Some(updates))
    }

    /// Applies updates from the UI, saves, and sends them to the other
    /// devices. Updates that arrive out of order are held until what they
    /// depend on does.
    ///
    /// `typed` are the blocks the UI says it was typing in, and nothing else.
    /// Those edits are sent only to a device that has the block open, or once
    /// the typing is over (see `Peer::edited`). With none, whatever changed is
    /// sent at once.
    ///
    /// A failure is also kept in the network log, since the UI only logs it to
    /// a console that a phone's owner never sees: otherwise the cloud stays
    /// green while nothing is being saved.
    pub async fn apply(&self, updates: Vec<u8>, typed: Vec<String>) -> Result<(), Error> {
        let applied = self.apply_updates(updates, typed).await;
        if let Err(e) = &applied {
            error!(error = %e, "couldn't apply the page's changes");
            self.peer.record(
                Level::Problem,
                None,
                format!("couldn't save the page's changes: {e}"),
            );
        }
        applied
    }

    async fn apply_updates(&self, updates: Vec<u8>, typed: Vec<String>) -> Result<(), Error> {
        let session = self.clone();
        let authors = offload(move || session.take_in(&updates)).await?;
        self.peer.record_history(authors).await?;
        self.peer.tidy().await?;
        let saved = self.store.save(self.peer.clone()).await;
        self.peer
            .set_save_problem(saved.as_ref().err().map(ToString::to_string));
        // The graph in memory has the edit whether or not the disk does, so
        // the other devices hear it either way: a disk that won't take a
        // write must not also keep this device's edits to itself.
        if typed.is_empty() {
            self.peer.changed();
        }
        for block in &typed {
            self.peer.edited(block.as_str());
        }
        saved?;
        Ok(())
    }

    /// Imports the UI's updates, and says which nodes wrote them.
    fn take_in(&self, updates: &[u8]) -> Result<Vec<NodeId>, Error> {
        let graph = self.peer.graph();
        let before = graph.version();
        graph.import(updates)?;
        // The UI made them, so it has them.
        let imported = Graph::version_of_updates(updates)?;
        self.ui().merge(&imported);
        // The UI's replica is a new node each launch, so what it wrote is
        // claimed for this device as it arrives.
        let authors = quiddity_node::new_authors(&before, &imported);
        Ok(authors)
    }

    /// Says which blocks the user has open, to the other devices. Moving off a
    /// block ends the typing in it.
    pub fn set_focus(&self, blocks: &[String]) {
        self.peer.set_focus(blocks.iter().map(String::as_str));
    }

    /// Counts what the person picked, for ranking what they are offered next.
    pub fn pick(&self, pick: Pick) -> Result<(), Error> {
        let entity = pick.entity.map(|id| id.parse()).transpose()?;
        let keys = pick.qualifiers.iter().map(|key| Choice::qualifier(key));
        self.picks.pick(
            entity.map(Choice::Entity).into_iter().chain(keys),
            Timestamp::now(),
        );
        Ok(())
    }

    /// What has been picked, for the UI to rank by.
    pub fn picked(&self) -> Picked {
        let mut picked = Picked::default();
        for (choice, count) in self.picks.totals(Timestamp::now()) {
            match choice {
                Choice::Entity(id) => {
                    picked.entities.insert(id.to_string(), count);
                }
                Choice::Qualifier(key) => {
                    picked.qualifiers.insert(key, count);
                }
                // A kind this app doesn't rank by.
                _ => {}
            }
        }
        picked
    }

    /// Fires whenever [`Session::picked`] changes.
    pub fn subscribe_picked(&self) -> watch::Receiver<()> {
        self.picks.subscribe()
    }

    /// The graph's directory and how this device stands with the others, as
    /// the UI names it: what the graph picker shows for it.
    pub fn standing(&self) -> (PathBuf, &'static str) {
        (
            self.store().dir().to_owned(),
            state_name(self.peer.sync_state()),
        )
    }

    /// How this device stands with the others, as the UI names it, and what
    /// that was worked out from.
    pub fn sync_details(&self) -> SyncDetails {
        let details = self.peer.sync_details();
        SyncDetails {
            state: state_name(details.state),
            listed: details.listed,
            connected: details
                .connected
                .into_iter()
                .map(|c| Connected {
                    device: c.device,
                    ahead: c.ahead,
                })
                .collect(),
            held: details.held,
            watching: details.watching,
            save_problem: details.save_problem,
            refused: details
                .refused
                .into_iter()
                .map(|r| Refused {
                    device: r.device,
                    reason: r.reason.as_str(),
                })
                .collect(),
            offers: details
                .offers
                .into_iter()
                .map(|o| Offer {
                    device: o.device,
                    graph: o.graph.map(|id| id.to_string()),
                    pages: o.pages,
                    names: o.names,
                })
                .collect(),
            device: self.peer.device().to_owned(),
            log: self
                .peer
                .events()
                .into_iter()
                .map(|e| Event {
                    at: e.at,
                    level: e.level.as_str(),
                    device: e.device,
                    message: e.message,
                })
                .collect(),
        }
    }

    /// Whether the graph has something that couldn't be saved.
    pub fn unsaved(&self) -> bool {
        self.peer.sync_details().save_problem.is_some()
    }

    /// Keeps a copy of the contacts in step with the graph (see
    /// `quiddity_contacts::reconcile`), and then does with the graph what
    /// the UI's edits are given: saves it, and tells the other devices and
    /// the UI, which hears of it as it does of an edit from another device.
    #[cfg_attr(
        not(target_os = "android"),
        allow(dead_code, reason = "only Android has contacts to keep")
    )]
    pub async fn reconcile_contacts<S: quiddity_contacts::Store>(
        &self,
        store: &mut S,
        arrivals: quiddity_contacts::Arrivals,
        record: impl FnOnce(&quiddity_contacts::Report) + Send,
    ) -> Result<quiddity_contacts::Report, Error> {
        let mut store = self.saving_first(store).await?;
        let source = Indexed(self.peer.clone());
        let changing = self.begin_change();
        let mut report = quiddity_contacts::Report::default();
        let done = quiddity_contacts::reconcile(&source, &mut store, arrivals, &mut report).await;
        self.end_change(changing, report, done, record).await
    }

    /// Takes every waiting contact that there is no doubt about (see
    /// `quiddity_contacts::accept`).
    #[cfg_attr(
        not(target_os = "android"),
        allow(dead_code, reason = "only Android has contacts to keep")
    )]
    pub async fn accept_contacts<S: quiddity_contacts::Store>(
        &self,
        store: &mut S,
        shown: &[(String, quiddity_contacts::Choice)],
        record: impl FnOnce(&quiddity_contacts::Report),
    ) -> Result<quiddity_contacts::Report, Error> {
        self.check_saving().await?;
        let mut store = self.saving_first(store).await?;
        let source = Indexed(self.peer.clone());
        let changing = self.begin_change();
        let mut report = quiddity_contacts::Report::default();
        let done = quiddity_contacts::accept(&source, &mut store, shown, &mut report).await;
        self.end_change(changing, report, done, record).await
    }

    /// Makes a waiting contact what the user says it is (see
    /// `quiddity_contacts::choose`), as [`Session::reconcile_contacts`] does.
    #[cfg_attr(
        not(target_os = "android"),
        allow(dead_code, reason = "only Android has contacts to keep")
    )]
    pub async fn choose_contact<S: quiddity_contacts::Store>(
        &self,
        store: &mut S,
        row: &str,
        choice: quiddity_contacts::Choice,
        record: impl FnOnce(&quiddity_contacts::Report),
    ) -> Result<quiddity_contacts::Report, Error> {
        self.check_saving().await?;
        let choice = self.given_already(row, choice).await?;
        let mut store = self.saving_first(store).await?;
        let source = Indexed(self.peer.clone());
        let changing = self.begin_change();
        let mut report = quiddity_contacts::Report::default();
        let done = quiddity_contacts::choose(&source, &mut store, row, choice, &mut report).await;
        self.end_change(changing, report, done, record).await
    }

    #[cfg_attr(
        not(target_os = "android"),
        allow(dead_code, reason = "only Android has contacts to keep")
    )]
    async fn saving_first<'a, S>(&'a self, store: &'a mut S) -> Result<SavingFirst<'a, S>, Error> {
        Ok(SavingFirst {
            store,
            session: self,
            arriving: HashSet::new(),
            before: Indexed(self.peer.clone()).index().await?,
        })
    }

    /// `choice`, but that a new page for a row that has been given one already
    /// is that page, if it is still there.
    #[cfg_attr(
        not(target_os = "android"),
        allow(dead_code, reason = "only Android has contacts to keep")
    )]
    async fn given_already(
        &self,
        row: &str,
        choice: quiddity_contacts::Choice,
    ) -> Result<quiddity_contacts::Choice, Error> {
        use quiddity_contacts::Choice;

        let page = match choice {
            Choice::New => self.given.page(row).and_then(|page| page.parse().ok()),
            Choice::Into(_) => None,
        };
        let Some(page) = page else {
            return Ok(choice);
        };
        let index = Indexed(self.peer.clone()).index().await?;
        let there = index.entity(index.canonical(page)).is_some();
        Ok(if there { Choice::Into(page) } else { choice })
    }

    /// Fails if the graph can't be saved now. For before a choice is made:
    /// a new page that reached the graph, and not the row it was for, would
    /// be made again when the user chose again.
    #[cfg_attr(
        not(target_os = "android"),
        allow(dead_code, reason = "only Android has contacts to keep")
    )]
    async fn check_saving(&self) -> Result<(), Error> {
        self.peer.graph().commit();
        Ok(self.store.save(self.peer.clone()).await?)
    }

    /// For each waiting contact, where accepting it would put it, and the
    /// pages it may be: those of its name or an alias, as their IDs and names.
    #[cfg_attr(
        not(target_os = "android"),
        allow(dead_code, reason = "only Android has contacts to keep")
    )]
    pub async fn places(
        &self,
        contacts: Vec<quiddity_contacts::Contact>,
    ) -> Result<Vec<Place>, Error> {
        let peer = self.peer.clone();
        offload(move || {
            let index = Index::build(peer.graph())?;
            Ok(contacts
                .iter()
                .map(|contact| {
                    let pages = quiddity_contacts::pages_named(&index, contact)
                        .into_iter()
                        .filter_map(|id| index.entity(id))
                        .map(|page| (page.id.to_string(), page.name.clone()))
                        .collect();
                    (quiddity_contacts::suggest(&index, contact), pages)
                })
                .collect())
        })
        .await
    }

    #[cfg_attr(
        not(target_os = "android"),
        allow(dead_code, reason = "only Android has contacts to keep")
    )]
    fn begin_change(&self) -> Changing {
        Changing {
            unsaved: self.unsaved(),
            before: self.peer.graph().version(),
        }
    }

    /// Does with the graph what a change to the contacts in it needs, whether
    /// or not the change finished.
    async fn end_change<E: std::error::Error + 'static>(
        &self,
        Changing { unsaved, before }: Changing,
        report: quiddity_contacts::Report,
        done: Result<(), quiddity_contacts::Error<E>>,
        record: impl FnOnce(&quiddity_contacts::Report),
    ) -> Result<quiddity_contacts::Report, Error> {
        let graph = self.peer.graph();
        // An edit made before the store failed is in the graph all the same,
        // and is kept: it will be found made when the store is tried again.
        // Done whether or not it can be saved, and not reported again. What
        // was done before a failure is told of too.
        record(&report);
        // Asked of the graph, as a change that failed may have made none: the
        // phone's edit, made again each time the graph can't be saved, would
        // otherwise be news each time, and wake the next try.
        graph.commit();
        let changed = graph.version() != before;
        if changed {
            self.peer.tidy().await?;
        }
        // The phone no longer has an edit it gave when the last save failed, so
        // that is tried again though nothing is new.
        let mut saved = Ok(());
        if changed || unsaved {
            saved = self.store.save(self.peer.clone()).await;
            self.peer
                .set_save_problem(saved.as_ref().err().map(ToString::to_string));
        }
        // Heard by the other devices whether or not the disk takes it, as an
        // edit from the UI is. What keeps the phone in step hears it too, and
        // so finishes what couldn't be.
        if changed || report.unfinished {
            self.peer.changed();
        }
        saved?;
        done.map_err(|e| Error::Contacts(e.to_string()))?;
        Ok(report)
    }

    /// Lets the device `device` connect: lists it in the graph, or, if this
    /// device has not joined a graph yet, trusts it until the app closes.
    pub fn allow(&self, device: &str) -> Result<(), Error> {
        Ok(self.peer.admit(device)?)
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::unused_async_trait_impl,
        reason = "a fake store has nothing to wait for"
    )]

    use std::net::{Ipv4Addr, SocketAddr};
    use std::time::Duration;

    use iroh::EndpointAddr;
    use quiddity_core::Graph;

    use super::*;

    /// The key of the device that keeps the graph in `dir`: in `dir/keys`, so
    /// that opening one graph twice is one device, and no test touches a real
    /// device's key.
    fn keys(dir: &Path) -> Keyring {
        Keyring::new(dir.join("keys"))
    }

    fn store(dir: &Path) -> Store {
        Store::new(dir, keys(dir))
    }

    async fn open(dir: &Path) -> Result<Session, Error> {
        Session::open(dir, keys(dir)).await
    }

    async fn recover(dir: &Path, how: Recovery) -> Result<Session, Error> {
        Session::recover(dir, keys(dir), how).await
    }

    /// A device with no graph isn't given one: it has to be told whether to
    /// start its own or join another's, since a graph of its own never merges
    /// with the one it should have joined.
    /// A store that notes what it is asked.
    #[derive(Default)]
    struct Asked(Vec<String>);

    impl quiddity_contacts::Store for Asked {
        type Error = std::convert::Infallible;

        async fn edited(&mut self) -> Result<Vec<quiddity_contacts::Edited>, Self::Error> {
            self.0.push("edited".into());
            Ok(Vec::new())
        }

        async fn held(&mut self) -> Result<Vec<quiddity_contacts::Held>, Self::Error> {
            self.0.push("held".into());
            Ok(Vec::new())
        }

        async fn waiting(&mut self) -> Result<Vec<quiddity_contacts::Waiting>, Self::Error> {
            self.0.push("waiting".into());
            Ok(Vec::new())
        }

        async fn hold(&mut self, row: &str) -> Result<(), Self::Error> {
            self.0.push(format!("hold {row}"));
            Ok(())
        }

        async fn merge(&mut self, from: &str, into: &str) -> Result<(), Self::Error> {
            self.0.push(format!("merge {from} {into}"));
            Ok(())
        }

        async fn put(
            &mut self,
            row: Option<&str>,
            _: &quiddity_contacts::Contact,
        ) -> Result<(), Self::Error> {
            self.0.push(format!("put {row:?}"));
            Ok(())
        }

        async fn release(&mut self, row: &str) -> Result<(), Self::Error> {
            self.0.push(format!("release {row}"));
            Ok(())
        }

        async fn remove(&mut self, row: &str) -> Result<(), Self::Error> {
            self.0.push(format!("remove {row}"));
            Ok(())
        }
    }

    #[tokio::test]
    async fn a_store_saved_first_is_asked_all_that_is_asked_of_it() {
        use quiddity_contacts::Store;

        let dir = tempfile::tempdir().unwrap();
        let session = Session::open(dir.path(), Keyring::new(dir.path().join("keys")))
            .await
            .unwrap();
        let mut asked = Asked::default();
        let mut store = session.saving_first(&mut asked).await.unwrap();
        store.edited().await.unwrap();
        store.held().await.unwrap();
        store.waiting().await.unwrap();
        store.hold("a").await.unwrap();
        store.merge("a", "b").await.unwrap();
        store.release("a").await.unwrap();
        store.remove("a").await.unwrap();
        assert_eq!(
            asked.0,
            [
                "edited",
                "held",
                "waiting",
                "hold a",
                "merge a b",
                "release a",
                "remove a"
            ]
        );
    }

    /// Puts a directory where the graph's file is, so that no save succeeds.
    fn unsaveable(dir: &Path) {
        let file = dir.join("graph.quiddity");
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(file).unwrap();
    }

    fn nobody() -> quiddity_contacts::Contact {
        quiddity_contacts::Contact {
            id: String::new(),
            name: String::new(),
            entries: Vec::new(),
        }
    }

    #[tokio::test]
    async fn a_row_is_not_touched_until_what_the_graph_has_is_saved() {
        use quiddity_contacts::Store;

        let dir = tempfile::tempdir().unwrap();
        let session = Session::open(dir.path(), Keyring::new(dir.path().join("keys")))
            .await
            .unwrap();
        // Not yet saved, as an edit isn't for a moment after it is made.
        session.peer().graph().create_entity("Jane", &[]).unwrap();
        unsaveable(dir.path());
        let mut asked = Asked::default();
        let mut store = session.saving_first(&mut asked).await.unwrap();
        let contact = nobody();
        assert!(store.put(None, &contact).await.is_err());
        assert!(store.release("a").await.is_err());
        assert!(store.remove("a").await.is_err());
        assert!(asked.0.is_empty());
    }

    #[tokio::test]
    async fn a_row_the_graph_gave_nothing_new_costs_no_save() {
        use quiddity_contacts::Store;

        let dir = tempfile::tempdir().unwrap();
        let session = Session::open(dir.path(), Keyring::new(dir.path().join("keys")))
            .await
            .unwrap();
        session.peer().graph().create_entity("Jane", &[]).unwrap();
        let mut asked = Asked::default();
        let mut store = session.saving_first(&mut asked).await.unwrap();
        let contact = nobody();
        store.put(None, &contact).await.unwrap();
        unsaveable(dir.path());
        store.put(None, &contact).await.unwrap();
        assert_eq!(asked.0.len(), 2);
    }

    #[tokio::test]
    async fn a_device_with_no_graph_is_told_so_and_not_given_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph");
        assert!(Session::find(&path, keys(&path)).await.unwrap().is_none());
        assert!(!path.join("graph.quiddity").exists());
    }

    #[tokio::test]
    async fn starting_makes_a_graph_of_its_own_or_one_to_join() {
        let dir = tempfile::tempdir().unwrap();
        let (own, joined) = (dir.path().join("own"), dir.path().join("joined"));
        let new = Session::create(&own, keys(&own), false).await.unwrap();
        let join = Session::create(&joined, keys(&joined), true).await.unwrap();
        assert!(!new.joining(), "its own graph has history");
        assert!(join.joining(), "a joined one has none until one arrives");
        // Either is found afterwards, and starting never replaces it. A graph
        // is open in one session at a time, so these let go first.
        drop((new, join));
        assert!(Session::find(&own, keys(&own)).await.unwrap().is_some());
        assert!(
            Session::find(&joined, keys(&joined))
                .await
                .unwrap()
                .is_some()
        );
        assert!(matches!(
            Session::create(&own, keys(&own), false).await,
            Err(Error::Store(quiddity_node::StoreError::Exists(_)))
        ));
        assert!(
            Session::find(&joined, keys(&joined))
                .await
                .unwrap()
                .unwrap()
                .joining()
        );
    }

    #[tokio::test]
    async fn creates_a_graph_when_there_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph");
        let session = open(&path).await.unwrap();
        assert!(path.join("graph.quiddity").exists());
        Graph::from_snapshot(&session.snapshot().await.unwrap()).unwrap();
    }

    /// What is picked is counted for the entity and the keys, survives a
    /// restart, and says so to whoever is listening.
    #[tokio::test]
    async fn picks_are_counted_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let session = open(dir.path()).await.unwrap();
        assert_eq!(session.picked(), Picked::default());
        let heard = session.subscribe_picked();
        let pick = |entity: Option<&str>| Pick {
            entity: entity.map(str::to_owned),
            qualifiers: vec!["Class".to_owned()],
        };
        session.pick(pick(Some("3@7"))).unwrap();
        session.pick(pick(None)).unwrap();
        assert!(heard.has_changed().unwrap());
        assert!(session.pick(pick(Some("~nobody"))).is_err());
        drop(session);

        let picked = open(dir.path()).await.unwrap().picked();
        let rounded = |counts: &BTreeMap<String, f64>| -> Vec<(String, String)> {
            let counts = counts.iter();
            counts
                .map(|(k, n)| (k.clone(), format!("{n:.2}")))
                .collect()
        };
        let one = |k: &str, n: &str| [(k.to_owned(), n.to_owned())];
        assert_eq!(rounded(&picked.entities), one("3@7", "1.00"));
        assert_eq!(rounded(&picked.qualifiers), one("class", "2.00"));
    }

    /// The UI's side of it: start from the snapshot, edit, send the updates.
    #[tokio::test]
    async fn the_uis_edits_are_applied_and_survive_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let session = open(dir.path()).await.unwrap();
        let ui = Graph::from_snapshot(&session.snapshot().await.unwrap()).unwrap();
        let before = ui.version();
        let page = ui.create_entity("Typed in the UI", &[]).unwrap();
        ui.commit();
        session
            .apply(ui.updates_since(&before).unwrap(), Vec::new())
            .await
            .unwrap();
        drop(session);

        let reopened = open(dir.path()).await.unwrap();
        let graph = Graph::from_snapshot(&reopened.snapshot().await.unwrap()).unwrap();
        assert_eq!(graph.entity_name(page).unwrap(), "Typed in the UI");
    }

    #[tokio::test]
    async fn nonsense_is_refused_and_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let session = open(dir.path()).await.unwrap();
        let before = session.snapshot().await.unwrap();
        assert!(
            session
                .apply(b"not an update".to_vec(), Vec::new())
                .await
                .is_err()
        );
        assert_eq!(session.snapshot().await.unwrap(), before);
        // The cloud can't tell the person this, so the network log does.
        let events = session.peer().events();
        let failed = events.last().expect("the failure was not recorded");
        assert_eq!(failed.level, Level::Problem);
        assert!(
            failed
                .message
                .starts_with("couldn't save the page's changes")
        );
    }

    fn local() -> Option<SocketAddr> {
        Some(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
    }

    /// A second device, blank, that can dial the session's endpoint.
    async fn guest(server: &quiddity_node::Server) -> (Peer, iroh::Endpoint, EndpointAddr) {
        let key = iroh::SecretKey::generate();
        let guest = Peer::new(
            Graph::blank(),
            Allowed::Only(HashSet::from([server.endpoint().id()])),
            key.public().to_string(),
        );
        let endpoint = quiddity_node::bind(key, local()).await.unwrap();
        let addr = EndpointAddr::new(server.endpoint().id())
            .with_ip_addr(server.endpoint().bound_sockets()[0]);
        (guest, endpoint, addr)
    }

    /// A session on the network, and a second device let in and connected,
    /// having caught up.
    async fn joined(
        session: &Session,
    ) -> (quiddity_node::Server, Peer, tokio::task::JoinHandle<()>) {
        let server = quiddity_node::serve(session.peer(), session.store().key().unwrap(), local())
            .await
            .unwrap();
        let (guest, endpoint, addr) = guest(&server).await;

        // Nobody has let the guest in.
        let refused = guest
            .connect(&endpoint, addr.clone(), Some(Duration::from_secs(2)))
            .await;
        assert!(refused.is_err());

        session.allow(&guest_id(&endpoint)).unwrap();
        let (peer, connect_to) = (guest.clone(), endpoint.clone());
        let connection = tokio::spawn(async move {
            drop(peer.connect(&connect_to, addr, None).await);
        });
        wait_for("the guest to join", || {
            guest.graph().version() == session.peer().graph().version()
                && !session.peer().present().is_empty()
        })
        .await;
        (server, guest, connection)
    }

    /// A session with no graph is told which it is being sent, and has it once
    /// it says so.
    #[tokio::test]
    async fn a_joining_session_says_what_it_is_offered_before_it_takes_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graph");
        let session = Session::create(&path, keys(&path), true).await.unwrap();
        let server = quiddity_node::serve(session.peer(), session.store().key().unwrap(), local())
            .await
            .unwrap();
        let key = iroh::SecretKey::generate();
        let device = key.public().to_string();
        let home = Peer::new(Graph::new(), Allowed::Any, device.clone());
        home.graph().create_entity("Notes", &[]).unwrap();
        home.graph().commit();
        let endpoint = quiddity_node::bind(key, local()).await.unwrap();
        let addr = EndpointAddr::new(server.endpoint().id())
            .with_ip_addr(server.endpoint().bound_sockets()[0]);
        session.allow(&device).unwrap();
        let (peer, connect_to) = (home.clone(), endpoint.clone());
        let connection = tokio::spawn(async move {
            drop(peer.connect(&connect_to, addr, None).await);
        });

        let offers = || session.sync_details().offers;
        wait_for("the offer", || !offers().is_empty()).await;
        let offer = Offer {
            device: device.clone(),
            graph: home.graph().graph_id().map(|id| id.to_string()),
            pages: 1,
            names: Vec::new(),
        };
        assert_eq!(offers(), [offer]);
        assert!(session.joining());
        session.peer().accept_graph(&device);
        wait_for("the graph", || !session.joining()).await;
        connection.abort();
        server.shutdown().await.unwrap();
    }

    /// What the UI pushes reaches a device that has been let in, as it
    /// happens.
    #[tokio::test]
    async fn the_uis_edits_reach_other_devices() {
        let dir = tempfile::tempdir().unwrap();
        let session = open(dir.path()).await.unwrap();
        let (server, guest, connection) = joined(&session).await;

        let ui = Graph::from_snapshot(&session.snapshot().await.unwrap()).unwrap();
        let before = ui.version();
        let page = ui.create_entity("Typed in the UI", &[]).unwrap();
        ui.commit();
        session
            .apply(ui.updates_since(&before).unwrap(), Vec::new())
            .await
            .unwrap();
        wait_for("the edit to arrive", || {
            guest
                .graph()
                .entity_name(page)
                .is_ok_and(|n| n == "Typed in the UI")
        })
        .await;

        connection.abort();
        server.shutdown().await.unwrap();
    }

    /// A save that fails is the page's error to retry, but the edit is in the
    /// graph and the other devices get it all the same.
    #[tokio::test]
    async fn an_edit_that_could_not_be_saved_still_reaches_other_devices() {
        let dir = tempfile::tempdir().unwrap();
        let session = open(dir.path()).await.unwrap();
        let (server, guest, connection) = joined(&session).await;
        let ui = Graph::from_snapshot(&session.snapshot().await.unwrap()).unwrap();
        let before = ui.version();
        let page = ui
            .create_entity("Typed while the disk failed", &[])
            .unwrap();
        ui.commit();

        // Take the file's place with a directory, which SQLite can't open.
        let file = dir.path().join("graph.quiddity");
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();

        assert!(
            session
                .apply(ui.updates_since(&before).unwrap(), Vec::new())
                .await
                .is_err()
        );
        wait_for("the edit to arrive", || {
            guest
                .graph()
                .entity_name(page)
                .is_ok_and(|n| n == "Typed while the disk failed")
        })
        .await;

        connection.abort();
        server.shutdown().await.unwrap();
    }

    /// The cloud says so when nothing is being kept, and stops saying so once
    /// something is.
    #[tokio::test]
    async fn a_save_that_fails_is_in_the_sync_details_until_one_works() {
        let dir = tempfile::tempdir().unwrap();
        let session = open(dir.path()).await.unwrap();
        let ui = Graph::from_snapshot(&session.snapshot().await.unwrap()).unwrap();
        let push = |name: &str| {
            let before = ui.version();
            ui.create_entity(name, &[]).unwrap();
            ui.commit();
            session.apply(ui.updates_since(&before).unwrap(), Vec::new())
        };
        assert_eq!(session.sync_details().save_problem, None);

        let file = dir.path().join("graph.quiddity");
        let kept = dir.path().join("kept");
        std::fs::rename(&file, &kept).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(push("Lost").await.is_err());
        assert!(session.sync_details().save_problem.is_some());

        std::fs::remove_dir(&file).unwrap();
        std::fs::rename(&kept, &file).unwrap();
        push("Kept").await.unwrap();
        assert_eq!(session.sync_details().save_problem, None);
    }

    /// An edit pushed as typing in a block nobody else has open waits; it goes
    /// when the user moves on, or at once if someone has the block open.
    #[tokio::test]
    async fn typing_is_held_back_until_it_is_seen_or_over() {
        let dir = tempfile::tempdir().unwrap();
        let session = open(dir.path()).await.unwrap();
        session.peer().set_edit_idle(Duration::from_mins(1));
        let (server, guest, connection) = joined(&session).await;
        let ui = Graph::from_snapshot(&session.snapshot().await.unwrap()).unwrap();

        let type_in = async |name: &str, block: &str| {
            let before = ui.version();
            let page = ui.create_entity(name, &[]).unwrap();
            ui.commit();
            let updates = ui.updates_since(&before).unwrap();
            session
                .apply(updates, vec![block.to_owned()])
                .await
                .unwrap();
            page
        };
        let arrived = |page| guest.graph().entity_name(page).is_ok();

        // Typing in a block the user has open, and nobody else has: held.
        session.set_focus(&["a".to_owned()]);
        let first = type_in("Held", "a").await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(!arrived(first), "held back while typing");

        // Moving to another block ends it.
        session.set_focus(&["b".to_owned()]);
        wait_for("the typing to be sent", || arrived(first)).await;

        // A block someone else has open: sent as it is typed.
        guest.set_focus(["b"]);
        wait_for("the guest to be seen in the block", || {
            session.peer().watched("b")
        })
        .await;
        let second = type_in("Seen", "b").await;
        wait_for("the watched typing to arrive", || arrived(second)).await;

        connection.abort();
        server.shutdown().await.unwrap();
    }

    /// The blocks the user has open are what other devices see.
    #[tokio::test]
    async fn the_open_blocks_are_seen_by_other_devices() {
        let dir = tempfile::tempdir().unwrap();
        let session = open(dir.path()).await.unwrap();
        let (server, guest, connection) = joined(&session).await;

        session.set_focus(&["a".to_owned(), "b".to_owned()]);
        wait_for("the guest to see them", || {
            guest.watched("a") && guest.watched("b")
        })
        .await;
        session.set_focus(&[]);
        wait_for("the guest to see none", || !guest.watched("a")).await;

        connection.abort();
        server.shutdown().await.unwrap();
    }

    fn guest_id(endpoint: &iroh::Endpoint) -> String {
        endpoint.id().to_string()
    }

    async fn wait_for(what: &str, condition: impl Fn() -> bool) {
        let wait = async {
            while !condition() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), wait)
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
    }

    /// A device that has joined a graph lists the others; one that hasn't
    /// has nothing to list them in, so trusts them for now. Either way the ID
    /// has to be one.
    #[tokio::test]
    async fn allowing_a_device_lists_it_or_trusts_it() {
        let id = iroh::SecretKey::generate().public().to_string();

        let joined = open(tempfile::tempdir().unwrap().path()).await.unwrap();
        joined.allow(&id).unwrap();
        assert!(joined.peer().graph().devices().iter().any(|d| d.id == id));
        assert!(matches!(
            joined.allow("not a device"),
            Err(Error::Device(quiddity_node::AllowError::NotADevice(_)))
        ));

        let dir = tempfile::tempdir().unwrap();
        store(dir.path()).init(true).await.unwrap();
        let blank = open(dir.path()).await.unwrap();
        blank.allow(&id).unwrap();
        assert!(blank.peer().graph().devices().is_empty());
    }

    /// A graph that can't be read stops the session opening, and each way of
    /// going on does what it says without deleting what is there.
    #[tokio::test]
    async fn a_damaged_graph_can_be_recovered_from() {
        let damaged = async |dir: &Path| {
            store(dir).init(false).await.unwrap();
            std::fs::write(dir.join("graph.quiddity"), b"not a snapshot").unwrap();
        };
        let kept = |dir: &Path| {
            std::fs::read_dir(dir)
                .unwrap()
                .filter(|e| {
                    let name = e.as_ref().unwrap().file_name();
                    name.to_string_lossy()
                        .starts_with("graph.quiddity.damaged-")
                })
                .count()
        };

        let dir = tempfile::tempdir().unwrap();
        damaged(dir.path()).await;
        assert!(open(dir.path()).await.is_err());
        assert!(recover(dir.path(), Recovery::Retry).await.is_err());
        assert_eq!(kept(dir.path()), 0, "retrying changes nothing");

        let blank = recover(dir.path(), Recovery::Blank).await.unwrap();
        assert_eq!(blank.peer().graph().version(), Version::default());
        assert_eq!(kept(dir.path()), 1);
        assert_eq!(
            std::fs::read(
                std::fs::read_dir(dir.path())
                    .unwrap()
                    .map(|e| e.unwrap().path())
                    .find(|p| p.to_string_lossy().contains(".damaged-"))
                    .unwrap()
            )
            .unwrap(),
            b"not a snapshot"
        );

        let dir = tempfile::tempdir().unwrap();
        damaged(dir.path()).await;
        let fresh = recover(dir.path(), Recovery::Fresh).await.unwrap();
        assert_ne!(fresh.peer().graph().version(), Version::default());
        assert_eq!(kept(dir.path()), 1);
        // And it opens as any graph does now.
        drop(fresh);
        open(dir.path()).await.unwrap();
    }

    #[tokio::test]
    async fn the_sync_details_carry_this_devices_id_and_the_networks_log() {
        let dir = tempfile::tempdir().unwrap();
        let session = open(&dir.path().join("graph")).await.unwrap();
        assert!(session.sync_details().log.is_empty());
        session
            .peer()
            .record(Level::Problem, Some("them"), "no".to_owned());
        let details = session.sync_details();
        assert_eq!(details.device, session.device_id().unwrap());
        let [event] = details.log.as_slice() else {
            panic!("{:?}", details.log);
        };
        assert_eq!(
            (event.level, event.device.as_deref(), event.message.as_str()),
            ("problem", Some("them"), "no")
        );
    }

    #[tokio::test]
    async fn the_device_id_is_the_endpoint_id() {
        let dir = tempfile::tempdir().unwrap();
        let session = open(dir.path()).await.unwrap();
        let key = session.store().key().unwrap();
        let id = session.device_id().unwrap();
        assert_eq!(id, key.public().to_string());
        // The same on the next start: the key is kept.
        drop(session);
        let again = open(dir.path()).await.unwrap();
        assert_eq!(again.device_id().unwrap(), id);
    }

    /// Starts a UI replica from the session, as the app does.
    async fn ui_replica(session: &Session) -> Graph {
        Graph::from_snapshot(&session.snapshot().await.unwrap()).unwrap()
    }

    /// Another device's edit, as it arrives at the session's graph.
    async fn from_elsewhere(session: &Session, name: &str) -> quiddity_core::BlockId {
        let other = Graph::from_snapshot(&session.snapshot().await.unwrap()).unwrap();
        let before = other.version();
        let page = other.create_entity(name, &[]).unwrap();
        other.commit();
        session
            .peer()
            .graph()
            .import(&other.updates_since(&before).unwrap())
            .unwrap();
        page
    }

    /// Changes that come from other devices are sent to the UI once, and
    /// leave it with the same graph.
    #[tokio::test]
    async fn other_devices_changes_reach_the_ui_once() {
        let dir = tempfile::tempdir().unwrap();
        let session = open(dir.path()).await.unwrap();
        let ui = ui_replica(&session).await;
        assert_eq!(session.ui_updates().await.unwrap(), None, "nothing yet");

        let page = from_elsewhere(&session, "From another device").await;
        let updates = session
            .ui_updates()
            .await
            .unwrap()
            .expect("something to send");
        ui.import(&updates).unwrap();
        assert_eq!(ui.entity_name(page).unwrap(), "From another device");
        assert_eq!(ui.version(), session.peer().graph().version());
        assert_eq!(session.ui_updates().await.unwrap(), None, "and only once");
    }

    /// What was sent is only taken to have arrived until the UI says otherwise.
    #[tokio::test]
    async fn a_ui_that_missed_something_is_sent_it_again() {
        let dir = tempfile::tempdir().unwrap();
        let session = open(dir.path()).await.unwrap();
        let ui = ui_replica(&session).await;
        let missed = from_elsewhere(&session, "Missed").await;
        session
            .ui_updates()
            .await
            .unwrap()
            .expect("lost on the way");
        from_elsewhere(&session, "Later").await;
        let later = session.ui_updates().await.unwrap().unwrap();
        assert!(ui.import(&later).is_err(), "it rests on what was missed");

        session.ui_is_at(&ui.version().encode()).unwrap();
        ui.import(&session.ui_updates().await.unwrap().unwrap())
            .unwrap();
        assert_eq!(ui.entity_name(missed).unwrap(), "Missed");
        assert_eq!(ui.version(), session.peer().graph().version());
        assert!(session.ui_is_at(b"not a version").is_err());
    }

    /// A device that joins a compacted graph holds it from a snapshot, which
    /// the UI, still blank, must be given whole: updates from nothing would
    /// never apply.
    #[tokio::test]
    async fn a_blank_ui_is_given_a_compacted_graph_whole() {
        let dir = tempfile::tempdir().unwrap();
        store(dir.path()).init(true).await.unwrap();
        let session = open(dir.path()).await.unwrap();
        let ui = ui_replica(&session).await;
        assert_eq!(ui.version(), Version::default());

        let source = Graph::new();
        source.create_block(None, None, "before").unwrap();
        source.commit();
        let at = source.version();
        source.create_block(None, None, "after").unwrap();
        source.commit();
        let compacted = Graph::from_snapshot(&source.shallow_snapshot(&at).unwrap()).unwrap();
        session
            .peer()
            .graph()
            .import(&compacted.snapshot().unwrap())
            .unwrap();

        ui.import(&session.ui_updates().await.unwrap().unwrap())
            .unwrap();
        assert_eq!(ui.version(), session.peer().graph().version());
        assert_eq!(session.ui_updates().await.unwrap(), None);
    }

    /// What the UI pushed is not sent back to it. Saving records the device
    /// in the graph, which the UI has not seen, so something small may follow
    /// a push; once the UI has it, there is nothing.
    #[tokio::test]
    async fn the_uis_own_edits_do_not_come_back() {
        let dir = tempfile::tempdir().unwrap();
        let session = open(dir.path()).await.unwrap();
        let ui = ui_replica(&session).await;
        let untouched = ui_replica(&session).await;
        let before = ui.version();
        let page = ui.create_entity("Typed in the UI", &[]).unwrap();
        ui.commit();
        session
            .apply(ui.updates_since(&before).unwrap(), Vec::new())
            .await
            .unwrap();

        if let Some(record) = session.ui_updates().await.unwrap() {
            // The record rests on the edit, so a replica that never saw the
            // edit can't take it: the edit is not in it.
            assert!(untouched.import(&record).is_err(), "the edit came back");
            ui.import(&record).unwrap();
        }
        assert_eq!(ui.version(), session.peer().graph().version());
        assert_eq!(session.ui_updates().await.unwrap(), None);
        assert_eq!(ui.entity_name(page).unwrap(), "Typed in the UI");

        // Nor does it hide what came from elsewhere in between.
        from_elsewhere(&session, "Meanwhile").await;
        assert!(session.ui_updates().await.unwrap().is_some());
    }

    /// A UI that starts over is given everything again, and told only what
    /// is newer than that.
    #[tokio::test]
    async fn a_ui_that_starts_over_is_not_sent_what_it_has() {
        let dir = tempfile::tempdir().unwrap();
        let session = open(dir.path()).await.unwrap();
        from_elsewhere(&session, "Before the reload").await;
        let fresh = ui_replica(&session).await;
        assert_eq!(session.ui_updates().await.unwrap(), None);

        let page = from_elsewhere(&session, "After").await;
        fresh
            .import(&session.ui_updates().await.unwrap().unwrap())
            .unwrap();
        assert_eq!(fresh.entity_name(page).unwrap(), "After");
    }

    /// The UI's word for how this device stands with the others, from nothing
    /// to listed to connected to seen.
    #[tokio::test]
    async fn the_sync_state_is_named_for_the_ui() {
        let dir = tempfile::tempdir().unwrap();
        let session = open(dir.path()).await.unwrap();
        assert_eq!(session.sync_details().state, "alone");

        let (server, guest, connection) = joined(&session).await;
        wait_for("them to be up to date", || {
            session.sync_details().state == "synced"
        })
        .await;

        guest.set_focus(["a"]);
        wait_for("the guest to be seen", || {
            session.sync_details().state == "present"
        })
        .await;

        connection.abort();
        server.shutdown().await.unwrap();
        wait_for("the connection to go", || {
            session.sync_details().state == "connecting"
        })
        .await;
    }

    /// A file put in comes back out under the hash of its bytes, and what
    /// isn't there, or isn't a hash, is refused rather than made up.
    #[tokio::test]
    async fn a_file_is_kept_by_its_hash() {
        let dir = tempfile::tempdir().unwrap();
        let session = open(dir.path()).await.unwrap();
        session.keep_blobs().unwrap();
        let bytes: Vec<u8> = (0..300_000u32).map(|i| (i % 253) as u8).collect();

        let hash = session.put_blob(bytes.clone()).await.unwrap();
        assert_eq!(hash, quiddity_node::blobs::Hash::new(&bytes).to_string());
        assert_eq!(session.put_blob(bytes.clone()).await.unwrap(), hash);
        assert_eq!(session.blob(&hash).await.unwrap(), bytes);

        let absent = quiddity_node::blobs::Hash::new(b"absent").to_string();
        assert!(matches!(session.blob(&absent).await, Err(Error::Blob(_))));
        let asked = vec![hash, absent.clone()];
        assert_eq!(session.lacking(asked).await.unwrap(), [absent]);
        assert!(matches!(
            session.blob("not a hash").await,
            Err(Error::NotAHash(_))
        ));
    }

    /// A device whose store couldn't be opened still runs, and says so.
    #[tokio::test]
    async fn without_a_store_files_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let session = open(dir.path()).await.unwrap();
        assert!(matches!(
            session.put_blob(b"x".to_vec()).await,
            Err(Error::NoBlobs)
        ));
        let hash = quiddity_node::blobs::Hash::new(b"x").to_string();
        assert!(matches!(session.blob(&hash).await, Err(Error::NoBlobs)));
    }

    /// The whole of it: a file put in the shell and named by the UI's edit
    /// reaches another device that keeps blobs, with the graph that names it.
    #[tokio::test]
    async fn a_file_the_ui_names_reaches_other_devices() {
        use quiddity_node::blobs::Blobs;

        let (home_dir, guest_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let home = open(home_dir.path()).await.unwrap();
        home.keep_blobs().unwrap();
        let bytes: Vec<u8> = (0..200_000u32).map(|i| (i % 249) as u8).collect();
        let hash = home.put_blob(bytes.clone()).await.unwrap();

        // The UI says in the graph what the file is, as an edit like any other.
        let ui = Graph::from_snapshot(&home.snapshot().await.unwrap()).unwrap();
        let before = ui.version();
        let file = ui.create_block(None, None, "data.bin").unwrap();
        let asset = quiddity_core::Asset {
            hash: hash.clone(),
            mime: "application/octet-stream".into(),
            size: bytes.len() as u64,
            name: Some("data.bin".into()),
        };
        ui.create_block(Some(file), None, &asset.line()).unwrap();
        ui.commit();
        home.apply(ui.updates_since(&before).unwrap(), Vec::new())
            .await
            .unwrap();

        let server = quiddity_node::serve(home.peer(), home.store().key().unwrap(), local())
            .await
            .unwrap();
        let key = iroh::SecretKey::generate();
        let guest = Peer::new(
            Graph::blank(),
            Allowed::Only(HashSet::new()),
            key.public().to_string(),
        );
        let guest_blobs = Blobs::open(guest_dir.path()).unwrap();
        guest.set_blobs(guest_blobs.clone());
        let guest_server = quiddity_node::serve(&guest, key, local()).await.unwrap();

        // Each device lists the other, as when pairing.
        home.allow(&guest_server.endpoint().id().to_string())
            .unwrap();
        guest.admit(&server.endpoint().id().to_string()).unwrap();
        let to = EndpointAddr::new(server.endpoint().id())
            .with_ip_addr(server.endpoint().bound_sockets()[0]);
        let (peer, endpoint) = (guest.clone(), guest_server.endpoint().clone());
        let connection = tokio::spawn(async move {
            drop(peer.connect(&endpoint, to, None).await);
        });

        let hash: quiddity_node::blobs::Hash = hash.parse().unwrap();
        let arrives = async {
            while !guest_blobs.has(hash).await.unwrap() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), arrives)
            .await
            .expect("the file reaches the other device");
        assert_eq!(guest_blobs.get(hash).await.unwrap().to_vec(), bytes);

        connection.abort();
        server.shutdown().await.unwrap();
        guest_server.shutdown().await.unwrap();
    }
}
