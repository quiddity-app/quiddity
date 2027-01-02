//! Peers syncing over real iroh connections on localhost.
#![expect(clippy::unwrap_used, reason = "a test failing to set up should panic")]

use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use iroh::endpoint::{Connection, ConnectionError, RecvStream, SendStream, presets};
use iroh::protocol::Router;
use iroh::protocol::{AcceptError, ProtocolHandler};
use iroh::{Endpoint, EndpointAddr, RelayMode, SecretKey};
use jiff::Timestamp;
use quiddity_core::{AvailabilityTier, BlockId, Graph, Index, Version, ensure_journal};
use quiddity_identity::DeviceId;
use quiddity_node::events::Level;
use quiddity_node::keyring::Keyring;
use quiddity_node::picks::{Choice, Picks};
use quiddity_node::store::Store;
use quiddity_node::{ALPN, Allowed, ConnectedDevice, Peer, SyncState};
use quiddity_sync::{Message, Session, write_frame};
use tokio::sync::mpsc;

/// The key of the test device called `name`.
fn key(name: &str) -> SecretKey {
    let mut seed = [0; 32];
    seed[..name.len()].copy_from_slice(name.as_bytes());
    SecretKey::from_bytes(&seed)
}

/// The ID of the test device called `name`.
fn id(name: &str) -> String {
    key(name).public().to_string()
}

/// The devices that [`listen`] knows the keys of.
const NAMES: [&str; 13] = [
    "a", "b", "device", "device-0", "device-1", "evicted", "laptop", "node", "one", "phone",
    "stranger", "two", "us",
];

/// A peer listening on localhost only: no relays, no address lookup.
async fn listen(peer: &Peer) -> (Router, EndpointAddr) {
    let name = NAMES.iter().find(|name| id(name) == peer.device());
    let (endpoint, addr) = bind(&key(name.expect("a name in NAMES"))).await;
    let router = Router::builder(endpoint).accept(ALPN, peer.clone()).spawn();
    (router, addr)
}

fn layout(graph: &Graph) -> Vec<(BlockId, Option<BlockId>, String)> {
    graph
        .blocks()
        .into_iter()
        .map(|b| (b, graph.parent(b), graph.text(b).unwrap()))
        .collect()
}

/// Waits until all the peers' graphs match.
async fn converged(peers: &[&Peer]) {
    let wait = async {
        loop {
            let first = layout(peers[0].graph());
            if peers.iter().all(|p| layout(p.graph()) == first) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .expect("peers converge");
}

fn edit(peer: &Peer, text: &str) {
    peer.graph().create_block(None, None, text).unwrap();
    peer.graph().commit();
    peer.changed();
}

#[tokio::test]
async fn two_devices_sync_and_stay_in_sync() {
    let laptop = Peer::new(Graph::new(), Allowed::Any, id("laptop"));
    edit(&laptop, "before connecting");
    let phone = Peer::new(Graph::blank(), Allowed::Any, id("phone"));

    let (laptop_router, laptop_addr) = listen(&laptop).await;
    let (phone_router, _) = listen(&phone).await;
    let dialer = phone.clone();
    let endpoint = phone_router.endpoint().clone();
    let connection =
        tokio::spawn(async move { dialer.connect(&endpoint, laptop_addr, None).await });

    converged(&[&laptop, &phone]).await;
    // While connected, edits on either side arrive without reconnecting.
    edit(&phone, "from the phone");
    edit(&laptop, "from the laptop");
    converged(&[&laptop, &phone]).await;
    assert_eq!(laptop.graph().roots().len(), 3);

    connection.abort();
    laptop_router.shutdown().await.unwrap();
    phone_router.shutdown().await.unwrap();
}

#[tokio::test]
async fn devices_that_never_meet_sync_through_a_node() {
    let node = Peer::new(Graph::new(), Allowed::Any, id("node"));
    let phone = Peer::new(Graph::blank(), Allowed::Any, id("phone"));
    let laptop = Peer::new(Graph::blank(), Allowed::Any, id("laptop"));
    let (node_router, node_addr) = listen(&node).await;
    let (phone_router, _) = listen(&phone).await;
    let (laptop_router, _) = listen(&laptop).await;

    let mut tasks = Vec::new();
    for (peer, router) in [(&phone, &phone_router), (&laptop, &laptop_router)] {
        let (peer, endpoint, addr) = (peer.clone(), router.endpoint().clone(), node_addr.clone());
        tasks.push(tokio::spawn(async move {
            peer.connect(&endpoint, addr, None).await
        }));
    }
    converged(&[&node, &phone, &laptop]).await;
    edit(&phone, "written on the phone");
    edit(&laptop, "written on the laptop");
    converged(&[&node, &phone, &laptop]).await;
    assert_eq!(phone.graph().roots().len(), 2);

    tasks.iter().for_each(tokio::task::JoinHandle::abort);
    for router in [node_router, phone_router, laptop_router] {
        router.shutdown().await.unwrap();
    }
}

/// Two devices that each started the day's journal while apart: the node
/// merges them, and the devices (which don't merge for themselves here)
/// get the merge while they stay connected.
#[tokio::test]
async fn merges_reach_connected_devices() {
    let date = "2026-10-26".parse().unwrap();
    let node = Peer::new(Graph::new(), Allowed::Any, id("node"));
    let devices = [
        Peer::new(Graph::blank(), Allowed::Any, id("device-0")),
        Peer::new(Graph::blank(), Allowed::Any, id("device-1")),
    ];
    for (i, device) in devices.iter().enumerate() {
        let graph = device.graph();
        let journal = ensure_journal(graph, &Index::build(graph).unwrap(), date).unwrap();
        graph
            .create_block(Some(journal), None, &format!("from device {i}"))
            .unwrap();
        graph.commit();
    }

    let (node_router, node_addr) = listen(&node).await;
    let mut routers = Vec::new();
    let mut tasks = Vec::new();
    for device in &devices {
        let (router, _) = listen(device).await;
        let (device, endpoint, addr) =
            (device.clone(), router.endpoint().clone(), node_addr.clone());
        tasks.push(tokio::spawn(async move {
            device.connect(&endpoint, addr, None).await
        }));
        routers.push(router);
    }
    let all = [&node, &devices[0], &devices[1]];
    converged(&all).await;
    assert_eq!(Index::build(node.graph()).unwrap().duplicates().count(), 1);

    assert!(node.tidy().await.unwrap(), "the duplicate's entry moves");
    assert!(
        !node.tidy().await.unwrap(),
        "and then there's nothing to do"
    );
    converged(&all).await;
    let graph = devices[0].graph();
    let journal = Index::build(graph).unwrap().journal(date).unwrap();
    let entries = graph.children(journal).len() - 1; // and the properties
    assert_eq!(entries, 2);

    tasks.iter().for_each(tokio::task::JoinHandle::abort);
    node_router.shutdown().await.unwrap();
    for router in routers {
        router.shutdown().await.unwrap();
    }
}

/// Tidying finds what was written under a block that another device deleted,
/// and says that something moved so that it is sent on and saved.
#[tokio::test]
async fn tidying_rescues_what_was_written_under_a_deleted_block() {
    let graph = Graph::new();
    let page = graph.create_block(None, None, "Page").unwrap();
    let block = graph.create_block(Some(page), None, "block").unwrap();
    graph.commit();
    let other = Graph::from_snapshot(&graph.snapshot().unwrap()).unwrap();
    let late = other.create_block(Some(block), None, "late").unwrap();
    other.commit();
    graph.delete_block(block).unwrap();
    graph.commit();
    graph
        .import(&other.updates_since(&graph.version()).unwrap())
        .unwrap();
    let peer = Peer::new(graph, Allowed::Any, id("node"));
    assert!(peer.tidy().await.unwrap());
    assert_eq!(peer.graph().trashed().unwrap()[0].entity, late);
    assert!(
        !peer.tidy().await.unwrap(),
        "and then there's nothing to do"
    );
}

/// A device whose edits rest on history its peer has dropped (one that was
/// evicted) is told so, rather than that the connection went.
#[tokio::test]
async fn a_device_behind_its_peer_is_told_so() {
    let graph = Graph::new();
    let evicted = Graph::from_snapshot(&graph.snapshot().unwrap()).unwrap();
    graph.create_block(None, None, "later").unwrap();
    graph.commit();
    let compacted =
        Graph::from_snapshot(&graph.shallow_snapshot(&graph.version()).unwrap()).unwrap();
    evicted
        .create_block(None, None, "made on dropped history")
        .unwrap();
    evicted.commit();

    let node = Peer::new(compacted, Allowed::Any, id("node"));
    let device = Peer::new(evicted, Allowed::Any, id("evicted"));
    let (node_router, node_addr) = listen(&node).await;
    let (device_router, _) = listen(&device).await;
    let result = device
        .connect(
            device_router.endpoint(),
            node_addr,
            Some(Duration::from_secs(2)),
        )
        .await;
    assert!(
        matches!(result, Err(quiddity_node::Error::Behind)),
        "{result:?}"
    );
    // The person is told why, not left with "offline": the refusal is kept
    // until that device connects.
    let details = device.sync_details();
    assert_eq!(details.state, SyncState::Refused);
    assert_eq!(
        details.refused.iter().map(|r| r.reason).collect::<Vec<_>>(),
        [quiddity_node::Refusal::Behind]
    );

    node_router.shutdown().await.unwrap();
    device_router.shutdown().await.unwrap();
}

/// Two graphs that were never one are not merged, even though each lets the
/// other connect: the hello says they differ, and nothing is exchanged. That
/// would also have merged their device lists, and so made each one's devices
/// trusted by the other.
#[tokio::test]
async fn a_device_holding_another_graph_is_refused() {
    let (one, two) = (Graph::new(), Graph::new());
    let (one_id, two_id) = (one.graph_id(), two.graph_id());
    let one = Peer::new(one, Allowed::Any, id("one"));
    let two = Peer::new(two, Allowed::Any, id("two"));
    edit(&one, "from one");
    edit(&two, "from two");
    let (one_router, one_addr) = listen(&one).await;
    let (two_router, _) = listen(&two).await;

    let result = two
        .connect(
            two_router.endpoint(),
            one_addr,
            Some(Duration::from_secs(2)),
        )
        .await;
    assert!(
        matches!(result, Err(quiddity_node::Error::OtherGraph)),
        "{result:?}"
    );
    // Neither took anything, and neither listed the other's device.
    assert_eq!(
        (one.graph().roots().len(), two.graph().roots().len()),
        (1, 1)
    );
    assert_eq!(one.graph().graph_id(), one_id);
    assert_eq!(two.graph().graph_id(), two_id);
    assert!(one.graph().devices().is_empty() && two.graph().devices().is_empty());

    // Both say why. The side that reads the other's hello first has the two
    // graphs' IDs, which is the one that was dialled; the other is told by the
    // close, and says only that.
    let (one_id, two_id) = (one_id.unwrap().to_string(), two_id.unwrap().to_string());
    eventually("the other graph to be recorded", || {
        one.events().iter().any(|e| {
            e.level == Level::Problem
                && e.device.as_deref() == Some(id("two").as_str())
                && e.message.contains(&one_id)
                && e.message.contains(&two_id)
        })
    })
    .await;
    assert!(
        two.events()
            .iter()
            .any(|e| e.level == Level::Problem && e.message.contains("another graph"))
    );

    one_router.shutdown().await.unwrap();
    two_router.shutdown().await.unwrap();
}

/// A device that says each of these, in order, and then nothing more.
#[derive(Debug, Clone)]
struct Says(Vec<Message>);

impl ProtocolHandler for Says {
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        let (mut send, _recv) = connection.accept_bi().await?;
        for message in &self.0 {
            let mut framed = Vec::new();
            write_frame(&mut framed, &message.encode()).unwrap();
            send.write_all(&framed).await.unwrap();
        }
        connection.closed().await;
        Ok(())
    }
}

/// A device that takes its time over every connection.
#[derive(Debug, Clone)]
struct Slow(Peer);

impl ProtocolHandler for Slow {
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        tokio::time::sleep(Duration::from_millis(500)).await;
        self.0.accept(connection).await
    }
}

