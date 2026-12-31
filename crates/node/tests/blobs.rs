//! Blobs travelling between peers over real iroh connections on localhost.
#![expect(clippy::unwrap_used, reason = "a test failing to set up should panic")]

use std::collections::HashSet;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::time::Duration;

use iroh::endpoint::{ConnectionError, presets};
use iroh::{Endpoint, EndpointAddr, RelayMode, SecretKey};
use quiddity_core::{Asset, AvailabilityTier, Content, Graph};
use quiddity_node::blobs::{self, Blobs, Hash};
use quiddity_node::{Allowed, ChangeReport, CommitChangesError, Peer, Server};

const LOCAL: Option<SocketAddr> = Some(SocketAddr::new(
    std::net::IpAddr::V4(Ipv4Addr::LOCALHOST),
    0,
));

/// A peer on the network that keeps its blobs in `dir`, listing only the
/// devices the graph lists.
async fn device(graph: Graph, dir: &Path) -> (Peer, Server, Blobs) {
    let key = SecretKey::generate();
    let peer = Peer::new(
        graph,
        Allowed::Only(HashSet::new()),
        key.public().to_string(),
    );
    let blobs = Blobs::open(dir).unwrap();
    peer.set_blobs(blobs.clone());
    let server = quiddity_node::serve(&peer, key, LOCAL).await.unwrap();
    (peer, server, blobs)
}

fn address(server: &Server) -> EndpointAddr {
    EndpointAddr::new(server.endpoint().id()).with_ip_addr(server.endpoint().bound_sockets()[0])
}

/// Adds an entity to the graph that says it is a file with these bytes.
fn describe(peer: &Peer, name: &str, bytes: &[u8]) -> Hash {
    let hash = Hash::new(bytes);
    let asset = Asset {
        hash: hash.to_string(),
        mime: "application/octet-stream".into(),
        size: bytes.len() as u64,
        name: Some(name.into()),
    };
    let entity = peer.graph().create_block(None, None, name).unwrap();
    peer.graph()
        .create_block(Some(entity), None, &asset.line())
        .unwrap();
    peer.graph().commit();
    peer.changed();
    hash
}

