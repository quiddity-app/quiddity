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
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::tool::ToolCallContext;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ListToolsResult,
    PaginatedRequestParams, ServerConfig, Tool,
};
use rmcp::serde_json::{Map, Value};
use rmcp::service::RequestContext;
use rmcp::transport::stdio_pipes;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{
    ErrorData, RoleServer, ServerHandler, ServiceExt, schemars, tool, tool_handler, tool_router,
};
use serde::Deserialize;
use tokio::net::TcpListener;
use tokio::sync::Mutex;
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

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct SearchArgs {
    /// Text to look for, ignoring case and accents. Matches page names and
    /// the text of blocks.
    query: String,
    /// The most pages to return (default 20, at most 200).
    limit: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct PageArgs {
    /// The page's name or one of its aliases, ignoring case.
    name: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct JournalArgs {
    /// The day, written `2026-10-25`. Today (UTC) if left out.
    date: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct QueryArgs {
    /// A Quiddity query: `#type(person)` pages with that property value,
    /// `#key` pages with the property at all, `Name` or `[[Name]]` pages
    /// called that, combined with `&` (and), `|` (or), `~` (not) and
    /// parentheses: `#type(person) & ~#archived`.
    query: String,
    /// The most pages to return (default 20, at most 200).
    limit: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ListArgs {
    /// How many pages to skip, in natural order by name (default 0). The order
    /// changed from plain alphabetical in an upgrade, so start again from 0
    /// rather than resuming a listing begun on an older server.
    offset: Option<usize>,
    /// The most pages to return (default 20, at most 200).
    limit: Option<usize>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct AppendJournalArgs {
    /// The text of the new block. Markdown, with `[[links]]` and `#tags`.
    text: String,
    /// The day, written `2026-10-25`. Today (UTC) if left out. The journal
    /// is made if there is none for that day.
    date: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct AppendPageArgs {
    /// The page's name or one of its aliases. It must exist: use
    /// `create_page` for a new one.
    page: String,
    /// The text of the new block, added at the end of the page.
    text: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct CreatePageArgs {
    /// The new page's name: one line, and not the name of a page already
    /// there.
    name: String,
    /// What the page holds, as a Markdown outline: `- ` bullets, children
    /// indented under their parent. Optional.
    outline: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct BlocksArgs {
    /// The page's name or one of its aliases.
    page: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct EditBlockArgs {
    /// The block's ID, as `list_blocks` shows it.
    id: String,
    /// What the block's text becomes. Replaces all of it.
    text: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct BlockArgs {
    /// The block's ID, as `list_blocks` shows it.
    id: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct AppendToBlockArgs {
    /// The block's ID, as `list_blocks` shows it.
    id: String,
    /// The text of the new block, added as the last child of that block.
    text: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct RenamePageArgs {
    /// The page's present name or one of its aliases.
    page: String,
    /// Its new name: one line, and not the name of another page. The old name
    /// stays as an alias, so links to it still work.
    new_name: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct AddPropertyArgs {
    /// The page's name or one of its aliases.
    page: String,
    /// The entry to add: one line, `key:: value`, `#tag` or a `##` line.
    entry: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct EditPropertyArgs {
    /// The page's name or one of its aliases.
    page: String,
    /// The entry to change: the whole line, as `get_page` shows it.
    entry: String,
    /// What the line becomes, `key:: value` in full and not only the value.
    new_entry: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct RemovePropertyArgs {
    /// The page's name or one of its aliases.
    page: String,
    /// The entry to remove: the whole line, as `get_page` shows it.
    entry: String,
}

/// What the tools may do to what is already in the graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

/// The tools an assistant is given, over one peer's graph.
#[derive(Debug, Clone)]
pub struct Mcp {
    peer: Peer,
    tool_router: ToolRouter<Self>,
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
        let tool_router = match access {
            Access::ReadOnly => Self::reading(),
            Access::AddOnly => Self::reading() + Self::adding(),
            Access::EditProperties => Self::reading() + Self::adding() + Self::describing(),
            Access::Editable => {
                Self::reading() + Self::adding() + Self::describing() + Self::editing()
            }
        };
        Self {
            peer,
            tool_router,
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

/// The tools that read, which every [`Access`] offers. A tool belongs to the
/// block it is written in, so there is no list to leave one out of.
#[tool_router(router = reading)]
impl Mcp {
    #[tool(
        description = "Find pages by text: the pages whose name, or whose blocks, contain it, \
                       with the matching blocks. Pages named for it come first.",
        annotations(read_only_hint = true)
    )]
    async fn search(&self, Parameters(args): Parameters<SearchArgs>) -> Result<String, Failure> {
        self.on_rayon(move |this| {
            let (graph, index) = this.read()?;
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
        })
        .await
    }

    #[tool(
        description = "Read a page: its properties and blocks as a Markdown outline, and the \
                       pages that link to it.",
        annotations(read_only_hint = true)
    )]
    async fn get_page(&self, Parameters(args): Parameters<PageArgs>) -> Result<String, Failure> {
        self.on_rayon(move |this| {
            let (graph, index) = this.read()?;
            show(graph, &index, page(&index, &args.name)?)
        })
        .await
    }

    #[tool(
        description = "Read a day's journal, as get_page does a page. Today (UTC) if no day is given.",
        annotations(read_only_hint = true)
    )]
    async fn get_journal(
        &self,
        Parameters(args): Parameters<JournalArgs>,
    ) -> Result<String, Failure> {
        self.on_rayon(move |this| {
            let (graph, index) = this.read()?;
            let date = day(args.date.as_deref())?;
            match index.journal(date) {
                Some(entity) => show(graph, &index, entity),
                None => Ok(format!("There is no journal for {date} yet.")),
            }
        })
        .await
    }

    #[tool(
        description = "List the pages that a query finds, by name.",
        annotations(read_only_hint = true)
    )]
    async fn query(&self, Parameters(args): Parameters<QueryArgs>) -> Result<String, Failure> {
        self.on_rayon(move |this| {
            let (_, index) = this.read()?;
            let query =
                parse_query(&args.query).map_err(|e| format!("can't read the query: {e}"))?;
            let found = index.query(&query);
            let shown: Vec<_> = found.iter().copied().take(limit(args.limit)).collect();
            Ok(names(&index, &shown, found.len(), "pages found"))
        })
        .await
    }

    #[tool(
        description = "List the pages, in natural order by name (so 9 comes before 10), a page of them at a time.",
        annotations(read_only_hint = true)
    )]
    async fn list_pages(&self, Parameters(args): Parameters<ListArgs>) -> Result<String, Failure> {
        self.on_rayon(move |this| {
            let (_, index) = this.read()?;
            let mut all: Vec<_> = index.entities().map(|e| (e.name.clone(), e.id)).collect();
            all.sort_by(|(a, x), (b, y)| natural_cmp(a, b).then_with(|| x.cmp(y)));
            let shown: Vec<_> = all
                .iter()
                .skip(args.offset.unwrap_or(0))
                .take(limit(args.limit))
                .map(|&(_, id)| id)
                .collect();
            Ok(names(&index, &shown, all.len(), "pages"))
        })
        .await
    }
}

/// The tools that add, which [`Access::ReadOnly`] leaves out.
#[tool_router(router = adding)]
impl Mcp {
    #[tool(
        description = "Add a block at the end of a day's journal, making the journal if \
                       there is none. The place for notes and things to remember. Today (UTC) \
                       if no day is given.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn append_to_journal(
        &self,
        Parameters(args): Parameters<AppendJournalArgs>,
    ) -> Result<String, Failure> {
        self.on_rayon(move |this| {
            let (graph, index) = this.write()?;
            let text = block_text(&args.text)?;
            let date = day(args.date.as_deref())?;
            let journal = ensure_journal(graph, &index, date).map_err(failure)?;
            graph
                .create_block(Some(journal), None, text)
                .map_err(failure)?;
            this.wrote();
            Ok(format!("Added to the journal for {date}."))
        })
        .await
    }

    #[tool(
        description = "Add a block at the end of an existing page.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn append_to_page(
        &self,
        Parameters(args): Parameters<AppendPageArgs>,
    ) -> Result<String, Failure> {
        self.on_rayon(move |this| {
            let (graph, index) = this.write()?;
            let text = block_text(&args.text)?;
            let entity = page(&index, &args.page)?;
            graph
                .create_block(Some(entity), None, text)
                .map_err(failure)?;
            this.wrote();
            Ok(format!("Added to {}.", args.page.trim()))
        })
        .await
    }

    #[tool(
        description = "Make a new page. It is refused if a page or an alias already has the \
                       name, so nothing is overwritten.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn create_page(
        &self,
        Parameters(args): Parameters<CreatePageArgs>,
    ) -> Result<String, Failure> {
        self.on_rayon(move |this| {
            let (graph, index) = this.write()?;
            let name = args.name.trim();
            if name.is_empty() || name.contains('\n') {
                return Err("a page's name is one line, and not empty".to_owned());
            }
            if !index.named(name).is_empty() {
                return Err(format!(
                    "{name:?} is already the name of a page: use append_to_page to add to it"
                ));
            }
            let mut outline = parse_outline(args.outline.as_deref().unwrap_or(""), Indent::Auto);
            outline.title = Some(name.to_owned());
            import_outline(graph, &outline, name).map_err(failure)?;
            this.wrote();
            Ok(format!("Made the page {name}."))
        })
        .await
    }
}

/// The tools that change what a page says about itself, its properties and its
/// name, and nothing else on it: [`Access::EditProperties`] and up.
#[tool_router(router = describing)]
impl Mcp {
    #[tool(
        description = "Add an entry to a page's properties, which are the lines at the top of \
                       get_page's outline.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn add_property(
        &self,
        Parameters(args): Parameters<AddPropertyArgs>,
    ) -> Result<String, Failure> {
        self.on_rayon(move |this| {
            let (graph, index) = this.write()?;
            let entity = page(&index, &args.page)?;
            let added = graph
                .add_entry(entity, &args.entry)
                .map_err(entry_failure)?;
            this.wrote();
            let (entry, page) = (args.entry.trim(), args.page.trim());
            Ok(if added {
                format!("Added {entry:?} to the properties of {page}.")
            } else {
                format!("{entry:?} is already in the properties of {page}.")
            })
        })
        .await
    }

    #[tool(
        description = "Change an entry in a page's properties, in its place. The title is \
                       changed with rename_page.",
        annotations(read_only_hint = false, destructive_hint = true)
    )]
    async fn edit_property(
        &self,
        Parameters(args): Parameters<EditPropertyArgs>,
    ) -> Result<String, Failure> {
        self.on_rayon(move |this| {
            let (graph, index) = this.write()?;
            let entity = page(&index, &args.page)?;
            graph
                .replace_entry(entity, &args.entry, &args.new_entry)
                .map_err(entry_failure)?;
            this.wrote();
            Ok(format!(
                "Changed {:?} to {:?} on {}.",
                args.entry.trim(),
                args.new_entry.trim(),
                args.page.trim()
            ))
        })
        .await
    }

    #[tool(
        description = "Remove an entry from a page's properties.",
        annotations(read_only_hint = false, destructive_hint = true)
    )]
    async fn remove_property(
        &self,
        Parameters(args): Parameters<RemovePropertyArgs>,
    ) -> Result<String, Failure> {
        self.on_rayon(move |this| {
            let (graph, index) = this.write()?;
            let entity = page(&index, &args.page)?;
            graph
                .remove_entry(entity, &args.entry)
                .map_err(entry_failure)?;
            this.wrote();
            Ok(format!(
                "Removed {:?} from {}.",
                args.entry.trim(),
                args.page.trim()
            ))
        })
        .await
    }

    #[tool(
        description = "Rename a page, which changes its title. The old name stays as an alias, \
                       so links to it still work. A day's journal can't be renamed.",
        annotations(read_only_hint = false, destructive_hint = true)
    )]
    async fn rename_page(
        &self,
        Parameters(args): Parameters<RenamePageArgs>,
    ) -> Result<String, Failure> {
        self.on_rayon(move |this| {
            let (graph, index) = this.write()?;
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
            this.wrote();
            Ok(if changed {
                format!("Renamed {} to {name}.", args.page.trim())
            } else {
                format!("{name} is already its name.")
            })
        })
        .await
    }
}

