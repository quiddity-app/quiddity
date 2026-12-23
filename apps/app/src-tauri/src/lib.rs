//! The Tauri shell: opens the graph, hands it to the UI, keeps the UI's
//! edits safe, and shares the graph with the user's other devices.
//!
//! The UI holds its own replica of the graph (the core compiled to WASM), so
//! typing never waits on IPC. These commands carry the graph in as a snapshot
//! and the edits back as updates, both as raw bytes. The shell's replica is
//! the one on the network.

// Loro 1.21 nests its handler types deeply enough that the compiler's
// auto-trait check (`Send`) for the Android build overflows the default limit.
#![recursion_limit = "256"]

#[cfg(any(target_os = "android", test))]
mod android;
mod appearance;
pub mod background;
// The handshake is only begun on desktop, where a window can be closed.
#[cfg_attr(
    not(desktop),
    allow(
        dead_code,
        reason = "only the desktop holds a close; `flushed` is harmless elsewhere"
    )
)]
mod leaving;
mod library;
mod mcp_server;
mod menu;
mod multicast;
mod process;
mod running;
mod session;
mod updates;

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use quiddity_core::AvailabilityTier;
use quiddity_node::events::Level;
use quiddity_node::keyring::Keyring;
use serde::Serialize;

use leaving::Leaving;
use library::{Graphs, Library};
use running::Running;
use session::{Error, Recovery, Session, Start};
#[cfg(desktop)]
use tauri::Emitter as _;
use tauri::ipc::{Channel, InvokeBody, InvokeResponseBody, Request, Response};
use tauri::{Manager, State};
use tokio::sync::oneshot;
use tracing::{error, warn};

type Shared<'a> = State<'a, Mutex<Session>>;

/// Why the graph couldn't be opened, and where it is, while it can't be: the
/// UI shows this instead of the graph, and offers a way on (`recover`).
#[derive(Debug, Clone, Serialize)]
struct Problem {
    dir: PathBuf,
    message: String,
}

/// Empty unless the graph couldn't be opened at startup. Always managed, so
/// the UI can ask.
#[derive(Default)]
struct Startup(Mutex<Option<Problem>>);

/// Where this device's graph will go, while it has none and has not been told
/// how to begin. Always managed, so the UI can ask. A device that has a graph
/// never has this set.
#[derive(Default)]
struct FirstRun(Mutex<Option<PathBuf>>);

/// Whether this device has no graph yet and is waiting to be told to start
/// one or join another's. The UI asks before anything else, as it does for
/// `startup_problem`.
#[tauri::command]
async fn first_run(first: State<'_, FirstRun>) -> Result<bool, Error> {
    Ok(first.0.lock().expect("first run lock poisoned").is_some())
}

/// Begins the graph on a device that has none, as the user chose. It does
/// nothing where there is a graph already: only a device that was waiting may
/// start one.
#[tauri::command]
async fn start_graph(
    app: tauri::AppHandle,
    first: State<'_, FirstRun>,
    running: State<'_, Running>,
    mcp: State<'_, mcp_server::Config>,
    how: Start,
) -> Result<(), Error> {
    let dir = first
        .0
        .lock()
        .expect("first run lock poisoned")
        .clone()
        .ok_or(Error::NotFirstRun)?;
    let keys = match keyring(&app) {
        Ok(keys) => keys,
        Err(e) => return Err(Error::Keys(e.to_string())),
    };
    // Held until the session is managed, so that the app leaving can't drain
    // the MCP server between `begin` deciding to start it and it being there.
    let _transition = mcp.transition().await;
    let session = begin(
        Session::create(&dir, keys, how == Start::Join)?,
        &running,
        &mcp,
    )
    .await;
    app.manage(Mutex::new(session));
    *first.0.lock().expect("first run lock poisoned") = None;
    Ok(())
}

/// Whether this device is waiting for a graph from another device.
#[tauri::command]
async fn is_joining(state: Shared<'_>) -> Result<bool, Error> {
    Ok(state.lock().expect("session lock poisoned").joining())
}

/// What stopped the graph opening, if anything did. The UI asks first, and
/// shows it in place of the graph.
#[tauri::command]
async fn startup_problem(startup: State<'_, Startup>) -> Result<Option<Problem>, Error> {
    Ok(startup.0.lock().expect("startup lock poisoned").clone())
}

