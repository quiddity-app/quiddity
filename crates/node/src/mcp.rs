//! The node as an MCP server: a way for an AI assistant to read the graph and
//! add to it.
//!
//! The server works on the [`Peer`]'s own graph, the one `serve` syncs and
//! saves, so what an assistant writes reaches other devices like any other
//! edit and a client never needs to be told about the store's lock. It is
//! deliberately small. It reads (search, a page, a day's journal, a query,
//! the list of pages) and it adds: a block on a page or on a day's journal,
//! and a new page. By default it never changes or deletes what is there, since
//! an assistant's mistake in a synced graph is a mistake on every device. With
//! [`Access::EditProperties`] it can also change a page's properties and its
//! name, and with [`Access::Editable`] read block IDs, edit, add under, and delete
//! blocks, and delete pages: for an agent that keeps its memory here.
//!
//! A client reads every tool's definition into each session, used or not, so
//! there are only four tools, `read`, `add`, `change` and `delete`, and each
//! takes the operation to do as `op`. The definitions give each operation's
//! arguments and no more; the rest is said by `read`'s `help`, and by the
//! refusal of a call that gets it wrong.

use std::collections::{BTreeSet, HashMap};
use std::convert::Infallible;
use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt as _, Full};
use hyper::header::{AUTHORIZATION, WWW_AUTHENTICATE};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use jiff::Timestamp;
use jiff::civil::Date;
use quiddity_core::outline::{Indent, import_outline, outline_of, parse_outline};
use quiddity_core::syntax::{fold, natural_cmp, parse_query};
use quiddity_core::{BlockId, ChangedBlock, EntryError, Graph, Index, Version, ensure_journal};
use quiddity_offload::offload;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, Implementation,
    ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, SubscriptionFilter,
    Tool, ToolAnnotations,
};
use rmcp::serde_json::{self, Map, Value};
use rmcp::service::{NotificationContext, RequestContext, SubscriptionContext};
use rmcp::transport::stdio_pipes;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use tokio::net::TcpListener;
use tokio::sync::{Mutex, watch};
use tokio::task::JoinSet;
use tracing::{debug, warn};

use crate::Peer;

/// How many pages a search or listing returns, if it isn't told.
const DEFAULT_LIMIT: usize = 20;
/// The most pages one call returns, however many are asked for.
const MAX_LIMIT: usize = 200;
/// How many matching blocks a search shows under each page.
const SNIPPETS: usize = 3;
/// How much of a block a search shows, in characters.
const SNIPPET_LEN: usize = 200;

/// What a tool says when it can't do what it was asked: shown to the model,
/// which can correct itself, so it says what to do instead.
type Failure = String;

fn failure(e: impl std::fmt::Display) -> Failure {
    e.to_string()
}

#[derive(Debug, Deserialize)]
struct NoArgs {}

#[derive(Debug, Deserialize)]
struct SearchArgs {
    query: String,
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct PageArgs {
    page: String,
}

#[derive(Debug, Deserialize)]
struct JournalArgs {
    date: Option<String>,
}

#[derive(Debug, Deserialize)]
struct QueryArgs {
    query: String,
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct ListArgs {
    offset: Option<usize>,
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
struct AppendJournalArgs {
    text: String,
    date: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AppendPageArgs {
    page: String,
    text: String,
}

#[derive(Debug, Deserialize)]
struct CreatePageArgs {
    page: String,
    outline: Option<String>,
}

#[derive(Debug, Deserialize)]
struct BlockTextArgs {
    id: String,
    text: String,
}

#[derive(Debug, Deserialize)]
struct BlockArgs {
    id: String,
}

#[derive(Debug, Deserialize)]
struct RenamePageArgs {
    page: String,
    new_name: String,
}

#[derive(Debug, Deserialize)]
struct EntryArgs {
    page: String,
    entry: String,
}

#[derive(Debug, Deserialize)]
struct EditPropertyArgs {
    page: String,
    entry: String,
    new_entry: String,
}

/// What the tools may do to what is already in the graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Access {
    /// Read only: search, pages, journals, queries and listings.
    ReadOnly,
    /// Read, and add. Nothing is changed or deleted.
    AddOnly,
    /// Everything `AddOnly` does, and change a page's properties and rename
    /// it. The rest of what is there is not changed or deleted.
    EditProperties,
    /// Everything `EditProperties` does, and edit and delete blocks and pages.
    Editable,
}

/// A tool call an assistant made, and what it did to the graph.
#[derive(Debug, Clone)]
pub struct Call {
    /// What the client says it is called, if it has said.
    pub client: Option<String>,
    pub tool: String,
    /// As the client sent them.
    pub arguments: Map<String, Value>,
    /// Why it was refused or failed, if it was.
    pub error: Option<String>,
    /// What it did to the graph: nothing for a call that only read. `None` if
    /// it wrote and what it wrote couldn't be read back.
    pub changes: Option<Vec<ChangedBlock>>,
    /// An index of the graph as the call left it, for naming what it changed:
    /// the one the next call reads. `None` if it changed nothing, or the graph
    /// couldn't be indexed.
    pub index: Option<Arc<Index>>,
}

/// Who is told of each tool call.
///
/// While a graph is watched its calls are answered one at a time, so that what
/// one wrote isn't put down to another.
#[derive(Clone)]
pub struct Watch {
    turn: Arc<Mutex<()>>,
    told: Arc<dyn Fn(Call) + Send + Sync>,
}

impl Watch {
    /// Tells `told` of each call once it has been answered.
    pub fn new(told: impl Fn(Call) + Send + Sync + 'static) -> Self {
        Self {
            turn: Arc::default(),
            told: Arc::new(told),
        }
    }
}

impl std::fmt::Debug for Watch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Watch").finish_non_exhaustive()
    }
}

/// How much an assistant may do, and whether that can change while it is being
/// served.
#[derive(Debug, Clone)]
pub enum Level {
    /// The same for as long as the server runs.
    Fixed(Access),
    /// Whatever was last sent. Each call is held to the level as it stands,
    /// and clients are told that the tools have changed, until the sender is
    /// dropped.
    Changing(watch::Receiver<Access>),
}

impl Level {
    fn now(&self) -> Access {
        match self {
            Self::Fixed(access) => *access,
            Self::Changing(access) => *access.borrow(),
        }
    }
}

/// The tools an assistant is given, over one peer's graph.
#[derive(Debug, Clone)]
pub struct Mcp {
    peer: Peer,
    level: Level,
    /// Held for as long as a client's session has its service, which is how
    /// what waits on that session's behalf learns that it has gone.
    session: watch::Sender<()>,
    watch: Option<Watch>,
    index: Kept,
}

/// The index last built, shared by every clone of an [`Mcp`], with the version
/// of the graph it was built from. Building one reads and parses every block,
/// which in a large graph is nearly all that a call costs.
type Kept = Arc<parking_lot::Mutex<Option<(Version, Arc<Index>)>>>;

impl Mcp {
    #[must_use]
    pub fn new(peer: Peer, access: Access) -> Self {
        Self::at(peer, Level::Fixed(access))
    }

