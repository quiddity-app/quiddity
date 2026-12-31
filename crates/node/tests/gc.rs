//! Deciding which files may go: the ledger, the rule, and the collector over
//! real stores.
#![expect(clippy::unwrap_used, reason = "a test failing to set up should panic")]

mod common;

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use jiff::{SignedDuration, Timestamp};
use proptest::collection::vec;
use proptest::prelude::*;
use quiddity_core::{Asset, BlockId, Commit, Content, Digest, Graph, Index, Session, Version};
use quiddity_node::blobs::{Blobs, Hash};
use quiddity_node::gc::{Collected, Ledger, collect};
use quiddity_node::history_blobs::write_contents;
use quiddity_node::keyring::Keyring;
use quiddity_node::store::Store;

const DAY: SignedDuration = SignedDuration::from_hours(24);

fn t0() -> Timestamp {
    "2026-10-01T00:00:00Z".parse().unwrap()
}

/// A version that is later for a larger `n`. They all come from one graph,
/// because a version is a count of each peer's edits, so those of different
/// graphs are not comparable.
fn version_after(n: usize) -> Version {
    static VERSIONS: std::sync::OnceLock<Vec<Version>> = std::sync::OnceLock::new();
    VERSIONS.get_or_init(|| {
        let graph = Graph::new();
        let mut all = vec![graph.version()];
        for i in 0..4 {
            graph.create_block(None, None, &i.to_string()).unwrap();
            graph.commit();
            all.push(graph.version());
        }
        all
    })[n]
        .clone()
}

fn hashes(seeds: &[u8]) -> BTreeSet<Hash> {
    seeds.iter().map(|s| Hash::new([*s])).collect()
}

proptest! {
    /// What is saved reads back from the graph's file, whatever the files,
    /// times and versions.
    #[test]
    fn the_ledger_reads_back_what_it_wrote(
        entries in vec((any::<u8>(), 0i64..4_000_000_000, 0usize..4), 0..8)
    ) {
        let mut ledger = Ledger::default();
        let mut all = BTreeSet::new();
        for (seed, seconds, n) in entries {
            all.insert(Hash::new([seed]));
            ledger.observe(&all, Timestamp::from_second(seconds).unwrap(), &version_after(n));
        }
        let dir = tempfile::tempdir().unwrap();
        ledger.save(dir.path()).unwrap();
        prop_assert_eq!(Ledger::load(dir.path()).unwrap(), ledger);
    }

    /// A file is due only if the grace has passed *and* the version it was
    /// seen at is one everybody has; neither alone is enough.
    #[test]
    fn a_file_is_due_only_with_the_grace_and_the_version(
        seen in 0usize..4,
        stored in 0usize..4,
        waited in 0i32..6,
    ) {
        let mut ledger = Ledger::default();
        ledger.observe(&hashes(&[1]), t0(), &version_after(seen));
        let due = ledger.due(t0() + DAY * waited, DAY * 3, &version_after(stored));
        let expected = waited >= 3 && stored >= seen;
        prop_assert_eq!(!due.is_empty(), expected);
    }
}

#[test]
fn a_file_keeps_its_first_sighting_and_is_forgotten_when_referenced_again() {
    let mut ledger = Ledger::default();
    ledger.observe(&hashes(&[1, 2]), t0(), &version_after(1));
    let first = ledger.clone();
    assert!(!first.is_empty() && first.len() == 2);
    // Seen again later, at a later version: nothing about 1 and 2 changes.
    ledger.observe(&hashes(&[1, 2]), t0() + DAY, &version_after(3));
    assert_eq!(ledger, first);
    // 2 is referenced again, and 3 is new.
    ledger.observe(&hashes(&[1, 3]), t0() + DAY * 2, &version_after(2));
    assert_eq!(ledger.len(), 2);
    assert!(
        ledger
            .due(t0() + DAY * 2, DAY * 2, &version_after(3))
            .contains(&Hash::new([1]))
    );
    assert!(
        !ledger
            .due(t0() + DAY * 2, DAY * 2, &version_after(3))
            .contains(&Hash::new([3]))
    );
    // And 2 starts again from the beginning if it is dropped again.
    ledger.observe(&hashes(&[1, 2, 3]), t0() + DAY * 9, &version_after(3));
    assert!(
        !ledger
            .due(t0() + DAY * 9, DAY, &version_after(3))
            .contains(&Hash::new([2]))
    );

    ledger.forget(&hashes(&[1]));
    assert_eq!(ledger.len(), 2);
    assert!(Ledger::default().is_empty());
}