/// Goes on after `startup_problem`, as the user chose. It does nothing to a
/// graph that opened: starting again sets the files aside, and only a graph
/// that has already failed to open may be treated so.
#[tauri::command]
async fn recover(
    app: tauri::AppHandle,
    startup: State<'_, Startup>,
    running: State<'_, Running>,
    mcp: State<'_, mcp_server::Config>,
    how: Recovery,
) -> Result<(), Error> {
    let dir = {
        let problem = startup.0.lock().expect("startup lock poisoned");
        problem.as_ref().ok_or(Error::NothingToRecover)?.dir.clone()
    };
    let keys = match keyring(&app) {
        Ok(keys) => keys,
        Err(e) => return Err(Error::Keys(e.to_string())),
    };
    let _transition = mcp.transition().await;
    match Session::recover(&dir, keys, how) {
        Ok(session) => {
            let session = begin(session, &running, &mcp).await;
            app.manage(Mutex::new(session));
            *startup.0.lock().expect("startup lock poisoned") = None;
            Ok(())
        }
        Err(e) => {
            error!(error = %e, "still can't open the graph");
            *startup.0.lock().expect("startup lock poisoned") = Some(Problem {
                dir,
                message: e.to_string(),
            });
            Err(e)
        }
    }
}

/// The whole graph, for the UI to start from.
///
/// Commands are `async` so they run off the main thread. The lock is never
/// held across an await point, so a poisoned lock is the only way to fail
/// here, and that is a bug worth crashing for.
#[tauri::command]
async fn load_graph(state: Shared<'_>) -> Result<Response, Error> {
    let session = state.lock().expect("session lock poisoned");
    Ok(Response::new(session.snapshot()?))
}

/// Updates from the UI's edits, as the request body. The `x-typed` header
/// names the blocks they were typed in, comma separated, when that is all they
/// are: those are held back from devices that can't see them.
#[tauri::command]
async fn push_updates(state: Shared<'_>, request: Request<'_>) -> Result<(), Error> {
    let updates = body_bytes(request.body())?;
    let typed: Vec<String> = request
        .headers()
        .get("x-typed")
        .and_then(|value| value.to_str().ok())
        .map(|value| value.split(',').map(str::to_owned).collect())
        .unwrap_or_default();
    state
        .lock()
        .expect("session lock poisoned")
        .apply(&updates, &typed)
}

/// The bytes the UI sent as a request body. They arrive raw where the webview
/// can send a binary body, but Android's can't, and Tauri then falls back to a
/// message in which the body is the JSON of a `Uint8Array`: an object keyed by
/// index (an array, from a plain `number[]`). Both are the same bytes.
fn body_bytes(body: &InvokeBody) -> Result<Cow<'_, [u8]>, Error> {
    match body {
        InvokeBody::Raw(bytes) => Ok(Cow::Borrowed(bytes)),
        InvokeBody::Json(value) => json_bytes(value).map(Cow::Owned).ok_or(Error::NotBytes),
    }
}

/// The bytes a `Uint8Array` becomes under `JSON.stringify`, or a `number[]`.
fn json_bytes(value: &serde_json::Value) -> Option<Vec<u8>> {
    use serde_json::Value;
    let byte = |v: &Value| v.as_u64().and_then(|n| u8::try_from(n).ok());
    match value {
        Value::Array(items) => items.iter().map(byte).collect(),
        Value::Object(entries) => {
            let mut indexed: Vec<(usize, u8)> = entries
                .iter()
                .map(|(k, v)| Some((k.parse().ok()?, byte(v)?)))
                .collect::<Option<_>>()?;
            indexed.sort_unstable();
            // Every index from 0, once: anything else is not an array's bytes.
            indexed
                .iter()
                .enumerate()
                .all(|(i, (k, _))| i == *k)
                .then(|| indexed.into_iter().map(|(_, b)| b).collect())
        }
        _ => None,
    }
}

/// The blocks the user has open, which other devices see.
#[tauri::command]
async fn set_focus(state: Shared<'_>, blocks: Vec<String>) -> Result<(), Error> {
    state
        .lock()
        .expect("session lock poisoned")
        .set_focus(&blocks);
    Ok(())
}

