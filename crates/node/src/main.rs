//! `quiddity-node`: a bare-bones command line for a graph on disk, and the
//! headless sync node.

use std::borrow::Borrow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context as _;
use clap::{Parser, Subcommand};
use clap_verbosity_flag::{Verbosity, WarnLevel};
use iroh::{Endpoint, EndpointAddr, EndpointId};
use quiddity_core::files::{
    ImportedDir, MANIFEST, decode_page_names, discard_export, export_dir, import_dir_dated,
};
use quiddity_core::logseq_files::linked_files;
use quiddity_core::outline::PageTimes;
use quiddity_core::{AvailabilityTier, Changes, DeviceId, Graph, IdError, Index, merge_duplicates};
use quiddity_node::blobs::{Blobs, Exported, assets_of};
use quiddity_node::debug_http;
use quiddity_node::gc;
use quiddity_node::keyring::Keyring;
use quiddity_node::logseq::{Attached, attach_from};
use quiddity_node::mcp::{self, Access};
use quiddity_node::picks::Picks;
use quiddity_node::rejoin;
use quiddity_node::store::Store;
use quiddity_node::{
    Allowed, NetError, Peer, StoreError, allow_device, read_device, written_device,
};
use tracing::{debug, error, info, warn};

#[derive(Parser, Debug)]
#[command(version, about)]
struct Cli {
    /// The graph: a directory, which holds `graph.quiddity`, or the file
    /// itself (a path that ends in `.quiddity`, or that is a file already).
    /// `serve` takes this more than once, to serve several graphs from one
    /// process; each is known by the name of its directory (or, for a file,
    /// of its directory too), which must differ. Every other command takes one.
    #[arg(long, short, default_value = ".")]
    graph: Vec<PathBuf>,
    /// Where this device keeps its key, which is not in any graph: copying a
    /// graph doesn't copy the device. By default, the platform's directory
    /// for configuration, such as `~/.config/quiddity`.
    #[arg(long, env = "QUIDDITY_CONFIG_DIR", value_name = "DIR")]
    config_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
    #[command(flatten)]
    verbosity: Verbosity<WarnLevel>,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Create a graph. With --blank, an empty replica to sync an existing
    /// graph into.
    Init {
        #[arg(long)]
        blank: bool,
    },
    /// Import a directory of Markdown: a Quiddity export or a Logseq graph.
    Import {
        dir: PathBuf,
        /// A file saying when each page was made and last changed, one per
        /// line: seconds since the epoch made, the same for last changed, and
        /// the page's path in `dir`, separated by tabs (see
        /// `scripts/git-times.mjs`). Pages it doesn't name are dated now.
        #[arg(long)]
        times: Option<PathBuf>,
        /// Say what would be added and what would be left, and change nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Bring in the files of a Logseq graph whose pages were imported before
    /// the import did so: keep those in DIR/assets that the graph's blocks
    /// link to, and change the links so that they show them. Doing it again
    /// does only what is left to do. The node must not be serving: this saves
    /// the graph it loaded, over what a serving node has saved since.
    ImportFiles {
        /// The Logseq graph's directory.
        dir: PathBuf,
        /// Say which files would be brought in, and change nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// A one-off repair for a Logseq graph imported before the import decoded
    /// percent-encoded file names: rename the entities called `What%3F` to
    /// `What?`, and give a name that has become a namespace (`Places%2FWales`)
    /// the `parent` the import would have. The node must not be serving:
    /// this saves the graph it loaded, over what a serving node has saved since.
    DecodeNames {
        /// Say what would be renamed, and change nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Export the graph as a directory of Markdown.
    Export { dir: PathBuf },
    /// Write the graph's content to a file, without its sync metadata (who
    /// edited it and when, and its devices): what a static site publishes.
    /// The graph's own file also holds this device's endpoint key, so it must
    /// never be published.
    Snapshot { file: PathBuf },
    /// Write the name of every entity, one a line, to a file: the pages a
    /// static site addresses by name. Fails, naming them, if two entities
    /// share a name or one can't be a path segment.
    Names { file: PathBuf },
    /// Delete the files that nothing in the graph refers to any more. A file
    /// goes only after it has gone unreferenced for the grace period, and
    /// only once every active device has stored a version of the graph from
    /// after the reference went; the first run only notes what is unreferenced.
    /// The node must not be serving: this saves the graph it loaded, over what
    /// a serving node has saved since.
    Gc {
        /// Say what would be deleted, and change nothing.
        #[arg(long)]
        dry_run: bool,
        /// How many days a file must have gone unreferenced.
        #[arg(long, default_value_t = 30)]
        grace_days: u32,
    },
    /// Let a device connect to every device holding this graph, by listing
    /// it in the graph. The device's ID is what `id` prints on it.
    Allow {
        #[arg(value_parser = read_device)]
        device: EndpointId,
    },
    /// Remove a device from the graph, so that no device with this edit lets it
    /// connect until it is allowed again. It keeps what it already has. `devices`
    /// lists them.
    Remove {
        #[arg(value_parser = read_device)]
        device: EndpointId,
    },
    /// Print this device's ID, for `allow`.
    Id,
    /// Print the graph's ID. A graph made before graphs had IDs is given one
    /// first: do that on one device and let it sync, since two that each make
    /// one will not agree.
    Identify,
    /// List the devices holding this graph, latest first, with when each
    /// last saved it (as far as this device has heard).
    Devices,
    /// Serve the graph to other devices until interrupted.
    Serve {
        /// A device allowed to connect: `ID` for every graph served, or
        /// `NAME=ID` for the graph called NAME only. Repeat for more.
        #[arg(long, value_name = "[NAME=]ID", value_parser = read_grant)]
        allow: Vec<Grant>,
        /// Allow any device to connect. Each one that does is listed in the
        /// graph, as with `allow`, so it may go on connecting without this.
        #[arg(long, conflicts_with = "allow")]
        allow_any: bool,
        /// Write the graph as Markdown to this directory, replacing what is
        /// there, whenever the process receives SIGUSR1: for a backup to take
        /// while the node runs.
        #[arg(long, value_name = "DIR")]
        export: Option<PathBuf>,
        /// Answer `GET /status` on this address with JSON: this node's sync
        /// state, who is connected and the devices the graph lists. It has no
        /// authentication, so bind it to loopback or somewhere only a trusted
        /// proxy reaches.
        #[arg(long, value_name = "ADDR")]
        debug_http: Option<SocketAddr>,
        #[command(flatten)]
        net: Net,
    },
    /// Serve the graph to other devices, as `serve` does, and to an MCP
    /// client over standard input and output: the node is the server of an
    /// assistant that can read the graph and add to it. Standard output is
    /// the protocol and nothing else, so what `serve` prints is logged
    /// instead (see `-v`). Ends when the client closes its end.
    ///
    /// With `--http ADDR` it serves streamable HTTP on `ADDR` instead, and
    /// ends on Ctrl-C or SIGTERM.
    ///
    /// With several `--graph`s each is served at `/NAME` over HTTP, and every
    /// tool takes a `graph` argument over standard input and output.
    Mcp {
        /// A device allowed to connect: `ID` for every graph served, or
        /// `NAME=ID` for the graph called NAME only. Repeat for more.
        #[arg(long, value_name = "[NAME=]ID", value_parser = read_grant)]
        allow: Vec<Grant>,
        /// Allow any device to connect. Each one that does is listed in the
        /// graph, as with `allow`, so it may go on connecting without this.
        #[arg(long, conflicts_with = "allow")]
        allow_any: bool,
        #[command(flatten)]
        may: May,
        /// Serve MCP over streamable HTTP on this address rather than over
        /// standard input and output. There is no authentication: use a
        /// loopback address (`127.0.0.1:8080`) or put a proxy in front.
        #[arg(long, value_name = "ADDR")]
        http: Option<SocketAddr>,
        /// A `Host` (a name, or `name:port`) an HTTP request may use besides
        /// loopback, for when a proxy or another machine reaches the server.
        #[arg(long, value_name = "HOST", requires = "http")]
        allow_host: Vec<String>,
        #[command(flatten)]
        net: Net,
    },
    /// Sync with another device until neither has anything more to send.
    Sync {
        #[arg(value_parser = read_device)]
        peer: EndpointId,
        /// The peer's address, if it can't be found by its ID.
        #[arg(long)]
        addr: Option<SocketAddr>,
        #[command(flatten)]
        net: Net,
    },
    /// Start again from another device's graph, keeping this device's edits:
    /// for a device that is refused because it is behind the history the others
    /// have kept. What it changed that they never received is made again on top
    /// of theirs, and is sent when it next syncs. The node must not be serving.
    Rejoin {
        /// The device to start again from.
        #[arg(value_parser = read_device)]
        peer: EndpointId,
        /// Where to write the graph as it is now, as Markdown, before it is
        /// replaced: a new or empty directory.
        copy: PathBuf,
        /// The peer's address, if it can't be found by its ID.
        #[arg(long)]
        addr: Option<SocketAddr>,
        #[command(flatten)]
        net: Net,
    },
}

/// What an assistant may do beyond reading and adding, which is all it can by
/// default, since a mistake syncs to every device.
#[derive(clap::Args, Debug)]
struct May {
    /// Let the assistant change pages' properties and rename pages, as well
    /// as read and add. The rest of a page stays as it is.
    #[arg(long)]
    edit_properties: bool,
    /// Let the assistant edit and delete as well as read and add: change
    /// a block or a property, add under a block, delete one, rename or delete
    /// a page. By default it can only add, since a mistake syncs to every
    /// device.
    #[arg(long, conflicts_with = "edit_properties")]
    editable: bool,
}

impl May {
    fn access(&self) -> Access {
        if self.editable {
            Access::Editable
        } else if self.edit_properties {
            Access::EditProperties
        } else {
            Access::AddOnly
        }
    }
}

#[derive(clap::Args, Debug)]
struct Net {
    /// Listen on this address only, without relays or address lookup:
    /// for a local network, or testing.
    #[arg(long)]
    local: Option<SocketAddr>,
}

/// An error from the network, for `?` in `anyhow` code.
fn net<T>(result: Result<T, NetError>) -> anyhow::Result<T> {
    result.map_err(anyhow::Error::from_boxed)
}

impl Net {
    async fn endpoint(&self, store: &Store) -> anyhow::Result<Endpoint> {
        net(quiddity_node::bind(store.key()?, self.local).await)
    }
}

fn main() -> ExitCode {
    let args = Cli::parse();
    // What a command reports goes to stdout; the log is for diagnosis, so it
    // goes to stderr, and `-v` and `-q` set how much of it there is.
    tracing_subscriber::fmt()
        .with_max_level(args.verbosity)
        .with_writer(std::io::stderr)
        .init();
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("quiddity-node: {e}");
            return ExitCode::FAILURE;
        }
    };
    let code = match runtime.block_on(run(args)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            // The command's result, which `-q` must not hide.
            eprintln!("quiddity-node: {e:#}");
            ExitCode::FAILURE
        }
    };
    // Not dropped, which waits for every blocking task: `mcp` may be stopped
    // by a signal with a read of standard input pending, which would never
    // finish. Whatever a command was doing is done by now.
    runtime.shutdown_background();
    code
}

