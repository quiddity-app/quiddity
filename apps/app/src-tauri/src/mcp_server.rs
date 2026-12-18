//! The desktop app's own MCP server, for an AI assistant on the same machine.
//!
//! It is `quiddity_node::mcp::serve_http` over the open graph's peer, so the
//! tools are exactly the node's: what an assistant writes reaches other
//! devices like any other edit. It runs inside the app and not as a second
//! process because only one process may edit a graph at a time
//! (`docs/MCP server.md`).
//!
//! It is off until the user turns it on in Settings, listens on loopback only,
//! and turns away a request that doesn't carry the API key. The settings are a
//! small file in the app's config directory, beside the device's key, and not
//! in the graph: they belong to this device, and a key that synced would hand
//! every device's assistants the same access.

#[cfg(desktop)]
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[cfg(desktop)]
use quiddity_node::mcp::Access;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use crate::running::Running;
use crate::session::Session;

/// The port a server listens on until it is told another.
const DEFAULT_PORT: u16 = 7878;

/// What an assistant may do to the graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    /// Read pages, journals and queries; change nothing.
    ReadOnly,
    /// Read, and add blocks and pages; never change or delete what is there.
    AddOnly,
    /// Read, add, edit, rename and delete.
    Editable,
}

impl Mode {
    #[cfg(desktop)]
    fn access(self) -> Access {
        match self {
            Self::ReadOnly => Access::ReadOnly,
            Self::AddOnly => Access::AddOnly,
            Self::Editable => Access::Editable,
        }
    }
}

/// What the user has chosen. `Default` is off, read-only, with no key yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    pub port: u16,
    pub mode: Mode,
    /// What a request must present as `Authorization: Bearer`. Made the first
    /// time it is needed, and again whenever the user asks.
    pub api_key: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_PORT,
            mode: Mode::ReadOnly,
            api_key: None,
        }
    }
}

/// A fresh key: 256 random bits, in hex.
fn new_key() -> Result<String, getrandom::Error> {
    use std::fmt::Write as _;
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)?;
    Ok(bytes.iter().fold(String::with_capacity(64), |mut key, b| {
        // Writing to a `String` can't fail.
        let _ = write!(key, "{b:02x}");
        key
    }))
}

/// Where the server stands, for Settings to say.
#[cfg_attr(
    not(desktop),
    allow(
        dead_code,
        reason = "only the desktop serves, so only it is ever listening or failed"
    )
)]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum Status {
    /// Not running, because it is off or because there is no graph open.
    #[default]
    Off,
    Listening {
        port: u16,
    },
    /// It was meant to run and couldn't, usually because the port is taken.
    Failed {
        message: String,
    },
}

/// The settings, and the file they are kept in. Cloning shares them.
#[derive(Clone)]
pub struct Config(Arc<Inner>);

struct Inner {
    path: PathBuf,
    settings: Mutex<Settings>,
    /// What was wrong with the settings file when it was read, if anything.
    damaged: Mutex<Option<String>>,
    /// Held for the whole of a change to what is running: a settings change
    /// with its restart, a graph being replaced, the app leaving. Without it a
    /// restart could start the server on the graph being left, two starts could
    /// race for the port, or a start could outlive the disabling that followed.
    transition: tokio::sync::Mutex<()>,
    /// Set when the app is leaving: nothing is started after that.
    retired: AtomicBool,
}

impl Config {
    /// Reads the settings in `dir`. No file is the defaults, which is off. A
    /// file that is there and can't be read or understood leaves the server
    /// off too, but is kept as it is and reported (`Error::Damaged`) by every
    /// call that would have used or replaced it: writing defaults over it would
    /// lose the user's key and choices without telling them.
    pub fn load(dir: &Path) -> Self {
        let path = dir.join("mcp-server.json");
        let (settings, damaged) = read_settings(&path);
        Self(Arc::new(Inner {
            path,
            settings: Mutex::new(settings),
            damaged: Mutex::new(damaged),
            transition: tokio::sync::Mutex::new(()),
            retired: AtomicBool::new(false),
        }))
    }

