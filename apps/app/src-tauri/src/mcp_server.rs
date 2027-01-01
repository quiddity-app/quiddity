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

use crate::companions::{Companion, Companions};
#[cfg(desktop)]
use crate::mcp_activity;
use crate::private_file;
use crate::session::Session;
use async_trait::async_trait;
#[cfg(desktop)]
use quiddity_node::mcp::Access;
use serde::{Deserialize, Serialize};
#[cfg(desktop)]
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{Mutex, MutexGuard};
#[cfg(desktop)]
use tokio::sync::{oneshot, watch};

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
    /// Read, add, and change pages' properties and names.
    EditProperties,
    /// Read, add, edit, rename and delete.
    Editable,
}

impl Mode {
    #[cfg(desktop)]
    fn access(self) -> Access {
        match self {
            Self::ReadOnly => Access::ReadOnly,
            Self::AddOnly => Access::AddOnly,
            Self::EditProperties => Access::EditProperties,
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

/// What serving takes, once it is decided. There is no "off" to pass: a server
/// that isn't wanted isn't started.
#[cfg(desktop)]
#[derive(Debug, PartialEq, Eq)]
struct Serve {
    port: u16,
    access: Access,
    key: String,
}

#[cfg(desktop)]
impl Settings {
    /// Whether to serve, and how. Without a key there is nothing to keep others
    /// out with, so it doesn't.
    fn decide(&self) -> Option<Serve> {
        let key = self.api_key.clone().filter(|_| self.enabled)?;
        Some(Serve {
            port: self.port,
            access: self.mode.access(),
            key,
        })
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

/// Whether a running server took a change of settings as it was.
#[cfg(desktop)]
#[derive(Debug, PartialEq)]
enum Retuned {
    Yes,
    No,
}

/// The settings, and the file they are kept in. Cloning shares them.
#[derive(Clone)]
pub struct Config(Arc<Inner>);

struct Inner {
    path: PathBuf,
    settings: Mutex<Settings>,
    /// What was wrong with the settings file when it was read, if anything.
    damaged: Mutex<Option<String>>,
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
        }))
    }

    /// Whether the settings file was unreadable when last looked at.
    pub async fn damaged(&self) -> bool {
        self.0.damaged.lock().await.is_some()
    }

    /// Refuses to go on if the settings file was damaged when it was read.
    ///
    /// The file is read again each time it is still damaged, so that fixing or
    /// deleting it is enough: Settings' *Try again* needs no restart.
    async fn intact(&self) -> Result<(), Error> {
        let mut damaged = self.0.damaged.lock().await;
        if damaged.is_some() {
            let (settings, now) = read_settings(&self.0.path);
            if now.is_none() {
                *self.lock().await = settings;
            }
            *damaged = now;
        }
        damaged
            .as_ref()
            .map_or(Ok(()), |what| Err(Error::Damaged(what.clone())))
    }

    async fn lock(&self) -> MutexGuard<'_, Settings> {
        self.0.settings.lock().await
    }

    /// The settings, with a key: one is made and kept if there is none, so
    /// that Settings always has one to show.
    pub async fn get(&self) -> Result<Settings, Error> {
        self.intact().await?;
        let mut settings = self.lock().await;
        self.ensure_key(&mut settings).await?;
        Ok(settings.clone())
    }

    /// Makes and keeps a key in `settings` if there is none. The caller holds
    /// the lock, so what is changed is what is current.
    async fn ensure_key(&self, settings: &mut Settings) -> Result<(), Error> {
        if settings.api_key.is_none() {
            let mut next = settings.clone();
            next.api_key = Some(new_key()?);
            self.write(&next).await?;
            *settings = next;
        }
        Ok(())
    }

    /// Changes what is chosen, keeping the key. A port of 0 is refused: it
    /// would pick one each time, and nothing could be told where to connect.
    pub async fn choose(&self, enabled: bool, port: u16, mode: Mode) -> Result<Settings, Error> {
        self.intact().await?;
        if port == 0 {
            return Err(Error::Port);
        }
        let mut settings = self.lock().await;
        self.ensure_key(&mut settings).await?;
        let next = Settings {
            enabled,
            port,
            mode,
            ..settings.clone()
        };
        self.change(&mut settings, next).await
    }

