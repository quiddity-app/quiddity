//! The Tauri shell: opens the graph, hands it to the UI, keeps the UI's
//! edits safe, and shares the graph with the user's other devices.
//!
//! The UI holds its own replica of the graph (the core compiled to WASM), so
//! a typed character never waits on IPC. These commands carry the graph in as a snapshot
//! and the edits back as updates, both as raw bytes. The shell's replica is
//! the one on the network.

// Loro 1.21 nests its handler types deeply enough that the compiler's
// auto-trait check (`Send`) for the Android build overflows the default limit.
#![recursion_limit = "256"]

#[cfg(any(target_os = "android", test))]
mod android;
mod appearance;
pub mod background;
mod capabilities;
mod companions;
mod contacts;
mod device_settings;
#[cfg(desktop)]
mod instance;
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
mod local_network;
mod mcp_activity;
mod mcp_server;
mod menu;
mod multicast;
mod pages;
mod phone;
mod private_file;
mod process;
mod rejoining;
mod removing;
mod round_trip;
mod running;
mod session;
mod updates;

use parking_lot::Mutex;
use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::Arc;

use quiddity_core::AvailabilityTier;
use quiddity_node::events::Level;
use quiddity_node::keyring::Keyring;
use serde::Serialize;

use companions::{Change, Companions};
use device_settings::DeviceSettings;
use leaving::Leaving;
use library::{Graphs, Library};
use pages::Pages;
use rejoining::Net;
use running::Running;
use session::{Error, Recovery, Session, Start};
#[cfg(desktop)]
use tauri::Emitter as _;
use tauri::ipc::{Channel, InvokeBody, InvokeResponseBody, Request, Response};
use tauri::{Manager, State};
use tauri_plugin_connectivity::{ConnectivityExt as _, LocalNetwork};
use tauri_plugin_store::Builder as StorePlugin;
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
    Ok(first.0.lock().is_some())
}

/// Begins the graph on a device that has none, as the user chose. It does
/// nothing where there is a graph already: only a device that was waiting may
/// start one.
#[tauri::command]
async fn start_graph(
    app: tauri::AppHandle,
    first: State<'_, FirstRun>,
    running: State<'_, Running>,
    companions: State<'_, Companions>,
    how: Start,
) -> Result<(), Error> {
    let dir = first.0.lock().clone().ok_or(Error::NotFirstRun)?;
    let keys = match keyring(&app) {
        Ok(keys) => keys,
        Err(e) => return Err(Error::Keys(e.to_string())),
    };
    // Held until the session is managed, so that the app leaving can't stop
    // the companions between `begin` deciding to start them and it being there.
    let change = companions.change().await;
    let session = begin(
        Session::create(&dir, keys, how == Start::Join).await?,
        &running,
        &change,
    )
    .await;
    app.manage(Mutex::new(session));
    *first.0.lock() = None;
    Ok(())
}

/// Whether this device is waiting for a graph from another device.
#[tauri::command]
async fn is_joining(state: Shared<'_>) -> Result<bool, Error> {
    Ok(state.lock().joining())
}

/// What stopped the graph opening, if anything did. The UI asks first, and
/// shows it in place of the graph.
#[tauri::command]
async fn startup_problem(startup: State<'_, Startup>) -> Result<Option<Problem>, Error> {
    Ok(startup.0.lock().clone())
}