    /// Whether the settings file was unreadable when last looked at.
    pub fn damaged(&self) -> bool {
        self.0
            .damaged
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// Refuses to go on if the settings file was damaged when it was read.
    ///
    /// The file is read again each time it is still damaged, so that fixing or
    /// deleting it is enough: Settings' *Try again* needs no restart.
    fn intact(&self) -> Result<(), Error> {
        let mut damaged = self
            .0
            .damaged
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if damaged.is_some() {
            let (settings, now) = read_settings(&self.0.path);
            if now.is_none() {
                *self.lock() = settings;
            }
            *damaged = now;
        }
        damaged
            .as_ref()
            .map_or(Ok(()), |what| Err(Error::Damaged(what.clone())))
    }

    /// Waits for any other change to what is running, and holds the others off
    /// until the guard is dropped. Not to be taken again inside: it isn't reentrant.
    pub async fn transition(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.0.transition.lock().await
    }

    /// The app is leaving, so no server may be started from now on. Only the
    /// desktop leaves this way: a phone is stopped by the system.
    #[cfg(desktop)]
    pub fn retire(&self) {
        self.0.retired.store(true, Ordering::SeqCst);
    }

    /// Whether [`Config::retire`] has been called.
    pub fn retired(&self) -> bool {
        self.0.retired.load(Ordering::SeqCst)
    }

    fn lock(&self) -> MutexGuard<'_, Settings> {
        self.0
            .settings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The settings, with a key: one is made and kept if there is none, so
    /// that Settings always has one to show.
    pub fn get(&self) -> Result<Settings, Error> {
        self.intact()?;
        let mut settings = self.lock();
        self.ensure_key(&mut settings)?;
        Ok(settings.clone())
    }

    /// Makes and keeps a key in `settings` if there is none. The caller holds
    /// the lock, so what is changed is what is current.
    fn ensure_key(&self, settings: &mut Settings) -> Result<(), Error> {
        if settings.api_key.is_none() {
            let mut next = settings.clone();
            next.api_key = Some(new_key()?);
            self.write(&next)?;
            *settings = next;
        }
        Ok(())
    }

    /// Changes what is chosen, keeping the key. A port of 0 is refused: it
    /// would pick one each time, and nothing could be told where to connect.
    pub fn choose(&self, enabled: bool, port: u16, mode: Mode) -> Result<Settings, Error> {
        self.intact()?;
        if port == 0 {
            return Err(Error::Port);
        }
        let mut settings = self.lock();
        self.ensure_key(&mut settings)?;
        let next = Settings {
            enabled,
            port,
            mode,
            ..settings.clone()
        };
        self.change(&mut settings, next)
    }

    /// Makes a new key, so that the old one stops working.
    pub fn regenerate(&self) -> Result<Settings, Error> {
        self.intact()?;
        let mut settings = self.lock();
        let next = Settings {
            api_key: Some(new_key()?),
            ..settings.clone()
        };
        self.change(&mut settings, next)
    }

    /// Saves `next` and then adopts it, so a settings file that can't be
    /// written leaves what is running as it was.
    fn change(&self, settings: &mut Settings, next: Settings) -> Result<Settings, Error> {
        self.write(&next)?;
        settings.clone_from(&next);
        Ok(next)
    }

    fn write(&self, settings: &Settings) -> Result<(), Error> {
        if let Some(dir) = self.0.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        write_private(&self.0.path, &serde_json::to_vec_pretty(settings)?)?;
        Ok(())
    }
}

/// Writes `bytes` to `path` where only this user can read it: it holds a key.
/// The file is written aside and renamed, so a crash never leaves half of one.
/// The settings in `path`, and what is wrong with the file if it can't be
/// read: no file is the defaults, which is off.
fn read_settings(path: &Path) -> (Settings, Option<String>) {
    let why = match std::fs::read(path) {
        Ok(bytes) => match serde_json::from_slice::<Settings>(&bytes) {
            // Port 0 would bind wherever the system chose and report a port
            // nothing can connect to: refused as `choose` refuses it.
            Ok(settings) if settings.port == 0 => Error::Port.to_string(),
            Ok(settings) => return (settings, None),
            Err(e) => e.to_string(),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Settings::default(), None),
        Err(e) => e.to_string(),
    };
    tracing::warn!(%why, path = %path.display(), "the MCP server's settings are unreadable");
    (
        Settings::default(),
        Some(format!("{} ({why})", path.display())),
    )
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let aside = path.with_extension("json.new");
    let mut file = options.open(&aside)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(aside, path)
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the port must be between 1 and 65535")]
    Port,
    #[error("the settings file can't be read, so it is left alone: fix or delete {0}")]
    Damaged(String),
    #[error("couldn't make a key: {0}")]
    Key(#[from] getrandom::Error),
    #[error("couldn't keep the settings: {0}")]
    Io(#[from] std::io::Error),
    #[error("couldn't write the settings: {0}")]
    Json(#[from] serde_json::Error),
}

impl Serialize for Error {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

/// What a session has running for the server: how to stop it, and what it did.
#[derive(Debug)]
pub struct Task {
    stop: oneshot::Sender<()>,
    ended: tauri::async_runtime::JoinHandle<()>,
    /// Saves what an assistant writes. The network saves too, but not when it
    /// is off (`QUIDDITY_NO_SYNC`) or couldn't start, and the server mustn't
    /// tell an assistant a write succeeded that nothing would keep.
    saver: tokio::task::AbortHandle,
    session: Session,
}

impl Task {
    /// Stops the server, waits for its connections to finish, and saves what
    /// they wrote.
    pub async fn stop(self) {
        // A server that has already ended has nothing to stop.
        let _ = self.stop.send(());
        drop(self.ended.await);
        self.saver.abort();
        if let Err(e) = self.session.save() {
            tracing::warn!(error = %e, "couldn't save what the MCP server wrote");
        }
    }
}

/// Starts the server for `peer` if the settings want one, and says in
/// `running` where it stands. It is on loopback only: the key is sent in the
/// clear, and so is no defence against anything but other programs on this
/// machine and web pages (which the node's `Host` check also turns away).
#[cfg(desktop)]
pub async fn start(running: &Running, session: &Session, settings: &Settings) {
    use quiddity_node::mcp::{self, Auth};

    running.tasks().mcp_status = Status::Off;
    let (true, Some(key)) = (settings.enabled, settings.api_key.clone()) else {
        return;
    };
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, settings.port));
    let listener = match tokio::net::TcpListener::bind(address).await {
        Ok(listener) => listener,
        Err(e) => {
            tracing::warn!(error = %e, %address, "the MCP server couldn't listen");
            running.tasks().mcp_status = Status::Failed {
                message: format!("couldn't listen on {address}: {e}"),
            };
            return;
        }
    };
    let (stop, stopped) = oneshot::channel::<()>();
    let (peer, access) = (session.peer().clone(), settings.mode.access());
    let saver = quiddity_node::save_on_change(peer.clone(), session.store().clone());
    let ended = tauri::async_runtime::spawn(async move {
        let stopped = async {
            let _ = stopped.await;
        };
        // One graph, so its name is never asked for: any path reaches it.
        let graphs = vec![(String::new(), peer)];
        if let Err(e) =
            mcp::serve_http(graphs, access, listener, vec![], Auth::Key(key), stopped).await
        {
            tracing::error!(error = %e, "the MCP server stopped");
        }
    });
    let mut tasks = running.tasks();
    tasks.mcp = Some(Task {
        stop,
        ended,
        saver,
        session: session.clone(),
    });
    tasks.mcp_status = Status::Listening {
        port: settings.port,
    };
}

/// Phones are not a place to serve an assistant from.
#[cfg(not(desktop))]
pub async fn start(_: &Running, _: &Session, _: &Settings) {}

/// Whether this build can serve at all, which is whether Settings offers it.
pub const SUPPORTED: bool = cfg!(desktop);

#[cfg(test)]
mod tests {
    #[cfg(desktop)]
    use std::net::Ipv4Addr;

    use super::*;

    #[test]
    fn a_new_graph_dir_has_the_server_off_and_a_key_once_asked() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::load(dir.path());
        assert_eq!(*config.lock(), Settings::default());
        let first = config.get().unwrap();
        assert!(!first.enabled);
        assert_eq!(first.api_key.as_ref().map(String::len), Some(64));
        // Asking again doesn't change it, and a new load finds it.
        assert_eq!(config.get().unwrap(), first);
        assert_eq!(Config::load(dir.path()).get().unwrap(), first);
    }

    #[test]
    fn choosing_keeps_the_key_and_regenerating_changes_only_it() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::load(dir.path());
        let key = config.get().unwrap().api_key;
        let chosen = config.choose(true, 9000, Mode::Editable).unwrap();
        assert_eq!(
            chosen,
            Settings {
                enabled: true,
                port: 9000,
                mode: Mode::Editable,
                api_key: key.clone()
            }
        );
        let regenerated = config.regenerate().unwrap();
        assert_ne!(regenerated.api_key, key);
        assert_eq!(
            Settings {
                api_key: key,
                ..regenerated
            },
            chosen
        );
        assert_eq!(Config::load(dir.path()).get().unwrap().port, 9000);
    }

    #[test]
    fn port_zero_is_refused_and_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::load(dir.path());
        let before = config.get().unwrap();
        assert!(matches!(
            config.choose(true, 0, Mode::ReadOnly),
            Err(Error::Port)
        ));
        assert_eq!(config.get().unwrap(), before);
    }