    /// Makes a new key, so that the old one stops working.
    pub async fn regenerate(&self) -> Result<Settings, Error> {
        self.intact().await?;
        let mut settings = self.lock().await;
        let next = Settings {
            api_key: Some(new_key()?),
            ..settings.clone()
        };
        self.change(&mut settings, next).await
    }

    /// Saves `next` and then adopts it, so a settings file that can't be
    /// written leaves what is running as it was.
    async fn change(&self, settings: &mut Settings, next: Settings) -> Result<Settings, Error> {
        self.write(&next).await?;
        settings.clone_from(&next);
        Ok(next)
    }

    async fn write(&self, settings: &Settings) -> Result<(), Error> {
        private_file::write(&self.0.path, &serde_json::to_vec_pretty(settings)?).await?;
        Ok(())
    }
}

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

/// A server that is running: how to stop it, and what it serves.
#[cfg(desktop)]
#[derive(Debug)]
struct Task {
    stop: oneshot::Sender<()>,
    ended: tauri::async_runtime::JoinHandle<()>,
    /// Saves what an assistant writes. The network saves too, but not when it
    /// is off (`QUIDDITY_NO_SYNC`) or couldn't start, and the server mustn't
    /// tell an assistant a write succeeded that nothing would keep.
    saver: quiddity_node::Saver,
    session: Session,
    /// The port and key it was started with, which it keeps until stopped.
    port: u16,
    key: String,
    /// What it allows, which can be changed while it runs.
    access: watch::Sender<Access>,
}

#[cfg(desktop)]
impl Task {
    /// Serves `session`'s graph on `listener`, which is on `serve`'s port.
    fn serve(session: &Session, listener: tokio::net::TcpListener, serve: Serve) -> Self {
        use quiddity_node::mcp::{self, Auth, Level};

        let Serve { port, access, key } = serve;
        let (access, level) = watch::channel(access);

        let (stop, stopped) = oneshot::channel::<()>();
        let peer = session.peer().clone();
        let saver = quiddity_node::save_on_change(peer.clone(), session.store().clone());
        let held = key.clone();
        let watch = {
            let (peer, dir, key) = (peer.clone(), session.store().dir().to_owned(), key.clone());
            mcp::Watch::new(move |call| mcp_activity::record(&dir, peer.graph(), &key, call))
        };
        let ended = tauri::async_runtime::spawn(async move {
            let stopped = async {
                let _ = stopped.await;
            };
            // One graph, so its name is never asked for: any path reaches it.
            let graphs = vec![(String::new(), peer)];
            let auth = Auth::Key(key);
            let level = Level::Changing(level);
            let served =
                mcp::serve_http(graphs, level, listener, vec![], auth, Some(watch), stopped);
            if let Err(e) = served.await {
                tracing::error!(error = %e, "the MCP server stopped");
            }
        });
        Self {
            stop,
            ended,
            saver,
            session: session.clone(),
            port,
            key: held,
            access,
        }
    }

    /// Stops the server, waits for its connections to finish, and saves what
    /// they wrote.
    async fn stop(self) {
        // A server that has already ended has nothing to stop.
        let _ = self.stop.send(());
        drop(self.ended.await);
        self.saver.stop().await;
        if let Err(e) = self.session.save().await {
            tracing::warn!(error = %e, "couldn't save what the MCP server wrote");
        }
    }
}

/// What Settings shows of the server: what is chosen, and where it stands.
#[derive(Debug, Serialize)]
pub struct View {
    #[serde(flatten)]
    settings: Settings,
    status: Status,
}

/// The MCP server: its settings, and what is running of it.
pub struct Server {
    config: Config,
    #[cfg(desktop)]
    task: Mutex<Option<Task>>,
    status: Mutex<Status>,
}

