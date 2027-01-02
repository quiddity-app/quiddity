//! Syncing a graph with other devices over iroh.
//!
//! A [`Peer`] owns a graph and runs a [`quiddity_sync::Session`] over every
//! connection, in either direction. When the graph changes, whether by a
//! local edit or by updates from one peer, every connection is flushed, so
//! a peer in the middle relays between the others. The headless sync node
//! is just a peer that is always on.
//!
//! The same connections carry presence: which blocks each device has open.
//! It is kept in memory, apart from the graph.
//!
//! Typing is not sent keystroke by keystroke to devices that can't see it:
//! see [`Peer::edited`].

// Proving that futures holding loro's handlers are `Send` takes the compiler
// deeper than the default limit since loro 1.21.4.
#![recursion_limit = "256"]

pub mod blob_store;
pub mod blobs;
pub mod debug_http;
pub mod events;
pub mod gc;
pub mod history_blobs;
pub mod keyring;
mod link_new;
pub mod logseq;
pub mod mcp;
mod nearby;
mod offers;
pub mod picks;
pub mod places;
mod recorder;
pub mod rejoin;
pub mod store;
mod tidier;
mod tiers;

use parking_lot::{Mutex, MutexGuard};
use std::borrow::Borrow;
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use events::{Events, Level};
pub use history_blobs::{
    BlockChange, ChangeReport, CommitChanges, CommitChangesError, CommitChangesReport,
    EntityContent, Written, commit_changes,
};
use history_blobs::{Claim, Held};
use iroh::endpoint::{
    ApplicationClose, Connection, ConnectionError, ReadError, RecvStream, SendStream, WriteError,
    presets,
};
use iroh::protocol::{AcceptError, IncomingFilterOutcome, ProtocolHandler, Router};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, SecretKey, TransportAddr, Watcher};
use jiff::Timestamp;
pub use offers::Offer;
use offers::{Answer, Offers};
use picks::Picks;
use quiddity_core::{
    Arrived, Asset, AvailabilityTier, BlockId, Commit, CommitKey, DeviceId, Graph, IdError, Index,
    NodeId, Turns, Version, join_properties_blocks, left_to_merge, merge_duplicates, settle_names,
};
use quiddity_offload::offload;
use quiddity_sync::{
    DecodeError, FrameError, FrameReader, Habits, Message, Presence, Record, Session, State,
    frame_header,
};
use recorder::Recorder;
pub use recorder::new_authors;
use tidier::Tidier;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinSet;
use tracing::{debug, error, info, instrument, warn};

/// The protocol's name, negotiated when connecting.
pub const ALPN: &[u8] = b"quiddity/sync/3";

/// How long to wait before dialling a listed device again, at first and at
/// most (it doubles in between, so a device that is off isn't pestered).
///
/// The ceiling is long because the devices that are often away, a phone, will
/// dial in when they are back; this is only the way to find one that can't.
/// Starting the app and a change of network begin again at the minimum.
const REDIAL_MIN: Duration = Duration::from_secs(10);
const REDIAL_MAX: Duration = Duration::from_hours(24);

/// The longest wait before dialling a device that says it hasn't let this one
/// in. Someone may list it at any moment, so this is far shorter than
/// [`REDIAL_MAX`], and far longer than [`REDIAL_MIN`], which an unlisted device
/// would otherwise go on being refused at.
const UNLISTED_MAX: Duration = Duration::from_mins(5);

/// The longest such wait on a device with no graph yet, which only dials one
/// that somebody has just told it of, and is waiting to be let in by.
const JOINING_MAX: Duration = Duration::from_secs(30);

/// How long to wait for a connection to be made, before giving up and, for a
/// dialler, trying again. Waiting out a dead address takes much longer.
const HANDSHAKE: Duration = Duration::from_secs(10);

/// How long a one-off sync waits for a device that has gone quiet while it
/// still owes something. It may be putting a large graph's history together,
/// so this is generous.
const STALLED: Duration = Duration::from_mins(1);

/// How long to wait before looking again for blobs that no connected device
/// has given us.
const BLOB_RETRY: Duration = Duration::from_secs(30);

/// How long after the last keystroke an edit nobody is watching is sent.
const EDIT_IDLE: Duration = Duration::from_secs(2);

/// The code a device closes a connection with when it doesn't let the peer in:
/// it is neither listed in the graph nor let in for now.
const NOT_LISTED: u32 = 1;

/// The code a device closes a connection with when the peer is behind its
/// history, so the peer can say why rather than that the connection went.
const BEHIND: u32 = 2;

/// The code a device closes a connection with when the peer holds another
/// graph, for the same reason.
const OTHER_GRAPH: u32 = 3;

/// The code a device closes a connection with when the peer says it is a
/// device other than the one its connection proves it to be.
const OTHER_DEVICE: u32 = 4;

/// The code a device closes a connection with when the peer edits as the same
/// node, so that both know they are copies and not only the first to notice.
const TWIN: u32 = 5;

/// What a connection closes with when the graph says that the other device has
/// been removed, so that its person can be told, and not left to wonder why
/// nothing syncs.
const REMOVED: u32 = 6;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Connect(#[from] iroh::endpoint::ConnectError),
    #[error(transparent)]
    Connection(#[from] ConnectionError),
    #[error(transparent)]
    Read(#[from] ReadError),
    #[error(transparent)]
    Write(#[from] WriteError),
    #[error(transparent)]
    Frame(#[from] FrameError),
    #[error(transparent)]
    Decode(#[from] DecodeError),
    #[error(transparent)]
    Sync(#[from] quiddity_sync::Error),
    #[error("timed out making the connection")]
    TimedOut,
    #[error("the peer never said what it has, so nothing was synced")]
    Silent,
    #[error("the peer stopped sending before this device had all its changes")]
    Unfinished,
    #[error("the peer never confirmed that it has this device's changes")]
    Unconfirmed,
    #[error("the peer's graph uses schema {0:?}, which this build can't sync with")]
    Incompatible(Option<i64>),
    #[error("this device turned down the graph")]
    Declined,
    #[error("the peer holds another graph, and this device won't merge two")]
    OtherGraph,
    /// The peer found it, and said so. This device finding it is
    /// [`quiddity_core::Error::Twin`].
    #[error(
        "the peer says that it and this device are copies of one replica, and have both been edited since"
    )]
    Twin,
    #[error(
        "the peer says it is {id}, which isn't the device at the other end",
        id = DeviceId::written(.0)
    )]
    OtherDevice(String),
    #[error("this device is behind the peer's history: it needs to start again from a snapshot")]
    Behind,
    #[error("the peer is behind this device's history: it needs to start again from a snapshot")]
    PeerBehind,
    #[error("this device has been removed from the graph, so the peer won't let it in")]
    Removed,
    #[error("the peer has been removed from the graph: `allow` it to let it in again")]
    PeerRemoved,
    #[error("the peer hasn't let this device in: it needs to add this device's ID")]
    NotListed,
}

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("{} already holds a graph", .0.display())]
    Exists(PathBuf),
    /// There is no graph to load: `init` makes one.
    #[error("{} holds no graph: create one with `init`", .0.display())]
    Missing(PathBuf),
    /// A graph from before it was one file, which 0.1.0 was the last to read.
    #[error(
        "{} holds a graph from before 0.1.0, as graph.loro, which this build can't read: open it once with 0.1.0, which converts it", .0.display()
    )]
    OldLayout(PathBuf),
    /// A file is there, but it isn't a graph this build can read.
    #[error("{} is not a graph this build can read: {}", .0.display(), .1)]
    Unreadable(PathBuf, String),
    /// Another process has the graph open to edit it, and two must not: they
    /// would edit as the same node, and one's changes would shadow the other's.
    #[error("{} is open in another process: stop that first, as only one may edit a graph at a time", .0.display())]
    InUse(PathBuf),
    /// The graph was replaced by one that others hold and this device's edits
    /// (see [`rejoin`]), and this is an edit to the old one.
    #[error("this graph has been replaced: open it again to edit it")]
    Replaced,
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// This device's key is there but isn't one: it is never replaced.
    #[error("this device's key, in {}, can't be used: {}", .0.display(), .1)]
    DeviceKey(PathBuf, String),
    #[error("the graph's file: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error(transparent)]
    Graph(#[from] quiddity_core::Error),
}

/// Which devices may connect.
///
/// The graph's device list is the standing answer: a device listed there
/// may always connect, whatever else is said here. `Only` adds devices that
/// aren't listed yet, which is how the first is let in; a device that
/// connects is listed (see `Session`), so from then on the graph says so,
/// to every device. The list decides who may connect, not whose edits are
/// kept: edits are merged whoever made them.
#[derive(Debug, Clone)]
pub enum Allowed {
    Any,
    Only(HashSet<EndpointId>),
}

#[derive(Debug, thiserror::Error)]
pub enum AllowError {
    #[error(transparent)]
    NotADevice(#[from] IdError),
    #[error("this device has not joined a graph yet: sync before authorising others")]
    NotJoined,
    #[error(transparent)]
    Graph(#[from] quiddity_core::Error),
}

/// Reads a device's ID as a person gives it: written (`qdi_…`), or bare, as
/// they were shown before. A mistyped one is caught here, by its checksum,
/// rather than by never connecting.
pub fn read_device(text: &str) -> Result<EndpointId, IdError> {
    let id = DeviceId::parse(text.trim())?;
    // Not every 32 bytes are a public key.
    EndpointId::from_bytes(&id.to_bytes()).map_err(|_| IdError::NotAToken {
        expected: DeviceId::KIND,
    })
}

/// A device's ID as it is shown to a person: see [`read_device`].
#[must_use]
pub fn written_device(id: &EndpointId) -> String {
    DeviceId::from_bytes(*id.as_bytes()).to_string()
}

/// Lists `device` in the graph, so that every device that has this edit
/// lets it connect, even if it had been removed. Nothing is recorded for a blank replica: an edit with
/// nothing beneath it couldn't be applied by a compacted device.
///
/// Until the device has synced and recorded what it has stored, no device
/// compacts past what it might lack.
pub fn allow_device(graph: &Graph, device: &str, now: Timestamp) -> Result<(), AllowError> {
    if graph.version() == Version::default() {
        return Err(AllowError::NotJoined);
    }
    graph.admit_device(device, now)?;
    Ok(())
}

/// The files the graph names, kept from one look to the next.
#[derive(Debug, Default)]
struct NamedFiles {
    /// The version they were read at.
    seen: Version,
    /// Each block that names a file, and the file.
    named: HashMap<BlockId, blobs::Hash>,
    /// How many times the whole graph has been read for them.
    reads: u64,
}

impl NamedFiles {
    /// Reads what the block `id`, holding `text`, names.
    fn read(&mut self, id: BlockId, text: &str) {
        let hash = Asset::in_block(text)
            .and_then(Result::ok)
            .and_then(|asset| asset.hash.parse().ok());
        match hash {
            Some(hash) => self.named.insert(id, hash),
            None => self.named.remove(&id),
        };
    }
}

/// What [`Peer::tidy`] has looked at for things to merge.
#[derive(Debug, Default)]
struct Merged {
    /// The version looked at.
    seen: Version,
    /// What a change made by this device has to have known for the graph not
    /// to need reading again.
    known: Version,
    /// Blocks and entities which writing in could need a merge, however it is
    /// written.
    watched: BTreeSet<BlockId>,
    /// How many times it has been read whole.
    reads: u64,
}

/// A graph, shared with every device it is connected to.
#[derive(Debug, Clone)]
pub struct Peer {
    inner: Arc<Inner>,
}

#[derive(Debug)]
struct Inner {
    /// This device's ID in the graph's device list.
    device: String,
    graph: Graph,
    /// Cuts and records this device's commits: see [`Peer::record_history`].
    recorder: Recorder,
    /// Folds this device's old commits away: see [`Peer::tidy`].
    tidier: Tidier,
    /// Held while duplicates are merged: moving their lines reads text and
    /// writes it back, so two merges at once could write back what the other
    /// had just moved. See [`Peer::tidy`].
    merging: Mutex<Merged>,
    /// Lets one [`Peer::tidy`] onto Rayon's pool at a time. Indexing the graph
    /// waits for other threads of the pool while `merging` is held, and a
    /// waiting thread runs whatever is queued: a second tidy run there would
    /// wait for `merging` on the thread that holds it, for ever.
    tidying: Arc<tokio::sync::Mutex<()>>,
    /// The files the graph names: see [`Peer::named_files`].
    files: Mutex<NamedFiles>,
    allowed: Allowed,
    /// Devices let in for now, not listed in the graph: see [`Peer::trust`].
    trusted: Mutex<HashSet<EndpointId>>,
    /// The graphs offered to this device, if it asks before taking one: see
    /// [`Peer::ask_before_joining`].
    offers: Mutex<Offers>,
    /// Bumped when a person answers an offer, so the connection it came by
    /// goes on.
    answers: watch::Sender<u64>,
    /// Bumped when a device is trusted, so the dialler picks it up.
    trust_changes: watch::Sender<u64>,
    /// Bumped whenever the graph changes, so that it is saved.
    changes: watch::Sender<u64>,
    /// Why the last attempt to save the graph failed, until one succeeds.
    save_problem: Mutex<Option<String>>,
    /// The devices that have refused to sync with this one, or that this one
    /// has refused, and why: until one of them connects. See [`Refusal`].
    refused: Mutex<BTreeMap<String, Refusal>>,
    /// Bumped when the changes so far are to be sent, so every connection
    /// flushes. It follows `changes` except while edits are held back.
    publish: watch::Sender<u64>,
    gate: Mutex<Gate>,
    dialling: Mutex<Dialling>,
    /// Which devices are dialled before which: see [`Peer::set_tier`].
    tiering: Mutex<Tiering>,
    /// Bumped when `tiering` changes, or a device comes or goes, so dialling
    /// tasks that are waiting their turn look again.
    tiering_changes: watch::Sender<u64>,
    /// Bumped when a device is heard on the local network, or no longer is.
    nearby_changes: watch::Sender<u64>,
    /// Bumped to start the waits between dialling attempts again from the
    /// shortest, without dialling any sooner than that: see [`Peer::restart_tiers`].
    delay_resets: watch::Sender<u64>,
    /// Bumped when any device's connection ends, so dialling tasks look at
    /// their own device's epoch.
    link_changes: watch::Sender<u64>,
    /// Bumped by [`Peer::retry_now`], so every dialler starts its waits again.
    redial_resets: watch::Sender<u64>,
    /// Bumped by [`Peer::retry_refused`].
    refused_retries: watch::Sender<u64>,
    /// Bumped when the gate's deadline moves, so connections re-read it.
    gate_changes: watch::Sender<u64>,
    presence: Mutex<PresenceState>,
    /// Bumped whenever presence changes, so every connection announces it.
    presence_changes: watch::Sender<u64>,
    /// What each connected peer is known to have, by connection, for
    /// [`Peer::sync_state`], with the device each connection is to.
    syncs: Mutex<BTreeMap<u64, (String, Version)>>,
    next_link: AtomicU64,
    /// Bumped whenever [`Peer::sync_state`] may have changed.
    status_changes: watch::Sender<u64>,
    /// The bytes of the graph's binaries, if this device keeps them.
    blobs: Mutex<Option<blobs::Blobs>>,
    /// Where to ask for blobs to be fetched now, while this peer is served with
    /// a blob store: see [`Peer::answer_asks`].
    asks: Mutex<Option<mpsc::UnboundedSender<Ask>>>,
    /// What has been picked, if this device keeps that.
    picks: OnceLock<Arc<Picks>>,
    /// What has lately happened on the network: see [`Peer::events`].
    events: Mutex<Events>,
}

/// Blobs somebody is waiting for.
#[derive(Debug)]
struct Ask {
    hashes: Vec<blobs::Hash>,
    /// Told whether every one of them is here now.
    done: oneshot::Sender<bool>,
}

/// Edits held back because nobody else has their block open.
#[derive(Debug)]
struct Gate {
    /// The blocks with edits that have not been sent.
    pending: BTreeSet<String>,
    /// When they are sent regardless: `idle` after the latest edit.
    deadline: Option<tokio::time::Instant>,
    idle: Duration,
}

/// What decides who is dialled first: see [`tiers`].
#[derive(Debug, Default)]
struct Tiering {
    /// This device's own tier, if it has been told it: see [`Peer::set_tier`].
    own: Option<AvailabilityTier>,
    /// The devices being dialled, with the rank each is dialled as. Those
    /// below `own` aren't among them, unless they are nearby.
    dialled: BTreeMap<String, tiers::Rank>,
    /// The devices heard on the local network: see [`Peer::found_nearby`].
    nearby: BTreeSet<String>,
    /// Counts the times listening for `nearby` has started afresh, so that
    /// what an earlier listener says it has lost is not believed.
    session: u64,
    /// Whether anything is listening for devices on the local network.
    listening: Option<Listening>,
    /// The devices dialled, since tiering was last started again, that
    /// couldn't be reached.
    unreachable: BTreeSet<String>,
    /// The devices whose latest attempt to connect failed, until one of them
    /// connects. Unlike `unreachable` it is not cleared to start the tiers
    /// again: it is what tells [`SyncState::Connecting`] from
    /// [`SyncState::Offline`], and a retry is no reason to stop saying that
    /// the last one failed.
    failed: BTreeSet<String>,
}

/// The wait a device gives those nearby to be heard, before it dials any
/// other, unless no tier is above its own.
#[derive(Debug, Clone, Copy)]
struct Listening {
    until: tokio::time::Instant,
}

/// How long that wait is. mDNS asks again every 700 ms.
const NEARBY_GRACE: Duration = Duration::from_secs(2);

/// How a peer dials: how long it waits between attempts, at first and at
/// most, how long it waits for one to connect, and how long for one that owes
/// it something and has gone quiet.
#[derive(Debug, Clone, Copy)]
struct Dialling {
    min: Duration,
    max: Duration,
    unlisted_max: Duration,
    joining_max: Duration,
    handshake: Duration,
    stalled: Duration,
    grace: Duration,
}

#[derive(Debug)]
struct PresenceState {
    presence: Presence,
    /// How many connections each connected device has. Two devices that
    /// dial each other at once have two.
    links: BTreeMap<String, usize>,
    /// How many connections to each device have ended, whichever side dialled
    /// them, so the dialler can tell that one did while it was waiting or
    /// dialling. A connection coming up needs no count: nothing is dialled
    /// while it lasts, and its ending starts the waits again.
    link_epochs: BTreeMap<String, u64>,
}

/// What has arrived on a connection and not been acted on.
#[derive(Debug, Default)]
struct Incoming {
    reader: FrameReader,
    /// Parts of the peer's graph, in order, waiting for a person to say
    /// whether to take it.
    held: VecDeque<Message>,
}

/// A connection that has been announced as a link in the presence network,
/// and is withdrawn when the connection ends, however it ends.
struct Link<'a> {
    peer: &'a Peer,
    /// Tells this connection from the others, for `Peer::syncs`.
    id: u64,
    device: Option<String>,
}

impl Drop for Link<'_> {
    fn drop(&mut self) {
        self.peer.syncs().remove(&self.id);
        self.peer.offers().remove(self.id);
        if let Some(device) = &self.device {
            self.peer.disconnected(device);
        }
        bump(&self.peer.inner.status_changes);
    }
}

impl Borrow<Graph> for Peer {
    fn borrow(&self) -> &Graph {
        self.graph()
    }
}

impl Peer {
    /// A peer for `graph`, as the device `device` (its ID in the graph's
    /// device list: the endpoint ID, for a real device).
    pub fn new(graph: Graph, allowed: Allowed, device: impl Into<String>) -> Self {
        let device = device.into();
        // Later than any earlier run's, so that a restart's records
        // outrank what peers remember (unless the clock has gone back).
        let epoch = u64::try_from(Timestamp::now().as_microsecond()).unwrap_or(0);
        Self {
            inner: Arc::new(Inner {
                presence: Mutex::new(PresenceState {
                    presence: Presence::new(device.clone(), epoch),
                    links: BTreeMap::new(),
                    link_epochs: BTreeMap::new(),
                }),
                link_changes: watch::Sender::new(0),
                presence_changes: watch::Sender::new(0),
                syncs: Mutex::new(BTreeMap::new()),
                next_link: AtomicU64::new(0),
                status_changes: watch::Sender::new(0),
                blobs: Mutex::new(None),
                asks: Mutex::new(None),
                picks: OnceLock::new(),
                events: Mutex::new(Events::default()),
                gate: Mutex::new(Gate {
                    pending: BTreeSet::new(),
                    deadline: None,
                    idle: EDIT_IDLE,
                }),
                dialling: Mutex::new(Dialling {
                    min: REDIAL_MIN,
                    max: REDIAL_MAX,
                    unlisted_max: UNLISTED_MAX,
                    joining_max: JOINING_MAX,
                    handshake: HANDSHAKE,
                    stalled: STALLED,
                    grace: NEARBY_GRACE,
                }),
                tiering: Mutex::new(Tiering::default()),
                tiering_changes: watch::Sender::new(0),
                nearby_changes: watch::Sender::new(0),
                delay_resets: watch::Sender::new(0),
                redial_resets: watch::Sender::new(0),
                refused_retries: watch::Sender::new(0),
                gate_changes: watch::Sender::new(0),
                publish: watch::Sender::new(0),
                device,
                graph,
                recorder: Recorder::new(),
                tidier: Tidier::new(),
                merging: Mutex::new(Merged::default()),
                tidying: Arc::default(),
                files: Mutex::new(NamedFiles::default()),
                allowed,
                trusted: Mutex::new(HashSet::new()),
                offers: Mutex::new(Offers::default()),
                answers: watch::Sender::new(0),
                trust_changes: watch::Sender::new(0),
                changes: watch::Sender::new(0),
                save_problem: Mutex::new(None),
                refused: Mutex::new(BTreeMap::new()),
            }),
        }
    }

