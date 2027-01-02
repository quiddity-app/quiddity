//! The `quiddity-node` binary end to end: import, serve, sync, export.
#![expect(clippy::unwrap_used, reason = "a test failing to set up should panic")]

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};

use quiddity_core::AvailabilityTier;

fn node(graph: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_quiddity-node"));
    command
        .arg("--graph")
        .arg(graph)
        .env("QUIDDITY_CONFIG_DIR", common::keys(graph));
    command
}

/// Runs to completion, returning stdout; panics with stderr on failure.
fn run(command: &mut Command) -> String {
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{command:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Every file under `dir`, by relative path.
fn files(dir: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for sub in ["entities", "journals"] {
        for entry in fs::read_dir(dir.join(sub)).unwrap() {
            let path = entry.unwrap().path();
            let name = format!("{sub}/{}", path.file_name().unwrap().to_string_lossy());
            out.insert(name, fs::read_to_string(path).unwrap());
        }
    }
    out
}

/// A graph that something has open to edit is refused at once by a command
/// that would edit it, and not overwritten later; commands that only read go
/// on working.
#[tokio::test]
async fn a_graph_open_elsewhere_is_not_edited_by_a_second_process() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("graph");
    let store = common::store(&dir);
    store.init(false).await.unwrap();
    store.load().await.unwrap();

    let md = tmp.path().join("md");
    fs::create_dir_all(&md).unwrap();
    fs::write(md.join("Hello.md"), "- hello\n").unwrap();
    let mut import = node(&dir);
    import.arg("import").arg(&md);
    let refused = tokio::task::spawn_blocking(move || import.output())
        .await
        .unwrap()
        .unwrap();
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("open in another process"), "{stderr}");

    run(node(&dir).arg("export").arg(tmp.path().join("out")));
    drop(store);
    run(node(&dir).arg("import").arg(&md));
}

#[test]
fn import_serve_sync_export() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, b, c) = (
        tmp.path().join("a"),
        tmp.path().join("b"),
        tmp.path().join("c"),
    );

    let logseq = tmp.path().join("logseq-graph");
    fs::create_dir_all(logseq.join("pages")).unwrap();
    fs::create_dir_all(logseq.join("journals")).unwrap();
    fs::write(
        logseq.join("pages/Jane.md"),
        "alias:: JD\n\n- A person\n\t- with a child\n",
    )
    .unwrap();
    fs::write(logseq.join("journals/2026_10_25.md"), "- Met [[JD]]\n").unwrap();

    let a_id = run(node(&a).arg("init"));
    assert_eq!(
        run(node(&a).arg("import").arg(&logseq)),
        "imported 2 entities"
    );
    let b_id = run(node(&b).args(["init", "--blank"]));
    run(node(&c).args(["init", "--blank"]));
    let from_b = tmp.path().join("from-b");
    fs::create_dir_all(from_b.join("pages")).unwrap();
    fs::write(from_b.join("pages/Bob.md"), "- Written on b\n").unwrap();
    let early = node(&b).arg("import").arg(&from_b).output().unwrap();
    assert!(!early.status.success(), "a blank replica must join first");

    // b is let in by being listed in the graph, not by a flag.
    assert_eq!(
        run(node(&a).args(["allow", &b_id])),
        format!("{b_id} may connect")
    );
    // Allowing it is what undoes removing it.
    assert_eq!(
        run(node(&a).args(["remove", &b_id])),
        format!("{b_id} may no longer connect")
    );
    assert!(!run(node(&a).arg("devices")).contains(&b_id));
    let again = node(&a).args(["remove", &b_id]).output().unwrap();
    assert!(!again.status.success(), "it isn't listed any more");
    let own = node(&a).args(["remove", &a_id]).output().unwrap();
    assert!(!own.status.success(), "it would only shut itself out");
    run(node(&a).args(["allow", &b_id]));
    assert!(run(node(&a).arg("devices")).contains(&b_id));
    let mut server = node(&a)
        .args(["serve", "--local", "127.0.0.1:0"])
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(server.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let addr = line.trim().rsplit(' ').next().unwrap().to_owned();
    assert!(line.starts_with(&format!("serving {a_id} at ")), "{line}");

    let sync = |graph: &Path| {
        node(graph)
            .args(["sync", &a_id, "--addr", &addr, "--local", "127.0.0.1:0"])
            .output()
            .unwrap()
    };
    let synced = |graph: &Path| {
        let output = sync(graph);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stderr}");
    };
    // b joins, then adds something of its own, which the server must save
    // as it arrives: it's killed, not stopped, so it can't save later.
    synced(&b);
    run(node(&b).arg("import").arg(&from_b));
    synced(&b);
    assert!(!sync(&c).status.success(), "c isn't listed");
    server.kill().unwrap();
    server.wait().unwrap();

    for (graph, out) in [(&a, "a-out"), (&b, "b-out"), (&c, "c-out")] {
        run(node(graph).arg("export").arg(tmp.path().join(out)));
    }
    // Both know both devices: each records itself when it saves, and the
    // records reach the other by syncing. c was refused, and hasn't joined.
    for (graph, me, other) in [(&a, &a_id, &b_id), (&b, &b_id, &a_id)] {
        let devices = run(node(graph).arg("devices"));
        let lines: Vec<&str> = devices.lines().collect();
        assert_eq!(lines.len(), 2, "{devices}");
        let listed = |id: &str, mine: bool| {
            lines
                .iter()
                .any(|l| l.starts_with(id) && l.ends_with("(this device)") == mine)
        };
        assert!(listed(me, true) && listed(other, false), "{devices}");
    }
    assert_eq!(run(node(&c).arg("devices")), "");

    let exported = files(&tmp.path().join("a-out"));
    assert_eq!(exported.len(), 3);
    assert_eq!(files(&tmp.path().join("b-out")), exported);
    assert!(files(&tmp.path().join("c-out")).is_empty());
}

