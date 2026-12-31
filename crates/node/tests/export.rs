//! Blobs in an export: written to `assets/`, and read back.
#![expect(clippy::unwrap_used, reason = "a test failing to set up should panic")]

mod common;

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use quiddity_core::{Asset, Graph, Index};
use quiddity_node::blobs::{Blobs, Exported, Hash, Imported};

fn describe(graph: &Graph, name: &str, bytes: &[u8]) -> Asset {
    let asset = Asset::new(
        &Hash::new(bytes).to_string(),
        "application/octet-stream",
        bytes.len() as u64,
        Some(name),
    )
    .unwrap();
    let page = graph.create_block(None, None, name).unwrap();
    graph.create_blob(page, &asset).unwrap();
    graph.commit();
    asset
}

fn listing(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Each file is written once, named for its hash and what it is, with its
/// own bytes; one this device lacks is counted and left out.
#[tokio::test]
async fn export_writes_each_file_once_and_counts_what_is_missing() {
    let (store, out) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let blobs = Blobs::open(store.path()).unwrap();
    let graph = Arc::new(Graph::new());
    let cat = describe(&graph, "cat.png", b"cat bytes");
    // The same bytes under another name make another entity, one file.
    describe(&graph, "copy of cat.png", b"cat bytes");
    describe(&graph, "away.txt", b"not here");
    let notes = describe(&graph, "notes", b"");
    blobs.put(&b"cat bytes"[..]).await.unwrap();
    blobs.put(&b""[..]).await.unwrap();

    let done = blobs.export_assets(&graph, out.path()).await.unwrap();
    assert_eq!(
        done,
        Exported {
            written: 2,
            missing: 1
        }
    );
    let files = listing(&out.path().join("assets"));
    assert_eq!(files.len(), 2, "{files:?}");
    assert_eq!(
        fs::read(out.path().join("assets").join(cat.file_name())).unwrap(),
        b"cat bytes"
    );
    assert_eq!(
        fs::read(out.path().join("assets").join(notes.file_name())).unwrap(),
        b""
    );
    blobs.shutdown().await.unwrap();
}

/// No assets, or none here, makes no `assets/` at all.
#[tokio::test]
async fn export_makes_no_directory_when_there_is_nothing_to_put_in_it() {
    let (store, out) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let blobs = Blobs::open(store.path()).unwrap();
    let graph = Arc::new(Graph::new());
    assert_eq!(
        blobs.export_assets(&graph, out.path()).await.unwrap(),
        Exported::default()
    );
    describe(&graph, "away.txt", b"not here");
    let done = blobs.export_assets(&graph, out.path()).await.unwrap();
    assert_eq!(
        done,
        Exported {
            written: 0,
            missing: 1
        }
    );
    assert!(!out.path().join("assets").exists());
    blobs.shutdown().await.unwrap();
}

/// Only a file named for the hash of what it holds is kept: a Logseq graph's
/// pictures, a damaged file and a stranger's are left where they are.
#[tokio::test]
async fn import_keeps_only_files_named_for_their_own_hash() {
    let (store, from) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let assets = from.path().join("assets");
    fs::create_dir_all(assets.join("a directory")).unwrap();
    let good = Hash::new(b"good");
    fs::write(assets.join(format!("{good}.txt")), b"good").unwrap();
    // The extension is only a convenience: the name's hash is what counts.
    let bare = Hash::new(b"bare");
    fs::write(assets.join(bare.to_string()), b"bare").unwrap();
    let damaged = Hash::new(b"what it should hold");
    fs::write(assets.join(format!("{damaged}.png")), b"what it does").unwrap();
    fs::write(assets.join("photo.png"), b"a logseq picture").unwrap();
    fs::write(
        assets.join(format!("{}.png", &good.to_string()[1..])),
        b"short",
    )
    .unwrap();

    let blobs = Blobs::open(store.path()).unwrap();
    let done = blobs.import_assets(from.path()).await.unwrap();
    let mut skipped = vec![
        format!("{damaged}.png"),
        format!("{}.png", &good.to_string()[1..]),
        "photo.png".to_owned(),
    ];
    skipped.sort();
    assert_eq!(done, Imported { stored: 2, skipped });
    assert!(blobs.has(good).await.unwrap());
    assert!(blobs.has(bare).await.unwrap());
    assert!(!blobs.has(damaged).await.unwrap());
    assert!(!blobs.has(Hash::new(b"a logseq picture")).await.unwrap());
    // Again is the same.
    assert_eq!(blobs.import_assets(from.path()).await.unwrap(), done);
    // And a directory with no assets/ has nothing to say.
    let none = tempfile::tempdir().unwrap();
    assert_eq!(
        blobs.import_assets(none.path()).await.unwrap(),
        Imported::default()
    );
    // One that can't be listed is not the same as none.
    fs::write(none.path().join("assets"), b"not a directory").unwrap();
    assert!(blobs.import_assets(none.path()).await.is_err());
    blobs.shutdown().await.unwrap();
}

fn node(graph: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_quiddity-node"));
    command
        .arg("--graph")
        .arg(graph)
        .env("QUIDDITY_CONFIG_DIR", common::keys(graph));
    command
}

fn run(command: &mut Command) -> String {
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{command:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// What a person would do: export a graph with files in it with the binary,
/// import the result into another, and find the same files and entities.
#[tokio::test]
async fn files_survive_an_export_and_an_import_with_the_command_line() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, b, out) = (
        tmp.path().join("a"),
        tmp.path().join("b"),
        tmp.path().join("out"),
    );
    let bytes: Vec<u8> = (0..70_000u32).map(|i| (i % 241) as u8).collect();

    let store = common::store(&a);
    let graph = Arc::new(store.init(false).await.unwrap());
    let blobs = Blobs::open(&a).unwrap();
    let asset = describe(&graph, "data.bin", &bytes);
    describe(&graph, "elsewhere.txt", b"on another device");
    blobs.put(bytes.clone()).await.unwrap();
    store.save(Arc::clone(&graph)).await.unwrap();
    blobs.shutdown().await.unwrap();

    assert_eq!(
        run(node(&a).arg("export").arg(&out)),
        "exported 2 entities\nexported 1 files, 1 not on this device yet"
    );
    assert_eq!(
        fs::read(out.join("assets").join(asset.file_name())).unwrap(),
        bytes
    );
    // The entity's own file says what the file is, as text.
    let page = fs::read_to_string(out.join("entities/data.bin.md")).unwrap();
    assert!(page.contains(&asset.line()), "{page}");

    // With every file here there is nothing to say is missing.
    let blobs = Blobs::open(&a).unwrap();
    blobs.put(b"on another device".to_vec()).await.unwrap();
    blobs.shutdown().await.unwrap();
    assert_eq!(
        run(node(&a).arg("export").arg(tmp.path().join("whole"))),
        "exported 2 entities\nexported 2 files"
    );

    run(node(&b).arg("init"));
    assert_eq!(
        run(node(&b).arg("import").arg(&out)),
        "imported 2 entities\nimported 1 files"
    );
    let loaded = common::store(&b).load().await.unwrap();
    let index = Index::build(&loaded).unwrap();
    let mut assets: Vec<_> = index.assets().map(|(_, a)| a).collect();
    assets.sort_by(|x, y| x.name.cmp(&y.name));
    assert_eq!(assets.len(), 2);
    assert_eq!(assets[0], asset);

    let blobs = Blobs::open(&b).unwrap();
    assert_eq!(blobs.get(Hash::new(&bytes)).await.unwrap().to_vec(), bytes);
    assert!(!blobs.has(Hash::new(b"on another device")).await.unwrap());
    blobs.shutdown().await.unwrap();
}

/// The error a command ends with, which it must.
fn fail(command: &mut Command) -> String {
    let output = command.output().unwrap();
    assert!(!output.status.success(), "{command:?} succeeded");
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// A graph that has a file in it whose bytes have rotted, so that exporting it
/// writes the entities and then fails on the file, which no longer matches its
/// hash.
async fn graph_whose_files_cannot_be_read(dir: &Path) {
    let store = common::store(dir);
    let graph = store.init(false).await.unwrap();
    let bytes = b"some bytes";
    describe(&graph, "data.bin", bytes);
    store.save(graph).await.unwrap();
    let blobs = Blobs::open(dir).unwrap();
    blobs.put(bytes.to_vec()).await.unwrap();
    blobs.shutdown().await.unwrap();
    let db = rusqlite::Connection::open(dir.join("graph.quiddity")).unwrap();
    let rotted = db
        .execute("UPDATE blob SET data = zeroblob(size)", [])
        .unwrap();
    assert_eq!(rotted, 1);
}

/// An export that can't write the files of its binaries is not left behind,
/// whole-looking and without them, so the command can be run again.
#[tokio::test]
async fn a_failure_writing_files_takes_out_the_whole_export() {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("a");
    graph_whose_files_cannot_be_read(&a).await;

    // A directory that isn't there is not there afterwards either.
    let out = tmp.path().join("out");
    fail(node(&a).arg("export").arg(&out));
    assert!(!out.exists());

    // One that was there, empty, is left empty.
    fs::create_dir(&out).unwrap();
    fail(node(&a).arg("export").arg(&out));
    assert!(out.is_dir());
    assert!(listing(&out).is_empty(), "{:?}", listing(&out));
}

/// The export refuses a directory with things in it. That refusal must leave
/// them alone, however the command goes on to fail.
#[tokio::test]
async fn a_refused_directory_is_left_as_it_was() {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("a");
    graph_whose_files_cannot_be_read(&a).await;
    let out = tmp.path().join("out");
    fs::create_dir_all(out.join("mine")).unwrap();
    fs::write(out.join("mine/notes.txt"), "keep").unwrap();
    fs::write(out.join("also"), "keep").unwrap();

    let error = fail(node(&a).arg("export").arg(&out));
    assert!(error.contains("not empty"), "{error}");
    assert_eq!(listing(&out), ["also", "mine"]);
    assert_eq!(
        fs::read_to_string(out.join("mine/notes.txt")).unwrap(),
        "keep"
    );
}

/// `serve --export out`, which a SIGUSR1 makes write the graph there.
#[cfg(unix)]
fn serve_exporting(graph: &Path, out: &Path) -> Command {
    let mut command = node(graph);
    command
        .args(["serve", "--allow-any", "--local", "127.0.0.1:0", "--export"])
        .arg(out);
    command
}

/// The backup hook must be able to restore files, not just pages, and must
/// replace an earlier export without a window in which there is none.
#[cfg(unix)]
#[tokio::test]
async fn a_running_node_exports_its_files_over_an_earlier_export() {
    let tmp = tempfile::tempdir().unwrap();
    let (graph_dir, out) = (tmp.path().join("g"), tmp.path().join("out"));
    let bytes = b"the file".to_vec();
    let store = common::store(&graph_dir);
    let graph = Arc::new(store.init(false).await.unwrap());
    let blobs = Blobs::open(&graph_dir).unwrap();
    let asset = describe(&graph, "data.bin", &bytes);
    blobs.put(bytes.clone()).await.unwrap();
    store.save(Arc::clone(&graph)).await.unwrap();
    blobs.shutdown().await.unwrap();
    drop(store);
    fs::create_dir_all(&out).unwrap();
    fs::write(out.join("quiddity.json"), "{}").unwrap();
    fs::write(out.join("stale"), "old").unwrap();

    common::serve_and_export(&mut serve_exporting(&graph_dir, &out), "exported ");

    assert_eq!(
        fs::read(out.join("assets").join(asset.file_name())).unwrap(),
        bytes
    );
    assert!(!out.join("stale").exists());
    for beside in ["out.new", "out.old"] {
        assert!(!tmp.path().join(beside).exists(), "{beside}");
    }
}

/// `--export ~/Documents` must not empty `~/Documents`.
#[cfg(unix)]
#[test]
fn a_directory_that_is_not_an_export_is_left_alone() {
    let tmp = tempfile::tempdir().unwrap();
    let (graph, out) = (tmp.path().join("g"), tmp.path().join("victim"));
    run(node(&graph).arg("init"));
    fs::create_dir_all(&out).unwrap();
    fs::write(out.join("my-thesis.txt"), "precious").unwrap();

    let (_, logged) =
        common::serve_and_export(&mut serve_exporting(&graph, &out), "not an earlier export");

    assert!(logged.contains("export failed"), "{logged}");
    assert_eq!(
        fs::read_to_string(out.join("my-thesis.txt")).unwrap(),
        "precious"
    );
    assert!(!out.join("entities").exists());
}

/// `serving` is what a caller waits for before sending SIGUSR1 (as
/// `serve_and_export` does), so the signal must have a handler by then: until
/// it has, the first to arrive kills the node. The kernel lists the signals a
/// process catches, so a test needn't send one and hope to hit the gap.
#[cfg(target_os = "linux")]
#[test]
fn sigusr1_is_caught_by_the_time_serve_says_it_is_serving() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    use std::sync::mpsc;
    use std::time::Duration;

    const SIGUSR1: u32 = 10;
    let tmp = tempfile::tempdir().unwrap();
    let (graph, out) = (tmp.path().join("g"), tmp.path().join("out"));
    run(node(&graph).arg("init"));
    let mut child = serve_exporting(&graph, &out)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let server = common::Server(child);
    let (first, heard) = mpsc::channel();
    std::thread::spawn(move || {
        let line = BufReader::new(stdout).lines().next();
        drop(first.send(line));
    });
    let line = heard
        .recv_timeout(Duration::from_secs(10))
        .expect("serve said nothing")
        .expect("serve closed stdout")
        .unwrap();
    assert!(line.starts_with("serving "), "{line:?}");

    let status = fs::read_to_string(format!("/proc/{}/status", server.0.id())).unwrap();
    let caught = status
        .lines()
        .find_map(|line| line.strip_prefix("SigCgt:"))
        .map(|mask| u64::from_str_radix(mask.trim(), 16).unwrap())
        .expect("no SigCgt in /proc status");
    assert_ne!(caught & (1 << (SIGUSR1 - 1)), 0, "caught: {caught:#x}");
}
