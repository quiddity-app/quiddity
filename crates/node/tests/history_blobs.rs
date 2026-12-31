//! History's contents kept as blobs: written while the op log can still
//! rebuild them, and read back after it can't.
#![expect(clippy::unwrap_used, reason = "a test failing to set up should panic")]

use std::collections::BTreeSet;

use quiddity_core::{Chunk, Commit, Content, Digest, Error, Graph, NodeId};
use quiddity_node::blobs::{BlobError, Blobs, Hash};
use quiddity_node::history_blobs::write_contents;
use quiddity_node::{Allowed, Peer, Written};

fn blobs() -> (tempfile::TempDir, Blobs) {
    let dir = tempfile::tempdir().unwrap();
    let blobs = Blobs::open(dir.path()).unwrap();
    (dir, blobs)
}

/// A graph of three entities, each with a child.
fn graph() -> Graph {
    let graph = Graph::new_as(NodeId::new(1));
    for name in ["One", "Two", "Three"] {
        let page = graph.create_block(None, None, name).unwrap();
        graph.create_block(Some(page), None, "child").unwrap();
    }
    graph.commit();
    graph
}

fn hash(digest: Digest) -> Hash {
    Hash::from_bytes(*digest.as_bytes())
}

/// What a content holds, as reading it back should say.
fn as_read(content: &Content) -> Vec<(quiddity_core::BlockId, Vec<quiddity_core::ChunkBlock>)> {
    content
        .chunks()
        .iter()
        .map(|c| (c.entity(), Chunk::read(c.bytes()).unwrap()))
        .collect()
}

/// A chunk and a manifest are blobs under their own digests, and read back as
/// what they were made from.
#[tokio::test]
async fn content_is_kept_under_its_digests_and_reads_back() {
    let (_dir, blobs) = blobs();
    let content = Content::of(&graph()).unwrap();
    let digest = blobs.put_content(&content).await.unwrap();
    assert_eq!(digest, content.hash());
    assert_eq!(hash(digest), Hash::new(content.manifest()));
    for chunk in content.chunks() {
        assert_eq!(hash(chunk.hash()), Hash::new(chunk.bytes()));
        assert!(blobs.has(hash(chunk.hash())).await.unwrap());
    }
    let read: Vec<_> = blobs
        .read_content(digest)
        .await
        .unwrap()
        .into_iter()
        .map(|e| (e.entity, e.blocks))
        .collect();
    assert_eq!(read, as_read(&content));
}

/// A commit's content, read back as a scan, is the scan of the graph it was
/// made from, so a device that has only the content can rebase from it.
#[tokio::test]
async fn the_base_reads_back_as_the_graph_scanned() {
    let (_dir, blobs) = blobs();
    let graph = graph();
    let digest = blobs
        .put_content(&Content::of(&graph).unwrap())
        .await
        .unwrap();
    assert_eq!(
        blobs.read_base(digest).await.unwrap(),
        graph.scan().unwrap()
    );
}

/// A state that changes one entity adds that entity's chunk and a manifest,
/// and nothing else.
#[tokio::test]
async fn a_commit_shares_what_it_did_not_change() {
    let (_dir, blobs) = blobs();
    let graph = graph();
    blobs
        .put_content(&Content::of(&graph).unwrap())
        .await
        .unwrap();
    let before = blobs.stored().await.unwrap();
    assert_eq!(before.len(), 4, "three chunks and a manifest");
    let page = graph.roots()[0];
    graph.create_block(Some(page), None, "new").unwrap();
    blobs
        .put_content(&Content::of(&graph).unwrap())
        .await
        .unwrap();
    assert_eq!(blobs.stored().await.unwrap().len(), 6);
}

