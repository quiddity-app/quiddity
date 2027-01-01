//! The MCP tools, called as a client would over a stream.
#![expect(clippy::unwrap_used, reason = "a test failing to set up should panic")]

use parking_lot::Mutex;
use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use quiddity_core::{BlockChange, Graph, Index, create_journal};
use quiddity_node::mcp::{Access, Call, Level, Mcp, Several, Watch};
use quiddity_node::{Allowed, Peer};
use rmcp::model::CallToolRequestParams;
use rmcp::service::RunningService;
use rmcp::{RoleClient, ServiceExt, object};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot, watch};

type Client = RunningService<RoleClient, ()>;

/// A graph with two people, a place they met, and a journal.
fn graph() -> Graph {
    let graph = Graph::new();
    for (name, blocks) in [
        (
            "Jane",
            &["type:: person", "Met at [[Summit]] last year"][..],
        ),
        ("Summit", &["A conference in Edinburgh"]),
        ("Alice", &["type:: person"]),
    ] {
        let entity = graph.create_block(None, None, name).unwrap();
        for text in blocks {
            graph.create_block(Some(entity), None, text).unwrap();
        }
    }
    create_journal(&graph, "2026-10-25".parse().unwrap()).unwrap();
    graph.commit();
    graph
}

/// The server over `graph`, and a client connected to it.
async fn connect(graph: Graph) -> (Peer, Client) {
    connect_as(graph, Access::AddOnly).await
}

/// As `connect`, with the given access.
async fn connect_as(graph: Graph, access: Access) -> (Peer, Client) {
    let peer = Peer::new(graph, Allowed::Only(HashSet::new()), "me");
    let (server, client) = tokio::io::duplex(64 * 1024);
    let handler = Mcp::new(peer.clone(), access);
    tokio::spawn(async move { handler.serve(server).await.unwrap().waiting().await });
    (peer, ().serve(client).await.unwrap())
}

/// Calls a tool: whether it failed, and what it said.
async fn call(client: &Client, tool: &'static str, args: serde_json::Value) -> (bool, String) {
    match args {
        serde_json::Value::Object(args) => call_named(client, tool, args).await,
        other => panic!("arguments are an object, not {other}"),
    }
}

/// As `call`, for a name read from the listing.
async fn call_named(
    client: &Client,
    tool: &str,
    args: serde_json::Map<String, serde_json::Value>,
) -> (bool, String) {
    // A tool that panics never answers, so a mutant that makes one panic would
    // wait out cargo-mutants' timeout; failing here is quicker, and counts as caught.
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        client.call_tool(CallToolRequestParams::new(tool.to_owned()).with_arguments(args)),
    )
    .await
    .unwrap_or_else(|_| panic!("{tool} did not answer"))
    .unwrap();
    let text = result
        .content
        .iter()
        .filter_map(|c| c.as_text())
        .map(|t| t.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    (result.is_error == Some(true), text)
}

async fn ok(client: &Client, tool: &'static str, args: serde_json::Value) -> String {
    let (failed, text) = call(client, tool, args).await;
    assert!(!failed, "{tool} failed: {text}");
    text
}

async fn refused(client: &Client, tool: &'static str, args: serde_json::Value) -> String {
    let (failed, text) = call(client, tool, args).await;
    assert!(failed, "{tool} should have failed, and said: {text}");
    text
}

/// What the server offers, each as a tool and one of its operations.
async fn offered(client: &Client) -> Vec<String> {
    let mut offered = Vec::new();
    for tool in client.list_all_tools().await.unwrap() {
        for op in tool.input_schema["properties"]["op"]["enum"]
            .as_array()
            .unwrap()
        {
            offered.push(format!("{} {}", tool.name, op.as_str().unwrap()));
        }
    }
    offered.sort();
    offered
}

/// The text of the blocks under the page called `name`.
fn blocks(peer: &Peer, name: &str) -> Vec<String> {
    let graph = peer.graph();
    let index = Index::build(graph).unwrap();
    let page = index.named(name)[0];
    graph
        .children(page)
        .into_iter()
        .map(|b| graph.text(b).unwrap())
        .collect()
}

/// What a client asks its user's leave by.
#[tokio::test]
async fn only_the_tool_that_reads_is_marked_read_only() {
    let (_, client) = connect_as(graph(), Access::Editable).await;
    let mut hints: Vec<_> = client
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|t| {
            let hints = t.annotations.unwrap();
            (
                t.name.to_string(),
                hints.read_only_hint,
                hints.destructive_hint,
            )
        })
        .collect();
    hints.sort();
    let hint = |name: &str, read_only, destructive| (name.to_owned(), Some(read_only), destructive);
    assert_eq!(
        hints,
        [
            hint("add", false, Some(false)),
            hint("change", false, Some(true)),
            hint("delete", false, Some(true)),
            hint("read", true, None),
        ]
    );
}

#[tokio::test]
async fn adding_offers_nothing_that_changes_or_deletes() {
    let (_, client) = connect(graph()).await;
    assert_eq!(
        offered(&client).await,
        [
            "add append",
            "add journal",
            "add page",
            "read help",
            "read journal",
            "read list",
            "read page",
            "read query",
            "read search"
        ]
    );
}

#[tokio::test]
async fn search_puts_pages_named_for_it_first_and_shows_what_matched() {
    let (_, client) = connect(graph()).await;
    let found = ok(
        &client,
        "read",
        object!({ "op": "search",  "query": "SUMMIT" }).into(),
    )
    .await;
    assert!(found.starts_with("2 pages match"), "{found}");
    let (summit, jane) = (
        found.find("## Summit").unwrap(),
        found.find("## Jane").unwrap(),
    );
    // Jane comes first in the graph, but Summit is named for it.
    assert!(summit < jane, "{found}");
    assert!(found.contains("- Met at [[Summit]] last year"), "{found}");
    assert!(!found.contains("Alice"), "{found}");
    refused(
        &client,
        "read",
        object!({ "op": "search",  "query": "  " }).into(),
    )
    .await;
}