/// How a one-off sync with the device `name`, which answers as `handler`
/// does, ends for `peer`, which counts a moment's quiet as the end if nothing
/// is owed.
async fn sync_once(
    peer: &Peer,
    name: &str,
    handler: impl ProtocolHandler,
    stalled: Duration,
) -> Result<(), quiddity_node::Error> {
    let ours = NAMES.iter().find(|name| id(name) == peer.device()).unwrap();
    let (ours, _) = bind(&key(ours)).await;
    let (theirs, addr) = bind(&key(name)).await;
    let router = Router::builder(theirs).accept(ALPN, handler).spawn();
    peer.set_stalled_timeout(stalled);
    let result = peer
        .connect(&ours, addr, Some(Duration::from_millis(1)))
        .await;
    router.shutdown().await.unwrap();
    result
}

/// A device that goes quiet while it owes something hasn't synced, and the
/// error says what is missing.
#[tokio::test]
async fn a_quiet_device_is_not_a_synced_one() {
    let theirs = Graph::new();
    theirs.create_block(None, None, "never sent").unwrap();
    theirs.commit();
    let hello = |graph: &Graph| Session::new(id("them")).hello(graph);
    let stalled = Duration::from_millis(300);
    let device = || Peer::new(Graph::blank(), Allowed::Any, id("us"));

    let nothing = sync_once(&device(), "them", Says(Vec::new()), stalled).await;
    assert!(
        matches!(nothing, Err(quiddity_node::Error::Silent)),
        "{nothing:?}"
    );
    let promised = sync_once(&device(), "them", Says(vec![hello(&theirs)]), stalled).await;
    assert!(
        matches!(promised, Err(quiddity_node::Error::Unfinished)),
        "{promised:?}"
    );
    // It has nothing we lack, but never says that it has read what it was sent.
    let unread = sync_once(
        &device(),
        "them",
        Says(vec![hello(&Graph::blank())]),
        stalled,
    )
    .await;
    assert!(
        matches!(unread, Err(quiddity_node::Error::Unconfirmed)),
        "{unread:?}"
    );
}

/// A device is who its connection proves it is. One whose hello says it is
/// another is refused by whichever side it says it to, and nothing it claims
/// is recorded.
#[tokio::test]
async fn a_device_that_says_it_is_another_is_refused() {
    let home = Peer::new(Graph::new(), Allowed::Any, id("node"));
    let before = home.graph().version();
    // It holds the key of "phone" and says it is "laptop".
    let impostor = Peer::new(Graph::blank(), Allowed::Any, id("laptop"));
    let (home_router, home_addr) = listen(&home).await;
    let (endpoint, addr) = bind(&key("phone")).await;
    let router = Router::builder(endpoint)
        .accept(ALPN, impostor.clone())
        .spawn();
    let idle = Some(Duration::from_secs(2));

    let dialled = home.connect(home_router.endpoint(), addr, idle).await;
    assert!(
        matches!(&dialled, Err(quiddity_node::Error::OtherDevice(claimed)) if *claimed == id("laptop")),
        "{dialled:?}"
    );
    let dialling = impostor.connect(router.endpoint(), home_addr, idle).await;
    assert!(dialling.is_err());
    eventually("both refusals to be recorded", || {
        let refused = |e: &quiddity_node::events::Event| {
            e.device == Some(id("phone")) && e.message.contains(&DeviceId::written(&id("laptop")))
        };
        home.events().iter().filter(|e| refused(e)).count() == 2
    })
    .await;
    assert!(impostor.graph().roots().is_empty(), "it was given nothing");
    assert_eq!(home.graph().version(), before, "and nobody was listed");

    home_router.shutdown().await.unwrap();
    router.shutdown().await.unwrap();
}

/// Two copies of one replica that have both been edited can't sync, and both
/// say why, whichever notices. A device that has refused, or been refused, is
/// not dialled again until the longest wait is up.
#[tokio::test]
async fn copies_that_were_both_edited_refuse_each_other_and_are_left_alone() {
    let original = Graph::new();
    original.create_entity("Shared", &[]).unwrap();
    let node = original.node_id();
    let copy = Graph::from_snapshot(&original.snapshot().unwrap()).unwrap();
    copy.set_node_id(node).unwrap();
    let (one, one_router, _) = member(original).await;
    let (two, two_router, two_addr) = member(copy).await;
    edit(&one, "from the original");
    edit(&two, "from the copy, which goes on for longer");
    let (one_id, two_id) = (one_router.endpoint().id(), two_router.endpoint().id());
    one.allow(&two_id.to_string()).unwrap();
    two.trust(one_id);

    one.set_redial(Duration::from_millis(20), Duration::from_hours(1));
    let dialler = dialler(&one, &one_router, Arc::new(Mutex::new(vec![two_addr])));
    for (peer, other) in [(&one, two_id), (&two, one_id)] {
        eventually("both to know", || {
            let refused = peer.sync_details().refused;
            refused
                .iter()
                .any(|r| r.device == other.to_string() && r.reason == quiddity_node::Refusal::Twin)
        })
        .await;
    }
    let dials = || {
        let events = one.events();
        events.iter().filter(|e| e.message == "dialling").count()
    };
    // One dial may have been under way when the first ended.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let before = dials();
    assert!(before <= 2, "{before} dials");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(dials(), before);

    dialler.abort();
    one_router.shutdown().await.unwrap();
    two_router.shutdown().await.unwrap();
}

/// A device that is slower than the quiet that ends a sync is waited for,
/// and what each side had has arrived by the time the sync is over.
#[tokio::test]
async fn a_slow_device_is_waited_for() {
    let node = Peer::new(Graph::new(), Allowed::Any, id("node"));
    edit(&node, "from the node");
    let device = Peer::new(
        Graph::from_snapshot(&node.graph().snapshot().unwrap()).unwrap(),
        Allowed::Any,
        id("device"),
    );
    edit(&node, "the node's news");
    edit(&device, &"a long page from the device ".repeat(20_000));

    sync_once(&device, "node", Slow(node.clone()), Duration::from_secs(20))
        .await
        .unwrap();
    assert_eq!(layout(device.graph()).len(), 3);
    assert_eq!(layout(device.graph()), layout(node.graph()));
}

#[tokio::test]
async fn unlisted_devices_are_refused() {
    let node = Peer::new(Graph::new(), Allowed::Only(HashSet::new()), id("node"));
    edit(&node, "private");
    let (node_router, node_addr) = listen(&node).await;
    let stranger = Peer::new(Graph::blank(), Allowed::Any, id("stranger"));
    let (stranger_router, _) = listen(&stranger).await;

    let result = stranger
        .connect(
            stranger_router.endpoint(),
            node_addr,
            Some(Duration::from_secs(2)),
        )
        .await;
    assert!(result.is_err(), "the connection is closed on them");
    assert!(
        !matches!(result, Err(quiddity_node::Error::Behind)),
        "and not told it's behind"
    );
    assert!(stranger.graph().roots().is_empty());

    // The node says who it turned away, and the stranger that it couldn't
    // connect or was cut off.
    let stranger_id = stranger_router.endpoint().id().to_string();
    eventually("the refusal to be recorded", || {
        node.events().iter().any(|e| {
            e.level == Level::Problem
                && e.device.as_deref() == Some(stranger_id.as_str())
                // With where they called from, the only other clue to who.
                && e.message.starts_with("refused a connection from 127.0.0.1:")
        })
    })
    .await;
    assert!(stranger.events().iter().any(|e| e.level == Level::Problem));

    node_router.shutdown().await.unwrap();
    stranger_router.shutdown().await.unwrap();
}

/// Waits until `condition` holds.
async fn eventually(what: &str, condition: impl Fn() -> bool) {
    let wait = async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), wait)
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

/// Devices that only meet through a node still see each other's blocks, and
/// stop seeing them when the device goes, though it never says so.
#[tokio::test]
async fn presence_reaches_devices_through_a_node_and_goes_with_them() {
    let node = Peer::new(Graph::new(), Allowed::Any, id("node"));
    let phone = Peer::new(Graph::blank(), Allowed::Any, id("phone"));
    let laptop = Peer::new(Graph::blank(), Allowed::Any, id("laptop"));
    let (node_router, node_addr) = listen(&node).await;
    let (phone_router, _) = listen(&phone).await;
    let (laptop_router, _) = listen(&laptop).await;

    let mut tasks = Vec::new();
    for (peer, router) in [(&phone, &phone_router), (&laptop, &laptop_router)] {
        let (peer, endpoint, addr) = (peer.clone(), router.endpoint().clone(), node_addr.clone());
        tasks.push(tokio::spawn(async move {
            peer.connect(&endpoint, addr, None).await
        }));
    }

    phone.set_focus(["block-1"]);
    eventually("the node to see the phone's block", || {
        node.watched("block-1")
    })
    .await;
    eventually("the laptop to see it too", || laptop.watched("block-1")).await;
    assert!(!phone.watched("block-1"), "nobody else has it open");
    assert_eq!(laptop.present().len(), 2, "the node and the phone");

    phone.set_focus(["block-2"]);
    eventually("the move to arrive", || {
        laptop.watched("block-2") && !laptop.watched("block-1")
    })
    .await;

    // The phone vanishes; only the node notices.
    tasks[0].abort();
    phone_router.shutdown().await.unwrap();
    eventually("the laptop to forget the phone", || {
        !laptop.watched("block-2") && laptop.present().len() == 1
    })
    .await;

    tasks[1].abort();
    node_router.shutdown().await.unwrap();
    laptop_router.shutdown().await.unwrap();
}

/// Picks for the device `name`, kept in `dir`, that `peer` shares.
fn picks_of(peer: &Peer, dir: &Path) -> Arc<Picks> {
    let store = Store::new(dir, Keyring::new(dir.join("keys")));
    let picks = Arc::new(Picks::open(&store, peer.device()));
    peer.set_picks(Arc::clone(&picks));
    picks
}

/// What is picked on one device counts on another that is never on at the same
/// time, through a node that is, and at once when both are connected.
#[tokio::test]
async fn picks_reach_devices_through_a_node() {
    let dirs = [(); 3].map(|()| tempfile::tempdir().unwrap());
    let node = Peer::new(Graph::new(), Allowed::Any, id("node"));
    let phone = Peer::new(Graph::blank(), Allowed::Any, id("phone"));
    let laptop = Peer::new(Graph::blank(), Allowed::Any, id("laptop"));
    let held = picks_of(&node, dirs[0].path());
    let on_phone = picks_of(&phone, dirs[1].path());
    let on_laptop = picks_of(&laptop, dirs[2].path());
    let (node_router, node_addr) = listen(&node).await;
    let (phone_router, _) = listen(&phone).await;
    let (laptop_router, _) = listen(&laptop).await;
    let class = Choice::qualifier("class");
    let count = |picks: &Picks| {
        let totals = picks.totals(Timestamp::now());
        totals.get(&class).copied().unwrap_or(0.0)
    };

    on_phone.pick([class.clone()], Timestamp::now());
    let idle = Some(Duration::from_millis(500));
    let once = phone.connect(phone_router.endpoint(), node_addr.clone(), idle);
    once.await.unwrap();
    assert!(count(&held) > 0.9);
    let once = laptop.connect(laptop_router.endpoint(), node_addr.clone(), idle);
    once.await.unwrap();
    assert!(count(&on_laptop) > 0.9);

    let mut tasks = Vec::new();
    for (peer, router) in [(&phone, &phone_router), (&laptop, &laptop_router)] {
        let (peer, endpoint, addr) = (peer.clone(), router.endpoint().clone(), node_addr.clone());
        tasks.push(tokio::spawn(async move {
            peer.connect(&endpoint, addr, None).await
        }));
    }
    eventually("both to connect", || node.connected_devices().len() == 2).await;
    on_laptop.pick([class.clone()], Timestamp::now());
    eventually("the phone to hear of it", || count(&on_phone) > 1.9).await;

    for task in tasks {
        task.abort();
    }
    for router in [node_router, phone_router, laptop_router] {
        router.shutdown().await.unwrap();
    }
}