/// A small world: a graph with two other devices, two files with their
/// bytes, one of which is then dropped from the graph.
struct World {
    dir: tempfile::TempDir,
    graph: Arc<Graph>,
    kept: Hash,
    dropped: Hash,
    dropped_entity: BlockId,
}

/// Adds a file to the graph: a blob block on a page of its own.
fn file(graph: &Graph, asset: &Asset) -> BlockId {
    let page = graph.create_block(None, None, "file").unwrap();
    graph.create_blob(page, asset).unwrap()
}

impl World {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let graph = Graph::new();
        let blobs = Blobs::open(dir.path()).unwrap();
        let mut entities = Vec::new();
        for bytes in [&b"kept bytes"[..], &b"dropped bytes"[..]] {
            let hash = blobs.put(bytes).await.unwrap();
            let asset =
                Asset::new(&hash.to_string(), "text/plain", bytes.len() as u64, None).unwrap();
            entities.push((hash, file(&graph, &asset)));
        }
        blobs.shutdown().await.unwrap();
        graph.commit();
        graph.record_stored("me", t0()).unwrap();
        graph.record_stored("other", t0()).unwrap();
        graph.delete_block(entities[1].1).unwrap();
        graph.commit();
        Self {
            dir,
            graph: graph.into(),
            kept: entities[0].0,
            dropped: entities[1].0,
            dropped_entity: entities[1].1,
        }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    /// Both devices store the graph as it is now.
    fn everyone_stores(&self, when: Timestamp) {
        self.graph.record_stored("me", when).unwrap();
        self.graph.record_stored("other", when).unwrap();
    }

    async fn collect(&self, when: Timestamp, grace: SignedDuration, dry_run: bool) -> Collected {
        collect(self.path(), &self.graph, "me", when, grace, dry_run)
            .await
            .unwrap()
    }

    async fn stored(&self) -> BTreeSet<Hash> {
        let blobs = Blobs::open(self.path()).unwrap();
        let stored = blobs.stored().await.unwrap();
        blobs.shutdown().await.unwrap();
        stored
    }
}

/// The whole rule, in order: the first run only notes; once the grace has
/// passed and everyone has stored what was seen, the file goes, and the file
/// the graph still refers to never does.
#[tokio::test]
async fn a_dropped_file_goes_once_the_grace_has_passed_and_everyone_has_seen_it_dropped() {
    let w = World::new().await;
    let first = w.collect(t0(), DAY, false).await;
    assert_eq!(
        first,
        Collected {
            in_use: 1,
            waiting: 1,
            removed: BTreeSet::new()
        }
    );
    assert_eq!(w.stored().await, BTreeSet::from([w.kept, w.dropped]));

    w.everyone_stores(t0() + DAY * 2);
    let second = w.collect(t0() + DAY * 2, DAY, false).await;
    assert_eq!(
        second,
        Collected {
            in_use: 1,
            waiting: 0,
            removed: BTreeSet::from([w.dropped])
        }
    );
    assert_eq!(w.stored().await, BTreeSet::from([w.kept]));

    // And again, with nothing left to do.
    let third = w.collect(t0() + DAY * 3, DAY, false).await;
    assert_eq!(
        third,
        Collected {
            in_use: 1,
            waiting: 0,
            removed: BTreeSet::new()
        }
    );
}