/// Sends the UI what other devices change, as raw bytes on `channel`, for
/// as long as the UI listens. The UI imports them into its replica.
#[tauri::command]
async fn subscribe_updates(
    state: Shared<'_>,
    running: State<'_, Running>,
    channel: Channel<InvokeResponseBody>,
) -> Result<(), Error> {
    let session = state.lock().expect("session lock poisoned").clone();
    let task = tauri::async_runtime::spawn(async move {
        let mut changes = session.peer().subscribe();
        loop {
            match session.ui_updates() {
                Ok(Some(updates)) => {
                    // The UI has gone, such as when it reloaded: stop.
                    if channel.send(InvokeResponseBody::Raw(updates)).is_err() {
                        return;
                    }
                }
                Ok(None) => {}
                Err(e) => warn!(error = %e, "couldn't update the UI"),
            }
            if changes.changed().await.is_err() {
                return;
            }
        }
    });
    running::replace(&mut running.tasks().updates, task);
    Ok(())
}

/// Tells the network the device may have moved: the page is shown again, after
/// the screen was off or the app in the background, or the browser says it is
/// online (`process::Live::network_changed` says why that matters). On Android
/// the native connectivity callback (`plugins/connectivity`) says the same
/// without the page, which a backgrounded app's may not run.
#[tauri::command]
async fn network_changed() -> Result<(), Error> {
    process::network_changed().await;
    Ok(())
}

/// Tells the UI how this device stands with the others, now and each time it
/// changes, as `Session::sync_details` says.
#[tauri::command]
async fn subscribe_status(
    state: Shared<'_>,
    running: State<'_, Running>,
    channel: Channel<session::SyncDetails>,
) -> Result<(), Error> {
    let session = state.lock().expect("session lock poisoned").clone();
    let task = tauri::async_runtime::spawn(async move {
        let mut changes = session.peer().subscribe_status();
        let mut told = None;
        loop {
            let now = session.sync_details();
            // The UI has gone, such as when it reloaded: stop.
            if told.as_ref() != Some(&now) && channel.send(now.clone()).is_err() {
                return;
            }
            told = Some(now);
            if changes.changed().await.is_err() {
                return;
            }
        }
    });
    running::replace(&mut running.tasks().status, task);
    Ok(())
}

/// This device's ID, for letting it in from another device.
#[tauri::command]
async fn device_id(state: Shared<'_>) -> Result<String, Error> {
    state.lock().expect("session lock poisoned").device_id()
}

/// Lets another device connect: the ID that device shows.
#[tauri::command]
async fn allow_device(state: Shared<'_>, device: String) -> Result<(), Error> {
    state.lock().expect("session lock poisoned").allow(&device)
}

/// Whether the UI has an entity open, which is what Delete Entity in the File
/// menu needs. There is no such menu on other systems, and it then does nothing.
#[tauri::command]
async fn set_entity_open(app: tauri::AppHandle, open: bool) -> Result<(), Error> {
    menu::set_entity_open(&app, open);
    Ok(())
}

/// The page's answer to `flush`: it has sent everything it had, so the app can
/// finish closing (`leaving.rs`).
#[tauri::command]
async fn flushed(leaving: State<'_, Leaving>) -> Result<(), Error> {
    leaving.answered();
    Ok(())
}

/// Keeps the bytes of a file, the request body, and returns their hash. The
/// UI then says in the graph what the file is, as it does any edit.
#[tauri::command]
async fn put_blob(state: Shared<'_>, request: Request<'_>) -> Result<String, Error> {
    let bytes = body_bytes(request.body())?.into_owned();
    let session = state.lock().expect("session lock poisoned").clone();
    session.put_blob(bytes).await
}

/// The bytes of a file the graph names, by hash, as raw bytes. The UI shows
/// them from an object URL.
#[tauri::command]
async fn get_blob(state: Shared<'_>, hash: String) -> Result<Response, Error> {
    let session = state.lock().expect("session lock poisoned").clone();
    Ok(Response::new(session.blob(&hash).await?))
}

/// What a commit changed, block by block, read from the blobs kept for it
/// and the commit before it, for the audit log. It works once compaction has
/// dropped the changes themselves.
#[tauri::command]
async fn commit_changes(
    state: Shared<'_>,
    key: String,
) -> Result<quiddity_node::CommitChangesReport, Error> {
    // The peer alone is cloned out: the session itself would keep the
    // graph's lock until the read finished.
    let peer = state.lock().expect("session lock poisoned").peer().clone();
    Ok(peer.commit_changes(&key).await?)
}