#[tokio::test]
async fn search_cuts_long_blocks_and_counts_the_ones_it_leaves_out() {
    let graph = graph();
    let page = Index::build(&graph).unwrap().named("Alice")[0];
    for i in 0..5 {
        let text = format!("needle {i} {}", "x".repeat(300));
        graph.create_block(Some(page), None, &text).unwrap();
    }
    let (_, client) = connect(graph).await;
    let found = ok(
        &client,
        "read",
        object!({ "op": "search",  "query": "needle" }).into(),
    )
    .await;
    assert_eq!(found.matches("- needle").count(), 3, "{found}");
    assert!(found.contains("(and 2 more blocks)"), "{found}");
    assert!(found.contains("…"), "{found}");
    assert!(!found.contains(&"x".repeat(250)), "{found}");

    // Nothing is left out when every match is shown, so nothing is said of it.
    let few = ok(
        &client,
        "read",
        object!({ "op": "search",  "query": "conference" }).into(),
    )
    .await;
    assert!(few.contains("- A conference in Edinburgh"), "{few}");
    assert!(!few.contains("more blocks"), "{few}");
}

#[tokio::test]
async fn a_page_is_its_outline_and_the_pages_that_link_to_it() {
    let (_, client) = connect(graph()).await;
    let page = ok(
        &client,
        "read",
        object!({ "op": "page",  "page": "summit" }).into(),
    )
    .await;
    assert!(page.contains("A conference in Edinburgh"), "{page}");
    assert!(page.contains("Linked from:\n- [[Jane]]"), "{page}");
    let jane = ok(
        &client,
        "read",
        object!({ "op": "page",  "page": "Jane" }).into(),
    )
    .await;
    assert!(jane.contains("type:: person"), "{jane}");
    assert!(!jane.contains("Linked from"), "{jane}");
    let said = refused(
        &client,
        "read",
        object!({ "op": "page",  "page": "Nobody" }).into(),
    )
    .await;
    assert!(said.contains("no page called"), "{said}");
}

#[tokio::test]
async fn a_name_two_pages_share_is_not_guessed_at() {
    let graph = graph();
    graph.create_block(None, None, "Alice").unwrap();
    let (_, client) = connect(graph).await;
    let said = refused(
        &client,
        "read",
        object!({ "op": "page",  "page": "alice" }).into(),
    )
    .await;
    assert!(said.contains("more than one"), "{said}");
}

#[tokio::test]
async fn queries_and_listings_name_pages() {
    let (_, client) = connect(graph()).await;
    let people = ok(
        &client,
        "read",
        object!({ "op": "query",  "query": "#type(person)" }).into(),
    )
    .await;
    assert_eq!(people, "2 pages found\n- Jane\n- Alice\n");
    let one = ok(
        &client,
        "read",
        object!({ "op": "query",  "query": "#type(person)", "limit": 1 }).into(),
    )
    .await;
    assert_eq!(one, "2 pages found\n- Jane\n");
    let said = refused(
        &client,
        "read",
        object!({ "op": "query",  "query": "#type(" }).into(),
    )
    .await;
    assert!(said.contains("can't read the query"), "{said}");

    let all = ok(&client, "read", object!({ "op": "list", }).into()).await;
    assert_eq!(all, "4 pages\n- 2026-10-25\n- Alice\n- Jane\n- Summit\n");
    let later = ok(
        &client,
        "read",
        object!({ "op": "list",  "offset": 1, "limit": 2 }).into(),
    )
    .await;
    assert_eq!(later, "4 pages\n- Alice\n- Jane\n");
}

#[tokio::test]
async fn a_listing_is_a_page_of_twenty_unless_asked_for_another_size() {
    let graph = graph();
    for i in 0..26 {
        graph
            .create_block(None, None, &format!("Page {i:02}"))
            .unwrap();
    }
    let (_, client) = connect(graph).await;
    let lines = |text: String| text.lines().count() - 1;
    assert_eq!(
        lines(ok(&client, "read", object!({ "op": "list", }).into()).await),
        20
    );
    // At least one, and as many as are asked for.
    assert_eq!(
        lines(
            ok(
                &client,
                "read",
                object!({ "op": "list",  "limit": 0 }).into()
            )
            .await
        ),
        1
    );
    assert_eq!(
        lines(
            ok(
                &client,
                "read",
                object!({ "op": "list",  "limit": 99 }).into()
            )
            .await
        ),
        30
    );
    let search = ok(
        &client,
        "read",
        object!({ "op": "search",  "query": "page", "limit": 0 }).into(),
    )
    .await;
    assert_eq!(search.matches("\n## ").count(), 1, "{search}");
}

#[tokio::test]
async fn a_journal_is_read_by_day() {
    let (_, client) = connect(graph()).await;
    let day = ok(
        &client,
        "read",
        object!({ "op": "journal",  "date": "2026-10-25" }).into(),
    )
    .await;
    assert!(day.contains("##journal(2026-10-25)"), "{day}");
    let none = ok(
        &client,
        "read",
        object!({ "op": "journal",  "date": "2026-10-26" }).into(),
    )
    .await;
    assert_eq!(none, "There is no journal for 2026-10-26 yet.");
    refused(
        &client,
        "read",
        object!({ "op": "journal",  "date": "yesterday" }).into(),
    )
    .await;
    // Today has no journal in this graph, whatever today is.
    let today = ok(&client, "read", object!({ "op": "journal", }).into()).await;
    assert!(today.starts_with("There is no journal for 20"), "{today}");
}