#[tokio::test]
async fn the_grace_period_is_waited_out_even_when_everyone_has_seen_it() {
    let w = World::new().await;
    w.collect(t0(), DAY * 3, false).await;
    w.everyone_stores(t0() + DAY);
    let early = w.collect(t0() + DAY * 2, DAY * 3, false).await;
    assert!(early.removed.is_empty());
    assert_eq!(w.stored().await.len(), 2);
}

impl World {
    /// Records the graph's commits and writes their contents, and returns the
    /// commits and every blob that holds them.
    async fn with_history(&self) -> (Vec<Commit>, BTreeSet<Hash>) {
        let blobs = Blobs::open(self.path()).unwrap();
        let before = blobs.stored().await.unwrap();
        let commits = self
            .graph
            .cut_commits(self.graph.node_id(), Session::Begins, t0())
            .unwrap();
        for commit in &commits {
            self.graph.record_commit(commit).unwrap();
        }
        let done = write_contents(&self.graph, &blobs, &self.graph.commits())
            .await
            .unwrap();
        assert_eq!(done.written, commits.len());
        let history = &blobs.stored().await.unwrap() - &before;
        blobs.shutdown().await.unwrap();
        (self.graph.commits(), history)
    }
}

/// History's blobs are named by nothing in the graph's text, and are kept
/// all the same while their commits are, and go once the commits are folded
/// away and the grace has passed, like any other file nothing refers to.
#[tokio::test]
async fn the_blobs_of_history_are_kept_until_their_commits_are_folded() {
    let w = World::new().await;
    let (commits, history) = w.with_history().await;
    assert!(history.len() > 1, "chunks and manifests");

    w.collect(t0(), DAY, false).await;
    w.everyone_stores(t0() + DAY * 2);
    let kept = w.collect(t0() + DAY * 2, DAY, false).await;
    assert_eq!(kept.removed, BTreeSet::from([w.dropped]));
    assert!(w.stored().await.is_superset(&history));

    let keys: Vec<_> = commits.iter().map(|c| c.key).collect();
    w.graph.fold_commits(&keys).unwrap();
    w.collect(t0() + DAY * 3, DAY, false).await;
    w.everyone_stores(t0() + DAY * 5);
    let gone = w.collect(t0() + DAY * 5, DAY, false).await;
    assert_eq!(gone.removed, history);
    assert_eq!(w.stored().await, BTreeSet::from([w.kept]));
}

/// The store falls back to its previous generation when the current snapshot
/// can't be decoded, and that may still list a commit the graph has since
/// folded away: the blobs of such a commit stay, so that what it falls back to
/// can read its own history.
#[tokio::test]
async fn the_blobs_of_a_commit_the_previous_generation_lists_are_kept() {
    let w = World::new().await;
    let (commits, history) = w.with_history().await;
    let store = Store::new(w.path(), Keyring::new(w.path()));
    store.save(Arc::clone(&w.graph)).await.unwrap();
    // Enough to push the log past half the snapshot, so that the next save
    // writes a snapshot afresh and leaves this one as the previous generation.
    for i in 0..400 {
        w.graph
            .create_block(None, None, &format!("filler {i}"))
            .unwrap();
    }
    store.save(Arc::clone(&w.graph)).await.unwrap();
    assert!(store.previous().await.unwrap().is_some());

    let keys: Vec<_> = commits.iter().map(|c| c.key).collect();
    w.graph.fold_commits(&keys).unwrap();
    // The store's own device counts too, and has to have seen the sighting.
    let me = store.key().unwrap().public().to_string();
    w.collect(t0(), DAY, false).await;
    w.everyone_stores(t0() + DAY * 5);
    w.graph.record_stored(&me, t0() + DAY * 5).unwrap();
    let done = w.collect(t0() + DAY * 5, DAY, false).await;
    assert_eq!(done.removed, BTreeSet::from([w.dropped]));
    assert!(w.stored().await.is_superset(&history));
}