/// Which graphs there are and which is open, for the UI's picker, with how
/// each one that is running stands with the other devices: the others keep
/// syncing while one is shown, and the picker says which are behind.
#[tauri::command]
async fn list_graphs(state: Shared<'_>, library: State<'_, Library>) -> Result<Graphs, Error> {
    let (dir, current) = state.lock().expect("session lock poisoned").standing();
    library.list_running(&dir, current, process::standing())
}

/// The graph to show in place of the open one.
enum Next {
    /// One just opened, which has still to be put on the network.
    Open(Session),
    /// One that was shown before and has been running since.
    Resume(process::Live),
}

/// Shows `next` in place of the open graph, which goes on syncing in the
/// background, so that every graph opened since the app started stays in step
/// with the other devices. The UI starts over from the new graph, as it does
/// after recovering. If the new graph can't be opened, nothing has changed.
async fn replace_session(
    state: &Shared<'_>,
    running: &Running,
    library: &Library,
    mcp: &mcp_server::Config,
    name: &str,
    next: Next,
) -> Result<(), Error> {
    // Held to the end, so that a settings change can't start the server on the
    // graph being left while this opens the next.
    let _transition = mcp.transition().await;
    // Before the save, so an assistant can't write to the graph being left
    // after it has been saved.
    running.stop_mcp().await;
    let old = state.lock().expect("session lock poisoned").clone();
    // A moment's typing may not be saved yet.
    if let Err(e) = old.save() {
        warn!(error = %e, "couldn't save the graph being left");
    }
    process::shelve(process::Live {
        session: old,
        running: running.shelve(),
    });
    let session = match next {
        Next::Open(session) => begin(session, running, mcp).await,
        Next::Resume(live) => {
            running.adopt(&live.running);
            shown(live.session, running, mcp).await
        }
    };
    *state.lock().expect("session lock poisoned") = session;
    library.choose(name)
}

/// What Settings shows of the MCP server: what is chosen, and where it stands.
#[derive(Debug, Serialize)]
struct McpView {
    /// Whether this build can serve at all: the desktop app can.
    supported: bool,
    #[serde(flatten)]
    settings: mcp_server::Settings,
    status: mcp_server::Status,
}

fn mcp_view(config: &mcp_server::Config, running: &Running) -> Result<McpView, mcp_server::Error> {
    Ok(McpView {
        supported: mcp_server::SUPPORTED,
        settings: config.get()?,
        status: running.tasks().mcp_status.clone(),
    })
}

/// Stops the MCP server and starts it again as `config` now says, over the open
/// graph. There is nothing to start while no graph is open (the first run, or a
/// graph that won't open), and it starts with the graph when there is one.
async fn restart_mcp(app: &tauri::AppHandle, running: &Running, config: &mcp_server::Config) {
    running.stop_mcp().await;
    if config.retired() {
        return;
    }
    let session = app
        .try_state::<Mutex<Session>>()
        .map(|state| state.lock().expect("session lock poisoned").clone());
    if let (Some(session), Ok(settings)) = (session, config.get()) {
        mcp_server::start(running, &session, &settings).await;
    }
}

/// The MCP server's settings and status, for the Settings page.
#[tauri::command]
async fn mcp_settings(
    app: tauri::AppHandle,
    config: State<'_, mcp_server::Config>,
    running: State<'_, Running>,
) -> Result<McpView, mcp_server::Error> {
    // Settings that couldn't be read or kept when the graph opened left the
    // server unstarted (a damaged file, or a key that couldn't be written):
    // once they can be (this is Settings' *Try again*), start what they say.
    // A server that is on and not running, and hasn't failed, is that case.
    let _transition = config.transition().await;
    let was_damaged = config.damaged();
    let view = mcp_view(&config, &running)?;
    if was_damaged || (view.settings.enabled && view.status == mcp_server::Status::Off) {
        restart_mcp(&app, &running, &config).await;
        return mcp_view(&config, &running);
    }
    Ok(view)
}

/// Turns the MCP server on or off, and says which port and what it may do. It
/// is restarted for the change, which ends the connections it had.
#[tauri::command]
async fn set_mcp_settings(
    app: tauri::AppHandle,
    config: State<'_, mcp_server::Config>,
    running: State<'_, Running>,
    enabled: bool,
    port: u16,
    mode: mcp_server::Mode,
) -> Result<McpView, mcp_server::Error> {
    let _transition = config.transition().await;
    config.choose(enabled, port, mode)?;
    restart_mcp(&app, &running, &config).await;
    mcp_view(&config, &running)
}