/// Devices that dial each other at once have two connections. Presence
/// survives the loss of one.
#[tokio::test]
async fn presence_survives_one_of_two_connections_closing() {
    let a = Peer::new(Graph::new(), Allowed::Any, id("a"));
    let b = Peer::new(Graph::blank(), Allowed::Any, id("b"));
    let (a_router, a_addr) = listen(&a).await;
    let (b_router, b_addr) = listen(&b).await;

    let dial = |from: &Peer, router: &Router, to: EndpointAddr| {
        let (peer, endpoint) = (from.clone(), router.endpoint().clone());
        tokio::spawn(async move { peer.connect(&endpoint, to, None).await })
    };
    let first = dial(&b, &b_router, a_addr);
    let second = dial(&a, &a_router, b_addr);

    a.set_focus(["x"]);
    eventually("b to see a's block", || b.watched("x")).await;

    first.abort();
    // The first connection's end is noticed, and the second carries on:
    // a change made afterwards still arrives.
    a.set_focus(["y"]);
    eventually("the change to arrive", || b.watched("y") && !b.watched("x")).await;

    second.abort();
    a_router.shutdown().await.unwrap();
    b_router.shutdown().await.unwrap();
}

/// Two connected devices that have converged, with the phone's edits held
/// for `idle` unless something sooner sends them.
async fn connected_pair(idle: Duration) -> (Peer, Peer, Vec<Router>, tokio::task::JoinHandle<()>) {
    let laptop = Peer::new(Graph::new(), Allowed::Any, id("laptop"));
    let phone = Peer::new(Graph::blank(), Allowed::Any, id("phone"));
    phone.set_edit_idle(idle);
    let (laptop_router, laptop_addr) = listen(&laptop).await;
    let (phone_router, _) = listen(&phone).await;
    let (dialer, endpoint) = (phone.clone(), phone_router.endpoint().clone());
    let task = tokio::spawn(async move {
        drop(dialer.connect(&endpoint, laptop_addr, None).await);
    });
    converged(&[&laptop, &phone]).await;
    eventually("the devices to see each other", || {
        phone.present().len() == 1 && laptop.present().len() == 1
    })
    .await;
    (laptop, phone, vec![laptop_router, phone_router], task)
}

/// Types into the phone, as the view will: committed, saved, and announced
/// as an edit.
fn type_into(phone: &Peer, block: &str, text: &str) {
    phone.graph().create_block(None, None, text).unwrap();
    phone.graph().commit();
    phone.edited(block);
}

async fn shut_down(routers: Vec<Router>, task: tokio::task::JoinHandle<()>) {
    task.abort();
    for router in routers {
        router.shutdown().await.unwrap();
    }
}

/// How long to give a held edit to (wrongly) turn up.
const SETTLE: Duration = Duration::from_millis(500);

#[tokio::test]
async fn edits_nobody_is_watching_wait_until_the_edit_is_over() {
    let (laptop, phone, routers, task) = connected_pair(Duration::from_millis(1500)).await;
    let saved = phone.subscribe();

    type_into(&phone, "blk", "typed");
    assert!(saved.has_changed().unwrap(), "saving isn't held back");
    tokio::time::sleep(SETTLE).await;
    assert!(laptop.graph().roots().is_empty(), "held back while typing");

    // More typing moves the deadline, which is the idle time since the
    // last: the first deadline (1.5 s) passes with the edit still held.
    tokio::time::sleep(Duration::from_millis(500)).await;
    type_into(&phone, "blk", "more");
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(
        laptop.graph().roots().is_empty(),
        "1 s since the latest typing, and 1.5 s to wait"
    );

    converged(&[&laptop, &phone]).await;
    assert_eq!(laptop.graph().roots().len(), 2, "sent once typing stopped");
    shut_down(routers, task).await;
}

#[tokio::test]
async fn edits_in_a_block_someone_has_open_are_sent_at_once() {
    let (laptop, phone, routers, task) = connected_pair(Duration::from_mins(1)).await;
    laptop.set_focus(["blk"]);
    eventually("the phone to see it", || phone.watched("blk")).await;

    type_into(&phone, "blk", "typed");
    converged(&[&laptop, &phone]).await;
    assert_eq!(laptop.graph().roots().len(), 1);

    // A block nobody has open is still held.
    type_into(&phone, "elsewhere", "private");
    tokio::time::sleep(SETTLE).await;
    assert_eq!(laptop.graph().roots().len(), 1);
    shut_down(routers, task).await;
}

#[tokio::test]
async fn held_edits_are_sent_when_someone_opens_the_block() {
    let (laptop, phone, routers, task) = connected_pair(Duration::from_mins(1)).await;
    type_into(&phone, "blk", "typed");
    tokio::time::sleep(SETTLE).await;
    assert!(laptop.graph().roots().is_empty());

    laptop.set_focus(["blk"]);
    converged(&[&laptop, &phone]).await;
    assert_eq!(laptop.graph().roots().len(), 1);
    shut_down(routers, task).await;
}

#[tokio::test]
async fn moving_to_another_block_ends_the_edit() {
    let (laptop, phone, routers, task) = connected_pair(Duration::from_mins(1)).await;
    phone.set_focus(["blk"]);
    type_into(&phone, "blk", "typed");
    phone.set_focus(["blk", "other"]);
    tokio::time::sleep(SETTLE).await;
    assert!(laptop.graph().roots().is_empty(), "still in the block");

    phone.set_focus(["other"]);
    converged(&[&laptop, &phone]).await;
    assert_eq!(laptop.graph().roots().len(), 1);
    shut_down(routers, task).await;
}

#[tokio::test]
async fn other_changes_and_ending_the_edit_send_what_is_held() {
    let (laptop, phone, routers, task) = connected_pair(Duration::from_mins(1)).await;
    type_into(&phone, "blk", "typed");
    phone.end_edit();
    converged(&[&laptop, &phone]).await;

    // Anything else that calls `changed` sends the lot, and the edit is over.
    type_into(&phone, "blk", "typed again");
    phone
        .graph()
        .create_block(None, None, "structural")
        .unwrap();
    phone.graph().commit();
    phone.changed();
    converged(&[&laptop, &phone]).await;
    assert_eq!(laptop.graph().roots().len(), 3);

    // Nothing is left pending: ending the edit again changes nothing, and
    // the next typing is held afresh.
    type_into(&phone, "blk", "and again");
    tokio::time::sleep(SETTLE).await;
    assert_eq!(laptop.graph().roots().len(), 3);
    shut_down(routers, task).await;
}

#[tokio::test]
async fn the_idle_time_is_the_one_set() {
    // Well under the default of two seconds.
    let (laptop, phone, routers, task) = connected_pair(Duration::from_millis(100)).await;
    type_into(&phone, "blk", "typed");
    let both = [&laptop, &phone];
    let arrived = tokio::time::timeout(Duration::from_secs(1), converged(&both)).await;
    assert!(arrived.is_ok(), "sent after 100 ms, not the default");
    shut_down(routers, task).await;
}

/// A peer whose device ID is its endpoint ID, as a real device's is, so
/// that the graph's device list can name it.
async fn member(graph: Graph) -> (Peer, Router, EndpointAddr) {
    let endpoint = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .unwrap()
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let addr = EndpointAddr::new(endpoint.id()).with_ip_addr(endpoint.bound_sockets()[0]);
    let peer = Peer::new(
        graph,
        Allowed::Only(HashSet::new()),
        endpoint.id().to_string(),
    );
    let router = Router::builder(endpoint).accept(ALPN, peer.clone()).spawn();
    (peer, router, addr)
}

async fn dial(peer: &Peer, router: &Router, to: &EndpointAddr) -> Result<(), quiddity_node::Error> {
    let idle = Some(Duration::from_secs(2));
    peer.connect(router.endpoint(), to.clone(), idle).await
}

/// Being in the graph's device list is what lets a device connect.
#[tokio::test]
async fn listed_devices_may_connect_and_others_may_not() {
    let (home, home_router, home_addr) = member(Graph::new()).await;
    edit(&home, "private");
    let (guest, guest_router, _) = member(Graph::blank()).await;

    let refused = dial(&guest, &guest_router, &home_addr).await;
    assert!(
        matches!(refused, Err(quiddity_node::Error::NotListed)),
        "nobody has listed the guest: {refused:?}"
    );
    let details = guest.sync_details();
    assert_eq!(details.state, SyncState::Refused);
    assert_eq!(details.refused[0].reason.as_str(), "not-listed");
    assert!(guest.graph().roots().is_empty());

    home.allow(&guest_router.endpoint().id().to_string())
        .unwrap();
    dial(&guest, &guest_router, &home_addr).await.unwrap();
    assert_eq!(guest.graph().roots().len(), 1);

    home_router.shutdown().await.unwrap();
    guest_router.shutdown().await.unwrap();
}

/// A device listed by one device may connect to all of them, including ones
/// it has never met, once they have the list.
#[tokio::test]
async fn being_listed_spreads_through_the_graph() {
    let (a, a_router, a_addr) = member(Graph::new()).await;
    edit(&a, "shared");
    let (b, b_router, b_addr) = member(Graph::blank()).await;
    let (c, c_router, _) = member(Graph::blank()).await;

    a.allow(&b_router.endpoint().id().to_string()).unwrap();
    dial(&b, &b_router, &a_addr).await.unwrap();
    assert_eq!(b.graph().roots().len(), 1);

    // Only a knows about c, until b hears.
    a.allow(&c_router.endpoint().id().to_string()).unwrap();
    dial(&b, &b_router, &a_addr).await.unwrap();
    let c_id = c_router.endpoint().id().to_string();
    assert!(b.graph().devices().iter().any(|d| d.id == c_id));

    dial(&c, &c_router, &b_addr).await.unwrap();
    assert_eq!(c.graph().roots().len(), 1, "c syncs with b, not a");

    for router in [a_router, b_router, c_router] {
        router.shutdown().await.unwrap();
    }
}

/// Removing a device ends the connection it has, and it isn't let in again by
/// having the graph or by what the peer was started with, only by somebody
/// allowing it. Each time, it is told why.
#[tokio::test]
async fn a_removed_device_is_kept_out_until_it_is_allowed_again() {
    let home_key = SecretKey::generate();
    let (home_endpoint, home_addr) = bind(&home_key).await;
    let home = Peer::new(Graph::new(), Allowed::Any, home_key.public().to_string());
    let home_router = Router::builder(home_endpoint)
        .accept(ALPN, home.clone())
        .spawn();
    edit(&home, "shared");
    let (guest, guest_router, guest_addr) = member(Graph::blank()).await;
    let id = guest_router.endpoint().id().to_string();
    let (peer, endpoint, addr) = (
        guest.clone(),
        guest_router.endpoint().clone(),
        home_addr.clone(),
    );
    let connected = tokio::spawn(async move { peer.connect(&endpoint, addr, None).await });
    converged(&[&home, &guest]).await;
    eventually("the guest to be listed", || {
        home.graph().devices().iter().any(|d| d.id == id)
    })
    .await;

    assert!(home.graph().remove_device(&id).unwrap());
    home.changed();
    let ended = tokio::time::timeout(Duration::from_secs(10), connected).await;
    assert!(
        matches!(ended, Ok(Ok(Err(quiddity_node::Error::Removed)))),
        "{ended:?}"
    );

    // It is still running, and goes on saying that it has the graph.
    guest.graph().record_stored(&id, Timestamp::now()).unwrap();
    edit(&guest, "after being removed");
    for _ in 0..2 {
        let refused = dial(&guest, &guest_router, &home_addr).await;
        assert!(
            matches!(refused, Err(quiddity_node::Error::Removed)),
            "{refused:?}"
        );
    }
    let details = guest.sync_details();
    assert_eq!(details.refused[0].reason.as_str(), "removed");
    // Nor does the other device go to it.
    let dialled = dial(&home, &home_router, &guest_addr).await;
    assert!(matches!(dialled, Err(quiddity_node::Error::PeerRemoved)));
    assert_eq!(home.graph().roots().len(), 1);

    home.allow(&id).unwrap();
    dial(&guest, &guest_router, &home_addr).await.unwrap();
    assert_eq!(home.graph().roots().len(), 2, "with what it did meanwhile");

    home_router.shutdown().await.unwrap();
    guest_router.shutdown().await.unwrap();
}

