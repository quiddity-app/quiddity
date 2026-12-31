//! Starting again from another device's graph, for a graph that is open and that
//! the others have left behind (`quiddity_node::rejoin`).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;

use iroh::{EndpointAddr, EndpointId};
use tracing::warn;

use crate::multicast;
use crate::running::Running;
use crate::session::{Error, Rejoined, Session};

/// How this process was told to use the network, for trying the app without
/// the internet (see `start_network`).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Net {
    /// The address to keep to, with no relays or lookup, if there is one.
    pub local: Option<SocketAddr>,
    /// Where some devices are, for where there is no lookup to find them.
    pub known: HashMap<EndpointId, SocketAddr>,
}

impl Net {
    pub fn from_env() -> Self {
        let read = |name| std::env::var(name).ok();
        Self::read(
            read("QUIDDITY_LOCAL").as_deref(),
            read("QUIDDITY_PEERS").as_deref(),
        )
    }

    fn read(local: Option<&str>, peers: Option<&str>) -> Self {
        Self {
            local: local.and_then(|address| address.parse().ok()),
            known: peers.map_or_else(HashMap::new, |text| {
                quiddity_node::known_addresses(text).unwrap_or_else(|e| {
                    warn!(error = %e, "ignoring QUIDDITY_PEERS");
                    HashMap::new()
                })
            }),
        }
    }
}

/// Takes `old` off the network and has it start again from the graph that the
/// device `from` holds, with a copy of what it was written to `copy`. Returns
/// the session to go on with, which is `old` if it couldn't be done and why. It
/// is left to the caller to put that on the network.
pub async fn rejoin(
    old: Session,
    running: &Running,
    from: EndpointId,
    net: &Net,
    copy: PathBuf,
) -> (Session, Result<Rejoined, Error>) {
    // A device has one endpoint for each graph, and this needs it.
    running.stop_network().await;
    let mut address = EndpointAddr::new(from);
    if let Some(&at) = net.known.get(&from) {
        address = address.with_ip_addr(at);
    }
    // Harmless where there is no lookup to hear.
    multicast::up();
    let result = old.rejoin(address, net.local, copy).await;
    multicast::down();
    match result {
        Ok((session, done)) => (session, Ok(done)),
        Err(e) => {
            warn!(error = %e, "couldn't start again from another device's graph");
            (old, Err(e))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use quiddity_core::Graph;
    use quiddity_node::keyring::Keyring;
    use quiddity_node::{Allowed, Peer};

    use super::*;

    fn local() -> Option<SocketAddr> {
        Some(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
    }

    #[test]
    fn what_cannot_be_read_of_the_network_is_ignored() {
        let id = iroh::SecretKey::generate().public();
        let peers = format!("{id}=127.0.0.1:7701");
        assert_eq!(
            Net::read(Some("127.0.0.1:0"), Some(&peers)),
            Net {
                local: local(),
                known: HashMap::from([(id, "127.0.0.1:7701".parse().unwrap())]),
            }
        );
        assert_eq!(Net::read(Some("nowhere"), Some("nobody")), Net::default());
        assert_eq!(Net::read(None, None), Net::default());
    }

    /// A graph the others have left behind is replaced by theirs, with what it
    /// had that they lacked, its files at hand, and the page's late edits to the
    /// old one refused. When it can't be done, the session goes on.
    #[tokio::test]
    async fn a_session_left_behind_starts_again_and_keeps_its_edits() {
        let tmp = tempfile::tempdir().unwrap();
        let session = Session::open(
            &tmp.path().join("graph"),
            Keyring::new(tmp.path().join("keys")),
        )
        .await
        .unwrap();
        session.keep_blobs().unwrap();
        let hash = session.put_blob(b"kept".to_vec()).await.unwrap();
        let origin = Graph::from_snapshot(&session.snapshot().await.unwrap()).unwrap();
        let key = iroh::SecretKey::generate();
        // Listed, so that the session keeps the history it shares with it.
        session.allow(&key.public().to_string()).unwrap();
        origin
            .import(&session.peer().graph().snapshot().unwrap())
            .unwrap();
        session
            .peer()
            .graph()
            .create_block(None, None, "Not sent")
            .unwrap();
        origin.create_block(None, None, "Theirs").unwrap();
        origin.commit();
        let compacted =
            Graph::from_snapshot(&origin.shallow_snapshot(&origin.version()).unwrap()).unwrap();
        let others = Peer::new(compacted, Allowed::Any, key.public().to_string());
        let server = quiddity_node::serve(&others, key, local()).await.unwrap();
        let (id, at) = (server.endpoint().id(), server.endpoint().bound_sockets()[0]);
        let net = Net {
            local: local(),
            known: HashMap::from([(id, at)]),
        };
        let running = Running::default();

        // The copy has nowhere to go, so nothing is done.
        let taken = tmp.path().join("taken");
        std::fs::write(&taken, "").unwrap();
        let (session, failed) = rejoin(session, &running, id, &net, taken).await;
        assert!(failed.is_err());
        session.save().await.unwrap();

        let copy = tmp.path().join("copy");
        let (renewed, done) = rejoin(session.clone(), &running, id, &net, copy.clone()).await;
        let done = done.unwrap();
        assert_eq!(
            done,
            Rejoined {
                made: 1,
                merged: 0,
                unplaced: 0,
                uncertain: false,
                copy: copy.clone(),
            }
        );
        let names = |graph: &Graph| {
            let mut names: Vec<_> = graph
                .roots()
                .into_iter()
                .map(|b| graph.text(b).unwrap())
                .collect();
            names.sort();
            names
        };
        assert_eq!(names(renewed.peer().graph()), ["Not sent", "Theirs"]);
        assert!(copy.join("entities/Not sent.md").exists());
        assert_eq!(renewed.blob(&hash).await.unwrap(), b"kept");

        assert!(matches!(
            session.save().await,
            Err(Error::Store(quiddity_node::StoreError::Replaced))
        ));
        renewed.save().await.unwrap();
        assert_eq!(
            names(&renewed.store().load_to_read().await.unwrap()),
            ["Not sent", "Theirs"]
        );
        server.shutdown().await.unwrap();
    }
}
