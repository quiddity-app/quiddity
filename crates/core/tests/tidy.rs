//! Tidying is settled, and tidies made at different times agree.

mod common;

use std::collections::BTreeSet;

use Session::{Begins, Continues};
use common::{REPLICAS, commit_of, config, run, step};
use jiff::SignedDuration;
use proptest::collection::vec;
use proptest::prelude::*;
use quiddity_core::{BlockId, Commit, CommitKey, Graph, NodeId, Rules, Session, tidy};

/// What a test makes up about each commit, which a real device would record:
/// the entity it touched, whether it began a session, and when everyone had
/// seen it, in minutes.
#[derive(Debug, Clone)]
struct Facts {
    entity: Option<u8>,
    begins: bool,
    seen: Option<u32>,
}

fn facts() -> impl Strategy<Value = Facts> {
    (
        proptest::option::weighted(0.85, 0..3u8),
        prop::bool::weighted(0.2),
        proptest::option::weighted(0.9, 0..4000u32),
    )
        .prop_map(|(entity, begins, seen)| Facts {
            entity,
            begins,
            seen,
        })
}

/// Commits from replicas editing and syncing, with the made-up facts added.
fn history(steps: &[common::Step], facts: &[Facts]) -> (Vec<Commit>, Vec<Option<u32>>) {
    let (_, made) = run(steps);
    let mut seen = Vec::new();
    let commits = made
        .into_iter()
        .zip(facts.iter().cycle())
        .map(|(mut commit, f)| {
            commit.entity = f.entity.map(|e| {
                let id: BlockId = format!("{e}@99").parse().expect("a block ID");
                id
            });
            commit.session = if f.begins { Begins } else { Continues };
            seen.push(f.seen);
            commit
        })
        .collect();
    (commits, seen)
}

fn tidy_at(commits: &[Commit], seen: &[Option<u32>], now: u32) -> BTreeSet<CommitKey> {
    let seen_at = |key: CommitKey| {
        commits
            .iter()
            .position(|c| c.key == key)
            .and_then(|i| seen[i])
    };
    tidy(
        commits,
        |node| node,
        |key| {
            seen_at(key)
                .filter(|&s| s <= now)
                .map(|s| SignedDuration::from_mins(i64::from(now - s)))
        },
        &Rules::default(),
    )
    .into_iter()
    .collect()
}

fn without(commits: &[Commit], gone: &BTreeSet<CommitKey>) -> Vec<Commit> {
    commits
        .iter()
        .filter(|c| !gone.contains(&c.key))
        .cloned()
        .collect()
}