    #[test]
    fn a_damaged_file_leaves_the_server_off_and_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mcp-server.json");
        std::fs::write(&file, b"{\"enabled\": tru").unwrap();
        let config = Config::load(dir.path());
        assert_eq!(*config.lock(), Settings::default());
        assert!(matches!(config.get(), Err(Error::Damaged(_))));
        assert!(matches!(
            config.choose(true, 9000, Mode::Editable),
            Err(Error::Damaged(_))
        ));
        assert!(matches!(config.regenerate(), Err(Error::Damaged(_))));
        assert_eq!(std::fs::read(&file).unwrap(), b"{\"enabled\": tru");
        // Mended, it is read again without the app restarting.
        std::fs::write(&file, b"{\"port\": 9100}").unwrap();
        assert_eq!(config.get().unwrap().port, 9100);
        assert!(!config.damaged());
    }

    #[test]
    fn a_file_asking_for_port_zero_is_damaged() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("mcp-server.json"), b"{\"port\": 0}").unwrap();
        let config = Config::load(dir.path());
        assert!(config.damaged());
        assert!(matches!(config.get(), Err(Error::Damaged(_))));
    }

    #[test]
    fn a_file_missing_fields_takes_their_defaults() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("mcp-server.json"), b"{\"enabled\": true}").unwrap();
        let settings = Config::load(dir.path()).get().unwrap();
        assert!(settings.enabled);
        assert_eq!(
            (settings.port, settings.mode),
            (DEFAULT_PORT, Mode::ReadOnly)
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_only_the_users() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        Config::load(dir.path()).get().unwrap();
        let mode = std::fs::metadata(dir.path().join("mcp-server.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    /// A graph on disk in `dir`, opened.
    #[cfg(desktop)]
    fn session(dir: &Path) -> Session {
        Session::open(
            &dir.join("graph"),
            quiddity_node::keyring::Keyring::new(dir.join("keys")),
        )
        .unwrap()
    }

    /// The status line of a POST to the server, with `authorization` if given.
    #[cfg(desktop)]
    async fn status_of(port: u16, authorization: Option<&str>) -> String {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#;
        let auth = authorization.map_or_else(String::new, |v| format!("Authorization: {v}\r\n"));
        let mut stream = tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap();
        let request = format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\n{auth}\
             Content-Type: application/json\r\nAccept: application/json, text/event-stream\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).await.unwrap();
        reply.lines().next().unwrap().to_owned()
    }

    #[cfg(desktop)]
    #[tokio::test]
    async fn the_server_runs_only_when_turned_on_and_wants_its_key() {
        let (tmp, tmp2) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let running = Running::default();
        let mut settings = Settings {
            api_key: Some("sesame".to_owned()),
            port,
            ..Settings::default()
        };
        // Off by default: nothing listens.
        start(&running, &session(tmp.path()), &settings).await;
        assert_eq!(running.tasks().mcp_status, Status::Off);
        assert!(
            tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port))
                .await
                .is_err()
        );

        settings.enabled = true;
        start(&running, &session(tmp.path()), &settings).await;
        assert_eq!(running.tasks().mcp_status, Status::Listening { port });
        assert!(status_of(port, None).await.contains("401"));
        assert!(status_of(port, Some("Bearer wrong")).await.contains("401"));
        assert!(status_of(port, Some("Bearer sesame")).await.contains("200"));

        // A second server on the same port says why it couldn't.
        let other = Running::default();
        start(&other, &session(tmp2.path()), &settings).await;
        assert!(matches!(other.tasks().mcp_status, Status::Failed { .. }));

        running.stop_mcp().await;
        assert_eq!(running.tasks().mcp_status, Status::Off);
        assert!(
            tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port))
                .await
                .is_err()
        );
    }

    /// The UI reads these words (`lib/mcp-server.ts`), so they are pinned.
    #[test]
    fn the_ui_is_told_modes_status_and_errors_in_its_own_words() {
        use serde_json::json;
        let modes = [Mode::ReadOnly, Mode::AddOnly, Mode::Editable];
        assert_eq!(
            serde_json::to_value(modes).unwrap(),
            json!(["read-only", "add-only", "editable"])
        );
        assert_eq!(
            serde_json::to_value(Status::Listening { port: 7 }).unwrap(),
            json!({"state": "listening", "port": 7})
        );
        assert_eq!(
            serde_json::to_value(Status::Failed {
                message: "no".into()
            })
            .unwrap(),
            json!({"state": "failed", "message": "no"})
        );
        assert_eq!(
            serde_json::to_value(Status::Off).unwrap(),
            json!({"state": "off"})
        );
        assert_eq!(
            serde_json::to_value(Error::Port).unwrap(),
            json!("the port must be between 1 and 65535")
        );
    }

    #[test]
    fn settings_that_cannot_be_kept_are_an_error_and_not_adopted() {
        let dir = tempfile::tempdir().unwrap();
        // A directory where the file is written aside, so that keeping fails.
        std::fs::create_dir(dir.path().join("mcp-server.json.new")).unwrap();
        let config = Config::load(dir.path());
        assert!(matches!(config.get(), Err(Error::Io(_))));
        assert_eq!(*config.lock(), Settings::default());
    }

    #[cfg(desktop)]
    #[tokio::test]
    async fn enabled_without_a_key_serves_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let running = Running::default();
        let settings = Settings {
            enabled: true,
            ..Settings::default()
        };
        start(&running, &session(tmp.path()), &settings).await;
        assert_eq!(running.tasks().mcp_status, Status::Off);
        assert!(running.tasks().mcp.is_none());
    }

    /// What a server wrote is saved when it stops, with the network off.
    #[cfg(desktop)]
    #[tokio::test]
    async fn what_the_server_wrote_is_saved_when_it_stops() {
        let tmp = tempfile::tempdir().unwrap();
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let settings = Settings {
            enabled: true,
            api_key: Some("k".to_owned()),
            port,
            ..Settings::default()
        };
        let running = Running::default();
        let session = session(tmp.path());
        start(&running, &session, &settings).await;
        let graph = session.peer().graph();
        graph
            .create_block(None, None, "Written by an assistant")
            .unwrap();
        graph.commit();
        session.peer().changed();
        running.stop_mcp().await;
        drop(session);
        // The aborted saver lets go of the store when it is next polled.
        let again = loop {
            let opened = Session::open(
                &tmp.path().join("graph"),
                quiddity_node::keyring::Keyring::new(tmp.path().join("keys")),
            );
            if let Ok(again) = opened {
                break again;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        };
        let found = again.peer().graph().roots().into_iter().any(|b| {
            again
                .peer()
                .graph()
                .text(b)
                .is_ok_and(|t| t == "Written by an assistant")
        });
        assert!(found);
    }

    #[test]
    fn keys_differ() {
        assert_ne!(new_key().unwrap(), new_key().unwrap());
    }
}