/// Makes a new API key. The server is restarted with it, so the old one
/// stops working at once.
#[tauri::command]
async fn regenerate_mcp_key(
    app: tauri::AppHandle,
    config: State<'_, mcp_server::Config>,
    running: State<'_, Running>,
) -> Result<McpView, mcp_server::Error> {
    let _transition = config.transition().await;
    config.regenerate()?;
    restart_mcp(&app, &running, &config).await;
    mcp_view(&config, &running)
}

/// Opens another graph on this device.
#[tauri::command]
async fn switch_graph(
    app: tauri::AppHandle,
    state: Shared<'_>,
    running: State<'_, Running>,
    library: State<'_, Library>,
    mcp: State<'_, mcp_server::Config>,
    name: String,
) -> Result<(), Error> {
    let dir = library.existing(&name)?;
    if dir == state.lock().expect("session lock poisoned").store().dir() {
        return Ok(());
    }
    // Held until the graph is shown, so that the opening of the other graphs
    // at startup can't open this one too.
    let _opening = process::opening().await;
    // A graph shown before is still running, and has its file and its endpoint.
    let next = if let Some(live) = process::unshelve(&dir) {
        Next::Resume(live)
    } else {
        let keys = keyring(&app).map_err(|e| Error::Keys(e.to_string()))?;
        Next::Open(Session::open(&dir, keys)?)
    };
    replace_session(&state, &running, &library, &mcp, &name, next).await
}

/// Makes a graph and opens it: empty and of its own, or (`sync`) blank, to be
/// filled by syncing with another device that has the graph.
#[tauri::command]
async fn create_graph(
    app: tauri::AppHandle,
    state: Shared<'_>,
    running: State<'_, Running>,
    library: State<'_, Library>,
    mcp: State<'_, mcp_server::Config>,
    name: String,
    sync: bool,
) -> Result<(), Error> {
    let (name, dir) = library.fresh(&name)?;
    let keys = keyring(&app).map_err(|e| Error::Keys(e.to_string()))?;
    let session = Session::create(&dir, keys, sync)?;
    replace_session(&state, &running, &library, &mcp, &name, Next::Open(session)).await
}