/// A chunk two commits share stays while either is in history: folding the
/// first takes its own blobs and leaves the second's whole.
#[tokio::test]
async fn a_chunk_a_folded_commit_shared_stays_for_the_one_that_remains() {
    let w = World::new().await;
    let (first, first_blobs) = w.with_history().await;
    w.graph.create_block(None, None, "later").unwrap();
    w.graph.commit();
    let blobs = Blobs::open(w.path()).unwrap();
    let node = w.graph.node_id();
    let later = w.graph.cut_commits(node, Session::Continues, t0()).unwrap();
    assert_eq!(later.len(), 1);
    for commit in &later {
        w.graph.record_commit(commit).unwrap();
    }
    write_contents(&w.graph, &blobs, &w.graph.commits())
        .await
        .unwrap();
    blobs.shutdown().await.unwrap();

    let keys: Vec<_> = first.iter().map(|c| c.key).collect();
    w.graph.fold_commits(&keys).unwrap();
    w.collect(t0(), DAY, false).await;
    w.everyone_stores(t0() + DAY * 2);
    w.collect(t0() + DAY * 2, DAY, false).await;

    let remaining = w.graph.commits();
    assert_eq!(remaining.len(), 1);
    let blobs = Blobs::open(w.path()).unwrap();
    let state = blobs
        .read_content(remaining[0].content.unwrap())
        .await
        .unwrap();
    blobs.shutdown().await.unwrap();
    assert!(state.len() > 1, "its shared chunks are all still there");
    // What only the folded commits held has gone.
    let stored = w.stored().await;
    assert!(first_blobs.iter().any(|h| !stored.contains(h)));
}

/// A manifest that can't be read protects itself and nothing else, and isn't
/// an error: that is a reason to look, not to delete.
#[tokio::test]
async fn a_manifest_that_cannot_be_read_is_kept_and_is_not_an_error() {
    let w = World::new().await;
    let blobs = Blobs::open(w.path()).unwrap();
    let stray = blobs.put(&b"not a manifest"[..]).await.unwrap();
    blobs.shutdown().await.unwrap();
    let mut commit = w
        .graph
        .cut_commits(w.graph.node_id(), Session::Begins, t0())
        .unwrap()
        .remove(0);
    commit.content = Some(Digest::from_bytes(*stray.as_bytes()));
    w.graph.record_commit(&commit).unwrap();
    w.collect(t0(), DAY, false).await;
    w.everyone_stores(t0() + DAY * 2);
    let done = w.collect(t0() + DAY * 2, DAY, false).await;
    assert_eq!(done.removed, BTreeSet::from([w.dropped]));
    assert!(w.stored().await.contains(&stray));
    // The content it names isn't any content at all.
    assert!(Content::read_manifest(b"not a manifest").is_err());
}

#[tokio::test]
async fn a_late_manifest_protects_its_chunks_before_they_are_collected() {
    let w = World::new().await;
    let mut commit = w
        .graph
        .cut_commits(w.graph.node_id(), Session::Begins, t0())
        .unwrap()
        .remove(0);
    let content = w.graph.content_at(&commit.version).unwrap();
    assert!(!content.chunks().is_empty());
    commit.content = Some(content.hash());
    assert!(w.graph.record_commit(&commit).unwrap());

    let manifest = content.manifest();
    let manifest_hash = Hash::new(manifest.as_slice());
    let blobs = Blobs::open(w.path()).unwrap();
    let mut chunks = BTreeSet::new();
    for chunk in content.chunks() {
        chunks.insert(blobs.put(chunk.bytes().to_vec()).await.unwrap());
    }
    assert!(!blobs.has(manifest_hash).await.unwrap());
    blobs.shutdown().await.unwrap();

    // With no manifest, GC cannot know which chunks the commit needs.
    let first = w.collect(t0(), DAY, false).await;
    assert_eq!(first.in_use, 1);
    assert_eq!(first.waiting, chunks.len() + 1);
    assert!(first.removed.is_empty());

    w.everyone_stores(t0() + DAY * 2);
    let preview = w.collect(t0() + DAY * 2, DAY, true).await;
    let mut due = chunks.clone();
    due.insert(w.dropped);
    assert_eq!(preview.removed, due);

    let blobs = Blobs::open(w.path()).unwrap();
    assert_eq!(blobs.put(manifest).await.unwrap(), manifest_hash);
    blobs.shutdown().await.unwrap();

    let collected = w.collect(t0() + DAY * 2, DAY, false).await;
    assert_eq!(collected.removed, BTreeSet::from([w.dropped]));
    assert!(Ledger::load(w.path()).unwrap().is_empty());
    chunks.extend([w.kept, manifest_hash]);
    assert_eq!(w.stored().await, chunks);
}