    #[must_use]
    pub fn graph(&self) -> &Graph {
        &self.inner.graph
    }

    /// This device's ID in the graph's device list: the endpoint ID, for a
    /// real device.
    #[must_use]
    pub fn device(&self) -> &str {
        &self.inner.device
    }

    /// Authorises `device` (an endpoint ID) to connect to every device that
    /// shares this graph, by listing it in the graph.
    pub fn allow(&self, device: &str) -> Result<(), AllowError> {
        allow_device(self.graph(), device, Timestamp::now())?;
        self.changed();
        Ok(())
    }

    /// What this peer has lately done on the network, oldest first: who it
    /// dialled, who dialled it, who it refused and why connections ended. It is
    /// for working out why devices don't sync, and says nothing of the graph's
    /// content.
    #[must_use]
    pub fn events(&self) -> Vec<events::Event> {
        self.inner.events.lock().all()
    }

    /// Says whether the graph could be saved: `None` once it was, and why not
    /// if it couldn't, which [`Peer::sync_details`] carries until the next
    /// save works. Whoever is watching the status is told when it changes,
    /// since a connection that is up says nothing of whether anything is kept.
    pub fn set_save_problem(&self, problem: Option<String>) {
        let changed = {
            let mut current = self.inner.save_problem.lock();
            let changed = *current != problem;
            *current = problem;
            changed
        };
        if changed {
            bump(&self.inner.status_changes);
        }
    }

    /// Keeps `message` in [`Peer::events`], and tells whoever is watching the
    /// status, since the log is part of it. The network's owner uses it for
    /// what the peer can't see itself, such as whether the endpoint started.
    pub fn record(&self, level: Level, device: Option<&str>, message: String) {
        self.inner.events.lock().push(level, device, message);
        bump(&self.inner.status_changes);
    }

    /// Records how a connection to `device` ended: a peer going away is
    /// routine, and anything else is why devices may not be syncing.
    fn record_end(&self, device: &str, how: &str, result: &Result<(), Error>) {
        if let Err(e) = result
            && let Some(refusal) = Refusal::of(e)
        {
            warn!(device = %DeviceId::written(device), error = %e, "sync refused: {}", refusal.as_str());
            self.inner.refused.lock().insert(device.to_owned(), refusal);
            bump(&self.inner.status_changes);
        }
        match result {
            Ok(()) => self.record(Level::Info, Some(device), format!("{how} ended")),
            // The other device shut the door on purpose, and said why.
            Err(e) if refused_by_peer(e).is_some() => self.record(
                Level::Problem,
                Some(device),
                format!(
                    "{how} ended: the other device closed it ({})",
                    refused_by_peer(e).unwrap_or_default()
                ),
            ),
            Err(e) if peer_went_away(e) => self.record(
                Level::Info,
                Some(device),
                format!("{how} ended: the connection was lost ({e})"),
            ),
            Err(e) => self.record(Level::Problem, Some(device), format!("{how} ended: {e}")),
        }
    }

    /// Why `device` last wouldn't sync, if it has not connected since.
    fn refusal(&self, device: &str) -> Option<Refusal> {
        self.inner.refused.lock().get(device).copied()
    }

    /// How long to wait before dialling a device again, at first and at
    /// most. One that has refused to sync, or been refused, in a way that only
    /// a person can mend is left for the longest wait at once (see
    /// [`Peer::set_unlisted_redial`] for the exception).
    pub fn set_redial(&self, min: Duration, max: Duration) {
        let mut dialling = self.dialling();
        dialling.min = min;
        dialling.max = max;
    }

    /// The longest wait before dialling a device that hasn't let this one in:
    /// `listing` on a device that has a graph, and `joining` on one that has
    /// none yet.
    pub fn set_unlisted_redial(&self, listing: Duration, joining: Duration) {
        let mut dialling = self.dialling();
        dialling.unlisted_max = listing;
        dialling.joining_max = joining;
    }

    /// The wait before dialling `device` again, given that it would be `delay`
    /// had it not refused. Trying again soon won't change a refusal, only a
    /// person can. It is still tried now and then, since what they do may be
    /// done on the other device, and more often if all it takes is for them to
    /// list this one there.
    fn wait_after(&self, device: &str, delay: Duration) -> Duration {
        let Some(refusal) = self.refusal(device) else {
            return delay;
        };
        let blank = self.graph().version() == Version::default();
        let Dialling {
            max,
            unlisted_max,
            joining_max,
            ..
        } = *self.dialling();
        match refusal {
            Refusal::NotListed if blank => delay.min(joining_max),
            Refusal::NotListed => delay.min(unlisted_max),
            _ => max,
        }
    }

    /// Dials at once every device that has refused to sync, or been refused,
    /// and starts its waits again. For when a person is looking, and may have
    /// just mended it on the other device: [`Peer::retry_now`] leaves these
    /// alone, since a change of network mends nothing and a phone reports many.
    pub fn retry_refused(&self) {
        bump(&self.inner.refused_retries);
    }

    /// How long to wait for a connection to be made.
    pub fn set_handshake_timeout(&self, timeout: Duration) {
        self.dialling().handshake = timeout;
    }

    /// How long [`Peer::connect`] with an `idle` time waits for a device that
    /// has gone quiet with something still to send or confirm.
    pub fn set_stalled_timeout(&self, timeout: Duration) {
        self.dialling().stalled = timeout;
    }

    /// Starts the waits between dialling attempts again: every listed device
    /// that isn't connected is dialled now, and then after the shortest wait.
    /// For when something has changed that may make a device reachable, such
    /// as the network. `dial_listed` calls it when the endpoint's addresses
    /// change; a platform that can see the network change and iroh can't (as
    /// on Android) should call it too.
    ///
    /// It starts the tiers again too (see [`Peer::set_tier`]): every device
    /// is tried afresh from the highest tier down.
    ///
    /// Not a device that has refused, or been refused: see
    /// [`Peer::retry_refused`].
    pub fn retry_now(&self) {
        self.listen_again();
        self.tiering().unreachable.clear();
        bump(&self.inner.tiering_changes);
        bump(&self.inner.redial_resets);
    }

    /// Says that something is listening for devices on the local network, so
    /// a device that one of them could be ahead of (any not
    /// [`AvailabilityTier::Always`]) gives them a moment to be heard before it
    /// dials any other, now and on [`Peer::retry_now`]. `serve` calls it when
    /// mDNS starts.
    pub fn expect_nearby(&self) {
        let until = tokio::time::Instant::now() + self.dialling().grace;
        self.tiering().listening = Some(Listening { until });
        bump(&self.inner.tiering_changes);
    }

    /// How long [`Peer::expect_nearby`] has others wait.
    pub fn set_nearby_grace(&self, grace: Duration) {
        self.dialling().grace = grace;
    }

    /// Gives the local network another moment, if there is anything listening
    /// to it and no wait is running: the network may be a new one.
    fn listen_again(&self) {
        let grace = self.dialling().grace;
        let now = tokio::time::Instant::now();
        if let Some(listening) = &mut self.tiering().listening
            && listening.until <= now
        {
            listening.until = now + grace;
        }
    }

    /// Says that `device` has been heard on the local network. If it is one
    /// this peer would connect to anyway (listed or trusted), it is dialled
    /// at once whatever its tier, and one in a higher tier than ours before
    /// any other (see `tiers.rs`). Anyone else's is ignored.
    pub fn found_nearby(&self, device: EndpointId) {
        self.note_nearby(self.tiering(), device);
    }

    /// [`Peer::found_nearby`], as heard by the listening `session`: ignored if
    /// another has started since.
    fn find(&self, session: u64, device: EndpointId) {
        let tiering = self.tiering();
        if tiering.session == session {
            self.note_nearby(tiering, device);
        }
    }

    /// Adds `device` to those heard, under the lock the caller took, so that
    /// no other listening can start between its check and this.
    fn note_nearby(&self, mut tiering: MutexGuard<'_, Tiering>, device: EndpointId) {
        let device = device.to_string();
        if !tiering.nearby.insert(device.clone()) {
            return;
        }
        // Worth another try, whatever the last one came to.
        tiering.unreachable.remove(&device);
        drop(tiering);
        bump(&self.inner.tiering_changes);
        bump(&self.inner.nearby_changes);
    }

    /// Says that `device` is no longer heard on the local network. A
    /// connection to it stays up.
    pub fn lost_nearby(&self, device: EndpointId) {
        self.drop_nearby(self.tiering(), device);
    }

    /// Takes `device` from those heard, under the lock the caller took.
    fn drop_nearby(&self, mut tiering: MutexGuard<'_, Tiering>, device: EndpointId) {
        if !tiering.nearby.remove(&device.to_string()) {
            return;
        }
        drop(tiering);
        bump(&self.inner.tiering_changes);
        bump(&self.inner.nearby_changes);
    }

    /// Forgets who is nearby, as a new endpoint starts to listen: the one
    /// before may never have heard that a device left. Returns which
    /// listening this is, for [`Peer::find`] and [`Peer::lose`].
    fn forget_nearby(&self) -> u64 {
        let session = {
            let mut tiering = self.tiering();
            tiering.nearby.clear();
            tiering.session += 1;
            tiering.session
        };
        bump(&self.inner.tiering_changes);
        bump(&self.inner.nearby_changes);
        session
    }

    /// [`Peer::lost_nearby`], as heard by the listening `session`: ignored if
    /// another has started since.
    fn lose(&self, session: u64, device: EndpointId) {
        let tiering = self.tiering();
        if tiering.session == session {
            self.drop_nearby(tiering, device);
        }
    }

    fn is_nearby(&self, device: &str) -> bool {
        self.tiering().nearby.contains(device)
    }

    /// When the wait of [`Peer::expect_nearby`] ends, if this device is in it.
    fn listening_until(&self) -> Option<tokio::time::Instant> {
        let tiering = self.tiering();
        // No one is above the highest, so it has nothing to wait to hear.
        let outranked = tiering
            .own
            .is_some_and(|own| own < AvailabilityTier::Always);
        tiering
            .listening
            .map(|l| l.until)
            .filter(|&until| outranked && until > tokio::time::Instant::now())
    }

    /// Whether `device` is to wait for the local network: for something to be
    /// heard there, or for a higher device that has been to be tried.
    fn held_for_nearby(&self, device: &str) -> bool {
        if self.is_nearby(device) {
            return false;
        }
        if self.listening_until().is_some() {
            return true;
        }
        // Copied, as in `may_dial`.
        let linked = self.linked();
        let refused = self.refused_devices();
        let tiering = self.tiering();
        tiering.dialled.iter().any(|(other, &rank)| {
            rank == tiers::Rank::Nearby
                && !refused.contains(other)
                && (linked.contains(other) || !tiering.unreachable.contains(other))
        })
    }

    fn refused_devices(&self) -> BTreeSet<String> {
        self.inner.refused.lock().keys().cloned().collect()
    }

    fn linked(&self) -> BTreeSet<String> {
        self.presence().links.keys().cloned().collect()
    }

    /// Which tier this device is in, for as long as it runs: a headless node
    /// is [`AvailabilityTier::Always`], a desktop app
    /// [`AvailabilityTier::Mains`], a node an assistant started over standard
    /// input and output [`AvailabilityTier::McpServer`], a phone
    /// [`AvailabilityTier::Phone`]. It is recorded in the graph, so other
    /// devices can tell, and it decides who this one dials: the highest tier it
    /// can reach, only down to its own, every device of a tier at once, and the
    /// next tier down only once none of them could be reached (see
    /// [`Peer::dial_listed`]).
    ///
    /// A device that is never told is taken to be in the highest tier, which is
    /// to say that it dials only the highest, and devices that haven't said
    /// which they are in.
    pub fn set_tier(&self, tier: AvailabilityTier) {
        self.tiering().own = Some(tier);
        // A device that has saved before is listed, and says so now. One
        // that hasn't says so after its first save (see `save_on_change`).
        if let Err(e) = self.record_tier() {
            warn!(error = %e, "couldn't record the device's tier");
        }
        // So that it is saved, and the dialler picks it up.
        bump(&self.inner.changes);
    }

    /// Records this device's tier in the graph, if it has one and the graph
    /// doesn't already say so, and sends the edit on. It is for after a save,
    /// since a device is first listed by saving. Returns whether it changed
    /// anything.
    pub fn record_tier(&self) -> Result<bool, quiddity_core::Error> {
        let Some(tier) = self.tiering().own else {
            return Ok(false);
        };
        let mut recorded = self.graph().record_tier(self.device(), tier)?;
        // It may drop from now on what it said it held, and mustn't be taken at
        // its word if it goes back to a tier that keeps everything.
        if !history_blobs::keeps_all_history(tier) {
            recorded |= self.graph().record_held(self.device(), None)?;
        }
        if recorded {
            self.changed();
        }
        Ok(recorded)
    }

    /// Records in the graph how much of history this device holds, if it is one
    /// that keeps it all and what the graph says is out of date, and sends the
    /// edit on. Phones drop their own history on the strength of it. It is for
    /// after [`Peer::missing_blobs`], which finds which contents are whole.
    fn record_held(&self, blobs: &blobs::Blobs) -> Result<(), quiddity_core::Error> {
        let own = self.tiering().own;
        if !own.is_some_and(history_blobs::keeps_all_history) {
            return Ok(());
        }
        let claim = {
            let whole = blobs.whole_manifests();
            history_blobs::claim(self.graph(), self.device(), |content| {
                whole.contains(&history_blobs::hash_of(content))
            })
        };
        let recorded = match claim {
            Claim::Stands => false,
            Claim::Now(held) => self.graph().record_held(self.device(), Some(&held))?,
            Claim::Withdrawn => self.graph().record_held(self.device(), None)?,
        };
        if recorded {
            self.changed();
        }
        Ok(())
    }

    /// Records, for each device it is connected to, what this device knows
    /// that device has seen (its horizon), once the device has moved
    /// `HORIZON_STEP` changes past the last one. Returns whether it recorded
    /// any, in which case the graph has changed and goes out with the next
    /// publish.
    ///
    /// A horizon is only worth keeping coarse: it says how far behind a device
    /// is, to be compared with a budget of tens of thousands of changes.
    /// Recording one is itself a change that device hears, so recording at
    /// every step would never settle.
    pub fn record_horizons(&self) -> Result<bool, quiddity_core::Error> {
        self.record_horizons_by(HORIZON_STEP)
    }

    fn record_horizons_by(&self, step: u64) -> Result<bool, quiddity_core::Error> {
        let mut seen: BTreeMap<String, Version> = BTreeMap::new();
        for (device, theirs) in self.syncs().values() {
            seen.entry(device.clone()).or_default().merge(theirs);
        }
        let graph = self.graph();
        let ours = graph.version();
        if ours == Version::default() {
            // A replica that has joined nothing must not edit, not even to
            // record a horizon: its edit would have nothing beneath it.
            return Ok(false);
        }
        let mut recorded = false;
        for (device, theirs) in seen {
            if device == self.device() {
                continue;
            }
            // What they have that this device has too: only that can be named.
            let known = ours.meet(&theirs);
            let before = graph
                .horizon(self.device(), &device)
                .and_then(|heads| graph.version_of_heads(&heads));
            if before.is_some_and(|before| known.changes_beyond(&before) < step) {
                continue;
            }
            graph.record_horizon(self.device(), &device, &graph.heads_of(&known))?;
            recorded = true;
        }
        if recorded {
            bump(&self.inner.changes);
        }
        Ok(recorded)
    }