#[tokio::test]
async fn adding_to_a_journal_makes_it_and_tells_the_peer() {
    let (peer, client) = connect(graph()).await;
    let mut changes = peer.subscribe();
    changes.mark_unchanged();
    ok(
        &client,
        "add",
        object!({ "op": "journal",  "text": " Walked the dog ", "date": "2026-10-26" }).into(),
    )
    .await;
    assert!(changes.has_changed().unwrap(), "the saver was not told");
    ok(
        &client,
        "add",
        object!({ "op": "journal",  "text": "Then lunch", "date": "2026-10-26" }).into(),
    )
    .await;
    assert_eq!(
        blocks(&peer, "2026-10-26"),
        ["##journal(2026-10-26)", "Walked the dog", "Then lunch"]
    );
    // One journal for the day, not one for each note.
    assert_eq!(
        Index::build(peer.graph())
            .unwrap()
            .named("2026-10-26")
            .len(),
        1
    );
    refused(
        &client,
        "add",
        object!({ "op": "journal",  "text": "  " }).into(),
    )
    .await;
    refused(
        &client,
        "add",
        object!({ "op": "journal",  "text": "x", "date": "soon" }).into(),
    )
    .await;
}

#[tokio::test]
async fn adding_to_a_page_goes_at_the_end_and_never_makes_one() {
    let (peer, client) = connect(graph()).await;
    ok(
        &client,
        "add",
        object!({ "op": "append",  "page": "summit", "text": "Second day was better" }).into(),
    )
    .await;
    assert_eq!(
        blocks(&peer, "Summit"),
        ["A conference in Edinburgh", "Second day was better"]
    );
    let said = refused(
        &client,
        "add",
        object!({ "op": "append",  "page": "Nowhere", "text": "x" }).into(),
    )
    .await;
    assert!(said.contains("no page called"), "{said}");
    assert!(
        Index::build(peer.graph())
            .unwrap()
            .named("Nowhere")
            .is_empty()
    );
}

#[tokio::test]
async fn a_new_page_has_its_outline_and_an_old_one_is_left_alone() {
    let (peer, client) = connect(graph()).await;
    ok(
        &client,
        "add",
        object!({ "op": "page",  "page": " Trip ", "outline": "- Pack\n\t- Socks\n- Book train" })
            .into(),
    )
    .await;
    assert_eq!(blocks(&peer, "Trip"), ["Pack", "Book train"]);
    let graph = peer.graph();
    let index = Index::build(graph).unwrap();
    let pack = graph.children(index.named("Trip")[0])[0];
    assert_eq!(graph.text(graph.children(pack)[0]).unwrap(), "Socks");

    // An outline's own title doesn't rename the page.
    ok(
        &client,
        "add",
        object!({ "op": "page",  "page": "Plain", "outline": "title:: Other\n\n- One" }).into(),
    )
    .await;
    assert_eq!(blocks(&peer, "Plain"), ["One"]);
    ok(
        &client,
        "add",
        object!({ "op": "page",  "page": "Empty" }).into(),
    )
    .await;
    assert!(blocks(&peer, "Empty").is_empty());

    for name in ["jane", "  ", "Two\nlines"] {
        refused(
            &client,
            "add",
            object!({ "op": "page",  "page": name }).into(),
        )
        .await;
    }
    assert_eq!(blocks(&peer, "Jane").len(), 2);
}

#[tokio::test]
async fn a_replica_that_has_not_joined_a_graph_is_not_written_to() {
    let (peer, client) = connect(Graph::blank()).await;
    let said = refused(
        &client,
        "add",
        object!({ "op": "journal",  "text": "x", "date": "2026-10-26" }).into(),
    )
    .await;
    assert!(said.contains("has not synced"), "{said}");
    refused(
        &client,
        "add",
        object!({ "op": "page",  "page": "A" }).into(),
    )
    .await;
    refused(
        &client,
        "add",
        object!({ "op": "append",  "page": "A", "text": "x" }).into(),
    )
    .await;
    assert!(peer.graph().roots().is_empty());
    // Reading it is fine.
    ok(&client, "read", object!({ "op": "list", }).into()).await;
}