/// A running node answers `GET /status` with what it knows of itself, and
/// nothing else.
#[test]
fn serve_debug_http_reports_status() {
    use std::io::{Read, Write};
    let tmp = tempfile::tempdir().unwrap();
    let graph = tmp.path().join("g");
    let id = run(node(&graph).arg("init"));
    let mut server = node(&graph)
        .args([
            "serve",
            "--allow-any",
            "--local",
            "127.0.0.1:0",
            "--debug-http",
            "127.0.0.1:0",
        ])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(server.stdout.take().unwrap());
    let (mut serving, mut http) = (String::new(), String::new());
    out.read_line(&mut serving).unwrap();
    out.read_line(&mut http).unwrap();
    let addr = http
        .trim()
        .strip_prefix("debug http at ")
        .unwrap()
        .to_owned();

    let get = |request: &str| {
        let mut stream = std::net::TcpStream::connect(&addr).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    };
    let ok = get("GET /status HTTP/1.1\r\nHost: x\r\n\r\n");
    let missing = get("GET /graph HTTP/1.1\r\n\r\n");
    let post = get("POST /status HTTP/1.1\r\n\r\n");
    server.kill().unwrap();
    server.wait().unwrap();

    assert!(ok.starts_with("HTTP/1.1 200 OK"), "{ok}");
    // Only this device is listed, and nobody is connected.
    assert!(ok.contains(&format!(r#""device":"{id}""#)), "{ok}");
    assert!(ok.contains(r#""state":"alone""#), "{ok}");
    assert!(ok.contains(r#""connected":[]"#), "{ok}");
    assert!(missing.starts_with("HTTP/1.1 404"), "{missing}");
    assert!(post.starts_with("HTTP/1.1 405"), "{post}");
}

#[test]
fn serve_needs_to_be_told_who_may_connect() {
    let tmp = tempfile::tempdir().unwrap();
    let graph = tmp.path().join("g");
    run(node(&graph).arg("init"));

    let mut server = node(&graph)
        .args(["serve", "--allow-any", "--local", "127.0.0.1:0"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(server.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    server.kill().unwrap();
    server.wait().unwrap();
    assert!(line.starts_with("serving "), "{line:?}");

    // Only itself is listed, so there is nobody to let in. It must say so
    // at once, not serve to no one.
    let mut refused = node(&graph)
        .arg("serve")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let status = loop {
        if let Some(status) = refused.try_wait().unwrap() {
            break Some(status);
        }
        if std::time::Instant::now() > deadline {
            refused.kill().unwrap();
            refused.wait().unwrap();
            break None;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    assert!(
        status.is_some_and(|s| !s.success()),
        "serve should refuse to start"
    );
    let mut stderr = String::new();
    std::io::Read::read_to_string(&mut refused.stderr.take().unwrap(), &mut stderr).unwrap();
    assert!(stderr.contains("allow"), "{stderr}");
}

/// SIGUSR1 makes a running server export its graph, the hook a backup uses.
#[cfg(unix)]
#[test]
fn sigusr1_exports_the_running_graph() {
    let tmp = tempfile::tempdir().unwrap();
    let (graph, out) = (tmp.path().join("g"), tmp.path().join("out"));
    run(node(&graph).arg("init"));
    let source = tmp.path().join("source");
    fs::create_dir_all(source.join("pages")).unwrap();
    fs::write(source.join("pages/Jane.md"), "- A person\n").unwrap();
    run(node(&graph).arg("import").arg(&source));
    // Stale contents of an earlier export must not survive the replacement.
    fs::create_dir_all(&out).unwrap();
    fs::write(out.join("quiddity.json"), "{}").unwrap();
    fs::write(out.join("stale"), "old").unwrap();

    let (printed, _) = common::serve_and_export(
        node(&graph)
            .args(["serve", "--allow-any", "--local", "127.0.0.1:0", "--export"])
            .arg(&out),
        "exported ",
    );
    let line = printed.lines().last().unwrap();
    assert!(line.starts_with("exported 1 entities to "), "{line:?}");
    assert!(!out.join("stale").exists());
    assert!(!tmp.path().join("out.new").exists());
    assert!(!tmp.path().join("out.old").exists());
    assert_eq!(files(&out).keys().collect::<Vec<_>>(), ["entities/Jane.md"]);
}

/// What a static site publishes is the snapshot alone: the graph's file
/// holds the endpoint key, and a key must not leave the device.
#[test]
fn a_published_snapshot_has_no_key_in_it() {
    let tmp = tempfile::tempdir().unwrap();
    let graph = tmp.path().join("graph");
    run(node(&graph).arg("init"));
    let secret = {
        let store = common::store(&graph);
        store.key().unwrap().to_bytes()
    };
    let out = tmp.path().join("graph.loro");
    run(node(&graph).arg("snapshot").arg(&out));

    let bytes = fs::read(&out).unwrap();
    assert!(quiddity_core::Graph::from_snapshot(&bytes).is_ok());
    assert!(!bytes.windows(secret.len()).any(|w| w == secret));
    // The graph's own file is not a snapshot.
    assert!(
        quiddity_core::Graph::from_snapshot(&fs::read(graph.join("graph.quiddity")).unwrap())
            .is_err()
    );
}

/// A site addresses its pages by name, so the names go in a file for the
/// build, and a name two entities share stops it.
#[test]
fn names_are_written_one_a_line_unless_two_clash() {
    let tmp = tempfile::tempdir().unwrap();
    let (graph, md) = (tmp.path().join("graph"), tmp.path().join("md"));
    fs::create_dir_all(&md).unwrap();
    fs::write(md.join("Jane.md"), "- Hello\n").unwrap();
    fs::write(md.join("Café.md"), "- Hello\n").unwrap();
    run(node(&graph).arg("init"));
    run(node(&graph).arg("import").arg(&md));
    let out = tmp.path().join("names.txt");
    run(node(&graph).arg("names").arg(&out));
    assert_eq!(fs::read_to_string(&out).unwrap(), "Café\nJane\n");

    // `jane` is a second entity with the first's name, as far as links go.
    fs::write(md.join("jane.md"), "- Hello\n").unwrap();
    let clashing = tmp.path().join("clashing");
    run(node(&clashing).arg("init"));
    run(node(&clashing).arg("import").arg(&md));
    let failed = node(&clashing).arg("names").arg(&out).output().unwrap();
    assert!(!failed.status.success());
    let stderr = String::from_utf8_lossy(&failed.stderr);
    assert!(stderr.contains(r#"["Jane", "jane"]"#), "{stderr}");
}

#[test]
fn a_graph_has_an_id_that_identify_prints() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, blank) = (tmp.path().join("a"), tmp.path().join("blank"));
    run(node(&a).arg("init"));
    let id = run(node(&a).arg("identify"));
    assert!(id.starts_with("qgi_"), "{id}");
    assert_eq!(
        run(node(&a).arg("identify")),
        id,
        "it is the same each time"
    );

    // A replica that has yet to join has none to print, and makes none.
    run(node(&blank).args(["init", "--blank"]));
    let output = node(&blank).arg("identify").output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("blank replica"));
}

/// A graph from before graphs had IDs (`tests/fixtures/before-graph-ids.loro`,
/// made by the build that preceded them) is still a graph: it opens, and
/// `identify` gives it an ID that is kept, and leaves its content as it was.
#[tokio::test]
async fn a_graph_from_before_ids_is_given_one_by_identify() {
    use quiddity_core::Graph;

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("old");
    let old = Graph::from_snapshot(include_bytes!("fixtures/before-graph-ids.loro")).unwrap();
    assert_eq!(old.graph_id(), None);
    let before = old.snapshot().unwrap();
    let store = common::store(&dir);
    store.init(false).await.unwrap();
    store.save(old).await.unwrap();
    assert_eq!(
        store.load_to_read().await.unwrap().graph_id(),
        None,
        "saving gives none"
    );
    drop(store);

    let id = run(node(&dir).arg("identify"));
    assert!(id.starts_with("qgi_"), "{id}");
    assert_eq!(run(node(&dir).arg("identify")), id, "it is kept");

    let loaded = common::store(&dir).load_to_read().await.unwrap();
    assert_eq!(loaded.graph_id().unwrap().to_string(), id);
    let names = |graph: &Graph| {
        let mut names: Vec<_> = graph
            .roots()
            .into_iter()
            .map(|b| graph.text(b).unwrap())
            .collect();
        names.sort();
        names
    };
    assert_eq!(
        names(&loaded),
        names(&Graph::from_snapshot(&before).unwrap())
    );
    assert!(
        names(&loaded).contains(&"Jane".to_owned()),
        "{:?}",
        names(&loaded)
    );
}

/// `-g` can name the graph's file: it is made there, with only its lock
/// beside it, and the same name finds it again.
#[test]
fn a_graph_can_be_named_by_its_file() {
    let tmp = tempfile::tempdir().unwrap();
    // The device's key is kept apart, so that what is beside the file is only
    // what the graph made.
    let keys = tempfile::tempdir().unwrap();
    let node = |file: &Path| {
        let mut command = node(file);
        command.env("QUIDDITY_CONFIG_DIR", keys.path());
        command
    };
    let file = tmp.path().join("notes.quiddity");
    let id = run(node(&file).arg("init"));
    assert_eq!(run(node(&file).arg("id")), id);
    let mut beside: Vec<_> = fs::read_dir(tmp.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    beside.sort();
    assert_eq!(beside, ["notes.quiddity", "notes.quiddity.lock"]);

    let out = tmp.path().join("snapshot.loro");
    run(node(&file).arg("snapshot").arg(&out));
    assert!(out.exists());
    let again = node(&file).arg("init").output().unwrap();
    assert!(!again.status.success());
}

/// A graph imported before names were decoded is put right by `decode-names`,
/// which says what it would do first when asked, and has nothing to do twice.
#[test]
fn decode_names_repairs_an_earlier_import() {
    let tmp = tempfile::tempdir().unwrap();
    let graph = tmp.path().join("g");
    let logseq = tmp.path().join("logseq-graph");
    fs::create_dir_all(logseq.join("pages")).unwrap();
    // A title is taken as it stands, which is how a graph came to hold this name.
    fs::write(
        logseq.join("pages/What.md"),
        "title:: What%3F\n\n- Who knows\n",
    )
    .unwrap();
    fs::write(
        logseq.join("pages/Where.md"),
        "title:: Where%2Fto\n\n- Over there\n",
    )
    .unwrap();
    run(node(&graph).arg("init"));
    run(node(&graph).arg("import").arg(&logseq));

    let dry = run(node(&graph).args(["decode-names", "--dry-run"]));
    let report = "What%3F -> What?\nWhere%2Fto -> Where/to\nWhere/to: parent is Where";
    assert_eq!(dry, format!("{report}\nwould rename 2 entities"));
    let done = run(node(&graph).arg("decode-names"));
    assert_eq!(done, format!("{report}\nrenamed 2 entities"));
    assert_eq!(run(node(&graph).arg("decode-names")), "renamed 0 entities");

    let export = tmp.path().join("export");
    run(node(&graph).arg("export").arg(&export));
    let exported = files(&export);
    let page = exported.values().find(|t| t.contains("Who knows")).unwrap();
    assert!(page.starts_with("title:: What?\n"), "{page}");
    assert!(!page.contains("alias"), "{page}");
    let whereto = exported
        .values()
        .find(|t| t.contains("Over there"))
        .unwrap();
    assert!(whereto.contains("parent:: [[Where]]"), "{whereto}");
}

/// An `mcp` process and the client's end of its standard input and output.
struct McpClient {
    process: std::process::Child,
    stdin: Option<std::process::ChildStdin>,
    replies: BufReader<std::process::ChildStdout>,
}

impl McpClient {
    /// Starts it over `graph` and completes the handshake.
    fn start(graph: &Path) -> Self {
        Self::start_with(graph, &[])
    }

    /// As `start`, with more arguments for `mcp`.
    fn start_with(graph: &Path, extra: &[&str]) -> Self {
        let mut process = node(graph)
            // `-vv` makes the log as loud as it gets: none of it may reach stdout.
            .args(["-vv", "mcp", "--local", "127.0.0.1:0"])
            .args(extra)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut client = Self {
            stdin: process.stdin.take(),
            replies: BufReader::new(process.stdout.take().unwrap()),
            process,
        };
        client.send(serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": {"name": "test", "version": "0"},
            },
        }));
        let init = client.reply();
        assert_eq!(init["result"]["serverInfo"]["name"], "quiddity", "{init}");
        client.send(serde_json::json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        client
    }

    fn send(&mut self, message: serde_json::Value) {
        use std::io::Write;
        writeln!(self.stdin.as_mut().unwrap(), "{message}").unwrap();
    }

    /// The next line of stdout, which must be JSON.
    fn reply(&mut self) -> serde_json::Value {
        let mut line = String::new();
        self.replies.read_line(&mut line).unwrap();
        serde_json::from_str(&line)
            .unwrap_or_else(|e| panic!("stdout held something other than JSON ({e}): {line:?}"))
    }

    /// Adds a page, and waits for the reply that says it was added.
    fn create_page(&mut self, name: &str) {
        self.send(serde_json::json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": "add", "arguments": {"op": "page", "page": name, "outline": "- Hello"}},
        }));
        let made = self.reply();
        assert_ne!(made["result"]["isError"], true, "{made}");
    }
}

/// What it offers, each as a tool and one of its operations.
impl McpClient {
    fn offered(&mut self) -> Vec<String> {
        self.send(serde_json::json!({"jsonrpc": "2.0", "id": 3, "method": "tools/list"}));
        let listed = self.reply();
        listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|t| {
                let name = t["name"].as_str().unwrap();
                let ops = t["inputSchema"]["properties"]["op"]["enum"]
                    .as_array()
                    .unwrap();
                ops.iter()
                    .map(move |op| format!("{name} {}", op.as_str().unwrap()))
            })
            .collect()
    }
}

/// The text of the page `name` in `graph`, as exported, once the node is gone.
fn exported_page(graph: &Path, name: &str) -> String {
    let out = graph.with_file_name("out");
    run(node(graph).arg("export").arg(&out));
    fs::read_to_string(out.join(format!("entities/{name}.md"))).unwrap()
}

/// The tier the device that keeps `graph` says it is in, once the node is gone.
async fn recorded_tier(graph: &Path) -> Option<AvailabilityTier> {
    let store = common::store(graph);
    let me = store.key().unwrap().public().to_string();
    let devices = store.load_to_read().await.unwrap().devices();
    devices.into_iter().find(|d| d.id == me).unwrap().tier
}

/// What `mcp` must get right to be usable by a client: standard output holds
/// the protocol and nothing else, an edit made through it is saved by the time
/// the process has gone, and closing standard input is how it is told to stop.
/// It lasts only as long as its client, and tells the other devices so.
#[tokio::test]
async fn mcp_speaks_only_json_rpc_on_stdout_and_saves_what_is_added() {
    let tmp = tempfile::tempdir().unwrap();
    let graph = tmp.path().join("g");
    run(node(&graph).arg("init"));

    let mut client = McpClient::start(&graph);
    client.create_page("From an assistant");
    // The client going away is the end of the session.
    drop(client.stdin.take());
    assert!(client.process.wait().unwrap().success());
    assert!(exported_page(&graph, "From an assistant").contains("- Hello"));
    assert_eq!(
        recorded_tier(&graph).await,
        Some(AvailabilityTier::McpServer)
    );
}

/// A client that stops a server by signal, rather than by closing its input,
/// still gets what it wrote saved.
#[cfg(unix)]
#[test]
fn mcp_saves_what_is_added_when_it_is_terminated() {
    let tmp = tempfile::tempdir().unwrap();
    let graph = tmp.path().join("g");
    run(node(&graph).arg("init"));

    let mut client = McpClient::start(&graph);
    client.create_page("Before the signal");
    let pid = client.process.id().to_string();
    assert!(
        Command::new("kill")
            .args(["-TERM", &pid])
            .status()
            .unwrap()
            .success()
    );
    // A clean exit, not death by the signal.
    assert!(client.process.wait().unwrap().success());
    assert!(exported_page(&graph, "Before the signal").contains("- Hello"));
}

/// `--editable` is what makes the tools that change or delete appear, and
/// `--edit-properties` those for a page's properties alone.
#[test]
fn mcp_offers_editing_only_with_editable() {
    let dir = tempfile::tempdir().unwrap();
    let graph = dir.path().join("graph");
    run(node(&graph).arg("init"));
    let mut plain = McpClient::start(&graph);
    assert!(!plain.offered().contains(&"change block".to_owned()));
    drop(plain.stdin.take());
    plain.process.wait().unwrap();
    let mut properties = McpClient::start_with(&graph, &["--edit-properties"]);
    let offered = properties.offered();
    assert!(offered.contains(&"change property".to_owned()));
    assert!(!offered.contains(&"change block".to_owned()));
    drop(properties.stdin.take());
    properties.process.wait().unwrap();
    let mut editable = McpClient::start_with(&graph, &["--editable"]);
    assert!(editable.offered().contains(&"change block".to_owned()));
    drop(editable.stdin.take());
    editable.process.wait().unwrap();
}

/// One HTTP/1.1 POST of `body` to `addr`, with `host` as its `Host`: the
/// status line and everything after it.
fn post(addr: &str, host: &str, body: &str) -> String {
    post_to(addr, "/mcp", host, body)
}

/// As `post`, to `path`.
fn post_to(addr: &str, path: &str, host: &str, body: &str) -> String {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(addr).unwrap();
    write!(
        stream,
        "POST {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\
         Content-Type: application/json\r\nAccept: application/json, text/event-stream\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).unwrap();
    reply
}

/// `--http` serves MCP on a socket and keeps standard output for the one line
/// that says where, answers a client, refuses a `Host` it wasn't told of, and
/// stops cleanly on a signal. It is as available as `serve` is.
#[cfg(unix)]
#[tokio::test]
async fn mcp_serves_http_when_asked() {
    let tmp = tempfile::tempdir().unwrap();
    let graph = tmp.path().join("g");
    run(node(&graph).arg("init"));
    let mut process = node(&graph)
        .args(["mcp", "--local", "127.0.0.1:0", "--http", "127.0.0.1:0"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(process.stdout.take().unwrap());
    let mut line = String::new();
    out.read_line(&mut line).unwrap();
    let addr = line
        .trim()
        .strip_prefix("listening on http://")
        .unwrap_or_else(|| panic!("unexpected first line {line:?}"))
        .to_owned();

    let initialize = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "test", "version": "0"},
        },
    })
    .to_string();
    let reply = post(&addr, &addr, &initialize);
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    assert!(reply.contains("\"name\":\"quiddity\""), "{reply}");
    let rebound = post(&addr, "evil.example", &initialize);
    assert!(rebound.starts_with("HTTP/1.1 403"), "{rebound}");

    let pid = process.id().to_string();
    assert!(
        Command::new("kill")
            .args(["-TERM", &pid])
            .status()
            .unwrap()
            .success()
    );
    assert!(process.wait().unwrap().success());
    assert_eq!(recorded_tier(&graph).await, Some(AvailabilityTier::Always));
}

/// With several `--graph`s, each is served at a path of its name, and any other
/// path says which there are.
#[cfg(unix)]
#[test]
fn mcp_serves_each_of_several_graphs_at_its_own_path() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, b) = (tmp.path().join("a"), tmp.path().join("b"));
    run(node(&a).arg("init"));
    run(node(&b)
        .env("QUIDDITY_CONFIG_DIR", common::keys(&a))
        .arg("init"));
    let mut process = node(&a)
        .arg("--graph")
        .arg(&b)
        .args(["mcp", "--local", "127.0.0.1:0", "--http", "127.0.0.1:0"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(process.stdout.take().unwrap());
    let mut line = String::new();
    out.read_line(&mut line).unwrap();
    let addr = line
        .trim()
        .strip_prefix("listening on http://")
        .unwrap_or_else(|| panic!("unexpected first line {line:?}"))
        .to_owned();

    let initialize = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "test", "version": "0"},
        },
    })
    .to_string();
    for path in ["/a", "/b/", "/b/anything"] {
        let reply = post_to(&addr, path, &addr, &initialize);
        assert!(reply.starts_with("HTTP/1.1 200"), "{path}: {reply}");
        assert!(reply.contains("\"name\":\"quiddity\""), "{path}: {reply}");
    }
    for path in ["/", "/mcp", "/c"] {
        let reply = post_to(&addr, path, &addr, &initialize);
        assert!(reply.starts_with("HTTP/1.1 404"), "{path}: {reply}");
        assert!(reply.contains("/a, /b"), "{path}: {reply}");
        // The names are for a client the server would talk to at all.
        let rebound = post_to(&addr, path, "evil.example", &initialize);
        assert!(rebound.starts_with("HTTP/1.1 403"), "{path}: {rebound}");
        assert!(!rebound.contains("/a, /b"), "{path}: {rebound}");
    }
    // An escaped name is the name.
    let reply = post_to(&addr, "/%61", &addr, &initialize);
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    common::interrupt(&mut process);
    assert!(process.wait().unwrap().success());
}

/// `--allow-host` means nothing without `--http`.
#[test]
fn mcp_allow_host_needs_http() {
    let tmp = tempfile::tempdir().unwrap();
    let graph = tmp.path().join("g");
    let output = node(&graph)
        .args(["mcp", "--allow-host", "example.com"])
        .output()
        .unwrap();
    // Clap's usage error, not the missing graph this one would also fail on.
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--http"), "{stderr}");
}

/// `import --times` dates the pages it names, and a line that is not
/// `created`, `modified` and a path stops the import before it changes
/// anything.
#[test]
fn import_reads_the_times_it_is_given() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("graph");
    run(node(&dir).arg("init"));
    let md = tmp.path().join("md");
    fs::create_dir_all(&md).unwrap();
    fs::write(md.join("Hello.md"), "- hello\n").unwrap();

    let times = tmp.path().join("times.tsv");
    fs::write(&times, "1000000000\tsoon\tHello.md\n").unwrap();
    let refused = node(&dir)
        .arg("import")
        .arg(&md)
        .arg("--times")
        .arg(&times)
        .output()
        .unwrap();
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("times.tsv:1"), "{stderr}");

    fs::write(&times, "1000000000\t1100000000\tHello.md\n").unwrap();
    let said = run(node(&dir).arg("import").arg(&md).arg("--times").arg(&times));
    assert!(said.contains("imported 1 entities"), "{said}");
}