proptest! {
    #![proptest_config(config(64))]

    /// Tidying what is left folds nothing more.
    #[test]
    fn tidying_is_settled(steps in vec(step(), 0..30), facts in vec(facts(), 1..8), now in 0..6000u32) {
        let (commits, seen) = history(&steps, &facts);
        let folded = tidy_at(&commits, &seen, now);
        let kept = without(&commits, &folded);
        // The ages of what is left are what they were.
        let seen_kept: Vec<_> = commits.iter().zip(&seen)
            .filter(|(c, _)| !folded.contains(&c.key)).map(|(_, s)| *s).collect();
        prop_assert_eq!(tidy_at(&kept, &seen_kept, now), BTreeSet::new());
    }

    /// A later tidy folds everything an earlier one did, so tidies made at
    /// different times, and their marks merged, are what the later one made
    /// alone, and tidying on top of the earlier one gets there too.
    #[test]
    fn a_later_tidy_includes_an_earlier_one(
        steps in vec(step(), 0..30),
        facts in vec(facts(), 1..8),
        times in (0..6000u32, 0..6000u32),
    ) {
        let (early, late) = (times.0.min(times.1), times.0.max(times.1));
        let (commits, seen) = history(&steps, &facts);
        let first = tidy_at(&commits, &seen, early);
        let all = tidy_at(&commits, &seen, late);
        prop_assert!(first.is_subset(&all));
        let kept = without(&commits, &first);
        let seen_kept: Vec<_> = commits.iter().zip(&seen)
            .filter(|(c, _)| !first.contains(&c.key)).map(|(_, s)| *s).collect();
        let more = tidy_at(&kept, &seen_kept, late);
        prop_assert_eq!(first.union(&more).copied().collect::<BTreeSet<_>>(), all);
    }

    /// Nothing is lost: every folded commit is contained in one that is kept
    /// in the same lane, and each lane keeps its newest.
    #[test]
    fn what_is_folded_is_contained_in_what_is_kept(
        steps in vec(step(), 0..30),
        facts in vec(facts(), 1..8),
        now in 0..6000u32,
    ) {
        let (commits, seen) = history(&steps, &facts);
        let folded = tidy_at(&commits, &seen, now);
        let kept = without(&commits, &folded);
        for c in commits.iter().filter(|c| folded.contains(&c.key)) {
            prop_assert!(kept.iter().any(|k| k.key.node == c.key.node && k.is_after(c)));
        }
        for node in 1..=REPLICAS as u64 {
            let lane = |cs: &[Commit]| cs.iter().filter(|c| c.key.node.get() == node).map(|c| c.key).max();
            prop_assert_eq!(lane(&commits), lane(&kept));
        }
    }
}

/// A lane of commits made by one node, each with the entity it touched and
/// whether it began a session.
fn lane(parts: &[(Option<u8>, Session)]) -> Vec<Commit> {
    let graph = Graph::new_as(NodeId::new(1));
    parts
        .iter()
        .map(|&(entity, session)| {
            let since = graph.version().count_of(graph.node_id());
            graph.create_block(None, None, "x").expect("a block");
            let mut commit = commit_of(&graph, since);
            commit.entity = entity.map(|e| format!("{e}@99").parse().expect("a block ID"));
            commit.session = session;
            commit
        })
        .collect()
}

/// Tidies a lane whose commits were first seen the given number of minutes ago
/// (`None` for ones some device hasn't seen), and says which, by position,
/// were folded.
fn folded_of(commits: &[Commit], ages: &[Option<i64>]) -> Vec<usize> {
    let age = |key: CommitKey| {
        let i = commits.iter().position(|c| c.key == key)?;
        ages[i].map(SignedDuration::from_mins)
    };
    let folded = tidy(commits, |_| 0, age, &Rules::default());
    (0..commits.len())
        .filter(|&i| folded.contains(&commits[i].key))
        .collect()
}

#[test]
fn a_run_on_one_entity_folds_into_its_last() {
    let commits = lane(&[
        (Some(0), Continues),
        (Some(0), Continues),
        (Some(0), Continues),
        (Some(1), Continues),
    ]);
    assert_eq!(folded_of(&commits, &[Some(120); 4]), [0, 1]);
}

#[test]
fn a_commit_is_folded_once_it_is_an_hour_old_and_not_before() {
    let commits = lane(&[(Some(0), Continues), (Some(0), Continues)]);
    assert_eq!(folded_of(&commits, &[Some(60), Some(0)]), [0]);
    assert_eq!(
        folded_of(&commits, &[Some(59), Some(0)]),
        Vec::<usize>::new()
    );
}

#[test]
fn commits_with_no_single_entity_are_not_runs() {
    let commits = lane(&[(None, Begins), (None, Continues), (Some(0), Continues)]);
    assert_eq!(folded_of(&commits, &[Some(120); 3]), Vec::<usize>::new());
}

#[test]
fn commits_not_yet_seen_by_everyone_are_left_alone() {
    let commits = lane(&[(Some(0), Continues), (Some(0), Continues)]);
    assert_eq!(folded_of(&commits, &[None, Some(120)]), Vec::<usize>::new());
}

