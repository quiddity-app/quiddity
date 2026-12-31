//! Reading the generation the store can fall back to.

mod common;

use rusqlite::Connection;

#[tokio::test]
async fn the_previous_generation_requires_its_whole_log() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("graph.quiddity");
    let reader = common::store(&path);
    let graph = reader.init(false).await.unwrap();
    assert!(reader.previous().await.unwrap().is_none());

    let db = Connection::open(&path).unwrap();
    let base = graph.version();
    db.execute(
        "INSERT INTO snapshot (id, data) VALUES (2, ?1)",
        [graph.snapshot().unwrap()],
    )
    .unwrap();

    let block = graph.create_block(None, None, "first").unwrap();
    graph.commit();
    let middle = graph.version();
    let first = graph.updates_since(&base).unwrap();
    graph.set_text(block, "second").unwrap();
    graph.commit();
    let second = graph.updates_since(&middle).unwrap();
    for (seq, update) in [(1, first), (2, second)] {
        db.execute(
            "INSERT INTO update_log (generation, seq, data) VALUES (2, ?1, ?2)",
            rusqlite::params![seq, update],
        )
        .unwrap();
    }

    let previous = reader.previous().await.unwrap().unwrap();
    assert_eq!(previous.version(), graph.version());
    assert_eq!(previous.text(block).unwrap(), "second");

    db.execute(
        "UPDATE update_log SET data = x'00' WHERE generation = 2 AND seq = 2",
        [],
    )
    .unwrap();
    assert!(reader.previous().await.unwrap().is_none());
}