/// One process serves several graphs, each known by its directory's name, with
/// an ID and a status of its own; and a command that edits one graph refuses
/// to be pointed at two.
#[test]
fn serve_holds_several_graphs_at_once() {
    use std::io::{Read, Write};

    let tmp = tempfile::tempdir().unwrap();
    let (a, b) = (tmp.path().join("a"), tmp.path().join("b"));
    // One device holds both, so they share its key directory.
    let (a_id, b_id) = (
        run(node(&a).arg("init")),
        run(node(&b)
            .env("QUIDDITY_CONFIG_DIR", common::keys(&a))
            .arg("init")),
    );
    assert_ne!(a_id, b_id, "each graph has its own device ID");

    // `node` names one graph, so the second is added after it.
    let mut server = node(&a)
        .arg("--graph")
        .arg(&b)
        .args(["serve", "--allow-any", "--local", "127.0.0.1:0"])
        .args(["--debug-http", "127.0.0.1:0"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(server.stdout.take().unwrap());
    let mut lines = vec![String::new(); 3];
    for line in &mut lines {
        out.read_line(line).unwrap();
    }
    assert!(
        lines[0].starts_with(&format!("serving a {a_id} at ")),
        "{lines:?}"
    );
    assert!(
        lines[1].starts_with(&format!("serving b {b_id} at ")),
        "{lines:?}"
    );
    let addr = lines[2].trim().strip_prefix("debug http at ").unwrap();
    let get = |path: &str| {
        let mut stream = std::net::TcpStream::connect(addr).unwrap();
        write!(stream, "GET {path} HTTP/1.1\r\n\r\n").unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    };
    let (list, first, second) = (get("/"), get("/a/status"), get("/b"));
    common::interrupt(&mut server);

    assert!(list.ends_with(r#"{"graphs":["a","b"]}"#), "{list}");
    assert!(first.contains(&format!(r#""device":"{a_id}""#)), "{first}");
    assert!(
        second.contains(&format!(r#""device":"{b_id}""#)),
        "{second}"
    );

    let two = node(&a)
        .arg("--graph")
        .arg(&b)
        .arg("devices")
        .output()
        .unwrap();
    assert!(!two.status.success());
    assert!(
        String::from_utf8_lossy(&two.stderr).contains("takes one graph"),
        "{}",
        String::from_utf8_lossy(&two.stderr)
    );
}

/// `--allow NAME=ID` lets a device into that graph and no other served
/// beside it.
#[cfg(unix)]
#[test]
fn a_device_allowed_one_graph_is_refused_the_others() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, b) = (tmp.path().join("a"), tmp.path().join("b"));
    run(node(&a).arg("init"));
    run(node(&b)
        .env("QUIDDITY_CONFIG_DIR", common::keys(&a))
        .arg("init"));
    // Another device, and a second one so that `b` has someone to serve.
    let (other, third) = (tmp.path().join("c/g"), tmp.path().join("d/g"));
    let other_id = run(node(&other).args(["init", "--blank"]));
    let third_id = run(node(&third).args(["init", "--blank"]));

    let mut server = node(&a)
        .arg("--graph")
        .arg(&b)
        .args(["serve", "--local", "127.0.0.1:0"])
        .args(["--allow", &format!("a={other_id}")])
        .args(["--allow", &format!("b={third_id}")])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(server.stdout.take().unwrap());
    let mut served = || {
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        let mut words = line.split_whitespace().skip(2);
        let id = words.next().unwrap().to_owned();
        let addr = words.nth(1).unwrap().to_owned();
        (id, addr)
    };
    let (first, second) = (served(), served());
    let sync = |(id, addr): &(String, String)| {
        node(&other)
            .args(["sync", id, "--addr", addr, "--local", "127.0.0.1:0"])
            .output()
            .unwrap()
    };
    let (refused, allowed) = (sync(&second), sync(&first));
    common::interrupt(&mut server);

    assert!(!refused.status.success(), "{refused:?}");
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("hasn't let this device in"),
        "{}",
        String::from_utf8_lossy(&refused.stderr)
    );
    assert!(allowed.status.success(), "{allowed:?}");
}

/// Two graphs with one name could not be told apart in a status or an export.
#[test]
fn graphs_of_one_name_are_not_served_together() {
    let tmp = tempfile::tempdir().unwrap();
    let (first, second) = (tmp.path().join("x/g"), tmp.path().join("y/g"));
    run(node(&first).arg("init"));
    run(node(&second).arg("init"));
    let refused = node(&first)
        .arg("--graph")
        .arg(&second)
        .args(["serve", "--allow-any", "--local", "127.0.0.1:0"])
        .output()
        .unwrap();
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("two graphs are called g"),
        "{}",
        String::from_utf8_lossy(&refused.stderr)
    );
}

/// With several graphs, SIGUSR1 exports each into a directory of its name.
#[test]
fn sigusr1_exports_each_of_several_graphs_to_its_own_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, b, out) = (
        tmp.path().join("a"),
        tmp.path().join("b"),
        tmp.path().join("out"),
    );
    run(node(&a).arg("init"));
    run(node(&b)
        .env("QUIDDITY_CONFIG_DIR", common::keys(&a))
        .arg("init"));
    for (graph, page) in [(&a, "Jane"), (&b, "Joan")] {
        let source = tmp.path().join(format!("source-{page}"));
        fs::create_dir_all(source.join("pages")).unwrap();
        fs::write(source.join(format!("pages/{page}.md")), "- A person\n").unwrap();
        run(node(graph)
            .env("QUIDDITY_CONFIG_DIR", common::keys(&a))
            .arg("import")
            .arg(&source));
    }

    let (printed, _) = common::serve_and_export(
        node(&a)
            .arg("--graph")
            .arg(&b)
            .args(["serve", "--allow-any", "--local", "127.0.0.1:0", "--export"])
            .arg(&out),
        "out/b",
    );
    assert!(printed.contains("exported 1 entities to"), "{printed}");
    assert_eq!(
        files(&out.join("a")).keys().collect::<Vec<_>>(),
        ["entities/Jane.md"]
    );
    assert_eq!(
        files(&out.join("b")).keys().collect::<Vec<_>>(),
        ["entities/Joan.md"]
    );
}

/// Without `--export`, SIGUSR1 is logged and does nothing, and the node goes
/// on serving (the signal's default action would end it).
#[test]
fn sigusr1_without_an_export_is_ignored() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, b) = (tmp.path().join("a"), tmp.path().join("b"));
    run(node(&a).arg("init"));
    run(node(&b)
        .env("QUIDDITY_CONFIG_DIR", common::keys(&a))
        .arg("init"));
    let (printed, logged) = common::serve_and_export(
        node(&a)
            .arg("--graph")
            .arg(&b)
            .args(["serve", "--allow-any", "--local", "127.0.0.1:0"]),
        "SIGUSR1 ignored",
    );
    assert!(!printed.contains("exported"), "{printed}");
    assert!(logged.contains("--export"), "{logged}");
}

/// What an import left behind is said, not only logged.
#[cfg(unix)]
#[test]
fn import_names_what_it_left() {
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().unwrap();
    let (graph, md) = (tmp.path().join("graph"), tmp.path().join("md"));
    fs::create_dir_all(md.join("assets")).unwrap();
    fs::write(md.join("Jane.md"), "- Hello\n").unwrap();
    fs::write(md.join("assets/cat.png"), "a picture").unwrap();
    symlink(md.join("Jane.md"), md.join("link.md")).unwrap();
    run(node(&graph).arg("init"));
    let said = run(node(&graph).arg("import").arg(&md));
    let link = md.join("link.md");
    assert_eq!(
        said,
        format!(
            "imported 1 entities\nleft {}: a symbolic link\n\
             imported 0 files, for 0 links\nleft assets/cat.png: no block links to it",
            link.display()
        )
    );
}

/// A Logseq graph's files come with its pages, and can be brought in later for
/// one that was imported without them.
#[test]
fn logseq_files_are_imported_with_the_pages_or_after() {
    let tmp = tempfile::tempdir().unwrap();
    let logseq = tmp.path().join("logseq");
    fs::create_dir_all(logseq.join("pages")).unwrap();
    let page = "- ![cat.png](../assets/cat_1_0.png)\n- [gone](../assets/gone.pdf)\n";
    fs::write(logseq.join("pages/Cats.md"), page).unwrap();
    let graph = tmp.path().join("graph");
    run(node(&graph).arg("init"));
    run(node(&graph).arg("import").arg(&logseq));
    let import_files =
        |more: &[&str]| run(node(&graph).arg("import-files").args(more).arg(&logseq));
    let none = node(&graph)
        .arg("import-files")
        .arg(&logseq)
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&none.stderr).contains("no assets directory"));

    fs::create_dir(logseq.join("assets")).unwrap();
    fs::write(logseq.join("assets/cat_1_0.png"), "a picture").unwrap();
    fs::write(logseq.join("assets/dog.png"), "another").unwrap();
    let left = "left a link to assets/gone.pdf: there is no such file\n\
                left assets/dog.png: no block links to it";
    assert_eq!(
        import_files(&["--dry-run"]),
        format!("would import assets/cat_1_0.png\nwould import 1 files\n{left}")
    );
    assert_eq!(
        import_files(&[]),
        format!("imported 1 files, for 1 links\n{left}")
    );
    assert!(import_files(&[]).starts_with("imported 0 files, for 0 links\n"));

    // The same with the pages, into another graph.
    let fresh = tmp.path().join("fresh");
    run(node(&fresh).arg("init"));
    let said = run(node(&fresh).arg("import").arg("--dry-run").arg(&logseq));
    assert!(said.contains("would import 1 files"), "{said}");
    let said = run(node(&fresh).arg("import").arg(&logseq));
    assert_eq!(
        said,
        format!("imported 1 entities\nimported 1 files, for 1 links\n{left}")
    );

    let hash = quiddity_node::blobs::Hash::new("a picture");
    for graph in [&graph, &fresh] {
        let out = tmp.path().join("out");
        run(node(graph).arg("export").arg(&out));
        let file = fs::read_to_string(out.join(format!("assets/{hash}.png"))).unwrap();
        assert_eq!(file, "a picture");
        assert_eq!(
            fs::read_to_string(out.join("entities/Cats.md")).unwrap(),
            format!(
                "title:: Cats\n\n- ##blob({hash}, image/png, 9, cat.png)\n\
                 - [gone](../assets/gone.pdf)\n"
            )
        );
        // Quiddity's own files are still known by their hashes.
        let copy = tmp.path().join("copy");
        run(node(&copy).arg("init"));
        let said = run(node(&copy).arg("import").arg("--dry-run").arg(&out));
        assert_eq!(said, "would add Cats\nwould import 1 entities");
        let said = run(node(&copy).arg("import").arg(&out));
        assert_eq!(said, "imported 1 entities\nimported 1 files");
        fs::remove_dir_all(&out).unwrap();
        fs::remove_dir_all(&copy).unwrap();
    }
}