/// Puts the session on the network, and keeps it saved as other devices
/// change it. `QUIDDITY_NO_SYNC` leaves it off, and `QUIDDITY_LOCAL` (an
/// address) keeps it to that address, with no relays or lookup: for trying
/// it between two devices on a network, or on one machine. With no lookup a
/// device can only be dialled where it is told to be: `QUIDDITY_PEERS` is
/// `ID=ADDRESS`, comma separated.
fn start_network(session: &Session, running: &Running) {
    if std::env::var_os("QUIDDITY_NO_SYNC").is_some() {
        session.peer().record(
            Level::Problem,
            None,
            "the network is off: QUIDDITY_NO_SYNC is set".to_owned(),
        );
        return;
    }
    let local = std::env::var("QUIDDITY_LOCAL")
        .ok()
        .and_then(|address| address.parse().ok());
    // Where some devices are, for where there is no lookup to find them.
    let known = match std::env::var("QUIDDITY_PEERS") {
        Ok(text) => quiddity_node::known_addresses(&text).unwrap_or_else(|e| {
            warn!(error = %e, "ignoring QUIDDITY_PEERS");
            HashMap::default()
        }),
        Err(_) => HashMap::default(),
    };
    let (peer, store) = (session.peer().clone(), session.store().clone());
    // A desktop app counts as on mains even when it is on its battery, and a
    // phone as asleep even when it is charging: the build says, not the power.
    peer.set_tier(if cfg!(mobile) {
        AvailabilityTier::Phone
    } else {
        AvailabilityTier::Mains
    });
    let (stop, stopped) = oneshot::channel();
    let slot = Arc::clone(&running.tasks().endpoint);
    let task = tauri::async_runtime::spawn(async move {
        let started = match store.key() {
            Ok(key) => quiddity_node::serve_at(&peer, key, local, known)
                .await
                .map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        match started {
            Ok(server) => {
                peer.record(
                    Level::Info,
                    None,
                    format!(
                        "on the network as {}{}",
                        server.endpoint().id(),
                        if local.is_some() { " (local only)" } else { "" }
                    ),
                );
                let saver = quiddity_node::save_on_change(peer, store);
                *slot.lock().expect("endpoint lock poisoned") = Some(server.endpoint().clone());
                // Local only has no lookup to hear: nothing to hold the lock for.
                if local.is_none() {
                    multicast::up();
                }
                // The endpoint lives until the graph is switched away from
                // (or the app ends, which drops the sender).
                let _ = stopped.await;
                slot.lock().expect("endpoint lock poisoned").take();
                if local.is_none() {
                    multicast::down();
                }
                saver.abort();
                if let Err(e) = server.shutdown().await {
                    warn!(error = %e, "couldn't close the endpoint");
                }
            }
            Err(e) => {
                error!(error = %e, "not syncing");
                peer.record(
                    Level::Problem,
                    None,
                    format!("couldn't join the network: {e}"),
                );
            }
        }
    });
    let mut tasks = running.tasks();
    tasks.stop = Some(stop);
    tasks.network = Some(task);
}

/// Gets an opened graph going: keeps its binaries (unless `blobs` is off, for a
/// background run on a metered network: the peer then neither offers nor
/// fetches them), then puts it on the network.
async fn start(session: &Session, running: &Running, blobs: bool) {
    // Before the network, which gives and fetches what this keeps. A
    // store that won't open leaves the app without binaries, no more.
    if blobs && let Err(e) = session.keep_blobs().await {
        warn!(error = %e, "not keeping binaries");
    }
    start_network(session, running);
}

/// [`start`], for a window: the session is then held, so that a window made
/// again in this process finds it (`process.rs`).
async fn begin(session: Session, running: &Running, mcp: &mcp_server::Config) -> Session {
    start(&session, running, true).await;
    shown(session, running, mcp).await
}

/// Makes `session`, already running, the one the window shows: the MCP server
/// serves it, if the settings say so, and the process holds it.
async fn shown(session: Session, running: &Running, mcp: &mcp_server::Config) -> Session {
    // A settings file that can't be read or made leaves the server off.
    if !mcp.retired() {
        match mcp.get() {
            Ok(settings) => mcp_server::start(running, &session, &settings).await,
            Err(e) => warn!(error = %e, "not serving MCP"),
        }
    }
    process::hold(process::Live {
        session: session.clone(),
        running: running.clone(),
    });
    session
}

/// Where this device keeps its key, which is not in any graph: `QUIDDITY_CONFIG_DIR`
/// if it is set, which is how two instances on one machine can be two devices,
/// and otherwise the app's own configuration directory.
fn keyring(app: &tauri::AppHandle) -> Result<Keyring, Box<dyn std::error::Error>> {
    Ok(Keyring::new(config_dir(app)?))
}

/// The directory for what belongs to this device and not to any graph.
fn config_dir(app: &tauri::AppHandle) -> Result<PathBuf, Box<dyn std::error::Error>> {
    match std::env::var_os("QUIDDITY_CONFIG_DIR") {
        Some(dir) => Ok(PathBuf::from(dir)),
        None => Ok(app.path().app_config_dir()?),
    }
}

/// Where the graphs are: `QUIDDITY_GRAPH` names one graph's directory, for
/// working on a graph made with `quiddity-node`, and then it is the only graph;
/// otherwise they are in the app's data directory.
fn library(app: &tauri::App) -> Result<Library, Box<dyn std::error::Error>> {
    Ok(Library::new(
        app.path().app_data_dir()?,
        std::env::var_os("QUIDDITY_GRAPH").map(PathBuf::from),
    ))
}

/// Where tracing goes: stderr, except on Android, which discards it, so there
/// it goes to logcat under the tag `Quiddity`. Refused if a logger is already
/// installed, as it is when the entry point runs again in a live process.
fn init_logging(
    level: tracing::level_filters::LevelFilter,
) -> Result<(), tracing_subscriber::util::TryInitError> {
    #[cfg(target_os = "android")]
    {
        use tracing_subscriber::Layer as _;
        use tracing_subscriber::layer::SubscriberExt as _;
        use tracing_subscriber::util::SubscriberInitExt as _;
        // A failure to reach logcat leaves the app with no log, which is no
        // reason to stop it.
        let logcat = tracing_android::layer("Quiddity").ok();
        tracing_subscriber::registry()
            .with(logcat.map(|layer| layer.with_filter(level)))
            .try_init()
    }
    #[cfg(not(target_os = "android"))]
    {
        use tracing_subscriber::util::SubscriberInitExt as _;
        tracing_subscriber::fmt()
            .with_max_level(level)
            .with_writer(std::io::stderr)
            .finish()
            .try_init()
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
#[allow(
    clippy::exit,
    reason = "`tauri::generate_context!` expands to an `exit` on some toolchains"
)]
pub fn run() {
    // `QUIDDITY_LOG` is a level (`debug`, say); the default is warnings.
    let level = std::env::var("QUIDDITY_LOG")
        .ok()
        .and_then(|level| level.parse().ok())
        .unwrap_or(tracing::level_filters::LevelFilter::WARN);
    // The entry point can run again in a process that goes on (see
    // `process.rs`), and a second logger would be refused: keep the first.
    drop(init_logging(level));
    let builder = tauri::Builder::default()
        // Opens links from the text of a block in the system's browser.
        .plugin(tauri_plugin_opener::init());
    // Updates replace the running binary, which a phone doesn't allow.
    #[cfg(desktop)]
    let builder = builder
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(updates::Pending::default());
    // Syncs in the background, and holds the process while a sync is unfinished.
    #[cfg(target_os = "android")]
    let builder = builder.plugin(tauri_plugin_background_sync::init());
    #[cfg(target_os = "android")]
    let builder = builder.plugin(tauri_plugin_connectivity::init());
    // The menu bar only tells the page what was chosen.
    #[cfg(target_os = "macos")]
    let builder = builder.on_menu_event(menu::on_event);
    builder
        .setup(|app| {
            #[cfg(target_os = "android")]
            android::check_dirs(app);
            let library = library(app)?;
            let dir = library.start()?;
            app.manage(library);
            let keys = keyring(app.handle())?;
            let (rest_keys, shown) = (keys.clone(), dir.clone());
            app.manage(mcp_server::Config::load(&config_dir(app.handle())?));
            let mut waiting = None;
            let problem = if let Some(live) = process::take_for(&dir) {
                // The window is new but the process isn't: the graph is open
                // and on the network already, and opening it again would take
                // what the first holds.
                app.manage(live.running);
                app.manage(Mutex::new(live.session));
                None
            } else {
                app.manage(Running::default());
                // A graph that can't be opened is the UI's to deal with, with a
                // window to do it in: exiting here would leave nothing on screen.
                match Session::find(&dir, keys) {
                    Ok(Some(session)) => {
                        let running = app.state::<Running>();
                        let mcp = app.state::<mcp_server::Config>();
                        app.manage(Mutex::new(tauri::async_runtime::block_on(begin(
                            session, &running, &mcp,
                        ))));
                        None
                    }
                    // No graph yet: the UI asks how to begin (`first_run`).
                    Ok(None) => {
                        waiting = Some(dir);
                        None
                    }
                    Err(e) => {
                        error!(error = %e, dir = %dir.display(), "can't open the graph");
                        Some(Problem {
                            dir,
                            message: e.to_string(),
                        })
                    }
                }
            };
            app.manage(Leaving::default());
            app.manage(Startup(Mutex::new(problem)));
            app.manage(FirstRun(Mutex::new(waiting)));
            // The other graphs sync too, whichever is in front. After the
            // window has what it shows, and not holding it up.
            let library = app.state::<Library>().inner().clone();
            tauri::async_runtime::spawn(async move {
                background::open_rest(&library, &shown, &rest_keys, async |session, running| {
                    start(session, running, true).await;
                })
                .await;
            });
            if let Some(window) = app.get_webview_window("main") {
                appearance::follow_theme(&window);
            }
            #[cfg(target_os = "macos")]
            menu::install(app.handle())?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            startup_problem,
            recover,
            list_graphs,
            switch_graph,
            create_graph,
            first_run,
            start_graph,
            is_joining,
            load_graph,
            push_updates,
            set_focus,
            subscribe_updates,
            subscribe_status,
            network_changed,
            device_id,
            allow_device,
            put_blob,
            get_blob,
            commit_changes,
            set_entity_open,
            flushed,
            updates::updates_supported,
            updates::check_for_update,
            updates::install_update,
            mcp_settings,
            set_mcp_settings,
            regenerate_mcp_key
        ])
        .build(tauri::generate_context!())
        .expect("error while building the Quiddity app")
        .run(|app, event| {
            #[cfg(desktop)]
            hold_for_flush(app, &event);
            #[cfg(not(desktop))]
            drop((app, event));
        });
}

/// Holds the main window's closing, and the app's exit, until the page has
/// pushed what it was typing and the graph is saved (`leaving.rs`): an edit
/// made in the last moment is in neither place yet. A phone has no window to
/// close, and is stopped by the system whatever it says, so this is the
/// desktop's.
#[cfg(desktop)]
fn hold_for_flush(app: &tauri::AppHandle, event: &tauri::RunEvent) {
    use tauri::{RunEvent, WindowEvent};

    let start = || {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            app.state::<Leaving>()
                .leave(leaving::GRACE, &Desktop::new(&app, Then::Exit))
                .await;
        });
    };
    match event {
        RunEvent::WindowEvent {
            label,
            event: WindowEvent::CloseRequested { api, .. },
            ..
        } if label == "main" => app
            .state::<Leaving>()
            .request(|| api.prevent_close(), start),
        RunEvent::ExitRequested { api, .. } => {
            app.state::<Leaving>().request(|| api.prevent_exit(), start);
        }
        _ => {}
    }
}