/// The base is what `Graph::rebase` looks blocks up in by ID, so content from
/// another device that would make two blocks one, or that names an entity
/// other than the one its chunk holds, is refused rather than trusted.
#[tokio::test]
async fn a_base_that_confuses_blocks_is_refused() {
    let (_dir, blobs) = blobs();
    let content = Content::of(&graph()).unwrap();
    blobs.put_content(&content).await.unwrap();
    // Each entry is an entity's ID (12 bytes) and its chunk's hash (32), after
    // the tag and a one-byte count.
    let manifest = content.manifest();
    let start = manifest.len() - 3 * 44;
    let entry = |n: usize| start + n * 44..start + (n + 1) * 44;
    let mut swapped = manifest.clone();
    // The first two entities swap IDs, so each names the other's chunk.
    swapped[start..start + 12].copy_from_slice(&manifest[entry(1)][..12]);
    swapped[entry(1).start..entry(1).start + 12].copy_from_slice(&manifest[entry(0)][..12]);
    // The first chunk twice, so every ID in it appears twice.
    let mut repeated = manifest.clone();
    repeated.splice(entry(1), manifest[entry(0)].to_vec());
    for bad in [swapped, repeated] {
        let digest = blobs.put(bad).await.unwrap();
        assert!(matches!(
            blobs
                .read_base(Digest::from_bytes(*digest.as_bytes()))
                .await,
            Err(BlobError::Graph(Error::BadContent))
        ));
    }
}

/// A part that isn't here is reported as missing, by its hash, whichever it is.
#[tokio::test]
async fn a_missing_part_is_reported() {
    let (_dir, blobs) = blobs();
    let content = Content::of(&graph()).unwrap();
    let digest = blobs.put_content(&content).await.unwrap();
    let chunk = hash(content.chunks()[1].hash());
    blobs.delete(&BTreeSet::from([chunk])).await.unwrap();
    assert!(matches!(
        blobs.read_content(digest).await,
        Err(BlobError::Missing(h)) if h == chunk
    ));
    blobs.delete(&BTreeSet::from([hash(digest)])).await.unwrap();
    assert!(matches!(
        blobs.read_content(digest).await,
        Err(BlobError::Missing(h)) if h == hash(digest)
    ));
}

/// A blob that is there but isn't a manifest is refused, not trusted.
#[tokio::test]
async fn bytes_that_are_not_a_manifest_are_refused() {
    let (_dir, blobs) = blobs();
    let stray = blobs.put(&b"not a manifest"[..]).await.unwrap();
    let digest = Digest::from_bytes(*stray.as_bytes());
    assert!(matches!(
        blobs.read_content(digest).await,
        Err(BlobError::Graph(Error::BadContent))
    ));
}

/// A peer that has recorded some commits.
async fn recorded(edits: usize) -> (Peer, Vec<Content>) {
    let peer = Peer::new(Graph::new_as(NodeId::new(1)), Allowed::Any, "me");
    let mut states = Vec::new();
    for n in 0..edits {
        peer.graph()
            .create_block(None, None, &format!("page {n}"))
            .unwrap();
        peer.record_history(Vec::new()).await.unwrap();
        states.push(Content::of(peer.graph()).unwrap());
    }
    (peer, states)
}

