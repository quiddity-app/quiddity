//! Hearing which devices are on the local network, by mDNS, and telling the
//! [`Peer`]. Only the hearing is here: what to do about a device that is
//! nearby is for [`crate::tiers`] to say.
//!
//! The one mDNS service both looks addresses up and reports what it hears.
//! What it hears of a device while iroh is looking that device up goes to the
//! lookup and not to its subscribers, so the lookup is wrapped too.

use std::collections::HashMap;
use std::time::Duration;

use iroh::address_lookup::{AddressLookup, EndpointData, Error, Item};
use iroh::{Endpoint, EndpointId};
use iroh_mdns_address_lookup::{DiscoveryEvent, MdnsAddressLookup};
use n0_future::boxed::BoxStream;
use n0_future::{Stream, StreamExt};
use tokio::sync::mpsc;
use tokio::time::Instant;
use tracing::warn;

use crate::Peer;

/// How long a device that has gone quiet is still taken to be nearby. mDNS
/// forgets one after a couple of seconds, which a phone's Wi-Fi dozing is
/// enough to cause, and each return would have it dialled again.
const LINGER: Duration = Duration::from_secs(30);

/// What was heard about a device.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Heard {
    Found(EndpointId),
    Lost(EndpointId),
}

/// mDNS as iroh sees it, which also says what it was asked to find and did.
#[derive(Debug)]
struct Tapped<L = MdnsAddressLookup> {
    mdns: L,
    heard: mpsc::UnboundedSender<Heard>,
}

impl<L: AddressLookup> AddressLookup for Tapped<L> {
    fn publish(&self, data: &EndpointData) {
        self.mdns.publish(data);
    }

    fn resolve(&self, id: EndpointId) -> Option<BoxStream<Result<Item, Error>>> {
        let heard = self.heard.clone();
        let found = self.mdns.resolve(id)?.map(move |item| {
            if item.is_ok() {
                // Nobody listening is a peer that is going away.
                let _ = heard.send(Heard::Found(id));
            }
            item
        });
        Some(Box::pin(found))
    }
}

/// Adds mDNS lookup beside the n0 ones, so that devices on the same network
/// are found with no relay or internet, and all are tried at once. It is added
/// after binding, not as part of it: a host that allows no multicast fails to
/// start it, and that must cost the local lookup only, not the endpoint. A
/// `peer` is told which devices are heard.
pub(crate) async fn add_mdns(endpoint: &Endpoint, peer: Option<&Peer>) {
    // First, so that it is done even if mDNS then fails to start.
    let listening = peer.map(|peer| (peer, peer.forget_nearby()));
    let started = MdnsAddressLookup::builder()
        .build(endpoint.id())
        .map_err(|e| e.to_string())
        .and_then(|mdns| {
            let lookup = endpoint.address_lookup().map_err(|e| e.to_string())?;
            Ok((mdns, lookup))
        });
    let (mdns, lookup) = match started {
        Ok(started) => started,
        Err(error) => {
            warn!(%error, "no local network lookup: devices are found through n0 only");
            return;
        }
    };
    let Some((peer, session)) = listening else {
        lookup.add(mdns);
        return;
    };
    let (heard, hearing) = mpsc::unbounded_channel();
    let events = mdns.subscribe().await;
    // Ends when the endpoint drops the lookup, and with it the service.
    tokio::spawn(listen(events, heard.clone()));
    peer.expect_nearby();
    tokio::spawn(tell(hearing, peer.clone(), session));
    lookup.add(Tapped { mdns, heard });
}

/// Passes on what mDNS tells its subscribers.
async fn listen(
    mut events: impl Stream<Item = DiscoveryEvent> + Unpin,
    heard: mpsc::UnboundedSender<Heard>,
) {
    while let Some(event) = events.next().await {
        let event = match event {
            DiscoveryEvent::Discovered { endpoint_info, .. } => {
                Heard::Found(endpoint_info.endpoint_id)
            }
            DiscoveryEvent::Expired { endpoint_id } => Heard::Lost(endpoint_id),
            _ => continue,
        };
        if heard.send(event).is_err() {
            return;
        }
    }
}