    fn at(peer: Peer, level: Level) -> Self {
        Self {
            peer,
            level,
            session: watch::Sender::new(()),
            watch: None,
            index: Kept::default(),
        }
    }

    /// Has `watch` told of each call.
    #[must_use]
    pub fn watched(mut self, watch: Watch) -> Self {
        self.watch = Some(watch);
        self
    }

    fn graph(&self) -> &Graph {
        self.peer.graph()
    }

    /// Runs a tool on Rayon's pool: one may read the whole graph.
    async fn on_rayon<T: Send + 'static>(
        &self,
        tool: impl FnOnce(&Self) -> T + Send + 'static,
    ) -> T {
        let this = self.clone();
        offload(move || tool(&this)).await
    }

    /// The graph and an index of it, as they are now.
    fn read(&self) -> Result<(&Graph, Arc<Index>), Failure> {
        let graph = self.graph();
        // Taken before the graph is read, so that a change made meanwhile has
        // the next call build again.
        let version = graph.version();
        if let Some((built, index)) = &*self.index.lock()
            && *built == version
        {
            return Ok((graph, Arc::clone(index)));
        }
        // Not under the lock: a call for what is already kept needn't wait.
        let index = Arc::new(Index::build(graph).map_err(failure)?);
        *self.index.lock() = Some((version, Arc::clone(&index)));
        Ok((graph, index))
    }

    /// The graph and an index, for a write: refused while the graph is a
    /// blank replica, since an edit with nothing beneath it couldn't be
    /// applied by a device that has compacted its history.
    fn write(&self) -> Result<(&Graph, Arc<Index>), Failure> {
        if self.graph().version() == Version::default() {
            return Err(
                "this graph is empty and has not synced with another device yet: \
                        it can be written to once it has"
                    .to_owned(),
            );
        }
        self.read()
    }

    /// Tells devices and the saver that the graph has changed.
    fn wrote(&self) {
        self.graph().commit();
        self.peer.changed();
    }
}

/// The page called `name`: an error saying why not if there is none, or
/// several.
fn page(index: &Index, name: &str) -> Result<BlockId, Failure> {
    let found: BTreeSet<BlockId> = index
        .named(name)
        .into_iter()
        .map(|id| index.canonical(id))
        .collect();
    let mut found = found.into_iter();
    match (found.next(), found.next()) {
        (Some(id), None) => Ok(id),
        (None, _) => Err(format!(
            "there is no page called {name:?}: `search` finds pages by what is on them"
        )),
        (Some(_), Some(_)) => Err(format!(
            "more than one page is called {name:?}, so it can't be told which is meant"
        )),
    }
}

fn day(date: Option<&str>) -> Result<Date, Failure> {
    match date {
        Some(text) => text
            .trim()
            .parse()
            .map_err(|_| format!("{text:?} is not a day: write it like 2026-10-25")),
        None => Ok(jiff::tz::Offset::UTC.to_datetime(Timestamp::now()).date()),
    }
}

fn limit(asked: Option<usize>) -> usize {
    asked.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT)
}

/// `text` cut to a snippet: one line's worth, ending in an ellipsis if cut.
fn snippet(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(SNIPPET_LEN) {
        Some((end, _)) => format!("{}…", &flat[..end]),
        None => flat,
    }
}

/// A page and what to say about it, in a list.
fn names(index: &Index, ids: &[BlockId], total: usize, what: &str) -> String {
    let mut out = format!("{total} {what}\n");
    for &id in ids {
        if let Some(info) = index.entity(id) {
            let _ = writeln!(out, "- {}", info.name);
        }
    }
    out
}

/// A page as Markdown, and the pages that link to it.
fn show(graph: &Graph, index: &Index, entity: BlockId) -> Result<String, Failure> {
    let outline = outline_of(graph, entity).map_err(failure)?;
    let mut out = quiddity_core::outline::format_outline(&outline);
    let mut from: BTreeSet<String> = BTreeSet::new();
    for link in index.backlinks(entity) {
        if let Some(source) = index.entity_of(link.source).map(|e| index.canonical(e))
            && source != entity
            && let Some(info) = index.entity(source)
        {
            from.insert(info.name.clone());
        }
    }
    if !from.is_empty() {
        out.push_str("\nLinked from:\n");
        for name in from {
            let _ = writeln!(out, "- [[{name}]]");
        }
    }
    Ok(out)
}

/// A tool: the operations that can do the same sort of thing to the graph, so
/// that a client can be given leave for one sort and not another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Read,
    Add,
    Change,
    Delete,
}

impl Kind {
    const ALL: [Self; 4] = [Self::Read, Self::Add, Self::Change, Self::Delete];

    fn name(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Add => "add",
            Self::Change => "change",
            Self::Delete => "delete",
        }
    }

    /// What the tool's description says before it lists its operations.
    fn summary(self) -> &'static str {
        match self {
            Self::Read => "Read the graph; `help` explains every operation offered.",
            Self::Add => "Add to the graph.",
            Self::Change => "Change what is in the graph.",
            Self::Delete => "Delete from the graph.",
        }
    }

    fn annotations(self) -> ToolAnnotations {
        let annotations = ToolAnnotations::new().read_only(self == Self::Read);
        match self {
            Self::Read => annotations,
            Self::Add => annotations.destructive(false),
            Self::Change | Self::Delete => annotations.destructive(true),
        }
    }
}

/// What came of an operation, unless its arguments couldn't be read as the
/// ones it takes.
type Ran = Result<Result<String, Failure>, serde_json::Error>;

/// One thing a tool can be asked to do.
struct Op {
    kind: Kind,
    /// What `op` says to ask for it.
    name: &'static str,
    /// Its arguments, those that may be left out ending in `?`.
    params: &'static [&'static str],
    /// The least [`Access`] that offers it.
    needs: Access,
    /// What `help` says of it.
    help: &'static str,
    run: fn(&Mcp, Value) -> Ran,
}

impl Op {
    fn signature(&self) -> String {
        format!("{}({})", self.name, self.params.join(", "))
    }
}

/// Runs `op` with the arguments read as it takes them.
fn taking<T: DeserializeOwned>(
    mcp: &Mcp,
    args: Value,
    op: fn(&Mcp, T) -> Result<String, Failure>,
) -> Ran {
    Ok(op(mcp, serde_json::from_value(args)?))
}