async fn has_eventually(blobs: &Blobs, hash: Hash) -> bool {
    let wait = async {
        while !blobs.has(hash).await.unwrap() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .is_ok()
}

fn join(guest: &Peer, guest_server: &Server, home: &Peer, home_server: &Server) {
    // Each device has to add the other, as when pairing.
    home.allow(&guest_server.endpoint().id().to_string())
        .unwrap();
    guest
        .admit(&home_server.endpoint().id().to_string())
        .unwrap();
    let idle = Some(Duration::from_secs(2));
    let (guest, endpoint, to) = (
        guest.clone(),
        guest_server.endpoint().clone(),
        address(home_server),
    );
    tokio::spawn(async move { guest.connect(&endpoint, to, idle).await });
}

/// A device that is told of a file by the graph gets its bytes from the
/// device it is connected to, byte for byte.
#[tokio::test]
async fn a_blob_follows_the_graph_that_names_it() {
    let (home_dir, guest_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (home, home_server, home_blobs) = device(Graph::new(), home_dir.path()).await;
    let bytes: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    let stored = home_blobs.put(bytes.clone()).await.unwrap();
    assert_eq!(describe(&home, "data.bin", &bytes), stored);

    let (guest, guest_server, guest_blobs) = device(Graph::blank(), guest_dir.path()).await;
    assert!(!guest_blobs.has(stored).await.unwrap());
    join(&guest, &guest_server, &home, &home_server);

    assert!(
        has_eventually(&guest_blobs, stored).await,
        "the blob arrives"
    );
    assert_eq!(guest_blobs.get(stored).await.unwrap().to_vec(), bytes);
    assert!(guest.missing_blobs(&guest_blobs).await.is_empty());

    guest_server.shutdown().await.unwrap();
    home_server.shutdown().await.unwrap();
}

/// The blob a device is told of after it has connected comes too, and the
/// device that has the bytes may be the one that dialled.
#[tokio::test]
async fn a_blob_named_later_comes_from_whichever_device_has_it() {
    let (home_dir, guest_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (home, home_server, home_blobs) = device(Graph::new(), home_dir.path()).await;
    describe(&home, "first", b"first");
    home_blobs.put(&b"first"[..]).await.unwrap();
    let (guest, guest_server, guest_blobs) = device(Graph::blank(), guest_dir.path()).await;
    join(&guest, &guest_server, &home, &home_server);
    assert!(has_eventually(&guest_blobs, Hash::new(b"first")).await);

    // The guest dialled; now it is the guest that has the bytes.
    guest_blobs.put(&b"second"[..]).await.unwrap();
    let second = describe(&guest, "second", b"second");
    assert!(
        has_eventually(&home_blobs, second).await,
        "the dialler's blob"
    );

    guest_server.shutdown().await.unwrap();
    home_server.shutdown().await.unwrap();
}

/// Only the devices the graph lists may fetch: a stranger who knows the
/// hash and the address is refused.
#[tokio::test]
async fn a_device_the_graph_does_not_list_cannot_fetch() {
    let (home_dir, stranger_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (_home, home_server, home_blobs) = device(Graph::new(), home_dir.path()).await;
    let hash = home_blobs.put(&b"private"[..]).await.unwrap();

    let endpoint = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .unwrap()
        .bind()
        .await
        .unwrap();
    let stranger = Blobs::open(stranger_dir.path()).unwrap();
    let connection = endpoint
        .connect(address(&home_server), blobs::ALPN)
        .await
        .unwrap();
    let refused = stranger.fetch(connection, hash).await;
    assert!(refused.is_err(), "refused: {refused:?}");
    assert!(!stranger.has(hash).await.unwrap());

    home_server.shutdown().await.unwrap();
}

/// Removing a device ends the connection it fetches files on, which is asked
/// about only when it is made.
#[tokio::test]
async fn a_removed_device_loses_the_connection_it_fetches_on() {
    let dir = tempfile::tempdir().unwrap();
    let (home, home_server, home_blobs) = device(Graph::new(), dir.path()).await;
    let first = home_blobs.put(&b"first"[..]).await.unwrap();
    let key = SecretKey::generate();
    let id = key.public().to_string();
    home.allow(&id).unwrap();
    let endpoint = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .secret_key(key)
        .bind()
        .await
        .unwrap();
    let connection = endpoint
        .connect(address(&home_server), blobs::ALPN)
        .await
        .unwrap();
    let guest_dir = tempfile::tempdir().unwrap();
    let guest_blobs = Blobs::open(guest_dir.path()).unwrap();
    // Other changes leave it be.
    describe(&home, "first.bin", b"first");
    guest_blobs.fetch(connection.clone(), first).await.unwrap();

    assert!(home.graph().remove_device(&id).unwrap());
    home.changed();
    let closed = tokio::time::timeout(Duration::from_secs(10), connection.closed()).await;
    assert!(
        matches!(&closed, Ok(ConnectionError::ApplicationClosed(why)) if &why.reason[..] == b"removed from the graph"),
        "{closed:?}"
    );

    // Stopping the server still stops the store.
    home_server.shutdown().await.unwrap();
    assert!(home_blobs.has(first).await.is_err());
}

/// Only what the graph names and the store lacks is looked for.
#[tokio::test]
async fn only_missing_blobs_are_wanted() {
    let dir = tempfile::tempdir().unwrap();
    let (peer, server, blobs) = device(Graph::new(), dir.path()).await;
    assert!(peer.missing_blobs(&blobs).await.is_empty(), "no assets");
    let held = describe(&peer, "held", b"held");
    let lacking = describe(&peer, "lacking", b"lacking");
    describe(&peer, "lacking again", b"lacking");
    blobs.put(&b"held"[..]).await.unwrap();

    assert_eq!(peer.missing_blobs(&blobs).await, [lacking]);
    assert_ne!(held, lacking);
    server.shutdown().await.unwrap();
}

/// Makes a page, then a second, each a commit, and writes the contents of both.
/// Returns the hashes of the first content's manifest and only chunk.
async fn make_history(peer: &Peer) -> [Hash; 2] {
    let hash = |digest: quiddity_core::Digest| Hash::from_bytes(*digest.as_bytes());
    let mut first = None;
    for name in ["one", "two"] {
        peer.graph().create_block(None, None, name).unwrap();
        peer.record_history(Vec::new()).await.unwrap();
        first.get_or_insert_with(|| Content::of(peer.graph()).unwrap());
    }
    peer.write_contents(&peer.graph().commits()).await.unwrap();
    let first = first.unwrap();
    [hash(first.hash()), hash(first.chunks()[0].hash())]
}

/// Every device but a phone, or an MCP server that goes when its session does,
/// fetches history's contents without being asked; those still fetch files.
#[tokio::test]
async fn only_a_phone_or_an_mcp_server_leaves_history_until_it_is_opened() {
    use AvailabilityTier::{Always, Battery, Mains, McpServer, Phone};
    let dir = tempfile::tempdir().unwrap();
    let home = Peer::new(Graph::new(), Allowed::Any, "home");
    home.set_blobs(Blobs::open(dir.path()).unwrap());
    let [manifest, _] = make_history(&home).await;
    let file = describe(&home, "file", b"file");
    let snapshot = home.graph().snapshot().unwrap();

    for (tier, fetched) in [
        (None, true),
        (Some(Always), true),
        (Some(Mains), true),
        (Some(Battery), true),
        (Some(McpServer), false),
        (Some(Phone), false),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let blobs = Blobs::open(dir.path()).unwrap();
        let graph = Graph::from_snapshot(&snapshot).unwrap();
        let peer = Peer::new(graph, Allowed::Any, "me");
        if let Some(tier) = tier {
            peer.set_tier(tier);
        }
        let missing = peer.missing_blobs(&blobs).await;
        assert!(missing.contains(&file), "{tier:?}");
        assert_eq!(missing.contains(&manifest), fetched, "{tier:?}");
    }
}

/// A desktop that joins a graph whose old history has been compacted away says
/// that it holds that history once it has fetched it, and not before; an MCP
/// server that fetches none never says so.
#[tokio::test]
async fn a_new_desktop_says_it_holds_history_once_it_has_fetched_it() {
    let (home_dir, guest_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (home, home_server, _) = device(Graph::new(), home_dir.path()).await;
    let [manifest, _] = make_history(&home).await;
    let version = home.graph().version();
    let compacted =
        || Graph::from_snapshot(&home.graph().shallow_snapshot(&version).unwrap()).unwrap();
    let held = |peer: &Peer| {
        let mut devices = peer.graph().devices().into_iter();
        devices.find(|d| d.id == peer.device()).unwrap().held
    };
    let listed = |peer: &Peer| {
        let (version, now) = (peer.graph().version(), jiff::Timestamp::now());
        peer.graph()
            .record_stored_at(peer.device(), &version, now)
            .unwrap();
    };

    let (guest, guest_server, guest_blobs) = device(compacted(), guest_dir.path()).await;
    listed(&guest);
    guest.set_tier(AvailabilityTier::Mains);
    let server_dir = tempfile::tempdir().unwrap();
    let (server, server_server, _) = device(compacted(), server_dir.path()).await;
    listed(&server);
    server.set_tier(AvailabilityTier::McpServer);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(held(&guest), None, "nobody to fetch it from yet");

    join(&server, &server_server, &home, &home_server);
    join(&guest, &guest_server, &home, &home_server);
    let said = async {
        while held(&guest).is_none() {
            // Any change has it look again, rather than wait to retry.
            guest.changed();
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), said)
        .await
        .expect("it never said it held history");
    assert!(guest_blobs.has(manifest).await.unwrap());
    for commit in guest.graph().commits() {
        assert!(held(&guest).unwrap().includes(&commit.version));
    }
    assert_eq!(held(&server), None);

    for server in [server_server, guest_server, home_server] {
        server.shutdown().await.unwrap();
    }
}

/// A phone gets a commit's content when somebody opens it, and only what it
/// takes to say what changed; with nobody to ask, it says so.
#[tokio::test]
async fn a_phone_fetches_a_commit_when_it_is_opened() {
    let (home_dir, phone_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (home, home_server, home_blobs) = device(Graph::new(), home_dir.path()).await;
    let [manifest, unchanged] = make_history(&home).await;
    home_blobs.put(&b"file"[..]).await.unwrap();
    let file = describe(&home, "file", b"file");
    let last = home.graph().commits().last().unwrap().key.to_string();

    let (phone, phone_server, phone_blobs) = device(Graph::blank(), phone_dir.path()).await;
    phone.set_tier(AvailabilityTier::Phone);
    join(&phone, &phone_server, &home, &home_server);
    assert!(has_eventually(&phone_blobs, file).await, "files still come");
    assert!(!phone_blobs.has(manifest).await.unwrap());

    let read = phone.commit_changes(&last).await.unwrap();
    assert!(
        matches!(&read.changes[..], [ChangeReport::Added { text, .. }] if text == "two"),
        "{read:?}"
    );
    assert!(phone_blobs.has(manifest).await.unwrap());
    assert!(
        !phone_blobs.has(unchanged).await.unwrap(),
        "what the commit didn't change is left"
    );

    // Read again with nobody there, since it is kept.
    home_server.shutdown().await.unwrap();
    assert_eq!(phone.commit_changes(&last).await.unwrap(), read);
    phone_server.shutdown().await.unwrap();

    let alone_dir = tempfile::tempdir().unwrap();
    let graph = Graph::from_snapshot(&home.graph().snapshot().unwrap()).unwrap();
    let (alone, alone_server, _) = device(graph, alone_dir.path()).await;
    let elsewhere = alone.commit_changes(&last).await;
    assert!(
        matches!(&elsewhere, Err(CommitChangesError::Elsewhere(k)) if k.to_string() == last),
        "{elsewhere:?}"
    );
    alone_server.shutdown().await.unwrap();
}