/// What the point of it all is: a commit's state is still there once the op
/// log that would rebuild it has been dropped.
#[tokio::test]
async fn contents_outlive_the_op_log() {
    let (_dir, store) = blobs();
    let (peer, states) = recorded(4).await;
    peer.set_blobs(store.clone());
    let commits = peer.graph().commits();
    assert_eq!(commits.len(), states.len());
    // Writing the records is a change to the graph, for saving; writing
    // nothing is not.
    let mut changes = peer.subscribe();
    changes.borrow_and_update();
    let done = peer.write_contents(&commits).await.unwrap();
    assert!(changes.has_changed().unwrap());
    changes.borrow_and_update();
    peer.write_contents(&peer.graph().commits()).await.unwrap();
    assert!(!changes.has_changed().unwrap());
    assert_eq!(
        done,
        Written {
            written: 4,
            ..Written::default()
        }
    );

    // Compacting at the tip, as a device that everyone has caught up with would.
    let compacted = Graph::from_snapshot(
        &peer
            .graph()
            .shallow_snapshot(&peer.graph().version())
            .unwrap(),
    )
    .unwrap();
    let kept = compacted.commits();
    assert_eq!(kept.len(), 4);
    for (commit, state) in kept.iter().zip(&states) {
        let digest = commit.content.expect("its hash was recorded");
        assert_eq!(digest, state.hash());
        let read: Vec<_> = store
            .read_content(digest)
            .await
            .unwrap()
            .into_iter()
            .map(|e| (e.entity, e.blocks))
            .collect();
        assert_eq!(read, as_read(state));
    }
    // The earliest is out of the compacted replica's reach, so it is the blobs
    // that have it.
    assert!(matches!(
        compacted.content_at(&kept[0].version),
        Err(Error::BeforeHistory)
    ));
}

/// A remote hash first requests the manifest, then its chunks. If the
/// history is still here, the writer can fill those chunks without a peer.
#[tokio::test]
async fn recovery_follows_a_synced_manifest() {
    let (_dir, store) = blobs();
    let (peer, states) = recorded(1).await;
    let commit = peer.graph().commits().remove(0);
    let state = &states[0];
    peer.graph()
        .record_content(commit.key, state.hash())
        .unwrap();
    assert_eq!(peer.missing_blobs(&store).await, [hash(state.hash())]);
    store.put(state.manifest()).await.unwrap();
    assert_eq!(
        peer.missing_blobs(&store).await,
        [hash(state.chunks()[0].hash())]
    );
    let result = write_contents(peer.graph(), &store, &peer.graph().commits())
        .await
        .unwrap();
    assert_eq!(result.written, 1);
    assert!(peer.missing_blobs(&store).await.is_empty());
}

/// A manifest that can't be read leaves its chunks unknown, so it counts as
/// missing: otherwise the fetcher would see nothing wanted and stop retrying.
#[tokio::test]
async fn a_manifest_that_cannot_be_read_stays_wanted() {
    let (_dir, store) = blobs();
    let (peer, states) = recorded(1).await;
    let commit = peer.graph().commits().remove(0);
    let state = &states[0];
    peer.graph()
        .record_content(commit.key, state.hash())
        .unwrap();
    store.put(state.manifest()).await.unwrap();
    store.shutdown().await.unwrap();
    assert_eq!(peer.missing_blobs(&store).await, [hash(state.hash())]);
}

/// Every manifest is asked about at every change, and in a big graph reading
/// them all is slow, so one that was whole isn't read again, whichever of the
/// fetcher and the writer found it so. A closed store can't be read, which
/// shows it.
#[tokio::test]
async fn a_manifest_found_whole_is_not_read_again() {
    for by in ["the fetcher", "the writer"] {
        let (_dir, store) = blobs();
        let (peer, states) = recorded(1).await;
        let commit = peer.graph().commits().remove(0);
        let digest = store.put_content(&states[0]).await.unwrap();
        peer.graph().record_content(commit.key, digest).unwrap();
        if by == "the fetcher" {
            assert!(peer.missing_blobs(&store).await.is_empty());
        } else {
            let commits = peer.graph().commits();
            let done = write_contents(peer.graph(), &store, &commits).await;
            assert_eq!(done.unwrap().kept, 1);
        }
        store.shutdown().await.unwrap();
        assert!(peer.missing_blobs(&store).await.is_empty(), "{by}");
    }
}