impl Server {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            #[cfg(desktop)]
            task: Mutex::default(),
            status: Mutex::default(),
        }
    }

    async fn status(&self) -> Status {
        self.lock_status().await.clone()
    }

    async fn view(&self) -> Result<View, Error> {
        Ok(View {
            settings: self.config.get().await?,
            status: self.status().await,
        })
    }

    /// The settings and status, starting the server if it should be running.
    ///
    /// Settings that couldn't be read or kept when the graph opened left it
    /// unstarted (a damaged file, or a key that couldn't be written): once they
    /// can be (this is Settings' *Try again*), what they say is started. A
    /// server that is on and not running, and hasn't failed, is that case.
    ///
    /// `open` finds the graph that is open, if one is. It is asked only once no
    /// other change is under way, since that may be to another graph.
    pub async fn look(
        &self,
        companions: &Companions,
        open: impl Fn() -> Option<Session>,
    ) -> Result<View, Error> {
        let change = companions.change().await;
        let was_damaged = self.config.damaged().await;
        let view = self.view().await?;
        if was_damaged || (view.settings.enabled && view.status == Status::Off) {
            change.restart(self, open().as_ref()).await;
            return self.view().await;
        }
        Ok(view)
    }

    /// Changes the settings with `make` and has the server follow them. A
    /// change of what it allows is made while it runs, and connected clients
    /// are told; any other restarts it, which ends the connections it had.
    /// `open` is as for [`Server::look`].
    pub async fn change(
        &self,
        companions: &Companions,
        open: impl Fn() -> Option<Session>,
        make: impl AsyncFnOnce(&Config) -> Result<Settings, Error>,
    ) -> Result<View, Error> {
        let change = companions.change().await;
        make(&self.config).await?;
        // A phone serves nothing, so has no running server to keep.
        #[cfg(desktop)]
        if self.retune().await == Retuned::Yes {
            return self.view().await;
        }
        change.restart(self, open().as_ref()).await;
        self.view().await
    }

    /// Gives a running server the access the settings now say, if that is all
    /// that can differ from how it was started.
    #[cfg(desktop)]
    async fn retune(&self) -> Retuned {
        let Some(serve) = self.config.get().await.ok().and_then(|s| s.decide()) else {
            return Retuned::No;
        };
        match &*self.task.lock().await {
            Some(task) if (task.port, &task.key) == (serve.port, &serve.key) => {
                task.access.send_if_modified(|access| {
                    let before = std::mem::replace(access, serve.access);
                    before != serve.access
                });
                Retuned::Yes
            }
            _ => Retuned::No,
        }
    }

    async fn lock_status(&self) -> MutexGuard<'_, Status> {
        self.status.lock().await
    }

    /// Serves `session`'s graph, and says where that got to. It is on loopback
    /// only: the key is sent in the clear, and so is no defence against
    /// anything but other programs on this machine and web pages (which the
    /// node's `Host` check also turns away).
    #[cfg(desktop)]
    async fn serve(&self, session: &Session, serve: Serve) {
        let port = serve.port;
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let status = match tokio::net::TcpListener::bind(address).await {
            Ok(listener) => {
                let task = Task::serve(session, listener, serve);
                *self.task.lock().await = Some(task);
                Status::Listening { port }
            }
            Err(e) => {
                tracing::warn!(error = %e, %address, "the MCP server couldn't listen");
                Status::Failed {
                    message: format!("couldn't listen on {address}: {e}"),
                }
            }
        };
        *self.lock_status().await = status;
    }
}

#[async_trait]
impl Companion for Server {
    #[cfg(desktop)]
    async fn start<'a>(&'a self, session: &'a Session) {
        match self.config.get().await {
            Ok(settings) => {
                if let Some(serve) = settings.decide() {
                    self.serve(session, serve).await;
                }
            }
            // Settings that can't be read or made leave the server off.
            Err(e) => tracing::warn!(error = %e, "not serving MCP"),
        }
    }

    /// Phones are not a place to serve an assistant from.
    #[cfg(not(desktop))]
    async fn start<'a>(&'a self, _: &'a Session) {}

    async fn stop(&self) {
        #[cfg(desktop)]
        {
            let task = self.task.lock().await.take();
            if let Some(task) = task {
                task.stop().await;
            }
        }
        *self.lock_status().await = Status::Off;
    }
}