/// Tells `peer` what is heard, holding back the loss of a device for
/// [`LINGER`], in case it is heard again.
async fn tell(mut hearing: mpsc::UnboundedReceiver<Heard>, peer: Peer, session: u64) {
    let mut leaving: HashMap<EndpointId, Instant> = HashMap::new();
    loop {
        let next = leaving.values().min().copied();
        tokio::select! {
            heard = hearing.recv() => match heard {
                Some(Heard::Found(id)) => {
                    leaving.remove(&id);
                    peer.find(session, id);
                }
                Some(Heard::Lost(id)) => {
                    leaving.insert(id, Instant::now() + LINGER);
                }
                None => return,
            },
            () = async {
                match next {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            } => {
                let now = Instant::now();
                leaving.retain(|&id, &mut at| {
                    let stays = at > now;
                    if !stays {
                        peer.lose(session, id);
                    }
                    stays
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use iroh::address_lookup::EndpointInfo;
    use iroh::{SecretKey, TransportAddr};
    use parking_lot::Mutex;
    use quiddity_core::Graph;

    use super::*;
    use crate::Allowed;

    /// Lets the task take what it has been sent.
    async fn drain() {
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
    }

    /// An address lookup that keeps what is published, and finds a device
    /// once, or fails to.
    #[derive(Debug, Default)]
    struct Fake {
        published: Mutex<Vec<EndpointData>>,
        fails: Option<EndpointId>,
    }

    impl AddressLookup for &'static Fake {
        fn publish(&self, data: &EndpointData) {
            self.published.lock().push(data.clone());
        }

        fn resolve(&self, id: EndpointId) -> Option<BoxStream<Result<Item, Error>>> {
            let item = if self.fails == Some(id) {
                Err(Error::from_err("fake", std::io::Error::other("not here")))
            } else {
                let info = EndpointInfo::from_parts(id, EndpointData::default());
                Ok(Item::new(info, "fake", None))
            };
            Some(Box::pin(n0_future::stream::once(item)))
        }
    }

    #[tokio::test]
    async fn what_iroh_looks_up_and_finds_is_heard() {
        let id = SecretKey::generate().public();
        let missing = SecretKey::generate().public();
        let fake: &'static Fake = Box::leak(Box::new(Fake {
            fails: Some(missing),
            ..Fake::default()
        }));
        let (heard, mut hearing) = mpsc::unbounded_channel();
        let tapped = Tapped { mdns: fake, heard };
        let address = TransportAddr::Ip(([192, 168, 1, 8], 7).into());
        let data = EndpointData::from_iter([address]);
        tapped.publish(&data);
        assert_eq!(*fake.published.lock(), [data]);

        let found = tapped.resolve(missing).unwrap().next().await;
        assert!(found.is_some_and(|item| item.is_err()));
        let found = tapped.resolve(id).unwrap().next().await;
        assert!(found.is_some_and(|item| item.is_ok()));
        assert_eq!(
            hearing.try_recv(),
            Ok(Heard::Found(id)),
            "only what was found"
        );
    }

    #[tokio::test]
    async fn what_mdns_tells_its_subscribers_is_heard() {
        let id = SecretKey::generate().public();
        let events = n0_future::stream::iter([
            DiscoveryEvent::Discovered {
                endpoint_info: EndpointInfo::from_parts(id, EndpointData::default()),
                last_updated: None,
            },
            DiscoveryEvent::Expired { endpoint_id: id },
        ]);
        let (heard, mut hearing) = mpsc::unbounded_channel();
        listen(events, heard).await;
        assert_eq!(hearing.recv().await, Some(Heard::Found(id)));
        assert_eq!(hearing.recv().await, Some(Heard::Lost(id)));
        assert_eq!(hearing.recv().await, None);
    }

    /// A peer served again starts with nobody nearby, and what the endpoint
    /// before it had yet to report lost doesn't count.
    #[tokio::test]
    async fn a_new_listener_starts_afresh() {
        let peer = Peer::new(Graph::new(), Allowed::Only(HashSet::new()), "me");
        let id = SecretKey::generate().public();
        let nearby = || peer.is_nearby(&id.to_string());
        peer.found_nearby(id);
        let local = std::net::SocketAddr::from(([127, 0, 0, 1], 0));
        let endpoint = crate::bind(SecretKey::generate(), Some(local))
            .await
            .unwrap();

        add_mdns(&endpoint, Some(&peer)).await;
        assert!(!nearby(), "forgotten");
        let earlier = peer.forget_nearby();
        let now = peer.forget_nearby();
        peer.found_nearby(id);
        peer.lose(earlier, id);
        assert!(nearby(), "said by a listener that has been replaced");
        peer.lose(now, id);
        assert!(!nearby());

        let (heard, hearing) = mpsc::unbounded_channel();
        tokio::spawn(tell(hearing, peer.clone(), earlier));
        heard.send(Heard::Found(id)).unwrap();
        drain().await;
        assert!(!nearby(), "heard by a listener that has been replaced");
        endpoint.close().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_device_is_lost_only_once_it_has_stayed_quiet() {
        let peer = Peer::new(Graph::new(), Allowed::Only(HashSet::new()), "me");
        let (heard, hearing) = mpsc::unbounded_channel();
        let task = tokio::spawn(tell(hearing, peer.clone(), 0));
        let id = SecretKey::generate().public();
        let other = SecretKey::generate().public();
        let nearby = |id: EndpointId| peer.is_nearby(&id.to_string());
        let send = |event| heard.send(event).unwrap();

        send(Heard::Found(id));
        send(Heard::Found(other));
        send(Heard::Lost(id));
        drain().await;
        assert!(nearby(id), "kept for a while");

        tokio::time::sleep(LINGER / 2).await;
        send(Heard::Found(id));
        tokio::time::sleep(LINGER).await;
        assert!(nearby(id), "heard again in time");

        send(Heard::Lost(id));
        drain().await;
        tokio::time::sleep(LINGER / 2).await;
        send(Heard::Lost(other));
        tokio::time::sleep(LINGER / 2 + Duration::from_millis(1)).await;
        assert!(!nearby(id), "quiet for long enough");
        assert!(nearby(other), "each has its own time");
        tokio::time::sleep(LINGER / 2).await;
        assert!(!nearby(other));

        drop(heard);
        task.await.unwrap();
    }
}