/// A home and a guest that it lets in, connected and with the same graph, and
/// what the guest's connection ends with.
async fn home_and_guest() -> (
    (Peer, Router),
    (Peer, Router),
    tokio::task::JoinHandle<Result<(), quiddity_node::Error>>,
) {
    let (home, home_router, home_addr) = member(Graph::new()).await;
    edit(&home, "shared");
    let (guest, guest_router, _) = member(Graph::blank()).await;
    home.allow(&guest_router.endpoint().id().to_string())
        .unwrap();
    let (peer, endpoint) = (guest.clone(), guest_router.endpoint().clone());
    let connected = tokio::spawn(async move { peer.connect(&endpoint, home_addr, None).await });
    converged(&[&home, &guest]).await;
    ((home, home_router), (guest, guest_router), connected)
}

/// What a removed device sends on the connection it already has isn't taken,
/// even when that is the first thing to happen since it was removed.
#[tokio::test]
async fn nothing_is_taken_from_a_device_once_it_is_removed() {
    let ((home, _home_router), (guest, guest_router), connected) = home_and_guest().await;
    let id = guest_router.endpoint().id().to_string();

    // Not announced, so it is what the guest sends that wakes the connection.
    assert!(home.graph().remove_device(&id).unwrap());
    edit(&guest, "after being removed");
    let ended = tokio::time::timeout(Duration::from_secs(10), connected).await;
    assert!(
        matches!(ended, Ok(Ok(Err(quiddity_node::Error::Removed)))),
        "{ended:?}"
    );
    assert_eq!(home.graph().roots().len(), 1);
}

/// A device that says hello, reads the start of what it is sent, and stops
/// reading. It passes on the connection when it has stopped.
#[derive(Debug)]
struct StopsReading(String, mpsc::UnboundedSender<Connection>);

impl StopsReading {
    async fn talk(&self, connection: &Connection, mut send: SendStream, mut recv: RecvStream) {
        let hello = Session::new(self.0.clone()).hello(&Graph::blank());
        let mut framed = Vec::new();
        write_frame(&mut framed, &hello.encode()).unwrap();
        send.write_all(&framed).await.unwrap();
        // More than a hello, so the graph is on its way.
        recv.read_exact(&mut vec![0; 64 * 1024]).await.unwrap();
        self.1.send(connection.clone()).unwrap();
        connection.closed().await;
    }
}

impl ProtocolHandler for StopsReading {
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        let (send, recv) = connection.accept_bi().await?;
        self.talk(&connection, send, recv).await;
        Ok(())
    }
}

/// Removing a device ends its connection even while there is something waiting
/// to be sent on it, whichever of the two dialled.
#[tokio::test]
async fn a_device_that_has_stopped_reading_is_cut_off_when_it_is_removed() {
    let (home, home_router, home_addr) = member(Graph::new()).await;
    // More than the network takes in before the other end reads it, and
    // nothing that packs down small.
    let long = (1..400_000_u64)
        .map(|i| format!("{:x}", i.wrapping_mul(0x9e37_79b9_7f4a_7c15)))
        .collect::<Vec<_>>()
        .concat();
    edit(&home, &long);

    for name in ["one", "two"] {
        home.allow(&id(name)).unwrap();
        let (stopped, mut at) = mpsc::unbounded_channel();
        let guest = StopsReading(id(name), stopped);
        let (endpoint, addr) = bind(&key(name)).await;
        let _open = endpoint.clone();
        let _running = if name == "one" {
            let connection = endpoint.connect(home_addr.clone(), ALPN).await.unwrap();
            tokio::spawn(async move {
                let (send, recv) = connection.open_bi().await.unwrap();
                guest.talk(&connection, send, recv).await;
                Ok(())
            })
        } else {
            let router = Router::builder(endpoint).accept(ALPN, guest).spawn();
            let (home, ours) = (home.clone(), home_router.endpoint().clone());
            tokio::spawn(async move {
                let ended = home.connect(&ours, addr, None).await;
                drop(router);
                ended
            })
        };
        let connection = at.recv().await.unwrap();
        assert!(home.graph().remove_device(&id(name)).unwrap());
        home.changed();
        let closed = tokio::time::timeout(Duration::from_secs(10), connection.closed()).await;
        assert!(
            matches!(&closed, Ok(ConnectionError::ApplicationClosed(why)) if &why.reason[..] == b"removed from the graph"),
            "{name}: {closed:?}"
        );
    }
}

/// A device that is dialled by one that has removed it is told why, as it is
/// when it dials.
#[tokio::test]
async fn a_removed_device_is_told_why_when_it_is_dialled() {
    let ((home, home_router), (guest, guest_router), connected) = home_and_guest().await;
    let id = guest_router.endpoint().id().to_string();
    connected.abort();
    guest
        .allow(&home_router.endpoint().id().to_string())
        .unwrap();
    assert!(home.graph().remove_device(&id).unwrap());
    assert!(guest.sync_details().refused.is_empty());

    let to = EndpointAddr::new(guest_router.endpoint().id())
        .with_ip_addr(guest_router.endpoint().bound_sockets()[0]);
    let dialled = dial(&home, &home_router, &to).await;
    assert!(matches!(dialled, Err(quiddity_node::Error::PeerRemoved)));
    eventually("the guest to be told", || {
        let refused = guest.sync_details().refused;
        refused.iter().any(|r| r.reason.as_str() == "removed")
    })
    .await;
}

/// A blank device has no history to list anyone in: it must join first.
#[tokio::test]
async fn a_blank_device_cannot_authorise_anyone() {
    let blank = Peer::new(Graph::blank(), Allowed::Any, "blank");
    assert!(matches!(
        blank.allow("someone"),
        Err(quiddity_node::AllowError::NotJoined)
    ));
    assert!(blank.graph().devices().is_empty());
}

