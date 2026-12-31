//! `quiddity-node rejoin`, against a device that has dropped the history the
//! one that runs it would need to sync.
#![expect(clippy::unwrap_used, reason = "a test failing to set up should panic")]

mod common;

use std::fs;
use std::net::SocketAddr;
use std::path::Path;
use std::process::{Command, Output};

use jiff::Timestamp;
use quiddity_core::{BlockId, Graph};
use quiddity_node::{Allowed, Peer, Server, serve};

const LOCAL: &str = "127.0.0.1:0";

/// A device whose graph is in a file, and the graph that the others hold and
/// serve.
struct Devices {
    tmp: tempfile::TempDir,
    others: Peer,
    server: Server,
    page: BlockId,
}

impl Devices {
    /// The two share a page. `others` does what `meanwhile` says and forgets
    /// how it got there, and the device adds a block that nobody has received.
    async fn apart(meanwhile: impl FnOnce(&Graph, BlockId)) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let origin = Graph::new();
        let page = origin.create_block(None, None, "Page").unwrap();
        origin.create_block(Some(page), None, "shared").unwrap();
        origin.commit();
        let key = common::store(&tmp.path().join("others"));
        key.init(true).await.unwrap();
        let key = key.key().unwrap();
        // Listed, so that the device keeps the history they share.
        origin
            .vouch_for(
                &key.public().to_string(),
                &origin.version(),
                Timestamp::now(),
            )
            .unwrap();

        let store = common::store(&tmp.path().join("graph"));
        store.init(true).await.unwrap();
        let device = store.load().await.unwrap();
        device.import(&origin.snapshot().unwrap()).unwrap();
        device.create_block(Some(page), None, "not sent").unwrap();
        store.save(device).await.unwrap();

        meanwhile(&origin, page);
        origin.commit();
        let compacted =
            Graph::from_snapshot(&origin.shallow_snapshot(&origin.version()).unwrap()).unwrap();
        let others = Peer::new(compacted, Allowed::Any, key.public().to_string());
        let local: SocketAddr = LOCAL.parse().unwrap();
        let server = serve(&others, key, Some(local)).await.unwrap();
        Self {
            tmp,
            others,
            server,
            page,
        }
    }

    /// Runs `quiddity-node COMMAND PEER ARGS…` on the device's graph.
    async fn run(&self, command: &str, args: &[&Path]) -> Output {
        let graph = self.tmp.path().join("graph");
        let addr = self.server.endpoint().bound_sockets()[0].to_string();
        let mut node = Command::new(env!("CARGO_BIN_EXE_quiddity-node"));
        node.arg("--graph")
            .arg(&graph)
            .env("QUIDDITY_CONFIG_DIR", common::keys(&graph))
            .args([command, self.others.device()])
            .args(args)
            .args(["--addr", &addr, "--local", LOCAL]);
        tokio::task::spawn_blocking(move || node.output().unwrap())
            .await
            .unwrap()
    }

    /// The page's blocks, in the device's file.
    async fn texts(&self) -> Vec<String> {
        let store = common::store(&self.tmp.path().join("graph"));
        texts(&store.load_to_read().await.unwrap(), self.page)
    }
}

fn texts(graph: &Graph, page: BlockId) -> Vec<String> {
    let mut texts: Vec<_> = graph
        .children(page)
        .into_iter()
        .map(|b| graph.text(b).unwrap())
        .collect();
    texts.sort();
    texts
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stranded_device_starts_again_and_its_edits_reach_the_others() {
    let devices = Devices::apart(|graph, page| {
        graph.create_block(Some(page), None, "theirs").unwrap();
    })
    .await;
    let copy = devices.tmp.path().join("copy");
    let store = common::store(&devices.tmp.path().join("graph"));
    let (key, node) = (store.key().unwrap().public(), store.node_id().unwrap());

    let refused = devices.run("sync", &[]).await;
    assert!(!refused.status.success(), "it is behind");

    let done = devices.run("rejoin", &[&copy]).await;
    let said = String::from_utf8_lossy(&done.stdout);
    assert!(done.status.success(), "{done:?}");
    assert_eq!(
        said.trim(),
        "rejoined: 1 blocks made again, 0 merged with others' edits, 0 left where the others have them"
    );
    assert_eq!(devices.texts().await, ["not sent", "shared", "theirs"]);
    // The copy is of what the device had, not of what it has now.
    let page = fs::read_to_string(copy.join("entities/Page.md")).unwrap();
    assert!(
        page.contains("not sent") && !page.contains("theirs"),
        "{page}"
    );
    // The same device, editing as a new node: the others hold a different
    // history of what the old one made.
    assert_eq!(store.key().unwrap().public(), key);
    assert_ne!(store.node_id().unwrap(), node);
    // What it made again is a change of its own in the history.
    let graph = store.load_to_read().await.unwrap();
    assert_eq!(
        graph.nodes_of(&key.to_string()),
        [store.node_id().unwrap()],
        "the new node is claimed"
    );

    let synced = devices.run("sync", &[]).await;
    assert!(synced.status.success(), "{synced:?}");
    assert_eq!(
        texts(devices.others.graph(), devices.page),
        ["not sent", "shared", "theirs"]
    );
}

/// A device that isn't behind syncs instead, and one that can't write the copy
/// keeps the graph it has.
#[tokio::test(flavor = "multi_thread")]
async fn a_device_that_cannot_rejoin_is_left_as_it_was() {
    let can_sync = Devices::apart(|_, _| {}).await;
    let copy = can_sync.tmp.path().join("copy");
    let refused = can_sync.run("rejoin", &[&copy]).await;
    let why = String::from_utf8_lossy(&refused.stderr);
    assert!(why.contains("isn't behind"), "{why}");
    assert!(!copy.exists());
    assert_eq!(can_sync.texts().await, ["not sent", "shared"]);

    let behind = Devices::apart(|graph, page| {
        graph.create_block(Some(page), None, "theirs").unwrap();
    })
    .await;
    let copy = behind.tmp.path().join("copy");
    fs::create_dir(&copy).unwrap();
    fs::write(copy.join("mine"), "").unwrap();
    let refused = behind.run("rejoin", &[&copy]).await;
    let why = String::from_utf8_lossy(&refused.stderr);
    assert!(why.contains("is not empty"), "{why}");
    assert_eq!(behind.texts().await, ["not sent", "shared"]);
}