/// Leaves the app for an update, as closing it does: asks the page for what it
/// has and saves. If it is being closed already, that is waited for.
#[cfg(desktop)]
async fn depart(app: &tauri::AppHandle, then: Then) {
    app.state::<Leaving>()
        .depart(leaving::GRACE, &Desktop::new(app, then))
        .await;
}

/// What happens once everything is saved.
#[cfg(desktop)]
#[derive(Debug, Clone, Copy)]
enum Then {
    Exit,
    Restart,
    /// Nothing: whoever is leaving ends the process.
    Return,
}

/// What leaving does in the running app.
#[cfg(desktop)]
struct Desktop {
    app: tauri::AppHandle,
    then: Then,
}

#[cfg(desktop)]
impl Desktop {
    fn new(app: &tauri::AppHandle, then: Then) -> Self {
        let app = app.clone();
        Self { app, then }
    }
}

#[cfg(desktop)]
impl leaving::Departure for Desktop {
    type Error = tauri::Error;

    fn ask(&self) -> Result<(), tauri::Error> {
        self.app.emit("flush", ())
    }

    async fn stop_writers(&self) {
        // Waits for a change under way, and retires the config so that none
        // after it starts a server before the final save.
        let Some(config) = self.app.try_state::<mcp_server::Config>() else {
            return;
        };
        let _transition = config.transition().await;
        config.retire();
        if let Some(running) = self.app.try_state::<Running>() {
            running.stop_mcp().await;
        }
    }