/// Finding it whole is forgotten when something is deleted, and never said of
/// one that lacks a chunk.
#[tokio::test]
async fn a_chunk_deleted_since_is_missed() {
    let (_dir, store) = blobs();
    let (peer, states) = recorded(1).await;
    let commit = peer.graph().commits().remove(0);
    let digest = store.put_content(&states[0]).await.unwrap();
    peer.graph().record_content(commit.key, digest).unwrap();
    assert!(peer.missing_blobs(&store).await.is_empty());
    let chunk = hash(states[0].chunks()[0].hash());
    store.delete(&BTreeSet::from([chunk])).await.unwrap();
    for _ in 0..2 {
        assert_eq!(peer.missing_blobs(&store).await, [chunk]);
    }
    let commits = peer.graph().commits();
    let done = write_contents(peer.graph(), &store, &commits).await;
    assert_eq!(done.unwrap().written, 1, "the writer misses it too");
}

/// Overwrites a blob in the graph's file, as a failing disk would.
fn damage(dir: &tempfile::TempDir, blob: Hash) {
    let changed = rusqlite::Connection::open(dir.path().join("graph.quiddity"))
        .unwrap()
        .execute(
            "UPDATE blob SET data = zeroblob(length(data)) WHERE hash = ?1",
            [blob.as_bytes()],
        )
        .unwrap();
    assert_eq!(changed, 1);
}

/// A blob whose bytes are no longer the ones it was kept for counts as missing,
/// and is written again, whichever part of the content it is.
#[tokio::test]
async fn a_damaged_blob_is_missed_and_written_again() {
    for part in ["manifest", "chunk"] {
        let (dir, store) = blobs();
        let (peer, states) = recorded(1).await;
        let commit = peer.graph().commits().remove(0);
        let state = &states[0];
        let digest = store.put_content(state).await.unwrap();
        peer.graph().record_content(commit.key, digest).unwrap();
        let blob = hash(if part == "manifest" {
            digest
        } else {
            state.chunks()[0].hash()
        });
        damage(&dir, blob);

        assert_eq!(peer.missing_blobs(&store).await, [blob], "{part}");
        let commits = peer.graph().commits();
        let done = write_contents(peer.graph(), &store, &commits).await;
        assert_eq!(done.unwrap().written, 1, "{part}");
        assert!(peer.missing_blobs(&store).await.is_empty(), "{part}");
        assert_eq!(store.read_content(digest).await.unwrap().len(), 1);
    }
}

/// The hashes that prove a big blob's parts are kept beside it. If only they are
/// damaged, the blob itself is all there and nothing has to be got again.
#[tokio::test]
async fn a_damaged_proof_is_made_again() {
    let (dir, store) = blobs();
    let peer = Peer::new(Graph::new_as(NodeId::new(1)), Allowed::Any, "me");
    let page = "long ".repeat(10_000);
    peer.graph().create_block(None, None, &page).unwrap();
    peer.record_history(Vec::new()).await.unwrap();
    let commit = peer.graph().commits().remove(0);
    let state = Content::of(peer.graph()).unwrap();
    let digest = store.put_content(&state).await.unwrap();
    peer.graph().record_content(commit.key, digest).unwrap();
    let chunk = hash(state.chunks()[0].hash());
    let changed = rusqlite::Connection::open(dir.path().join("graph.quiddity"))
        .unwrap()
        .execute(
            "UPDATE blob SET outboard = zeroblob(length(outboard))
             WHERE hash = ?1 AND length(outboard) > 0",
            [chunk.as_bytes()],
        )
        .unwrap();
    assert_eq!(changed, 1);
    store.get(chunk).await.unwrap_err();

    assert!(peer.missing_blobs(&store).await.is_empty());
    assert_eq!(store.get(chunk).await.unwrap(), state.chunks()[0].bytes());
}