/// Goes on after `startup_problem`, as the user chose. It does nothing to a
/// graph that opened: starting again sets the files aside, and only a graph
/// that has already failed to open may be treated so.
#[tauri::command]
async fn recover(
    app: tauri::AppHandle,
    startup: State<'_, Startup>,
    running: State<'_, Running>,
    companions: State<'_, Companions>,
    how: Recovery,
) -> Result<(), Error> {
    let dir = {
        let problem = startup.0.lock();
        problem.as_ref().ok_or(Error::NothingToRecover)?.dir.clone()
    };
    let keys = match keyring(&app) {
        Ok(keys) => keys,
        Err(e) => return Err(Error::Keys(e.to_string())),
    };
    let change = companions.change().await;
    match Session::recover(&dir, keys, how).await {
        Ok(session) => {
            let session = begin(session, &running, &change).await;
            app.manage(Mutex::new(session));
            *startup.0.lock() = None;
            Ok(())
        }
        Err(e) => {
            error!(error = %e, "still can't open the graph");
            *startup.0.lock() = Some(Problem {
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
async fn load_graph(
    state: Shared<'_>,
    pages: State<'_, Pages>,
    page: String,
) -> Result<Response, Error> {
    let session = state.lock().clone();
    pages.loaded(page, &session);
    Ok(Response::new(session.snapshot().await?))
}

/// Updates from the UI's edits, as the request body. The `x-typed` header
/// names the blocks they were typed in, comma separated, when that is all they
/// are: those are held back from devices that can't see them. The `x-page`
/// header is what the page called itself to `load_graph`: they are edits to
/// the graph it loaded, whichever is shown now (`pages.rs`).
#[tauri::command]
async fn push_updates(
    state: Shared<'_>,
    pages: State<'_, Pages>,
    request: Request<'_>,
) -> Result<(), Error> {
    let updates = body_bytes(request.body())?;
    let shown = state.lock().clone();
    pages
        .push(request.headers(), updates.into_owned(), &shown)
        .await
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
    state.lock().set_focus(&blocks);
    Ok(())
}

/// Sends the UI what other devices change, as raw bytes on `channel`, for
/// as long as the UI listens. The UI imports them into its replica. `have` is
/// the version it is at: what is sent is taken as received, so a UI that
/// couldn't use something asks again, and is sent what it lacks.
#[tauri::command]
async fn subscribe_updates(
    state: Shared<'_>,
    running: State<'_, Running>,
    channel: Channel<InvokeResponseBody>,
    have: Vec<u8>,
) -> Result<(), Error> {
    let session = state.lock().clone();
    // Waited for, so that it can't count anything more as sent.
    let old = running.tasks().updates.take();
    running::stop(old).await;
    session.ui_is_at(&have)?;
    let task = tauri::async_runtime::spawn(async move {
        let mut changes = session.peer().subscribe();
        loop {
            match session.ui_updates().await {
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
async fn network_changed(app: tauri::AppHandle) -> Result<(), Error> {
    // The user may have allowed the local network in the system's settings
    // while the app was away, and asking after it tells the library.
    if let Err(e) = app.connectivity().local_network().await {
        warn!(error = %e, "couldn't ask after the local network");
    }
    process::network_changed().await;
    Ok(())
}

/// A person is looking, and may have just let this device in on another: see
/// `process::retry_refused`.
#[tauri::command]
async fn retry_refused() {
    process::retry_refused();
}

/// Whether the system lets the app find devices on the local network.
#[tauri::command]
async fn local_network(app: tauri::AppHandle) -> Result<LocalNetwork, Error> {
    app.connectivity()
        .local_network()
        .await
        .map_err(|e| Error::Network(e.to_string()))
}

/// Asks the user to allow that, and says how it stands once they have answered.
#[tauri::command]
async fn allow_local_network(app: tauri::AppHandle) -> Result<LocalNetwork, Error> {
    app.connectivity()
        .allow_local_network()
        .await
        .map_err(|e| Error::Network(e.to_string()))
}

/// Tells the UI how this device stands with the others, now and each time it
/// changes, as `Session::sync_details` says.
#[tauri::command]
async fn subscribe_status(
    state: Shared<'_>,
    running: State<'_, Running>,
    channel: Channel<session::SyncDetails>,
) -> Result<(), Error> {
    let session = state.lock().clone();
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

/// Counts what the person picked from a list, for ranking what they are
/// offered next in the graph that `page` loaded, as for `push_updates`.
#[tauri::command]
async fn pick(
    state: Shared<'_>,
    pages: State<'_, Pages>,
    page: String,
    pick: session::Pick,
) -> Result<(), Error> {
    let shown = state.lock().clone();
    pages.pick(&page, pick, &shown)
}

/// Tells the UI what has been picked before, now and each time that changes.
#[tauri::command]
async fn subscribe_picked(
    state: Shared<'_>,
    running: State<'_, Running>,
    channel: Channel<session::Picked>,
) -> Result<(), Error> {
    let session = state.lock().clone();
    let task = tauri::async_runtime::spawn(async move {
        let mut changes = session.subscribe_picked();
        // The UI has gone, such as when it reloaded: stop.
        while channel.send(session.picked()).is_ok() {
            if changes.changed().await.is_err() {
                return;
            }
        }
    });
    running::replace(&mut running.tasks().picked, task);
    Ok(())
}

/// This device's ID, for letting it in from another device.
#[tauri::command]
async fn device_id(state: Shared<'_>) -> Result<String, Error> {
    state.lock().device_id()
}

/// Lets another device connect: the ID that device shows.
#[tauri::command]
async fn allow_device(state: Shared<'_>, device: String) -> Result<(), Error> {
    state.lock().allow(&device)
}

/// Takes the graph that another device has offered this one, which has none.
#[tauri::command]
async fn accept_graph(state: Shared<'_>, device: String) -> Result<(), Error> {
    let session = state.lock();
    session.peer().accept_graph(&device);
    Ok(())
}

/// Turns down the graph that another device has offered this one, and stops
/// letting that device in.
#[tauri::command]
async fn decline_graph(state: Shared<'_>, device: String) -> Result<(), Error> {
    let session = state.lock();
    session.peer().decline_graph(&device);
    Ok(())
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
    let session = state.lock().clone();
    session.put_blob(bytes).await
}

/// The bytes of a file the graph names, by hash, as raw bytes. The UI shows
/// them from an object URL.
#[tauri::command]
async fn get_blob(state: Shared<'_>, hash: String) -> Result<Response, Error> {
    let session = state.lock().clone();
    Ok(Response::new(session.blob(&hash).await?))
}

/// Which of these files, by hash, aren't on this device yet.
#[tauri::command]
async fn lacking_blobs(state: Shared<'_>, hashes: Vec<String>) -> Result<Vec<String>, Error> {
    let session = state.lock().clone();
    session.lacking(hashes).await
}

/// The phone's contacts, as the commands and the companions share them.
type PhoneContacts = contacts::Contacts<phone::ThisPhone>;

/// Where contacts stand: whether this system has any, whether the app may
/// use them, whether they are on and which graph's they are.
#[tauri::command]
async fn contacts_status(
    state: Shared<'_>,
    contacts: State<'_, Arc<PhoneContacts>>,
) -> Result<contacts::View, Error> {
    let session = state.lock().clone();
    contacts.view(&session).await
}

/// Makes the phone's contacts those of `graph`, turning them on if they are off,
/// which asks for the permission if it hasn't been given. It is refused if
/// `graph`, which the page was showing, isn't the one shown by now.
#[tauri::command]
async fn contacts_enable(
    graph: String,
    state: Shared<'_>,
    contacts: State<'_, Arc<PhoneContacts>>,
    companions: State<'_, Companions>,
) -> Result<contacts::View, Error> {
    // The user can take as long as they like to answer, so neither the companions
    // nor the graph is held for it: the graph shown may be another afterwards.
    let dir = {
        let session = state.lock();
        session.store().dir().to_owned()
    };
    let asked = contacts.ask(dir, &graph).await?;
    // For the graph that had them, which a background run may have lent.
    let _opening = process::opening().await;
    let change = companions.change().await;
    let session = state.lock().clone();
    contacts.keep(&change, asked, &session).await
}

/// Makes the waiting contact in `row` the page `page`, or with none a new one.
#[tauri::command]
async fn contacts_choose(
    graph: String,
    row: String,
    page: Option<String>,
    state: Shared<'_>,
    contacts: State<'_, Arc<PhoneContacts>>,
) -> Result<contacts::View, Error> {
    let session = state.lock().clone();
    contacts.choose(&session, graph, row, page).await
}

/// Takes every waiting contact that there is no doubt about.
#[tauri::command]
async fn contacts_accept(
    graph: String,
    shown: Vec<(String, Option<String>)>,
    state: Shared<'_>,
    contacts: State<'_, Arc<PhoneContacts>>,
) -> Result<contacts::View, Error> {
    let session = state.lock().clone();
    contacts.accept(&session, graph, shown).await
}

/// Says whether contacts made on the phone wait to be looked over.
#[tauri::command]
async fn contacts_review(
    review: bool,
    state: Shared<'_>,
    contacts: State<'_, Arc<PhoneContacts>>,
) -> Result<contacts::View, Error> {
    let session = state.lock().clone();
    let arrivals = if review {
        quiddity_contacts::Arrivals::Review
    } else {
        quiddity_contacts::Arrivals::Take
    };
    contacts.review(&session, arrivals).await
}

/// Turns contacts off, which removes the account and its contacts from the
/// phone. The graph they are of takes in what was edited there first, if it can.
#[tauri::command]
async fn contacts_disable(
    state: Shared<'_>,
    contacts: State<'_, Arc<PhoneContacts>>,
    companions: State<'_, Companions>,
) -> Result<contacts::View, Error> {
    // For the graph they are of, which a background run may have lent.
    let _opening = process::opening().await;
    let change = companions.change().await;
    let session = state.lock().clone();
    contacts.turn_off(&change, &session).await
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
    let peer = state.lock().peer().clone();
    Ok(peer.commit_changes(&key).await?)
}

/// Which graphs there are and which is open, for the UI's picker, with how
/// each one that is running stands with the other devices: the others keep
/// syncing while one is shown, and the picker says which are behind.
#[tauri::command]
async fn list_graphs(state: Shared<'_>, library: State<'_, Library>) -> Result<Graphs, Error> {
    let (dir, current) = state.lock().standing();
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
    companions: &Companions,
    name: &str,
    next: Next,
) -> Result<(), Error> {
    // Held to the end, so that a settings change can't start a companion on the
    // graph being left while this opens the next.
    let change = companions.change().await;
    // Before the save, so that none can write to the graph being left after it
    // has been saved.
    change.stop().await;
    let old = state.lock().clone();
    // A moment's typing may not be saved yet.
    if let Err(e) = old.save().await {
        warn!(error = %e, "couldn't save the graph being left");
    }
    process::shelve(process::Live {
        session: old,
        running: running.shelve(),
    });
    let session = match next {
        Next::Open(session) => begin(session, running, &change).await,
        Next::Resume(live) => {
            running.adopt(&live.running);
            shown(live.session, running, &change).await
        }
    };
    *state.lock() = session;
    library.choose(name)
}

/// The graph that is open, if one is: there is none on the first run, or while
/// it won't open.
fn open_session(app: &tauri::AppHandle) -> Option<Session> {
    app.try_state::<Mutex<Session>>()
        .map(|state| state.lock().clone())
}

/// The MCP server's settings and status, for the Settings page.
#[tauri::command]
async fn mcp_settings(
    app: tauri::AppHandle,
    server: State<'_, Arc<mcp_server::Server>>,
    companions: State<'_, Companions>,
) -> Result<mcp_server::View, mcp_server::Error> {
    server.look(&companions, || open_session(&app)).await
}

/// Turns the MCP server on or off, and says which port and what it may do.
#[tauri::command]
async fn set_mcp_settings(
    app: tauri::AppHandle,
    server: State<'_, Arc<mcp_server::Server>>,
    companions: State<'_, Companions>,
    enabled: bool,
    port: u16,
    mode: mcp_server::Mode,
) -> Result<mcp_server::View, mcp_server::Error> {
    let choose = async |config: &mcp_server::Config| config.choose(enabled, port, mode).await;
    let open = || open_session(&app);
    server.change(&companions, open, choose).await
}

/// Makes a new API key for the MCP server, and the old one stops working.
#[tauri::command]
async fn regenerate_mcp_key(
    app: tauri::AppHandle,
    server: State<'_, Arc<mcp_server::Server>>,
    companions: State<'_, Companions>,
) -> Result<mcp_server::View, mcp_server::Error> {
    let open = || open_session(&app);
    let change = server.change(&companions, open, mcp_server::Config::regenerate);
    change.await
}

/// What assistants have done to the open graph through the MCP server, oldest
/// first.
#[tauri::command]
async fn mcp_activity(app: tauri::AppHandle) -> Vec<serde_json::Value> {
    open_session(&app).map_or_default(|session| mcp_activity::read(session.store().dir()))
}

/// Forgets what assistants have done to the open graph.
#[tauri::command]
async fn clear_mcp_activity(app: tauri::AppHandle) -> Result<(), String> {
    open_session(&app).map_or(Ok(()), |session| {
        mcp_activity::clear(session.store().dir()).map_err(|e| e.to_string())
    })
}

/// Opens another graph on this device.
#[tauri::command]
async fn switch_graph(
    app: tauri::AppHandle,
    state: Shared<'_>,
    running: State<'_, Running>,
    library: State<'_, Library>,
    companions: State<'_, Companions>,
    name: String,
) -> Result<(), Error> {
    let dir = library.existing(&name)?;
    if dir == state.lock().store().dir() {
        return Ok(());
    }
    // Held until the graph is shown, so that the opening of the other graphs
    // at startup can't open this one too.
    let _opening = process::opening().await;
    // A graph shown before is still running, and has its file and its endpoint.
    let next = if let Some(live) = process::unshelve(&dir) {
        live.session.peer().retry_refused();
        Next::Resume(live)
    } else {
        let keys = keyring(&app).map_err(|e| Error::Keys(e.to_string()))?;
        Next::Open(Session::open(&dir, keys).await?)
    };
    replace_session(&state, &running, &library, &companions, &name, next).await
}

/// Takes the graph called `name` off this device's list, keeping its files
/// until they are deleted for good (`delete_removed_graph`). It goes off the
/// network first. If it is the graph shown, another is shown in its place, and
/// the page must start over.
#[tauri::command]
async fn remove_graph(
    app: tauri::AppHandle,
    state: Shared<'_>,
    running: State<'_, Running>,
    library: State<'_, Library>,
    companions: State<'_, Companions>,
    contacts: State<'_, Arc<PhoneContacts>>,
    name: String,
) -> Result<(), Error> {
    // Held to the end: nothing opens the graph, or gives it the phone's
    // contacts, while it goes.
    let _opening = process::opening().await;
    library.removable(&name)?;
    if contacts.is_of(&name) {
        return Err(Error::HasContacts);
    }
    let dir = library.dir(&name);
    let shown = state.lock().clone();
    if shown.store().dir() == dir {
        // What is kept must have the last of what was typed.
        shown.save().await?;
        drop(shown);
        let keys = keyring(&app).map_err(|e| Error::Keys(e.to_string()))?;
        let (next_name, next) = removing::another(&library, &name, &keys).await?;
        let next = match next {
            removing::Another::Kept(live) => Next::Resume(live),
            removing::Another::Opened(session) => Next::Open(session),
        };
        replace_session(&state, &running, &library, &companions, &next_name, next).await?;
    }
    if let Some(live) = process::unshelve(&dir) {
        removing::close(live).await;
    }
    library.remove(&name, jiff::Timestamp::now())
}

/// Puts a removed graph back on the list, and says what it is called there.
/// It is opened, and syncs again, when it is chosen or the app next starts.
#[tauri::command]
async fn restore_graph(library: State<'_, Library>, id: String) -> Result<String, Error> {
    let _opening = process::opening().await;
    library.restore(&id)
}

/// Deletes a removed graph for good.
#[tauri::command]
async fn delete_removed_graph(library: State<'_, Library>, id: String) -> Result<(), Error> {
    let library = library.inner().clone();
    // Its files can be large.
    tauri::async_runtime::spawn_blocking(move || library.delete_removed(&id)).await?
}

/// Makes a graph and opens it: empty and of its own, or (`sync`) blank, to be
/// filled by syncing with another device that has the graph.
#[tauri::command]
async fn create_graph(
    app: tauri::AppHandle,
    state: Shared<'_>,
    running: State<'_, Running>,
    library: State<'_, Library>,
    companions: State<'_, Companions>,
    name: String,
    sync: bool,
) -> Result<(), Error> {
    let (name, dir) = library.fresh(&name)?;
    let keys = keyring(&app).map_err(|e| Error::Keys(e.to_string()))?;
    let session = Session::create(&dir, keys, sync).await?;
    replace_session(
        &state,
        &running,
        &library,
        &companions,
        &name,
        Next::Open(session),
    )
    .await
}

/// Starts again from the graph `device` holds, for a graph that the others have
/// left behind, keeping what this device changed meanwhile. The page must start
/// over afterwards: what it holds is the old graph, and edits to that are
/// refused. If it can't be done, the graph goes on as it was.
#[tauri::command]
async fn rejoin_graph(
    state: Shared<'_>,
    running: State<'_, Running>,
    library: State<'_, Library>,
    companions: State<'_, Companions>,
    device: String,
) -> Result<session::Rejoined, Error> {
    let from = quiddity_node::read_device(&device).map_err(|e| Error::NotADevice(e.to_string()))?;
    // A background run must not take the graph up between the two.
    let _opening = process::opening().await;
    let change = companions.change().await;
    // Whatever edits the graph beside the page stops first, so that nothing is
    // written to it once it has been read.
    change.stop().await;
    let old = state.lock().clone();
    let copy = library.copy_of(old.store().dir(), jiff::Timestamp::now());
    let (session, result) = rejoining::rejoin(old, &running, from, &Net::from_env(), copy).await;
    start_network(&session, &running);
    let session = shown(session, &running, &change).await;
    *state.lock() = session;
    result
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
    let Net { local, known } = Net::from_env();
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
        let lookup = local_network::lookup();
        let started = match store.key() {
            Ok(key) => quiddity_node::serve_at(&peer, key, local, known, lookup)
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
                        quiddity_node::written_device(&server.endpoint().id()),
                        if local.is_some() { " (local only)" } else { "" }
                    ),
                );
                let served = peer.clone();
                let saver = quiddity_node::save_on_change(peer, store);
                *slot.lock() = Some(server.endpoint().clone());
                // Local only has no lookup to hear: nothing to hold the lock for.
                let listening = local
                    .is_none()
                    .then(|| local_network::up(server.endpoint().clone(), served, lookup));
                // The endpoint lives until the graph is switched away from
                // (or the app ends, which drops the sender).
                let _ = stopped.await;
                slot.lock().take();
                if let Some(listening) = listening {
                    local_network::down(listening);
                }
                saver.stop().await;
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
fn start(session: &Session, running: &Running, blobs: bool) {
    // Before the network, which gives and fetches what this keeps. A
    // store that won't open leaves the app without binaries, no more.
    if blobs && let Err(e) = session.keep_blobs() {
        warn!(error = %e, "not keeping binaries");
    }
    start_network(session, running);
}

/// [`start`], for a window: the session is then held, so that a window made
/// again in this process finds it (`process.rs`).
async fn begin(session: Session, running: &Running, change: &Change<'_>) -> Session {
    start(&session, running, true);
    shown(session, running, change).await
}

/// Makes `session`, already running, the one the window shows: what runs beside
/// the graph shown starts on it, and the process holds it.
async fn shown(session: Session, running: &Running, change: &Change<'_>) -> Session {
    change.start(&session).await;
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

/// What runs beside the graph shown (`companions.rs`). Each is also managed on
/// its own where commands ask it for more than starting and stopping.
///
/// The entry point can run again in a process that goes on (see `process.rs`),
/// and what the window before had is stopped first.
fn companions(app: &tauri::AppHandle) -> Result<Companions, Box<dyn std::error::Error>> {
    let mcp = Arc::new(mcp_server::Server::new(mcp_server::Config::load(
        &config_dir(app)?,
    )));
    app.manage(Arc::clone(&mcp));
    let settings = DeviceSettings::open(app, &config_dir(app)?)?;
    let contacts = Arc::new(PhoneContacts::new(
        phone::ThisPhone::new(app.clone(), settings),
        app.state::<Library>().inner().clone(),
        process::session_in,
    ));
    app.manage(Arc::clone(&contacts));
    let companions = Companions::new(vec![mcp], vec![contacts]);
    if let Some(old) = process::accompany(companions.clone()) {
        tauri::async_runtime::block_on(async { old.change().await.retire().await });
    }
    tauri::async_runtime::block_on(async { companions.change().await.settle().await });
    Ok(companions)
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
    let builder = tauri::Builder::default();
    // First, so that nothing has started in a second copy when it ends.
    #[cfg(desktop)]
    let builder = if instance::is_ordinary(|name| std::env::var_os(name).is_some()) {
        builder.plugin(instance::only_one())
    } else {
        builder
    };
    let builder = builder
        // Opens links from the text of a block in the system's browser.
        .plugin(tauri_plugin_opener::init())
        // This device's settings (`device_settings.rs`). Only the shell uses
        // it: the page isn't granted the plugin's own commands.
        .plugin(StorePlugin::new().build())
        .plugin(tauri_plugin_quiddity_contacts::init())
        // Watches Android's network, and asks it about the local one.
        .plugin(tauri_plugin_connectivity::init());
    // Updates replace the running binary, which a phone doesn't allow.
    #[cfg(desktop)]
    let builder = builder
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(updates::Pending::default());
    // Syncs in the background, and holds the process while a sync is unfinished.
    #[cfg(target_os = "android")]
    let builder = builder.plugin(tauri_plugin_background_sync::init());
    #[cfg(target_os = "android")]
    let builder = builder.plugin(tauri_plugin_back::init());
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
            let companions = companions(app.handle())?;
            app.manage(companions.clone());
            let mut waiting = None;
            let problem = if let Some(live) = process::take_for(&dir) {
                // The window is new but the process isn't: the graph is open
                // and on the network already, and opening it again would take
                // what the first holds.
                tauri::async_runtime::block_on(async {
                    companions.change().await.start(&live.session).await;
                });
                app.manage(live.running);
                app.manage(Mutex::new(live.session));
                None
            } else {
                app.manage(Running::default());
                // A graph that can't be opened is the UI's to deal with, with a
                // window to do it in: exiting here would leave nothing on screen.
                match tauri::async_runtime::block_on(Session::find(&dir, keys)) {
                    Ok(Some(session)) => {
                        let running = app.state::<Running>();
                        let session = tauri::async_runtime::block_on(async {
                            let change = companions.change().await;
                            begin(session, &running, &change).await
                        });
                        app.manage(Mutex::new(session));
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
            app.manage(Pages::default());
            app.manage(Startup(Mutex::new(problem)));
            app.manage(FirstRun(Mutex::new(waiting)));
            // The other graphs sync too, whichever is in front. After the
            // window has what it shows, and not holding it up.
            let library = app.state::<Library>().inner().clone();
            tauri::async_runtime::spawn(async move {
                background::open_rest(&library, &shown, &rest_keys, async |session, running| {
                    start(session, running, true);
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
            capabilities::capabilities,
            startup_problem,
            recover,
            list_graphs,
            switch_graph,
            create_graph,
            remove_graph,
            restore_graph,
            delete_removed_graph,
            rejoin_graph,
            first_run,
            start_graph,
            is_joining,
            load_graph,
            push_updates,
            set_focus,
            subscribe_updates,
            subscribe_status,
            subscribe_picked,
            pick,
            network_changed,
            retry_refused,
            local_network,
            allow_local_network,
            device_id,
            allow_device,
            accept_graph,
            decline_graph,
            put_blob,
            get_blob,
            lacking_blobs,
            commit_changes,
            set_entity_open,
            contacts_status,
            contacts_enable,
            contacts_disable,
            contacts_choose,
            contacts_accept,
            contacts_review,
            flushed,
            updates::check_for_update,
            updates::install_update,
            mcp_settings,
            set_mcp_settings,
            regenerate_mcp_key,
            mcp_activity,
            clear_mcp_activity,
            round_trip::round_trip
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
/// has and saves. If it is being closed already, that is waited for, and still
/// ends the process unless the caller is to.
#[cfg(desktop)]
async fn depart(app: &tauri::AppHandle, then: Then) {
    let under_way = match then {
        Then::Return => leaving::UnderWay::HandsOver,
        Then::Exit | Then::Restart => leaving::UnderWay::Finishes,
    };
    app.state::<Leaving>()
        .depart(leaving::GRACE, &Desktop::new(app, then), under_way)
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
        // Waits for a change under way, and lets none after it start anything
        // before the final save.
        if let Some(companions) = self.app.try_state::<Companions>() {
            companions.change().await.retire().await;
        }
    }

    async fn save(&self) {
        // There is no session when the graph didn't open or hasn't been chosen.
        if let Some(session) = self.app.try_state::<Mutex<Session>>() {
            let session = session.lock().clone();
            if let Err(e) = session.save().await {
                error!(error = %e, "couldn't save the graph before leaving");
            }
        }
        // The graphs kept running in the background are saved the same.
        for live in process::everyone() {
            if let Err(e) = live.session.save().await {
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