    fn save(&self) {
        // There is no session when the graph didn't open or hasn't been chosen.
        if let Some(session) = self.app.try_state::<Mutex<Session>>() {
            let session = session.lock().expect("session lock poisoned").clone();
            if let Err(e) = session.save() {
                error!(error = %e, "couldn't save the graph before leaving");
            }
        }
        // The graphs kept running in the background are saved the same.
        for live in process::everyone() {
            if let Err(e) = live.session.save() {
                error!(error = %e, "couldn't save a graph before leaving");
            }
        }
    }

    fn exit(&self) {
        match self.then {
            Then::Exit => self.app.exit(0),
            Then::Restart => self.app.request_restart(),
            Then::Return => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::json_bytes;
    use serde_json::json;

    #[test]
    fn a_stringified_uint8array_is_its_bytes() {
        assert_eq!(json_bytes(&json!({"0": 7, "1": 8, "10": 9})), None);
        let object = json!({"1": 8, "0": 7, "2": 255});
        assert_eq!(json_bytes(&object), Some(vec![7, 8, 255]));
        assert_eq!(json_bytes(&json!([7, 8])), Some(vec![7, 8]));
        assert_eq!(json_bytes(&json!({})), Some(vec![]));
    }

    #[test]
    fn anything_else_is_not_bytes() {
        assert_eq!(json_bytes(&json!([256])), None);
        assert_eq!(json_bytes(&json!({"a": 1})), None);
        assert_eq!(json_bytes(&json!("bytes")), None);
    }
}