#[cfg(test)]
mod tests {
    #[cfg(desktop)]
    use std::net::Ipv4Addr;
    #[cfg(desktop)]
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;

    #[tokio::test]
    async fn a_new_graph_dir_has_the_server_off_and_a_key_once_asked() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::load(dir.path());
        assert_eq!(*config.lock().await, Settings::default());
        let first = config.get().await.unwrap();
        assert!(!first.enabled);
        assert_eq!(first.api_key.as_ref().map(String::len), Some(64));
        // Asking again doesn't change it, and a new load finds it.
        assert_eq!(config.get().await.unwrap(), first);
        assert_eq!(Config::load(dir.path()).get().await.unwrap(), first);
    }

    #[tokio::test]
    async fn choosing_keeps_the_key_and_regenerating_changes_only_it() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::load(dir.path());
        let key = config.get().await.unwrap().api_key;
        let chosen = config.choose(true, 9000, Mode::Editable).await.unwrap();
        assert_eq!(
            chosen,
            Settings {
                enabled: true,
                port: 9000,
                mode: Mode::Editable,
                api_key: key.clone()
            }
        );
        let regenerated = config.regenerate().await.unwrap();
        assert_ne!(regenerated.api_key, key);
        assert_eq!(
            Settings {
                api_key: key,
                ..regenerated
            },
            chosen
        );
        assert_eq!(Config::load(dir.path()).get().await.unwrap().port, 9000);
    }

    #[tokio::test]
    async fn port_zero_is_refused_and_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let config = Config::load(dir.path());
        let before = config.get().await.unwrap();
        assert!(matches!(
            config.choose(true, 0, Mode::ReadOnly).await,
            Err(Error::Port)
        ));
        assert_eq!(config.get().await.unwrap(), before);
    }

    #[tokio::test]
    async fn a_damaged_file_leaves_the_server_off_and_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mcp-server.json");
        std::fs::write(&file, b"{\"enabled\": tru").unwrap();
        let config = Config::load(dir.path());
        assert_eq!(*config.lock().await, Settings::default());
        assert!(matches!(config.get().await, Err(Error::Damaged(_))));
        assert!(matches!(
            config.choose(true, 9000, Mode::Editable).await,
            Err(Error::Damaged(_))
        ));
        assert!(matches!(config.regenerate().await, Err(Error::Damaged(_))));
        assert_eq!(std::fs::read(&file).unwrap(), b"{\"enabled\": tru");
        // Mended, it is read again without the app restarting.
        std::fs::write(&file, b"{\"port\": 9100}").unwrap();
        assert_eq!(config.get().await.unwrap().port, 9100);
        assert!(!config.damaged().await);
    }

    #[tokio::test]
    async fn a_file_asking_for_port_zero_is_damaged() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("mcp-server.json"), b"{\"port\": 0}").unwrap();
        let config = Config::load(dir.path());
        assert!(config.damaged().await);
        assert!(matches!(config.get().await, Err(Error::Damaged(_))));
    }

    #[tokio::test]
    async fn a_file_missing_fields_takes_their_defaults() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("mcp-server.json"), b"{\"enabled\": true}").unwrap();
        let settings = Config::load(dir.path()).get().await.unwrap();
        assert!(settings.enabled);
        assert_eq!(
            (settings.port, settings.mode),
            (DEFAULT_PORT, Mode::ReadOnly)
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_file_is_only_the_users() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        Config::load(dir.path()).get().await.unwrap();
        let mode = std::fs::metadata(dir.path().join("mcp-server.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    /// A graph on disk in `dir`, opened.
    #[cfg(desktop)]
    async fn session(dir: &Path) -> Session {
        Session::open(
            &dir.join("graph"),
            quiddity_node::keyring::Keyring::new(dir.join("keys")),
        )
        .await
        .unwrap()
    }

    /// The status line of a POST to the server, with `authorization` if given.
    #[cfg(desktop)]
    async fn status_of(port: u16, authorization: Option<&str>) -> String {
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

    /// A server with `settings`, kept in `dir`.
    #[cfg(desktop)]
    async fn server(dir: &Path, settings: &Settings) -> Server {
        let config = Config::load(dir);
        config.write(settings).await.unwrap();
        Server::new(Config::load(dir))
    }

    /// A port nothing is listening on.
    #[cfg(desktop)]
    fn free_port() -> u16 {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        free.local_addr().unwrap().port()
    }

    #[cfg(desktop)]
    #[test]
    fn it_serves_only_if_turned_on_and_with_a_key() {
        let on = Settings {
            enabled: true,
            port: 9000,
            mode: Mode::AddOnly,
            api_key: Some("sesame".to_owned()),
        };
        assert_eq!(
            on.decide(),
            Some(Serve {
                port: 9000,
                access: Access::AddOnly,
                key: "sesame".to_owned(),
            })
        );
        let off = Settings {
            enabled: false,
            ..on.clone()
        };
        assert_eq!(off.decide(), None);
        let keyless = Settings {
            api_key: None,
            ..on
        };
        assert_eq!(keyless.decide(), None);
    }

    #[cfg(desktop)]
    #[tokio::test]
    async fn the_server_runs_only_when_turned_on_and_wants_its_key() {
        let (tmp, tmp2) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let port = free_port();
        let mut settings = Settings {
            api_key: Some("sesame".to_owned()),
            port,
            ..Settings::default()
        };
        // Off by default: nothing listens.
        let off = server(tmp.path(), &settings).await;
        off.start(&session(tmp.path()).await).await;
        assert_eq!(off.status().await, Status::Off);
        assert!(
            tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port))
                .await
                .is_err()
        );

        settings.enabled = true;
        let on = server(tmp.path(), &settings).await;
        on.start(&session(tmp.path()).await).await;
        assert_eq!(on.status().await, Status::Listening { port });
        assert!(status_of(port, None).await.contains("401"));
        assert!(status_of(port, Some("Bearer wrong")).await.contains("401"));
        assert!(status_of(port, Some("Bearer sesame")).await.contains("200"));

        // A second server on the same port says why it couldn't.
        let other = server(tmp2.path(), &settings).await;
        other.start(&session(tmp2.path()).await).await;
        assert!(matches!(other.status().await, Status::Failed { .. }));
        other.stop().await;
        assert_eq!(other.status().await, Status::Off);

        on.stop().await;
        assert_eq!(on.status().await, Status::Off);
        assert!(
            tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port))
                .await
                .is_err()
        );
    }

    #[cfg(desktop)]
    #[tokio::test]
    async fn damaged_settings_serve_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("mcp-server.json"), b"{\"enabled\": tru").unwrap();
        let server = Server::new(Config::load(tmp.path()));
        server.start(&session(tmp.path()).await).await;
        assert_eq!(server.status().await, Status::Off);
    }

    /// What Settings does, over a graph that is open: each change takes hold at
    /// once.
    #[cfg(desktop)]
    #[tokio::test]
    async fn a_change_of_settings_restarts_the_server() {
        let tmp = tempfile::tempdir().unwrap();
        let session = session(tmp.path()).await;
        let open = || Some(session.clone());
        let server = Server::new(Config::load(tmp.path()));
        let companions = Companions::new(vec![], vec![]);
        let port = free_port();
        let turn_on = async |config: &Config| config.choose(true, port, Mode::ReadOnly).await;
        let key = |view: &View| format!("Bearer {}", view.settings.api_key.as_ref().unwrap());

        let on = server.change(&companions, open, turn_on).await.unwrap();
        assert_eq!(on.status, Status::Listening { port });
        assert!(status_of(port, Some(&key(&on))).await.contains("200"));

        let renewed = server.change(&companions, open, async |config: &Config| {
            config.regenerate().await
        });
        let renewed = renewed.await.unwrap();
        assert!(status_of(port, Some(&key(&on))).await.contains("401"));
        assert!(status_of(port, Some(&key(&renewed))).await.contains("200"));

        // One that is refused leaves the server as it was.
        let no_port = async |config: &Config| config.choose(true, 0, Mode::ReadOnly).await;
        let refused = server.change(&companions, open, no_port).await;
        assert!(matches!(refused, Err(Error::Port)));
        assert_eq!(server.status().await, Status::Listening { port });

        let turn_off = async |config: &Config| config.choose(false, port, Mode::ReadOnly).await;
        let off = server.change(&companions, open, turn_off).await.unwrap();
        assert_eq!(off.status, Status::Off);
    }

    /// Reads `stream` until it says `wanted`.
    #[cfg(desktop)]
    async fn hear(stream: &mut tokio::net::TcpStream, wanted: &str) {
        let (mut heard, mut some) = (String::new(), [0; 1024]);
        let listening = async {
            while !heard.contains(wanted) {
                let read = stream.read(&mut some).await.unwrap();
                assert_ne!(read, 0, "closed after {heard}");
                heard.push_str(&String::from_utf8_lossy(&some[..read]));
            }
        };
        let listened = tokio::time::timeout(std::time::Duration::from_secs(10), listening).await;
        assert!(listened.is_ok(), "no {wanted} in {heard}");
    }

    /// A client that is connected stays so over a change of what it may do,
    /// and is held to the new level at once.
    #[cfg(desktop)]
    #[tokio::test]
    async fn a_change_of_mode_keeps_the_connections() {
        let tmp = tempfile::tempdir().unwrap();
        let session = session(tmp.path()).await;
        let open = || Some(session.clone());
        let server = Server::new(Config::load(tmp.path()));
        let companions = Companions::new(vec![], vec![]);
        let port = free_port();
        let choose = async |mode: Mode| {
            let make = async |config: &Config| config.choose(true, port, mode).await;
            server.change(&companions, open, make).await.unwrap()
        };

        let key = choose(Mode::ReadOnly).await.settings.api_key.unwrap();
        let initialise = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#;
        let reply = post(port, &key, "", initialise).await;
        assert!(reply.contains(r#""listChanged":true"#), "{reply}");
        let id = reply
            .lines()
            .find_map(|line| line.strip_prefix("mcp-session-id: "))
            .unwrap();
        let id = format!("Mcp-Session-Id: {id}\r\n");
        let initialised = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        post(port, &key, &id, initialised).await;
        let mut events = tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap();
        let listen = format!(
            "GET /mcp HTTP/1.1\r\nHost: localhost:{port}\r\nAuthorization: Bearer {key}\r\n\
             {id}Accept: text/event-stream\r\n\r\n"
        );
        events.write_all(listen.as_bytes()).await.unwrap();

        let list = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;
        for (mode, offers_add) in [(Mode::AddOnly, true), (Mode::ReadOnly, false)] {
            assert_eq!(choose(mode).await.status, Status::Listening { port });
            let listed = post(port, &key, &id, list).await;
            assert_eq!(listed.contains(r#""name":"add""#), offers_add, "{listed}");
            hear(&mut events, "notifications/tools/list_changed").await;
        }
        server.stop().await;
    }

    /// Opening Settings starts a server that ought to be running, and leaves
    /// alone one that is, or that ought not to be.
    #[cfg(desktop)]
    #[tokio::test]
    async fn looking_at_settings_starts_what_could_not_start_before() {
        let tmp = tempfile::tempdir().unwrap();
        let session = session(tmp.path()).await;
        let open = || Some(session.clone());
        let unasked = || -> Option<Session> { panic!("nothing to restart") };
        let companions = Companions::new(vec![], vec![]);
        let file = tmp.path().join("mcp-server.json");
        std::fs::write(&file, b"{\"enabled\": tru").unwrap();
        let server = Server::new(Config::load(tmp.path()));
        let damaged = server.look(&companions, unasked).await;
        assert!(matches!(damaged, Err(Error::Damaged(_))));

        let port = free_port();
        let mended = format!("{{\"enabled\": true, \"port\": {port}}}");
        std::fs::write(&file, mended).unwrap();
        // With no graph open there is nothing to serve yet.
        let waiting = server.look(&companions, || None).await.unwrap();
        assert_eq!(waiting.status, Status::Off);
        let on = server.look(&companions, open).await.unwrap();
        assert_eq!(on.status, Status::Listening { port });
        server.look(&companions, unasked).await.unwrap();

        let turn_off = async |config: &Config| config.choose(false, port, Mode::ReadOnly).await;
        server.change(&companions, open, turn_off).await.unwrap();
        server.look(&companions, unasked).await.unwrap();
    }

    /// The UI reads these words (`lib/mcp-server.ts`), so they are pinned.
    #[test]
    fn the_ui_is_told_modes_status_and_errors_in_its_own_words() {
        use serde_json::json;
        let modes = [
            Mode::ReadOnly,
            Mode::AddOnly,
            Mode::EditProperties,
            Mode::Editable,
        ];
        assert_eq!(
            serde_json::to_value(modes).unwrap(),
            json!(["read-only", "add-only", "edit-properties", "editable"])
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

    #[tokio::test]
    async fn settings_that_cannot_be_kept_are_an_error_and_not_adopted() {
        let dir = tempfile::tempdir().unwrap();
        // A directory where the file is written aside, so that keeping fails.
        std::fs::create_dir(dir.path().join("mcp-server.json.new")).unwrap();
        let config = Config::load(dir.path());
        assert!(matches!(config.get().await, Err(Error::Io(_))));
        assert_eq!(*config.lock().await, Settings::default());
    }

    /// What a server wrote is saved when it stops, with the network off.
    #[cfg(desktop)]
    #[tokio::test]
    async fn what_the_server_wrote_is_saved_when_it_stops() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = Settings {
            enabled: true,
            api_key: Some("k".to_owned()),
            port: free_port(),
            ..Settings::default()
        };
        let server = server(tmp.path(), &settings).await;
        let session = session(tmp.path()).await;
        server.start(&session).await;
        let graph = session.peer().graph();
        graph
            .create_block(None, None, "Written by an assistant")
            .unwrap();
        graph.commit();
        session.peer().changed();
        server.stop().await;
        drop(session);
        // The server lets go of the store when its connections have.
        let again = loop {
            let dir = tmp.path().join("graph");
            let keys = quiddity_node::keyring::Keyring::new(tmp.path().join("keys"));
            if let Ok(again) = Session::open(&dir, keys).await {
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

    #[cfg(desktop)]
    #[tokio::test]
    async fn what_an_assistant_calls_is_logged_without_its_key() {
        let dir = tempfile::tempdir().unwrap();
        let session = session(dir.path()).await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let serve = Serve {
            port,
            access: Access::AddOnly,
            key: "sesame".to_owned(),
        };
        let task = Task::serve(&session, listener, serve);
        let initialise = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#;
        let reply = post(port, "sesame", "", initialise).await;
        let id = reply
            .lines()
            .find_map(|line| line.strip_prefix("mcp-session-id: "))
            .unwrap();
        let id = format!("Mcp-Session-Id: {id}\r\n");
        let initialised = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        post(port, "sesame", &id, initialised).await;
        let append = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"add","arguments":{"op":"journal","text":"my key is sesame"}}}"#;
        post(port, "sesame", &id, append).await;
        task.stop().await;

        let logged = mcp_activity::read(session.store().dir());
        assert_eq!(logged.len(), 1, "{logged:?}");
        assert_eq!(logged[0]["tool"], "add journal");
        assert_eq!(logged[0]["arguments"]["text"], "my key is [API key]");
        assert!(logged[0]["contents"]["total"].as_u64().unwrap() > 0);
        assert!(!serde_json::to_string(&logged).unwrap().contains("sesame"));
    }

    /// What the server answers to `body`.
    #[cfg(desktop)]
    async fn post(port: u16, key: &str, headers: &str, body: &str) -> String {
        let mut stream = tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap();
        let request = format!(
            "POST /mcp HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\n\
             Authorization: Bearer {key}\r\n{headers}\
             Content-Type: application/json\r\nAccept: application/json, text/event-stream\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).await.unwrap();
        reply
    }
}
