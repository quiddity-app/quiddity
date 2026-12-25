//! The graphs offered to a device that has none, for a person to say which to
//! take: see [`Peer::ask_before_joining`](crate::Peer::ask_before_joining).

use std::collections::{BTreeMap, HashSet};

use quiddity_core::{Graph, GraphId};

/// A graph that another device has sent, to a device that has none and asks
/// before it takes one. What it says is read from the graph itself, so it is
/// what would be taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    /// The device that sent it.
    pub device: String,
    /// The graph's ID, if it has one: one from before graphs had them doesn't.
    pub graph: Option<GraphId>,
    /// How many pages it has.
    pub pages: usize,
    /// What its devices are called, for those that anyone has named.
    pub names: Vec<String>,
}

impl Offer {
    /// Reads what `device` has sent, without keeping it: the updates or
    /// snapshot of a whole graph.
    pub(crate) fn read(device: &str, sent: &[u8]) -> Result<Self, quiddity_sync::Error> {
        let graph = Graph::blank();
        graph.import(sent)?;
        Ok(Self {
            device: device.to_owned(),
            graph: graph.graph_id(),
            pages: graph.roots().len(),
            names: graph.devices().into_iter().filter_map(|d| d.name).collect(),
        })
    }
}

/// Whether a device with no graph takes the first it is sent, or has a person
/// say so first.
#[derive(Debug, Default, PartialEq)]
enum Joining {
    #[default]
    Freely,
    Asking,
}

/// What a person has said of a device's offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Answer {
    None,
    Accepted,
    Declined,
}

#[derive(Debug, Default)]
pub(crate) struct Offers {
    joining: Joining,
    /// What each connection has sent and is waiting to have taken.
    waiting: BTreeMap<u64, Offer>,
    accepted: HashSet<String>,
    declined: HashSet<String>,
}

impl Offers {
    pub(crate) fn ask(&mut self) {
        self.joining = Joining::Asking;
    }

    /// What was said of `device`'s offer. Without asking, all are taken.
    pub(crate) fn answer(&self, device: &str) -> Answer {
        if self.joining == Joining::Freely || self.accepted.contains(device) {
            Answer::Accepted
        } else if self.declined.contains(device) {
            Answer::Declined
        } else {
            Answer::None
        }
    }

    pub(crate) fn add(&mut self, link: u64, offer: Offer) {
        self.waiting.insert(link, offer);
    }

    /// The connection has ended, or what it sent has been dealt with.
    pub(crate) fn remove(&mut self, link: u64) {
        self.waiting.remove(&link);
    }

    pub(crate) fn accept(&mut self, device: &str) {
        self.accepted.insert(device.to_owned());
    }

    pub(crate) fn decline(&mut self, device: &str) {
        self.declined.insert(device.to_owned());
    }

    /// `device` has been let in again, so it is asked about again.
    pub(crate) fn reconsider(&mut self, device: &str) {
        self.declined.remove(device);
    }

    /// The offers waiting, one for each device however often it is connected.
    pub(crate) fn waiting(&self) -> Vec<Offer> {
        let by_device: BTreeMap<&str, &Offer> = self
            .waiting
            .values()
            .map(|offer| (offer.device.as_str(), offer))
            .collect();
        by_device.into_values().cloned().collect()
    }
}
