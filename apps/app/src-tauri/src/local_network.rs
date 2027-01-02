//! Whether the app may use the local network, and the endpoints waiting until
//! it may. Android 17 refuses it until the user allows it
//! (`plugins/connectivity`), and looking there meanwhile only fails, several
//! times a second, so an endpoint is bound without mDNS and given it once the
//! answer is yes. Every other system says yes from the start.
//!
//! An answer of no after a yes needs nothing: Android ends the process when a
//! permission is taken away.

use iroh::Endpoint;
use parking_lot::Mutex;
use quiddity_node::{LocalLookup, Peer, look_on_local_network};

use crate::multicast;

/// What the system says of the local network.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Access {
    Allowed,
    Refused,
}

impl From<bool> for Access {
    fn from(allowed: bool) -> Self {
        if allowed {
            Self::Allowed
        } else {
            Self::Refused
        }
    }
}

/// The endpoints on the network, each with whether it is looking on the local
/// one. Generic so that the rules are tested without endpoints.
#[derive(Debug)]
struct Endpoints<E> {
    access: Access,
    next: u64,
    up: Vec<(u64, E, LocalLookup)>,
}

impl<E> Endpoints<E> {
    const fn new(access: Access) -> Self {
        Self {
            access,
            next: 0,
            up: Vec::new(),
        }
    }

    fn lookup(&self) -> LocalLookup {
        match self.access {
            Access::Allowed => LocalLookup::Used,
            Access::Refused => LocalLookup::Left,
        }
    }

    /// Takes in an endpoint bound with `lookup`, and brings it up to date.
    /// Returns what to give [`Endpoints::down`], and how many more endpoints
    /// are looking for it, each of which needs the multicast lock.
    fn up(&mut self, endpoint: E, lookup: LocalLookup, start: impl Fn(&E)) -> (u64, usize) {
        let id = self.next;
        self.next += 1;
        self.up.push((id, endpoint, lookup));
        let looking = usize::from(lookup == LocalLookup::Used);
        (id, looking + self.start_waiting(start))
    }

    /// Returns whether the one that went was looking.
    fn down(&mut self, id: u64) -> bool {
        self.up
            .iter()
            .position(|(other, ..)| *other == id)
            .is_some_and(|at| self.up.remove(at).2 == LocalLookup::Used)
    }

    /// Returns how many endpoints started looking. A yes stands for as long as
    /// the process does: taking the permission away ends it, so a no that
    /// comes after one was read before it.
    fn set(&mut self, access: Access, start: impl Fn(&E)) -> usize {
        if access == Access::Allowed {
            self.access = access;
        }
        self.start_waiting(start)
    }

    fn start_waiting(&mut self, start: impl Fn(&E)) -> usize {
        if self.access == Access::Refused {
            return 0;
        }
        let mut started = 0;
        for (_, endpoint, lookup) in &mut self.up {
            if *lookup == LocalLookup::Left {
                start(endpoint);
                *lookup = LocalLookup::Used;
                started += 1;
            }
        }
        started
    }
}

/// Android says no until it has been asked.
static ENDPOINTS: Mutex<Endpoints<(Endpoint, Peer)>> =
    Mutex::new(Endpoints::new(if cfg!(target_os = "android") {
        Access::Refused
    } else {
        Access::Allowed
    }));

/// Starts one that was left looking.
fn look((endpoint, peer): &(Endpoint, Peer)) {
    look_on_local_network(endpoint, peer);
}

/// What to bind an endpoint with, as things stand.
pub fn lookup() -> LocalLookup {
    ENDPOINTS.lock().lookup()
}

/// An endpoint bound with `lookup` is on the network, serving `peer`.
pub fn up(endpoint: Endpoint, peer: Peer, lookup: LocalLookup) -> u64 {
    // The lock is told while this is held, so that it hears in order.
    let mut endpoints = ENDPOINTS.lock();
    let (id, looking) = endpoints.up((endpoint, peer), lookup, look);
    (0..looking).for_each(|_| multicast::up());
    id
}

/// The endpoint that [`up`] gave `id` is going.
pub fn down(id: u64) {
    let mut endpoints = ENDPOINTS.lock();
    if endpoints.down(id) {
        multicast::down();
    }
}

/// What the system now says. Returns whether any endpoint started looking.
/// Call it on a Tokio runtime.
#[cfg_attr(
    not(target_os = "android"),
    allow(
        dead_code,
        reason = "only the tests compile this elsewhere, to check it builds"
    )
)]
pub fn set(access: Access) -> bool {
    let mut endpoints = ENDPOINTS.lock();
    let looking = endpoints.set(access, look);
    (0..looking).for_each(|_| multicast::up());
    looking > 0
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashSet;

    use quiddity_node::Allowed;

    use super::*;

    #[test]
    fn a_refused_endpoint_starts_looking_once_when_allowed() {
        let started = RefCell::new(Vec::new());
        let start = |name: &&'static str| started.borrow_mut().push(*name);
        let mut endpoints: Endpoints<&'static str> = Endpoints::new(Access::Refused);
        assert_eq!(endpoints.lookup(), LocalLookup::Left);
        let (gone, looking) = endpoints.up("gone", LocalLookup::Left, start);
        assert_eq!(looking, 0);
        let (kept, _) = endpoints.up("kept", LocalLookup::Left, start);
        assert!(!endpoints.down(gone), "it wasn't looking");
        assert_eq!(endpoints.set(Access::Refused, start), 0);
        assert!(started.borrow().is_empty());
        assert_eq!(endpoints.set(Access::Allowed, start), 1);
        assert_eq!(endpoints.set(Access::Allowed, start), 0, "only once");
        // A report read before the yes, and only now arriving.
        assert_eq!(endpoints.set(Access::Refused, start), 0);
        assert_eq!(endpoints.lookup(), LocalLookup::Used);
        assert_eq!(*started.borrow(), ["kept"]);
        assert!(endpoints.down(kept));
        assert!(!endpoints.down(kept), "once");
    }

    /// The process's own, off Android, where the answer is yes from the start:
    /// an endpoint is counted for the multicast lock while it is up.
    #[tokio::test]
    async fn an_endpoint_is_taken_in_and_let_go() {
        let _alone = multicast::TESTING.lock().await;
        let key = iroh::SecretKey::generate();
        let local = std::net::SocketAddr::from(([127, 0, 0, 1], 0));
        let endpoint = quiddity_node::bind(key, Some(local)).await.unwrap();
        assert_eq!(lookup(), LocalLookup::Used);
        let graph = quiddity_core::Graph::new();
        let peer = Peer::new(graph, Allowed::Only(HashSet::new()), "me");
        let id = up(endpoint.clone(), peer, LocalLookup::Used);
        assert!(!set(Access::Allowed), "none was waiting");
        down(id);
        down(id);
        endpoint.close().await;
    }

    #[test]
    fn one_bound_while_the_answer_changed_is_brought_up_to_date() {
        let started = RefCell::new(0);
        let start = |(): &()| *started.borrow_mut() += 1;
        let mut endpoints = Endpoints::new(Access::Allowed);
        assert_eq!(endpoints.up((), LocalLookup::Used, start).1, 1);
        assert_eq!(*started.borrow(), 0, "it looks already");
        assert_eq!(endpoints.up((), LocalLookup::Left, start).1, 1);
        assert_eq!(*started.borrow(), 1);
    }
}