/// An endpoint with this key, on localhost.
async fn bind(key: &SecretKey) -> (Endpoint, EndpointAddr) {
    let endpoint = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .bind_addr(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .unwrap()
        .secret_key(key.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let addr = EndpointAddr::new(endpoint.id()).with_ip_addr(endpoint.bound_sockets()[0]);
    (endpoint, addr)
}

/// A dialler for `peer`, finding devices in `addresses`.
fn dial_listed(
    peer: &Peer,
    router: &Router,
    addresses: Arc<Mutex<Vec<EndpointAddr>>>,
) -> tokio::task::JoinHandle<()> {
    let (peer, endpoint) = (peer.clone(), router.endpoint().clone());
    peer.set_redial(Duration::from_millis(50), Duration::from_millis(200));
    peer.set_handshake_timeout(Duration::from_millis(500));
    tokio::spawn(async move {
        peer.dial_listed(&endpoint, move |id| {
            let known = addresses.lock();
            known
                .iter()
                .find(|a| a.id == id)
                .cloned()
                .unwrap_or_else(|| EndpointAddr::new(id))
        })
        .await;
    })
}

/// A listed device is dialled, and dialled again when it goes away and comes
/// back, wherever it comes back.
#[tokio::test]
async fn listed_devices_are_dialled_and_dialled_again() {
    let b_key = SecretKey::generate();
    let b_id = b_key.public();
    let (home, home_router, _) = member(Graph::new()).await;
    edit(&home, "before");

    // B accepts the home device because it was told to, as at first
    // pairing; the home device dials it because it lists it.
    let b = Peer::new(
        Graph::blank(),
        Allowed::Only(HashSet::from([home_router.endpoint().id()])),
        b_id.to_string(),
    );
    let (b_endpoint, b_addr) = bind(&b_key).await;
    let b_router = Router::builder(b_endpoint).accept(ALPN, b.clone()).spawn();
    home.allow(&b_id.to_string()).unwrap();

    let addresses = Arc::new(Mutex::new(vec![b_addr]));
    let dialler = dial_listed(&home, &home_router, Arc::clone(&addresses));
    converged(&[&home, &b]).await;

    // B goes away; the home device edits meanwhile; B comes back elsewhere.
    b_router.shutdown().await.unwrap();
    edit(&home, "while away");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (b_endpoint, b_addr) = bind(&b_key).await;
    *addresses.lock() = vec![b_addr];
    let b_router = Router::builder(b_endpoint).accept(ALPN, b.clone()).spawn();
    converged(&[&home, &b]).await;
    assert_eq!(b.graph().roots().len(), 2);

    dialler.abort();
    home_router.shutdown().await.unwrap();
    b_router.shutdown().await.unwrap();
}

/// A device that couldn't be reached is left for a long time, but asking for
/// a retry (as a change of network does) dials it at once.
#[tokio::test]
async fn retrying_dials_a_device_that_was_being_left_alone() {
    let b_key = SecretKey::generate();
    let b_id = b_key.public();
    let (home, home_router, _) = member(Graph::new()).await;
    edit(&home, "from home");
    home.allow(&b_id.to_string()).unwrap();

    // B is not there yet: the first attempt fails, and the next is an hour off.
    let (b_endpoint, b_addr) = bind(&b_key).await;
    drop(b_endpoint);
    home.set_redial(Duration::from_hours(1), Duration::from_hours(1));
    home.set_handshake_timeout(Duration::from_millis(50));
    // Nothing has been tried, so nothing has failed: sync is still expected.
    assert_eq!(home.sync_state(), SyncState::Connecting);
    let dialler = dialler(
        &home,
        &home_router,
        Arc::new(Mutex::new(vec![b_addr.clone()])),
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    // Now an attempt has failed, and only now is it offline.
    becomes(&home, SyncState::Offline).await;

    let b = Peer::new(
        Graph::blank(),
        Allowed::Only(HashSet::from([home_router.endpoint().id()])),
        b_id.to_string(),
    );
    let b_endpoint = Endpoint::builder(presets::Minimal)
        .secret_key(b_key)
        .relay_mode(RelayMode::Disabled)
        .alpns(vec![ALPN.to_vec()])
        .bind_addr(b_addr.ip_addrs().next().copied().unwrap())
        .unwrap()
        .bind()
        .await
        .unwrap();
    let b_router = Router::builder(b_endpoint).accept(ALPN, b.clone()).spawn();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(b.graph().roots().is_empty(), "not dialled before the retry");

    home.retry_refused();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(b.graph().roots().is_empty(), "it never refused anything");
    home.retry_now();
    converged(&[&home, &b]).await;
    // Connecting clears the failure, so a later disconnection starts as
    // waiting again, not as the old failure.
    becomes(&home, SyncState::Synced).await;

    dialler.abort();
    home_router.shutdown().await.unwrap();
    b_router.shutdown().await.unwrap();
}

/// A dialler for `peer`, finding devices in `addresses`, with whatever delays
/// the peer has been given.
fn dialler(
    peer: &Peer,
    router: &Router,
    addresses: Arc<Mutex<Vec<EndpointAddr>>>,
) -> tokio::task::JoinHandle<()> {
    let (peer, endpoint) = (peer.clone(), router.endpoint().clone());
    tokio::spawn(async move {
        peer.dial_listed(&endpoint, move |id| {
            let known = addresses.lock();
            known
                .iter()
                .find(|a| a.id == id)
                .cloned()
                .unwrap_or_else(|| EndpointAddr::new(id))
        })
        .await;
    })
}

/// A connection that ends starts the waits between attempts again, however it
/// was made: a device that has been away long enough to be left alone for a
/// while is dialled again soon after it drops, not after the long wait it had
/// built up.
#[tokio::test]
async fn a_connection_ending_starts_the_waits_again() {
    let b_key = SecretKey::generate();
    let b_id = b_key.public();
    let (home, home_router, _) = member(Graph::new()).await;
    edit(&home, "first");
    home.allow(&b_id.to_string()).unwrap();
    let b = Peer::new(
        Graph::blank(),
        Allowed::Only(HashSet::from([home_router.endpoint().id()])),
        b_id.to_string(),
    );

    // B isn't there, and the waits between attempts grow to a second and more.
    let addresses = Arc::new(Mutex::new(vec![EndpointAddr::new(b_id)]));
    home.set_redial(Duration::from_millis(50), Duration::from_hours(1));
    home.set_handshake_timeout(Duration::from_millis(50));
    let dialler = dialler(&home, &home_router, Arc::clone(&addresses));
    tokio::time::sleep(Duration::from_millis(1200)).await;

    // B comes up and is found at the next attempt, which is a while off.
    let (b_endpoint, b_addr) = bind(&b_key).await;
    *addresses.lock() = vec![b_addr];
    let b_router = Router::builder(b_endpoint).accept(ALPN, b.clone()).spawn();
    converged(&[&home, &b]).await;

    // It goes, and comes back elsewhere. Its connection ending has started the
    // waits again, so it is found well within what they had grown to.
    b_router.shutdown().await.unwrap();
    edit(&home, "second");
    tokio::time::sleep(Duration::from_millis(200)).await;
    let (b_endpoint, b_addr) = bind(&b_key).await;
    *addresses.lock() = vec![b_addr];
    let b_router = Router::builder(b_endpoint).accept(ALPN, b.clone()).spawn();
    tokio::time::timeout(Duration::from_secs(1), async {
        while layout(b.graph()) != layout(home.graph()) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("found again soon after the connection ended");

    dialler.abort();
    home_router.shutdown().await.unwrap();
    b_router.shutdown().await.unwrap();
}

/// A replica that has joined nothing lists no one, so it can't find a device
/// from the graph. It dials the one it was told to trust, and so gets the graph
/// from a device that is asleep when it starts, or that can't reach it.
#[tokio::test]
async fn a_blank_replica_dials_the_device_it_trusts() {
    let b_key = SecretKey::generate();
    let b_id = b_key.public();
    let (home, home_router, home_addr) = member(Graph::new()).await;
    edit(&home, "from home");
    // The home device lists the blank one but never dials: only it can start.
    home.allow(&b_id.to_string()).unwrap();

    let b = Peer::new(
        Graph::blank(),
        Allowed::Only(HashSet::new()),
        b_id.to_string(),
    );
    let (b_endpoint, _) = bind(&b_key).await;
    let b_router = Router::builder(b_endpoint).accept(ALPN, b.clone()).spawn();
    let dialler = dial_listed(&b, &b_router, Arc::new(Mutex::new(vec![home_addr])));

    // Trusted after the dialler started, as when the person pastes the ID.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(b.graph().roots().is_empty());
    b.trust(home_router.endpoint().id());
    converged(&[&home, &b]).await;
    assert_eq!(b.graph().roots().len(), 1);

    dialler.abort();
    home_router.shutdown().await.unwrap();
    b_router.shutdown().await.unwrap();
}

/// A device listed after the dialler started is picked up, and a name that
/// isn't an endpoint ID is left alone.
#[tokio::test]
async fn devices_listed_later_are_dialled_and_odd_names_are_not() {
    let (home, home_router, _) = member(Graph::new()).await;
    edit(&home, "shared");
    let dialler = dial_listed(&home, &home_router, Arc::default());
    tokio::time::sleep(Duration::from_millis(200)).await;

    home.allow("not an endpoint id").unwrap();
    let key = SecretKey::generate();
    let late = Peer::new(
        Graph::blank(),
        Allowed::Only(HashSet::from([home_router.endpoint().id()])),
        key.public().to_string(),
    );
    let (endpoint, addr) = bind(&key).await;
    let late_router = Router::builder(endpoint).accept(ALPN, late.clone()).spawn();
    dialler.abort();
    // Restart with the late device's address known, now it is listed.
    home.allow(&key.public().to_string()).unwrap();
    let dialler = dial_listed(&home, &home_router, Arc::new(Mutex::new(vec![addr])));
    converged(&[&home, &late]).await;
    assert!(!dialler.is_finished(), "the odd name didn't stop it");

    dialler.abort();
    home_router.shutdown().await.unwrap();
    late_router.shutdown().await.unwrap();
}

/// Counts the connections made to it, and closes each at once.
#[derive(Debug, Clone)]
struct Counter(Arc<AtomicUsize>);

impl ProtocolHandler for Counter {
    // Not an `async fn`, because there is nothing to await.
    fn accept(
        &self,
        connection: Connection,
    ) -> impl Future<Output = Result<(), AcceptError>> + Send {
        self.0.fetch_add(1, Ordering::SeqCst);
        connection.close(1u32.into(), b"counted");
        std::future::ready(Ok(()))
    }
}

/// A device that keeps refusing is tried again at a growing interval (here
/// from 50 ms to 200 ms): not hammered, and not forgotten.
#[tokio::test]
async fn a_listed_device_that_refuses_is_retried_with_backoff() {
    let (home, home_router, _) = member(Graph::new()).await;
    let key = SecretKey::generate();
    let (endpoint, addr) = bind(&key).await;
    let attempts = Arc::new(AtomicUsize::new(0));
    let router = Router::builder(endpoint)
        .accept(ALPN, Counter(Arc::clone(&attempts)))
        .spawn();
    home.allow(&key.public().to_string()).unwrap();

    let dialler = dial_listed(&home, &home_router, Arc::new(Mutex::new(vec![addr])));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    // About nine: at 0, 50, 150, then every 200 ms. Retrying every 50 ms
    // would be thirty, and the default delay of a second would be two.
    let n = attempts.load(Ordering::SeqCst);
    assert!((5..=14).contains(&n), "{n} attempts in 1.5 s");

    dialler.abort();
    home_router.shutdown().await.unwrap();
    router.shutdown().await.unwrap();
}

/// How many connections `peer` has turned away.
fn turned_away(peer: &Peer) -> usize {
    peer.events()
        .iter()
        .filter(|e| e.message.starts_with("refused a connection"))
        .count()
}

/// A device that hasn't been listed is tried again far sooner than one that
/// can't be reached, and sooner still by a device with no graph, whose owner is
/// waiting for it to arrive.
#[tokio::test]
async fn a_device_that_hasnt_let_us_in_is_asked_again() {
    let short = Duration::from_millis(100);
    let long = Duration::from_hours(1);
    for (graph, listing, joining) in [(Graph::new(), short, long), (Graph::blank(), long, short)] {
        let (home, home_router, home_addr) = member(Graph::new()).await;
        let (guest, guest_router, _) = member(graph).await;
        guest.set_redial(long, long);
        guest.set_unlisted_redial(listing, joining);
        guest.trust(home_router.endpoint().id());
        let dialler = dialler(&guest, &guest_router, Arc::new(Mutex::new(vec![home_addr])));

        eventually("asking again", || turned_away(&home) >= 3).await;

        dialler.abort();
        home_router.shutdown().await.unwrap();
        guest_router.shutdown().await.unwrap();
    }
}

/// A change of network doesn't hurry the next attempt on a device that has
/// refused, but a person looking does, and so does hearing the device.
#[tokio::test]
async fn only_a_person_or_the_device_itself_cuts_a_refusal_short() {
    let (home, home_router, home_addr) = member(Graph::new()).await;
    edit(&home, "from home");
    let (guest, guest_router, _) = member(Graph::blank()).await;
    let long = Duration::from_hours(1);
    guest.set_redial(long, long);
    guest.set_unlisted_redial(long, long);
    guest.trust(home_router.endpoint().id());
    let dialler = dialler(&guest, &guest_router, Arc::new(Mutex::new(vec![home_addr])));
    becomes(&guest, SyncState::Refused).await;

    guest.retry_now();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(turned_away(&home), 1);

    guest.retry_refused();
    eventually("asked again", || turned_away(&home) == 2).await;

    guest.found_nearby(home_router.endpoint().id());
    eventually("asked when heard", || turned_away(&home) == 3).await;

    home.allow(&guest_router.endpoint().id().to_string())
        .unwrap();
    guest.retry_refused();
    converged(&[&home, &guest]).await;

    dialler.abort();
    home_router.shutdown().await.unwrap();
    guest_router.shutdown().await.unwrap();
}

/// A device removed from the list is no longer dialled, though its task was
/// already retrying; one listed again is dialled again.
#[tokio::test]
async fn a_removed_device_is_not_dialled_any_more() {
    let (home, home_router, _) = member(Graph::new()).await;
    let key = SecretKey::generate();
    let id = key.public().to_string();
    let (endpoint, addr) = bind(&key).await;
    let attempts = Arc::new(AtomicUsize::new(0));
    let router = Router::builder(endpoint)
        .accept(ALPN, Counter(Arc::clone(&attempts)))
        .spawn();
    home.allow(&id).unwrap();

    let dialler = dial_listed(&home, &home_router, Arc::new(Mutex::new(vec![addr])));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(attempts.load(Ordering::SeqCst) > 0, "it was dialled");

    assert!(home.graph().remove_device(&id).unwrap());
    home.changed();
    // Let the dialler notice, and any attempt already under way finish.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let before = attempts.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(attempts.load(Ordering::SeqCst), before, "still dialled");

    home.allow(&id).unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(attempts.load(Ordering::SeqCst) > before, "dialled again");

    dialler.abort();
    home_router.shutdown().await.unwrap();
    router.shutdown().await.unwrap();
}

/// An address nobody answers at is given up on, not waited on for as long
/// as QUIC would.
#[tokio::test]
async fn a_dead_address_is_given_up_on() {
    let (home, home_router, _) = member(Graph::new()).await;
    let (endpoint, addr) = bind(&SecretKey::generate()).await;
    endpoint.close().await;
    home.set_handshake_timeout(Duration::from_millis(300));

    let result = tokio::time::timeout(
        Duration::from_secs(3),
        home.connect(home_router.endpoint(), addr, None),
    )
    .await;
    assert!(
        matches!(result, Ok(Err(quiddity_node::Error::TimedOut))),
        "{result:?}"
    );
    home_router.shutdown().await.unwrap();
}

/// The dialler asks where the other devices are, and never about itself.
#[tokio::test]
async fn the_dialler_does_not_dial_itself() {
    let (home, home_router, _) = member(Graph::new()).await;
    let other = SecretKey::generate().public();
    // The graph lists this device as well, as a saved graph does.
    home.allow(&home_router.endpoint().id().to_string())
        .unwrap();
    home.allow(&other.to_string()).unwrap();

    let asked = Arc::new(Mutex::new(Vec::new()));
    let (peer, endpoint, log) = (
        home.clone(),
        home_router.endpoint().clone(),
        Arc::clone(&asked),
    );
    let dialler = tokio::spawn(async move {
        peer.dial_listed(&endpoint, move |id| {
            log.lock().push(id);
            EndpointAddr::new(id)
        })
        .await;
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    dialler.abort();

    {
        let asked = asked.lock();
        assert!(asked.contains(&other), "{asked:?}");
        assert!(!asked.contains(&home_router.endpoint().id()), "{asked:?}");
    }
    home_router.shutdown().await.unwrap();
}

/// A device that was trusted for now may connect, and is listed by the
/// connection, so that it keeps being let in.
#[tokio::test]
async fn a_trusted_device_may_connect_and_is_listed_by_it() {
    let (home, home_router, home_addr) = member(Graph::new()).await;
    edit(&home, "shared");
    let (guest, guest_router, _) = member(Graph::blank()).await;
    let guest_id = guest_router.endpoint().id();

    assert!(dial(&guest, &guest_router, &home_addr).await.is_err());
    assert!(
        !home
            .graph()
            .devices()
            .iter()
            .any(|d| d.id == guest_id.to_string())
    );

    home.trust(guest_id);
    dial(&guest, &guest_router, &home_addr).await.unwrap();
    assert_eq!(guest.graph().roots().len(), 1);
    assert!(
        home.graph()
            .devices()
            .iter()
            .any(|d| d.id == guest_id.to_string())
    );

    home_router.shutdown().await.unwrap();
    guest_router.shutdown().await.unwrap();
}

/// A graph that arrives whole, as a snapshot to a blank device, is a change
/// like any other: it has to be saved and shown.
#[tokio::test]
async fn a_snapshot_is_a_change() {
    let source = Graph::new();
    source.create_block(None, None, "before").unwrap();
    source.commit();
    let at = source.version();
    source.create_block(None, None, "after").unwrap();
    source.commit();
    let compacted = Graph::from_snapshot(&source.shallow_snapshot(&at).unwrap()).unwrap();

    let (home, home_router, _) = member(compacted).await;
    let (guest, guest_router, guest_addr) = member(Graph::blank()).await;
    guest.trust(home_router.endpoint().id());
    let changes = guest.subscribe();

    dial(&home, &home_router, &guest_addr).await.unwrap();
    assert_eq!(guest.graph().version(), home.graph().version());
    assert!(changes.has_changed().unwrap(), "nothing was told of it");

    home_router.shutdown().await.unwrap();
    guest_router.shutdown().await.unwrap();
}

/// `serve` puts a peer on the network: others can reach it by the address of
/// its endpoint, and shutting it down closes the endpoint.
#[tokio::test]
async fn serve_puts_a_peer_on_the_network() {
    let key = SecretKey::generate();
    let home = Peer::new(Graph::new(), Allowed::Any, key.public().to_string());
    edit(&home, "served");
    let local = Some(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)));
    let server = quiddity_node::serve(&home, key, local).await.unwrap();
    let addr = EndpointAddr::new(server.endpoint().id())
        .with_ip_addr(server.endpoint().bound_sockets()[0]);

    let (guest, guest_router, _) = member(Graph::blank()).await;
    dial(&guest, &guest_router, &addr).await.unwrap();
    assert_eq!(guest.graph().roots().len(), 1);

    let endpoint = server.endpoint().clone();
    server.shutdown().await.unwrap();
    assert!(endpoint.is_closed());
    guest_router.shutdown().await.unwrap();
}

/// Admitting lists a device in a graph that has history, and only trusts
/// one in a blank replica, which has none to list anyone in.
#[tokio::test]
async fn admitting_a_device_lists_it_or_trusts_it() {
    let key = SecretKey::generate().public().to_string();
    let joined = Peer::new(Graph::new(), Allowed::Only(HashSet::new()), "joined");
    joined.admit(&key).unwrap();
    assert!(joined.graph().devices().iter().any(|d| d.id == key));

    let (home, home_router, _) = member(Graph::new()).await;
    edit(&home, "shared");
    let (blank, blank_router, _) = member(Graph::blank()).await;
    blank
        .admit(&home_router.endpoint().id().to_string())
        .unwrap();
    assert!(blank.graph().devices().is_empty(), "nothing to list it in");
    // Trusted, so the home device can reach the blank one (which accepts
    // only what it is told to), and the join lists it from there.
    let blank_addr = EndpointAddr::new(blank_router.endpoint().id())
        .with_ip_addr(blank_router.endpoint().bound_sockets()[0]);
    home.admit(&blank_router.endpoint().id().to_string())
        .unwrap();
    dial(&home, &home_router, &blank_addr).await.unwrap();
    assert_eq!(blank.graph().roots().len(), 1);
    assert!(!blank.graph().devices().is_empty());

    let refused = |text: &str| joined.admit(text).unwrap_err().to_string();
    assert_eq!(refused("not a device"), "that is not a device ID");
    // As it is shown, it is listed in the one form, and a slip is caught.
    let id = SecretKey::from_bytes(&[9; 32]).public();
    let written = quiddity_node::written_device(&id);
    joined.admit(&format!(" {written} ")).unwrap();
    let listed = || joined.graph().devices().into_iter().map(|d| d.id);
    assert_eq!(listed().filter(|d| *d == id.to_string()).count(), 1);
    let last = written.chars().last().unwrap();
    let slip = written.trim_end_matches(last).to_owned() + if last == 'a' { "b" } else { "a" };
    let before = listed().count();
    let reason = refused(&slip);
    assert!(reason.contains("device ID"), "{reason}");
    // 32 bytes that are no public key.
    assert_eq!(
        refused(&format!("02{}", "00".repeat(31))),
        "that is not a device ID"
    );
    assert_eq!(listed().count(), before);
    home_router.shutdown().await.unwrap();
    blank_router.shutdown().await.unwrap();
}

/// A device that asks is shown the graph it would join, and has none of it
/// until a person takes it. Turned down, it stays blank, and the device that
/// offered it isn't let in again until it is asked for.
#[tokio::test]
async fn a_device_that_asks_takes_a_graph_only_when_told_to() {
    let home = Peer::new(Graph::new(), Allowed::Any, id("one"));
    edit(&home, "Notes");
    home.graph()
        .vouch_for(&id("laptop"), &Version::default(), Timestamp::now())
        .unwrap();
    home.graph()
        .name_device(&id("laptop"), "Old laptop")
        .unwrap();
    home.changed();
    let (home_router, home_addr) = listen(&home).await;
    let home_id = home_router.endpoint().id();

    let guest = Peer::new(Graph::blank(), Allowed::Only(HashSet::new()), id("two"));
    guest.ask_before_joining();
    let (guest_router, _) = listen(&guest).await;
    guest.trust(home_id);
    let connect = || {
        let (guest, endpoint, addr) = (
            guest.clone(),
            guest_router.endpoint().clone(),
            home_addr.clone(),
        );
        tokio::spawn(async move { guest.connect(&endpoint, addr, None).await })
    };

    let offered = || guest.sync_details().offers;
    let first = connect();
    eventually("the graph to be offered", || !offered().is_empty()).await;
    let offer = quiddity_node::Offer {
        device: home_id.to_string(),
        graph: home.graph().graph_id(),
        pages: 1,
        names: vec!["Old laptop".to_owned()],
    };
    assert_eq!(offered(), std::slice::from_ref(&offer));
    // What comes later waits with it.
    edit(&home, "More notes");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(guest.graph().version(), Version::default());

    guest.decline_graph(&home_id.to_string());
    let ended = tokio::time::timeout(Duration::from_secs(10), first).await;
    assert!(
        matches!(ended, Ok(Ok(Err(quiddity_node::Error::Declined)))),
        "{ended:?}"
    );
    assert_eq!(offered(), []);
    assert_eq!(guest.graph().version(), Version::default());
    // It isn't let in, though it dials.
    let back = EndpointAddr::new(guest_router.endpoint().id())
        .with_ip_addr(guest_router.endpoint().bound_sockets()[0]);
    assert!(dial(&home, &home_router, &back).await.is_err());
    eventually("the dial to be refused", || {
        guest
            .events()
            .iter()
            .any(|e| e.message.starts_with("refused a connection"))
    })
    .await;

    // Let in again, it is asked about again.
    guest.trust(home_id);
    let second = connect();
    eventually("the graph to be offered again", || !offered().is_empty()).await;
    edit(&home, "Later notes");
    guest.accept_graph(&home_id.to_string());
    converged(&[&home, &guest]).await;
    assert_eq!(offered(), []);
    assert_eq!(guest.graph().roots().len(), 3);
    second.abort();
    home_router.shutdown().await.unwrap();
    guest_router.shutdown().await.unwrap();
}

/// The state a peer is in, once it gets there.
async fn becomes(peer: &Peer, state: SyncState) {
    eventually(&format!("{state:?}"), || peer.sync_state() == state).await;
}

#[tokio::test]
async fn the_sync_state_follows_connections_typing_and_presence() {
    // On its own, then with a device listed that isn't connected.
    let alone = Peer::new(Graph::new(), Allowed::Only(HashSet::new()), "me");
    assert_eq!(alone.sync_state(), SyncState::Alone);
    alone.allow("someone").unwrap();
    assert_eq!(
        alone.sync_state(),
        SyncState::Connecting,
        "nothing has been tried, so nothing has failed"
    );

    let (laptop, phone, routers, task) = connected_pair(Duration::from_mins(1)).await;
    let mut changes = phone.subscribe_status();
    laptop.allow("somebody").unwrap();
    eventually("the list to arrive", || {
        phone.graph().devices().iter().any(|d| d.id == "somebody")
    })
    .await;
    becomes(&phone, SyncState::Synced).await;
    becomes(&laptop, SyncState::Synced).await;

    // The details say who, and what has been listed and held.
    let details = phone.sync_details();
    assert_eq!(details.listed, 1, "the device that was allowed, not us");
    assert_eq!(
        details.connected,
        [ConnectedDevice {
            device: id("laptop"),
            ahead: false
        }]
    );
    assert_eq!((details.held, details.watching), (0, 0));

    // Another device opens a block.
    changes.mark_unchanged();
    laptop.set_focus(["x"]);
    becomes(&phone, SyncState::Present).await;
    assert_eq!(phone.sync_details().watching, 1);
    assert!(changes.has_changed().unwrap(), "the change is announced");

    // Typing the other can't see is held, so the typist is behind until it
    // goes.
    type_into(&phone, "elsewhere", "private");
    becomes(&phone, SyncState::Behind).await;
    assert_eq!(phone.sync_details().held, 1);
    phone.end_edit();
    becomes(&phone, SyncState::Present).await;
    assert_eq!(phone.sync_details().held, 0);
    laptop.set_focus(Vec::<String>::new());
    becomes(&phone, SyncState::Synced).await;

    // The other goes away, and the listed device is still there to dial.
    // Nothing here dials it, so no attempt has failed: only waiting.
    routers[0].shutdown().await.unwrap();
    becomes(&phone, SyncState::Connecting).await;
    assert!(phone.sync_details().connected.is_empty());
    assert_eq!(phone.sync_details().listed, 1);

    shut_down(routers, task).await;
}

/// A background run waits for the sync and no longer: at once with nobody to
/// sync with, and at the timeout, saying how far it got, with somebody who
/// isn't there.
#[tokio::test]
async fn settled_waits_for_a_connection_and_gives_up_at_the_timeout() {
    let alone = Peer::new(Graph::new(), Allowed::Only(HashSet::new()), "me");
    // A timeout well inside the test's own, and well beyond "at once": a
    // `settled` that waited for a change it doesn't need fails here in two
    // seconds, rather than hanging until the test is killed.
    let started = std::time::Instant::now();
    assert_eq!(
        alone.settled(Duration::from_secs(2)).await,
        SyncState::Alone
    );
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "nothing to wait for"
    );

    alone.allow("someone").unwrap();
    let started = std::time::Instant::now();
    assert_eq!(
        alone.settled(Duration::from_millis(300)).await,
        SyncState::Connecting
    );
    assert!(
        started.elapsed() >= Duration::from_millis(300),
        "it waited for the device that might yet arrive"
    );
}

/// Settling means what the other device has is here, not merely that it
/// connected: a blank device is `Behind` until its graph has arrived.
#[tokio::test]
async fn settled_returns_once_the_peers_graph_has_arrived() {
    let laptop = Peer::new(Graph::new(), Allowed::Any, id("laptop"));
    edit(&laptop, "before connecting");
    let phone = Peer::new(Graph::blank(), Allowed::Any, id("phone"));
    let (laptop_router, laptop_addr) = listen(&laptop).await;
    let (phone_router, _) = listen(&phone).await;
    let (dialler, endpoint) = (phone.clone(), phone_router.endpoint().clone());
    let task = tokio::spawn(async move {
        drop(dialler.connect(&endpoint, laptop_addr, None).await);
    });

    // A blank device lists nobody, so is alone until it has met one: wait for
    // that. What the laptop has is still on its way.
    eventually("the laptop", || !phone.sync_details().connected.is_empty()).await;
    assert_eq!(
        phone.settled(Duration::from_secs(10)).await,
        SyncState::Synced
    );
    assert_eq!(layout(phone.graph()), layout(laptop.graph()));
    shut_down(vec![laptop_router, phone_router], task).await;
}

/// Which states a background run may stop in.
#[test]
fn only_alone_and_connected_with_nothing_outstanding_are_settled() {
    for (state, settled) in [
        (SyncState::Alone, true),
        (SyncState::Connecting, false),
        (SyncState::Offline, false),
        (SyncState::Behind, false),
        (SyncState::Synced, true),
        (SyncState::Present, true),
    ] {
        assert_eq!(state.is_settled(), settled, "{state:?}");
    }
}

/// Typing held back for devices that can't see it is not settled: the run
/// ends with the state, so that the caller knows it was cut off.
#[tokio::test]
async fn settled_does_not_count_held_typing_as_done() {
    let (laptop, phone, routers, task) = connected_pair(Duration::from_mins(1)).await;
    assert_eq!(
        phone.settled(Duration::from_secs(10)).await,
        SyncState::Synced
    );
    type_into(&phone, "elsewhere", "private");
    assert_eq!(
        phone.settled(Duration::from_millis(300)).await,
        SyncState::Behind
    );
    phone.end_edit();
    assert!(phone.settled(Duration::from_secs(10)).await.is_settled());
    // Settled says the edit has been sent, not that the laptop has it yet.
    converged(&[&laptop, &phone]).await;
    shut_down(routers, task).await;
}

/// Where there is no lookup (local), a listed device is dialled at the address
/// it is known at, and not otherwise.
#[tokio::test]
async fn serve_at_dials_listed_devices_where_they_are_known() {
    let home_key = SecretKey::generate();
    let home = Peer::new(Graph::new(), Allowed::Any, home_key.public().to_string());
    edit(&home, "at home");
    let (guest_key, local) = (
        SecretKey::generate(),
        Some(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))),
    );
    let guest = Peer::new(
        Graph::blank(),
        Allowed::Only(HashSet::from([home_key.public()])),
        guest_key.public().to_string(),
    );
    let (guest_endpoint, guest_addr) = bind(&guest_key).await;
    let guest_router = Router::builder(guest_endpoint)
        .accept(ALPN, guest.clone())
        .spawn();
    home.allow(&guest_key.public().to_string()).unwrap();
    home.set_redial(Duration::from_millis(50), Duration::from_millis(200));

    // Told nothing, a local peer dials nobody.
    let lone = quiddity_node::serve(&home, home_key.clone(), local)
        .await
        .unwrap();
    tokio::time::sleep(SETTLE).await;
    assert!(guest.graph().roots().is_empty());
    lone.shutdown().await.unwrap();

    // Told where the guest is, it does.
    let known = HashMap::from([(
        guest_key.public(),
        guest_addr.ip_addrs().next().copied().unwrap(),
    )]);
    let served = quiddity_node::serve_at(
        &home,
        home_key,
        local,
        known,
        quiddity_node::LocalLookup::Used,
    )
    .await
    .unwrap();
    converged(&[&home, &guest]).await;

    served.shutdown().await.unwrap();
    guest_router.shutdown().await.unwrap();
}

/// A blank device that lets `home` in, listed in `home` as being in `tier`,
/// and listening on localhost. Its key is returned for starting it again.
async fn tiered(
    home: &Peer,
    home_router: &Router,
    tier: AvailabilityTier,
) -> (Peer, Router, EndpointAddr) {
    let key = SecretKey::generate();
    let id = key.public().to_string();
    home.allow(&id).unwrap();
    assert!(home.graph().record_tier(&id, tier).unwrap());
    let peer = Peer::new(
        Graph::blank(),
        Allowed::Only(HashSet::from([home_router.endpoint().id()])),
        id,
    );
    let (endpoint, addr) = bind(&key).await;
    let router = Router::builder(endpoint).accept(ALPN, peer.clone()).spawn();
    (peer, router, addr)
}

/// A device in `tier` that isn't there: dialling it fails.
fn absent(home: &Peer, tier: AvailabilityTier) -> EndpointAddr {
    let id = SecretKey::generate().public();
    home.allow(&id.to_string()).unwrap();
    assert!(home.graph().record_tier(&id.to_string(), tier).unwrap());
    EndpointAddr::new(id)
}

/// A device dials the highest tier it can reach, and no other: not the tiers
/// below it, while a higher one is connected, and never those below its own.
#[tokio::test]
async fn only_the_highest_reachable_tier_is_dialled() {
    let (home, home_router, _) = member(Graph::new()).await;
    edit(&home, "from home");
    home.set_tier(AvailabilityTier::Battery);
    let (always, always_router, always_addr) =
        tiered(&home, &home_router, AvailabilityTier::Always).await;
    let (mains, mains_router, mains_addr) =
        tiered(&home, &home_router, AvailabilityTier::Mains).await;
    let (battery, battery_router, battery_addr) =
        tiered(&home, &home_router, AvailabilityTier::Battery).await;
    let (phone, phone_router, phone_addr) =
        tiered(&home, &home_router, AvailabilityTier::Phone).await;

    home.set_redial(Duration::from_millis(50), Duration::from_millis(200));
    home.set_handshake_timeout(Duration::from_millis(500));
    let dialler = dialler(
        &home,
        &home_router,
        Arc::new(Mutex::new(vec![
            always_addr,
            mains_addr,
            battery_addr,
            phone_addr,
        ])),
    );
    converged(&[&home, &always]).await;

    tokio::time::sleep(Duration::from_millis(500)).await;
    for (name, peer) in [("mains", &mains), ("battery", &battery), ("phone", &phone)] {
        assert!(peer.graph().roots().is_empty(), "{name} wasn't dialled");
    }

    dialler.abort();
    for router in [
        home_router,
        always_router,
        mains_router,
        battery_router,
        phone_router,
    ] {
        router.shutdown().await.unwrap();
    }
}

/// A device that hears one of a higher tier on the local network dials it
/// alone, and the rest only once it has stopped being there. A connection made
/// to one nearby that wouldn't otherwise be dialled stays when it is no longer
/// heard.
#[tokio::test]
async fn a_higher_device_nearby_goes_before_the_hierarchy() {
    let (home, home_router, _) = member(Graph::new()).await;
    edit(&home, "from home");
    home.set_tier(AvailabilityTier::Phone);
    let (always, always_router, always_addr) =
        tiered(&home, &home_router, AvailabilityTier::Always).await;
    let (mains, mains_router, mains_addr) =
        tiered(&home, &home_router, AvailabilityTier::Mains).await;
    home.set_redial(Duration::from_millis(50), Duration::from_millis(200));
    home.set_handshake_timeout(Duration::from_millis(500));
    // Long enough that the nearby device is heard within it.
    home.set_nearby_grace(Duration::from_millis(500));
    home.expect_nearby();
    let dialler = dialler(
        &home,
        &home_router,
        Arc::new(Mutex::new(vec![always_addr, mains_addr])),
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        always.graph().roots().is_empty(),
        "nothing is dialled while listening"
    );
    home.found_nearby(mains_router.endpoint().id());
    converged(&[&home, &mains]).await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(always.graph().roots().is_empty(), "the node is left alone");

    home.lost_nearby(mains_router.endpoint().id());
    converged(&[&home, &always]).await;

    dialler.abort();
    for router in [home_router, always_router, mains_router] {
        router.shutdown().await.unwrap();
    }
}

/// A device nearby is dialled whatever its tier. A lower one doesn't stand in
/// for the hierarchy, and the connection to one that is no longer heard is
/// kept.
#[tokio::test]
async fn a_device_nearby_is_dialled_as_well_and_kept() {
    let (home, home_router, _) = member(Graph::new()).await;
    edit(&home, "from home");
    home.set_tier(AvailabilityTier::Mains);
    let (always, always_router, always_addr) =
        tiered(&home, &home_router, AvailabilityTier::Always).await;
    let (phone, phone_router, phone_addr) =
        tiered(&home, &home_router, AvailabilityTier::Phone).await;
    home.set_redial(Duration::from_millis(50), Duration::from_millis(200));
    let dialler = dialler(
        &home,
        &home_router,
        Arc::new(Mutex::new(vec![always_addr, phone_addr])),
    );
    converged(&[&home, &always]).await;
    assert!(phone.graph().roots().is_empty(), "below our own tier");

    home.found_nearby(phone_router.endpoint().id());
    converged(&[&home, &always, &phone]).await;

    home.lost_nearby(phone_router.endpoint().id());
    tokio::time::sleep(Duration::from_millis(200)).await;
    edit(&home, "after it was lost");
    converged(&[&home, &phone]).await;

    dialler.abort();
    for router in [home_router, always_router, phone_router] {
        router.shutdown().await.unwrap();
    }
}

/// Two devices of a tier that hear each other still dial the hierarchy, so
/// that the pair of them isn't cut off from it.
#[tokio::test]
async fn a_peer_nearby_in_our_own_tier_doesnt_stand_in_for_the_hierarchy() {
    let (home, home_router, _) = member(Graph::new()).await;
    edit(&home, "from home");
    home.set_tier(AvailabilityTier::Phone);
    let (always, always_router, always_addr) =
        tiered(&home, &home_router, AvailabilityTier::Always).await;
    let (phone, phone_router, phone_addr) =
        tiered(&home, &home_router, AvailabilityTier::Phone).await;
    home.found_nearby(phone_router.endpoint().id());
    let dialler = dialler(
        &home,
        &home_router,
        Arc::new(Mutex::new(vec![always_addr, phone_addr])),
    );
    converged(&[&home, &always, &phone]).await;

    dialler.abort();
    for router in [home_router, always_router, phone_router] {
        router.shutdown().await.unwrap();
    }
}

/// A device that has been left for a long while is dialled as soon as it is
/// heard on the local network.
#[tokio::test]
async fn hearing_a_device_cuts_its_wait_short() {
    let (home, home_router, _) = member(Graph::new()).await;
    edit(&home, "from home");
    let key = SecretKey::generate();
    let id = key.public();
    home.allow(&id.to_string()).unwrap();
    let away = Peer::new(
        Graph::blank(),
        Allowed::Only(HashSet::from([home_router.endpoint().id()])),
        id.to_string(),
    );
    home.set_redial(Duration::from_mins(5), Duration::from_mins(5));
    home.set_handshake_timeout(Duration::from_millis(200));
    let addresses = Arc::new(Mutex::new(Vec::new()));
    let dialler = dialler(&home, &home_router, Arc::clone(&addresses));
    // Long enough for the first attempt to have failed.
    tokio::time::sleep(Duration::from_millis(600)).await;

    let (endpoint, addr) = bind(&key).await;
    addresses.lock().push(addr);
    let router = Router::builder(endpoint).accept(ALPN, away.clone()).spawn();
    home.found_nearby(id);
    converged(&[&home, &away]).await;

    dialler.abort();
    home_router.shutdown().await.unwrap();
    router.shutdown().await.unwrap();
}

/// A device that isn't in the graph is ignored, however near it is.
#[tokio::test]
async fn a_stranger_nearby_is_not_dialled() {
    let (home, home_router, _) = member(Graph::new()).await;
    edit(&home, "from home");
    let (stranger, stranger_router, stranger_addr) = member(Graph::blank()).await;
    let dialler = dialler(
        &home,
        &home_router,
        Arc::new(Mutex::new(vec![stranger_addr])),
    );
    home.found_nearby(stranger_router.endpoint().id());
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(stranger.events().is_empty(), "never dialled");

    dialler.abort();
    home_router.shutdown().await.unwrap();
    stranger_router.shutdown().await.unwrap();
}

/// With nothing in the highest tier reachable, the next is dialled, every
/// device in it, and the highest is still tried again: if it comes back it
/// is connected to as well, and the tier below goes on as it was.
#[tokio::test]
async fn an_unreachable_tier_lets_the_next_one_through_and_is_still_retried() {
    let (home, home_router, _) = member(Graph::new()).await;
    edit(&home, "from home");
    home.set_tier(AvailabilityTier::Phone);
    let node_key = SecretKey::generate();
    let node_id = node_key.public().to_string();
    home.allow(&node_id).unwrap();
    assert!(
        home.graph()
            .record_tier(&node_id, AvailabilityTier::Always)
            .unwrap()
    );
    let node = Peer::new(
        Graph::blank(),
        Allowed::Only(HashSet::from([home_router.endpoint().id()])),
        node_id,
    );
    let (mains, mains_router, mains_addr) =
        tiered(&home, &home_router, AvailabilityTier::Mains).await;
    let (other, other_router, other_addr) =
        tiered(&home, &home_router, AvailabilityTier::Mains).await;
    let (phone, phone_router, phone_addr) =
        tiered(&home, &home_router, AvailabilityTier::Phone).await;

    // The node isn't there to be found, until it is.
    let addresses = Arc::new(Mutex::new(vec![
        EndpointAddr::new(node_key.public()),
        mains_addr,
        other_addr,
        phone_addr,
    ]));
    home.set_redial(Duration::from_millis(50), Duration::from_millis(200));
    home.set_handshake_timeout(Duration::from_millis(500));
    let dialler = dialler(&home, &home_router, Arc::clone(&addresses));
    converged(&[&home, &mains, &other]).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        phone.graph().roots().is_empty(),
        "the tier below wasn't dialled"
    );

    let (node_endpoint, node_addr) = bind(&node_key).await;
    addresses.lock()[0] = node_addr;
    let node_router = Router::builder(node_endpoint)
        .accept(ALPN, node.clone())
        .spawn();
    converged(&[&home, &node]).await;

    dialler.abort();
    for router in [
        home_router,
        node_router,
        mains_router,
        other_router,
        phone_router,
    ] {
        router.shutdown().await.unwrap();
    }
}

/// Peers at one tier that can't reach anything higher dial each other, so
/// that a lone tier still syncs.
#[tokio::test]
async fn devices_in_the_same_tier_dial_each_other() {
    let (home, home_router, _) = member(Graph::new()).await;
    edit(&home, "from home");
    home.set_tier(AvailabilityTier::Mains);
    let (other, other_router, other_addr) =
        tiered(&home, &home_router, AvailabilityTier::Mains).await;
    home.set_redial(Duration::from_millis(50), Duration::from_millis(200));
    let dialler = dialler(&home, &home_router, Arc::new(Mutex::new(vec![other_addr])));
    converged(&[&home, &other]).await;

    dialler.abort();
    home_router.shutdown().await.unwrap();
    other_router.shutdown().await.unwrap();
}

/// A device in a tier that isn't there costs the tiers below it one failed
/// attempt, not a wait that grows with it: they are dialled as soon as it fails.
#[tokio::test]
async fn a_tier_that_isnt_there_is_passed_over_quickly() {
    let (home, home_router, _) = member(Graph::new()).await;
    edit(&home, "from home");
    home.set_tier(AvailabilityTier::Phone);
    let gone = absent(&home, AvailabilityTier::Always);
    let (mains, mains_router, mains_addr) =
        tiered(&home, &home_router, AvailabilityTier::Mains).await;
    home.set_redial(Duration::from_millis(50), Duration::from_millis(200));
    home.set_handshake_timeout(Duration::from_millis(500));
    let dialler = dialler(
        &home,
        &home_router,
        Arc::new(Mutex::new(vec![gone, mains_addr])),
    );
    tokio::time::timeout(Duration::from_secs(2), converged(&[&home, &mains]))
        .await
        .expect("the tier below was left waiting");

    dialler.abort();
    home_router.shutdown().await.unwrap();
    mains_router.shutdown().await.unwrap();
}

/// A device below this one's own tier is left to dial in, even when there is
/// nothing above it to dial instead.
#[tokio::test]
async fn devices_below_our_own_tier_are_never_dialled() {
    let (home, home_router, _) = member(Graph::new()).await;
    edit(&home, "from home");
    home.set_tier(AvailabilityTier::Mains);
    let (phone, phone_router, phone_addr) =
        tiered(&home, &home_router, AvailabilityTier::Phone).await;
    home.set_redial(Duration::from_millis(50), Duration::from_millis(200));
    let dialler = dialler(&home, &home_router, Arc::new(Mutex::new(vec![phone_addr])));
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(phone.graph().roots().is_empty(), "the phone was dialled");

    dialler.abort();
    home_router.shutdown().await.unwrap();
    phone_router.shutdown().await.unwrap();
}

/// A device that another says is online is dialled at once, though its tier is
/// held back for the node this device is already connected to.
#[tokio::test]
async fn a_device_seen_online_through_another_is_dialled() {
    let (home, home_router, _) = member(Graph::new()).await;
    edit(&home, "from home");
    home.set_tier(AvailabilityTier::Phone);
    let (node, node_router, node_addr) =
        tiered(&home, &home_router, AvailabilityTier::Always).await;
    let (mains, mains_router, mains_addr) =
        tiered(&home, &home_router, AvailabilityTier::Mains).await;

    home.set_redial(Duration::from_hours(1), Duration::from_hours(1));
    home.set_handshake_timeout(Duration::from_millis(500));
    let dialler = dialler(
        &home,
        &home_router,
        Arc::new(Mutex::new(vec![node_addr.clone(), mains_addr])),
    );
    converged(&[&home, &node]).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        home.connected_devices().len(),
        1,
        "only the node, while it is all that is known to be there"
    );

    // The laptop connects to the node, which tells home.
    let (peer, endpoint) = (mains.clone(), mains_router.endpoint().clone());
    let connection = tokio::spawn(async move { peer.connect(&endpoint, node_addr, None).await });
    eventually("the node to be connected to the laptop", || {
        node.connected_devices().len() == 2
    })
    .await;
    eventually("home to see the laptop", || home.present().len() == 2).await;
    eventually("home to be connected to the laptop", || {
        home.connected_devices().len() == 2
    })
    .await;

    connection.abort();
    dialler.abort();
    for router in [home_router, node_router, mains_router] {
        router.shutdown().await.unwrap();
    }
}