/// A recorded hash of something that isn't a content is no use to any device, so
/// nothing is fetched for it, and whoever can still rebuild the commit records
/// the right one. That goes for a chunk that holds another entity, too.
#[tokio::test]
async fn a_record_of_nonsense_is_corrected() {
    for what in ["neither", "a chunk of another entity", "a chunk of nothing"] {
        let (_dir, store) = blobs();
        let (peer, states) = recorded(1).await;
        let commit = peer.graph().commits().remove(0);
        let state = &states[0];
        let wrong = if what == "neither" {
            store.put("not a manifest").await.unwrap()
        } else {
            // The right manifest, but for the hash of its one chunk, which is
            // its last 32 bytes.
            let chunk = if what == "a chunk of nothing" {
                store.put("not a chunk").await.unwrap()
            } else {
                let other = Content::of(&graph()).unwrap();
                store.put_content(&other).await.unwrap();
                hash(other.chunks()[1].hash())
            };
            let mut manifest = state.manifest().clone();
            let at = manifest.len() - 32;
            manifest[at..].copy_from_slice(chunk.as_bytes());
            store.put(manifest).await.unwrap()
        };
        let wrong = Digest::from_bytes(*wrong.as_bytes());
        peer.graph().record_content(commit.key, wrong).unwrap();
        assert!(peer.missing_blobs(&store).await.is_empty(), "{what}");

        let done = write_contents(peer.graph(), &store, &peer.graph().commits())
            .await
            .unwrap();
        assert_eq!((done.written, done.disagreed), (1, 0), "{what}");
        assert_eq!(peer.graph().commits()[0].content, Some(state.hash()));
        assert!(peer.missing_blobs(&store).await.is_empty(), "{what}");
    }
}

/// What `write_contents` says it did, for each way a commit can stand.
#[tokio::test]
async fn it_says_what_it_did_for_each_commit() {
    let (_dir, store) = blobs();
    let (peer, _) = recorded(3).await;
    let graph = peer.graph();
    let commits = graph.commits();

    // Written, and then kept.
    let first = write_contents(graph, &store, &commits[..1]).await.unwrap();
    assert_eq!((first.written, first.kept), (1, 0));
    let again = write_contents(graph, &store, &graph.commits()[..1])
        .await
        .unwrap();
    assert_eq!((again.written, again.kept), (0, 1));

    // Another device recorded the hash but its blobs aren't here: written here
    // too, and the record is as it was.
    let state = graph.content_at(&commits[1].version).unwrap();
    let mut told = commits[1].clone();
    told.content = Some(state.hash());
    let remote = Graph::from_snapshot(&graph.snapshot().unwrap()).unwrap();
    let theirs = write_contents(&remote, &store, &[told.clone()])
        .await
        .unwrap();
    assert_eq!((theirs.written, theirs.kept), (1, 0));
    assert!(store.has(hash(state.hash())).await.unwrap());

    // A record that names other content than was rebuilt is left alone.
    let mut wrong: Commit = commits[2].clone();
    wrong.content = Some(Digest::from_bytes([7; 32]));
    let wrongly = write_contents(graph, &store, &[wrong]).await.unwrap();
    assert_eq!((wrongly.disagreed, wrongly.written), (1, 0));
    assert_eq!(graph.commits()[2].content, None);

    // A record another task wrote since the commits were read is not this
    // call's to count as written: it is kept if it agrees, and disagreed with
    // if not.
    let stale = |commit: &Commit| Commit {
        content: None,
        ..commit.clone()
    };
    let agreed = write_contents(graph, &store, &[stale(&graph.commits()[0])])
        .await
        .unwrap();
    assert_eq!((agreed.written, agreed.kept, agreed.disagreed), (1, 0, 0));
    let before = graph.commits()[2].clone();
    graph
        .record_content(before.key, Digest::from_bytes([9; 32]))
        .unwrap();
    let raced = write_contents(graph, &store, &[stale(&before)])
        .await
        .unwrap();
    assert_eq!((raced.disagreed, raced.written), (1, 0));
    // Another commit's different record is no reason to disagree about this
    // one, whose record is what was rebuilt.
    let unrelated = write_contents(graph, &store, &[stale(&graph.commits()[0])])
        .await
        .unwrap();
    assert_eq!((unrelated.disagreed, unrelated.written), (0, 1));

    // A record whose manifest is there but can't be read doesn't stop the
    // commits after it: this one is written again, and the rest are written.
    let stray = store.put(&b"not a manifest"[..]).await.unwrap();
    let (broken, after) = (graph.commits()[1].clone(), graph.commits()[0].clone());
    let stray = Commit {
        content: Some(Digest::from_bytes(*stray.as_bytes())),
        ..broken
    };
    let skipped = write_contents(graph, &store, &[stray, stale(&after)])
        .await
        .unwrap();
    assert_eq!((skipped.disagreed, skipped.written), (1, 1));

    // A commit this replica can't rebuild is counted, not an error.
    let compacted =
        Graph::from_snapshot(&graph.shallow_snapshot(&graph.version()).unwrap()).unwrap();
    let (_other, fresh) = blobs();
    let lost = write_contents(&compacted, &fresh, &compacted.commits()[..1])
        .await
        .unwrap();
    assert_eq!((lost.unavailable, lost.written), (1, 0));
}