/// `dir` with `suffix` added to its name: the places an export is written
/// and the old one set aside while it is swapped in.
fn beside(dir: &Path, suffix: &str) -> PathBuf {
    let mut name = dir.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Refuses `path` if it has files in it and is not an earlier export (it has
/// no `quiddity.json`): they are somebody's, and `--export ~/Documents` must
/// not empty `~/Documents`. Nothing there, or nothing at all, is fine.
fn check_replaceable(path: &Path) -> anyhow::Result<()> {
    match std::fs::read_dir(path) {
        Ok(mut entries) => {
            if entries.next().is_some() && !path.join(MANIFEST).is_file() {
                anyhow::bail!(
                    "{} is not empty and is not an earlier export (it has no {MANIFEST}), so it is left alone",
                    path.display()
                );
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Replaces `dir` with an export of the graph, files included. It is written
/// beside `dir`, then the old one is moved aside and the new one moved in, so
/// that `dir` is never half-written and a complete export is on disk at every
/// moment. After a crash between the two moves it is `dir.old`, and the next
/// export puts it back before doing anything else.
///
/// Refuses a `dir` that has files in it and isn't an earlier export. `dir.new`
/// and `dir.old` are ours, and are only taken away if they are exports too.
async fn export_replacing(peer: &Peer, blobs: &Blobs, dir: &Path) -> anyhow::Result<usize> {
    let (staging, old) = (beside(dir, ".new"), beside(dir, ".old"));
    // Check everything this will remove before removing any of it.
    for path in [dir, &staging, &old] {
        check_replaceable(path)?;
    }
    restore_interrupted(dir, &old)?;
    for path in [&staging, &old] {
        if path.exists() {
            tokio::fs::remove_dir_all(path).await?;
        }
    }
    let written = {
        let (peer, staging) = (peer.clone(), staging.clone());
        // Off the async threads, which are serving meanwhile.
        tokio::task::spawn_blocking(move || export_dir(peer.graph(), &staging)).await??
    };
    if let Err(e) = export_assets_if_any(blobs, peer, &staging).await {
        discard_export(&staging, false);
        return Err(e);
    }
    swap_in(&staging, dir, &old)?;
    Ok(written)
}

/// `old` with no `dir` is the only export there is, left by a swap that was
/// interrupted: puts it back, since it must outlive anything that goes wrong
/// from here on.
fn restore_interrupted(dir: &Path, old: &Path) -> std::io::Result<()> {
    if !dir.exists() && old.exists() {
        std::fs::rename(old, dir)?;
    }
    Ok(())
}

/// Puts `staging` at `dir`, keeping what was there at `old` until it is done.
/// If the second move fails, the first is undone, so `dir` is not left empty.
/// Once `staging` is in, failing to remove `old` is only logged: the export is
/// complete, and the next one clears it.
fn swap_in(staging: &Path, dir: &Path, old: &Path) -> anyhow::Result<()> {
    let replaced = dir.exists();
    if replaced {
        std::fs::rename(dir, old)?;
    }
    if let Err(e) = std::fs::rename(staging, dir) {
        if replaced && let Err(undo) = std::fs::rename(old, dir) {
            warn!(error = %undo, "couldn't put the earlier export back at {}", dir.display());
        }
        return Err(e.into());
    }
    if replaced && let Err(error) = std::fs::remove_dir_all(old) {
        warn!(%error, "exported, but couldn't remove {}", old.display());
    }
    Ok(())
}

/// Writes the files of the graph's binaries into an export of it, if it has any.
async fn export_assets_if_any<G>(
    blobs: &Blobs,
    graph: &G,
    dir: &Path,
) -> anyhow::Result<Option<Exported>>
where
    G: Borrow<Graph> + Clone + Send + 'static,
{
    if assets_of(graph).await?.is_empty() {
        return Ok(None);
    }
    Ok(Some(blobs.export_assets(graph, dir).await?))
}

/// As [`export_assets_if_any`], opening the blob store for the length of the
/// call: for a command, which has no node holding it.
async fn export_files(
    store: &Store,
    graph: &Arc<Graph>,
    dir: &Path,
) -> anyhow::Result<Option<Exported>> {
    if assets_of(graph).await?.is_empty() {
        return Ok(None);
    }
    let blobs = Blobs::open(store.dir())?;
    let files = export_assets_if_any(&blobs, graph, dir).await;
    blobs.shutdown().await?;
    files
}

#[cfg(unix)]
use tokio::signal::unix::{Signal, SignalKind, signal};

/// What ends `serve`: Ctrl-C. With `--export`, SIGUSR1 meanwhile writes an
/// export of each graph that has one and says so on stdout, which is how a
/// caller that sent the signal knows the exports are complete.
///
/// It is made before `serve` says `serving`, not when `serve` starts waiting:
/// a caller sends SIGUSR1 as soon as it has read that line, and a signal that
/// arrives before there is a handler for it kills the process.
#[cfg(unix)]
struct Stop {
    usr1: Signal,
}

#[cfg(unix)]
impl Stop {
    fn listen() -> std::io::Result<Self> {
        Ok(Self {
            usr1: signal(SignalKind::user_defined1())?,
        })
    }

    async fn wait(mut self, nodes: &[Node]) -> anyhow::Result<()> {
        loop {
            tokio::select! {
                result = tokio::signal::ctrl_c() => return Ok(result?),
                _ = self.usr1.recv() => {
                    if nodes.iter().all(|node| node.export.is_none()) {
                        warn!("SIGUSR1 ignored: serve was not given --export");
                    }
                    for node in nodes {
                        node.export().await;
                    }
                }
            }
        }
    }
}

#[cfg(not(unix))]
struct Stop;

#[cfg(not(unix))]
impl Stop {
    fn listen() -> std::io::Result<Self> {
        Ok(Self)
    }

    async fn wait(self, _nodes: &[Node]) -> anyhow::Result<()> {
        Ok(tokio::signal::ctrl_c().await?)
    }
}

/// A device `--allow` lets in, and to what.
#[derive(Debug, Clone)]
struct Grant {
    /// The one graph it is let into, by name; every graph served, if `None`.
    graph: Option<String>,
    device: EndpointId,
}

/// Reads `ID` or `NAME=ID`. A name may hold an `=`, which an ID never does,
/// so the last one is what separates them.
fn read_grant(text: &str) -> Result<Grant, IdError> {
    let (graph, device) = match text.rsplit_once('=') {
        Some((graph, device)) => (Some(graph.to_owned()), device),
        None => (None, text),
    };
    Ok(Grant {
        graph,
        device: read_device(device)?,
    })
}

/// Who `serve` and `mcp` were told may connect, beyond the devices each graph
/// already lists.
#[derive(Debug)]
enum Admission {
    Anyone,
    Granted(Vec<Grant>),
}

impl Admission {
    /// What `--allow` and `--allow-any` ask for, which clap keeps apart.
    fn of(allow: Vec<Grant>, allow_any: bool) -> Self {
        if allow_any {
            Self::Anyone
        } else {
            Self::Granted(allow)
        }
    }

    /// Who may connect to each of the graphs called `names`, in their order.
    /// Fails on a grant for a graph that isn't among them: a mistyped name
    /// would otherwise let the device into nothing, without a word.
    fn by_graph(&self, names: &[String]) -> anyhow::Result<Vec<Allowed>> {
        let Self::Granted(grants) = self else {
            return Ok(names.iter().map(|_| Allowed::Any).collect());
        };
        if let Some(wanted) = grants
            .iter()
            .filter_map(|grant| grant.graph.as_ref())
            .find(|wanted| !names.contains(wanted))
        {
            anyhow::bail!(
                "--allow names a graph called {wanted:?}, and the graphs here are {}",
                names.join(", ")
            );
        }
        Ok(names
            .iter()
            .map(|name| {
                Allowed::Only(
                    grants
                        .iter()
                        .filter(|grant| grant.graph.as_ref().is_none_or(|graph| graph == name))
                        .map(|grant| grant.device)
                        .collect(),
                )
            })
            .collect())
    }
}

/// The graph as a peer that serves its files too, as a node in `tier`.
async fn open_node(
    store: &Store,
    allowed: Allowed,
    tier: AvailabilityTier,
) -> anyhow::Result<(Peer, Blobs)> {
    let peer = Peer::new(
        store.load().await?,
        allowed,
        store.key()?.public().to_string(),
    );
    // `serve` holds the blob store, so the export reuses this handle.
    let blobs = Blobs::open(store.dir())?;
    peer.set_blobs(blobs.clone());
    // Nothing is picked here, but devices that are never on together hear of
    // each other's picks from this one.
    peer.set_picks(Arc::new(Picks::open(store, peer.device())));
    peer.set_tier(tier);
    Ok((peer, blobs))
}

/// Finishes when the process is asked to stop: Ctrl-C, or on unix a client
/// that ends it with SIGTERM.
///
/// The handlers are installed when this is called, not when the future is
/// first polled, so a caller can call it before saying it is ready: a signal
/// sent as soon as that is read is then caught rather than fatal.
fn interrupted() -> impl Future<Output = ()> {
    #[cfg(unix)]
    let signals = signal(SignalKind::terminate())
        .and_then(|term| Ok((term, signal(SignalKind::interrupt())?)))
        .ok();
    async move {
        #[cfg(unix)]
        if let Some((mut term, mut int)) = signals {
            tokio::select! {
                _ = int.recv() => {}
                _ = term.recv() => {}
            }
            return;
        }
        tokio::signal::ctrl_c().await.ok();
    }
}

async fn run(cli: Cli) -> anyhow::Result<()> {
    debug!(graphs = ?cli.graph, command = ?cli.command, "running");
    let keys = match cli.config_dir.or_else(Keyring::default_dir) {
        Some(dir) => Keyring::new(dir),
        None => anyhow::bail!(
            "no place to keep this device's key: say where with --config-dir or QUIDDITY_CONFIG_DIR"
        ),
    };
    // Every command that saves keeps the history of commits whose content has
    // not been written, so a one-shot save can't compact it away before `serve`
    // has written it.
    let stores: Vec<Store> = cli
        .graph
        .into_iter()
        .map(|graph| {
            Store::new(graph, keys.clone()).with_contents(quiddity_node::store::Contents::Kept)
        })
        .collect();
    let [store] = stores.as_slice() else {
        // Only `serve` and `mcp` can hold more than one.
        return match cli.command {
            Command::Serve {
                allow,
                allow_any,
                export,
                debug_http,
                net,
            } => {
                serve(
                    &stores,
                    &Admission::of(allow, allow_any),
                    export.as_deref(),
                    debug_http,
                    net,
                )
                .await
            }
            Command::Mcp {
                allow,
                allow_any,
                may,
                http,
                allow_host,
                net,
            } => {
                mcp_node(
                    &stores,
                    &Admission::of(allow, allow_any),
                    may.access(),
                    http,
                    allow_host,
                    net,
                )
                .await
            }
            _ => anyhow::bail!(
                "this command takes one graph, and --graph was given {} times",
                stores.len()
            ),
        };
    };
    match cli.command {
        Command::Init { blank } => {
            store.init(blank).await?;
            println!("{}", written_device(&store.key()?.public()));
        }
        Command::Import {
            dir,
            times,
            dry_run,
        } => {
            let times = match times {
                Some(file) => read_times(&file)?,
                None => HashMap::new(),
            };
            import(store, &dir, &times, Mode::of(dry_run)).await?;
        }
        Command::ImportFiles { dir, dry_run } => {
            import_files(store, &dir, Mode::of(dry_run)).await?;
        }
        Command::DecodeNames { dry_run } => decode_names(store, Mode::of(dry_run)).await?,
        Command::Export { dir } => export(store, &dir).await?,
        Command::Snapshot { file } => {
            tokio::fs::write(&file, store.load_to_read().await?.publishable_snapshot()?).await?;
            println!("wrote {}", file.display());
        }
        Command::Names { file } => names(store, &file).await?,
        Command::Gc {
            dry_run,
            grace_days,
        } => collect_files(store, Mode::of(dry_run), grace_days).await?,
        Command::Allow { device } => {
            let graph = Arc::new(store.load().await?);
            allow_device(&graph, &device.to_string(), jiff::Timestamp::now())?;
            store.save(Arc::clone(&graph)).await?;
            println!("{} may connect", written_device(&device));
        }
        Command::Remove { device } => remove(store, &device).await?,
        Command::Id => println!("{}", written_device(&store.key()?.public())),
        Command::Identify => identify(store).await?,
        Command::Devices => devices(store).await?,
        Command::Serve {
            allow,
            allow_any,
            export,
            debug_http,
            net,
        } => {
            serve(
                std::slice::from_ref(store),
                &Admission::of(allow, allow_any),
                export.as_deref(),
                debug_http,
                net,
            )
            .await?;
        }
        Command::Mcp {
            allow,
            allow_any,
            may,
            http,
            allow_host,
            net,
        } => {
            mcp_node(
                std::slice::from_ref(store),
                &Admission::of(allow, allow_any),
                may.access(),
                http,
                allow_host,
                net,
            )
            .await?;
        }
        Command::Sync {
            peer: id,
            addr,
            net,
        } => sync(store, id, addr, net).await?,
        Command::Rejoin {
            peer: id,
            copy,
            addr,
            net,
        } => start_again(store, id, addr, &copy, net).await?,
    }
    Ok(())
}

/// Whether a command that changes the graph or its files does so, or only
/// says what it would do.
#[derive(Debug, PartialEq)]
enum Mode {
    Preview,
    Apply,
}

impl Mode {
    /// The mode a `--dry-run` flag asks for.
    fn of(dry_run: bool) -> Self {
        if dry_run { Self::Preview } else { Self::Apply }
    }
}

/// The graph for a command that has a `--dry-run`. A preview only reads:
/// loading a graph to edit it takes the lock, and gives it a new node ID if
/// another device's key made the one it has.
async fn load_for(store: &Store, mode: &Mode) -> Result<Graph, StoreError> {
    match mode {
        Mode::Preview => store.load_to_read().await,
        Mode::Apply => store.load().await,
    }
}

/// Reads the file `--times` names: see [`Command::Import`].
fn read_times(file: &Path) -> anyhow::Result<HashMap<PathBuf, PageTimes>> {
    let text = std::fs::read_to_string(file)
        .with_context(|| format!("reading the times in {}", file.display()))?;
    let mut times = HashMap::new();
    for (n, line) in text.lines().enumerate().filter(|(_, l)| !l.is_empty()) {
        let bad = || {
            anyhow::anyhow!(
                "{}:{}: expected created, modified and a path, separated by tabs",
                file.display(),
                n + 1
            )
        };
        let mut fields = line.splitn(3, '\t');
        let (Some(created), Some(modified), Some(path)) =
            (fields.next(), fields.next(), fields.next())
        else {
            return Err(bad());
        };
        let second = |s: &str| {
            let seconds: i64 = s.parse().map_err(|_| bad())?;
            jiff::Timestamp::from_second(seconds).map_err(|_| bad())
        };
        times.insert(
            PathBuf::from(path),
            PageTimes {
                created: second(created)?,
                modified: second(modified)?,
            },
        );
    }
    Ok(times)
}

/// Imports a directory of Markdown, and its files if it has any.
async fn import(
    store: &Store,
    dir: &Path,
    times: &HashMap<PathBuf, PageTimes>,
    mode: Mode,
) -> anyhow::Result<()> {
    let graph = Arc::new(load_for(store, &mode).await?);
    if graph.version() == quiddity_core::Version::default() {
        // Edits made before joining rest on nothing a compacted
        // device could apply.
        anyhow::bail!("this is a blank replica: sync it before importing into it");
    }
    let imported = import_dir_dated(&graph, dir, times)?;
    if mode == Mode::Preview {
        // The graph here was only read, and isn't saved.
        for &entity in &imported.entities {
            println!("would add {}", graph.entity_name(entity)?);
        }
        println!("would import {} entities", imported.entities.len());
        say_what_was_left(&imported);
        if is_logseq(dir) && has_files(dir) {
            preview_files(&graph, dir)?;
        }
        return Ok(());
    }
    merge_duplicates(&graph, &Index::build(&graph)?, &[])?;
    if !has_files(dir) {
        store.save(Arc::clone(&graph)).await?;
        println!("imported {} entities", imported.entities.len());
        say_what_was_left(&imported);
        return Ok(());
    }
    let blobs = Blobs::open(store.dir())?;
    let attached = if is_logseq(dir) {
        Some(attach_from(&graph, &blobs, dir).await?)
    } else {
        None
    };
    let files = blobs.import_assets(dir).await?;
    blobs.shutdown().await?;
    store.save(Arc::clone(&graph)).await?;
    println!("imported {} entities", imported.entities.len());
    say_what_was_left(&imported);
    let Some(mut attached) = attached else {
        println!("imported {} files", files.stored);
        for name in &files.skipped {
            println!("left assets/{name}: not named for its hash");
        }
        return Ok(());
    };
    // One that is named for its hash is kept whether or not it is linked to.
    attached
        .unlinked
        .retain(|name| name.contains('/') || files.skipped.contains(name));
    say_what_was_attached(&attached);
    Ok(())
}

/// Whether `dir` is taken for a Logseq graph: it is if it doesn't say that it
/// is a Quiddity export, as `import_dir` has it.
fn is_logseq(dir: &Path) -> bool {
    !std::fs::symlink_metadata(dir.join(MANIFEST)).is_ok_and(|m| m.is_file())
}

/// Whether `dir` has a directory of files, which isn't a link to one.
fn has_files(dir: &Path) -> bool {
    std::fs::symlink_metadata(dir.join("assets")).is_ok_and(|m| m.is_dir())
}

/// Brings in the files of a Logseq graph whose pages are in the graph already.
async fn import_files(store: &Store, dir: &Path, mode: Mode) -> anyhow::Result<()> {
    if !has_files(dir) {
        anyhow::bail!(
            "{} has no assets directory: name the directory of the Logseq graph",
            dir.display()
        );
    }
    let graph = Arc::new(load_for(store, &mode).await?);
    if mode == Mode::Preview {
        return preview_files(&graph, dir);
    }
    let blobs = Blobs::open(store.dir())?;
    let attached = attach_from(&graph, &blobs, dir).await?;
    blobs.shutdown().await?;
    store.save(Arc::clone(&graph)).await?;
    say_what_was_attached(&attached);
    Ok(())
}

/// Says which files of a Logseq graph would be brought in.
fn preview_files(graph: &Graph, dir: &Path) -> anyhow::Result<()> {
    let linked = linked_files(graph, dir)?;
    for name in linked.found.keys() {
        println!("would import assets/{name}");
    }
    println!("would import {} files", linked.found.len());
    say_which_files_were_left(&linked.missing, &linked.unlinked);
    Ok(())
}

fn say_what_was_attached(attached: &Attached) {
    println!(
        "imported {} files, for {} links",
        attached.files.len(),
        attached.links
    );
    for name in &attached.too_large {
        println!("left assets/{name}: too large");
    }
    say_which_files_were_left(&attached.missing, &attached.unlinked);
}

fn say_which_files_were_left(missing: &BTreeSet<String>, unlinked: &BTreeSet<String>) {
    for name in missing {
        println!("left a link to assets/{name}: there is no such file");
    }
    for name in unlinked {
        println!("left assets/{name}: no block links to it");
    }
}

/// Says which files of an import made nothing, and why.
fn say_what_was_left(imported: &ImportedDir) {
    if imported.present > 0 {
        println!("{} were here already", imported.present);
    }
    for file in &imported.differing {
        println!("left {}: the graph's own is different", file.display());
    }
    for file in &imported.trashed {
        println!("left {}: it is in the graph's trash", file.display());
    }
    for link in &imported.links {
        println!("left {}: a symbolic link", link.display());
    }
}

/// Renames the entities whose names are percent-encoded.
async fn decode_names(store: &Store, mode: Mode) -> anyhow::Result<()> {
    let graph = Arc::new(load_for(store, &mode).await?);
    if graph.version() == quiddity_core::Version::default() {
        anyhow::bail!("this is a blank replica: sync it before renaming in it");
    }
    let done = decode_page_names(&graph, mode == Mode::Preview)?;
    for (was, now) in &done.renamed {
        println!("{was} -> {now}");
    }
    for (was, now) in &done.clashing {
        println!("left {was}: {now} is another entity's name");
    }
    for (name, parent) in &done.reparented {
        println!("{name}: parent is {parent}");
    }
    if mode == Mode::Apply {
        store.save(Arc::clone(&graph)).await?;
    }
    let verb = if mode == Mode::Preview {
        "would rename"
    } else {
        "renamed"
    };
    println!("{verb} {} entities", done.renamed.len());
    Ok(())
}

/// Writes the graph, and its files if it has any, to a directory.
async fn export(store: &Store, dir: &Path) -> anyhow::Result<()> {
    let graph = Arc::new(store.load_to_read().await?);
    let existed = dir.exists();
    // `export_dir` takes out its own failures, and leaves alone a
    // directory it refused. Past it, `dir` held nothing before, so
    // a failure to add the files takes out the entities as well: an
    // export without its files would pass for a whole one.
    let written = export_dir(&graph, dir)?;
    let files = match export_files(store, &graph, dir).await {
        Ok(files) => files,
        Err(e) => {
            discard_export(dir, existed);
            return Err(e);
        }
    };
    println!("exported {written} entities");
    if let Some(files) = files {
        print!("exported {} files", files.written);
        if files.missing > 0 {
            print!(", {} not on this device yet", files.missing);
        }
        println!();
    }
    Ok(())
}

/// Writes the name of every entity, one a line, to a file.
async fn names(store: &Store, file: &Path) -> anyhow::Result<()> {
    let names = quiddity_core::page_names(&store.load_to_read().await?)?;
    // Control characters are not allowed in a name, newlines included.
    tokio::fs::write(
        file,
        names
            .iter()
            .flat_map(|n| [n.as_str(), "\n"])
            .collect::<String>(),
    )
    .await?;
    println!("wrote {} names to {}", names.len(), file.display());
    Ok(())
}

/// Deletes the files no entity refers to, once they are old enough.
async fn collect_files(store: &Store, mode: Mode, grace_days: u32) -> anyhow::Result<()> {
    let graph = Arc::new(load_for(store, &mode).await?);
    if graph.version() == quiddity_core::Version::default() {
        anyhow::bail!("this is a blank replica: sync it before collecting its files");
    }
    let grace = jiff::SignedDuration::from_hours(24 * i64::from(grace_days));
    let me = store.key()?.public().to_string();
    let found = gc::collect(
        store.dir(),
        &graph,
        &me,
        jiff::Timestamp::now(),
        grace,
        mode == Mode::Preview,
    )
    .await?;
    // This device has now seen what it judged, which other devices
    // wait for before they delete.
    if mode == Mode::Apply {
        store.save(Arc::clone(&graph)).await?;
    }
    println!("{} files in use", found.in_use);
    println!("{} unreferenced, not yet due", found.waiting);
    let verb = if mode == Mode::Preview {
        "would delete"
    } else {
        "deleted"
    };
    println!("{verb} {} files", found.removed.len());
    Ok(())
}

/// Prints the graph's identity, making one if it has none.
async fn identify(store: &Store) -> anyhow::Result<()> {
    let graph = Arc::new(store.load().await?);
    let id = if let Some(id) = graph.graph_id() {
        id
    } else {
        let id = graph.assign_graph_id()?;
        store.save(Arc::clone(&graph)).await?;
        id
    };
    println!("{id}");
    Ok(())
}

/// Removes `device` from the graph, so that it is no longer let in.
async fn remove(store: &Store, device: &EndpointId) -> anyhow::Result<()> {
    if *device == store.key()?.public() {
        anyhow::bail!("that is this device: remove it from another");
    }
    let graph = Arc::new(store.load().await?);
    if !graph.remove_device(&device.to_string())? {
        anyhow::bail!("the graph doesn't list {}", written_device(device));
    }
    store.save(Arc::clone(&graph)).await?;
    println!("{} may no longer connect", written_device(device));
    Ok(())
}

/// Lists the devices that have joined the graph, the most recently seen first.
async fn devices(store: &Store) -> anyhow::Result<()> {
    let me = store.key()?.public().to_string();
    let mut devices = store.load_to_read().await?.devices();
    devices.sort_by(|a, b| b.seen.cmp(&a.seen).then_with(|| a.id.cmp(&b.id)));
    for device in devices {
        let this = if device.id == me {
            " (this device)"
        } else {
            ""
        };
        println!("{} {}{this}", DeviceId::written(&device.id), device.seen);
    }
    Ok(())
}

/// A graph that `serve` holds: its store, its peer and its files, and where
/// to export it.
struct Node {
    name: String,
    store: Store,
    peer: Peer,
    blobs: Blobs,
    /// Where SIGUSR1 writes this graph, if it should.
    export: Option<PathBuf>,
}

impl Node {
    /// Writes the export, and says so.
    async fn export(&self) {
        let Some(dir) = &self.export else { return };
        match export_replacing(&self.peer, &self.blobs, dir).await {
            Ok(written) => println!("exported {written} entities to {}", dir.display()),
            Err(e) => error!(graph = %self.name, error = %e, "export failed"),
        }
    }
}

/// What a graph is called: the name of its directory, or of the file's
/// directory. A relative path is made absolute first, so `.` has a name.
fn graph_name(store: &Store) -> anyhow::Result<String> {
    let dir = std::path::absolute(store.dir())?;
    let dir = if dir.extension().is_some_and(|e| e == "quiddity") || dir.is_file() {
        dir.parent().map_or_default(Path::to_owned)
    } else {
        dir
    };
    dir.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| anyhow::anyhow!("{} has no name to know it by", store.dir().display()))
}

/// Where `name`'s export goes: `export` itself for the only graph, and a
/// directory of its name inside for each of several.
fn export_for(export: Option<&Path>, name: &str, graphs: usize) -> Option<PathBuf> {
    export.map(|dir| {
        if graphs == 1 {
            dir.to_owned()
        } else {
            dir.join(name)
        }
    })
}

/// Serves the graphs until asked to stop.
async fn serve(
    stores: &[Store],
    admission: &Admission,
    export: Option<&Path>,
    debug_http: Option<SocketAddr>,
    net: Net,
) -> anyhow::Result<()> {
    let names = names_of(stores)?;
    let allowed = admission.by_graph(&names)?;
    let mut nodes = Vec::new();
    for ((store, name), allowed) in stores.iter().zip(names).zip(allowed) {
        let me = store.key()?.public().to_string();
        let others = store
            .load_to_read()
            .await?
            .devices()
            .iter()
            .any(|d| d.id != me);
        if matches!(&allowed, Allowed::Only(only) if only.is_empty()) && !others {
            anyhow::bail!(
                "no device is allowed to connect to {name}: use `allow`, or --allow or --allow-any"
            );
        }
        // A node is the reason to run this: always on.
        let (peer, blobs) = open_node(store, allowed, AvailabilityTier::Always).await?;
        let export = export_for(export, &name, stores.len());
        nodes.push(Node {
            name,
            store: store.clone(),
            peer,
            blobs,
            export,
        });
    }
    let stop = Stop::listen()?;
    let mut servers = Vec::new();
    for node in &nodes {
        let server =
            self::net(quiddity_node::serve(&node.peer, node.store.key()?, net.local).await)?;
        let endpoint = server.endpoint();
        // One graph says what it always has, so a caller that waits for the
        // line doesn't change; several say whose each is.
        let which = if nodes.len() == 1 {
            String::new()
        } else {
            format!("{} ", node.name)
        };
        let at = net
            .local
            .map_or_default(|_| format!(" at {}", endpoint.bound_sockets()[0]));
        println!("serving {which}{}{at}", written_device(&endpoint.id()));
        quiddity_node::save_on_change(node.peer.clone(), node.store.clone());
        servers.push(server);
    }
    let debug = match debug_http {
        Some(addr) => {
            let listener = tokio::net::TcpListener::bind(addr).await?;
            println!("debug http at {}", listener.local_addr()?);
            let graphs = nodes
                .iter()
                .map(|node| {
                    Ok(debug_http::Reported {
                        name: node.name.clone(),
                        peer: node.peer.clone(),
                        device: node.store.key()?.public().to_string(),
                    })
                })
                .collect::<anyhow::Result<_>>()?;
            Some(debug_http::spawn(listener, graphs))
        }
        None => None,
    };
    stop.wait(&nodes).await?;
    if let Some(debug) = debug {
        debug.abort();
    }
    // Each graph is saved even if another's shutdown failed: the first error
    // is the one reported.
    let mut result = Ok(());
    for (node, server) in nodes.iter().zip(servers) {
        let stopped = self::net(server.shutdown().await);
        let saved = node.store.save(node.peer.clone()).await;
        result = result.and(stopped).and(saved.map_err(Into::into));
    }
    result
}

/// What each graph is called, which must differ. A graph served alone is
/// never asked for by name, so it needn't have one: a graph at the root of a
/// filesystem is served as it always was.
fn names_of(stores: &[Store]) -> anyhow::Result<Vec<String>> {
    if let [only] = stores {
        return Ok(vec![graph_name(only).unwrap_or_default()]);
    }
    let names = stores
        .iter()
        .map(graph_name)
        .collect::<anyhow::Result<Vec<_>>>()?;
    for (i, name) in names.iter().enumerate() {
        if names[..i].contains(name) {
            anyhow::bail!(
                "two graphs are called {name}: serve graphs in directories of different names"
            );
        }
    }
    Ok(names)
}

/// Serves the graphs to an assistant over MCP, as well as to other devices.
async fn mcp_node(
    stores: &[Store],
    admission: &Admission,
    access: Access,
    http: Option<SocketAddr>,
    allow_host: Vec<String>,
    net: Net,
) -> anyhow::Result<()> {
    // Over stdio the assistant starts the node and ends it with its session,
    // so other devices can't count on it. Over HTTP it runs until it is
    // stopped, as `serve` does.
    let tier = match http {
        Some(_) => AvailabilityTier::Always,
        None => AvailabilityTier::McpServer,
    };
    let names = names_of(stores)?;
    let allowed = admission.by_graph(&names)?;
    let mut nodes = Vec::new();
    for ((store, name), allowed) in stores.iter().zip(names).zip(allowed) {
        // Unlike `serve`, a node with nobody to talk to is still of use
        // to the assistant, so no device being allowed is not an error.
        // The peer holds the blob store, and serves it.
        let (peer, _) = open_node(store, allowed, tier).await?;
        let server = self::net(quiddity_node::serve(&peer, store.key()?, net.local).await)?;
        info!(graph = %name, id = %written_device(&server.endpoint().id()), "serving");
        quiddity_node::save_on_change(peer.clone(), store.clone());
        nodes.push((name, store, peer, server));
    }
    let graphs: Vec<(String, Peer)> = nodes
        .iter()
        .map(|(name, _, peer, _)| (name.clone(), peer.clone()))
        .collect();
    if let Some(addr) = http {
        let stop = interrupted();
        let listener = tokio::net::TcpListener::bind(addr).await?;
        // Stdout is free in this mode. A caller that asked for port 0
        // learns the port from this line.
        println!("listening on http://{}", listener.local_addr()?);
        mcp::serve_http(
            graphs,
            mcp::Level::Fixed(access),
            listener,
            allow_host,
            mcp::Auth::Open,
            None,
            stop,
        )
        .await?;
    } else {
        mcp::serve_stdio(graphs, access, interrupted()).await?;
    }
    // Each graph is saved even if another's shutdown failed: the first error
    // is the one reported.
    let mut result = Ok(());
    for (_, store, peer, server) in nodes {
        let stopped = self::net(server.shutdown().await);
        let saved = store.save(peer.clone()).await;
        result = result.and(stopped).and(saved.map_err(Into::into));
    }
    result
}

/// Syncs once with another device, then stops.
async fn sync(
    store: &Store,
    id: EndpointId,
    addr: Option<SocketAddr>,
    net: Net,
) -> anyhow::Result<()> {
    let peer = Peer::new(
        store.load().await?,
        Allowed::Only(HashSet::from([id])),
        store.key()?.public().to_string(),
    );
    peer.set_picks(Arc::new(Picks::open(store, peer.device())));
    let endpoint = net.endpoint(store).await?;
    peer.connect(&endpoint, address(id, addr), Some(Duration::from_secs(2)))
        .await?;
    peer.tidy().await?;
    store.save(peer.clone()).await?;
    endpoint.close().await;
    println!("synced");
    Ok(())
}

/// Where the device `id` is: at `addr`, or wherever its ID is found.
fn address(id: EndpointId, addr: Option<SocketAddr>) -> EndpointAddr {
    let target = EndpointAddr::new(id);
    match addr {
        Some(addr) => target.with_ip_addr(addr),
        None => target,
    }
}

async fn start_again(
    store: &Store,
    id: EndpointId,
    addr: Option<SocketAddr>,
    copy: &Path,
    net: Net,
) -> anyhow::Result<()> {
    let stranded = Arc::new(store.load().await?);
    let endpoint = net.endpoint(store).await?;
    let result = rejoin::rejoin(store, &stranded, &endpoint, address(id, addr), copy).await;
    endpoint.close().await;
    let (_, done) = result?;
    println!(
        "rejoined: {} blocks made again, {} merged with others' edits, {} left where the others have them",
        done.rebased.renamed.len(),
        done.rebased.merged.len(),
        done.rebased.unplaced.len()
    );
    if done.changes == Changes::Uncertain {
        println!(
            "this looks like a restored backup, so edits made since it was restored may be missing: compare it with {}",
            copy.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A grant lets a device into the graph it names, or into every graph if
    /// it names none; a name that no graph has is refused.
    #[test]
    fn a_grant_reaches_only_the_graphs_it_is_for() {
        let [both, one] = [1, 2].map(|n| iroh::SecretKey::from_bytes(&[n; 32]).public());
        let names = ["a".to_owned(), "x=y".to_owned()];
        let grants = |args: &[String]| {
            Admission::of(
                args.iter().map(|arg| read_grant(arg).unwrap()).collect(),
                false,
            )
        };
        let admitted = |admission: &Admission| {
            admission
                .by_graph(&names)
                .unwrap()
                .into_iter()
                .map(|allowed| match allowed {
                    Allowed::Only(only) => only,
                    Allowed::Any => panic!("nothing asked for anyone"),
                })
                .collect::<Vec<_>>()
        };
        // The last `=` ends the name, which may have one of its own.
        let admission = grants(&[both.to_string(), format!("x=y={one}")]);
        assert_eq!(
            admitted(&admission),
            [HashSet::from([both]), HashSet::from([both, one])]
        );
        let unknown = grants(&[format!("b={one}")]).by_graph(&names);
        assert!(
            unknown.unwrap_err().to_string().contains("a, x=y"),
            "the graphs there are should be named"
        );
        assert!(
            Admission::of(Vec::new(), true)
                .by_graph(&names)
                .unwrap()
                .iter()
                .all(|allowed| matches!(allowed, Allowed::Any))
        );
        assert!(read_grant("a=").is_err());
    }

    #[tokio::test]
    async fn a_graph_served_alone_needs_no_name_but_one_of_several_does() {
        let keys = Keyring::new(std::env::temp_dir());
        let root = Store::new(PathBuf::from("/"), keys.clone());
        assert_eq!(names_of(std::slice::from_ref(&root)).unwrap(), [""]);
        let other = Store::new(PathBuf::from("/tmp/other"), keys);
        assert!(names_of(&[root, other]).is_err());
    }

    #[test]
    fn a_graph_is_named_for_its_directory_or_its_files_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let keys = Keyring::new(tmp.path().join("keys"));
        let named = |path: PathBuf| graph_name(&Store::new(path, keys.clone())).unwrap();
        assert_eq!(named(tmp.path().join("notes")), "notes");
        // A file that isn't there yet is a file if it ends in `.quiddity`.
        assert_eq!(named(tmp.path().join("notes/g.quiddity")), "notes");
        // A file that is there is a file whatever it is called.
        fs::create_dir_all(tmp.path().join("kept")).unwrap();
        fs::write(tmp.path().join("kept/copy"), "").unwrap();
        assert_eq!(named(tmp.path().join("kept/copy")), "kept");
        // `.` has a name too, once it is made absolute.
        assert!(!named(PathBuf::from(".")).is_empty());
        assert!(graph_name(&Store::new("/", keys)).is_err());
    }

    #[test]
    fn an_export_goes_where_it_was_said_for_one_graph_and_in_a_directory_of_its_name_for_several() {
        let dir = Path::new("out");
        assert_eq!(export_for(None, "a", 1), None);
        assert_eq!(export_for(Some(dir), "a", 1), Some(dir.to_owned()));
        assert_eq!(export_for(Some(dir), "a", 2), Some(dir.join("a")));
    }

    /// A directory holding one file, to tell it from another by.
    fn export_with(dir: &Path, marker: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(MANIFEST), "{}").unwrap();
        fs::write(dir.join("marker"), marker).unwrap();
    }

    fn marker(dir: &Path) -> String {
        fs::read_to_string(dir.join("marker")).unwrap()
    }

    #[test]
    fn an_export_left_aside_by_an_interrupted_swap_is_put_back() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, old) = (tmp.path().join("out"), tmp.path().join("out.old"));
        export_with(&old, "the only one");
        restore_interrupted(&dir, &old).unwrap();
        assert_eq!(marker(&dir), "the only one");
        assert!(!old.exists());
    }

    #[test]
    fn an_export_that_is_there_is_not_replaced_by_a_stale_old_one() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, old) = (tmp.path().join("out"), tmp.path().join("out.old"));
        export_with(&dir, "current");
        export_with(&old, "stale");
        restore_interrupted(&dir, &old).unwrap();
        assert_eq!(marker(&dir), "current");
        assert_eq!(marker(&old), "stale");
    }

    #[test]
    fn nothing_to_restore_is_fine() {
        let tmp = tempfile::tempdir().unwrap();
        restore_interrupted(&tmp.path().join("out"), &tmp.path().join("out.old")).unwrap();
        assert!(!tmp.path().join("out").exists());
    }

    #[test]
    fn a_swap_puts_the_new_export_in_and_the_old_one_away() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, new, old) = (
            tmp.path().join("out"),
            tmp.path().join("out.new"),
            tmp.path().join("out.old"),
        );
        export_with(&dir, "before");
        export_with(&new, "after");
        swap_in(&new, &dir, &old).unwrap();
        assert_eq!(marker(&dir), "after");
        assert!(!new.exists() && !old.exists());
    }

    #[test]
    fn a_swap_into_nothing_needs_no_old_export() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, new, old) = (
            tmp.path().join("out"),
            tmp.path().join("out.new"),
            tmp.path().join("out.old"),
        );
        export_with(&new, "first");
        swap_in(&new, &dir, &old).unwrap();
        assert_eq!(marker(&dir), "first");
        assert!(!old.exists());
    }

    /// If the new export can't be moved in, the earlier one is still at `dir`.
    #[test]
    fn a_swap_that_fails_leaves_the_earlier_export_in_place() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, new, old) = (
            tmp.path().join("out"),
            tmp.path().join("out.new"),
            tmp.path().join("out.old"),
        );
        export_with(&dir, "before");
        swap_in(&new, &dir, &old).unwrap_err();
        assert_eq!(marker(&dir), "before");
        assert!(!old.exists());
    }

    /// Something that can't be listed might be somebody's, so it is not taken
    /// for nothing being there.
    #[test]
    fn what_cannot_be_listed_is_not_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("notes");
        fs::write(&file, "mine").unwrap();
        assert!(check_replaceable(&file).is_err());
        assert!(check_replaceable(&tmp.path().join("nothing")).is_ok());
    }
}