    fn tiering(&self) -> MutexGuard<'_, Tiering> {
        self.inner.tiering.lock()
    }

    /// Starts again from the highest tier, and the waits between attempts at
    /// the shortest, as when this device's last connection is lost: the ones it
    /// would have gone back to first are tried first, and the rest wait for them.
    /// Unlike [`Peer::retry_now`] it dials no sooner than the shortest wait, so
    /// a device that connects and then closes can't be dialled in a loop.
    fn restart_tiers(&self) {
        self.tiering().unreachable.clear();
        bump(&self.inner.tiering_changes);
        bump(&self.inner.delay_resets);
    }

    /// Whether `device` may be dialled yet: it is nearby, or it isn't held
    /// for the local network and every device of a higher tier has been tried
    /// and couldn't be reached. A device this isn't dialling isn't dialled,
    /// and one that is connected isn't held back by its own tier.
    fn may_dial(&self, device: &str) -> bool {
        // Copied, so that the two locks are never held together.
        let linked = self.linked();
        {
            let tiering = self.tiering();
            if !tiering.dialled.contains_key(device) {
                return false;
            }
            if tiering.nearby.contains(device) {
                return true;
            }
        }
        if self.held_for_nearby(device) {
            return false;
        }
        let refused = self.refused_devices();
        let tiering = self.tiering();
        tiering.dialled.get(device).is_some_and(|rank| {
            tiers::may_dial(rank, &tiering.dialled, |other| {
                // A nearby device that has refused is no stand-in for the
                // rest, even if it connected long enough to do so.
                refused.contains(other) && tiering.dialled.get(other) == Some(&tiers::Rank::Nearby)
                    || tiering.unreachable.contains(other) && !linked.contains(other)
            })
        })
    }

    /// Waits until `device` may be dialled, or until it has connected to us,
    /// or until it has come into view (see [`Peer::in_view`]): then there is
    /// no one to spare it for.
    ///
    /// A device held for the local network (see `held_for_nearby`) isn't
    /// let through for coming into view.
    ///
    /// `sighted` is whether the device was already in view, and is kept up to
    /// date: only coming into view admits it, once, so a device that is seen
    /// and can't be reached goes back to waiting for its turn.
    async fn wait_for_turn(
        &self,
        device: &str,
        tiering_changes: &mut watch::Receiver<u64>,
        presence_changes: &mut watch::Receiver<u64>,
        sighted: &mut bool,
    ) {
        loop {
            // Read before deciding, so that a wait that ends meanwhile is
            // slept for no time, not for ever.
            let listening = self.listening_until();
            let live = self.in_view(device);
            let appeared = live && !*sighted && !self.held_for_nearby(device);
            *sighted = live;
            if appeared || self.presence().links.contains_key(device) || self.may_dial(device) {
                return;
            }
            // The senders are in `self`, so this doesn't fail.
            tokio::select! {
                _ = tiering_changes.changed() => {}
                _ = presence_changes.changed() => {}
                () = sleep_until(listening) => {}
            }
        }
    }

    /// Says that `device` was dialled and couldn't be reached.
    fn unreachable(&self, device: &str) {
        self.tiering().unreachable.insert(device.to_owned());
        bump(&self.inner.tiering_changes);
    }

    fn dialling(&self) -> MutexGuard<'_, Dialling> {
        self.inner.dialling.lock()
    }

    /// Keeps a connection up to every device the graph lists, other than
    /// this one, for as long as it is polled (spawn it, and abort the task to
    /// stop). A device listed later is picked up as soon as the listing
    /// arrives. `address` says how to find a device from its ID; for a
    /// device on the internet that is just its ID, and iroh looks the rest
    /// up. It is asked again for every attempt, so a device that comes back
    /// somewhere else is found.
    ///
    /// Each device is dialled on its own: a failure is retried after a delay
    /// that doubles to a day, so a device that is off, or only ever
    /// dials in, isn't pestered. The delay starts again when this dialler
    /// does, when the endpoint's addresses change (the network did), on
    /// [`Peer::retry_now`], and when a connection to the device ends. A device
    /// that is no longer listed or trusted is dropped. Two devices
    /// that both dial may end up with two connections between them, which
    /// works but sends everything twice.
    pub async fn dial_listed(
        &self,
        endpoint: &Endpoint,
        address: impl Fn(EndpointId) -> EndpointAddr + Send + Sync + 'static,
    ) {
        let address = Arc::new(address);
        let mut changes = self.subscribe();
        let mut trust_changes = self.inner.trust_changes.subscribe();
        let mut nearby_changes = self.inner.nearby_changes.subscribe();
        let mut link_changes = self.inner.link_changes.subscribe();
        let mut dialling: HashMap<String, tokio::task::AbortHandle> = HashMap::new();
        let mut tasks = JoinSet::new();
        // A new address means the network changed, and a device that was out of
        // reach may not be now.
        let (peer, mut addresses) = (self.clone(), endpoint.watch_addr());
        tasks.spawn(async move {
            while addresses.updated().await.is_ok() {
                peer.retry_now();
            }
        });
        loop {
            // The devices to keep up: those the graph lists and those let in
            // for now. A replica that has joined nothing lists no one, and
            // would wait for ever to be dialled by a device that may be asleep
            // or on a network that can't reach this one.
            let mut wanted: BTreeMap<String, Option<AvailabilityTier>> = self
                .trusted_devices()
                .iter()
                .map(|device| (device.to_string(), None))
                .filter(|(device, _)| !self.graph().is_removed(device))
                .collect();
            wanted.extend(self.graph().devices().into_iter().map(|d| (d.id, d.tier)));
            // The rank each is dialled as, those below this device's own left
            // out unless they are nearby: they dial it.
            let own = self.tiering().own.unwrap_or(AvailabilityTier::Always);
            let nearby = self.tiering().nearby.clone();
            let ranks: BTreeMap<String, tiers::Rank> = wanted
                .iter()
                // A name that isn't an endpoint ID can't be dialled, so
                // mustn't hold back the tiers below it either.
                .filter(|(device, _)| {
                    **device != self.inner.device && device.parse::<EndpointId>().is_ok()
                })
                .filter_map(|(device, &theirs)| {
                    let whereabouts = if nearby.contains(device) {
                        tiers::Whereabouts::Nearby
                    } else {
                        tiers::Whereabouts::Unknown
                    };
                    tiers::rank_dialled(own, theirs, whereabouts).map(|rank| (device.clone(), rank))
                })
                .collect();
            {
                let mut tiering = self.tiering();
                if tiering.dialled != ranks {
                    tiering.dialled.clone_from(&ranks);
                    bump(&self.inner.tiering_changes);
                }
            }
            // Stop dialling a device that is no longer wanted, such as one
            // that has been removed from the list, and one that wouldn't be
            // dialled now (it was nearby, say) once it isn't connected. A
            // device that comes back is started afresh below.
            {
                // Held while the tasks are aborted, so that a link is either
                // seen here or made after what it was to be kept by.
                let presence = self.presence();
                dialling.retain(|device, task| {
                    let keep = tiers::keeps_dialling(device, &ranks, &wanted, &presence.links);
                    if !keep {
                        task.abort();
                    }
                    keep
                });
            }
            for device in ranks.into_keys() {
                let Ok(id) = device.parse::<EndpointId>() else {
                    continue;
                };
                if dialling.contains_key(&device) {
                    continue;
                }
                let (peer, endpoint, address) =
                    (self.clone(), endpoint.clone(), Arc::clone(&address));
                let name = device.clone();
                let task = tasks.spawn(async move {
                    peer.keep_connected(&endpoint, &device, id, &*address).await;
                });
                dialling.insert(name, task);
            }
            tokio::select! {
                changed = changes.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
                changed = trust_changes.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
                // The senders of these are in `self`, so they don't fail.
                _ = nearby_changes.changed() => {}
                _ = link_changes.changed() => {}
            }
        }
    }

    /// Whether `device` is live in the presence network: a chain of
    /// connections that each end vouches for reaches it. That includes a link
    /// of ours, so that a device that stays live through others after our own
    /// connection to it ends hasn't come into view again: only one that was
    /// out of view and now is, is good evidence that a dial would succeed.
    fn in_view(&self, device: &str) -> bool {
        self.presence().presence.live().contains(device)
    }

    /// Dials `device` whenever it isn't connected, forever, and at once when
    /// it comes into view (see [`Peer::in_view`]) while we aren't linked to
    /// it, whatever its tier and however long the wait has grown: building the
    /// mesh costs nothing when the dial is likely to work.
    async fn keep_connected(
        &self,
        endpoint: &Endpoint,
        device: &str,
        id: EndpointId,
        address: &(dyn Fn(EndpointId) -> EndpointAddr + Send + Sync),
    ) {
        let Dialling { min, max, .. } = *self.dialling();
        let mut delay = min;
        let mut resets = self.inner.redial_resets.subscribe();
        let mut refused_retries = self.inner.refused_retries.subscribe();
        let mut delay_resets = self.inner.delay_resets.subscribe();
        let mut tiering_changes = self.inner.tiering_changes.subscribe();
        let mut link_changes = self.inner.link_changes.subscribe();
        let epoch = || {
            self.presence()
                .link_epochs
                .get(device)
                .copied()
                .unwrap_or(0)
        };
        let mut presence_changes = self.subscribe_presence();
        let mut seen = epoch();
        // Whether the device was in view when last looked at: see
        // `Peer::in_view`.
        let mut sighted = false;
        let mut nearby_changes = self.inner.nearby_changes.subscribe();
        let mut nearby = self.is_nearby(device);
        loop {
            // A device in a lower tier waits for the higher ones, which, if
            // they can't be reached, are what makes this one's turn.
            if !self.presence().links.contains_key(device) {
                self.wait_for_turn(
                    device,
                    &mut tiering_changes,
                    &mut presence_changes,
                    &mut sighted,
                )
                .await;
            }
            if !self.presence().links.contains_key(device) {
                debug!(device = %DeviceId::written(device), "dialling");
                let how = if self.is_nearby(device) {
                    "dialling, heard on the local network"
                } else {
                    "dialling"
                };
                self.record(Level::Info, Some(device), how.to_owned());
                let before = epoch();
                // This dial answers anything asked before it.
                refused_retries.mark_unchanged();
                let result = self.connect(endpoint, address(id), None).await;
                // The device was linked while this was awaited, so the worker
                // saw nothing of it: look again, so that a device still live
                // through others now that the link has ended isn't taken to
                // have just appeared. A dial that failed outright is left, so
                // that a device that came into view meanwhile is dialled.
                if epoch() != before {
                    sighted = self.in_view(device);
                }
                // Failing to reach a device is routine, such as when it is
                // off: say so for someone looking, and try again.
                if let Err(e) = result {
                    debug!(device = %DeviceId::written(device), error = %e, "connection ended");
                    // Unless it was a connection that came and went: that
                    // device was there, and is tried again in its turn.
                    if epoch() == before {
                        self.unreachable(device);
                        self.tiering().failed.insert(device.to_owned());
                        bump(&self.inner.status_changes);
                    }
                }
            }
            // A connection to the device ending, whoever dialled it, starts the
            // waits again, though one that ended during the dial counts too.
            // Connected, there is nothing to wait out: the next thing to look
            // for is the connection ending.
            let mut wait_again = true;
            while wait_again {
                if epoch() != seen {
                    seen = epoch();
                    delay = min;
                }
                delay = self.wait_after(device, delay);
                let linked = self.presence().links.contains_key(device);
                let deadline = (!linked).then(|| tokio::time::Instant::now() + delay);
                wait_again = false;
                loop {
                    tokio::select! {
                        () = async {
                            match deadline {
                                Some(at) => tokio::time::sleep_until(at).await,
                                None => std::future::pending().await,
                            }
                        } => {
                            delay = (delay * 2).min(max);
                            break;
                        }
                        // A change of network mends no refusal, so it
                        // doesn't cut short the wait after one.
                        _ = resets.changed() => {
                            if self.refusal(device).is_none() {
                                delay = min;
                                break;
                            }
                        }
                        _ = delay_resets.changed() => {
                            delay = min;
                            wait_again = true;
                            break;
                        }
                        _ = refused_retries.changed() => {
                            if self.refusal(device).is_some() {
                                delay = min;
                                break;
                            }
                        }
                        _ = link_changes.changed() => {
                            // Some other device's, perhaps: keep waiting.
                            if epoch() != seen {
                                wait_again = true;
                                break;
                            }
                        }
                        _ = nearby_changes.changed() => {
                            // Dial at once when it is first heard on the
                            // local network, however long the wait had grown.
                            let heard = self.is_nearby(device);
                            let came = heard && !nearby;
                            nearby = heard;
                            // A device that hasn't let this one in may have
                            // by now: it has just started, or just arrived.
                            if came
                                && !self.presence().links.contains_key(device)
                                && matches!(self.refusal(device), None | Some(Refusal::NotListed))
                            {
                                delay = min;
                                break;
                            }
                        }
                        _ = presence_changes.changed() => {
                            // Dial at once, and only on the device coming
                            // into view: one that is seen and can't be
                            // reached is left to the usual waits. The
                            // sighting is left for `wait_for_turn` to
                            // record, since it is what lets it through.
                            let live = self.in_view(device);
                            if live && !sighted && !self.presence().links.contains_key(device) {
                                break;
                            }
                            sighted = live;
                        }
                    }
                }
            }
        }
    }

    /// Lets `device` connect, until this peer stops. It is not recorded in
    /// the graph: a replica that has joined nothing yet has no history to
    /// list anyone in, and needs to let in the device it will join through.
    /// That device lists it when it connects, which does last.
    ///
    /// A trusted device is dialled as well as waited for (see
    /// [`Peer::dial_listed`]), so a replica waiting for a graph reaches the
    /// device that has it without that device having to reach it.
    pub fn trust(&self, device: EndpointId) {
        self.inner.trusted.lock().insert(device);
        self.offers().reconsider(&device.to_string());
        bump(&self.inner.trust_changes);
    }

    fn offers(&self) -> MutexGuard<'_, Offers> {
        self.inner.offers.lock()
    }

    /// From now on, while this device has no graph, it has a person say
    /// whether to take the one a device sends it, rather than taking the first.
    /// What is sent is held until then, and [`Peer::sync_details`] says what it
    /// is. A device ID that was pasted from the wrong place would otherwise
    /// join whichever graph it led to, and a graph can't be left again.
    pub fn ask_before_joining(&self) {
        self.offers().ask();
    }

    /// Takes the graph that `device` has offered. See
    /// [`Peer::ask_before_joining`].
    pub fn accept_graph(&self, device: &str) {
        self.offers().accept(device);
        bump(&self.inner.answers);
    }

    /// Turns down the graph that `device` has offered, and no longer lets that
    /// device in, unless it is let in again. See [`Peer::ask_before_joining`].
    pub fn decline_graph(&self, device: &str) {
        self.offers().decline(device);
        self.inner
            .trusted
            .lock()
            .retain(|trusted| trusted.to_string() != device);
        bump(&self.inner.trust_changes);
        bump(&self.inner.answers);
    }

    /// The devices let in for now: see [`Peer::trust`].
    fn trusted_devices(&self) -> Vec<EndpointId> {
        self.inner.trusted.lock().iter().copied().collect()
    }

    /// Whether `device` may connect: for sync, and for fetching blobs. One that
    /// has been removed from the graph may not, whatever this peer was started
    /// with: an ID in a service's settings is easily forgotten.
    fn permits(&self, device: &EndpointId) -> bool {
        if self.graph().is_removed(&device.to_string()) {
            return false;
        }
        match &self.inner.allowed {
            Allowed::Any => true,
            Allowed::Only(ids) => {
                ids.contains(device) || self.trusted(device) || self.listed(device)
            }
        }
    }

    /// Gives the peer what has been picked on this device, to share with the
    /// others and to add theirs to. Call it before putting the peer on the
    /// network; only the first call counts.
    pub fn set_picks(&self, picks: Arc<Picks>) {
        self.inner.picks.set(picks).ok();
    }

    /// Has this peer keep the bytes of the graph's binaries in `blobs`: it
    /// gives them to the devices that may connect, and, once served (see
    /// [`serve`]), fetches those the graph names that it lacks.
    pub fn set_blobs(&self, blobs: blobs::Blobs) {
        *self.inner.blobs.lock() = Some(blobs);
    }

    /// Writes the content of `commits` as blobs and records their hashes (see
    /// [`history_blobs::write_contents`]), if this peer keeps a blob store.
    /// The records are saved with the next save and sent with the next publish.
    pub async fn write_contents(&self, commits: &[Commit]) -> Result<Written, blobs::BlobError> {
        let Some(blobs) = self.blobs() else {
            return Ok(Written::default());
        };
        // Records written before a failure are as much a change as the rest,
        // so the graph is compared rather than the result counted.
        let before = self.graph().version();
        let done = history_blobs::write_contents(self.graph(), &blobs, commits).await;
        if self.graph().version() != before {
            bump(&self.inner.changes);
        }
        done
    }

    /// Writes the content of the commits that have settled (see
    /// `Tidier::settled`) whose blobs are missing here, if this peer keeps a
    /// blob store. Rebuilding a commit's state takes about a second at 38,000
    /// blocks and runs on the calling task, so this is for a task of its own
    /// (see [`save_on_change`]). A phone leaves out those that a device which
    /// keeps all of history has (see `history_blobs::keepers`).
    pub async fn write_settled(&self) -> Result<Written, blobs::BlobError> {
        self.write_settled_at(self.inner.tidier.elapsed()).await
    }

    /// How long until the next commit that has no content settles, if one
    /// will without anything else changing: when the writer next has work.
    fn settles_in(&self) -> Option<Duration> {
        self.inner
            .tidier
            .settles_in(self.graph(), self.device(), self.inner.tidier.elapsed())
    }

    /// The commits that have settled by `at`.
    fn settled_keys(&self, at: Duration) -> HashSet<CommitKey> {
        self.inner
            .tidier
            .settled(self.graph(), self.device(), at)
            .into_iter()
            .collect()
    }

    async fn write_settled_at(&self, at: Duration) -> Result<Written, blobs::BlobError> {
        let settled = self.settled_keys(at);
        let keepers = history_blobs::keepers(self.graph(), self.device());
        let commits: Vec<Commit> = self
            .graph()
            .commits()
            .into_iter()
            .filter(|c| settled.contains(&c.key))
            .filter(|c| !history_blobs::kept_elsewhere(c, &keepers))
            .collect();
        if commits.is_empty() {
            return Ok(Written::default());
        }
        self.write_contents(&commits).await
    }

    /// What a commit changed, as the UI reads it, from the blobs written for
    /// it and the commit before it (see [`history_blobs::commit_changes`]).
    /// `key` is a commit's key as [`CommitKey`] writes it. It is a method of
    /// the peer, which holds the blob store, so a caller need only hold the
    /// peer, not the session that opened the graph.
    ///
    /// What isn't here is fetched from the devices that are connected: a phone
    /// doesn't download history until it is opened (see
    /// [`Peer::missing_blobs`]), and another device may not have it all yet.
    pub async fn commit_changes(
        &self,
        key: &str,
    ) -> Result<CommitChangesReport, CommitChangesError> {
        let key = key
            .parse::<CommitKey>()
            .map_err(|()| CommitChangesError::NotACommit(key.to_owned()))?;
        let blobs = self.blobs().ok_or(CommitChangesError::NoBlobs)?;
        // Twice, since it takes the manifests to know which chunks are needed.
        for _ in 0..2 {
            let lacking = history_blobs::lacking(self.graph(), &blobs, key).await?;
            if !lacking.is_empty() && !self.ask_for(lacking).await {
                return Err(CommitChangesError::Elsewhere(key));
            }
        }
        Ok(commit_changes(self.graph(), &blobs, key).await?.into())
    }

    /// Has these blobs fetched now, and says whether they all came. They can't
    /// if this peer isn't on the network.
    async fn ask_for(&self, hashes: Vec<blobs::Hash>) -> bool {
        let (done, fetched) = oneshot::channel();
        let sent = self
            .inner
            .asks
            .lock()
            .as_ref()
            .is_some_and(|asks| asks.send(Ask { hashes, done }).is_ok());
        sent && fetched.await.unwrap_or(false)
    }

    /// The blob store, if this peer keeps one.
    #[must_use]
    pub fn blobs(&self) -> Option<blobs::Blobs> {
        self.inner.blobs.lock().clone()
    }

    /// The devices connected now, as far as the sync protocol knows.
    #[must_use]
    pub fn connected_devices(&self) -> Vec<EndpointId> {
        let state = self.presence();
        state
            .links
            .keys()
            .filter_map(|device| device.parse().ok())
            .collect()
    }

    /// The files the graph names. It is asked after every change, and reading
    /// every block takes most of a second on a large graph, so it reads only
    /// what arrived since it last did.
    fn named_files(&self) -> BTreeSet<blobs::Hash> {
        let graph = self.graph();
        let mut files = self.inner.files.lock();
        let now = graph.version();
        match graph.arrived_since(&files.seen) {
            Arrived::Records => files.seen = now,
            Arrived::Text(blocks) => {
                for block in blocks {
                    // One that can't be read names nothing.
                    files.read(block, &graph.text(block).unwrap_or_default());
                }
                files.seen = now;
            }
            // Left for next time if it can't be read.
            Arrived::Anything => {
                if let Ok(blocks) = graph.scan() {
                    // Read aside, so that a panic part-way leaves what was
                    // known whole.
                    let mut next = NamedFiles {
                        seen: now,
                        named: HashMap::new(),
                        reads: files.reads + 1,
                    };
                    for block in blocks {
                        next.read(block.id, &block.text);
                    }
                    *files = next;
                }
            }
        }
        files.named.values().copied().collect()
    }

    /// The hashes the graph names that `blobs` doesn't have and this device is
    /// to fetch without being asked: its files' bytes and history's contents,
    /// or on a phone or a short-lived MCP server the files alone, since old
    /// history is a good deal to download for something seldom looked at. There
    /// it is fetched when it is opened: see [`Peer::commit_changes`].
    pub async fn missing_blobs(&self, blobs: &blobs::Blobs) -> Vec<blobs::Hash> {
        let wanted = self.named_files();
        let own = self.tiering().own;
        let commits = if own.is_none_or(history_blobs::keeps_all_history) {
            self.graph().commits()
        } else {
            Vec::new()
        };
        let mut missing = BTreeSet::new();
        for hash in wanted {
            // What couldn't be looked for isn't asked for.
            if matches!(blobs.has(hash).await, Ok(false)) {
                missing.insert(hash);
            }
        }
        // A fetched manifest names the chunks to request on the next pass.
        for digest in commits.into_iter().filter_map(|c| c.content) {
            match history_blobs::held(blobs, digest).await {
                Ok(Held::Whole) => {}
                Ok(Held::Lacking(parts)) => missing.extend(parts),
                // No device has better, so there is nothing to ask for.
                Ok(Held::Nonsense) => {
                    debug!(%digest, "a commit's recorded content isn't one");
                }
                // A read that failed leaves the chunks unknown, which is not
                // the same as none being missing, so it counts as missing and
                // the retry stays on.
                Err(_) => {
                    missing.insert(history_blobs::hash_of(digest));
                }
            }
        }
        missing.into_iter().collect()
    }

    /// Fetches the blobs the graph names that `blobs` lacks, from the devices
    /// that are connected, and goes on doing so: when the graph changes, when
    /// a device connects, and, while any are missing, every so often, since
    /// the device that has one may not be here yet. A device with a blob it
    /// can't give, or that gives a different one, is passed over for the next.
    pub async fn fetch_blobs(
        &self,
        endpoint: &Endpoint,
        blobs: &blobs::Blobs,
        address: impl Fn(EndpointId) -> EndpointAddr,
    ) {
        let (mut graph, mut devices) = (self.subscribe(), self.subscribe_status());
        let mut reported = HashSet::new();
        loop {
            let missing = self.missing_blobs(blobs).await;
            if let Err(e) = self.record_held(blobs) {
                warn!(error = %e, "couldn't record how much of history is here");
            }
            for hash in &missing {
                for device in self.connected_devices() {
                    match self
                        .fetch_from(endpoint, blobs, address(device), *hash)
                        .await
                    {
                        Ok(()) => break,
                        Err(e) if reported.insert((device, *hash)) => {
                            warn!(%hash, device = %written_device(&device), error = %e, "fetching a blob failed");
                        }
                        Err(_) => {}
                    }
                }
            }
            let retry = tokio::time::sleep(BLOB_RETRY);
            tokio::select! {
                changed = graph.changed() => if changed.is_err() { return },
                changed = devices.changed() => if changed.is_err() { return },
                () = retry, if !missing.is_empty() => {}
            }
        }
    }

    /// Fetches what [`Peer::ask_for`] asks for, from the devices that are
    /// connected, for as long as this runs. It is apart from
    /// [`Peer::fetch_blobs`] so that somebody waiting to read a commit doesn't
    /// wait for every file the graph names first.
    async fn answer_asks(
        &self,
        endpoint: &Endpoint,
        blobs: &blobs::Blobs,
        address: impl Fn(EndpointId) -> EndpointAddr,
        mut asks: mpsc::UnboundedReceiver<Ask>,
    ) {
        while let Some(Ask { mut hashes, done }) = asks.recv().await {
            for device in self.connected_devices() {
                if hashes.is_empty() {
                    break;
                }
                hashes = self
                    .fetch_all(endpoint, blobs, address(device), hashes)
                    .await;
            }
            // Whoever asked may have stopped waiting.
            let _ = done.send(hashes.is_empty());
        }
    }

    /// Fetches `hashes` from one device over one connection, and returns those it
    /// didn't give. A device that stalls is given up on, not waited for again for
    /// each of the rest, and so is one that is removed from the graph.
    async fn fetch_all(
        &self,
        endpoint: &Endpoint,
        blobs: &blobs::Blobs,
        addr: EndpointAddr,
        hashes: Vec<blobs::Hash>,
    ) -> Vec<blobs::Hash> {
        let device = addr.id.to_string();
        let connecting = tokio::time::timeout(HANDSHAKE, endpoint.connect(addr, blobs::ALPN));
        let Ok(Ok(connection)) = connecting.await else {
            return hashes;
        };
        let mut left = Vec::new();
        for hash in hashes {
            let fetch = self.until_removed(&device, blobs.fetch(connection.clone(), hash));
            match tokio::time::timeout(STALLED, fetch).await {
                Ok(Ok(Ok(()))) => {}
                Ok(Ok(Err(e))) => {
                    debug!(%hash, error = %e, "a device didn't give a blob");
                    left.push(hash);
                }
                Ok(Err(e)) => {
                    // So that the rest fail at once, as below.
                    close(&connection, &Err(e));
                    left.push(hash);
                }
                Err(_) => {
                    connection.close(0u32.into(), b"stalled");
                    left.push(hash);
                }
            }
        }
        connection.close(0u32.into(), b"done");
        left
    }

    /// Connects to a device for its blobs and fetches one, unless the device is
    /// removed from the graph.
    async fn fetch_from(
        &self,
        endpoint: &Endpoint,
        blobs: &blobs::Blobs,
        addr: EndpointAddr,
        hash: blobs::Hash,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let device = addr.id.to_string();
        self.check_not_removed(&device)?;
        let connection = tokio::time::timeout(HANDSHAKE, endpoint.connect(addr, blobs::ALPN))
            .await
            .map_err(|_| Error::TimedOut)??;
        let fetched = self
            .until_removed(&device, blobs.fetch(connection.clone(), hash))
            .await;
        match &fetched {
            Ok(_) => connection.close(0u32.into(), b"done"),
            Err(_) => close(&connection, &Err(Error::PeerRemoved)),
        }
        Ok(fetched??)
    }

    fn trusted(&self, device: &EndpointId) -> bool {
        self.inner.trusted.lock().contains(device)
    }

    /// Lets the device `device` (its ID, as [`read_device`] reads one) in: lists it in the
    /// graph, or, if this replica has not joined a graph yet and so has none
    /// to list it in, trusts it for now (see [`Peer::trust`]). It is the
    /// action behind pairing two devices.
    pub fn admit(&self, device: &str) -> Result<(), AllowError> {
        let id = read_device(device)?;
        if self.graph().version() == Version::default() {
            self.trust(id);
            Ok(())
        } else {
            // Listed in one form, whichever was given.
            self.allow(&id.to_string())
        }
    }

    /// Whether the graph lists `device`.
    fn listed(&self, device: &EndpointId) -> bool {
        let device = device.to_string();
        self.graph().devices().iter().any(|d| d.id == device)
    }

    /// Call after committing local changes, to send them, and any edits
    /// still held back (see [`Peer::edited`]), to connected peers now.
    pub fn changed(&self) {
        bump(&self.inner.changes);
        self.publish_now();
    }

    /// Call after committing an edit to the text of `block`, typing say,
    /// which many follow one another. It is saved at once, but sent to
    /// connected devices only if one of them has the block open. Otherwise
    /// it waits, with whatever follows it, until the edit has ended: no
    /// further edit for [`Peer::set_edit_idle`], this device moving to
    /// another block ([`Peer::set_focus`]), [`Peer::end_edit`], or anything
    /// that calls [`Peer::changed`]. The history is the same either way:
    /// it is when it is sent that differs.
    pub fn edited(&self, block: impl Into<String>) {
        bump(&self.inner.changes);
        {
            let mut gate = self.gate();
            gate.pending.insert(block.into());
            gate.deadline = Some(tokio::time::Instant::now() + gate.idle);
        }
        if self.pending_watched() {
            self.publish_now();
        } else {
            bump(&self.inner.gate_changes);
            // Held back, so peers are behind.
            bump(&self.inner.status_changes);
        }
    }

    /// The edit in progress has ended (the caret has gone, say): send what
    /// was held back.
    pub fn end_edit(&self) {
        if !self.gate().pending.is_empty() {
            self.publish_now();
        }
    }

    /// How long after the latest edit an unwatched one is sent regardless.
    pub fn set_edit_idle(&self, idle: Duration) {
        self.gate().idle = idle;
    }

    fn gate(&self) -> MutexGuard<'_, Gate> {
        self.inner.gate.lock()
    }

    /// Whether another device has a block open that has held edits.
    fn pending_watched(&self) -> bool {
        let pending = self.gate().pending.clone();
        let state = self.presence();
        pending.iter().any(|block| state.presence.watched(block))
    }

    /// Sends whatever has been held back, and everything else.
    fn publish_now(&self) {
        {
            let mut gate = self.gate();
            gate.pending.clear();
            gate.deadline = None;
        }
        bump(&self.inner.gate_changes);
        bump(&self.inner.publish);
        bump(&self.inner.status_changes);
    }

    /// The deadline has passed, unless more edits have moved it.
    fn publish_if_due(&self) {
        let due = self
            .gate()
            .deadline
            .is_some_and(|d| d <= tokio::time::Instant::now());
        if due {
            self.publish_now();
        }
    }

    /// Says which blocks this device has open, to every device it can reach.
    ///
    /// Moving away from a block ends any edit held back in it.
    pub fn set_focus<S: Into<String>>(&self, blocks: impl IntoIterator<Item = S>) {
        let focus: BTreeSet<String> = blocks.into_iter().map(Into::into).collect();
        let left = self.gate().pending.iter().any(|b| !focus.contains(b));
        self.presence().presence.set_focus(focus);
        self.presence_changed();
        if left {
            self.publish_now();
        }
    }

    /// Whether another device, one we are connected to or can reach through
    /// those that are, has `block` open.
    #[must_use]
    pub fn watched(&self, block: &str) -> bool {
        self.presence().presence.watched(block)
    }

    /// Whether anyone, on this device or another that is here, has `block`
    /// open.
    fn open(&self, block: &str) -> bool {
        let state = self.presence();
        state.presence.own().focus.contains(block) || state.presence.watched(block)
    }

    /// The other devices that are here, and what they have open.
    #[must_use]
    pub fn present(&self) -> Vec<Record> {
        let state = self.presence();
        state.presence.present().into_iter().cloned().collect()
    }

    /// How this device stands with the others, for showing the user. It is
    /// about the devices this one is connected to, which may be relaying for
    /// others.
    #[must_use]
    pub fn sync_state(&self) -> SyncState {
        self.sync_details().state
    }

    /// [`Peer::sync_state`] and what it was worked out from, for showing the
    /// user why.
    #[must_use]
    pub fn sync_details(&self) -> SyncDetails {
        let listed = self
            .graph()
            .devices()
            .iter()
            .filter(|d| d.id != self.inner.device)
            .count();
        let ours = self.graph().version();
        let links: Vec<(String, Version)> = self.syncs().values().cloned().collect();
        let theirs: Vec<Version> = links.iter().map(|(_, v)| v.clone()).collect();
        let held = self.gate().pending.len();
        let watching = self
            .present()
            .iter()
            .filter(|r| !r.focus.is_empty())
            .count();
        let connected = connected_devices(&links, &ours);
        let roster = if listed > 0 {
            Roster::Others
        } else {
            Roster::OnlyUs
        };
        let typing = if held > 0 { Typing::Held } else { Typing::Sent };
        let attention = if watching > 0 {
            Attention::Watched
        } else {
            Attention::Unwatched
        };
        let attempts = if self.tiering().failed.is_empty() {
            Attempts::NoneFailed
        } else {
            Attempts::Failed
        };
        let refused: Vec<RefusedDevice> = self
            .inner
            .refused
            .lock()
            .iter()
            .map(|(device, reason)| RefusedDevice {
                device: device.clone(),
                reason: *reason,
            })
            .collect();
        let state = match classify(roster, attempts, &theirs, &ours, typing, attention) {
            // Refused is the reason nobody is connected, and worth more to
            // the person than "offline": waiting won't mend it.
            SyncState::Alone | SyncState::Connecting | SyncState::Offline
                if !refused.is_empty() =>
            {
                SyncState::Refused
            }
            state => state,
        };
        SyncDetails {
            state,
            refused,
            offers: self.offers().waiting(),
            listed,
            connected,
            held,
            watching,
            save_problem: self.inner.save_problem.lock().clone(),
        }
    }

    /// Watches for changes that may change [`Peer::sync_state`].
    #[must_use]
    pub fn subscribe_status(&self) -> watch::Receiver<u64> {
        self.inner.status_changes.subscribe()
    }

    /// Waits until this device has nothing left to do with the others, or
    /// `timeout` passes, and says how it stands (see [`SyncState::is_settled`]).
    ///
    /// For a run that isn't going to stay: a background job that has to know
    /// when to stop. It settles once *any* listed device is connected and
    /// there is nothing it has and this device lacks, so it doesn't wait for
    /// every device, most of which will be asleep. A state that isn't settled
    /// at the timeout (`Offline`, nobody reached, or `Behind`, cut off
    /// part-way) is the answer, not an error: whether to try again soon is the
    /// caller's to decide.
    ///
    /// What this device has sent counts as delivered once it is written to the
    /// connection, which is when `theirs` is updated: a caller that is about
    /// to stop must close the endpoint gracefully ([`Server::shutdown`]), which
    /// waits for what is in flight.
    ///
    /// **A replica that hasn't joined a graph is `Alone` until it meets a
    /// device**, since it lists nobody, so this returns at once for it: a
    /// caller that has no graph yet should wait for a connection first.
    pub async fn settled(&self, timeout: Duration) -> SyncState {
        // Subscribed before looking, so a change between the two isn't missed.
        let mut changes = self.subscribe_status();
        let wait = async {
            loop {
                let state = self.sync_state();
                if state.is_settled() || changes.changed().await.is_err() {
                    return state;
                }
            }
        };
        match tokio::time::timeout(timeout, wait).await {
            Ok(state) => state,
            Err(_) => self.sync_state(),
        }
    }

    fn syncs(&self) -> MutexGuard<'_, BTreeMap<u64, (String, Version)>> {
        self.inner.syncs.lock()
    }

    /// Records what a connection's peer is now known to have.
    fn note_sync(&self, link: &Link<'_>, session: &Session) {
        if let Some(device) = &link.device {
            self.syncs()
                .insert(link.id, (device.clone(), session.theirs().clone()));
            bump(&self.inner.status_changes);
        }
    }

    /// Watches for changes to who is here and what they have open.
    #[must_use]
    pub fn subscribe_presence(&self) -> watch::Receiver<u64> {
        self.inner.presence_changes.subscribe()
    }

    fn presence(&self) -> MutexGuard<'_, PresenceState> {
        self.inner.presence.lock()
    }

    /// Announces a change to presence. If it puts someone in a block with
    /// held edits, they are sent.
    fn presence_changed(&self) {
        bump(&self.inner.presence_changes);
        bump(&self.inner.status_changes);
        if self.pending_watched() {
            self.publish_now();
        }
    }

    fn connected(&self, device: &str) {
        info!(device = %DeviceId::written(device), "connected");
        self.record(Level::Info, Some(device), "syncing".to_owned());
        let mut state = self.presence();
        *state.links.entry(device.to_owned()).or_default() += 1;
        state.presence.connect(device);
        drop(state);
        // Reached: no longer one that wasn't, and the tiers below it may be
        // held back by it.
        {
            let mut tiering = self.tiering();
            tiering.unreachable.remove(device);
            tiering.failed.remove(device);
        }
        self.inner.refused.lock().remove(device);
        bump(&self.inner.tiering_changes);
        self.presence_changed();
    }

    fn disconnected(&self, device: &str) {
        info!(device = %DeviceId::written(device), "disconnected");
        self.record(Level::Info, Some(device), "no longer syncing".to_owned());
        let mut state = self.presence();
        *state.link_epochs.entry(device.to_owned()).or_default() += 1;
        let remaining = state.links.get_mut(device).map_or(0, |n| {
            *n -= 1;
            *n
        });
        if remaining == 0 {
            state.links.remove(device);
            state.presence.disconnect(device);
        } else {
            // Another connection to the device is left, and doesn't know
            // what the one that has gone was told: start it afresh.
            state.presence.connect(device);
        }
        let alone = state.links.is_empty();
        drop(state);
        bump(&self.inner.link_changes);
        // Syncing with nobody: go back to the highest tier, as for reaching the
        // device that has gone, and so the ones above it, which it was
        // chosen over.
        if alone {
            self.restart_tiers();
        }
        self.presence_changed();
    }

    /// Puts the graph in order after a change: merges duplicates, records this
    /// device's commits, then folds away old ones. Returns whether a merge
    /// moved anything.
    ///
    /// The order matters: a merge is a change of this device's, so it is
    /// recorded with the rest, and what has just been recorded is there for
    /// folding to weigh up.
    pub(crate) fn tidy_blocking(&self) -> Result<bool, quiddity_core::Error> {
        let moved = self.merge_arrivals()?;
        self.record_history_blocking(&[])?;
        self.fold_history()?;
        Ok(moved)
    }

    /// Merges duplicate entities, and joins the properties blocks of one
    /// entity, that were made on different devices, makes an alias of a name
    /// one gave an entity while another renamed it too, and puts in the trash
    /// what one wrote under a block another had deleted. Sends the changes on to
    /// connected devices. Returns whether anything moved.
    fn merge_arrivals(&self) -> Result<bool, quiddity_core::Error> {
        let graph = self.graph();
        let moved = {
            let mut merged = self.inner.merging.lock();
            let now = graph.version();
            let mut mine = graph.nodes_of(self.device());
            mine.push(graph.node_id());
            // Reading the whole graph takes a second or so when it is large,
            // and nothing this device wrote in turn can need it.
            if let Turns::InTurn(known) =
                graph.written_since(&merged.seen, &merged.known, &mine, &merged.watched)
            {
                (merged.seen, merged.known) = (now, known);
                return Ok(false);
            }
            merged.reads += 1;
            // What someone has open is left, and looked for again next time.
            let left = Cell::new(false);
            let rescued = graph.rescue(Timestamp::now())?;
            let blocks = graph.scan()?;
            let joined = join_properties_blocks(graph, &blocks, &mine, |block| {
                let open = self.open(&block.to_string());
                if open {
                    left.set(true);
                }
                open
            })?;
            let settled = settle_names(graph, &blocks, &mine)?;
            let index = Index::build(graph)?;
            let moved = rescued + joined + settled + merge_duplicates(graph, &index, &mine)? > 0;
            merged.watched = left_to_merge(graph, &blocks, &index)?;
            if !left.get() {
                merged.seen = now.clone();
                merged.known = now;
            }
            moved
        };
        if moved {
            debug!("merged duplicates or rescued blocks");
            self.changed();
        }
        Ok(moved)
    }

    /// Folds away the commits that are old enough and that every active device
    /// has stored, and has the graph saved if there were any. The folds are
    /// sent with whatever is published next, like the commits.
    fn fold_history(&self) -> Result<(), quiddity_core::Error> {
        let folded = self.inner.tidier.tidy(self.graph(), self.device())?;
        if folded > 0 {
            debug!(folded, "folded old commits");
            bump(&self.inner.changes);
        }
        Ok(())
    }

    /// Cuts and records the commits of this device's changes that none has
    /// been made for, and has them saved if there were any. Returns how many.
    /// They are sent with whatever is published next, not at once: recording
    /// must not end an edit that is being held back (see [`Peer::edited`]). The commits are of this peer's own node and every
    /// node the device has claimed, and `authors` too, which it claims: the
    /// UI's replica, whose updates the shell has just imported.
    ///
    /// A commit's entity is read from the tree as it is now, so this runs
    /// before others' changes are imported (see `connect`) and straight after
    /// the UI's. It is one step, so two cuts never overlap. A change that
    /// arrives between the step and the import is cut after it, and a move in
    /// it would then be taken to have come first.
    pub(crate) fn record_history_blocking(
        &self,
        authors: &[NodeId],
    ) -> Result<usize, quiddity_core::Error> {
        let graph = self.graph();
        let mut nodes = graph.nodes_of(self.device());
        nodes.push(graph.node_id());
        nodes.extend_from_slice(authors);
        let recorded =
            self.inner
                .recorder
                .record(graph, self.device(), &nodes, Timestamp::now())?;
        if recorded > 0 {
            debug!(recorded, "recorded commits");
            bump(&self.inner.changes);
        }
        Ok(recorded)
    }

    /// Merges duplicates, records history and folds what is old: see
    /// `tidy_blocking`.
    pub async fn tidy(&self) -> Result<bool, quiddity_core::Error> {
        // Waited for here, not on the pool, and given to the job, so that it
        // is held until the work ends even if this future is dropped.
        let turn = Arc::clone(&self.inner.tidying).lock_owned().await;
        let peer = self.clone();
        offload(move || {
            let _turn = turn;
            peer.tidy_blocking()
        })
        .await
    }

    /// Cuts and records this device's commits: see `record_history_blocking`.
    pub async fn record_history(
        &self,
        authors: Vec<NodeId>,
    ) -> Result<usize, quiddity_core::Error> {
        let peer = self.clone();
        offload(move || peer.record_history_blocking(&authors)).await
    }

    /// Watches for changes to the graph, local or from peers.
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.inner.changes.subscribe()
    }

    /// Connects to another device and syncs until either side closes the
    /// connection or, with `idle`, until nothing has arrived for that long.
    ///
    /// With `idle` the sync is done only when each side has what the other
    /// had: a device that is slow to send a large graph is waited for, and one
    /// that stays quiet (see [`Peer::set_stalled_timeout`]) is an error.
    pub async fn connect(
        &self,
        endpoint: &Endpoint,
        addr: impl Into<EndpointAddr>,
        idle: Option<Duration>,
    ) -> Result<(), Error> {
        let handshake = self.dialling().handshake;
        let addr = addr.into();
        let device = addr.id.to_string();
        let made = tokio::time::timeout(handshake, endpoint.connect(addr, ALPN))
            .await
            .map_err(|_| Error::TimedOut)
            .and_then(|made| made.map_err(Error::from));
        let connection = match made {
            Ok(connection) => connection,
            Err(e) => {
                self.record(
                    Level::Problem,
                    Some(&device),
                    format!("couldn't connect: {e}"),
                );
                return Err(e);
            }
        };
        let result = async {
            self.check_not_removed(&device)?;
            let (send, recv) = connection.open_bi().await?;
            self.sync_until_removed(&device, send, recv, idle).await
        }
        .await
        .map_err(told_why);
        close(&connection, &result);
        self.record_end(&device, "dialled connection", &result);
        result
    }

    /// The next message from `remote` to act on, if one is ready.
    ///
    /// While this device has no graph, and asks before it takes one, what the
    /// peer sends of its graph is held back, and what it is offered is put
    /// where a person can see it. See [`Peer::ask_before_joining`].
    ///
    /// Fails if `remote` has been removed from the graph, which it may be at
    /// any time: a message already read may be the one after its removal.
    fn next_message(
        &self,
        link: &Link<'_>,
        remote: &str,
        incoming: &mut Incoming,
    ) -> Result<Option<Message>, Error> {
        self.check_not_removed(remote)?;
        // Once there is a graph there is nothing to ask: another device's was
        // taken, and if this is a different one the session refuses it.
        let answer = if self.graph().version() == Version::default() {
            self.offers().answer(remote)
        } else {
            Answer::Accepted
        };
        match answer {
            Answer::Declined => return Err(Error::Declined),
            Answer::Accepted if !incoming.held.is_empty() => {
                self.offers().remove(link.id);
                bump(&self.inner.status_changes);
                return Ok(incoming.held.pop_front());
            }
            Answer::Accepted | Answer::None => {}
        }
        while let Some(frame) = incoming.reader.next_frame()? {
            let decoded = Message::decode(&frame);
            // It may be a whole graph, which importing takes room for.
            drop(frame);
            let message = match decoded {
                Ok(m) => m,
                // From a newer peer; ignore it.
                Err(DecodeError::UnknownType(_)) => continue,
                Err(e) => return Err(e.into()),
            };
            if answer == Answer::None
                && let Message::Updates(sent) | Message::Snapshot(sent) = &message
            {
                if incoming.held.is_empty() {
                    let offer = Offer::read(remote, sent)?;
                    self.record(Level::Info, Some(remote), "offers its graph".to_owned());
                    self.offers().add(link.id, offer);
                    bump(&self.inner.status_changes);
                }
                incoming.held.push_back(message);
                continue;
            }
            return Ok(Some(message));
        }
        Ok(None)
    }

    /// Fails if `device` has been removed from the graph.
    fn check_not_removed(&self, device: &str) -> Result<(), Error> {
        if self.graph().is_removed(device) {
            return Err(Error::PeerRemoved);
        }
        Ok(())
    }

    /// Waits until `device` has been removed from the graph.
    async fn removal_of(&self, device: &str) {
        let mut changes = self.subscribe();
        while !self.graph().is_removed(device) {
            if changes.changed().await.is_err() {
                // Nothing can change it any more.
                std::future::pending::<()>().await;
            }
        }
    }

    /// Fails if `session` has ended because the two can't sync, with the
    /// reason, recording it where there is more to say than that.
    fn check_accepted(&self, session: &Session) -> Result<(), Error> {
        match session.state() {
            State::Incompatible { theirs } => Err(Error::Incompatible(*theirs)),
            State::OtherGraph { theirs } => {
                let ours = self
                    .graph()
                    .graph_id()
                    .map_or_else(|| "none".to_owned(), |id| id.to_string());
                self.record(
                    Level::Problem,
                    session.peer(),
                    format!("the peer's graph is {theirs}, this device's is {ours}"),
                );
                Err(Error::OtherGraph)
            }
            State::Behind => Err(Error::Behind),
            State::PeerBehind => Err(Error::PeerBehind),
            State::Starting | State::Syncing => Ok(()),
        }
    }

    /// What `work` with `device` comes to, unless the device is removed from
    /// the graph first: then the work is dropped where it was, which may be
    /// waiting for a device that has stopped answering.
    async fn until_removed<T>(
        &self,
        device: &str,
        work: impl Future<Output = T>,
    ) -> Result<T, Error> {
        tokio::select! {
            done = work => Ok(done),
            () = self.removal_of(device) => Err(Error::PeerRemoved),
        }
    }

    /// Syncs with `remote` for as long as the graph lets it in.
    async fn sync_until_removed(
        &self,
        remote: &str,
        send: SendStream,
        recv: RecvStream,
        idle: Option<Duration>,
    ) -> Result<(), Error> {
        let synced = self
            .until_removed(remote, self.sync(remote, send, recv, idle))
            .await;
        if synced.is_err() {
            // It may have been stopped after it took a change from the device
            // and before it said so.
            self.changed();
        }
        synced?
    }

    /// Takes what a message brings into the graph, on Rayon's pool, and returns
    /// the session with what to reply.
    async fn import(
        &self,
        mut session: Session,
        message: Message,
    ) -> (Session, Result<Vec<Message>, quiddity_sync::Error>) {
        let peer = self.clone();
        offload(move || {
            // Before the import, so that a move in it can't be taken to have
            // come before our edits.
            if let Err(e) = peer.record_history_blocking(&[]) {
                // History is not worth a sync: say so, and carry on.
                error!(error = %e, "couldn't record history");
                peer.record(
                    Level::Problem,
                    None,
                    format!("couldn't record history: {e}"),
                );
            }
            let replies = session.receive(peer.graph(), message, Timestamp::now());
            (session, replies)
        })
        .await
    }

    /// Syncs with `remote`, the device that the connection's other end has
    /// proved itself to be.
    async fn sync(
        &self,
        remote: &str,
        mut send: SendStream,
        mut recv: RecvStream,
        idle: Option<Duration>,
    ) -> Result<(), Error> {
        let graph = self.graph();
        let mut session = Session::new(self.inner.device.clone());
        let mut publish = self.inner.publish.subscribe();
        let mut gate_changes = self.inner.gate_changes.subscribe();
        let mut presence_changes = self.subscribe_presence();
        let picks = self.inner.picks.get();
        let mut picked = picks.map(|picks| picks.subscribe());
        // What the peer is known to have of them.
        let mut told = Habits::default();
        let mut link = Link {
            peer: self,
            id: self.inner.next_link.fetch_add(1, Ordering::Relaxed),
            device: None,
        };
        let stalled = self.dialling().stalled;
        let mut incoming = Incoming::default();
        let mut answers = self.inner.answers.subscribe();
        let mut buf = vec![0u8; 64 * 1024];
        write(&mut send, &session.hello(graph)).await?;

        // The device may be removed at any time, so each arm below that takes
        // something from it or sends it something asks again first: the check
        // in `next_message` is from before the wait.
        loop {
            while let Some(message) = self.next_message(&link, remote, &mut incoming)? {
                if let Message::Presence(record) = message {
                    if let Some(device) = &link.device {
                        self.presence().presence.receive(device, record);
                        self.presence_changed();
                    }
                    continue;
                }
                if let Message::Habits(theirs) = message {
                    if let Some(picks) = picks
                        && link.device.is_some()
                    {
                        let now = Timestamp::now();
                        told.merge(&theirs, now);
                        picks.merge(&theirs, now);
                    }
                    continue;
                }
                // The hello feeds the device list and presence, and
                // is only the peer's word: the connection isn't.
                if let Message::Hello { device, .. } = &message
                    && device != remote
                {
                    return Err(Error::OtherDevice(device.clone()));
                }
                let carries_graph = matches!(message, Message::Updates(_) | Message::Snapshot(_));
                let replies = if carries_graph {
                    let (back, replies) = self.import(session, message).await;
                    session = back;
                    replies?
                } else {
                    session.receive(graph, message, Timestamp::now())?
                };
                for reply in replies {
                    write(&mut send, &reply).await?;
                }
                self.check_accepted(&session)?;
                if link.device.is_none()
                    && *session.state() == State::Syncing
                    && let Some(device) = session.peer()
                {
                    // Before it is known to be up to date, which is
                    // when a sync in the background stops.
                    if let Some(picks) = picks {
                        tell_picks(picks, &mut told, &mut send).await?;
                    }
                    self.connected(device);
                    link.device = Some(device.to_owned());
                }
                self.note_sync(&link, &session);
                if carries_graph {
                    self.changed();
                }
            }

            // Edits held back go anyway when they have waited long enough.
            let deadline = self.gate().deadline;
            let due = async {
                match deadline {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            let read = async {
                match idle {
                    Some(idle) => {
                        // Quiet means finished only if nothing is owed.
                        let wait = match finished(&session, graph) {
                            Ok(()) => idle,
                            Err(_) => idle.max(stalled),
                        };
                        tokio::time::timeout(wait, recv.read(&mut buf)).await.ok()
                    }
                    None => Some(recv.read(&mut buf).await),
                }
            };
            let picks_changed = async {
                match &mut picked {
                    Some(picked) => picked.changed().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                read = read => {
                    let Some(read) = read else {
                        finished(&session, graph)?;
                        return farewell(send, recv, stalled).await;
                    };
                    let Some(n) = read.map_err(read_error)? else {
                        return match idle {
                            Some(_) => finished(&session, graph),
                            None => Ok(()),
                        };
                    };
                    incoming.reader.push(&buf[..n]);
                }
                changed = presence_changes.changed() => {
                    if changed.is_err() {
                        return Ok(());
                    }
                    self.check_not_removed(remote)?;
                    if let Some(device) = &link.device {
                        let records = self.presence().presence.outgoing(device);
                        for record in records {
                            write(&mut send, &Message::Presence(record)).await?;
                        }
                    }
                }
                changed = picks_changed => {
                    if changed.is_err() {
                        return Ok(());
                    }
                    self.check_not_removed(remote)?;
                    if let Some(picks) = picks
                        && link.device.is_some()
                    {
                        tell_picks(picks, &mut told, &mut send).await?;
                    }
                }
                changed = publish.changed() => {
                    if changed.is_err() {
                        return Ok(());
                    }
                    self.check_not_removed(remote)?;
                    let peer = self.clone();
                    let (back, message) = offload(move || {
                        let message = session.flush(peer.graph(), Timestamp::now());
                        (session, message)
                    })
                    .await;
                    session = back;
                    if let Some(message) = message? {
                        write(&mut send, &message).await?;
                    }
                    self.check_accepted(&session)?;
                    self.note_sync(&link, &session);
                }
                changed = gate_changes.changed() => {
                    // Only the deadline moved: loop to read it again.
                    if changed.is_err() {
                        return Ok(());
                    }
                }
                changed = answers.changed() => {
                    // What was held may be taken now: loop to look.
                    if changed.is_err() {
                        return Ok(());
                    }
                }
                () = due => self.publish_if_due(),
            }
        }
    }
}

/// How this device stands with the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncState {
    /// No other device is listed, and none is connected.
    Alone,
    /// Other devices are listed, none is connected, and no attempt to connect
    /// has failed yet: sync is expected to work, so this is only waiting.
    Connecting,
    /// Other devices are listed, none is connected, and an attempt to connect
    /// has failed.
    Offline,
    /// None is connected, and at least one device has refused to sync, or
    /// been refused, in a way that waiting won't mend. Even a device that
    /// lists no one yet, such as a fresh install, has been told it is
    /// stranded: see
    /// [`SyncDetails::refused`] for who and why.
    Refused,
    /// Connected, but this device lacks something a peer has, or has typing
    /// held back that its peers don't have yet.
    Behind,
    /// Connected, and nothing is outstanding.
    Synced,
    /// As `Synced`, and another device has a block open.
    Present,
}

/// What [`Peer::sync_state`] was worked out from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncDetails {
    pub state: SyncState,
    /// Other devices the graph lists, connected or not.
    pub listed: usize,
    /// The devices connected, by ID, in order.
    pub connected: Vec<ConnectedDevice>,
    /// Blocks with typing held back until someone can see it.
    pub held: usize,
    /// Connected devices, or devices they relay for, with a block open.
    pub watching: usize,
    /// Why the graph couldn't be saved the last time it was tried, if that
    /// is so: a connection that is up says nothing of it.
    pub save_problem: Option<String>,
    /// Devices that have refused to sync, or been refused, since they last
    /// connected. Only these are listed; devices that were merely unreachable
    /// aren't.
    pub refused: Vec<RefusedDevice>,
    /// Graphs waiting for a person to say whether to take one, on a device
    /// that has none: see [`Peer::ask_before_joining`].
    pub offers: Vec<Offer>,
}