/// The ID of the block on `page` whose text is `text`.
fn id_of(peer: &Peer, page: &str, text: &str) -> String {
    let graph = peer.graph();
    let index = Index::build(graph).unwrap();
    graph
        .children(index.named(page)[0])
        .into_iter()
        .find(|&b| graph.text(b).unwrap() == text)
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn editing_is_offered_only_when_asked_for() {
    let (_, client) = connect_as(graph(), Access::Editable).await;
    assert_eq!(
        offered(&client).await,
        [
            "add append",
            "add child",
            "add journal",
            "add page",
            "add property",
            "change block",
            "change property",
            "change remove_property",
            "change rename",
            "delete block",
            "delete page",
            "read blocks",
            "read help",
            "read journal",
            "read list",
            "read page",
            "read query",
            "read search"
        ]
    );
    // Asking for one that is not offered fails, rather than quietly working,
    // and says what is.
    let (peer, client) = connect(graph()).await;
    let args = object!({ "op": "page", "page": "Alice" });
    let result = client
        .call_tool(CallToolRequestParams::new("delete").with_arguments(args))
        .await;
    let said = result.unwrap_err().to_string();
    assert!(said.contains("tool not found"), "{said}");
    let args = object!({ "op": "child", "id": "x", "text": "y" });
    let said = refused(&client, "add", args.into()).await;
    assert!(said.contains("append(page, text)"), "{said}");
    assert!(!said.contains("child"), "{said}");
    assert_eq!(blocks(&peer, "Alice"), ["type:: person"]);
}

#[tokio::test]
async fn blocks_are_listed_with_ids_and_edited_in_place() {
    let (peer, client) = connect_as(graph(), Access::Editable).await;
    let listing = ok(
        &client,
        "read",
        object!({ "op": "blocks",  "page": "Jane" }).into(),
    )
    .await;
    let id = id_of(&peer, "Jane", "type:: person");
    assert!(
        listing.contains(&format!("- [{id}] type:: person")),
        "{listing}"
    );
    let met = id_of(&peer, "Jane", "Met at [[Summit]] last year");

    ok(
        &client,
        "add",
        object!({ "op": "child",  "id": met, "text": "In the bar" }).into(),
    )
    .await;
    let listing = ok(
        &client,
        "read",
        object!({ "op": "blocks",  "page": "Jane" }).into(),
    )
    .await;
    let child = listing.lines().find(|l| l.contains("In the bar")).unwrap();
    assert!(
        child.starts_with("  - ["),
        "children are indented: {child:?}"
    );

    ok(
        &client,
        "change",
        object!({ "op": "block",  "id": met, "text": "Met at [[Summit]] in 2025" }).into(),
    )
    .await;
    assert_eq!(
        blocks(&peer, "Jane"),
        ["type:: person", "Met at [[Summit]] in 2025"]
    );
    let graph = peer.graph();
    let kept = graph.children(graph.children(Index::build(graph).unwrap().named("Jane")[0])[1]);
    assert_eq!(kept.len(), 1, "editing a block keeps its children");

    ok(
        &client,
        "delete",
        object!({ "op": "block",  "id": met }).into(),
    )
    .await;
    assert_eq!(blocks(&peer, "Jane"), ["type:: person"]);
}

#[tokio::test]
async fn a_block_that_is_not_one_is_refused() {
    let (peer, client) = connect_as(graph(), Access::Editable).await;
    let page = Index::build(peer.graph()).unwrap().named("Jane")[0].to_string();
    for id in ["nonsense", "", page.as_str()] {
        refused(
            &client,
            "change",
            object!({ "op": "block",  "id": id, "text": "x" }).into(),
        )
        .await;
        refused(
            &client,
            "delete",
            object!({ "op": "block",  "id": id }).into(),
        )
        .await;
        refused(
            &client,
            "add",
            object!({ "op": "child",  "id": id, "text": "x" }).into(),
        )
        .await;
    }
    let id = id_of(&peer, "Jane", "type:: person");
    refused(
        &client,
        "change",
        object!({ "op": "block",  "id": id, "text": " " }).into(),
    )
    .await;
    assert_eq!(blocks(&peer, "Jane").len(), 2);
}

#[tokio::test]
async fn a_renamed_page_keeps_its_old_name_and_cannot_take_another_pages() {
    let (peer, client) = connect_as(graph(), Access::Editable).await;
    refused(
        &client,
        "change",
        object!({ "op": "rename",  "page": "Jane", "new_name": "Alice" }).into(),
    )
    .await;
    refused(
        &client,
        "change",
        object!({ "op": "rename",  "page": "Jane", "new_name": "  " }).into(),
    )
    .await;
    refused(
        &client,
        "change",
        object!({ "op": "rename",  "page": "Jane", "new_name": "Jane\nDoe" }).into(),
    )
    .await;
    ok(
        &client,
        "change",
        object!({ "op": "rename",  "page": "Jane", "new_name": "Jane Doe" }).into(),
    )
    .await;
    let index = Index::build(peer.graph()).unwrap();
    assert_eq!(index.named("Jane Doe"), index.named("Jane"));
}

/// `Access::EditProperties` is `AddOnly` and the four that change what a page
/// says about itself: nothing that takes a block's ID, or deletes a page.
#[tokio::test]
async fn editing_properties_offers_nothing_that_changes_the_rest_of_a_page() {
    let of = async |access| {
        let (_, client) = connect_as(graph(), access).await;
        offered(&client).await.into_iter().collect::<HashSet<_>>()
    };
    let (add, properties) = (of(Access::AddOnly).await, of(Access::EditProperties).await);
    assert!(add.is_subset(&properties));
    let mut more: Vec<_> = properties.difference(&add).collect();
    more.sort();
    assert_eq!(
        more,
        [
            "add property",
            "change property",
            "change remove_property",
            "change rename"
        ]
    );
}

#[tokio::test]
async fn a_pages_properties_are_changed_an_entry_at_a_time() {
    let (peer, client) = connect_as(graph(), Access::EditProperties).await;
    let mut changes = peer.subscribe();
    let body = "Met at [[Summit]] last year";
    for (tool, args, properties) in [
        (
            "add",
            object!({ "op": "property",  "page": "jane", "entry": "born:: 1970" }),
            "type:: person\nborn:: 1970",
        ),
        (
            "change",
            object!({ "op": "property",  "page": "Jane", "entry": "born:: 1970", "new_entry": "born:: 1971" }),
            "type:: person\nborn:: 1971",
        ),
        (
            "change",
            object!({ "op": "remove_property",  "page": "Jane", "entry": "type:: person" }),
            "born:: 1971",
        ),
    ] {
        changes.mark_unchanged();
        ok(&client, tool, args.into()).await;
        assert!(changes.has_changed().unwrap(), "{tool} told nobody");
        assert_eq!(blocks(&peer, "Jane"), [properties, body]);
    }
    let again = object!({ "op": "property", "page": "Jane", "entry": "born:: 1971" });
    let said = ok(&client, "add", again.into()).await;
    assert!(said.contains("already"), "{said}");

    // The title is shown among the properties, so it is asked for as one.
    let title = object!({ "op": "property", "page": "Jane", "entry": "title:: Jane", "new_entry": "title:: J" });
    let said = refused(&client, "change", title.into()).await;
    assert!(said.contains("op `rename`"), "{said}");
    // The body isn't a property, whatever it is asked for as.
    let args = object!({ "op": "remove_property", "page": "Jane", "entry": body });
    refused(&client, "change", args.into()).await;
    assert_eq!(blocks(&peer, "Jane"), ["born:: 1971", body]);
}

#[tokio::test]
async fn a_journal_is_not_renamed() {
    let (peer, client) = connect_as(graph(), Access::EditProperties).await;
    let args = object!({ "op": "rename", "page": "2026-10-25", "new_name": "Sunday" });
    let said = refused(&client, "change", args.into()).await;
    assert!(said.contains("journal"), "{said}");
    assert_eq!(blocks(&peer, "2026-10-25"), ["##journal(2026-10-25)"]);
}

#[tokio::test]
async fn deleting_a_page_removes_it() {
    let (peer, client) = connect_as(graph(), Access::Editable).await;
    ok(
        &client,
        "delete",
        object!({ "op": "page",  "page": "Alice" }).into(),
    )
    .await;
    assert!(
        Index::build(peer.graph())
            .unwrap()
            .named("Alice")
            .is_empty()
    );
    let trashed = peer.graph().trashed().unwrap();
    assert_eq!(trashed.len(), 1);
    assert_eq!(trashed[0].name, "Alice");
    assert!(trashed[0].at.is_some());
    let inside = peer.graph().children(trashed[0].entity)[0].to_string();
    let args = object!({ "op": "block", "id": inside, "text": "y" });
    refused(&client, "change", args.into()).await;
    refused(
        &client,
        "delete",
        object!({ "op": "page",  "page": "Alice" }).into(),
    )
    .await;
    assert!(!Index::build(peer.graph()).unwrap().named("Jane").is_empty());
}

#[tokio::test]
async fn a_replica_that_has_not_joined_is_not_edited() {
    let (peer, client) = connect_as(Graph::blank(), Access::Editable).await;
    for (tool, args) in [
        (
            "change",
            object!({ "op": "block",  "id": "x", "text": "y" }),
        ),
        ("delete", object!({ "op": "block",  "id": "x" })),
        ("add", object!({ "op": "child",  "id": "x", "text": "y" })),
        (
            "change",
            object!({ "op": "rename",  "page": "A", "new_name": "B" }),
        ),
        ("delete", object!({ "op": "page",  "page": "A" })),
        (
            "add",
            object!({ "op": "property",  "page": "A", "entry": "a:: 1" }),
        ),
        (
            "change",
            object!({ "op": "remove_property",  "page": "A", "entry": "a:: 1" }),
        ),
        (
            "change",
            object!({ "op": "property",  "page": "A", "entry": "a:: 1", "new_entry": "a:: 2" }),
        ),
    ] {
        let said = refused(&client, tool, args.into()).await;
        assert!(said.contains("has not synced"), "{tool}: {said}");
    }
    assert!(peer.graph().roots().is_empty());
}

#[tokio::test]
async fn read_only_offers_nothing_that_writes() {
    let (_, client) = connect_as(graph(), Access::ReadOnly).await;
    assert_eq!(
        offered(&client).await,
        [
            "read help",
            "read journal",
            "read list",
            "read page",
            "read query",
            "read search"
        ]
    );
}

/// One HTTP/1.1 POST to `addr` with an optional `Authorization`: the status line.
async fn status_of(addr: SocketAddr, authorization: Option<&str>) -> String {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}"#;
    let auth =
        authorization.map_or_else(String::new, |value| format!("Authorization: {value}\r\n"));
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let request = format!(
        "POST /mcp HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n{auth}\
         Content-Type: application/json\r\nAccept: application/json, text/event-stream\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).await.unwrap();
    reply.lines().next().unwrap().to_owned()
}

#[tokio::test]
async fn the_http_server_wants_its_key() {
    let peer = Peer::new(graph(), Allowed::Only(HashSet::new()), "me");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop, stopped) = oneshot::channel::<()>();
    let server = tokio::spawn(quiddity_node::mcp::serve_http(
        vec![("g".to_owned(), peer)],
        Level::Fixed(Access::ReadOnly),
        listener,
        vec![],
        quiddity_node::mcp::Auth::Key("sesame".to_owned()),
        None,
        async move {
            drop(stopped.await);
        },
    ));
    assert!(status_of(addr, None).await.contains("401"));
    for wrong in [
        "Bearer sesam",
        "Bearer sesamee",
        "Bearer ",
        "Basic sesame",
        "sesame",
    ] {
        assert!(
            status_of(addr, Some(wrong)).await.contains("401"),
            "{wrong}"
        );
    }
    assert!(status_of(addr, Some("Bearer sesame")).await.contains("200"));
    assert!(status_of(addr, Some("bearer sesame")).await.contains("200"));
    stop.send(()).ok();
    server.await.unwrap().unwrap();
}

