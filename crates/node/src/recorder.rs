//! Writing [History](../../docs/History.md)'s commits: the shell cuts them
//! from the op log and records them, since the editor has no clock or device
//! ID to do it with.
//!
//! The cutting is `Graph::cut_commits`. What is here is what only a device
//! can say: which node IDs are its own, and where a session begins.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use quiddity_core::{Error, Graph, NodeId, Session, Version};

/// A session ends after this long with nothing recorded.
const GAP: Duration = Duration::from_mins(30);
/// A session ends this long after it began, however busy it was.
const LENGTH: Duration = Duration::from_hours(2);

/// When the current session began and when it last recorded something, as
/// times on the process's monotonic clock. A device is only ever compared
/// with itself, so another device's clock doesn't matter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Marks {
    began: Duration,
    last: Duration,
}

/// Whether a commit made at `now` begins a session.
fn session_at(marks: Option<Marks>, now: Duration) -> Session {
    match marks {
        Some(m) if now.saturating_sub(m.last) < GAP && now.saturating_sub(m.began) < LENGTH => {
            Session::Continues
        }
        _ => Session::Begins,
    }
}

/// The nodes that edited between `before` and `after`: the authors of
/// updates just imported, which are the UI's when it sent them.
#[must_use]
pub fn new_authors(before: &Version, after: &Version) -> Vec<NodeId> {
    after
        .nodes()
        .into_iter()
        .filter(|&n| after.count_of(n) > before.count_of(n))
        .collect()
}

/// Cuts and records a device's commits, and keeps its sessions.
#[derive(Debug)]
pub(crate) struct Recorder {
    start: Instant,
    marks: Mutex<Option<Marks>>,
    /// How many of each node's changes have been cut into commits, or passed
    /// over as needing none. Only kept while the process runs, so the first
    /// cut after a launch looks at everything that has no record.
    examined: Mutex<HashMap<NodeId, u64>>,
}

impl Recorder {
    pub(crate) fn new() -> Self {
        Self {
            start: Instant::now(),
            marks: Mutex::new(None),
            examined: Mutex::new(HashMap::new()),
        }
    }

    /// Claims `nodes` for `device` and records the commits of each, if the
    /// graph has begun. Returns how many were recorded.
    pub(crate) fn record(
        &self,
        graph: &Graph,
        device: &str,
        nodes: &[NodeId],
        wall: Timestamp,
    ) -> Result<usize, Error> {
        self.record_at(graph, device, nodes, wall, self.start.elapsed())
    }