/// A device that hasn't stored a version from after the file was dropped may
/// be about to refer to it: the file waits for that device, however long.
#[tokio::test]
async fn a_device_that_has_not_seen_it_dropped_holds_the_file() {
    let w = World::new().await;
    w.collect(t0(), DAY, false).await;
    // Only this device stores the graph; "other" is still at the old version.
    w.graph.record_stored("me", t0() + DAY * 2).unwrap();
    let held = w.collect(t0() + DAY * 2, DAY, false).await;
    assert_eq!(
        held,
        Collected {
            in_use: 1,
            waiting: 1,
            removed: BTreeSet::new()
        }
    );
    assert_eq!(w.stored().await.len(), 2);

    // It catches up, and then the file may go.
    w.everyone_stores(t0() + DAY * 3);
    let released = w.collect(t0() + DAY * 3, DAY, false).await;
    assert_eq!(released.removed, BTreeSet::from([w.dropped]));
}

/// A device that stored long ago, but that this device has a close horizon for,
/// holds a file as it holds compaction back on a save, though its stored
/// version is beyond the budget.
#[tokio::test]
async fn a_device_kept_by_its_horizon_holds_the_file() {
    let w = World::new().await;
    w.collect(t0(), DAY, false).await;
    // "other" falls far behind, past a budget that bookkeeping stays within.
    for _ in 0..20 {
        w.graph.create_block(None, None, "more").unwrap();
        w.graph.commit();
    }
    let budget = 10;
    w.graph
        .apply_settings(&quiddity_core::Settings {
            evict_beyond: Some(budget),
            ..Default::default()
        })
        .unwrap();
    w.graph.record_stored("me", t0() + DAY * 2).unwrap();
    let other = w
        .graph
        .devices()
        .into_iter()
        .find(|d| d.id == "other")
        .unwrap();
    assert!(w.graph.changes_beyond_version(&other.stored) > u64::from(budget));

    // Without a horizon it is too far behind to be waited for.
    let preview = w.collect(t0() + DAY * 2, DAY, true).await;
    assert_eq!(preview.removed, BTreeSet::from([w.dropped]));

    w.graph
        .record_horizon("me", "other", &w.graph.heads())
        .unwrap();
    w.graph.record_stored("me", t0() + DAY * 2).unwrap();
    let held = w.collect(t0() + DAY * 2, DAY, false).await;
    assert_eq!(held.removed, BTreeSet::new());
    assert_eq!(w.stored().await.len(), 2);
}

/// When this replica lacks something another device has stored, the rule
/// can't be applied, and nothing is deleted.
#[tokio::test]
async fn nothing_goes_while_another_device_has_stored_what_this_replica_lacks() {
    let w = World::new().await;
    w.collect(t0(), DAY, false).await;
    w.everyone_stores(t0() + DAY * 2);
    w.graph
        .vouch_for("ahead", &version_after(4), t0() + DAY * 2)
        .unwrap();
    let report = w.collect(t0() + DAY * 3, DAY, false).await;
    assert_eq!(
        report,
        Collected {
            in_use: 1,
            waiting: 1,
            removed: BTreeSet::new()
        }
    );
    assert_eq!(w.stored().await.len(), 2);
}