/// A device that refused to sync with this one, or that this one refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefusedDevice {
    pub device: String,
    pub reason: Refusal,
}

/// Why two devices will not sync, when waiting won't change it: the person
/// has to act.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// This device is behind the other's history (it was away while the
    /// others compacted, or was restored from an older copy): it has to start
    /// again from a snapshot, and its own edits need saving first.
    Behind,
    /// The other device is behind this one's history. Nothing is wrong here:
    /// the other device is the one that needs to start again.
    PeerBehind,
    /// The other device holds another graph.
    OtherGraph,
    /// The other device's changes carry this device's own node ID: the graph
    /// was copied and both copies have gone on.
    Twin,
    /// This device has been removed from the graph.
    Removed,
    /// The other device doesn't list this one, or hasn't yet.
    NotListed,
}

impl Refusal {
    /// What refused the sync, if `error` is a refusal.
    fn of(error: &Error) -> Option<Self> {
        match error {
            Error::Behind => Some(Self::Behind),
            Error::PeerBehind => Some(Self::PeerBehind),
            Error::OtherGraph => Some(Self::OtherGraph),
            Error::Removed => Some(Self::Removed),
            Error::NotListed => Some(Self::NotListed),
            Error::Twin
            | Error::Sync(quiddity_sync::Error::Graph(quiddity_core::Error::Twin(_))) => {
                Some(Self::Twin)
            }
            _ => None,
        }
    }