/// Every operation there is. The tools listed, what `help` says and what a
/// call may do are all read from here, so that they can't disagree.
const OPS: &[Op] = &[
    Op {
        kind: Kind::Read,
        name: "search",
        params: &["query", "limit?"],
        needs: Access::ReadOnly,
        help: "Find pages whose name or blocks contain the text `query`, ignoring case and \
               accents, with the matching blocks. Pages named for it come first. `limit` is \
               the most pages (default 20, at most 200).",
        run: |mcp, args| taking(mcp, args, Mcp::search),
    },
    Op {
        kind: Kind::Read,
        name: "page",
        params: &["page"],
        needs: Access::ReadOnly,
        help: "Read a page, by its name or an alias: its properties and blocks as a Markdown \
               outline, and the pages that link to it.",
        run: |mcp, args| taking(mcp, args, Mcp::get_page),
    },
    Op {
        kind: Kind::Read,
        name: "journal",
        params: &["date?"],
        needs: Access::ReadOnly,
        help: "Read a day's journal as `page` does a page. `date` is written 2026-10-25, and \
               is today (UTC) if left out.",
        run: |mcp, args| taking(mcp, args, Mcp::get_journal),
    },
    Op {
        kind: Kind::Read,
        name: "query",
        params: &["query", "limit?"],
        needs: Access::ReadOnly,
        help: "Name the pages a Quiddity query finds: `#type(person)` pages with that \
               property value, `#key` pages with the property at all, `Name` or `[[Name]]` \
               pages called that, combined with `&` (and), `|` (or), `~` (not) and \
               parentheses, as in `#type(person) & ~#archived`.",
        run: |mcp, args| taking(mcp, args, Mcp::query),
    },
    Op {
        kind: Kind::Read,
        name: "list",
        params: &["offset?", "limit?"],
        needs: Access::ReadOnly,
        help: "Name all the pages in natural order (9 before 10), `limit` at a time \
               (default 20, at most 200), skipping the first `offset`.",
        run: |mcp, args| taking(mcp, args, Mcp::list_pages),
    },
    Op {
        kind: Kind::Read,
        name: "blocks",
        params: &["page"],
        needs: Access::Editable,
        help: "A page's blocks as an outline, each with the `id` that other operations on \
               blocks take.",
        run: |mcp, args| taking(mcp, args, Mcp::list_blocks),
    },
    Op {
        kind: Kind::Read,
        name: "help",
        params: &[],
        needs: Access::ReadOnly,
        help: "This.",
        run: |mcp, args| taking(mcp, args, Mcp::help),
    },
    Op {
        kind: Kind::Add,
        name: "journal",
        params: &["text", "date?"],
        needs: Access::AddOnly,
        help: "Add `text` as a block at the end of a day's journal, making the journal if \
               there is none: the place for notes and things to remember. Text is Markdown, \
               with `[[links]]` and `#tags`. `date` as for reading a journal.",
        run: |mcp, args| taking(mcp, args, Mcp::append_to_journal),
    },
    Op {
        kind: Kind::Add,
        name: "append",
        params: &["page", "text"],
        needs: Access::AddOnly,
        help: "Add `text` as a block at the end of an existing page.",
        run: |mcp, args| taking(mcp, args, Mcp::append_to_page),
    },
    Op {
        kind: Kind::Add,
        name: "page",
        params: &["page", "outline?"],
        needs: Access::AddOnly,
        help: "Make a new page called `page`, holding `outline` if given: `- ` bullets, \
               children indented under their parent. Refused if a page or alias already has \
               the name.",
        run: |mcp, args| taking(mcp, args, Mcp::create_page),
    },
    Op {
        kind: Kind::Add,
        name: "property",
        params: &["page", "entry"],
        needs: Access::EditProperties,
        help: "Add an entry to a page's properties, the lines at the top of its outline. \
               `entry` is one line: `key:: value`, `#tag` or a `##` line.",
        run: |mcp, args| taking(mcp, args, Mcp::add_property),
    },
    Op {
        kind: Kind::Add,
        name: "child",
        params: &["id", "text"],
        needs: Access::Editable,
        help: "Add `text` as the last child of the block `id`.",
        run: |mcp, args| taking(mcp, args, Mcp::append_to_block),
    },
    Op {
        kind: Kind::Change,
        name: "property",
        params: &["page", "entry", "new_entry"],
        needs: Access::EditProperties,
        help: "Change one of a page's property entries, in its place. `entry` is the whole \
               line as reading the page shows it, and `new_entry` the whole line it becomes.",
        run: |mcp, args| taking(mcp, args, Mcp::edit_property),
    },
    Op {
        kind: Kind::Change,
        name: "remove_property",
        params: &["page", "entry"],
        needs: Access::EditProperties,
        help: "Remove one of a page's property entries, named by its whole line.",
        run: |mcp, args| taking(mcp, args, Mcp::remove_property),
    },
    Op {
        kind: Kind::Change,
        name: "rename",
        params: &["page", "new_name"],
        needs: Access::EditProperties,
        help: "Rename a page, which changes its title. The old name stays as an alias, so \
               links to it still work. A day's journal can't be renamed.",
        run: |mcp, args| taking(mcp, args, Mcp::rename_page),
    },
    Op {
        kind: Kind::Change,
        name: "block",
        params: &["id", "text"],
        needs: Access::Editable,
        help: "Replace the text of the block `id`, which keeps its place, children and ID.",
        run: |mcp, args| taking(mcp, args, Mcp::edit_block),
    },
    Op {
        kind: Kind::Delete,
        name: "block",
        params: &["id"],
        needs: Access::Editable,
        help: "Delete the block `id` and everything under it.",
        run: |mcp, args| taking(mcp, args, Mcp::delete_block),
    },
    Op {
        kind: Kind::Delete,
        name: "page",
        params: &["page"],
        needs: Access::Editable,
        help: "Delete a page and all its blocks, by putting it in the trash, where the user \
               can put it back. Links to it are left as they are and point at nothing.",
        run: |mcp, args| taking(mcp, args, Mcp::delete_page),
    },
];

/// What the argument naming the operation is called.
const OP_ARG: &str = "op";