/// Importing an export into the graph it came from brings back what has gone,
/// says what it left, and with `--dry-run` only says.
#[test]
fn import_restores_what_a_graph_has_lost() {
    let tmp = tempfile::tempdir().unwrap();
    let [graph, md, more, out] = ["graph", "md", "more", "out"].map(|d| tmp.path().join(d));
    fs::create_dir_all(&md).unwrap();
    fs::write(md.join("Jane.md"), "- Hello\n").unwrap();
    run(node(&graph).arg("init"));
    run(node(&graph).arg("import").arg(&md));
    run(node(&graph).arg("export").arg(&out));
    assert_eq!(
        run(node(&graph).arg("import").arg(&out)),
        "imported 0 entities\n1 were here already"
    );

    // One more file, as if its page had gone, and one that has changed.
    fs::write(out.join("entities/Lost.md"), "title:: Lost\n\n- Found\n").unwrap();
    fs::write(out.join("entities/Jane.md"), "title:: Jane\n\n- Bye\n").unwrap();
    let left = "left entities/Jane.md: the graph's own is different";
    for _ in 0..2 {
        assert_eq!(
            run(node(&graph).arg("import").arg("--dry-run").arg(&out)),
            format!("would add Lost\nwould import 1 entities\n{left}")
        );
    }
    assert_eq!(
        run(node(&graph).arg("import").arg(&out)),
        format!("imported 1 entities\n{left}")
    );
    run(node(&graph).arg("export").arg(&more));
    assert_eq!(
        fs::read_to_string(more.join("entities/Jane.md")).unwrap(),
        "title:: Jane\n\n- Hello\n"
    );
    assert!(more.join("entities/Lost.md").is_file());
}