/// The tools over `a` and `b`, and a client connected to them.
async fn connect_several() -> (Peer, Peer, Client) {
    let peers: Vec<Peer> = (0..2)
        .map(|_| Peer::new(graph(), Allowed::Only(HashSet::new()), "me"))
        .collect();
    let (server, client) = tokio::io::duplex(64 * 1024);
    let handler = Several::new(
        vec![
            ("a".to_owned(), peers[0].clone()),
            ("b".to_owned(), peers[1].clone()),
        ],
        Access::AddOnly,
    );
    tokio::spawn(async move { handler.serve(server).await.unwrap().waiting().await });
    (
        peers[0].clone(),
        peers[1].clone(),
        ().serve(client).await.unwrap(),
    )
}

#[tokio::test]
async fn over_several_graphs_each_tool_says_which_it_is_for() {
    let (a, b, client) = connect_several().await;
    let tools = client.list_all_tools().await.unwrap();
    assert!(!tools.is_empty());
    for tool in &tools {
        let schema = serde_json::Value::Object((*tool.input_schema).clone());
        assert_eq!(
            schema["properties"]["graph"]["enum"],
            serde_json::json!(["a", "b"]),
            "{}",
            tool.name
        );
        let required = schema["required"].as_array().unwrap();
        assert!(required.contains(&"graph".into()), "{}", tool.name);
    }
    let info = client.peer_info().unwrap();
    assert!(
        info.instructions
            .as_deref()
            .unwrap()
            .contains("several graphs (a, b)")
    );

    ok(
        &client,
        "add",
        serde_json::json!({ "op": "append", "graph": "b", "page": "Jane", "text": "only in b"}),
    )
    .await;
    assert_eq!(blocks(&b, "Jane").last().unwrap(), "only in b");
    assert!(!blocks(&a, "Jane").contains(&"only in b".to_owned()));
    // What is read is read from the graph asked for.
    let found = ok(
        &client,
        "read",
        serde_json::json!({ "op": "search", "graph": "a", "query": "only in b"}),
    )
    .await;
    assert!(!found.contains("Jane"), "{found}");
    let found = ok(
        &client,
        "read",
        serde_json::json!({ "op": "search", "graph": "b", "query": "only in b"}),
    )
    .await;
    assert!(found.contains("Jane"), "{found}");
}