/// Referring to a file again before it is due starts its clock over.
#[tokio::test]
async fn a_file_referred_to_again_is_kept_and_forgotten() {
    let w = World::new().await;
    w.collect(t0(), DAY, false).await;
    let asset = Asset::new(&w.dropped.to_string(), "text/plain", 13, None).unwrap();
    file(&w.graph, &asset);
    w.graph.commit();
    w.everyone_stores(t0() + DAY * 2);
    let report = w.collect(t0() + DAY * 2, DAY, false).await;
    assert_eq!(
        report,
        Collected {
            in_use: 2,
            waiting: 0,
            removed: BTreeSet::new()
        }
    );
    assert_eq!(w.stored().await.len(), 2);
    assert!(Ledger::load(w.path()).unwrap().is_empty());
}

/// A dry run says what would happen and changes nothing, not even the ledger.
#[tokio::test]
async fn a_dry_run_changes_nothing() {
    let w = World::new().await;
    let preview = w.collect(t0(), DAY, true).await;
    assert_eq!(preview.waiting, 1);
    assert!(
        Ledger::load(w.path()).unwrap().is_empty(),
        "no sighting recorded"
    );

    w.collect(t0(), DAY, false).await;
    let recorded = Ledger::load(w.path()).unwrap();
    assert_eq!(recorded.len(), 1);
    w.everyone_stores(t0() + DAY * 2);
    let preview = w.collect(t0() + DAY * 2, DAY, true).await;
    assert_eq!(preview.removed, BTreeSet::from([w.dropped]));
    assert_eq!(w.stored().await.len(), 2, "nothing deleted");
    assert_eq!(Ledger::load(w.path()).unwrap(), recorded);
}

/// A line that can't be read whole still names the file it began with: a
/// damaged line is a reason to look, not to delete.
#[tokio::test]
async fn a_damaged_blob_line_still_protects_its_file() {
    let w = World::new().await;
    let entity = w.graph.create_block(None, None, "damaged").unwrap();
    w.graph
        .create_block(
            Some(entity),
            None,
            &format!("##blob({}, nonsense)", w.dropped),
        )
        .unwrap();
    w.graph.commit();
    assert_eq!(Index::build(&w.graph).unwrap().assets().count(), 1);
    w.collect(t0(), DAY, false).await;
    w.everyone_stores(t0() + DAY * 2);
    let report = w.collect(t0() + DAY * 2, DAY, false).await;
    assert_eq!(
        report,
        Collected {
            in_use: 2,
            waiting: 0,
            removed: BTreeSet::new()
        }
    );
    let _ = w.dropped_entity;
}

/// A page in the trash can be put back, so its files have to be there still.
#[tokio::test]
async fn a_file_named_in_the_trash_is_kept() {
    let w = World::new().await;
    let entity = w.graph.create_block(None, None, "deleted").unwrap();
    w.graph
        .create_block(Some(entity), None, &format!("##blob({})", w.dropped))
        .unwrap();
    let index = Index::build(&w.graph).unwrap();
    w.graph.trash(&index, &[entity].into(), None).unwrap();
    w.graph.commit();
    w.collect(t0(), DAY, false).await;
    w.everyone_stores(t0() + DAY * 2);
    let report = w.collect(t0() + DAY * 2, DAY, false).await;
    assert_eq!(report.removed, BTreeSet::new());
    assert_eq!(w.stored().await.len(), 2);
}

/// The hash in a damaged line protects its file however it is written. `Hash`
/// reads only lower-case hex, and a `##blob` line may have it in capitals.
#[tokio::test]
async fn a_damaged_line_with_a_capitalised_hash_still_protects_its_file() {
    let w = World::new().await;
    let entity = w.graph.create_block(None, None, "damaged").unwrap();
    let shouting = w.dropped.to_string().to_uppercase();
    w.graph
        .create_block(Some(entity), None, &format!("##blob({shouting}, nonsense)"))
        .unwrap();
    w.graph.commit();
    w.collect(t0(), DAY, false).await;
    w.everyone_stores(t0() + DAY * 2);
    let report = w.collect(t0() + DAY * 2, DAY, false).await;
    assert_eq!(
        report,
        Collected {
            in_use: 2,
            waiting: 0,
            removed: BTreeSet::new()
        }
    );
    assert_eq!(w.stored().await.len(), 2);
}