    /// The reason as one lower-case word, for output that a program reads.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Behind => "behind",
            Self::PeerBehind => "peer-behind",
            Self::OtherGraph => "other-graph",
            Self::Twin => "twin",
            Self::Removed => "removed",
            Self::NotListed => "not-listed",
        }
    }
}

/// A device this one is connected to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectedDevice {
    pub device: String,
    /// Whether it is known to have something this device lacks.
    pub ahead: bool,
}

impl SyncState {
    /// Whether there is nothing more to wait for: no one to sync with, or
    /// connected with nothing outstanding. `Connecting` and `Offline` aren't (a
    /// device may yet be reached) and neither are `Refused` and `Behind`.
    #[must_use]
    pub const fn is_settled(self) -> bool {
        matches!(self, Self::Alone | Self::Synced | Self::Present)
    }

    /// The state as one lower-case word, for output that a program reads.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Alone => "alone",
            Self::Connecting => "connecting",
            Self::Offline => "offline",
            Self::Refused => "refused",
            Self::Behind => "behind",
            Self::Synced => "synced",
            Self::Present => "present",
        }
    }
}

/// Whether the graph lists devices besides this one, connected or not.
#[derive(Debug, PartialEq)]
enum Roster {
    Others,
    OnlyUs,
}

/// Whether an attempt to connect to a listed device has failed, and no device
/// has connected since.
#[derive(Debug, PartialEq)]
enum Attempts {
    Failed,
    NoneFailed,
}

/// Whether typing is held back until someone can see it.
#[derive(Debug, PartialEq)]
enum Typing {
    Held,
    Sent,
}

/// Whether another device has a block open.
#[derive(Debug, PartialEq)]
enum Attention {
    Watched,
    Unwatched,
}

/// [`SyncState`] from what is known: whether the graph lists other devices,
/// whether an attempt to connect has failed, what each connected peer is known
/// to have, what this device has, whether typing is held back, and whether
/// another device has a block open.
///
/// Sync is assumed to work: with others listed and nobody connected, this is
/// `Connecting` until an attempt has failed, and only then `Offline`.
///
/// Out of date is about what this device is missing or has not sent on
/// purpose. It is not "the versions differ": saving records this device in
/// the graph without sending it, so they would differ for ever.
fn classify(
    roster: Roster,
    attempts: Attempts,
    theirs: &[Version],
    ours: &Version,
    typing: Typing,
    attention: Attention,
) -> SyncState {
    if theirs.is_empty() {
        return match (roster, attempts) {
            (Roster::Others, Attempts::Failed) => SyncState::Offline,
            (Roster::Others, Attempts::NoneFailed) => SyncState::Connecting,
            (Roster::OnlyUs, _) => SyncState::Alone,
        };
    }
    if typing == Typing::Held || theirs.iter().any(|v| !ours.includes(v)) {
        SyncState::Behind
    } else if attention == Attention::Watched {
        SyncState::Present
    } else {
        SyncState::Synced
    }
}

/// The devices connected, in order of ID, from what each connection's peer is
/// known to have. A device with two connections (both dialled at once) is one
/// device, and ahead if either connection's peer is.
fn connected_devices(links: &[(String, Version)], ours: &Version) -> Vec<ConnectedDevice> {
    let mut ahead: BTreeMap<&str, bool> = BTreeMap::new();
    for (device, version) in links {
        *ahead.entry(device).or_default() |= !ours.includes(version);
    }
    ahead
        .into_iter()
        .map(|(device, ahead)| ConnectedDevice {
            device: device.to_owned(),
            ahead,
        })
        .collect()
}

fn bump(counter: &watch::Sender<u64>) {
    counter.send_modify(|n| *n = n.wrapping_add(1));
}

async fn write(send: &mut SendStream, message: &Message) -> Result<(), Error> {
    let payload = message.encode();
    send.write_all(&frame_header(&payload)?).await?;
    send.write_all(&payload).await?;
    Ok(())
}

/// Tells the peer what has been picked that it isn't known to have, which is
/// what `told` says.
async fn tell_picks(picks: &Picks, told: &mut Habits, send: &mut SendStream) -> Result<(), Error> {
    let now = Timestamp::now();
    let news = picks.news(told, now);
    if !news.is_empty() {
        told.merge(&news, now);
        write(send, &Message::Habits(news)).await?;
    }
    Ok(())
}

/// Whether this device has everything the peer is known to, and if not, why
/// not.
fn finished(session: &Session, graph: &Graph) -> Result<(), Error> {
    if *session.state() != State::Syncing {
        return Err(Error::Silent);
    }
    if !graph.version().includes(session.theirs()) {
        return Err(Error::Unfinished);
    }
    Ok(())
}

/// Ends a sync from this side, and waits for the peer to have read all it was
/// sent: it closes its own side when it has. Closing the connection without
/// waiting would throw away whatever it hadn't read yet.
async fn farewell(
    mut send: SendStream,
    mut recv: RecvStream,
    patience: Duration,
) -> Result<(), Error> {
    // Fails only if the stream is closed already, and reading says why.
    let _ = send.finish();
    let closed = async {
        let mut rest = [0u8; 1024];
        loop {
            match recv.read(&mut rest).await {
                // Said since we were done: the next sync brings it.
                Ok(Some(_)) => {}
                Ok(None) => return Ok(()),
                Err(ReadError::ConnectionLost(ConnectionError::ApplicationClosed(closed)))
                    if closed.error_code == 0u32.into() =>
                {
                    return Ok(());
                }
                Err(e) => return Err(read_error(e)),
            }
        }
    };
    tokio::time::timeout(patience, closed)
        .await
        .unwrap_or(Err(Error::Unconfirmed))
}

fn close(connection: &Connection, result: &Result<(), Error>) {
    let (code, reason) = close_code(result);
    connection.close(code.into(), reason);
}

/// What a sync that ended with `result` closes its connection with: the code
/// tells the peer why, as [`read_error`] reads it, and the text is for people.
fn close_code(result: &Result<(), Error>) -> (u32, &'static [u8]) {
    match result {
        Err(Error::PeerBehind) => (BEHIND, b"behind this device's history"),
        Err(Error::OtherGraph) => (OTHER_GRAPH, b"another graph"),
        Err(Error::PeerRemoved) => (REMOVED, b"removed from the graph"),
        Err(Error::OtherDevice(_)) => (OTHER_DEVICE, b"not the device it says it is"),
        Err(e) if Refusal::of(e) == Some(Refusal::Twin) => {
            (TWIN, b"a copy that edits as the same node")
        }
        _ => (0, b"done"),
    }
}

/// The error for a connection that the peer closed with the reason in
/// [`close_code`]: that, not the lost connection.
fn read_error(e: ReadError) -> Error {
    told_why(e.into())
}

/// `e`, or if it is only that the peer closed the connection, the reason it gave
/// for that, if this build knows it. Which of reading and writing finds out first
/// is chance.
fn told_why(e: Error) -> Error {
    let known = [
        (NOT_LISTED, Error::NotListed),
        (BEHIND, Error::Behind),
        (OTHER_GRAPH, Error::OtherGraph),
        (TWIN, Error::Twin),
        (REMOVED, Error::Removed),
    ];
    let code = closed_by_peer(&e).map(|closed| closed.error_code);
    known
        .into_iter()
        .find(|(known, _)| code == Some((*known).into()))
        .map_or(e, |(_, why)| why)
}

/// Sleeps until `at`, or for ever with nothing to wait for.
async fn sleep_until(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// Why an endpoint could not be started.
pub type NetError = Box<dyn std::error::Error + Send + Sync>;

/// Binds an endpoint with `key`. With `local` it listens on that address
/// only, with no relays or address lookup: for a local network, or testing.
/// Otherwise it looks devices up through n0's servers and by mDNS on the local
/// network.
pub async fn bind(key: SecretKey, local: Option<SocketAddr>) -> Result<Endpoint, NetError> {
    bind_with(key, local, LocalLookup::Used).await
}

/// Whether devices are looked for on the local network as soon as an endpoint
/// is bound.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LocalLookup {
    /// By mDNS, beside the n0 servers.
    Used,
    /// Not yet, for a system that doesn't let the app use the local network:
    /// [`look_on_local_network`] starts it once it does.
    Left,
}

/// Whether an endpoint bound this way looks on the local network from the
/// start: a local one has no lookup at all.
fn looks_at_once(local: Option<SocketAddr>, lookup: LocalLookup) -> bool {
    local.is_none() && lookup == LocalLookup::Used
}

/// [`bind`], with the local network left alone for now if `lookup` says so.
pub async fn bind_with(
    key: SecretKey,
    local: Option<SocketAddr>,
    lookup: LocalLookup,
) -> Result<Endpoint, NetError> {
    bind_for(key, local, lookup, None).await
}

/// [`bind_with`], telling `peer` which devices mDNS hears.
async fn bind_for(
    key: SecretKey,
    local: Option<SocketAddr>,
    lookup: LocalLookup,
    peer: Option<&Peer>,
) -> Result<Endpoint, NetError> {
    debug!(?local, "binding an endpoint");
    let builder = match local {
        Some(addr) => Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::Disabled)
            .bind_addr(addr)?,
        None => Endpoint::builder(presets::N0),
    };
    let endpoint = builder
        .secret_key(key)
        .alpns(vec![ALPN.to_vec(), blobs::ALPN.to_vec()])
        .bind()
        .await?;
    if looks_at_once(local, lookup) {
        nearby::add_mdns(&endpoint, peer).await;
    }
    Ok(endpoint)
}