/// A peer with nowhere to keep blobs writes nothing.
#[tokio::test]
async fn a_peer_without_a_store_writes_nothing() {
    let (peer, _) = recorded(2).await;
    let commits = peer.graph().commits();
    assert_eq!(
        peer.write_contents(&commits).await.unwrap(),
        Written::default()
    );
    assert!(peer.graph().commits().iter().all(|c| c.content.is_none()));
}

/// A manifest that is here with a chunk gone is not content that is kept: it is
/// written again, as long as the graph can still rebuild it.
#[tokio::test]
async fn a_commit_with_a_chunk_missing_is_written_again() {
    let (_dir, store) = blobs();
    let (peer, states) = recorded(2).await;
    let graph = peer.graph();
    write_contents(graph, &store, &graph.commits())
        .await
        .unwrap();
    let digest = states[1].hash();
    let chunk = hash(states[1].chunks()[0].hash());
    store.delete(&BTreeSet::from([chunk])).await.unwrap();
    assert!(store.read_content(digest).await.is_err());
    let done = write_contents(graph, &store, &graph.commits())
        .await
        .unwrap();
    assert_eq!((done.written, done.kept), (1, 1));
    assert!(store.read_content(digest).await.is_ok());
}

/// A commit's changes are told an entity at a time, each by the name it had
/// then, and a first commit adds everything.
#[tokio::test]
async fn a_commit_says_what_it_did_to_each_entity() {
    use quiddity_core::Session;
    use quiddity_node::history_blobs::{BlockChange, commit_changes};

    let (_dir, blobs) = blobs();
    let graph = Graph::new_as(NodeId::new(1));
    let page = graph.create_block(None, None, "Page").unwrap();
    let doomed = graph.create_block(None, None, " Doomed \nmore").unwrap();
    let gone = graph.create_block(Some(page), None, "gone").unwrap();
    let edited = graph.create_block(Some(page), None, "before").unwrap();
    let still = graph.create_block(None, None, "Still").unwrap();
    graph.commit();
    let mut keys = Vec::new();
    let mut commit = |session| {
        let now = "2026-10-01T00:00:00Z".parse().unwrap();
        let cut = graph.cut_commits(NodeId::new(1), session, now).unwrap();
        for c in &cut {
            graph.record_commit(c).unwrap();
        }
        keys.push(cut.last().unwrap().key);
        // Only the last of them is left, so the next is measured from it.
        let folded: Vec<_> = cut.iter().rev().skip(1).map(|c| c.key).collect();
        graph.fold_commits(&folded).unwrap();
    };
    commit(Session::Begins);
    graph.set_text(page, "Page renamed").unwrap();
    graph.set_text(edited, "after").unwrap();
    graph.delete_block(gone).unwrap();
    graph.delete_block(doomed).unwrap();
    let added = graph.create_block(Some(page), None, "new").unwrap();
    graph.commit();
    commit(Session::Continues);
    write_contents(&graph, &blobs, &graph.commits())
        .await
        .unwrap();

    let first = commit_changes(&graph, &blobs, keys[0]).await.unwrap();
    assert_eq!(first.from, None);
    assert_eq!(first.changes.len(), 5);
    assert!(
        first
            .changes
            .iter()
            .all(|(_, c)| matches!(c, BlockChange::Added { .. }))
    );
    assert_eq!(first.names[&page], "Page");
    assert_eq!(first.names[&still], "Still");

    let second = commit_changes(&graph, &blobs, keys[1]).await.unwrap();
    assert_eq!(second.from, Some(keys[0]));
    let text = String::from;
    assert_eq!(
        second.changes,
        [
            (
                page,
                BlockChange::Edited {
                    entity: page,
                    from: text("Page"),
                    to: text("Page renamed"),
                }
            ),
            (
                gone,
                BlockChange::Removed {
                    entity: page,
                    text: text("gone"),
                }
            ),
            (
                edited,
                BlockChange::Edited {
                    entity: page,
                    from: text("before"),
                    to: text("after"),
                }
            ),
            (
                added,
                BlockChange::Added {
                    entity: page,
                    text: text("new"),
                }
            ),
            (
                doomed,
                BlockChange::Removed {
                    entity: doomed,
                    text: text(" Doomed \nmore"),
                }
            ),
        ],
        "an entity at a time, though the deleted one was made before the blocks"
    );
    assert_eq!(
        second.names.into_iter().collect::<Vec<_>>(),
        [(page, text("Page renamed")), (doomed, text("Doomed"))],
        "only those it touched"
    );
}