#[test]
fn a_session_folds_into_its_last_once_that_is_a_day_old() {
    let commits = lane(&[
        (Some(0), Begins),
        (Some(1), Continues),
        (Some(2), Continues),
        (Some(0), Begins),
        (Some(1), Continues),
    ]);
    let day = 24 * 60;
    // The first session's last is a day old and the second's is not.
    let ages = [Some(day), Some(day), Some(day), Some(30), Some(30)];
    assert_eq!(folded_of(&commits, &ages), [0, 1]);
    // A day minus a minute is too soon.
    let ages = [Some(day), Some(day), Some(day - 1), Some(30), Some(30)];
    assert_eq!(folded_of(&commits, &ages), Vec::<usize>::new());
}

#[test]
fn a_session_leaves_what_some_device_hasnt_seen() {
    let commits = lane(&[
        (Some(0), Begins),
        (Some(1), Continues),
        (Some(2), Continues),
    ]);
    let day = 24 * 60;
    assert_eq!(folded_of(&commits, &[Some(day), None, Some(day)]), [0]);
}

#[test]
fn folding_can_bring_two_commits_on_one_entity_together() {
    // Folding the middle session leaves the first commit next to the third,
    // which touched the same entity.
    let commits = lane(&[
        (Some(1), Continues),
        (Some(2), Begins),
        (Some(1), Continues),
    ]);
    let day = 24 * 60;
    assert_eq!(
        folded_of(&commits, &[Some(120), Some(day), Some(day)]),
        [0, 1]
    );
}

#[test]
fn concurrent_replicas_in_one_lane_keep_both_states() {
    let commits = [1, 2].map(|node| {
        let graph = Graph::new_as(NodeId::new(node));
        graph.create_block(None, None, "x").expect("a block");
        let mut commit = commit_of(&graph, 0);
        commit.entity = Some("0@99".parse().unwrap());
        commit
    });
    assert!(folded_of(&commits, &[Some(24 * 60); 2]).is_empty());
}

#[test]
fn a_lane_is_in_order_of_what_its_commits_had_seen() {
    // A device that starts again under a node ID that sorts before its old one.
    let graph = Graph::new_as(NodeId::new(5));
    let mut commits = Vec::new();
    for node in [5, 3] {
        graph.set_node_id(NodeId::new(node)).expect("a node ID");
        let since = graph.version().count_of(graph.node_id());
        graph.create_block(None, None, "x").expect("a block");
        let mut commit = commit_of(&graph, since);
        commit.entity = Some("0@99".parse().unwrap());
        commits.push(commit);
    }
    assert_eq!(folded_of(&commits, &[Some(120); 2]), [0]);
}

#[test]
fn a_commit_that_begins_a_session_is_not_folded_into_a_run() {
    // Were the second session's first commit folded into its next, a tidy made
    // later from what was left would take it for part of the first session,
    // and fold differently from one made all at once.
    let commits = lane(&[
        (Some(0), Begins),
        (Some(1), Continues),
        (Some(2), Begins),
        (Some(2), Continues),
    ]);
    let day = 24 * 60;
    assert_eq!(
        folded_of(&commits, &[Some(day), Some(day), Some(60), Some(60)]),
        [0]
    );
    assert_eq!(
        folded_of(&commits, &[Some(day), Some(day), Some(day), Some(day)]),
        [0, 1, 2],
        "the first session's last commit begins the lane, so it joins the second"
    );
}

#[test]
fn the_last_commit_of_a_session_is_not_folded_into_the_next_sessions_first() {
    // B ends a day-old session and C begins another on the same entity. A run
    // folding B into C would leave the session's fold keeping A, where a tidy
    // made before C came along kept B.
    let commits = lane(&[(Some(0), Begins), (Some(1), Continues), (Some(1), Begins)]);
    let day = 24 * 60;
    assert_eq!(folded_of(&commits, &[Some(day), Some(day), Some(30)]), [0]);
}