impl Mcp {
    /// The operations of `kind` that this server offers.
    fn ops(&self, kind: Kind) -> impl Iterator<Item = &'static Op> {
        let access = self.level.now();
        OPS.iter()
            .filter(move |op| op.kind == kind && op.needs <= access)
    }

    /// The tool that does `kind`, unless none of its operations is offered.
    fn tool(&self, kind: Kind) -> Option<Tool> {
        let ops: Vec<_> = self.ops(kind).collect();
        if ops.is_empty() {
            return None;
        }
        let mut properties = Map::new();
        properties.insert(
            OP_ARG.into(),
            serde_json::json!({
                "type": "string",
                "enum": ops.iter().map(|op| op.name).collect::<Vec<_>>(),
            }),
        );
        for param in ops.iter().flat_map(|op| op.params) {
            let param = param.trim_end_matches('?');
            let of = match param {
                "limit" | "offset" => "integer",
                _ => "string",
            };
            properties.insert(param.into(), serde_json::json!({ "type": of }));
        }
        let signatures: Vec<_> = ops.iter().map(|op| op.signature()).collect();
        let description = format!("{} Ops: {}.", kind.summary(), signatures.join(", "));
        let mut schema = Map::new();
        schema.insert("type".into(), "object".into());
        schema.insert("properties".into(), properties.into());
        schema.insert("required".into(), vec![Value::from(OP_ARG)].into());
        Some(Tool::new(kind.name(), description, schema).annotate(kind.annotations()))
    }

    /// The operation of `kind` that a call asks for.
    fn asked(&self, kind: Kind, args: &Map<String, Value>) -> Result<&'static Op, Failure> {
        let asked = args.get(OP_ARG).and_then(Value::as_str);
        self.ops(kind)
            .find(|op| asked == Some(op.name))
            .ok_or_else(|| {
                let offered: Vec<_> = self.ops(kind).map(Op::signature).collect();
                format!(
                    "say what to {} with `op`, one of: {}",
                    kind.name(),
                    offered.join(", ")
                )
            })
    }

    /// Does what `op` does with `args`, as the client sent them. A refusal
    /// over the arguments says which it takes.
    async fn perform(
        &self,
        op: &'static Op,
        mut args: Map<String, Value>,
    ) -> Result<String, Failure> {
        args.remove(OP_ARG);
        // Some clients send every argument there is, null where it isn't meant.
        args.retain(|_, value| !value.is_null());
        let usage = format!("`{}` takes {}", op.kind.name(), op.signature());
        if let Some(extra) = args
            .keys()
            .find(|key| !op.params.iter().any(|p| p.trim_end_matches('?') == *key))
        {
            return Err(format!("{usage}, and has no use for `{extra}`"));
        }
        self.on_rayon(move |this| {
            (op.run)(this, args.into()).unwrap_or_else(|e| Err(format!("{usage}: {e}")))
        })
        .await
    }

    /// Answers a call to the tool of `kind`.
    async fn answer(&self, kind: Kind, args: Map<String, Value>) -> CallToolResult {
        let said = match self.asked(kind, &args) {
            Ok(op) => self.perform(op, args).await,
            Err(e) => Err(e),
        };
        match said {
            Ok(text) => CallToolResult::success(vec![ContentBlock::text(text)]),
            Err(text) => CallToolResult::error(vec![ContentBlock::text(text)]),
        }
    }

    fn help(&self, _: NoArgs) -> Result<String, Failure> {
        let mut out = String::from("Each tool takes `op` and that operation's arguments.\n");
        for kind in Kind::ALL {
            for op in self.ops(kind) {
                let _ = writeln!(out, "- `{}` {}: {}", kind.name(), op.signature(), op.help);
            }
        }
        Ok(out)
    }
}

impl Mcp {
    fn search(&self, args: SearchArgs) -> Result<String, Failure> {
        let (graph, index) = self.read()?;
        let needle = fold(&args.query);
        if needle.trim().is_empty() {
            return Err("say what to search for".to_owned());
        }
        // Pages in the order they are first found, and what matched in each.
        let mut hits: Vec<(BlockId, bool, Vec<String>, usize)> = Vec::new();
        let mut at: HashMap<BlockId, usize> = HashMap::new();
        for block in graph.scan().map_err(failure)? {
            let Some(entity) = index.entity_of(block.id).map(|e| index.canonical(e)) else {
                continue;
            };
            let matched = fold(&block.text).contains(&needle);
            let slot = *at.entry(entity).or_insert_with(|| {
                hits.push((entity, false, Vec::new(), 0));
                hits.len() - 1
            });
            let hit = &mut hits[slot];
            if block.parent.is_none() {
                // The root block is the name (and anything under its first line).
                hit.1 |= matched;
            } else if matched {
                hit.3 += 1;
                if hit.2.len() < SNIPPETS {
                    hit.2.push(snippet(&block.text));
                }
            }
        }
        hits.retain(|h| h.1 || h.3 > 0);
        // Stable, so pages stay in document order within each group.
        hits.sort_by_key(|h| !h.1);
        let total = hits.len();
        let mut out = format!("{total} pages match {:?}\n", args.query);
        for (entity, _, snippets, count) in hits.into_iter().take(limit(args.limit)) {
            let Some(info) = index.entity(entity) else {
                continue;
            };
            let _ = writeln!(out, "\n## {}", info.name);
            for s in &snippets {
                let _ = writeln!(out, "- {s}");
            }
            if count > snippets.len() {
                let _ = writeln!(out, "(and {} more blocks)", count - snippets.len());
            }
        }
        Ok(out)
    }

    fn get_page(&self, args: PageArgs) -> Result<String, Failure> {
        let (graph, index) = self.read()?;
        show(graph, &index, page(&index, &args.page)?)
    }

    fn get_journal(&self, args: JournalArgs) -> Result<String, Failure> {
        let (graph, index) = self.read()?;
        let date = day(args.date.as_deref())?;
        match index.journal(date) {
            Some(entity) => show(graph, &index, entity),
            None => Ok(format!("There is no journal for {date} yet.")),
        }
    }

    fn query(&self, args: QueryArgs) -> Result<String, Failure> {
        let (_, index) = self.read()?;
        let query = parse_query(&args.query).map_err(|e| format!("can't read the query: {e}"))?;
        let found = index.query(&query);
        let shown: Vec<_> = found.iter().copied().take(limit(args.limit)).collect();
        Ok(names(&index, &shown, found.len(), "pages found"))
    }

    fn list_pages(&self, args: ListArgs) -> Result<String, Failure> {
        let (_, index) = self.read()?;
        let mut all: Vec<_> = index.entities().map(|e| (e.name.clone(), e.id)).collect();
        all.sort_by(|(a, x), (b, y)| natural_cmp(a, b).then_with(|| x.cmp(y)));
        let shown: Vec<_> = all
            .iter()
            .skip(args.offset.unwrap_or(0))
            .take(limit(args.limit))
            .map(|&(_, id)| id)
            .collect();
        Ok(names(&index, &shown, all.len(), "pages"))
    }
}

impl Mcp {
    fn append_to_journal(&self, args: AppendJournalArgs) -> Result<String, Failure> {
        let (graph, index) = self.write()?;
        let text = block_text(&args.text)?;
        let date = day(args.date.as_deref())?;
        let journal = ensure_journal(graph, &index, date).map_err(failure)?;
        graph
            .create_block(Some(journal), None, text)
            .map_err(failure)?;
        self.wrote();
        Ok(format!("Added to the journal for {date}."))
    }

