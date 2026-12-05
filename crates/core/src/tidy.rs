//! Tidying history: which commits to fold away.
//!
//! Folding a commit drops its point and loses nothing from the states that are
//! left, since a commit's state is contained in the next one in its lane. The
//! rules look only at a commit and its neighbours in a lane, never at a clock
//! (ages are given to [`tidy`], measured by whoever calls it), and a commit
//! only becomes more ready to fold as time passes. So devices that tidy at
//! different times, in either order, and merge their marks, reach what one
//! device tidying at the later time would have.

use std::collections::{BTreeMap, BTreeSet};

use jiff::SignedDuration;

use crate::{Commit, CommitKey, NodeId, Session};

/// How old a commit must be before each rule folds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rules {
    /// An entity run: a commit followed in its lane by another that touched
    /// the same entity.
    pub run: SignedDuration,
    /// A session: once its last commit is this old, every other commit in it.
    pub session: SignedDuration,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            run: SignedDuration::from_hours(1),
            session: SignedDuration::from_hours(24),
        }
    }
}

/// The commits to fold, out of the `commits` in history.
///
/// `lane_of` says which lane a node's commits are in (a device, when the node
/// is known to belong to one). `age` is how long ago this device first saw a
/// commit, or `None` if some active device hasn't seen it yet, which keeps it
/// as it is: only commits everyone has seen are tidied.
///
/// - **Entity runs.** In a lane, a run is commits in a row that each touched
///   one entity, the same one. Every commit in a run but the last is folded
///   into the next once it is as old as `rules.run`, unless it begins a
///   session: that stays until the session is folded.
/// - **Sessions.** A session is the commits in a lane from one that begins it
///   to the one before the next that does. Once its last commit is as old as
///   `rules.session`, every other commit in it is folded into that one.
///
/// Each rule works on what the other has left, and they repeat until neither
/// folds anything, so one call is settled: tidying what is left folds nothing.
pub fn tidy<L: Ord>(
    commits: &[Commit],
    lane_of: impl Fn(NodeId) -> L,
    age: impl Fn(CommitKey) -> Option<SignedDuration>,
    rules: &Rules,
) -> Vec<CommitKey> {
    let mut lanes: BTreeMap<L, Vec<&Commit>> = BTreeMap::new();
    for commit in commits {
        lanes
            .entry(lane_of(commit.key.node))
            .or_default()
            .push(commit);
    }
    let old = |commit: &Commit, limit: SignedDuration| age(commit.key).is_some_and(|a| a >= limit);
    let mut folded = BTreeSet::new();
    for lane in lanes.values_mut() {
        // Weight orders causal predecessors first. Two replicas on the same
        // device can also edit concurrently, so check containment at each fold.
        lane.sort_unstable_by_key(|c| (weight(c), c.key));
        // Until a round folds nothing. Written as a condition that is true to
        // begin with, so that a mutant of it fails a test rather than looping.
        let mut before = usize::MAX;
        while lane.len() != before {
            before = lane.len();
            for (c, next) in runs(lane) {
                if next.is_after(c) && old(c, rules.run) {
                    folded.insert(c.key);
                }
            }
            lane.retain(|c| !folded.contains(&c.key));
            for session in sessions(lane).collect::<Vec<_>>() {
                let Some((last, rest)) = session.split_last() else {
                    continue;
                };
                if old(last, rules.session) {
                    folded.extend(
                        rest.iter()
                            .filter(|c| last.is_after(c) && age(c.key).is_some())
                            .map(|c| c.key),
                    );
                }
            }
            lane.retain(|c| !folded.contains(&c.key));
        }
    }
    folded.into_iter().collect()
}

/// How many changes a commit's version holds, which orders commits that each
/// contain the one before.
fn weight(commit: &Commit) -> u64 {
    commit
        .version
        .nodes()
        .into_iter()
        .map(|n| commit.version.count_of(n))
        .sum()
}

/// Each commit that is followed by another touching the same single entity,
/// with that other, within one session. A commit that begins a session is left,
/// since folding it would lose where the session began, and so is the last of
/// a session that the next one follows on the same entity, which is what the
/// session's fold keeps. Otherwise a tidy made later, from what is left, would
/// group the commits differently from one made all at once.
fn runs<'a>(lane: &[&'a Commit]) -> Vec<(&'a Commit, &'a Commit)> {
    lane.windows(2)
        .filter(|pair| {
            pair[0].session == Session::Continues
                && pair[1].session == Session::Continues
                && pair[0].entity.is_some()
                && pair[0].entity == pair[1].entity
        })
        .map(|pair| (pair[0], pair[1]))
        .collect()
}

/// The lane split into sessions: each begins at a commit that says so, and the
/// first begins the lane whatever it says.
fn sessions<'a>(lane: &'a [&'a Commit]) -> impl Iterator<Item = &'a [&'a Commit]> {
    lane.chunk_by(|_, next| next.session == Session::Continues)
}