/// Whether `peer` has logged that it couldn't connect to `device`.
fn failed_dial(peer: &Peer, device: &str) -> bool {
    peer.events()
        .iter()
        .any(|e| e.device.as_deref() == Some(device) && e.message.starts_with("couldn't connect"))
}

/// A device that is in the middle of a long wait after a failed dial is dialled
/// when it comes into view, even though a device in a higher tier is linked
/// and would otherwise keep it waiting for its turn.
#[tokio::test]
async fn a_device_seen_during_its_backoff_is_dialled() {
    let (home, home_router, home_addr) = member(Graph::new()).await;
    edit(&home, "from home");
    home.set_tier(AvailabilityTier::Phone);
    let (node, node_router, node_addr) =
        tiered(&home, &home_router, AvailabilityTier::Always).await;

    // The laptop is bound but not accepting yet, so dialling it fails.
    let key = SecretKey::generate();
    let id = key.public().to_string();
    home.allow(&id).unwrap();
    assert!(
        home.graph()
            .record_tier(&id, AvailabilityTier::Mains)
            .unwrap()
    );
    let mains = Peer::new(
        Graph::blank(),
        Allowed::Only(HashSet::from([home_router.endpoint().id()])),
        id.clone(),
    );
    let (mains_endpoint, mains_addr) = bind(&key).await;

    // Neither can be found by home at first, and each failure is followed by
    // an hour's wait.
    home.set_redial(Duration::from_hours(1), Duration::from_hours(1));
    home.set_handshake_timeout(Duration::from_millis(300));
    let dialler = dialler(
        &home,
        &home_router,
        Arc::new(Mutex::new(vec![
            EndpointAddr::new(node_addr.id),
            mains_addr.clone(),
        ])),
    );
    let node_id = node_addr.id.to_string();
    eventually("both first dials to fail", || {
        failed_dial(&home, &node_id) && failed_dial(&home, &id)
    })
    .await;

    // The node dials home, so a higher tier is now linked.
    let (peer, endpoint) = (node.clone(), node_router.endpoint().clone());
    let link = tokio::spawn(async move { peer.connect(&endpoint, home_addr, None).await });
    eventually("home to be connected to the node", || {
        home.connected_devices().len() == 1
    })
    .await;

    // The laptop starts and joins the node, which tells home.
    let mains_router = Router::builder(mains_endpoint)
        .accept(ALPN, mains.clone())
        .spawn();
    let (peer, endpoint) = (mains.clone(), mains_router.endpoint().clone());
    let joined = tokio::spawn(async move { peer.connect(&endpoint, node_addr, None).await });
    eventually("home to be connected to the laptop", || {
        home.connected_devices().len() == 2
    })
    .await;

    joined.abort();
    link.abort();
    dialler.abort();
    for router in [home_router, node_router, mains_router] {
        router.shutdown().await.unwrap();
    }
}

