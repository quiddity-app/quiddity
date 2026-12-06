//! Folding [History](../../docs/History.md)'s commits away once they are old
//! enough and every device still being waited for has them.
//!
//! The rules are `quiddity_core::tidy`. What is here is what only a device
//! can say: how long ago it first saw each commit, by its own monotonic clock,
//! and which commits every device still being waited for has stored. That is
//! the rule compaction uses: a device is let go when it is too far behind, not
//! when it has been quiet. The ages are kept in
//! memory, so a restart starts them again, which only delays folding: a commit
//! never becomes less ready as time passes.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use jiff::SignedDuration;
use quiddity_core::{Commit, CommitKey, Error, Graph, Rules, Version, tidy};
use tokio::time::Instant;

use crate::store::evict_beyond;

/// Folds away a device's old commits.
#[derive(Debug)]
pub(crate) struct Tidier {
    start: Instant,
    /// When, on the monotonic clock, each commit still in history was first
    /// seen here.
    first_seen: Mutex<BTreeMap<CommitKey, Duration>>,
}

impl Tidier {
    pub(crate) fn new() -> Self {
        Self {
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
    pub(crate) fn tidy(&self, graph: &Graph, device: &str) -> Result<usize, Error> {
        self.tidy_at(graph, device, self.elapsed(), &Rules::default())
    }

    /// The commits tidying has had its full say on: every active device has
    /// stored them, and they are as old as the longest rule, so the ones that
    /// are still in history are the ones that stay for a while, and worth
    /// writing down.
    pub(crate) fn settled(&self, graph: &Graph, device: &str, at: Duration) -> Vec<CommitKey> {
        let (_, ages) = self.ages(graph, device, at);
        let limit = Rules::default().session;
        ages.into_iter()
            .filter(|(_, age)| *age >= limit)
            .map(|(key, _)| key)
            .collect()
    }

    /// How long until the first commit that has no content and is not yet
    /// settled does settle (see `settled`), if every device still waited for
    /// has stored one. Nothing else settles with time alone: a commit one of
    /// them lacks settles only once it has stored it, which is a change.
    pub(crate) fn settles_in(&self, graph: &Graph, device: &str, at: Duration) -> Option<Duration> {
        let (commits, ages) = self.ages(graph, device, at);
        let limit = Rules::default().session;
        commits
            .iter()
            .filter(|c| c.content.is_none())
            .filter_map(|c| ages.get(&c.key))
            .filter(|age| **age < limit)
            .filter_map(|age| Duration::try_from(limit - *age).ok())
            .min()
    }

    /// The commits in history, and for each that every device still being
    /// waited for has stored, how long ago this device first saw it.
    fn ages(
        &self,
        graph: &Graph,
        device: &str,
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

        let stored: Vec<Version> = graph.waited_for(evict_beyond(graph), device);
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
        device: &str,
        at: Duration,
        rules: &Rules,
    ) -> Result<usize, Error> {
        let (commits, ages) = self.ages(graph, device, at);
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
    use jiff::Timestamp;
    use quiddity_core::{NodeId, Session, Settings};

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
        tidier.tidy_at(graph, "me", at, &Rules::default()).unwrap()
    }

    /// The earlier of two commits in a run goes once it is as old as the rule
    /// says, counting from when this device first saw it.
    #[test]
    fn a_commit_is_folded_once_it_is_old_enough() {
        let (graph, keys) = run_of_two_stored(Graph::version);
        assert_eq!(keys.len(), 2);
        assert_eq!(graph.commits().len(), 3);
        let tidier = Tidier::new();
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
        let tidier = Tidier::new();
        assert_eq!(tidy_after(&tidier, &graph, HOUR * 5), 0);
        assert_eq!(
            tidy_after(&tidier, &graph, Duration::from_secs(6 * 3600 - 1)),
            0
        );
        assert_eq!(tidy_after(&tidier, &graph, HOUR * 6), 1);
    }

    /// A commit a device being waited for hasn't stored yet stays, however old.
    #[test]
    fn a_commit_an_active_device_lacks_is_kept() {
        let (graph, _) = run_of_two_stored(|_| Version::default());
        let tidier = Tidier::new();
        assert_eq!(tidy_after(&tidier, &graph, Duration::ZERO), 0);
        assert_eq!(tidy_after(&tidier, &graph, HOUR * 48), 0);
        assert_eq!(graph.commits().len(), 3);
    }

    /// However long a device has been silent, it holds commits back while it
    /// is within the budget.
    #[test]
    fn a_silent_device_holds_commits_back_however_long() {
        let (graph, _) = run_of_two_stored(Graph::version);
        let silent = Timestamp::now() - SignedDuration::from_hours(24 * 400);
        graph
            .vouch_for("gone", &Version::default(), silent)
            .unwrap();
        let tidier = Tidier::new();
        assert_eq!(tidy_after(&tidier, &graph, HOUR * 48), 0);
        assert_eq!(graph.commits().len(), 3);
    }

    /// One that is further behind than the graph's budget lets go.
    #[test]
    fn a_device_too_far_behind_does_not_hold_commits_back() {
        let (graph, _) = run_of_two();
        graph
            .apply_settings(&Settings {
                evict_beyond: Some(20),
                ..Settings::default()
            })
            .unwrap();
        let now = Timestamp::now();
        graph.vouch_for("them", &graph.version(), now).unwrap();
        graph.vouch_for("gone", &Version::default(), now).unwrap();
        let tidier = Tidier::new();
        assert_eq!(tidy_after(&tidier, &graph, Duration::ZERO), 0);
        assert_eq!(tidy_after(&tidier, &graph, HOUR), 1);
    }

    /// With no device listed, nobody can say who has what, so nothing goes.
    #[test]
    fn nothing_is_folded_with_no_devices_listed() {
        let (graph, _) = run_of_two();
        let tidier = Tidier::new();
        assert!(graph.devices().is_empty());
        assert_eq!(tidy_after(&tidier, &graph, Duration::ZERO), 0);
        assert_eq!(tidy_after(&tidier, &graph, HOUR * 48), 0);
        assert_eq!(graph.commits().len(), 3);
    }

    /// What has settled is what every device being waited for has stored and that has
    /// been seen for as long as the longest rule.
    #[test]
    fn a_commit_settles_when_everyone_has_it_and_it_is_a_day_old() {
        let day = Duration::from_hours(24);
        let (graph, _) = run_of_two_stored(Graph::version);
        let tidier = Tidier::new();
        assert!(tidier.settled(&graph, "me", Duration::ZERO).is_empty());
        assert!(
            tidier
                .settled(&graph, "me", Duration::from_secs(86_399))
                .is_empty()
        );
        assert_eq!(tidier.settled(&graph, "me", day).len(), 3);

        let (lacking, _) = run_of_two_stored(|_| Version::default());
        let tidier = Tidier::new();
        assert!(tidier.settled(&lacking, "me", Duration::ZERO).is_empty());
        assert!(tidier.settled(&lacking, "me", day * 2).is_empty());
    }

    /// Until a commit settles, the time left is what the longest rule asks
    /// less the time it has been seen for, and nothing is due once it has
    /// settled, or if a device still waited for lacks it.
    #[test]
    fn the_time_until_a_commit_settles_counts_down() {
        let day = Duration::from_hours(24);
        let (graph, _) = run_of_two_stored(Graph::version);
        let tidier = Tidier::new();
        assert_eq!(tidier.settles_in(&graph, "me", Duration::ZERO), Some(day));
        assert_eq!(
            tidier.settles_in(&graph, "me", HOUR),
            Some(Duration::from_hours(23)),
            "counted from the first sight"
        );
        assert_eq!(tidier.settles_in(&graph, "me", day), None);

        let (lacking, _) = run_of_two_stored(|_| Version::default());
        let tidier = Tidier::new();
        assert_eq!(tidier.settles_in(&lacking, "me", Duration::ZERO), None);
    }
}