    fn record_at(
        &self,
        graph: &Graph,
        device: &str,
        nodes: &[NodeId],
        wall: Timestamp,
        now: Duration,
    ) -> Result<usize, Error> {
        // A blank replica has to stay blank to join a graph, and has nothing
        // to record.
        if graph.version() == Version::default() {
            return Ok(0);
        }
        graph.commit();
        let mut marks = self.marks.lock().unwrap_or_else(PoisonError::into_inner);
        let first = session_at(*marks, now);
        let mut recorded = 0;
        let mut examined = self.examined.lock().unwrap_or_else(PoisonError::into_inner);
        for &node in nodes {
            // Read before cutting, so that nothing that arrives meanwhile is
            // taken to have been looked at.
            let here = graph.version().count_of(node);
            let done = examined.get(&node).copied();
            if done == Some(here) {
                continue;
            }
            graph.claim_node(node, device)?;
            // One session begins on one commit, whichever node it was cut for.
            let session = if recorded == 0 {
                first
            } else {
                Session::Continues
            };
            for commit in graph.cut_commits_after(node, done.unwrap_or(0), session, wall)? {
                graph.record_commit(&commit)?;
                recorded += 1;
            }
            examined.insert(node, here);
        }
        if recorded > 0 {
            *marks = Some(Marks {
                began: match (first, *marks) {
                    (Session::Continues, Some(m)) => m.began,
                    _ => now,
                },
                last: now,
            });
        }
        Ok(recorded)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const MINUTE: u64 = 60;

    fn after(marks: Marks, secs: u64) -> Session {
        session_at(Some(marks), marks.last + Duration::from_secs(secs))
    }

    proptest! {
        /// A session goes on until there is a gap of half an hour, or two
        /// hours have passed since it began.
        #[test]
        fn a_session_ends_on_a_gap_or_when_it_is_long(
            began in 0..10_000u64,
            busy in 0..LENGTH.as_secs() * 2,
            idle in 0..GAP.as_secs() * 2,
        ) {
            let marks = Marks {
                began: Duration::from_secs(began),
                last: Duration::from_secs(began + busy),
            };
            let now = marks.last + Duration::from_secs(idle);
            let expected = if idle >= GAP.as_secs() || busy + idle >= LENGTH.as_secs() {
                Session::Begins
            } else {
                Session::Continues
            };
            prop_assert_eq!(session_at(Some(marks), now), expected);
        }
    }

    #[test]
    fn the_first_commit_begins_a_session() {
        assert_eq!(session_at(None, Duration::ZERO), Session::Begins);
    }

    #[test]
    fn the_edges_of_a_session() {
        let quiet = Marks {
            began: Duration::ZERO,
            last: Duration::from_secs(10 * MINUTE),
        };
        assert_eq!(after(quiet, 30 * MINUTE - 1), Session::Continues);
        assert_eq!(after(quiet, 30 * MINUTE), Session::Begins);
        let long = Marks {
            began: Duration::ZERO,
            last: Duration::from_secs(119 * MINUTE),
        };
        assert_eq!(after(long, 59), Session::Continues);
        assert_eq!(after(long, 60), Session::Begins);
    }

    /// A graph that node 1 has written a page in.
    fn written() -> Graph {
        let graph = Graph::new_as(NodeId::new(1));
        graph.create_block(None, None, "Page").expect("a block");
        graph.commit();
        graph
    }

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    fn record(r: &Recorder, graph: &Graph, nodes: &[NodeId], at: Duration) -> usize {
        r.record_at(graph, "me", nodes, Timestamp::UNIX_EPOCH, at)
            .expect("recorded")
    }

    #[test]
    fn what_a_device_wrote_is_claimed_and_recorded_once() {
        let graph = written();
        let r = Recorder::new();
        let node = graph.node_id();
        assert_eq!(record(&r, &graph, &[node], secs(0)), 1);
        assert_eq!(graph.device_of(node).as_deref(), Some("me"));
        assert_eq!(graph.commits().len(), 1);
        assert_eq!(graph.commits()[0].session, Session::Begins);
        // Nothing new, so nothing more.
        assert_eq!(record(&r, &graph, &[node], secs(1)), 0);
        assert_eq!(graph.commits().len(), 1);
    }

    #[test]
    fn a_blank_replica_is_left_blank() {
        let graph = Graph::blank();
        let r = Recorder::new();
        assert_eq!(record(&r, &graph, &[graph.node_id()], secs(0)), 0);
        assert_eq!(graph.version(), Version::default());
    }

    #[test]
    fn a_session_goes_on_while_something_is_recorded_and_idle_calls_do_not_count() {
        let graph = written();
        let r = Recorder::new();
        let node = graph.node_id();
        let edit = |text: &str, at: u64| {
            graph.create_block(None, None, text).expect("a block");
            graph.commit();
            record(&r, &graph, &[node], secs(at))
        };
        assert_eq!(record(&r, &graph, &[node], secs(0)), 1);
        // Twenty minutes on is the same session, and recording it moves the
        // quiet period on.
        assert_eq!(edit("b", 20 * MINUTE), 1);
        // Looking and finding nothing is not activity: forty minutes after
        // the last edit, a gap has passed whatever was looked at since.
        assert_eq!(record(&r, &graph, &[node], secs(45 * MINUTE)), 0);
        assert_eq!(edit("c", 50 * MINUTE), 1);
        let sessions: Vec<Session> = graph.commits().iter().map(|c| c.session).collect();
        assert_eq!(
            sessions,
            [Session::Begins, Session::Continues, Session::Begins]
        );
    }

    /// Steady activity doesn't keep a session going past its length: it is
    /// measured from when it began, not from the last thing recorded.
    #[test]
    fn a_busy_session_ends_when_it_has_lasted_long_enough() {
        let graph = written();
        let r = Recorder::new();
        let node = graph.node_id();
        let mut sessions = Vec::new();
        for step in 0..6u64 {
            graph.create_block(None, None, "x").expect("a block");
            graph.commit();
            record(&r, &graph, &[node], secs(step * 25 * MINUTE));
        }
        sessions.extend(graph.commits().iter().map(|c| c.session));
        // Edits every 25 minutes from the start: the sixth, at 125 minutes, is
        // past two hours from the first, though not 30 minutes from the fifth.
        assert_eq!(
            sessions.iter().filter(|&&s| s == Session::Begins).count(),
            2
        );
        assert_eq!(sessions.last(), Some(&Session::Begins));
    }

    #[test]
    fn a_session_begins_on_one_commit_whichever_node_it_was_cut_for() {
        let graph = written();
        let other = Graph::from_snapshot(&graph.snapshot().expect("a snapshot")).expect("a graph");
        other.set_node_id(NodeId::new(2)).expect("a node");
        other.create_block(None, None, "ui").expect("a block");
        other.commit();
        graph
            .import(&other.updates_since(&graph.version()).expect("updates"))
            .expect("imported");
        let r = Recorder::new();
        let nodes = [NodeId::new(1), NodeId::new(2)];
        assert_eq!(record(&r, &graph, &nodes, secs(0)), 2);
        let begins = graph
            .commits()
            .iter()
            .filter(|c| c.session == Session::Begins)
            .count();
        assert_eq!(begins, 1);
        assert_eq!(graph.nodes_of("me"), nodes);
    }

    #[test]
    fn the_authors_are_the_nodes_that_grew() {
        let a = Graph::new_as(NodeId::new(1));
        a.create_block(None, None, "x").expect("a block");
        a.commit();
        let before = a.version();
        let b = Graph::from_snapshot(&a.snapshot().expect("a snapshot")).expect("a graph");
        b.set_node_id(NodeId::new(2)).expect("a node");
        b.create_block(None, None, "y").expect("a block");
        b.commit();
        a.import(&b.updates_since(&before).expect("updates"))
            .expect("imported");
        assert_eq!(new_authors(&before, &a.version()), [NodeId::new(2)]);
        assert!(new_authors(&a.version(), &a.version()).is_empty());
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        /// Remembering what has been looked at changes nothing that is
        /// recorded: a recorder kept running records what one made afresh for
        /// each cut would.
        #[test]
        fn a_recorder_that_remembers_records_the_same(
            steps in proptest::collection::vec(0..4u8, 1..20),
        ) {
            let kept = Recorder::new();
            let graph = Graph::new_as(NodeId::new(1));
            let block = graph.create_block(None, None, "x").unwrap();
            // Claimed before any copy is made. Claimed by `record`, it would
            // be written to the two at different moments.
            graph.claim_node(NodeId::new(1), "d").unwrap();
            let cuts = |g: &Graph| {
                g.commits()
                    .into_iter()
                    .map(|c| (c.key.count, c.since, c.block.is_some()))
                    .collect::<Vec<_>>()
            };
            for (n, step) in steps.into_iter().enumerate() {
                match step {
                    0 => graph.splice_text(block, 0, 0, "a").unwrap(),
                    1 => drop(graph.create_block(Some(block), None, "b").unwrap()),
                    2 => drop(graph.name_device("d", &n.to_string()).unwrap()),
                    _ => {}
                }
                graph.commit();
                // A copy, not a second graph given the same edits: Loro joins
                // the changes made within a second, so two graphs would differ
                // whenever a second turned between an edit and its twin.
                let afresh = Graph::from_snapshot(&graph.snapshot().unwrap()).unwrap();
                afresh.set_node_id(NodeId::new(1)).unwrap();
                let wall = Timestamp::UNIX_EPOCH;
                let nodes = [NodeId::new(1)];
                let first = kept.record(&graph, "d", &nodes, wall).unwrap();
                let second = Recorder::new().record(&afresh, "d", &nodes, wall).unwrap();
                prop_assert_eq!(first, second, "after step {}", n);
                prop_assert_eq!(cuts(&graph), cuts(&afresh), "after step {}", n);
            }
        }
    }
}