#[tokio::test]
async fn a_call_over_several_graphs_that_names_none_is_told_which_there_are() {
    let (a, b, client) = connect_several().await;
    for args in [
        serde_json::json!({"op": "search", "query": "Jane"}),
        serde_json::json!({"op": "search", "graph": "c", "query": "Jane"}),
        serde_json::json!({"op": "search", "graph": 7, "query": "Jane"}),
    ] {
        let said = refused(&client, "read", args).await;
        assert!(said.contains("one of a, b"), "{said}");
    }
    assert!(blocks(&a, "Jane").len() == 2 && blocks(&b, "Jane").len() == 2);
}

#[tokio::test]
async fn over_one_graph_the_tools_are_as_they_were() {
    let peer = Peer::new(graph(), Allowed::Only(HashSet::new()), "me");
    let (server, client) = tokio::io::duplex(64 * 1024);
    let handler = Several::new(vec![("only".to_owned(), peer)], Access::AddOnly);
    tokio::spawn(async move { handler.serve(server).await.unwrap().waiting().await });
    let client: Client = ().serve(client).await.unwrap();
    for tool in client.list_all_tools().await.unwrap() {
        assert!(
            !serde_json::to_string(&tool.input_schema)
                .unwrap()
                .contains("\"graph\""),
            "{}",
            tool.name
        );
    }
    let info = client.peer_info().unwrap();
    assert!(!info.instructions.as_deref().unwrap().contains("several"));
    let found = ok(
        &client,
        "read",
        serde_json::json!({ "op": "search", "query": "Jane"}),
    )
    .await;
    assert!(found.contains("Jane"), "{found}");
}

/// The definitions say little, so a call that gets one wrong is told how.
#[tokio::test]
async fn a_call_that_gets_the_arguments_wrong_is_told_what_they_are() {
    let (peer, client) = connect(graph()).await;
    for args in [
        serde_json::json!({}),
        serde_json::json!({"op": "nonsense"}),
        serde_json::json!({"op": 7}),
    ] {
        let said = refused(&client, "read", args).await;
        assert!(said.contains("page(page)"), "{said}");
        assert!(said.contains("journal(date?)"), "{said}");
    }
    for args in [
        serde_json::json!({"op": "page"}),
        serde_json::json!({"op": "page", "page": 7}),
        serde_json::json!({"op": "page", "page": null}),
        serde_json::json!({"op": "page", "name": "Jane"}),
    ] {
        let said = refused(&client, "read", args).await;
        assert!(said.starts_with("`read` takes page(page)"), "{said}");
    }
    // A misspelt argument is not passed over, as `day` would then mean today.
    let args = serde_json::json!({"op": "journal", "day": "2026-10-25", "text": "x"});
    let said = refused(&client, "add", args).await;
    assert!(said.contains("`day`"), "{said}");
    assert_eq!(peer.graph().roots().len(), 4);
    // A refusal that isn't about the arguments is left as it is.
    let said = refused(
        &client,
        "read",
        serde_json::json!({"op": "page", "page": "Nobody"}),
    )
    .await;
    assert!(said.starts_with("there is no page"), "{said}");
    // Arguments sent as null are the same as left out.
    ok(
        &client,
        "read",
        serde_json::json!({"op": "page", "page": "Jane", "limit": null}),
    )
    .await;
}

/// Every argument a signature names is one the operation takes, and every one
/// it doesn't mark as optional is one it needs.
#[tokio::test]
async fn each_signature_says_what_its_operation_takes() {
    let (_, client) = connect_as(graph(), Access::Editable).await;
    let tools = client.list_all_tools().await.unwrap();
    for tool in tools {
        let description = tool.description.clone().unwrap();
        let (_, ops) = description.split_once("Ops: ").unwrap();
        for signature in ops.trim_end_matches('.').split("), ") {
            let (op, params) = signature.trim_end_matches(')').split_once('(').unwrap();
            let params: Vec<&str> = params.split(", ").filter(|p| !p.is_empty()).collect();
            let value = |param: &str| match tool.input_schema["properties"][param]["type"].as_str()
            {
                Some("integer") => serde_json::json!(1),
                Some("string") => serde_json::json!("x"),
                other => panic!("{param} of {op} is {other:?}"),
            };
            let mut args = serde_json::Map::new();
            args.insert("op".into(), op.into());
            for param in params.iter().filter(|p| !p.ends_with('?')) {
                args.insert((*param).into(), value(param));
            }
            // With only what it needs, it gets as far as looking.
            let (_, said) = call_named(&client, &tool.name, args.clone()).await;
            assert!(!said.starts_with('`'), "{op}: {said}");
            for param in params.iter().filter(|p| !p.ends_with('?')) {
                let mut short = args.clone();
                short.remove(*param);
                let (failed, said) = call_named(&client, &tool.name, short).await;
                assert!(failed && said.contains(param), "{op}: {said}");
            }
            for param in params.iter().filter_map(|p| p.strip_suffix('?')) {
                let mut more = args.clone();
                more.insert(param.into(), value(param));
                let (_, said) = call_named(&client, &tool.name, more).await;
                assert!(!said.starts_with('`'), "{op}: {said}");
            }
        }
    }
}

