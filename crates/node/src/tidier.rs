//! Folding [History](../../docs/History.md)'s commits away once they are old
//! enough and every device that is active has them.
//!
//! The rules are `quiddity_core::tidy`. What is here is what only a device
//! can say: how long ago it first saw each commit, by its own monotonic clock,
//! and which commits every active device has stored. The ages are kept in
//! memory, so a restart starts them again, which only delays folding: a commit
//! never becomes less ready as time passes.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use jiff::{SignedDuration, Timestamp};
use quiddity_core::{Commit, CommitKey, Error, Graph, Rules, tidy};

use crate::store::{ACTIVE, evict_beyond};

/// Folds away a device's old commits.
#[derive(Debug)]
pub(crate) struct Tidier {
    start: Instant,
    /// When, on the monotonic clock, each commit still in history was first
    /// seen here.
    first_seen: Mutex<BTreeMap<CommitKey, Duration>>,
    /// This device, whose horizons measure how far behind the others are, as
    /// they do when it compacts.
    device: String,
}

impl Tidier {
    pub(crate) fn new(device: &str) -> Self {
        Self {
            device: device.to_owned(),
            start: Instant::now(),
            first_seen: Mutex::new(BTreeMap::new()),
        }
    }

    /// How long this device has been going, on the clock the ages are on.
    pub(crate) fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }

    /// Folds the commits the rules allow, and returns how many were newly
    /// folded.
    pub(crate) fn tidy(&self, graph: &Graph, now: Timestamp) -> Result<usize, Error> {
        self.tidy_at(graph, now, self.elapsed(), &Rules::default())
    }

    /// The commits tidying has had its full say on: every device that holds
    /// compaction back has stored them, and they are as old as the longest rule, so the ones that
    /// are still in history are the ones that stay for a while, and worth
    /// writing down.
    pub(crate) fn settled(&self, graph: &Graph, now: Timestamp, at: Duration) -> Vec<CommitKey> {
        let (_, ages) = self.ages(graph, now, at);
        let limit = Rules::default().session;
        ages.into_iter()
            .filter(|(_, age)| *age >= limit)
            .map(|(key, _)| key)
            .collect()
    }

    /// The commits in history, and for each that every device holding compaction back has
    /// stored, how long ago this device first saw it.
    fn ages(
        &self,
        graph: &Graph,
        now: Timestamp,
        at: Duration,
    ) -> (Vec<Commit>, HashMap<CommitKey, SignedDuration>) {
        let commits = graph.commits();
        let mut first_seen = self
            .first_seen
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // Only what is still in history is remembered.
        let mut seen = BTreeMap::new();
        for commit in &commits {
            seen.insert(
                commit.key,
                first_seen.get(&commit.key).copied().unwrap_or(at),
            );
        }
        *first_seen = seen;

        // The devices compaction waits for, by its budget: one it lets go of
        // mustn't hold up settling either, or the commits it lacks would never
        // be written and compaction would stop at them.
        let stored = graph.stored_by_holders(now, ACTIVE, evict_beyond(graph), &self.device);
        // With no device listed there is no one to say who has seen what.
        let ages = commits
            .iter()
            .filter(|c| !stored.is_empty() && stored.iter().all(|s| s.includes(&c.version)))
            .map(|c| {
                let age = at.saturating_sub(first_seen[&c.key]);
                (
                    c.key,
                    SignedDuration::try_from(age).unwrap_or(SignedDuration::MAX),
                )
            })
            .collect();
        (commits, ages)
    }

    fn tidy_at(
        &self,
        graph: &Graph,
        now: Timestamp,
        at: Duration,
        rules: &Rules,
    ) -> Result<usize, Error> {
        let (commits, ages) = self.ages(graph, now, at);
        let lane = |node| {
            graph
                .device_of(node)
                .unwrap_or_else(|| format!("node {}", node.get()))
        };
        let fold = tidy(&commits, lane, |key| ages.get(&key).copied(), rules);
        graph.fold_commits(&fold)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quiddity_core::{NodeId, Session, Version};

    const HOUR: Duration = Duration::from_hours(1);

    /// Edits `block` and records the commit of it.
    fn edit(graph: &Graph, block: quiddity_core::BlockId, text: &str) -> CommitKey {
        graph.set_text(block, text).unwrap();
        graph.commit();
        let cut = graph
            .cut_commits(graph.node_id(), Session::Continues, Timestamp::now())
            .unwrap();
        assert_eq!(cut.len(), 1);
        graph.record_commit(&cut[0]).unwrap();
        cut[0].key
    }

    /// A graph with a block and two commits in a row on its entity, by one
    /// device, and no device listed.
    fn run_of_two() -> (Graph, Vec<CommitKey>) {
        let graph = Graph::new_as(NodeId::new(1));
        let block = graph.create_block(None, None, "one").unwrap();
        graph.commit();
        // What came before the block, which no entity owns, is the first cut.
        for commit in graph
            .cut_commits(graph.node_id(), Session::Begins, Timestamp::now())
            .unwrap()
        {
            graph.record_commit(&commit).unwrap();
        }
        let keys = vec![edit(&graph, block, "two"), edit(&graph, block, "three")];
        (graph, keys)
    }

    /// [`run_of_two`], and a device listed that has stored `stored` of it.
    fn run_of_two_stored(stored: impl Fn(&Graph) -> Version) -> (Graph, Vec<CommitKey>) {
        let (graph, keys) = run_of_two();
        graph
            .vouch_for("them", &stored(&graph), Timestamp::now())
            .unwrap();
        (graph, keys)
    }

    fn tidy_after(tidier: &Tidier, graph: &Graph, at: Duration) -> usize {
        tidier
            .tidy_at(graph, Timestamp::now(), at, &Rules::default())
            .unwrap()
    }

    /// The earlier of two commits in a run goes once it is as old as the rule
    /// says, counting from when this device first saw it.
    #[test]
    fn a_commit_is_folded_once_it_is_old_enough() {
        let (graph, keys) = run_of_two_stored(Graph::version);
        assert_eq!(keys.len(), 2);
        assert_eq!(graph.commits().len(), 3);
        let tidier = Tidier::new("me");
        assert_eq!(tidy_after(&tidier, &graph, Duration::ZERO), 0);
        assert_eq!(tidy_after(&tidier, &graph, Duration::from_secs(3599)), 0);
        assert_eq!(tidy_after(&tidier, &graph, HOUR), 1);
        let left: Vec<_> = graph.commits().into_iter().map(|c| c.key).collect();
        assert!(!left.contains(&keys[0]));
        assert!(left.contains(&keys[1]));
        // Settled: a second go folds nothing.
        assert_eq!(tidy_after(&tidier, &graph, HOUR * 2), 0);
    }

    /// Ages are counted from the first sight, not from the start of the
    /// process: a commit that turns up late isn't old for having been waited
    /// for.
    #[test]
    fn age_is_counted_from_when_the_commit_was_first_seen() {
        let (graph, _) = run_of_two_stored(Graph::version);
        let tidier = Tidier::new("me");
        assert_eq!(tidy_after(&tidier, &graph, HOUR * 5), 0);
        assert_eq!(
            tidy_after(&tidier, &graph, Duration::from_secs(6 * 3600 - 1)),
            0
        );
        assert_eq!(tidy_after(&tidier, &graph, HOUR * 6), 1);
    }

    /// A commit an active device hasn't stored yet stays, however old.
    #[test]
    fn a_commit_an_active_device_lacks_is_kept() {
        let (graph, _) = run_of_two_stored(|_| Version::default());
        let tidier = Tidier::new("me");
        assert_eq!(tidy_after(&tidier, &graph, Duration::ZERO), 0);
        assert_eq!(tidy_after(&tidier, &graph, HOUR * 48), 0);
        assert_eq!(graph.commits().len(), 3);
    }

    /// One that has been silent for longer than a device is counted active
    /// doesn't hold anything back.
    #[test]
    fn a_silent_device_does_not_hold_commits_back() {
        let (graph, _) = run_of_two_stored(Graph::version);
        let silent = Timestamp::now() - ACTIVE - SignedDuration::from_hours(1);
        graph
            .vouch_for("gone", &Version::default(), silent)
            .unwrap();
        let tidier = Tidier::new("me");
        assert_eq!(tidy_after(&tidier, &graph, Duration::ZERO), 0);
        assert_eq!(tidy_after(&tidier, &graph, HOUR), 1);
    }

    /// With no device listed, nobody can say who has what, so nothing goes.
    #[test]
    fn nothing_is_folded_with_no_devices_listed() {
        let (graph, _) = run_of_two();
        let tidier = Tidier::new("me");
        assert!(graph.devices().is_empty());
        assert_eq!(tidy_after(&tidier, &graph, Duration::ZERO), 0);
        assert_eq!(tidy_after(&tidier, &graph, HOUR * 48), 0);
        assert_eq!(graph.commits().len(), 3);
    }

    /// What has settled is what every active device has stored and that has
    /// been seen for as long as the longest rule.
    #[test]
    fn a_commit_settles_when_everyone_has_it_and_it_is_a_day_old() {
        let day = Duration::from_hours(24);
        let (graph, _) = run_of_two_stored(Graph::version);
        let tidier = Tidier::new("me");
        let now = Timestamp::now();
        assert!(tidier.settled(&graph, now, Duration::ZERO).is_empty());
        assert!(
            tidier
                .settled(&graph, now, Duration::from_secs(86_399))
                .is_empty()
        );
        assert_eq!(tidier.settled(&graph, now, day).len(), 3);

        let (lacking, _) = run_of_two_stored(|_| Version::default());
        let tidier = Tidier::new("me");
        assert!(tidier.settled(&lacking, now, Duration::ZERO).is_empty());
        assert!(tidier.settled(&lacking, now, day * 2).is_empty());
    }

    /// A device that compaction lets go of for being too far behind doesn't
    /// hold up settling, or the commits it lacks would stay unwritten and
    /// hold compaction back after all.
    #[test]
    fn a_device_let_go_of_for_being_behind_does_not_hold_up_settling() {
        let day = Duration::from_hours(24);
        let now = Timestamp::now();
        let (graph, _) = run_of_two_stored(Graph::version);
        graph.vouch_for("far", &Version::default(), now).unwrap();
        // Seen at the start, so that a day on is a day old.
        let waits = Tidier::new("me");
        assert!(waits.settled(&graph, now, Duration::ZERO).is_empty());
        assert!(waits.settled(&graph, now, day).is_empty());

        // Everyone but `far` is within the budget, and `far` is not.
        let budget = 30;
        graph
            .apply_settings(&quiddity_core::Settings {
                evict_beyond: Some(budget),
                ..Default::default()
            })
            .unwrap();
        for device in graph.devices() {
            let behind = graph.changes_beyond_version(&device.stored);
            assert_eq!(behind <= u64::from(budget), device.id != "far");
        }
        let tidier = Tidier::new("me");
        assert!(tidier.settled(&graph, now, Duration::ZERO).is_empty());
        assert_eq!(tidier.settled(&graph, now, day).len(), 3);
    }
}