/// What a commit changed is read from the blobs once compaction has dropped
/// the op log that made it, measured from the commit before it.
#[tokio::test]
async fn a_commits_changes_are_read_after_its_op_log_is_gone() {
    use quiddity_core::Session;
    use quiddity_node::history_blobs::{BlockChange, CommitChangesError, commit_changes};

    let (_dir, blobs) = blobs();
    let graph = Graph::new_as(NodeId::new(1));
    let page = graph.create_block(None, None, "Page").unwrap();
    graph.commit();
    let now = "2026-10-01T00:00:00Z".parse().unwrap();
    let mut first = graph
        .cut_commits(NodeId::new(1), Session::Begins, now)
        .unwrap();
    for c in &first {
        graph.record_commit(c).unwrap();
    }
    graph.set_text(page, "Page edited").unwrap();
    graph.commit();
    let second = graph
        .cut_commits(NodeId::new(1), Session::Continues, now)
        .unwrap();
    for c in &second {
        graph.record_commit(c).unwrap();
    }
    let all = graph.commits();
    write_contents(&graph, &blobs, &all).await.unwrap();

    let compacted =
        Graph::from_snapshot(&graph.shallow_snapshot(&graph.version()).unwrap()).unwrap();
    assert!(compacted.content_at(&first.pop().unwrap().version).is_err());

    let last = second.last().unwrap().key;
    let read = commit_changes(&compacted, &blobs, last).await.unwrap();
    assert_eq!(
        read.from,
        Some(compacted.commits().iter().rev().nth(1).unwrap().key)
    );
    assert_eq!(
        read.changes,
        [(
            page,
            BlockChange::Edited {
                entity: page,
                from: "Page".into(),
                to: "Page edited".into()
            }
        )]
    );

    // The UI reads it as JSON, with IDs as strings and each change tagged.
    let json = serde_json::to_value(quiddity_node::CommitChangesReport::from(read)).unwrap();
    assert_eq!(
        json["changes"],
        serde_json::json!([{
            "kind": "edited",
            "block": page.to_string(),
            "entity": page.to_string(),
            "from": "Page",
            "to": "Page edited",
        }])
    );
    assert!(json["from"].is_string());

    let missing = quiddity_core::CommitKey {
        node: NodeId::new(9),
        count: 1,
    };
    assert!(matches!(
        commit_changes(&compacted, &blobs, missing).await,
        Err(CommitChangesError::NoSuchCommit(k)) if k == missing
    ));
}