/// Starts the local network lookup for an endpoint bound with
/// [`LocalLookup::Left`], telling `peer`, which it serves, which devices are
/// heard. Call it once: each call adds another lookup. It returns before the
/// lookup has started, and must be called on a Tokio runtime.
pub fn look_on_local_network(endpoint: &Endpoint, peer: &Peer) {
    let (endpoint, peer) = (endpoint.clone(), peer.clone());
    tokio::spawn(async move { nearby::add_mdns(&endpoint, Some(&peer)).await });
}

/// A peer on the network: an endpoint that serves it and, unless it is
/// local, dials the devices its graph lists. Dropping it stops dialling;
/// [`Server::shutdown`] closes the endpoint too.
#[derive(Debug)]
pub struct Server {
    router: Router,
    dialler: Option<tokio::task::JoinHandle<()>>,
    fetcher: Option<tokio::task::JoinHandle<()>>,
}

impl Server {
    #[must_use]
    pub fn endpoint(&self) -> &Endpoint {
        self.router.endpoint()
    }

    /// Closes the endpoint, and with it every connection.
    pub async fn shutdown(self) -> Result<(), NetError> {
        Ok(self.router.shutdown().await?)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        for task in [&self.dialler, &self.fetcher].into_iter().flatten() {
            task.abort();
        }
    }
}

/// Starts `peer` on the network with this device's `key`. See [`bind`] for
/// `local`; with it, devices can't be found from their IDs, so none is
/// dialled and they must dial in.
pub async fn serve(
    peer: &Peer,
    key: SecretKey,
    local: Option<SocketAddr>,
) -> Result<Server, NetError> {
    serve_at(peer, key, local, HashMap::new(), LocalLookup::Used).await
}

/// [`serve`], told where some devices are. Where there is no address lookup
/// (`local`) that is the only way to dial one, so with any `known` the
/// listed devices are dialled even then; the rest, if there is a lookup,
/// are found from their IDs as usual. Blobs are fetched from them the same
/// way. `lookup` is whether to look on the local network from the start.
#[expect(
    clippy::implicit_hasher,
    reason = "callers build the map with the default hasher"
)]
pub async fn serve_at(
    peer: &Peer,
    key: SecretKey,
    local: Option<SocketAddr>,
    known: HashMap<EndpointId, SocketAddr>,
    lookup: LocalLookup,
) -> Result<Server, NetError> {
    let mut router = Router::builder(bind_for(key, local, lookup, Some(peer)).await?)
        .incoming_filter(Arc::new(ignore_unreadable))
        .accept(ALPN, peer.clone());
    let blobs = peer.blobs();
    if let Some(blobs) = &blobs {
        let gate = peer.clone();
        let files = Files {
            peer: peer.clone(),
            provider: blobs.provider(move |id| gate.permits(id)),
        };
        router = router.accept(blobs::ALPN, files);
    }
    let router = router.spawn();
    let known = Arc::new(known);
    let dialler = (local.is_none() || !known.is_empty()).then(|| {
        let (peer, endpoint, known) = (peer.clone(), router.endpoint().clone(), Arc::clone(&known));
        tokio::spawn(async move {
            peer.dial_listed(&endpoint, move |id| address_in(&known, id))
                .await;
        })
    });
    let fetcher = blobs.map(|blobs| {
        let (peer, endpoint, known) = (peer.clone(), router.endpoint().clone(), Arc::clone(&known));
        let (ask, asks) = mpsc::unbounded_channel();
        *peer.inner.asks.lock() = Some(ask);
        tokio::spawn(async move {
            let address = |id| address_in(&known, id);
            tokio::join!(
                peer.fetch_blobs(&endpoint, &blobs, address),
                peer.answer_asks(&endpoint, &blobs, address, asks),
            );
        })
    });
    Ok(Server {
        router,
        dialler,
        fetcher,
    })
}

/// Drops, quietly, a connection whose first packet can't be decrypted, which
/// accepting it would do with a warning that it failed to authenticate.
///
/// Such a packet is usually left over from a connection already closed: a
/// relay answering the endpoint's question about its own address can be heard
/// after the endpoint has finished with it, and is taken for a new caller. No
/// one has said who they are at this point, so nothing is being refused, and
/// the address of a direct sender is not verified.
fn ignore_unreadable(incoming: &iroh::endpoint::Incoming) -> IncomingFilterOutcome {
    if incoming.decrypt().is_some() {
        return IncomingFilterOutcome::Accept;
    }
    debug!(
        from = ?incoming.remote_addr(),
        "ignored a packet that couldn't be decrypted"
    );
    // No answer is sent, which is also what a failed accept does.
    IncomingFilterOutcome::Ignore
}

/// Where a device is: the address it was told it is at, or, with none, just
/// its ID, which needs an address lookup to be dialled.
fn address_in(known: &HashMap<EndpointId, SocketAddr>, id: EndpointId) -> EndpointAddr {
    let addr = EndpointAddr::new(id);
    match known.get(&id) {
        Some(at) => addr.with_ip_addr(*at),
        None => addr,
    }
}

/// Reads where devices are, written `ID=ADDRESS` and separated by commas,
/// such as `3f2a…=127.0.0.1:7701,9c1d…=192.168.1.20:7701`.
pub fn known_addresses(text: &str) -> Result<HashMap<EndpointId, SocketAddr>, String> {
    let mut known = HashMap::new();
    for entry in text.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let (id, at) = entry
            .split_once('=')
            .ok_or_else(|| format!("{entry:?} is not ID=ADDRESS"))?;
        let id = read_device(id).map_err(|e| format!("{id:?}: {e}"))?;
        let at: SocketAddr = at
            .trim()
            .parse()
            .map_err(|_| format!("{at:?} is not an address"))?;
        known.insert(id, at);
    }
    Ok(known)
}

/// How many changes a device must have moved on before this one records where
/// it has got to again: see [`Peer::record_horizons`].
const HORIZON_STEP: u64 = 1_000;

/// How long after a change the writer looks for commits to write down: not on
/// every keystroke, and well after a save.
const WRITE_AFTER: Duration = Duration::from_mins(1);

/// Saves the graph shortly after it changes, batching bursts of changes.
/// Duplicate journals that arrived from different devices are merged first,
/// and the merge is sent on to connected devices.
///
/// If the peer keeps a blob store, the commits that have settled are written
/// to it by a task of its own, and a save compacts no further than the oldest
/// commit that hasn't been written (`Contents::Kept`). A peer given a blob store
/// after this is called saves as one without.
///
/// [`Saver::stop`] stops both, and lets the peer go. Dropping the handle
/// leaves them running.
#[allow(
    clippy::must_use_candidate,
    reason = "the command line saves for as long as it runs, and never stops"
)]
pub fn save_on_change(peer: Peer, store: store::Store) -> Saver {
    let mut changes = peer.subscribe();
    let (store, writer) = match peer.blobs() {
        Some(_) => (
            store.with_contents(store::Contents::Kept),
            Some(peer.clone()),
        ),
        None => (store, None),
    };
    let (stop, mut stopped) = oneshot::channel();
    let task = tokio::spawn(async move {
        // Dropped with the task, which stops the writer.
        let mut tasks = JoinSet::new();
        if let Some(peer) = writer {
            tasks.spawn(write_on_change(peer));
        }
        // Only an asked for stop: a dropped handle is not one.
        let stopped = async move {
            if (&mut stopped).await.is_err() {
                std::future::pending::<()>().await;
            }
        };
        tokio::pin!(stopped);
        loop {
            // Waited for between saves only, so that a save under way is
            // finished, and has let go of the graph, when `stop` returns.
            let due = async {
                changes.changed().await?;
                tokio::time::sleep(Duration::from_millis(500)).await;
                Ok::<_, watch::error::RecvError>(())
            };
            tokio::select! {
                due = due => if due.is_err() { return },
                () = &mut stopped => return,
            }
            changes.mark_unchanged();
            let saved = tidy_and_save(peer.clone(), store.clone()).await;
            peer.set_save_problem(saved.as_ref().err().cloned());
            if let Err(e) = saved {
                error!(error = %e, "saving failed");
                // Where a phone's owner can see it: the log is not kept
                // anywhere else they can read.
                peer.record(Level::Problem, None, format!("saving failed: {e}"));
            }
        }
    });
    Saver { stop, task }
}

/// The task that [`save_on_change`] starts.
#[derive(Debug)]
pub struct Saver {
    stop: oneshot::Sender<()>,
    task: tokio::task::JoinHandle<()>,
}

impl Saver {
    /// Stops saving, and returns once nothing of it holds the store. A change
    /// that was waiting to be saved is left for the caller to save.
    pub async fn stop(self) {
        // A task that has already ended has nothing to stop.
        let _ = self.stop.send(());
        drop(self.task.await);
    }
}