/// Runs the peer's side of each connection until it is told to stop, then
/// closes it, so that a device can be reached and then lose that one link.
#[derive(Debug, Clone)]
struct Brief(Peer, Arc<tokio::sync::Notify>);

impl ProtocolHandler for Brief {
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        let held = connection.clone();
        tokio::select! {
            result = self.0.accept(connection) => drop(result),
            () = self.1.notified() => {}
        }
        held.close(1u32.into(), b"brief");
        Ok(())
    }
}

/// Our own link to a device ending isn't the device coming into view: one that
/// is still live through another device isn't dialled again at once.
#[tokio::test]
async fn a_link_ending_while_the_device_is_live_through_another_is_not_a_sighting() {
    let (home, home_router, _) = member(Graph::new()).await;
    edit(&home, "from home");
    home.set_tier(AvailabilityTier::Phone);
    let (node, node_router, node_addr) = tiered(&home, &home_router, AvailabilityTier::Mains).await;

    let key = SecretKey::generate();
    let id = key.public().to_string();
    home.allow(&id).unwrap();
    assert!(
        home.graph()
            .record_tier(&id, AvailabilityTier::Mains)
            .unwrap()
    );
    let mains = Peer::new(
        Graph::blank(),
        Allowed::Only(HashSet::from([home_router.endpoint().id()])),
        id.clone(),
    );
    let (mains_endpoint, mains_addr) = bind(&key).await;
    let release = Arc::new(tokio::sync::Notify::new());
    let mains_router = Router::builder(mains_endpoint)
        .accept(ALPN, Brief(mains.clone(), Arc::clone(&release)))
        .spawn();

    // Long waits, so that only a sighting can make home dial again.
    home.set_redial(Duration::from_hours(1), Duration::from_hours(1));
    home.set_handshake_timeout(Duration::from_secs(1));
    let dialler = dialler(
        &home,
        &home_router,
        Arc::new(Mutex::new(vec![node_addr.clone(), mains_addr])),
    );
    eventually("home to be linked to both", || {
        home.connected_devices().len() == 2
    })
    .await;
    converged(&[&home, &node]).await;

    // The laptop joins the node while home's link to it lasts, and so is live
    // through the node when that link is closed.
    let (peer, endpoint) = (mains.clone(), mains_router.endpoint().clone());
    let joined = tokio::spawn(async move { peer.connect(&endpoint, node_addr, None).await });
    eventually("the node to be linked to home and the laptop", || {
        node.connected_devices().len() == 2
    })
    .await;
    // Home has heard that the node and the laptop each say they are linked to
    // the other, so the laptop will stay live when its link to home is closed.
    let node_id = node.device().to_owned();
    eventually("home to hear of the laptop's link to the node", || {
        let present = home.present();
        let peers = |device: &str| {
            present
                .iter()
                .find(|r| r.device == device)
                .map_or_default(|r| r.peers.clone())
        };
        peers(&id).contains(&node_id) && peers(&node_id).contains(&id)
    })
    .await;
    release.notify_one();
    eventually("home's link to the laptop to end", || {
        home.connected_devices().len() == 1
    })
    .await;
    tokio::time::sleep(Duration::from_secs(1)).await;

    let dials = home
        .events()
        .iter()
        .filter(|e| e.device.as_deref() == Some(id.as_str()) && e.message == "dialling")
        .count();
    assert_eq!(dials, 1, "the laptop was dialled again at once");

    joined.abort();
    dialler.abort();
    for router in [home_router, node_router, mains_router] {
        router.shutdown().await.unwrap();
    }
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A QUIC Initial packet, well formed but for being encrypted with no key the
/// receiver would derive.
fn unreadable_initial(n: u8) -> Vec<u8> {
    let mut packet = vec![0xc0 | (n & 0x0f), 0, 0, 0, 1];
    packet.push(8);
    packet.extend([n; 8]);
    // No source ID and no token.
    packet.extend([0, 0]);
    let rest = u16::try_from(1200 - packet.len() - 2).unwrap();
    packet.extend((0x4000 | rest).to_be_bytes());
    packet.resize(1200, n.wrapping_mul(37));
    packet
}

#[tokio::test]
async fn an_unreadable_connection_is_ignored_with_its_sender_at_debug() {
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    // Reaches the server's tasks too: the test's runtime has only this thread.
    let _logging = tracing::subscriber::set_default(subscriber);

    let node = Peer::new(Graph::new(), Allowed::Any, id("node"));
    let local = (Ipv4Addr::LOCALHOST, 0).into();
    let server = quiddity_node::serve(&node, key("node"), Some(local))
        .await
        .unwrap();
    let at = server.endpoint().bound_sockets()[0];

    let sender = tokio::net::UdpSocket::bind(local).await.unwrap();
    // QUIC itself drops about three in four, for what their headers seem to
    // hold once the wrong key is taken off.
    for n in 0..64 {
        sender.send_to(&unreadable_initial(n), at).await.unwrap();
    }
    let text = || String::from_utf8(log.0.lock().clone()).unwrap();
    eventually("the packet is ignored", || {
        text().contains("couldn't be decrypted")
    })
    .await;

    let text = text();
    let from = sender.local_addr().unwrap().to_string();
    let ignored: Vec<_> = text
        .lines()
        .filter(|line| line.contains("couldn't be decrypted"))
        .collect();
    assert!(
        ignored
            .iter()
            .all(|line| line.contains("DEBUG") && line.contains(&from)),
        "{text}"
    );
    assert!(!text.contains("WARN"), "{text}");
    server.shutdown().await.unwrap();
}