    fn append_to_page(&self, args: AppendPageArgs) -> Result<String, Failure> {
        let (graph, index) = self.write()?;
        let text = block_text(&args.text)?;
        let entity = page(&index, &args.page)?;
        graph
            .create_block(Some(entity), None, text)
            .map_err(failure)?;
        self.wrote();
        Ok(format!("Added to {}.", args.page.trim()))
    }

    fn create_page(&self, args: CreatePageArgs) -> Result<String, Failure> {
        let (graph, index) = self.write()?;
        let name = args.page.trim();
        if name.is_empty() || name.contains('\n') {
            return Err("a page's name is one line, and not empty".to_owned());
        }
        if !index.named(name).is_empty() {
            return Err(format!(
                "{name:?} is already the name of a page: use `add` with op `append` to add to it"
            ));
        }
        let mut outline = parse_outline(args.outline.as_deref().unwrap_or(""), Indent::Auto);
        outline.title = Some(name.to_owned());
        import_outline(graph, &outline, name).map_err(failure)?;
        self.wrote();
        Ok(format!("Made the page {name}."))
    }
}

impl Mcp {
    fn add_property(&self, args: EntryArgs) -> Result<String, Failure> {
        let (graph, index) = self.write()?;
        let entity = page(&index, &args.page)?;
        let added = graph
            .add_entry(entity, &args.entry)
            .map_err(entry_failure)?;
        self.wrote();
        let (entry, page) = (args.entry.trim(), args.page.trim());
        Ok(if added {
            format!("Added {entry:?} to the properties of {page}.")
        } else {
            format!("{entry:?} is already in the properties of {page}.")
        })
    }

    fn edit_property(&self, args: EditPropertyArgs) -> Result<String, Failure> {
        let (graph, index) = self.write()?;
        let entity = page(&index, &args.page)?;
        graph
            .replace_entry(entity, &args.entry, &args.new_entry)
            .map_err(entry_failure)?;
        self.wrote();
        Ok(format!(
            "Changed {:?} to {:?} on {}.",
            args.entry.trim(),
            args.new_entry.trim(),
            args.page.trim()
        ))
    }

    fn remove_property(&self, args: EntryArgs) -> Result<String, Failure> {
        let (graph, index) = self.write()?;
        let entity = page(&index, &args.page)?;
        graph
            .remove_entry(entity, &args.entry)
            .map_err(entry_failure)?;
        self.wrote();
        Ok(format!(
            "Removed {:?} from {}.",
            args.entry.trim(),
            args.page.trim()
        ))
    }

    fn rename_page(&self, args: RenamePageArgs) -> Result<String, Failure> {
        let (graph, index) = self.write()?;
        let entity = page(&index, &args.page)?;
        let name = args.new_name.trim();
        if name.is_empty() || name.contains('\n') {
            return Err("a page's name is one line, and not empty".to_owned());
        }
        if index
            .named(name)
            .into_iter()
            .any(|id| index.canonical(id) != entity)
        {
            return Err(format!("{name:?} is already the name of another page"));
        }
        if index.entity(entity).is_some_and(|e| e.identity().is_some()) {
            return Err("a journal is known by its date, so it can't be renamed".to_owned());
        }
        let changed = graph.rename_entity(entity, name).map_err(failure)?;
        self.wrote();
        Ok(if changed {
            format!("Renamed {} to {name}.", args.page.trim())
        } else {
            format!("{name} is already its name.")
        })
    }
}

/// Why an entry wasn't changed, naming the tool that does what was meant.
fn entry_failure(e: EntryError) -> Failure {
    match e {
        EntryError::Title => {
            "the title is the page's name, not one of its properties: use `change` with op `rename`"
                .to_owned()
        }
        e => failure(e),
    }
}

impl Mcp {
    fn list_blocks(&self, args: PageArgs) -> Result<String, Failure> {
        let (graph, index) = self.read()?;
        let entity = page(&index, &args.page)?;
        let mut out = String::new();
        for block in graph.children(entity) {
            list(graph, block, 0, &mut out)?;
        }
        Ok(out)
    }

    fn edit_block(&self, args: BlockTextArgs) -> Result<String, Failure> {
        let (graph, _) = self.write()?;
        let block = inner_block(graph, &args.id)?;
        let text = block_text(&args.text)?;
        graph.set_text(block, text).map_err(failure)?;
        self.wrote();
        Ok(format!("Changed block {}.", args.id.trim()))
    }

    fn append_to_block(&self, args: BlockTextArgs) -> Result<String, Failure> {
        let (graph, _) = self.write()?;
        let parent = inner_block(graph, &args.id)?;
        let text = block_text(&args.text)?;
        graph
            .create_block(Some(parent), None, text)
            .map_err(failure)?;
        self.wrote();
        Ok(format!("Added under block {}.", args.id.trim()))
    }

    fn delete_block(&self, args: BlockArgs) -> Result<String, Failure> {
        let (graph, _) = self.write()?;
        let block = inner_block(graph, &args.id)?;
        graph.delete_block(block).map_err(failure)?;
        self.wrote();
        Ok(format!("Deleted block {}.", args.id.trim()))
    }

    fn delete_page(&self, args: PageArgs) -> Result<String, Failure> {
        let (graph, index) = self.write()?;
        let entity = page(&index, &args.page)?;
        graph
            .trash(&index, &BTreeSet::from([entity]), Some(Timestamp::now()))
            .map_err(failure)?;
        self.wrote();
        Ok(format!("Put the page {} in the trash.", args.page.trim()))
    }
}

/// The text of a block to add: not empty.
fn block_text(text: &str) -> Result<&str, Failure> {
    let text = text.trim();
    if text.is_empty() {
        return Err("there is no text to add".to_owned());
    }
    Ok(text)
}

/// The block an ID names, which must be in the graph and not a page's own
/// block: that is the page, whose name is changed by `rename` and which
/// `delete`'s `page` deletes.
fn inner_block(graph: &Graph, id: &str) -> Result<BlockId, Failure> {
    let block: BlockId = id
        .trim()
        .parse()
        .map_err(|_| format!("{id:?} is not a block ID: `read` with op `blocks` shows them"))?;
    if !graph.contains(block) || graph.is_trashed(block) {
        return Err(format!(
            "there is no block {id}: `read` with op `blocks` shows them"
        ));
    }
    if graph.parent(block).is_none() {
        return Err(format!(
            "{id} is a page, not a block of one: use `change` with op `rename`, or `delete` with op `page`"
        ));
    }
    Ok(block)
}