/// Why an entry wasn't changed, naming the tool that does what was meant.
fn entry_failure(e: EntryError) -> Failure {
    match e {
        EntryError::Title => {
            "the title is the page's name, not one of its properties: use rename_page".to_owned()
        }
        e => failure(e),
    }
}

/// The tools only [`Access::Editable`] offers: those that change or delete,
/// and those that are only of use with them.
#[tool_router(router = editing)]
impl Mcp {
    #[tool(
        description = "Editable only. A page's blocks as an outline, each with the ID that \
                       edit_block, append_to_block and delete_block take.",
        annotations(read_only_hint = true)
    )]
    async fn list_blocks(
        &self,
        Parameters(args): Parameters<BlocksArgs>,
    ) -> Result<String, Failure> {
        self.on_rayon(move |this| {
            let (graph, index) = this.read()?;
            let entity = page(&index, &args.page)?;
            let mut out = String::new();
            for block in graph.children(entity) {
                list(graph, block, 0, &mut out)?;
            }
            Ok(out)
        })
        .await
    }

    #[tool(
        description = "Editable only. Replace the text of a block, which keeps its place, \
                       children and ID.",
        annotations(read_only_hint = false, destructive_hint = true)
    )]
    async fn edit_block(
        &self,
        Parameters(args): Parameters<EditBlockArgs>,
    ) -> Result<String, Failure> {
        self.on_rayon(move |this| {
            let (graph, _) = this.write()?;
            let block = inner_block(graph, &args.id)?;
            let text = block_text(&args.text)?;
            graph.set_text(block, text).map_err(failure)?;
            this.wrote();
            Ok(format!("Changed block {}.", args.id.trim()))
        })
        .await
    }

    #[tool(
        description = "Editable only. Add a block as the last child of another block.",
        annotations(read_only_hint = false, destructive_hint = false)
    )]
    async fn append_to_block(
        &self,
        Parameters(args): Parameters<AppendToBlockArgs>,
    ) -> Result<String, Failure> {
        self.on_rayon(move |this| {
            let (graph, _) = this.write()?;
            let parent = inner_block(graph, &args.id)?;
            let text = block_text(&args.text)?;
            graph
                .create_block(Some(parent), None, text)
                .map_err(failure)?;
            this.wrote();
            Ok(format!("Added under block {}.", args.id.trim()))
        })
        .await
    }

    #[tool(
        description = "Editable only. Delete a block and everything under it.",
        annotations(read_only_hint = false, destructive_hint = true)
    )]
    async fn delete_block(
        &self,
        Parameters(args): Parameters<BlockArgs>,
    ) -> Result<String, Failure> {
        self.on_rayon(move |this| {
            let (graph, _) = this.write()?;
            let block = inner_block(graph, &args.id)?;
            graph.delete_block(block).map_err(failure)?;
            this.wrote();
            Ok(format!("Deleted block {}.", args.id.trim()))
        })
        .await
    }

    #[tool(
        description = "Editable only. Delete a page and all its blocks, by putting it in the \
                       trash, where the user can put it back. Links to it are left as they \
                       are and point at nothing.",
        annotations(read_only_hint = false, destructive_hint = true)
    )]
    async fn delete_page(&self, Parameters(args): Parameters<PageArgs>) -> Result<String, Failure> {
        self.on_rayon(move |this| {
            let (graph, index) = this.write()?;
            let entity = page(&index, &args.name)?;
            graph
                .trash(&index, &BTreeSet::from([entity]), Some(Timestamp::now()))
                .map_err(failure)?;
            this.wrote();
            Ok(format!("Put the page {} in the trash.", args.name.trim()))
        })
        .await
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
/// block: that is the page, whose name is changed by `rename_page` and which
/// `delete_page` deletes.
fn inner_block(graph: &Graph, id: &str) -> Result<BlockId, Failure> {
    let block: BlockId = id
        .trim()
        .parse()
        .map_err(|_| format!("{id:?} is not a block ID: `list_blocks` shows them"))?;
    if !graph.contains(block) || graph.is_trashed(block) {
        return Err(format!("there is no block {id}: `list_blocks` shows them"));
    }
    if graph.parent(block).is_none() {
        return Err(format!(
            "{id} is a page, not a block of one: use rename_page or delete_page"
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

#[tool_handler(
    router = self.tool_router,
    name = "quiddity",
    instructions = "A Quiddity graph: pages (entities) made of blocks, linked with [[double \
                    brackets]]. Read with search, get_page, get_journal, query and list_pages. \
                    Add with append_to_journal, append_to_page and create_page. If they are \
                    offered, add_property, edit_property, remove_property and rename_page \
                    change a page's properties and title, and list_blocks, edit_block, \
                    append_to_block, delete_block and delete_page change the rest. Unless a \
                    tool for it is offered, nothing can be changed or deleted from here. \
                    Changes sync to the user's other devices."
)]
#[allow(
    unknown_lints,
    reason = "unused_async_trait_impl is newer than the toolchain some environments carry"
)]
#[allow(
    clippy::unused_async_trait_impl,
    reason = "the macro writes `async fn` for handlers that, here, never await"
)]
impl ServerHandler for Mcp {
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let Some(watch) = &self.watch else {
            let call = ToolCallContext::new(self, request, context);
            return self.tool_router.call(call).await;
        };
        let client = context
            .peer
            .peer_info()
            .map(|info| info.client_info.name.clone());
        let tool = request.name.to_string();
        let arguments = request.arguments.clone().unwrap_or_default();
        let turn = watch.turn.lock().await;
        let graph = self.graph();
        graph.commit();
        let node = graph.node_id();
        let before = graph.version().count_of(node);
        let answer = self
            .tool_router
            .call(ToolCallContext::new(self, request, context))
            .await;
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
    access: Access,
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
                let mcp = Mcp::new(peer, access);
                let mcp = match &watch {
                    Some(watch) => mcp.watched(watch.clone()),
                    None => mcp,
                };
                // Made once, and cloned for each request, so that they share
                // the index.
                let service = StreamableHttpService::new(
                    move || Ok(mcp.clone()),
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