/// The descriptions are all an assistant knows before its first call.
#[tokio::test]
async fn each_description_says_what_its_tool_does_and_takes() {
    let (_, client) = connect_as(graph(), Access::Editable).await;
    let said: Vec<_> = client
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|t| t.description.unwrap().into_owned())
        .collect();
    assert_eq!(
        said,
        [
            "Read the graph; `help` explains every operation offered. Ops: search(query, \
             limit?), page(page), journal(date?), query(query, limit?), list(offset?, limit?), \
             blocks(page), help().",
            "Add to the graph. Ops: journal(text, date?), append(page, text), page(page, \
             outline?), property(page, entry), child(id, text).",
            "Change what is in the graph. Ops: property(page, entry, new_entry), \
             remove_property(page, entry), rename(page, new_name), block(id, text).",
            "Delete from the graph. Ops: block(id), page(page).",
        ]
    );
}

/// `help` says of each operation offered what the definitions leave out.
#[tokio::test]
async fn help_explains_what_is_offered_and_no_more() {
    let (_, client) = connect(graph()).await;
    let help = ok(&client, "read", serde_json::json!({"op": "help"})).await;
    for said in [
        "`read` query(query, limit?)",
        "#type(person) & ~#archived",
        "`add` append(page, text)",
    ] {
        assert!(help.contains(said), "{help}");
    }
    assert!(!help.contains("`delete`"), "{help}");
    assert!(!help.contains("blocks(page)"), "{help}");
}

/// A watched server over `graph`, a client of it, and what it is told.
async fn watched(graph: Graph) -> (Peer, Client, Arc<Mutex<Vec<Call>>>) {
    let peer = Peer::new(graph, Allowed::Only(HashSet::new()), "me");
    let calls = Arc::new(Mutex::new(Vec::new()));
    let told = Arc::clone(&calls);
    let watch = Watch::new(move |call| told.lock().push(call));
    assert!(format!("{watch:?}").starts_with("Watch"));
    let (server, client) = tokio::io::duplex(64 * 1024);
    let handler = Mcp::new(peer.clone(), Access::AddOnly).watched(watch);
    tokio::spawn(async move { handler.serve(server).await.unwrap().waiting().await });
    (peer, ().serve(client).await.unwrap(), calls)
}

#[tokio::test]
async fn a_watched_server_tells_of_each_call_and_what_it_changed() {
    let (_, client, calls) = watched(graph()).await;
    ok(
        &client,
        "read",
        serde_json::json!({"op": "page", "page": "Jane"}),
    )
    .await;
    let args = serde_json::json!({"op": "append", "page": "Jane", "text": "Likes haggis"});
    ok(&client, "add", args).await;
    let nobody = serde_json::json!({"op": "page", "page": "Nobody"});
    let (failed, said) = call(&client, "read", nobody).await;
    assert!(failed);
    let unknown = CallToolRequestParams::new("delete").with_arguments(object!({ "op": "page" }));
    let refused = client.call_tool(unknown).await.unwrap_err().to_string();

    let calls = calls.lock();
    let tools: Vec<&str> = calls.iter().map(|c| c.tool.as_str()).collect();
    assert_eq!(tools, ["read page", "add append", "read page", "delete"]);
    assert_eq!(calls[0].client.as_deref(), Some("rmcp"));
    assert_eq!(calls[0].error, None);
    assert_eq!(calls[0].changes, Some(vec![]));
    // Only a call that changed something has pages to name.
    assert!(calls[0].index.is_none());
    // The operation is in the tool's name, so it isn't said twice.
    assert_eq!(
        serde_json::Value::Object(calls[1].arguments.clone()),
        serde_json::json!({"page": "Jane", "text": "Likes haggis"})
    );
    let changes = calls[1].changes.as_ref().unwrap();
    assert_eq!(changes.len(), 1);
    let index = calls[1].index.as_ref().unwrap();
    assert_eq!(
        index.entity_of(changes[0].block),
        Some(changes[0].entity.id)
    );
    assert_eq!(
        changes[0].change,
        BlockChange::Added {
            text: "Likes haggis".to_owned()
        }
    );
    assert_eq!(calls[2].error.as_ref(), Some(&said));
    assert!(refused.contains(calls[3].error.as_ref().unwrap().as_str()));
}

#[tokio::test]
async fn the_http_server_tells_its_watch() {
    let peer = Peer::new(graph(), Allowed::Only(HashSet::new()), "me");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tell, mut told) = mpsc::unbounded_channel();
    let (stop, stopped) = oneshot::channel::<()>();
    let server = tokio::spawn(quiddity_node::mcp::serve_http(
        vec![("g".to_owned(), peer)],
        Level::Fixed(Access::ReadOnly),
        listener,
        vec![],
        quiddity_node::mcp::Auth::Open,
        Some(Watch::new(move |call| drop(tell.send(call)))),
        async move {
            drop(stopped.await);
        },
    ));
    let initialise = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"curl","version":"0"}}}"#;
    let reply = post(addr, "", initialise).await;
    let session = reply
        .lines()
        .find_map(|line| line.strip_prefix("mcp-session-id: "))
        .unwrap();
    let session = format!("Mcp-Session-Id: {session}\r\n");
    post(
        addr,
        &session,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
    )
    .await;
    post(
        addr,
        &session,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"read","arguments":{"op":"list"}}}"#,
    )
    .await;
    let call = tokio::time::timeout(Duration::from_secs(10), told.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (call.tool.as_str(), call.client.as_deref()),
        ("read list", Some("curl"))
    );
    stop.send(()).ok();
    server.await.unwrap().unwrap();
}