/// `block` and its children as an indented outline with each block's ID.
fn list(graph: &Graph, block: BlockId, depth: usize, out: &mut String) -> Result<(), Failure> {
    let indent = "  ".repeat(depth);
    let text = graph.text(block).map_err(failure)?;
    let mut lines = text.split('\n');
    let _ = writeln!(out, "{indent}- [{block}] {}", lines.next().unwrap_or(""));
    for line in lines {
        let _ = writeln!(out, "{indent}  {line}");
    }
    for child in graph.children(block) {
        list(graph, child, depth + 1, out)?;
    }
    Ok(())
}

/// What a client is told about the server as a whole.
const INSTRUCTIONS: &str = "A Quiddity graph: pages (entities) made of blocks, linked with \
    [[double brackets]]. Each tool takes `op`, and its description gives the arguments of each; \
    `read` with op `help` explains them. Only what is listed can be done. Changes sync to the \
    user's other devices.";

#[allow(
    unknown_lints,
    reason = "unused_async_trait_impl is newer than the toolchain some environments carry"
)]
#[allow(
    clippy::unused_async_trait_impl,
    reason = "the trait's handlers are async, and listing the tools never awaits"
)]
impl ServerHandler for Mcp {
    fn get_info(&self) -> ServerConfig {
        let tools = ServerCapabilities::builder().enable_tools();
        let tools = match self.level {
            Level::Fixed(_) => tools.build(),
            Level::Changing(_) => tools.enable_tool_list_changed().build(),
        };
        ServerConfig::new(tools)
            .with_server_info(Implementation::new("quiddity", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }

    /// A client with a session is told of a change over it.
    async fn on_initialized(&self, context: NotificationContext<RoleServer>) {
        let Level::Changing(level) = &self.level else {
            return;
        };
        let (mut level, client) = (level.clone(), context.peer);
        let mut session = self.session.subscribe();
        tokio::spawn(async move {
            let tell = async {
                while level.changed().await.is_ok() {
                    if client.notify_tool_list_changed().await.is_err() {
                        break;
                    }
                }
            };
            tokio::select! {
                () = tell => {}
                // Nothing is ever sent: this ends when the session does.
                _ = session.changed() => {}
            }
        });
    }

    /// A client of the protocol without sessions asks to be told, with
    /// `subscriptions/listen`.
    fn accepted_subscription_filter(
        &self,
        requested: &SubscriptionFilter,
    ) -> Option<SubscriptionFilter> {
        match self.level {
            Level::Fixed(_) => None,
            // Cut down by the library to what the capabilities advertise.
            Level::Changing(_) => Some(requested.clone()),
        }
    }

    async fn listen(&self, subscription: SubscriptionContext) -> Result<(), ErrorData> {
        let Level::Changing(level) = &self.level else {
            return Ok(());
        };
        let mut level = level.clone();
        let tell = async {
            while level.changed().await.is_ok() {
                // Refused if the client didn't ask about tools, which is no
                // reason to end what it did ask for.
                drop(subscription.sink().notify_tool_list_changed().await);
            }
        };
        tokio::select! {
            () = subscription.cancelled() => {}
            () = tell => {}
        }
        Ok(())
    }

    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let tools = Kind::ALL.into_iter().filter_map(|kind| self.tool(kind));
        Ok(ListToolsResult::with_all_items(tools.collect()))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        // A tool with nothing to offer is as unknown as one that never was.
        let kind = Kind::ALL
            .into_iter()
            .find(|&kind| kind.name() == request.name && self.ops(kind).next().is_some());
        let mut arguments = request.arguments.unwrap_or_default();
        let Some(watch) = &self.watch else {
            let kind = kind.ok_or_else(unknown_tool)?;
            return Ok(self.answer(kind, arguments).await.into());
        };
        let client = context
            .peer
            .peer_info()
            .map(|info| info.client_info.name.clone());
        // Logged as `read page`, with the other arguments, where that is clear.
        let mut tool = request.name.to_string();
        if let Some(op) = kind.and_then(|kind| self.asked(kind, &arguments).ok()) {
            let _ = write!(tool, " {}", op.name);
        }
        let turn = watch.turn.lock().await;
        let graph = self.graph();
        graph.commit();
        let node = graph.node_id();
        let before = graph.version().count_of(node);
        let answer = match kind {
            Some(kind) => Ok(self.answer(kind, arguments.clone()).await.into()),
            None => Err(unknown_tool()),
        };
        if tool.contains(' ') {
            arguments.remove(OP_ARG);
        }
        let changes = graph
            .contents_by(node, before)
            .inspect_err(|e| warn!(%tool, "couldn't read what a tool call changed: {e}"))
            .ok();
        // Indexed before the next call has its turn, so that it finds this
        // kept and doesn't build another.
        let index = match &changes {
            Some(changes) if !changes.is_empty() => {
                self.on_rayon(|this| {
                    this.read()
                        .inspect_err(|e| warn!("couldn't name the pages changed: {e}"))
                        .ok()
                        .map(|(_, index)| index)
                })
                .await
            }
            _ => None,
        };
        drop(turn);
        let call = Call {
            client,
            tool,
            arguments,
            error: refusal(&answer),
            changes,
            index,
        };
        // What is told may well be slow: it is the app's log, written to disk.
        let told = Arc::clone(&watch.told);
        offload(move || told(call)).await;
        answer
    }
}

fn unknown_tool() -> ErrorData {
    ErrorData::invalid_params("tool not found", None)
}

/// Why a call didn't do what it was asked, if it didn't.
fn refusal(answer: &Result<CallToolResponse, ErrorData>) -> Option<String> {
    match answer {
        Err(e) => Some(e.message.to_string()),
        Ok(CallToolResponse::Complete(result)) if result.is_error == Some(true) => Some(
            result
                .content
                .iter()
                .filter_map(|c| c.as_text())
                .map(|t| t.text.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        Ok(_) => None,
    }
}

/// The tools over several graphs at once, for a client that has one
/// connection to talk to them all.
///
/// Each tool is the one [`Mcp`] offers, with one more argument, `graph`, naming
/// the graph it applies to: a call that doesn't say, or names a graph that
/// isn't here, is told which there are. Over a single graph nothing changes,
/// so a client that has only ever had one needn't be taught about the rest.
#[derive(Debug, Clone)]
pub struct Several {
    graphs: Arc<Vec<(String, Mcp)>>,
}

/// What the `graph` argument is called.
const GRAPH_ARG: &str = "graph";

impl Several {
    /// The tools over each of `graphs`, named as given.
    ///
    /// # Panics
    ///
    /// If there are no graphs: there would be nothing to serve.
    #[must_use]
    pub fn new(graphs: Vec<(String, Peer)>, access: Access) -> Self {
        assert!(!graphs.is_empty(), "there must be a graph to serve");
        let graphs = graphs
            .into_iter()
            .map(|(name, peer)| (name, Mcp::new(peer, access)))
            .collect();
        Self {
            graphs: Arc::new(graphs),
        }
    }

    fn several(&self) -> bool {
        self.graphs.len() > 1
    }

    fn names(&self) -> String {
        let names: Vec<&str> = self.graphs.iter().map(|(n, _)| n.as_str()).collect();
        names.join(", ")
    }

    /// `tool` told about the `graph` argument.
    fn naming(&self, mut tool: Tool) -> Tool {
        let mut schema = (*tool.input_schema).clone();
        let mut property = Map::new();
        property.insert("type".into(), "string".into());
        property.insert(
            "enum".into(),
            self.graphs.iter().map(|(n, _)| n.as_str()).collect(),
        );
        property.insert("description".into(), "Which graph this applies to.".into());
        let properties = schema
            .entry("properties")
            .or_insert_with(|| Map::new().into());
        if let Some(properties) = properties.as_object_mut() {
            properties.insert(GRAPH_ARG.into(), property.into());
        }
        let required = schema
            .entry("required")
            .or_insert_with(|| Vec::<Value>::new().into());
        if let Some(required) = required.as_array_mut() {
            required.push(GRAPH_ARG.into());
        }
        tool.input_schema = Arc::new(schema);
        tool
    }
}

impl ServerHandler for Several {
    fn get_info(&self) -> ServerConfig {
        let mut info = ServerHandler::get_info(&self.graphs[0].1);
        if self.several() {
            let said = info.instructions.take().unwrap_or_default();
            info.instructions = Some(format!(
                "{said} This server holds several graphs ({}): every tool takes `graph`, \
                 which says which one it applies to.",
                self.names()
            ));
        }
        info
    }

    async fn list_tools(
        &self,
        request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let mut listed = ServerHandler::list_tools(&self.graphs[0].1, request, context).await?;
        if self.several() {
            listed.tools = listed.tools.into_iter().map(|t| self.naming(t)).collect();
        }
        Ok(listed)
    }

    async fn call_tool(
        &self,
        mut request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let mcp = if self.several() {
            let asked = request
                .arguments
                .as_mut()
                .and_then(|args| args.remove(GRAPH_ARG));
            let found = asked
                .as_ref()
                .and_then(|name| name.as_str())
                .and_then(|name| self.graphs.iter().find(|(n, _)| n == name));
            let Some((_, mcp)) = found else {
                let said = format!("say which graph, with `graph`: one of {}", self.names());
                return Ok(CallToolResult::error(vec![ContentBlock::text(said)]).into());
            };
            mcp
        } else {
            &self.graphs[0].1
        };
        ServerHandler::call_tool(mcp, request, context).await
    }
}

/// Serves MCP over this process's standard input and output until the client
/// closes its end or `stop` finishes.
///
/// Standard output carries the protocol and nothing else, so nothing may print
/// to it while this runs: the log goes to standard error.
pub async fn serve_stdio(
    graphs: Vec<(String, Peer)>,
    access: Access,
    stop: impl Future<Output = ()>,
) -> anyhow::Result<()> {
    let service = Several::new(graphs, access).serve(stdio_pipes()).await?;
    let token = service.cancellation_token();
    let waiting = service.waiting();
    tokio::pin!(waiting);
    tokio::select! {
        result = &mut waiting => { result?; }
        () = stop => {
            debug!("stopping the MCP server");
            token.cancel();
            waiting.await?;
        }
    }
    Ok(())
}

/// Who may use the HTTP server.
#[derive(Debug, Clone)]
pub enum Auth {
    /// Anyone who can reach the port.
    Open,
    /// Only a request that says `Authorization: Bearer <key>`.
    Key(String),
}

impl Auth {
    /// Whether a request's `Authorization` header lets it in.
    fn admits(&self, header: Option<&str>) -> bool {
        match self {
            Self::Open => true,
            Self::Key(key) => header
                .and_then(|value| {
                    let (scheme, token) = value.split_once(' ')?;
                    scheme.eq_ignore_ascii_case("bearer").then_some(token)
                })
                .is_some_and(|token| same_bytes(token.trim().as_bytes(), key.as_bytes())),
        }
    }
}

/// Whether two byte strings are equal, taking as long whatever the first
/// difference is, so that a client can't find a key out a byte at a time.
fn same_bytes(a: &[u8], b: &[u8]) -> bool {
    let mut difference = a.len() ^ b.len();
    for (x, y) in a.iter().zip(b) {
        difference |= usize::from(x ^ y);
    }
    difference == 0
}

/// The answer to a request that didn't present the key.
fn unauthorised() -> hyper::Response<http_body_util::combinators::BoxBody<Bytes, Infallible>> {
    let mut response =
        hyper::Response::new(Full::new(Bytes::from_static(b"unauthorised\n")).boxed());
    *response.status_mut() = hyper::StatusCode::UNAUTHORIZED;
    response.headers_mut().insert(
        WWW_AUTHENTICATE,
        hyper::header::HeaderValue::from_static("Bearer"),
    );
    response
}

/// Serves MCP over streamable HTTP on `listener` until `stop` finishes.
///
/// One graph is served at any path. Several are each served at `/NAME`, named
/// as given, and any other path is a 404 that lists the names.
///
/// With [`Auth::Open`] there is no authentication: whoever can reach the port
/// can do what the tools allow, so bind it to loopback or put something in
/// front of it. [`Auth::Key`] turns away a request without the key, before it
/// reaches MCP; the key travels in the clear, so it guards against other
/// programs on the machine and not against anyone who can watch the network.
/// Requests are refused unless their `Host` is loopback or one of
/// `allowed_hosts`, which stops a web page from reaching a local server by
/// rebinding its DNS name.
pub async fn serve_http(
    graphs: Vec<(String, Peer)>,
    level: Level,
    listener: TcpListener,
    allowed_hosts: Vec<String>,
    auth: Auth,
    watch: Option<Watch>,
    stop: impl Future<Output = ()>,
) -> anyhow::Result<()> {
    let mut config = StreamableHttpServerConfig::default();
    config.allowed_hosts.extend(allowed_hosts);
    let token = config.cancellation_token.clone();
    let alone = graphs.len() == 1;
    let names: Arc<Vec<String>> = Arc::new(graphs.iter().map(|(n, _)| n.clone()).collect());
    let services: Arc<Vec<_>> = Arc::new(
        graphs
            .into_iter()
            .map(|(name, peer)| {
                let mcp = Mcp::at(peer, level.clone());
                let mcp = match &watch {
                    Some(watch) => mcp.watched(watch.clone()),
                    None => mcp,
                };
                // Made once, and cloned for each request, so that they share
                // the index.
                let service = StreamableHttpService::new(
                    move || {
                        let mut mcp = mcp.clone();
                        mcp.session = watch::Sender::new(());
                        // Only a change made from now on is news to this client.
                        if let Level::Changing(level) = &mut mcp.level {
                            level.mark_unchanged();
                        }
                        Ok(mcp)
                    },
                    Arc::new(LocalSessionManager::default()),
                    config.clone(),
                );
                (name, service)
            })
            .collect(),
    );
    let auth = Arc::new(auth);
    tokio::pin!(stop);
    let mut connections = JoinSet::new();
    loop {
        let stream = tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => stream,
                Err(e) => {
                    // Running out of file descriptors, say: not the end of the server.
                    warn!("accepting a connection failed: {e}");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    continue;
                }
            },
            () = &mut stop => break,
        };
        let (services, names, auth) =
            (Arc::clone(&services), Arc::clone(&names), Arc::clone(&auth));
        // Finished connections are collected as we go, so the set stays small.
        while connections.try_join_next().is_some() {}
        connections.spawn(async move {
            let handler = service_fn(move |request: hyper::Request<_>| {
                let (services, names, auth) =
                    (Arc::clone(&services), Arc::clone(&names), Arc::clone(&auth));
                async move {
                    let header = request
                        .headers()
                        .get(AUTHORIZATION)
                        .and_then(|value| value.to_str().ok());
                    if !auth.admits(header) {
                        return Ok::<_, Infallible>(unauthorised());
                    }
                    let found = if alone {
                        services.first()
                    } else {
                        let wanted = request.uri().path().trim_start_matches('/');
                        let wanted = wanted.split('/').next().unwrap_or_default();
                        let wanted = percent_decoded(wanted);
                        services
                            .iter()
                            .find(|(name, _)| Some(name) == wanted.as_ref())
                    };
                    Ok(match found {
                        Some((_, service)) => service.handle(request).await,
                        None => unknown_graph(&services[0].1, request, &names).await,
                    })
                }
            });
            let connection = http1::Builder::new().serve_connection(TokioIo::new(stream), handler);
            if let Err(e) = connection.await {
                debug!("an MCP connection ended badly: {e}");
            }
        });
    }
    debug!("stopping the MCP server");
    token.cancel();
    // A tool call that began before the stop may still be changing the graph,
    // and the caller saves as soon as this returns, as it does after stdio.
    // A connection that won't end must not hold the node up for ever.
    let drained = tokio::time::timeout(SHUTDOWN_GRACE, async {
        while connections.join_next().await.is_some() {}
    })
    .await;
    if drained.is_err() {
        warn!("some MCP connections were still open when the node stopped");
    }
    Ok(())
}

/// How long a stopping HTTP server waits for its connections to finish.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

/// What a request for a graph that isn't here is told: where the graphs are.
fn not_found(
    names: &[String],
) -> hyper::Response<http_body_util::combinators::BoxBody<Bytes, Infallible>> {
    let said = format!(
        "there is no such graph: ask for one of {}\n",
        names
            .iter()
            .map(|n| format!("/{n}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let mut response = hyper::Response::new(Full::new(Bytes::from(said)).boxed());
    *response.status_mut() = hyper::StatusCode::NOT_FOUND;
    response
}

/// `segment` with its `%XX` escapes undone, if that leaves text: a directory
/// called `Work Notes` is asked for as `/Work%20Notes`.
fn percent_decoded(segment: &str) -> Option<String> {
    let mut out = Vec::with_capacity(segment.len());
    let mut bytes = segment.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let hex = [bytes.next()?, bytes.next()?];
            out.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
        } else {
            out.push(byte);
        }
    }
    String::from_utf8(out).ok()
}

/// The answer to a request for a graph that isn't here.
///
/// Which graphs there are is only said to a `Host` the service would answer,
/// so that a web page can't learn the names by rebinding its DNS name. The
/// service does that check itself, and the request is put to it as a
/// `DELETE` of no session, which it answers without doing anything: a refusal
/// is passed on, anything else is the 404.
async fn unknown_graph<B>(
    service: &StreamableHttpService<Mcp, LocalSessionManager>,
    request: hyper::Request<B>,
    names: &[String],
) -> hyper::Response<http_body_util::combinators::BoxBody<Bytes, Infallible>> {
    let (mut parts, _) = request.into_parts();
    parts.method = hyper::Method::DELETE;
    parts.headers.remove("mcp-session-id");
    let probe = service
        .handle(hyper::Request::from_parts(
            parts,
            http_body_util::Empty::<Bytes>::new(),
        ))
        .await;
    if probe.status() == hyper::StatusCode::FORBIDDEN {
        probe
    } else {
        not_found(names)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::Arc;

    use quiddity_core::Graph;

    use super::{Access, Mcp, failure, percent_decoded};
    use crate::{Allowed, Peer};

    #[test]
    fn the_index_is_built_again_only_once_the_graph_has_changed() {
        let peer = Peer::new(Graph::new(), Allowed::Only(HashSet::new()), "me");
        let mcp = Mcp::new(peer.clone(), Access::ReadOnly);
        let (_, first) = mcp.read().unwrap();
        let (_, again) = mcp.clone().read().unwrap();
        assert!(Arc::ptr_eq(&first, &again));

        // Seen before it is committed, as another writer may be part way through.
        let page = peer.graph().create_block(None, None, "Summit").unwrap();
        let (_, changed) = mcp.read().unwrap();
        assert_eq!(changed.named("Summit"), [page]);
        let (_, after) = mcp.read().unwrap();
        assert!(Arc::ptr_eq(&changed, &after));
    }

    /// The model corrects itself from what a tool says went wrong.
    #[test]
    fn a_failure_says_what_went_wrong() {
        assert_eq!(failure("no such page"), "no such page");
    }

    #[test]
    fn escapes_are_undone_once_and_bad_ones_match_nothing() {
        assert_eq!(
            percent_decoded("Work%20Notes").as_deref(),
            Some("Work Notes")
        );
        assert_eq!(percent_decoded("a%2Fb").as_deref(), Some("a/b"));
        assert_eq!(percent_decoded("%2520").as_deref(), Some("%20"));
        assert_eq!(percent_decoded("plain").as_deref(), Some("plain"));
        assert_eq!(percent_decoded("é%C3%A9").as_deref(), Some("éé"));
        assert_eq!(percent_decoded("%"), None);
        assert_eq!(percent_decoded("%4"), None);
        assert_eq!(percent_decoded("%zz"), None);
        assert_eq!(percent_decoded("%ff"), None);
    }
}