fn node(graph: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_quiddity-node"));
    command
        .arg("--graph")
        .arg(graph)
        .env("QUIDDITY_CONFIG_DIR", common::keys(graph));
    command
}

fn run(command: &mut Command) -> String {
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{command:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// With the real command: a file nothing refers to is noted, and then, with no
/// grace, deleted on the next run, while a file the graph refers to stays.
#[tokio::test]
async fn the_command_notes_and_then_deletes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("graph");
    let store = common::store(&path);
    let graph = Arc::new(store.init(false).await.unwrap());
    let blobs = Blobs::open(&path).unwrap();
    let kept = blobs.put(&b"in use"[..]).await.unwrap();
    let loose = blobs.put(&b"loose"[..]).await.unwrap();
    let asset = Asset::new(&kept.to_string(), "text/plain", 6, Some("in use.txt")).unwrap();
    file(&graph, &asset);
    graph.commit();
    store.save(Arc::clone(&graph)).await.unwrap();
    blobs.shutdown().await.unwrap();
    drop(store);

    let dry = run(node(&path).args(["gc", "--dry-run", "--grace-days", "0"]));
    assert_eq!(
        dry,
        "1 files in use\n1 unreferenced, not yet due\nwould delete 0 files"
    );
    let first = run(node(&path).args(["gc", "--grace-days", "0"]));
    assert_eq!(
        first,
        "1 files in use\n1 unreferenced, not yet due\ndeleted 0 files"
    );
    let second = run(node(&path).args(["gc", "--grace-days", "0"]));
    assert_eq!(
        second,
        "1 files in use\n0 unreferenced, not yet due\ndeleted 1 files"
    );

    let blobs = Blobs::open(&path).unwrap();
    assert!(blobs.has(kept).await.unwrap());
    assert!(!blobs.has(loose).await.unwrap());
    blobs.shutdown().await.unwrap();
}

#[test]
fn a_blank_replica_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("graph");
    run(node(&path).args(["init", "--blank"]));
    let output = node(&path).arg("gc").output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("blank replica"));
}

/// What was seen is kept in the graph's file, replacing what was there: a file
/// that has gone from the ledger is gone from the file.
#[test]
fn saving_replaces_what_was_kept() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = Ledger::default();
    ledger.observe(&hashes(&[1, 2, 3]), t0(), &version_after(1));
    ledger.save(dir.path()).unwrap();
    ledger.forget(&hashes(&[2]));
    ledger.save(dir.path()).unwrap();
    assert_eq!(Ledger::load(dir.path()).unwrap(), ledger);
    assert_eq!(ledger.len(), 2);
}

/// A row that can't be read is left out, as a line of the old text was: it
/// only starts that file's clock again.
#[test]
fn rows_that_cannot_be_read_are_left_out() {
    let dir = tempfile::tempdir().unwrap();
    let mut ledger = Ledger::default();
    ledger.observe(&hashes(&[1]), t0(), &version_after(1));
    ledger.save(dir.path()).unwrap();

    let db = rusqlite::Connection::open(dir.path().join("graph.quiddity")).unwrap();
    db.execute(
        "INSERT INTO unreferenced (hash, seen, version) VALUES (?1, 5, x'ff')",
        [Hash::new([9]).as_bytes().as_slice()],
    )
    .unwrap();
    db.execute(
        "INSERT INTO unreferenced (hash, seen, version) VALUES (?1, 9223372036854775807, x'00')",
        [Hash::new([8]).as_bytes().as_slice()],
    )
    .unwrap();
    assert_eq!(Ledger::load(dir.path()).unwrap(), ledger);
}