/// A commit with no parent adds everything it holds, and one whose content
/// isn't written yet says so, rather than reporting everything as new.
#[tokio::test]
async fn a_first_commit_adds_everything_and_unwritten_content_is_reported() {
    use quiddity_core::Session;
    use quiddity_node::history_blobs::{BlockChange, CommitChangesError, commit_changes};

    let (_dir, blobs) = blobs();
    let graph = graph();
    let now = "2026-10-01T00:00:00Z".parse().unwrap();
    let cut = graph
        .cut_commits(NodeId::new(1), Session::Begins, now)
        .unwrap();
    for c in &cut {
        graph.record_commit(c).unwrap();
    }
    let key = cut[0].key;
    assert!(matches!(
        commit_changes(&graph, &blobs, key).await,
        Err(CommitChangesError::NoContent(k)) if k == key
    ));

    write_contents(&graph, &blobs, &graph.commits())
        .await
        .unwrap();
    let read = commit_changes(&graph, &blobs, key).await.unwrap();
    assert_eq!(read.from, None);
    assert_eq!(read.changes.len(), 6, "three pages and their children");
    assert!(
        read.changes
            .iter()
            .all(|(_, c)| matches!(c, BlockChange::Added { .. }))
    );
}

/// Added and removed blocks are told apart in what the UI reads.
#[test]
fn the_report_tags_each_kind_of_change() {
    use quiddity_node::{BlockChange, ChangeReport, CommitChanges, CommitChangesReport};

    let graph = Graph::new_as(NodeId::new(1));
    let a = graph.create_block(None, None, "a").unwrap();
    let b = graph.create_block(None, None, "b").unwrap();
    let report = CommitChangesReport::from(CommitChanges {
        from: None,
        names: [(a, "new".to_owned())].into(),
        changes: vec![
            (
                a,
                BlockChange::Added {
                    entity: a,
                    text: "new".into(),
                },
            ),
            (
                b,
                BlockChange::Removed {
                    entity: b,
                    text: "old".into(),
                },
            ),
        ],
    });
    assert_eq!(report.from, None);
    assert_eq!(report.names, [(a.to_string(), "new".to_owned())].into());
    assert_eq!(
        report.changes,
        [
            ChangeReport::Added {
                block: a.to_string(),
                entity: a.to_string(),
                text: "new".into()
            },
            ChangeReport::Removed {
                block: b.to_string(),
                entity: b.to_string(),
                text: "old".into()
            },
        ]
    );
}

/// The peer reads a commit's changes by its key as the audit log writes it,
/// and says plainly when it can't: no key, no commit, no blob store, no content.
#[tokio::test]
async fn a_peer_reads_a_commits_changes_by_its_key() {
    use quiddity_node::{ChangeReport, CommitChangesError};

    let (peer, _) = recorded(2).await;
    let commits = peer.graph().commits();
    let last = commits.last().unwrap().key;

    assert!(matches!(
        peer.commit_changes(&last.to_string()).await,
        Err(CommitChangesError::NoBlobs)
    ));
    let (_dir, blobs) = blobs();
    peer.set_blobs(blobs);
    assert!(matches!(
        peer.commit_changes(&last.to_string()).await,
        Err(CommitChangesError::NoContent(_))
    ));
    assert!(matches!(
        peer.commit_changes("not a key").await,
        Err(CommitChangesError::NotACommit(s)) if s == "not a key"
    ));

    peer.write_contents(&commits).await.unwrap();
    let report = peer.commit_changes(&last.to_string()).await.unwrap();
    assert!(report.from.is_some());
    assert!(matches!(report.changes[..], [ChangeReport::Added { .. }]));
}