/// One save: the graph tidied on Rayon's pool, then written on a blocking
/// thread, since that is mostly disk.
async fn tidy_and_save(peer: Peer, store: store::Store) -> Result<(), String> {
    peer.tidy().await.map_err(|e| e.to_string())?;
    type Failed = Box<dyn std::error::Error + Send + Sync>;
    tokio::task::spawn_blocking(move || -> Result<(), Failed> {
        store.save_blocking(peer.graph())?;
        // After the save, which is what lists this device. Recording changes
        // the graph, so there is another save, once.
        peer.record_tier()?;
        peer.record_horizons()?;
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

/// Whether every commit settled in `now` had settled in `before`, so that
/// the writer's last pass missed none.
fn nothing_settled_since(before: &HashSet<CommitKey>, now: &HashSet<CommitKey>) -> bool {
    now.is_subset(before)
}

/// Writes the commits that have settled: a while after the graph changes, and
/// when the next commit is due to settle, so that one that settles between
/// changes is written then rather than at the next change. See
/// [`Peer::write_settled`].
async fn write_on_change(peer: Peer) {
    let mut changes = peer.subscribe();
    loop {
        // `None` is the timer going off, which is a reason to write too.
        let woken = match peer.settles_in() {
            Some(due) => tokio::time::timeout(due, changes.changed()).await.ok(),
            None => Some(changes.changed().await),
        };
        match woken {
            Some(Err(_)) => break,
            Some(Ok(())) => tokio::time::sleep(WRITE_AFTER).await,
            None => {}
        }
        // Fold what the rules now allow before choosing what to write: a
        // commit about to be folded is not worth the second it takes to
        // rebuild, and a session can have reached a day old since the save's
        // tidy ran. Any folds are announced on the peer's own channel, which
        // the saving task also watches, so marking this receiver unchanged
        // below doesn't lose them.
        if let Err(e) = peer.tidy().await {
            warn!(error = %e, "tidying before writing failed");
        }
        changes.mark_unchanged();
        // A batch takes a while, and a commit can settle during it. Its timer
        // is spent by then (`settles_in` skips what has settled), so without
        // another pass it would wait for the next change.
        loop {
            let before = peer.settled_keys(peer.inner.tidier.elapsed());
            match peer.write_settled().await {
                Ok(done) => debug!(?done, "wrote commits' contents"),
                Err(e) => {
                    warn!(error = %e, "writing commits' contents failed");
                    break;
                }
            }
            if nothing_settled_since(&before, &peer.settled_keys(peer.inner.tidier.elapsed())) {
                break;
            }
        }
    }
}

impl ProtocolHandler for Peer {
    #[instrument(level = "debug", skip_all, fields(remote = %written_device(&connection.remote_id())))]
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        let device = connection.remote_id().to_string();
        if let Err(e) = self.check_not_removed(&device) {
            warn!("refusing a device that has been removed from the graph");
            self.record(
                Level::Problem,
                Some(&device),
                "refused a connection: the device has been removed from the graph".to_owned(),
            );
            close(&connection, &Err(e));
            return Ok(());
        }
        if !self.permits(&connection.remote_id()) {
            let paths = connection.paths();
            let path = paths.iter().find(iroh::endpoint::Path::is_selected);
            let from = whence(path.as_ref().map(iroh::endpoint::Path::remote_addr));
            warn!(%from, "refusing a device that isn't allowed: see `allow`");
            self.record(
                Level::Problem,
                Some(&device),
                format!(
                    "refused a connection{from}: the device isn't listed in the graph or let in"
                ),
            );
            connection.close(NOT_LISTED.into(), b"not allowed");
            return Ok(());
        }
        self.record(
            Level::Info,
            Some(&device),
            "accepted a connection".to_owned(),
        );
        let result = async {
            let (send, recv) = connection.accept_bi().await?;
            self.sync_until_removed(&device, send, recv, None).await
        }
        .await
        .map_err(told_why);
        close(&connection, &result);
        self.record_end(&device, "accepted connection", &result);
        accept_ended(result)
    }
}

/// Where a caller came from, to follow "a connection" in a sentence: which
/// machine it was, when its ID says nothing to the person reading.
fn whence(addr: Option<&TransportAddr>) -> String {
    match addr {
        Some(TransportAddr::Ip(at)) => format!(" from {at}"),
        Some(TransportAddr::Relay(relay)) => format!(" through the relay {relay}"),
        _ => String::new(),
    }
}

/// What iroh is told of how a connection it handed over ended.
fn accept_ended(result: Result<(), Error>) -> Result<(), AcceptError> {
    match result {
        // A phone that sleeps or leaves the network never says goodbye, and
        // iroh would warn a second time if we returned the error.
        Err(e) if peer_went_away(&e) => {
            info!(error = %e, "sync ended: the peer went away");
            Ok(())
        }
        Err(e) => {
            warn!(error = %e, "sync ended");
            Err(AcceptError::from_err(e))
        }
        Ok(()) => Ok(()),
    }
}

/// Gives blobs to the devices that may have them. iroh-blobs asks only when a
/// device connects, so this ends the connection of one that is removed later,
/// with whatever is being sent on it.
#[derive(Debug)]
struct Files {
    peer: Peer,
    provider: iroh_blobs::BlobsProtocol,
}

impl ProtocolHandler for Files {
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        let device = connection.remote_id().to_string();
        tokio::select! {
            ended = self.provider.accept(connection.clone()) => ended,
            () = self.peer.removal_of(&device) => {
                close(&connection, &Err(Error::PeerRemoved));
                Ok(())
            }
        }
    }

    async fn shutdown(&self) {
        self.provider.shutdown().await;
    }
}

/// Why the other device closed the connection, if it did so deliberately and
/// not as a goodbye: a refusal, or one of the reasons in [`close`].
fn refused_by_peer(e: &Error) -> Option<String> {
    closed_by_peer(e)
        .filter(|closed| closed.error_code != 0u32.into())
        .map(|closed| String::from_utf8_lossy(&closed.reason).into_owned())
}

/// What the peer closed the connection with, if that is why `e` happened.
fn closed_by_peer(e: &Error) -> Option<&ApplicationClose> {
    match e {
        Error::Connection(ConnectionError::ApplicationClosed(closed))
        | Error::Read(ReadError::ConnectionLost(ConnectionError::ApplicationClosed(closed)))
        | Error::Write(WriteError::ConnectionLost(ConnectionError::ApplicationClosed(closed))) => {
            Some(closed)
        }
        _ => None,
    }
}

/// Whether a sync ended because the connection did, which is the peer's doing
/// and nothing to act on, rather than because of something said on it.
fn peer_went_away(e: &Error) -> bool {
    matches!(
        e,
        Error::Connection(_)
            | Error::Read(ReadError::ConnectionLost(_))
            | Error::Write(WriteError::ConnectionLost(_))
    )
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::task::{Context, Waker};

    use super::*;

    #[test]
    fn a_caller_is_placed_by_its_address_or_its_relay() {
        let at = TransportAddr::Ip(SocketAddr::from(([192, 168, 1, 5], 4000)));
        assert_eq!(whence(Some(&at)), " from 192.168.1.5:4000");
        let relay = TransportAddr::Relay("https://relay.example/".parse().unwrap());
        assert_eq!(
            whence(Some(&relay)),
            " through the relay https://relay.example/"
        );
        assert_eq!(whence(None), "");
    }

    #[test]
    fn only_an_endpoint_with_lookup_that_may_looks_on_the_local_network() {
        let local = Some(SocketAddr::from(([127, 0, 0, 1], 0)));
        assert!(looks_at_once(None, LocalLookup::Used));
        assert!(!looks_at_once(None, LocalLookup::Left));
        assert!(!looks_at_once(local, LocalLookup::Used));
        assert!(!looks_at_once(local, LocalLookup::Left));
    }

    /// A device that is asked for files and never answers, and passes on the
    /// connections it was asked on.
    #[derive(Debug)]
    struct Hangs(mpsc::UnboundedSender<Connection>);

    impl ProtocolHandler for Hangs {
        async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
            let _asked = connection.accept_bi().await?;
            self.0.send(connection.clone()).unwrap();
            connection.closed().await;
            Ok(())
        }
    }

    /// Removing a device ends what is being fetched from it, one file or
    /// several, and nothing more is asked of it.
    #[tokio::test]
    async fn fetching_from_a_device_stops_when_it_is_removed() {
        let local = Some(SocketAddr::from(([127, 0, 0, 1], 0)));
        let (connections, mut asked) = mpsc::unbounded_channel();
        let other = Router::builder(bind(SecretKey::generate(), local).await.unwrap())
            .accept(blobs::ALPN, Hangs(connections))
            .spawn();
        let id = other.endpoint().id();
        let addr = EndpointAddr::new(id).with_ip_addr(other.endpoint().bound_sockets()[0]);
        let endpoint = bind(SecretKey::generate(), local).await.unwrap();
        let dir = tempfile::tempdir().unwrap();
        let store = blobs::Blobs::open(dir.path()).unwrap();
        let hashes = vec![blobs::Hash::new(b"one"), blobs::Hash::new(b"two")];
        let peer = Peer::new(Graph::new(), Allowed::Any, "us");
        peer.allow(&id.to_string()).unwrap();

        let remove = async {
            let connections = [asked.recv().await.unwrap(), asked.recv().await.unwrap()];
            assert!(peer.graph().remove_device(&id.to_string()).unwrap());
            peer.changed();
            for connection in connections {
                let closed = connection.closed().await;
                assert!(
                    matches!(&closed, ConnectionError::ApplicationClosed(why) if why.error_code == REMOVED.into()),
                    "{closed:?}"
                );
            }
        };
        let all = async {
            tokio::join!(
                peer.fetch_from(&endpoint, &store, addr.clone(), hashes[0]),
                peer.fetch_all(&endpoint, &store, addr.clone(), hashes.clone()),
                remove,
            )
        };
        // Sooner than a device that says nothing is given up on.
        let (one, left, ()) = tokio::time::timeout(STALLED / 2, all).await.unwrap();
        assert!(one.is_err());
        assert_eq!(left, hashes);

        assert!(
            peer.fetch_from(&endpoint, &store, addr, hashes[0])
                .await
                .is_err()
        );
        assert!(asked.try_recv().is_err(), "it isn't asked again");
    }

    /// Tidying records what the device wrote as commits, claims its node, and
    /// has the graph saved once; with nothing new it does neither.
    #[test]
    fn properties_blocks_are_joined_once_nobody_is_in_them() {
        let graph = Graph::new_as(NodeId::new(1));
        let page = graph.create_entity("Page", &[]).unwrap();
        let other = Graph::blank();
        other.import(&graph.snapshot().unwrap()).unwrap();
        let first = graph.create_block(Some(page), Some(0), "a:: 1").unwrap();
        let second = other.create_block(Some(page), Some(0), "b:: 2").unwrap();
        graph.import(&other.snapshot().unwrap()).unwrap();
        let [first, second] = graph.children(page)[..] else {
            panic!("{first} and {second} should both be there")
        };
        // Whichever Loro put first, this device speaks for its maker.
        let peer = Peer::new(graph, Allowed::Any, "me");
        peer.record_history_blocking(&[other.node_id()]).unwrap();
        for open in [first, second] {
            peer.set_focus([open.to_string()]);
            assert!(!peer.tidy_blocking().unwrap(), "someone is typing in it");
        }
        peer.set_focus(Vec::<String>::new());
        assert!(peer.tidy_blocking().unwrap());
        assert_eq!(peer.graph().text(second).unwrap(), "");
        assert_eq!(peer.graph().entity_properties(page).unwrap().len(), 2);
        assert!(!peer.tidy_blocking().unwrap(), "once");
    }

    #[test]
    fn a_name_that_lost_to_another_is_settled_once() {
        let graph = Graph::new_as(NodeId::new(1));
        let page = graph.create_entity("Page", &[]).unwrap();
        let other = Graph::blank();
        other.import(&graph.snapshot().unwrap()).unwrap();
        for (replica, name) in [(&graph, "One"), (&other, "Two")] {
            replica.rename_entity(page, name).unwrap();
            replica.commit();
        }
        graph.import(&other.snapshot().unwrap()).unwrap();
        // Whichever Loro put first, this device speaks for who wrote it. The
        // aliases are in one block, so that nothing else is to be tidied.
        let blocks = graph.children(page);
        graph.delete_block(blocks[1]).unwrap();
        let peer = Peer::new(graph, Allowed::Any, "me");
        peer.record_history_blocking(&[other.node_id()]).unwrap();
        assert!(peer.tidy_blocking().unwrap());
        assert_eq!(peer.graph().text(page).unwrap().lines().count(), 1);
        assert!(!peer.tidy_blocking().unwrap(), "once");
    }

    #[test]
    fn tidying_records_the_commits_of_what_the_device_wrote() {
        let peer = Peer::new(Graph::new(), Allowed::Any, "me");
        let changes = peer.subscribe();
        peer.graph().create_block(None, None, "Page").unwrap();
        peer.tidy_blocking().unwrap();
        assert_eq!(peer.graph().commits().len(), 1);
        assert_eq!(
            peer.graph().device_of(peer.graph().node_id()).as_deref(),
            Some("me")
        );
        assert!(changes.has_changed().unwrap());
        let seen = *peer.subscribe().borrow();
        assert_eq!(peer.record_history_blocking(&[]).unwrap(), 0);
        assert!(!peer.tidy_blocking().unwrap());
        assert_eq!(*peer.subscribe().borrow(), seen);
        assert_eq!(peer.graph().commits().len(), 1);
    }

    /// Tidying folds what the rules allow, once it is old enough by this
    /// device's clock, and has the graph saved when it does.
    #[tokio::test(start_paused = true)]
    async fn tidying_folds_old_commits_and_saves() {
        use quiddity_core::Session;
        let graph = Graph::new_as(NodeId::new(1));
        let block = graph.create_block(None, None, "one").unwrap();
        for text in ["two", "three"] {
            graph.commit();
            for commit in graph
                .cut_commits(graph.node_id(), Session::Continues, Timestamp::now())
                .unwrap()
            {
                graph.record_commit(&commit).unwrap();
            }
            graph.set_text(block, text).unwrap();
        }
        graph.commit();
        graph
            .vouch_for("them", &graph.version(), Timestamp::now())
            .unwrap();
        let peer = Peer::new(graph, Allowed::Any, "me");
        // The first go records what is left, and starts the commits' clocks.
        peer.tidy_blocking().unwrap();
        let before = peer.graph().commits().len();
        let changes = peer.subscribe();
        peer.tidy_blocking().unwrap();
        assert_eq!(peer.graph().commits().len(), before, "too new to fold");
        assert!(!changes.has_changed().unwrap());

        peer.graph()
            .vouch_for("them", &peer.graph().version(), Timestamp::now())
            .unwrap();
        tokio::time::advance(Duration::from_hours(48)).await;
        peer.tidy_blocking().unwrap();
        assert!(peer.graph().commits().len() < before);
        assert!(changes.has_changed().unwrap());
    }

    /// A horizon is recorded for a connected device, and again only once it
    /// has moved a step on: a device that is ahead of this one is recorded as
    /// far as this one can place it, and this device never records itself.
    #[test]
    fn horizons_are_recorded_a_step_at_a_time() {
        let graph = Graph::new_as(NodeId::new(1));
        graph.create_block(None, None, "one").unwrap();
        graph.commit();
        let first = graph.version();
        let peer = Peer::new(graph, Allowed::Any, "me");
        let hears = |peer: &Peer, version: &Version| {
            peer.syncs().insert(7, ("them".to_owned(), version.clone()));
        };
        assert!(!peer.record_horizons_by(1).unwrap(), "nobody is connected");

        hears(&peer, &first);
        let saves = peer.subscribe();
        let publishes = peer.inner.publish.subscribe();
        assert!(peer.record_horizons_by(1).unwrap());
        assert!(saves.has_changed().unwrap());
        assert!(!publishes.has_changed().unwrap());
        let heads = peer.graph().horizon("me", "them").unwrap();
        assert_eq!(peer.graph().version_of_heads(&heads), Some(first.clone()));
        assert!(
            !peer.record_horizons_by(1).unwrap(),
            "it hasn't moved: only what it has since counts, not this device's own record"
        );

        peer.graph().create_block(None, None, "two").unwrap();
        peer.graph().commit();
        let second = peer.graph().version();
        hears(&peer, &second);
        let moved = second.changes_beyond(&first);
        assert!(
            !peer.record_horizons_by(moved + 1).unwrap(),
            "short of a step"
        );
        assert!(peer.record_horizons_by(moved).unwrap(), "a whole step");

        peer.syncs().insert(8, ("me".to_owned(), second));
        peer.record_horizons_by(1).unwrap();
        assert_eq!(peer.graph().horizon("me", "me"), None, "never itself");

        // The step the node itself takes is a long one.
        assert!(!peer.record_horizons().unwrap());
        let long = "x".repeat(usize::try_from(HORIZON_STEP).unwrap());
        peer.graph().create_block(None, None, &long).unwrap();
        peer.graph().commit();
        hears(&peer, &peer.graph().version());
        assert!(peer.record_horizons().unwrap());
    }

    /// A replica that has joined no graph stays blank, though a device it is
    /// talking to has been heard from.
    #[test]
    fn a_blank_peer_records_no_horizon() {
        let peer = Peer::new(Graph::blank(), Allowed::Any, "me");
        peer.syncs()
            .insert(7, ("them".to_owned(), Version::default()));
        assert!(!peer.record_horizons_by(1).unwrap());
        assert_eq!(peer.graph().version(), Version::default());
    }

    /// Only what has settled is written, and once: the commits a day old that
    /// every device has stored get their content, and the next go finds
    /// nothing to do.
    #[tokio::test]
    async fn the_writer_writes_what_has_settled_and_once() {
        use quiddity_core::Session;
        let graph = Graph::new_as(NodeId::new(1));
        let block = graph.create_block(None, None, "one").unwrap();
        graph.commit();
        for text in ["one", "two", "three"] {
            graph.set_text(block, text).unwrap();
            graph.commit();
            for commit in graph
                .cut_commits(graph.node_id(), Session::Continues, Timestamp::now())
                .unwrap()
            {
                graph.record_commit(&commit).unwrap();
            }
        }
        graph
            .vouch_for("them", &graph.version(), Timestamp::now())
            .unwrap();
        let peer = Peer::new(graph, Allowed::Any, "me");
        let dir = tempfile::tempdir().unwrap();
        peer.set_blobs(blobs::Blobs::open(dir.path()).unwrap());
        let day = Duration::from_hours(24);

        // Nothing is old enough yet, and the first sight starts the clock.
        let early = peer.write_settled_at(Duration::ZERO).await.unwrap();
        assert_eq!(early, Written::default());
        let before = peer.graph().commits();
        assert!(before.iter().all(|c| c.content.is_none()));

        let done = peer.write_settled_at(day).await.unwrap();
        assert_eq!(done.written, before.len());
        let after = peer.graph().commits();
        assert!(after.iter().all(|c| c.content.is_some()));
        assert_eq!(
            peer.write_settled_at(day * 2).await.unwrap(),
            Written {
                kept: after.len(),
                ..Written::default()
            }
        );
    }

    /// A phone doesn't write what a desktop has written already, and writes what
    /// nobody has.
    #[tokio::test]
    async fn a_phone_writes_only_what_nobody_keeps() {
        let graph = Graph::new_as(NodeId::new(1));
        for device in ["me", "desktop"] {
            graph
                .record_stored_at(device, &graph.version(), Timestamp::now())
                .unwrap();
        }
        graph
            .record_tier("desktop", AvailabilityTier::Mains)
            .unwrap();
        let peer = Peer::new(graph, Allowed::Any, "me");
        peer.set_tier(AvailabilityTier::Phone);
        for name in ["one", "two"] {
            peer.graph().create_block(None, None, name).unwrap();
            peer.record_history_blocking(&[]).unwrap();
        }
        let first = peer.graph().commits()[0].clone();
        let content = peer.graph().content_at(&first.version).unwrap().hash();
        peer.graph().record_content(first.key, content).unwrap();
        for device in ["me", "desktop"] {
            peer.graph()
                .record_stored_at(device, &peer.graph().version(), Timestamp::now())
                .unwrap();
        }
        let held = peer.graph().version();
        peer.graph().record_held("desktop", Some(&held)).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let blobs = blobs::Blobs::open(dir.path()).unwrap();
        peer.set_blobs(blobs.clone());

        peer.write_settled_at(Duration::ZERO).await.unwrap();
        let done = peer.write_settled_at(Duration::from_hours(24)).await;
        assert_eq!(done.unwrap().written, 1);
        assert!(peer.graph().commits().iter().all(|c| c.content.is_some()));
        assert!(!blobs.has(history_blobs::hash_of(content)).await.unwrap());
    }

    /// The writer writes a commit when it settles, with nothing changing in
    /// between: nobody has to edit for a day-old commit to be written.
    #[tokio::test(start_paused = true)]
    async fn the_writer_writes_a_commit_when_it_settles_without_a_change() {
        use quiddity_core::Session;
        let graph = Graph::new_as(NodeId::new(1));
        let block = graph.create_block(None, None, "one").unwrap();
        graph.commit();
        for text in ["one", "two", "three"] {
            graph.set_text(block, text).unwrap();
            graph.commit();
            for commit in graph
                .cut_commits(graph.node_id(), Session::Continues, Timestamp::now())
                .unwrap()
            {
                graph.record_commit(&commit).unwrap();
            }
        }
        graph
            .vouch_for("them", &graph.version(), Timestamp::now())
            .unwrap();
        let peer = Peer::new(graph, Allowed::Any, "me");
        let dir = tempfile::tempdir().unwrap();
        peer.set_blobs(blobs::Blobs::open(dir.path()).unwrap());
        let writer = tokio::spawn(write_on_change(peer.clone()));
        let written = |peer: &Peer| peer.graph().commits().iter().all(|c| c.content.is_some());
        let before = peer.graph().commits().len();

        tokio::time::sleep(Duration::from_hours(23)).await;
        assert!(!written(&peer), "not a day old yet");
        tokio::time::sleep(Duration::from_hours(2)).await;
        assert!(written(&peer), "settled, and written with no change");
        assert!(
            peer.graph().commits().len() < before,
            "folded before it wrote, so the folded commits weren't rebuilt"
        );
        writer.abort();
    }

    /// The writer goes round again only for a commit that settled during the
    /// pass; one that folded away in the meantime is no reason to.
    #[test]
    fn the_writer_goes_round_again_only_for_a_newly_settled_commit() {
        let key = |n: u8| CommitKey {
            node: NodeId::new(1),
            count: u64::from(n),
        };
        let before: HashSet<CommitKey> = [key(1), key(2)].into();
        assert!(nothing_settled_since(&before, &before));
        assert!(nothing_settled_since(&before, &[key(1)].into()));
        assert!(!nothing_settled_since(&before, &[key(1), key(3)].into()));
    }

    /// A blank replica has nothing to record and stays blank to join a graph.
    #[test]
    fn a_blank_peer_records_nothing() {
        let peer = Peer::new(Graph::blank(), Allowed::Any, "me");
        assert_eq!(peer.record_history_blocking(&[]).unwrap(), 0);
        assert_eq!(peer.graph().version(), Version::default());
    }

    fn unreachable_devices(peer: &Peer) -> Vec<String> {
        peer.tiering().unreachable.iter().cloned().collect()
    }

    /// Losing the last connection starts the tiers again, and the waits
    /// between attempts; losing one of several does not.
    #[test]
    fn losing_the_last_link_starts_the_tiers_again() {
        let peer = Peer::new(Graph::new(), Allowed::Any, "me");
        peer.unreachable("a");
        peer.unreachable("b");
        peer.connected("c");
        peer.connected("d");
        let resets = peer.inner.delay_resets.subscribe();

        peer.disconnected("c");
        assert_eq!(unreachable_devices(&peer), ["a", "b"]);
        assert!(!resets.has_changed().unwrap(), "one link is still up");

        peer.disconnected("d");
        assert!(unreachable_devices(&peer).is_empty());
        assert!(resets.has_changed().unwrap());
    }

    /// A device that is reached is no longer one that couldn't be, and a retry
    /// forgets which ones couldn't be.
    #[test]
    fn reaching_a_device_or_retrying_forgets_that_it_couldnt_be_reached() {
        let peer = Peer::new(Graph::new(), Allowed::Any, "me");
        peer.unreachable("a");
        peer.unreachable("b");
        peer.connected("a");
        assert_eq!(unreachable_devices(&peer), ["b"]);
        peer.retry_now();
        assert!(unreachable_devices(&peer).is_empty());
    }

    /// A device is held back until every higher tier has been tried and failed,
    /// and a higher device that is connected has not failed, however it was
    /// last dialled.
    #[test]
    fn a_device_waits_for_the_tiers_above_it() {
        let peer = Peer::new(Graph::new(), Allowed::Any, "me");
        peer.tiering().dialled = BTreeMap::from([
            (
                "node".to_owned(),
                tiers::Rank::Tier(AvailabilityTier::Always),
            ),
            (
                "laptop".to_owned(),
                tiers::Rank::Tier(AvailabilityTier::Mains),
            ),
            (
                "tablet".to_owned(),
                tiers::Rank::Tier(AvailabilityTier::Mains),
            ),
        ]);
        assert!(peer.may_dial("node"));
        assert!(!peer.may_dial("laptop"), "the node hasn't been tried");

        peer.unreachable("node");
        assert!(peer.may_dial("laptop"));
        assert!(peer.may_dial("tablet"), "tiers don't hold themselves back");

        // It dialled out and failed, but came in at the same time.
        peer.connected("node");
        peer.unreachable("node");
        assert!(!peer.may_dial("laptop"));
        assert!(!peer.may_dial("stranger"), "one that isn't being dialled");
    }

    /// A peer in `own`, dialling a device nearby that is ahead of the tiers,
    /// and one of each of two tiers.
    fn hearing(own: AvailabilityTier) -> Peer {
        let peer = Peer::new(Graph::new(), Allowed::Any, "me");
        let mut tiering = peer.tiering();
        tiering.own = Some(own);
        tiering.nearby = BTreeSet::from(["near".to_owned()]);
        tiering.dialled = BTreeMap::from([
            ("near".to_owned(), tiers::Rank::Nearby),
            (
                "node".to_owned(),
                tiers::Rank::Tier(AvailabilityTier::Always),
            ),
            (
                "laptop".to_owned(),
                tiers::Rank::Tier(AvailabilityTier::Mains),
            ),
        ]);
        drop(tiering);
        peer
    }

    #[test]
    fn a_device_ahead_nearby_holds_back_the_rest_until_it_cant_be_reached() {
        let peer = hearing(AvailabilityTier::Phone);
        assert!(peer.may_dial("near"));
        assert!(!peer.may_dial("node"));
        peer.unreachable("near");
        assert!(peer.may_dial("node"));
        assert!(!peer.may_dial("laptop"), "the tiers still hold");

        // It dialled out and failed, but came in at the same time.
        peer.connected("near");
        peer.unreachable("near");
        assert!(!peer.may_dial("node"));
    }

    #[test]
    fn a_device_nearby_that_refuses_holds_nothing_back() {
        let peer = hearing(AvailabilityTier::Phone);
        peer.inner
            .refused
            .lock()
            .insert("near".to_owned(), Refusal::Behind);
        assert!(peer.may_dial("node"));
        // A refusal by a device of a tier changes nothing about the tiers.
        peer.inner
            .refused
            .lock()
            .insert("node".to_owned(), Refusal::Behind);
        assert!(!peer.may_dial("laptop"));
    }

    #[test]
    fn coming_into_view_doesnt_pass_a_device_nearby() {
        let peer = hearing(AvailabilityTier::Phone);
        // The laptop is linked to us and says so, without a link being counted.
        let mut laptop = Presence::new("laptop".to_owned(), 1);
        laptop.connect("me");
        peer.presence().presence.connect("laptop");
        for record in laptop.outgoing("me") {
            peer.presence().presence.receive("laptop", record);
        }
        assert!(peer.in_view("laptop"));
        let passes = || {
            let mut tiering = peer.inner.tiering_changes.subscribe();
            let mut presence = peer.subscribe_presence();
            let mut sighted = false;
            let mut wait = Context::from_waker(Waker::noop());
            std::pin::pin!(peer.wait_for_turn("laptop", &mut tiering, &mut presence, &mut sighted))
                .poll(&mut wait)
                .is_ready()
        };
        assert!(!passes());
        peer.unreachable("near");
        assert!(passes(), "with no device nearby to wait for, it does");
    }

    #[test]
    fn a_device_waits_for_one_nearby_that_is_linked_or_untried() {
        let peer = hearing(AvailabilityTier::Phone);
        assert!(peer.held_for_nearby("node"), "untried");
        peer.unreachable("near");
        assert!(!peer.held_for_nearby("node"));
        peer.connected("near");
        peer.unreachable("near");
        assert!(peer.held_for_nearby("node"), "linked");
        assert!(!peer.held_for_nearby("near"), "never for itself");
    }

    #[test]
    fn only_a_device_that_one_nearby_could_be_ahead_of_listens_first() {
        assert!(hearing(AvailabilityTier::Phone).listening_until().is_none());
        for (own, listens) in [
            (AvailabilityTier::Phone, true),
            (AvailabilityTier::Mains, true),
            (AvailabilityTier::Always, false),
        ] {
            let peer = hearing(own);
            peer.set_nearby_grace(Duration::from_mins(1));
            peer.expect_nearby();
            assert_eq!(peer.listening_until().is_some(), listens, "{own:?}");
            assert!(peer.may_dial("near"), "never held");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_new_network_is_listened_to_again() {
        let peer = hearing(AvailabilityTier::Phone);
        peer.unreachable("near");
        peer.retry_now();
        assert!(peer.listening_until().is_none(), "nothing is listening");

        peer.unreachable("near");
        peer.expect_nearby();
        let first = peer.listening_until().unwrap();
        assert_eq!(first, tokio::time::Instant::now() + NEARBY_GRACE);
        tokio::time::sleep(NEARBY_GRACE / 2).await;
        peer.retry_now();
        assert_eq!(peer.listening_until(), Some(first), "not put off");

        // To the very instant it ends.
        tokio::time::advance(first - tokio::time::Instant::now()).await;
        assert!(peer.listening_until().is_none());
        peer.retry_now();
        assert_eq!(
            peer.listening_until(),
            Some(tokio::time::Instant::now() + NEARBY_GRACE)
        );
    }

    #[test]
    fn hearing_a_device_wakes_the_dialler_once() {
        let peer = Peer::new(Graph::new(), Allowed::Any, "me");
        let id = SecretKey::generate().public();
        let mut changes = peer.inner.nearby_changes.subscribe();
        let mut changed = || {
            let changed = changes.has_changed().unwrap();
            changes.mark_unchanged();
            changed
        };
        peer.unreachable(&id.to_string());
        peer.found_nearby(id);
        assert!(changed() && peer.is_nearby(&id.to_string()));
        assert!(peer.tiering().unreachable.is_empty(), "worth another try");
        peer.found_nearby(id);
        assert!(!changed(), "already known");
        peer.lost_nearby(id);
        assert!(changed() && !peer.is_nearby(&id.to_string()));
        peer.lost_nearby(id);
        assert!(!changed());
    }

    /// A device's tier is recorded once it is listed, which saving does, and
    /// only if it has been told one.
    #[test]
    fn the_tier_is_recorded_once_the_device_is_listed() -> Result<(), quiddity_core::Error> {
        let peer = Peer::new(Graph::new(), Allowed::Any, "me");
        assert!(!peer.record_tier()?, "it hasn't been told a tier");
        peer.set_tier(AvailabilityTier::Mains);
        assert!(!peer.record_tier()?, "it isn't listed yet");

        peer.graph()
            .record_stored("me", "2026-11-30T00:00:00Z".parse().unwrap())?;
        let saved = peer.subscribe();
        assert!(peer.record_tier()?);
        assert!(saved.has_changed().unwrap(), "so that it is saved");
        assert_eq!(
            peer.graph().devices()[0].tier,
            Some(AvailabilityTier::Mains)
        );
        assert!(!peer.record_tier()?, "once is enough");
        Ok(())
    }

    /// A device that becomes an MCP server takes back what it said it held of
    /// history, and one that goes on keeping everything doesn't.
    #[test]
    fn a_tier_that_doesnt_keep_history_takes_back_what_was_held() -> Result<(), quiddity_core::Error>
    {
        let peer = Peer::new(Graph::new(), Allowed::Any, "me");
        peer.graph().record_stored("me", Timestamp::now())?;
        let held = peer.graph().version();
        peer.graph().record_held("me", Some(&held))?;
        peer.set_tier(AvailabilityTier::Always);
        assert_eq!(peer.graph().devices()[0].held.as_ref(), Some(&held));

        peer.tiering().own = Some(AvailabilityTier::McpServer);
        assert!(peer.record_tier()?, "both the tier and what is held change");
        assert_eq!(peer.graph().devices()[0].held, None);
        assert!(!peer.record_tier()?);
        peer.graph().record_held("me", Some(&held))?;
        assert!(peer.record_tier()?, "what is held alone changes");
        assert_eq!(peer.graph().devices()[0].held, None);
        Ok(())
    }

    #[test]
    fn known_addresses_are_read_from_id_equals_address() {
        let one = SecretKey::generate().public();
        let two = SecretKey::generate().public();
        let known = known_addresses(&format!(" {one}=127.0.0.1:7701 , {two}=[::1]:9 ,")).unwrap();
        assert_eq!(known.len(), 2);
        assert_eq!(known[&one], "127.0.0.1:7701".parse().unwrap());
        assert_eq!(known[&two], "[::1]:9".parse().unwrap());
        assert!(known_addresses("").unwrap().is_empty());

        // Each way it can be wrong says which part.
        assert!(
            known_addresses("127.0.0.1:7701")
                .unwrap_err()
                .contains("ID=ADDRESS")
        );
        assert!(
            known_addresses("nobody=127.0.0.1:1")
                .unwrap_err()
                .contains("device ID")
        );
        assert!(
            known_addresses(&format!("{one}=here"))
                .unwrap_err()
                .contains("address")
        );
    }

    /// iroh logs an error it is handed, so only one worth reading is.
    #[test]
    fn iroh_hears_only_of_a_connection_that_failed() {
        assert!(accept_ended(Ok(())).is_ok());
        assert!(accept_ended(Err(Error::Connection(ConnectionError::TimedOut))).is_ok());
        assert!(accept_ended(Err(Error::OtherGraph)).is_err());
    }

    /// Only a close that says all is well stands in for the end of the stream.
    #[tokio::test]
    async fn only_a_clean_close_confirms_a_farewell() {
        let local = "127.0.0.1:0".parse().unwrap();
        for (code, clean) in [(0u32, true), (1, false)] {
            let [here, there] = [1, 2].map(|n| bind(SecretKey::from_bytes(&[n; 32]), Some(local)));
            let (here, there) = (here.await.unwrap(), there.await.unwrap());
            let other = there.clone();
            let closes = tokio::spawn(async move {
                let connection = other.accept().await.unwrap().await.unwrap();
                let (_send, mut recv) = connection.accept_bi().await.unwrap();
                recv.read_to_end(16).await.unwrap();
                connection.close(code.into(), b"");
                connection.closed().await;
            });
            let connection = here.connect(there.addr(), ALPN).await.unwrap();
            let (mut send, recv) = connection.open_bi().await.unwrap();
            send.write_all(b"bye").await.unwrap();
            let said = farewell(send, recv, Duration::from_secs(10)).await;
            assert_eq!(said.is_ok(), clean, "closed with {code}: {said:?}");
            closes.await.unwrap();
        }
    }

    #[test]
    fn a_lost_connection_is_the_peer_going_away_and_nothing_else_is() {
        let gone = ConnectionError::TimedOut;
        assert!(peer_went_away(&Error::Connection(gone.clone())));
        assert!(peer_went_away(&Error::Read(ReadError::ConnectionLost(
            gone.clone()
        ))));
        assert!(peer_went_away(&Error::Write(WriteError::ConnectionLost(
            gone
        ))));

        // What was said on a connection that held is for someone to look at.
        assert!(!peer_went_away(&Error::TimedOut));
        assert!(!peer_went_away(&Error::Incompatible(None)));
        assert!(!peer_went_away(&Error::OtherGraph));
        assert!(!peer_went_away(&Error::PeerBehind));
        assert!(!peer_went_away(&Error::Read(ReadError::ClosedStream)));
    }

    /// How a connection ended is put in the log by what it was: a peer going
    /// away is routine, what was said on a connection that held is not.
    #[test]
    fn how_a_connection_ended_is_logged_by_what_it_was() {
        let peer = Peer::new(Graph::new(), Allowed::Any, "me");
        peer.record_end("a", "dialled connection", &Ok(()));
        peer.record_end(
            "b",
            "dialled connection",
            &Err(Error::Connection(ConnectionError::TimedOut)),
        );
        peer.record_end("c", "accepted connection", &Err(Error::OtherGraph));
        let log: Vec<_> = peer
            .events()
            .into_iter()
            .map(|e| (e.level, e.device.unwrap(), e.message))
            .collect();
        assert_eq!(
            log,
            [
                (
                    Level::Info,
                    "a".to_owned(),
                    "dialled connection ended".to_owned()
                ),
                (
                    Level::Info,
                    "b".to_owned(),
                    "dialled connection ended: the connection was lost (timed out)".to_owned()
                ),
                (
                    Level::Problem,
                    "c".to_owned(),
                    "accepted connection ended: the peer holds another graph, and this device won't merge two"
                        .to_owned()
                ),
            ]
        );
    }

    /// Each way a sync can be refused is recognised for what it is, and
    /// nothing else is: a lost connection is not a refusal. The reason is
    /// kept per device until that device connects, and with nobody connected
    /// it is what the state says, whatever else would have been said.
    #[test]
    fn a_refusal_is_kept_until_the_device_connects() {
        let twin = Error::Sync(quiddity_sync::Error::Graph(quiddity_core::Error::Twin(
            NodeId::new(7),
        )));
        for (error, refusal, word) in [
            (Error::Behind, Refusal::Behind, "behind"),
            (Error::PeerBehind, Refusal::PeerBehind, "peer-behind"),
            (Error::OtherGraph, Refusal::OtherGraph, "other-graph"),
            (twin, Refusal::Twin, "twin"),
            (Error::Twin, Refusal::Twin, "twin"),
            (Error::Removed, Refusal::Removed, "removed"),
            (Error::NotListed, Refusal::NotListed, "not-listed"),
        ] {
            assert_eq!(Refusal::of(&error), Some(refusal), "{error}");
            assert_eq!(refusal.as_str(), word);
        }
        assert_eq!(Refusal::of(&Error::TimedOut), None);
        assert_eq!(Refusal::of(&Error::PeerRemoved), None, "as was asked");

        let peer = Peer::new(Graph::new(), Allowed::Any, "me");
        assert_eq!(peer.sync_state(), SyncState::Alone);
        peer.record_end("a", "dialled connection", &Err(Error::TimedOut));
        assert_eq!(peer.sync_details().refused, []);

        peer.record_end("a", "dialled connection", &Err(Error::Behind));
        let details = peer.sync_details();
        assert_eq!(details.state, SyncState::Refused);
        assert_eq!(
            details.refused,
            [RefusedDevice {
                device: "a".to_owned(),
                reason: Refusal::Behind
            }]
        );
        assert!(!details.state.is_settled());
        assert_eq!(details.state.as_str(), "refused");

        peer.connected("a");
        assert_eq!(peer.sync_details().refused, []);
    }

    /// The peer is told why only where there is a code for it: anything else
    /// is an ordinary end, and in particular doesn't call the peer a copy.
    #[test]
    fn a_connection_closes_with_why_the_sync_ended() {
        for (result, code) in [
            (Ok(()), 0),
            (Err(Error::TimedOut), 0),
            (Err(Error::Behind), 0),
            (Err(Error::PeerBehind), BEHIND),
            (Err(Error::OtherGraph), OTHER_GRAPH),
            (Err(Error::OtherDevice("a".to_owned())), OTHER_DEVICE),
            (Err(Error::Twin), TWIN),
            (Err(Error::PeerRemoved), REMOVED),
            (Err(Error::Removed), 0),
        ] {
            assert_eq!(close_code(&result).0, code, "{result:?}");
        }
    }

    #[test]
    fn a_peer_knows_its_own_device() {
        assert_eq!(Peer::new(Graph::new(), Allowed::Any, "me").device(), "me");
    }

    /// A version `graph` has, and the other doesn't.
    fn version_of(text: &str) -> Version {
        let graph = Graph::new();
        graph.create_block(None, None, text).unwrap();
        graph.version()
    }

    #[test]
    fn the_state_follows_who_is_listed_connected_and_missing() {
        let ours = version_of("ours");
        let theirs = version_of("theirs");
        use {Attempts::*, Attention::*, Roster::*, Typing::*};
        let state = |roster, links: &[Version], typing, attention| {
            classify(roster, NoneFailed, links, &ours, typing, attention)
        };
        let after = |attempts, roster, typing, attention| {
            classify(roster, attempts, &[], &ours, typing, attention)
        };

        // Nobody connected: whether anyone is listed, and whether trying has
        // failed, is all there is to say. Sync is assumed to work, so waiting
        // is not offline until an attempt has failed.
        assert_eq!(state(OnlyUs, &[], Sent, Unwatched), SyncState::Alone);
        assert_eq!(state(Others, &[], Sent, Unwatched), SyncState::Connecting);
        assert_eq!(state(Others, &[], Held, Watched), SyncState::Connecting);
        assert_eq!(after(Failed, Others, Sent, Unwatched), SyncState::Offline);
        assert_eq!(after(Failed, Others, Held, Watched), SyncState::Offline);
        assert_eq!(
            after(Failed, OnlyUs, Sent, Unwatched),
            SyncState::Alone,
            "a failure with nobody listed is nobody to blame"
        );

        // Connected, with nothing outstanding. Who is listed no longer matters.
        assert_eq!(
            state(OnlyUs, std::slice::from_ref(&ours), Sent, Unwatched),
            SyncState::Synced
        );
        // A peer with less than we have isn't out of date: the rest is on its
        // way, or is only our record of having saved.
        assert_eq!(
            state(Others, &[Version::default()], Sent, Unwatched),
            SyncState::Synced
        );

        // A peer with something we lack: we are behind, whichever else.
        assert_eq!(
            state(Others, std::slice::from_ref(&theirs), Sent, Unwatched),
            SyncState::Behind
        );
        assert_eq!(
            state(Others, &[ours.clone(), theirs.clone()], Sent, Unwatched),
            SyncState::Behind,
            "one is enough"
        );
        // Typing held back is behind as well.
        assert_eq!(
            state(Others, std::slice::from_ref(&ours), Held, Unwatched),
            SyncState::Behind
        );

        // Someone else is here, if nothing is outstanding.
        assert_eq!(
            state(Others, std::slice::from_ref(&ours), Sent, Watched),
            SyncState::Present
        );
        assert_eq!(state(Others, &[theirs], Sent, Watched), SyncState::Behind);
        assert_eq!(
            state(Others, std::slice::from_ref(&ours), Held, Watched),
            SyncState::Behind
        );
    }

    #[test]
    fn a_device_with_two_connections_is_listed_once_and_ahead_if_either_is() {
        let ours = version_of("ours");
        let theirs = version_of("theirs");
        let link = |device: &str, version: &Version| (device.to_owned(), version.clone());
        let ahead = |links: &[(String, Version)]| -> Vec<(String, bool)> {
            connected_devices(links, &ours)
                .into_iter()
                .map(|c| (c.device, c.ahead))
                .collect()
        };

        assert_eq!(ahead(&[]), []);
        // In order of ID, whichever order the connections are in.
        assert_eq!(
            ahead(&[link("b", &ours), link("a", &theirs)]),
            [("a".to_owned(), true), ("b".to_owned(), false)]
        );
        // One of two connections to a device having more is enough, either way round.
        assert_eq!(
            ahead(&[link("a", &ours), link("a", &theirs)]),
            [("a".to_owned(), true)]
        );
        assert_eq!(
            ahead(&[link("a", &theirs), link("a", &ours)]),
            [("a".to_owned(), true)]
        );
        // And neither is not.
        assert_eq!(
            ahead(&[link("a", &ours), link("a", &Version::default())]),
            [("a".to_owned(), false)]
        );
    }

    /// Sets a flag when dropped, as a task's state is when it is aborted.
    struct Flag(Arc<AtomicBool>);

    impl Drop for Flag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    /// Dropping the server stops the dialler that goes with it.
    #[tokio::test]
    async fn dropping_the_server_stops_its_dialler() {
        let local = Some(SocketAddr::from(([127, 0, 0, 1], 0)));
        let router = Router::builder(bind(SecretKey::generate(), local).await.unwrap()).spawn();
        let stopped = Arc::new(AtomicBool::new(false));
        let flag = Flag(Arc::clone(&stopped));
        let dialler = tokio::spawn(async move {
            let _flag = flag;
            std::future::pending::<()>().await;
        });
        tokio::task::yield_now().await;
        assert!(!stopped.load(Ordering::SeqCst), "running until dropped");

        drop(Server {
            router,
            dialler: Some(dialler),
            fetcher: None,
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            while !stopped.load(Ordering::SeqCst) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the dialler is aborted");
    }

    /// Binding without `--local` starts the endpoint with its lookups (n0's and
    /// mDNS) and the ALPNs it serves. It reaches no one, so this checks only
    /// that the lookups can be set up here.
    #[tokio::test]
    async fn a_networked_endpoint_binds_with_its_lookups() {
        let key = SecretKey::generate();
        let endpoint = bind(key.clone(), None).await.unwrap();
        assert_eq!(endpoint.id(), key.public());
        endpoint.close().await;
    }

    /// Typing and records of history, which are what mostly arrives, don't
    /// cost a read of the whole graph to find the files it names.
    #[test]
    fn the_files_named_are_kept_up_to_date_without_reading_it_all() {
        let graph = Graph::new();
        let page = graph.create_block(None, None, "a page").unwrap();
        let block = graph.create_block(Some(page), None, "words").unwrap();
        graph.commit();
        let peer = Peer::new(graph, Allowed::Only(HashSet::new()), "me");
        let reads = || peer.inner.files.lock().reads;
        assert!(peer.named_files().is_empty());
        assert_eq!(reads(), 1);

        let hash = blobs::Hash::new(b"a file");
        let asset = Asset::new(&hash.to_hex(), "image/png", 6, Some("a.png")).unwrap();
        let line = asset.line();
        peer.graph().set_text(block, &line).unwrap();
        peer.graph().commit();
        assert_eq!(peer.named_files(), BTreeSet::from([hash]));

        peer.graph()
            .record_horizon(
                "me",
                "other",
                &peer.graph().heads_of(&peer.graph().version()),
            )
            .unwrap();
        peer.graph().commit();
        assert_eq!(peer.named_files(), BTreeSet::from([hash]));

        peer.graph().set_text(block, "words again").unwrap();
        peer.graph().commit();
        assert!(peer.named_files().is_empty());
        assert_eq!(reads(), 1, "none of that needed reading it all");

        peer.graph().create_block(Some(page), None, &line).unwrap();
        peer.graph().commit();
        assert_eq!(peer.named_files(), BTreeSet::from([hash]));
        assert_eq!(reads(), 2, "a new block");
    }

    /// What someone typed into a block this device had deleted meanwhile, its
    /// own UI being behind, goes to the trash.
    #[test]
    fn writing_in_what_our_own_replica_deleted_is_rescued() {
        let graph = Graph::new();
        let page = graph.create_block(None, None, "a page").unwrap();
        let line = graph.create_block(Some(page), None, "a line").unwrap();
        graph.commit();
        let peer = Peer::new(graph, Allowed::Only(HashSet::new()), "me");
        peer.tidy_blocking().unwrap();
        let ui = Graph::from_snapshot(&peer.graph().snapshot().unwrap()).unwrap();
        peer.graph().claim_node(ui.node_id(), "me").unwrap();

        peer.graph().delete_block(line).unwrap();
        peer.graph().commit();
        peer.tidy_blocking().unwrap();
        ui.set_text(line, "a line, finished").unwrap();
        ui.commit();
        peer.graph()
            .import(&ui.updates_since(&peer.graph().version()).unwrap())
            .unwrap();
        assert!(peer.tidy_blocking().unwrap(), "something was rescued");
    }

    /// A properties block left unmerged, a fence being in the way, is merged
    /// once the fence goes, and so is what is then typed in the one left.
    #[test]
    fn what_is_left_to_merge_is_merged_when_written_in() {
        let graph = Graph::new();
        let entity = graph.create_block(None, None, "a page").unwrap();
        graph.commit();
        let other = Graph::from_snapshot(&graph.snapshot().unwrap()).unwrap();
        let first = graph
            .create_block(Some(entity), None, "born:: 1970\n```")
            .unwrap();
        graph.commit();
        let second = other
            .create_block(Some(entity), None, "tag:: person")
            .unwrap();
        other.commit();
        graph
            .import(&other.updates_since(&graph.version()).unwrap())
            .unwrap();
        // Which of the two came first is by their nodes' IDs.
        let children = graph.children(entity);
        let (first, second) = if children == [first, second] {
            (first, second)
        } else {
            graph.set_text(second, "tag:: person\n```").unwrap();
            graph.set_text(first, "born:: 1970").unwrap();
            graph.commit();
            (second, first)
        };
        let peer = Peer::new(graph, Allowed::Only(HashSet::new()), "me");
        peer.graph().claim_node(other.node_id(), "me").unwrap();
        let moving = peer.graph().text(second).unwrap();
        peer.tidy_blocking().unwrap();
        assert_eq!(peer.graph().text(second).unwrap(), moving, "fenced");

        let kept = peer.graph().text(first).unwrap().replace("\n```", "");
        peer.graph().set_text(first, &kept).unwrap();
        peer.graph().commit();
        peer.tidy_blocking().unwrap();
        assert_eq!(peer.graph().text(second).unwrap(), "", "mended");

        peer.graph().set_text(second, "more:: yes").unwrap();
        peer.graph().commit();
        peer.tidy_blocking().unwrap();
        assert!(peer.graph().text(first).unwrap().contains("more:: yes"));
    }

    /// A tidy that waited for `merging` on a pool thread could be one that the
    /// thread holding it had picked up while indexing, which would never end.
    #[tokio::test]
    #[expect(
        clippy::await_holding_lock,
        reason = "held to stall a tidy, and nothing awaited here takes it"
    )]
    async fn only_one_tidy_at_a_time_takes_a_pool_thread() {
        // One tidy is left holding a thread, so seeing that the others left
        // one free takes two. The pool can only be sized before its first use.
        drop(
            rayon::ThreadPoolBuilder::new()
                .num_threads(2)
                .build_global(),
        );
        if rayon::current_num_threads() < 2 {
            return;
        }
        let peer = Peer::new(Graph::new(), Allowed::Only(HashSet::new()), "me");
        let held = peer.inner.merging.lock();
        let tidies: Vec<_> = (0..rayon::current_num_threads())
            .map(|_| {
                let peer = peer.clone();
                tokio::spawn(async move { peer.tidy().await })
            })
            .collect();
        tokio::task::yield_now().await;

        // Queued behind the tidies, so it runs only if they left a thread.
        let ran = tokio::time::timeout(Duration::from_secs(10), offload(|| ())).await;
        drop(held);
        for tidy in tidies {
            tidy.await.unwrap().unwrap();
        }
        ran.expect("tidies waiting for one another filled the pool");
    }

    /// How many times `peer` has read the whole graph to tidy it.
    fn reads(peer: &Peer) -> u64 {
        peer.inner.merging.lock().reads
    }

    /// Reading the whole graph costs a second or two when it is large, so what
    /// only this device wrote, and records about the graph, don't cause it.
    #[test]
    fn the_graph_is_read_whole_only_for_what_could_need_merging() {
        let graph = Graph::new();
        let block = graph.create_block(None, None, "a page").unwrap();
        graph.commit();
        let peer = Peer::new(graph, Allowed::Only(HashSet::new()), "me");
        peer.tidy_blocking().unwrap();
        assert_eq!(reads(&peer), 1, "nothing has been looked at yet");

        peer.graph().set_text(block, "our page").unwrap();
        peer.graph().commit();
        peer.tidy_blocking().unwrap();
        peer.tidy_blocking().unwrap();
        assert_eq!(reads(&peer), 1, "our own typing and its records");

        let other = Graph::from_snapshot(&peer.graph().snapshot().unwrap()).unwrap();
        let heads = other.heads_of(&other.version());
        other.record_horizon("other", "me", &heads).unwrap();
        other.commit();
        peer.graph()
            .import(&other.updates_since(&peer.graph().version()).unwrap())
            .unwrap();
        peer.tidy_blocking().unwrap();
        assert_eq!(reads(&peer), 1, "another device's records");

        other.create_block(None, None, "their page").unwrap();
        other.commit();
        peer.graph()
            .import(&other.updates_since(&peer.graph().version()).unwrap())
            .unwrap();
        peer.tidy_blocking().unwrap();
        assert_eq!(reads(&peer), 2, "another device's page");
        peer.tidy_blocking().unwrap();
        assert_eq!(reads(&peer), 2, "once");
    }
}