/// What the server answers to `body`, posted with `headers`.
async fn post(addr: SocketAddr, headers: &str, body: &str) -> String {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let request = format!(
        "POST / HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\n{headers}\
         Content-Type: application/json\r\nAccept: application/json, text/event-stream\r\n\
         Content-Length: {}\r\n\r\n{body}",
        addr.port(),
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut reply = String::new();
    tokio::time::timeout(Duration::from_secs(10), stream.read_to_string(&mut reply))
        .await
        .unwrap()
        .unwrap();
    reply
}

/// Sends a request and leaves the connection open, for the answer to be read
/// as it comes.
async fn open(addr: SocketAddr, request: &str, headers: &str, body: &str) -> TcpStream {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let request = format!(
        "{request} / HTTP/1.1\r\nHost: localhost:{}\r\n{headers}\
         Accept: application/json, text/event-stream\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        addr.port(),
        body.len()
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    stream
}

/// Reads `stream` until it has said `wanted`.
async fn hear(stream: &mut TcpStream, wanted: &str) {
    let mut heard = String::new();
    let mut some = [0; 1024];
    let listening = async {
        while !heard.contains(wanted) {
            let read = stream.read(&mut some).await.unwrap();
            assert_ne!(read, 0, "closed after {heard}");
            heard.push_str(&String::from_utf8_lossy(&some[..read]));
        }
    };
    let listened = tokio::time::timeout(Duration::from_secs(10), listening).await;
    assert!(listened.is_ok(), "no {wanted} in {heard}");
}

const TOOLS_CHANGED: &str = "notifications/tools/list_changed";

/// Whether the tools `reply` lists include `add`.
fn offers_add(reply: &str) -> bool {
    reply.contains(r#""name":"add""#)
}

#[tokio::test]
async fn a_client_is_told_when_the_level_changes() {
    let peer = Peer::new(graph(), Allowed::Only(HashSet::new()), "me");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (level, followed) = watch::channel(Access::ReadOnly);
    let (stop, stopped) = oneshot::channel::<()>();
    let server = tokio::spawn(quiddity_node::mcp::serve_http(
        vec![("g".to_owned(), peer)],
        Level::Changing(followed),
        listener,
        vec![],
        quiddity_node::mcp::Auth::Open,
        None,
        async move {
            drop(stopped.await);
        },
    ));

    // A client with a session, as most are.
    let initialise = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"curl","version":"0"}}}"#;
    let reply = post(addr, "", initialise).await;
    assert!(reply.contains(r#""listChanged":true"#), "{reply}");
    let session = reply
        .lines()
        .find_map(|line| line.strip_prefix("mcp-session-id: "))
        .unwrap();
    let session = format!("Mcp-Session-Id: {session}\r\n");
    let initialised = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    post(addr, &session, initialised).await;
    let mut events = open(addr, "GET", &session, "").await;
    hear(&mut events, "200 OK").await;

    // One of the protocol that has none.
    let meta = r#""_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientInfo":{"name":"curl","version":"0"},"io.modelcontextprotocol/clientCapabilities":{}}"#;
    let listen = format!(
        r#"{{"jsonrpc":"2.0","id":7,"method":"subscriptions/listen","params":{{{meta},"notifications":{{"toolsListChanged":true}}}}}}"#
    );
    let headers = "MCP-Protocol-Version: 2026-07-28\r\nMcp-Method: subscriptions/listen\r\n";
    let mut subscription = open(addr, "POST", headers, &listen).await;
    hear(
        &mut subscription,
        "notifications/subscriptions/acknowledged",
    )
    .await;

    let list = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;
    assert!(!offers_add(&post(addr, &session, list).await));
    level.send(Access::AddOnly).unwrap();
    hear(&mut events, TOOLS_CHANGED).await;
    hear(&mut subscription, TOOLS_CHANGED).await;
    assert!(offers_add(&post(addr, &session, list).await));

    // Taken back, it holds for a client that pays the notice no heed.
    level.send(Access::ReadOnly).unwrap();
    hear(&mut events, TOOLS_CHANGED).await;
    let add = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"add","arguments":{"op":"journal","text":"too late"}}}"#;
    let refused = post(addr, &session, add).await;
    assert!(refused.contains("tool not found"), "{refused}");

    drop((events, subscription));
    stop.send(()).ok();
    server.await.unwrap().unwrap();
}

/// What waits to tell a session of a change goes when the session does, and
/// not at the next change.
#[tokio::test]
async fn a_closed_session_is_not_waited_for() {
    let peer = Peer::new(graph(), Allowed::Only(HashSet::new()), "me");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (level, followed) = watch::channel(Access::ReadOnly);
    let (stop, stopped) = oneshot::channel::<()>();
    let server = tokio::spawn(quiddity_node::mcp::serve_http(
        vec![("g".to_owned(), peer)],
        Level::Changing(followed),
        listener,
        vec![],
        quiddity_node::mcp::Auth::Open,
        None,
        async move {
            drop(stopped.await);
        },
    ));

    let initialise = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"curl","version":"0"}}}"#;
    // Answered once the server is up, and so holds what it holds for itself.
    let reply = post(addr, "", initialise).await;
    let session = reply
        .lines()
        .find_map(|line| line.strip_prefix("mcp-session-id: "))
        .unwrap();
    let session = format!("Mcp-Session-Id: {session}\r\n");
    let before = level.receiver_count();
    let initialised = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    post(addr, &session, initialised).await;
    let waiting = async |wanted: usize| {
        let reached = async {
            while level.receiver_count() != wanted {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let reached = tokio::time::timeout(Duration::from_secs(10), reached).await;
        assert!(reached.is_ok(), "{} of {wanted}", level.receiver_count());
    };
    // One more follows the level: what waits to tell this session.
    waiting(before + 1).await;

    let mut closed = open(addr, "DELETE", &session, "").await;
    hear(&mut closed, "202 Accepted").await;
    // Both it and the session's own service are gone.
    waiting(before - 1).await;

    stop.send(()).ok();
    server.await.unwrap().unwrap();
}

/// A level that can't change is not advertised as one that can.
#[tokio::test]
async fn a_fixed_level_offers_no_notice() {
    let client = connect(graph()).await;
    let info = client.1.peer_info().unwrap();
    let tools = info.capabilities.tools.as_ref().unwrap();
    assert_ne!(tools.list_changed, Some(true));
}