/// A dry run only reads. Run with another device's key, as when the command
/// line is pointed at the app's graph without `--config-dir`, loading the graph
/// to edit it would give it a new node ID and save that.
#[test]
fn a_dry_run_writes_nothing_to_another_devices_graph() {
    let tmp = tempfile::tempdir().unwrap();
    let [graph, logseq] = ["graph", "logseq"].map(|d| tmp.path().join(d));
    fs::create_dir_all(logseq.join("pages")).unwrap();
    fs::create_dir_all(logseq.join("assets")).unwrap();
    fs::write(
        logseq.join("pages/Cats.md"),
        "- ![cat](../assets/cat.png)\n",
    )
    .unwrap();
    fs::write(logseq.join("assets/cat.png"), "a picture").unwrap();
    run(node(&graph).arg("init"));
    let file = graph.join("graph.quiddity");
    let before = fs::read(&file).unwrap();

    let logseq = logseq.to_str().unwrap();
    for command in [
        &["import", "--dry-run", logseq][..],
        &["import-files", "--dry-run", logseq],
        &["decode-names", "--dry-run"],
        &["gc", "--dry-run"],
    ] {
        run(node(&graph)
            .env("QUIDDITY_CONFIG_DIR", tmp.path().join("other.config"))
            .args(command));
        assert!(
            fs::read(&file).unwrap() == before,
            "{command:?} changed the graph's file"
        );
    }

    // A command that edits does take a new node ID, and says what to pass.
    let edit = node(&graph)
        .env("QUIDDITY_CONFIG_DIR", tmp.path().join("other.config"))
        .arg("decode-names")
        .output()
        .unwrap();
    assert!(edit.status.success());
    let stderr = String::from_utf8_lossy(&edit.stderr);
    assert!(stderr.contains("--config-dir"), "{stderr}");
}
