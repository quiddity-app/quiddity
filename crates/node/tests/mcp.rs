//! The MCP tools, called as a client would over a stream.
#![expect(clippy::unwrap_used, reason = "a test failing to set up should panic")]

use parking_lot::Mutex;
use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use quiddity_core::{BlockChange, Graph, Index, create_journal};
use quiddity_node::mcp::{Access, Call, Mcp, Several, Watch};
use quiddity_node::{Allowed, Peer};
use rmcp::model::CallToolRequestParams;
use rmcp::service::RunningService;
use rmcp::{RoleClient, ServiceExt, object};
use tokio::sync::{mpsc, oneshot};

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
    let args = match args {
        serde_json::Value::Object(args) => args,
        other => panic!("arguments are an object, not {other}"),
    };
    // A tool that panics never answers, so a mutant that makes one panic would
    // wait out cargo-mutants' timeout; failing here is quicker, and counts as caught.
    let result = tokio::time::timeout(
        Duration::from_secs(10),
        client.call_tool(CallToolRequestParams::new(tool).with_arguments(args)),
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

#[tokio::test]
async fn only_the_tools_that_read_are_marked_read_only() {
    let (_, client) = connect(graph()).await;
    let tools = client.list_all_tools().await.unwrap();
    let mut read_only: Vec<_> = tools
        .iter()
        .filter(|t| t.annotations.as_ref().and_then(|a| a.read_only_hint) == Some(true))
        .map(|t| t.name.to_string())
        .collect();
    read_only.sort();
    assert_eq!(
        read_only,
        ["get_journal", "get_page", "list_pages", "query", "search"]
    );
    let mut all: Vec<_> = tools.iter().map(|t| t.name.to_string()).collect();
    all.sort();
    assert_eq!(
        all,
        [
            "append_to_journal",
            "append_to_page",
            "create_page",
            "get_journal",
            "get_page",
            "list_pages",
            "query",
            "search"
        ]
    );
}

#[tokio::test]
async fn search_puts_pages_named_for_it_first_and_shows_what_matched() {
    let (_, client) = connect(graph()).await;
    let found = ok(&client, "search", object!({ "query": "SUMMIT" }).into()).await;
    assert!(found.starts_with("2 pages match"), "{found}");
    let (summit, jane) = (
        found.find("## Summit").unwrap(),
        found.find("## Jane").unwrap(),
    );
    // Jane comes first in the graph, but Summit is named for it.
    assert!(summit < jane, "{found}");
    assert!(found.contains("- Met at [[Summit]] last year"), "{found}");
    assert!(!found.contains("Alice"), "{found}");
    refused(&client, "search", object!({ "query": "  " }).into()).await;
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
    let found = ok(&client, "search", object!({ "query": "needle" }).into()).await;
    assert_eq!(found.matches("- needle").count(), 3, "{found}");
    assert!(found.contains("(and 2 more blocks)"), "{found}");
    assert!(found.contains("…"), "{found}");
    assert!(!found.contains(&"x".repeat(250)), "{found}");

    // Nothing is left out when every match is shown, so nothing is said of it.
    let few = ok(&client, "search", object!({ "query": "conference" }).into()).await;
    assert!(few.contains("- A conference in Edinburgh"), "{few}");
    assert!(!few.contains("more blocks"), "{few}");
}

#[tokio::test]
async fn a_page_is_its_outline_and_the_pages_that_link_to_it() {
    let (_, client) = connect(graph()).await;
    let page = ok(&client, "get_page", object!({ "name": "summit" }).into()).await;
    assert!(page.contains("A conference in Edinburgh"), "{page}");
    assert!(page.contains("Linked from:\n- [[Jane]]"), "{page}");
    let jane = ok(&client, "get_page", object!({ "name": "Jane" }).into()).await;
    assert!(jane.contains("type:: person"), "{jane}");
    assert!(!jane.contains("Linked from"), "{jane}");
    let said = refused(&client, "get_page", object!({ "name": "Nobody" }).into()).await;
    assert!(said.contains("no page called"), "{said}");
}

#[tokio::test]
async fn a_name_two_pages_share_is_not_guessed_at() {
    let graph = graph();
    graph.create_block(None, None, "Alice").unwrap();
    let (_, client) = connect(graph).await;
    let said = refused(&client, "get_page", object!({ "name": "alice" }).into()).await;
    assert!(said.contains("more than one"), "{said}");
}

#[tokio::test]
async fn queries_and_listings_name_pages() {
    let (_, client) = connect(graph()).await;
    let people = ok(
        &client,
        "query",
        object!({ "query": "#type(person)" }).into(),
    )
    .await;
    assert_eq!(people, "2 pages found\n- Jane\n- Alice\n");
    let one = ok(
        &client,
        "query",
        object!({ "query": "#type(person)", "limit": 1 }).into(),
    )
    .await;
    assert_eq!(one, "2 pages found\n- Jane\n");
    let said = refused(&client, "query", object!({ "query": "#type(" }).into()).await;
    assert!(said.contains("can't read the query"), "{said}");

    let all = ok(&client, "list_pages", object!({}).into()).await;
    assert_eq!(all, "4 pages\n- 2026-10-25\n- Alice\n- Jane\n- Summit\n");
    let later = ok(
        &client,
        "list_pages",
        object!({ "offset": 1, "limit": 2 }).into(),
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
        lines(ok(&client, "list_pages", object!({}).into()).await),
        20
    );
    // At least one, and as many as are asked for.
    assert_eq!(
        lines(ok(&client, "list_pages", object!({ "limit": 0 }).into()).await),
        1
    );
    assert_eq!(
        lines(ok(&client, "list_pages", object!({ "limit": 99 }).into()).await),
        30
    );
    let search = ok(
        &client,
        "search",
        object!({ "query": "page", "limit": 0 }).into(),
    )
    .await;
    assert_eq!(search.matches("\n## ").count(), 1, "{search}");
}

#[tokio::test]
async fn a_journal_is_read_by_day() {
    let (_, client) = connect(graph()).await;
    let day = ok(
        &client,
        "get_journal",
        object!({ "date": "2026-10-25" }).into(),
    )
    .await;
    assert!(day.contains("##journal(2026-10-25)"), "{day}");
    let none = ok(
        &client,
        "get_journal",
        object!({ "date": "2026-10-26" }).into(),
    )
    .await;
    assert_eq!(none, "There is no journal for 2026-10-26 yet.");
    refused(
        &client,
        "get_journal",
        object!({ "date": "yesterday" }).into(),
    )
    .await;
    // Today has no journal in this graph, whatever today is.
    let today = ok(&client, "get_journal", object!({}).into()).await;
    assert!(today.starts_with("There is no journal for 20"), "{today}");
}

#[tokio::test]
async fn adding_to_a_journal_makes_it_and_tells_the_peer() {
    let (peer, client) = connect(graph()).await;
    let mut changes = peer.subscribe();
    changes.mark_unchanged();
    ok(
        &client,
        "append_to_journal",
        object!({ "text": " Walked the dog ", "date": "2026-10-26" }).into(),
    )
    .await;
    assert!(changes.has_changed().unwrap(), "the saver was not told");
    ok(
        &client,
        "append_to_journal",
        object!({ "text": "Then lunch", "date": "2026-10-26" }).into(),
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
        "append_to_journal",
        object!({ "text": "  " }).into(),
    )
    .await;
    refused(
        &client,
        "append_to_journal",
        object!({ "text": "x", "date": "soon" }).into(),
    )
    .await;
}

#[tokio::test]
async fn adding_to_a_page_goes_at_the_end_and_never_makes_one() {
    let (peer, client) = connect(graph()).await;
    ok(
        &client,
        "append_to_page",
        object!({ "page": "summit", "text": "Second day was better" }).into(),
    )
    .await;
    assert_eq!(
        blocks(&peer, "Summit"),
        ["A conference in Edinburgh", "Second day was better"]
    );
    let said = refused(
        &client,
        "append_to_page",
        object!({ "page": "Nowhere", "text": "x" }).into(),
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
        "create_page",
        object!({ "name": " Trip ", "outline": "- Pack\n\t- Socks\n- Book train" }).into(),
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
        "create_page",
        object!({ "name": "Plain", "outline": "title:: Other\n\n- One" }).into(),
    )
    .await;
    assert_eq!(blocks(&peer, "Plain"), ["One"]);
    ok(&client, "create_page", object!({ "name": "Empty" }).into()).await;
    assert!(blocks(&peer, "Empty").is_empty());

    for name in ["jane", "  ", "Two\nlines"] {
        refused(&client, "create_page", object!({ "name": name }).into()).await;
    }
    assert_eq!(blocks(&peer, "Jane").len(), 2);
}

#[tokio::test]
async fn a_replica_that_has_not_joined_a_graph_is_not_written_to() {
    let (peer, client) = connect(Graph::blank()).await;
    let said = refused(
        &client,
        "append_to_journal",
        object!({ "text": "x", "date": "2026-10-26" }).into(),
    )
    .await;
    assert!(said.contains("has not synced"), "{said}");
    refused(&client, "create_page", object!({ "name": "A" }).into()).await;
    refused(
        &client,
        "append_to_page",
        object!({ "page": "A", "text": "x" }).into(),
    )
    .await;
    assert!(peer.graph().roots().is_empty());
    // Reading it is fine.
    ok(&client, "list_pages", object!({}).into()).await;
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
    let tools = client.list_all_tools().await.unwrap();
    let mut all: Vec<_> = tools.iter().map(|t| t.name.to_string()).collect();
    all.sort();
    assert_eq!(
        all,
        [
            "add_property",
            "append_to_block",
            "append_to_journal",
            "append_to_page",
            "create_page",
            "delete_block",
            "delete_page",
            "edit_block",
            "edit_property",
            "get_journal",
            "get_page",
            "list_blocks",
            "list_pages",
            "query",
            "remove_property",
            "rename_page",
            "search"
        ]
    );
    // Only listing the blocks reads.
    let read_only = tools
        .iter()
        .filter(|t| t.annotations.as_ref().and_then(|a| a.read_only_hint) == Some(true))
        .any(|t| t.name == "list_blocks");
    assert!(read_only);
    // Asking for one that is not offered fails, rather than quietly working.
    let (_, client) = connect(graph()).await;
    let args = object!({ "name": "Alice" });
    let result = client
        .call_tool(CallToolRequestParams::new("delete_page").with_arguments(args))
        .await;
    assert!(result.is_err() || result.unwrap().is_error == Some(true));
}

#[tokio::test]
async fn blocks_are_listed_with_ids_and_edited_in_place() {
    let (peer, client) = connect_as(graph(), Access::Editable).await;
    let listing = ok(&client, "list_blocks", object!({ "page": "Jane" }).into()).await;
    let id = id_of(&peer, "Jane", "type:: person");
    assert!(
        listing.contains(&format!("- [{id}] type:: person")),
        "{listing}"
    );
    let met = id_of(&peer, "Jane", "Met at [[Summit]] last year");

    ok(
        &client,
        "append_to_block",
        object!({ "id": met, "text": "In the bar" }).into(),
    )
    .await;
    let listing = ok(&client, "list_blocks", object!({ "page": "Jane" }).into()).await;
    let child = listing.lines().find(|l| l.contains("In the bar")).unwrap();
    assert!(
        child.starts_with("  - ["),
        "children are indented: {child:?}"
    );

    ok(
        &client,
        "edit_block",
        object!({ "id": met, "text": "Met at [[Summit]] in 2025" }).into(),
    )
    .await;
    assert_eq!(
        blocks(&peer, "Jane"),
        ["type:: person", "Met at [[Summit]] in 2025"]
    );
    let graph = peer.graph();
    let kept = graph.children(graph.children(Index::build(graph).unwrap().named("Jane")[0])[1]);
    assert_eq!(kept.len(), 1, "editing a block keeps its children");

    ok(&client, "delete_block", object!({ "id": met }).into()).await;
    assert_eq!(blocks(&peer, "Jane"), ["type:: person"]);
}

#[tokio::test]
async fn a_block_that_is_not_one_is_refused() {
    let (peer, client) = connect_as(graph(), Access::Editable).await;
    let page = Index::build(peer.graph()).unwrap().named("Jane")[0].to_string();
    for id in ["nonsense", "", page.as_str()] {
        refused(
            &client,
            "edit_block",
            object!({ "id": id, "text": "x" }).into(),
        )
        .await;
        refused(&client, "delete_block", object!({ "id": id }).into()).await;
        refused(
            &client,
            "append_to_block",
            object!({ "id": id, "text": "x" }).into(),
        )
        .await;
    }
    let id = id_of(&peer, "Jane", "type:: person");
    refused(
        &client,
        "edit_block",
        object!({ "id": id, "text": " " }).into(),
    )
    .await;
    assert_eq!(blocks(&peer, "Jane").len(), 2);
}

#[tokio::test]
async fn a_renamed_page_keeps_its_old_name_and_cannot_take_another_pages() {
    let (peer, client) = connect_as(graph(), Access::Editable).await;
    refused(
        &client,
        "rename_page",
        object!({ "page": "Jane", "new_name": "Alice" }).into(),
    )
    .await;
    refused(
        &client,
        "rename_page",
        object!({ "page": "Jane", "new_name": "  " }).into(),
    )
    .await;
    refused(
        &client,
        "rename_page",
        object!({ "page": "Jane", "new_name": "Jane\nDoe" }).into(),
    )
    .await;
    ok(
        &client,
        "rename_page",
        object!({ "page": "Jane", "new_name": "Jane Doe" }).into(),
    )
    .await;
    let index = Index::build(peer.graph()).unwrap();
    assert_eq!(index.named("Jane Doe"), index.named("Jane"));
}

/// `Access::EditProperties` is `AddOnly` and the four that change what a page
/// says about itself: nothing that takes a block's ID, or deletes a page.
#[tokio::test]
async fn editing_properties_offers_nothing_that_changes_the_rest_of_a_page() {
    let offered = async |access| {
        let (_, client) = connect_as(graph(), access).await;
        let tools = client.list_all_tools().await.unwrap();
        tools
            .iter()
            .map(|t| t.name.to_string())
            .collect::<HashSet<_>>()
    };
    let (add, properties) = (
        offered(Access::AddOnly).await,
        offered(Access::EditProperties).await,
    );
    assert!(add.is_subset(&properties));
    let mut more: Vec<_> = properties.difference(&add).collect();
    more.sort();
    assert_eq!(
        more,
        [
            "add_property",
            "edit_property",
            "remove_property",
            "rename_page"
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
            "add_property",
            object!({ "page": "jane", "entry": "born:: 1970" }),
            "type:: person\nborn:: 1970",
        ),
        (
            "edit_property",
            object!({ "page": "Jane", "entry": "born:: 1970", "new_entry": "born:: 1971" }),
            "type:: person\nborn:: 1971",
        ),
        (
            "remove_property",
            object!({ "page": "Jane", "entry": "type:: person" }),
            "born:: 1971",
        ),
    ] {
        changes.mark_unchanged();
        ok(&client, tool, args.into()).await;
        assert!(changes.has_changed().unwrap(), "{tool} told nobody");
        assert_eq!(blocks(&peer, "Jane"), [properties, body]);
    }
    let again = object!({ "page": "Jane", "entry": "born:: 1971" });
    let said = ok(&client, "add_property", again.into()).await;
    assert!(said.contains("already"), "{said}");

    // The title is shown among the properties, so it is asked for as one.
    let title = object!({ "page": "Jane", "entry": "title:: Jane", "new_entry": "title:: J" });
    let said = refused(&client, "edit_property", title.into()).await;
    assert!(said.contains("rename_page"), "{said}");
    // The body isn't a property, whatever it is asked for as.
    let args = object!({ "page": "Jane", "entry": body });
    refused(&client, "remove_property", args.into()).await;
    assert_eq!(blocks(&peer, "Jane"), ["born:: 1971", body]);
}

#[tokio::test]
async fn a_journal_is_not_renamed() {
    let (peer, client) = connect_as(graph(), Access::EditProperties).await;
    let args = object!({ "page": "2026-10-25", "new_name": "Sunday" });
    let said = refused(&client, "rename_page", args.into()).await;
    assert!(said.contains("journal"), "{said}");
    assert_eq!(blocks(&peer, "2026-10-25"), ["##journal(2026-10-25)"]);
}

#[tokio::test]
async fn deleting_a_page_removes_it() {
    let (peer, client) = connect_as(graph(), Access::Editable).await;
    ok(&client, "delete_page", object!({ "name": "Alice" }).into()).await;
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
    let args = object!({ "id": inside, "text": "y" });
    refused(&client, "edit_block", args.into()).await;
    refused(&client, "delete_page", object!({ "name": "Alice" }).into()).await;
    assert!(!Index::build(peer.graph()).unwrap().named("Jane").is_empty());
}

#[tokio::test]
async fn a_replica_that_has_not_joined_is_not_edited() {
    let (peer, client) = connect_as(Graph::blank(), Access::Editable).await;
    for (tool, args) in [
        ("edit_block", object!({ "id": "x", "text": "y" })),
        ("delete_block", object!({ "id": "x" })),
        ("append_to_block", object!({ "id": "x", "text": "y" })),
        ("rename_page", object!({ "page": "A", "new_name": "B" })),
        ("delete_page", object!({ "name": "A" })),
        ("add_property", object!({ "page": "A", "entry": "a:: 1" })),
        (
            "remove_property",
            object!({ "page": "A", "entry": "a:: 1" }),
        ),
        (
            "edit_property",
            object!({ "page": "A", "entry": "a:: 1", "new_entry": "a:: 2" }),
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
    let tools = client.list_all_tools().await.unwrap();
    let mut all: Vec<_> = tools.iter().map(|t| t.name.to_string()).collect();
    all.sort();
    assert_eq!(
        all,
        ["get_journal", "get_page", "list_pages", "query", "search"]
    );
}

/// One HTTP/1.1 POST to `addr` with an optional `Authorization`: the status line.
async fn status_of(addr: SocketAddr, authorization: Option<&str>) -> String {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}"#;
    let auth =
        authorization.map_or_else(String::new, |value| format!("Authorization: {value}\r\n"));
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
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
        Access::ReadOnly,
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
        "append_to_page",
        serde_json::json!({"graph": "b", "page": "Jane", "text": "only in b"}),
    )
    .await;
    assert_eq!(blocks(&b, "Jane").last().unwrap(), "only in b");
    assert!(!blocks(&a, "Jane").contains(&"only in b".to_owned()));
    // What is read is read from the graph asked for.
    let found = ok(
        &client,
        "search",
        serde_json::json!({"graph": "a", "query": "only in b"}),
    )
    .await;
    assert!(!found.contains("Jane"), "{found}");
    let found = ok(
        &client,
        "search",
        serde_json::json!({"graph": "b", "query": "only in b"}),
    )
    .await;
    assert!(found.contains("Jane"), "{found}");
}

#[tokio::test]
async fn a_call_over_several_graphs_that_names_none_is_told_which_there_are() {
    let (a, b, client) = connect_several().await;
    for args in [
        serde_json::json!({"query": "Jane"}),
        serde_json::json!({"graph": "c", "query": "Jane"}),
        serde_json::json!({"graph": 7, "query": "Jane"}),
    ] {
        let said = refused(&client, "search", args).await;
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
    let found = ok(&client, "search", serde_json::json!({"query": "Jane"})).await;
    assert!(found.contains("Jane"), "{found}");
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
    ok(&client, "get_page", serde_json::json!({"name": "Jane"})).await;
    let args = serde_json::json!({"page": "Jane", "text": "Likes haggis"});
    ok(&client, "append_to_page", args.clone()).await;
    let (failed, said) = call(&client, "get_page", serde_json::json!({"name": "Nobody"})).await;
    assert!(failed);
    let unknown = CallToolRequestParams::new("delete_page").with_arguments(object!({}));
    let refused = client.call_tool(unknown).await.unwrap_err().to_string();

    let calls = calls.lock();
    let tools: Vec<&str> = calls.iter().map(|c| c.tool.as_str()).collect();
    assert_eq!(
        tools,
        ["get_page", "append_to_page", "get_page", "delete_page"]
    );
    assert_eq!(calls[0].client.as_deref(), Some("rmcp"));
    assert_eq!(calls[0].error, None);
    assert_eq!(calls[0].changes, Some(vec![]));
    // Only a call that changed something has pages to name.
    assert!(calls[0].index.is_none());
    assert_eq!(serde_json::Value::Object(calls[1].arguments.clone()), args);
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
        Access::ReadOnly,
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
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_pages","arguments":{}}}"#,
    )
    .await;
    let call = tokio::time::timeout(Duration::from_secs(10), told.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (call.tool.as_str(), call.client.as_deref()),
        ("list_pages", Some("curl"))
    );
    stop.send(()).ok();
    server.await.unwrap().unwrap();
}

/// What the server answers to `body`, posted with `headers`.
async fn post(addr: SocketAddr, headers: &str, body: &str) -> String {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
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
