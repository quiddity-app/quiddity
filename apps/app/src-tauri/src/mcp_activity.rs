//! What assistants have done through the MCP server, for the person to read
//! under Settings → Debugging.
//!
//! The log is a file beside the graph it is about: it belongs to this device
//! and is never synced. It is kept small, by dropping the oldest calls and
//! cutting long texts short, and it holds what each call changed as it was at
//! the time, so that it can still be read after history is compacted. The API
//! key is never written to it.

#![cfg_attr(
    not(desktop),
    allow(
        dead_code,
        reason = "only the desktop serves, so only it has calls to log"
    )
)]

use crate::private_file;
use jiff::Timestamp;
use quiddity_core::{BlockChange, BlockId, BlockThen, ChangedBlock, Graph, Index, Place};
use quiddity_node::Peer;
use quiddity_node::mcp::Call;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use tokio::spawn;

/// The file the log is kept in, in the graph's directory.
const FILE: &str = "mcp-activity.json";

/// How much is kept.
#[derive(Debug, Clone, Copy)]
struct Limits {
    calls: usize,
    /// Of the whole file.
    bytes: usize,
    /// Changed blocks listed for one call.
    blocks: usize,
    /// Characters of any one piece of text.
    text: usize,
}

const LIMITS: Limits = Limits {
    calls: 200,
    bytes: 2 * 1024 * 1024,
    blocks: 100,
    text: 2000,
};

/// Held while the file is read and written again, or removed.
static WRITING: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));

/// The calls logged in `dir`, oldest first. A log that can't be read is none:
/// it is only a record, and the next call starts it again.
pub fn read(dir: &Path) -> Vec<Value> {
    let path = dir.join(FILE);
    let read = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => Err(e.to_string()),
    };
    read.unwrap_or_else(|why| {
        tracing::warn!(%why, path = %path.display(), "the MCP activity log is unreadable");
        Vec::new()
    })
}

/// Forgets every call logged in `dir`.
pub async fn clear(dir: &Path) -> std::io::Result<()> {
    let _writing = WRITING.lock().await;
    match std::fs::remove_file(dir.join(FILE)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Adds `call`, made on `graph`, to the log in `dir`, leaving out `key`.
pub fn record_non_blocking(dir: PathBuf, peer: Peer, key: String, call: Call) {
    spawn(record_peer(dir, peer, key, call));
}

/// Adds `call`, made on `graph`, to the log in `dir`, leaving out `key`.
pub async fn record_peer(dir: PathBuf, peer: Peer, key: String, call: Call) {
    record(dir, peer.graph(), &key, call).await;
}
/// Adds `call`, made on `graph`, to the log in `dir`, leaving out `key`.
pub async fn record(dir: PathBuf, graph: &Graph, key: &str, call: Call) {
    let entry = entry(&graph, key, Timestamp::now(), call, LIMITS);
    if let Err(e) = append(&dir, entry, LIMITS).await {
        tracing::warn!(error = %e, "couldn't log an MCP call");
    }
}

async fn append(dir: &Path, entry: Value, limits: Limits) -> std::io::Result<()> {
    let _writing = WRITING.lock().await;
    let mut entries = read(dir);
    entries.push(entry);
    // Newest first, keeping as many as fit; the newest is kept whatever its size.
    let mut size = 0;
    let fit = entries
        .iter()
        .rev()
        .take(limits.calls)
        .take_while(|entry| {
            size += entry.to_string().len() + 1;
            size <= limits.bytes
        })
        .count()
        .max(1);
    entries.drain(..entries.len() - fit);
    Ok(private_file::write(&dir.join(FILE), &serde_json::to_vec(&entries)?).await?)
}

/// `call` as it is logged, in the shape the UI reads (`McpCall`).
fn entry(graph: &Graph, key: &str, at: Timestamp, call: Call, limits: Limits) -> Value {
    let contents = call.changes.map(|changes| {
        let index = Index::build(graph)
            .inspect_err(|e| tracing::warn!(error = %e, "couldn't name the pages changed"))
            .ok();
        let total = changes.len();
        let changes: Vec<Value> = changes
            .into_iter()
            .take(limits.blocks)
            .map(|changed| block_changed(graph, index.as_ref(), changed))
            .collect();
        json!({ "changes": changes, "total": total, "elsewhere": 0 })
    });
    let mut entry = json!({
        "at": at.as_millisecond(),
        "client": call.client,
        "tool": call.tool,
        "arguments": call.arguments,
        "error": call.error,
        "contents": contents,
    });
    tidy(&mut entry, key, limits.text);
    entry
}

/// Takes `key` out of every string in `value`, then cuts each to `most`
/// characters.
fn tidy(value: &mut Value, key: &str, most: usize) {
    match value {
        Value::String(text) => {
            if !key.is_empty() && text.contains(key) {
                *text = text.replace(key, "[API key]");
            }
            if let Some((end, _)) = text.char_indices().nth(most) {
                text.truncate(end);
                text.push('…');
            }
        }
        Value::Array(values) => values.iter_mut().for_each(|v| tidy(v, key, most)),
        Value::Object(map) => map.values_mut().for_each(|v| tidy(v, key, most)),
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

fn block_changed(graph: &Graph, index: Option<&Index>, changed: ChangedBlock) -> Value {
    let change = match changed.change {
        BlockChange::Added { text } => json!({ "kind": "added", "text": text }),
        BlockChange::Removed { text } => json!({ "kind": "removed", "text": text }),
        BlockChange::Edited { from, to } => json!({ "kind": "edited", "from": from, "to": to }),
        BlockChange::Moved { text, from, to } => json!({
            "kind": "moved",
            "text": text,
            "from": place(graph, index, from),
            "to": place(graph, index, to),
        }),
        BlockChange::Trashed { text } => json!({ "kind": "trashed", "text": text }),
        BlockChange::Restored { text } => json!({ "kind": "restored", "text": text }),
    };
    json!({
        "block": changed.block.to_string(),
        "entity": entity(graph, index, &changed.entity),
        "change": change,
    })
}

/// An entity by its name, or by what it said if it has none now. One in the
/// trash has no page to link to.
fn entity(graph: &Graph, index: Option<&Index>, then: &BlockThen) -> Value {
    let id: BlockId = then.id;
    let now = index
        .filter(|_| graph.contains(id) && !graph.is_trashed(id))
        .and_then(|index| index.entity(id));
    let title = now.map_or_else(
        || then.text.lines().next().unwrap_or_default(),
        |info| info.name.as_str(),
    );
    json!({ "id": id.to_string(), "title": title, "live": now.is_some() })
}

fn place(graph: &Graph, index: Option<&Index>, place: Place) -> Value {
    json!({
        "entity": entity(graph, index, &place.entity),
        "parent": place
            .parent
            .map(|p| json!({ "id": p.id.to_string(), "text": p.text })),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(tool: &str, changes: Option<Vec<ChangedBlock>>) -> Call {
        Call {
            client: Some("an agent".to_owned()),
            tool: tool.to_owned(),
            arguments: serde_json::Map::new(),
            error: None,
            changes,
        }
    }

    fn tools(dir: &Path) -> Vec<String> {
        read(dir)
            .iter()
            .map(|e| e["tool"].as_str().unwrap_or_default().to_owned())
            .collect()
    }

    #[tokio::test]
    async fn a_call_is_kept_with_what_it_changed() {
        let graph = Graph::new();
        let page = graph.create_block(None, None, "Summit").unwrap();
        let block = graph.create_block(Some(page), None, "Met Jane").unwrap();
        graph.commit();
        let then = BlockThen {
            id: page,
            text: "Summit".to_owned(),
        };
        let added = ChangedBlock {
            block,
            entity: then,
            change: BlockChange::Added {
                text: "Met Jane".to_owned(),
            },
        };
        let dir = tempfile::tempdir().unwrap();
        record(
            dir.path().to_path_buf(),
            &graph,
            "sesame",
            call("append_to_page", Some(vec![added])),
        )
        .await;
        let kept = read(dir.path());
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0]["client"], "an agent");
        assert_eq!(kept[0]["error"], Value::Null);
        assert!(kept[0]["at"].as_i64().unwrap() > 0);
        assert_eq!(
            kept[0]["contents"],
            json!({
                "total": 1,
                "elsewhere": 0,
                "changes": [{
                    "block": block.to_string(),
                    "entity": { "id": page.to_string(), "title": "Summit", "live": true },
                    "change": { "kind": "added", "text": "Met Jane" },
                }],
            })
        );
        clear(dir.path()).await.unwrap();
        assert!(read(dir.path()).is_empty());
        // Clearing what isn't there is fine.
        clear(dir.path()).await.unwrap();
    }

    #[test]
    fn changes_that_could_not_be_read_are_not_said_to_be_none() {
        let entry = entry(
            &Graph::new(),
            "",
            Timestamp::UNIX_EPOCH,
            call("x", None),
            LIMITS,
        );
        assert_eq!(entry["contents"], Value::Null);
        assert_eq!(entry["at"], 0);
    }

    #[test]
    fn an_entity_that_has_gone_is_named_by_what_it_said() {
        let graph = Graph::new();
        let page = graph.create_block(None, None, "Old\nmore").unwrap();
        let index = Index::build(&graph).unwrap();
        graph.delete_block(page).unwrap();
        let then = BlockThen {
            id: page,
            text: "Old\nmore".to_owned(),
        };
        assert_eq!(
            entity(&graph, Some(&index), &then),
            json!({ "id": page.to_string(), "title": "Old", "live": false })
        );
    }

    #[test]
    fn the_key_is_never_kept_and_long_text_is_cut() {
        let mut value = json!({ "a": ["say sesame twice: sesame"], "éééé": "éééé", "n": 1 });
        tidy(&mut value, "sesame", 100);
        assert_eq!(value["a"][0], "say [API key] twice: [API key]");
        assert_eq!(value["éééé"], "éééé");
        tidy(&mut value, "", 3);
        assert_eq!(value["éééé"], "ééé…");
        assert_eq!(value["n"], 1);
    }

    #[tokio::test]
    async fn the_oldest_calls_go_first() {
        let dir = tempfile::tempdir().unwrap();
        let few = Limits { calls: 2, ..LIMITS };
        for tool in ["a", "b", "c"] {
            append(dir.path(), json!({ "tool": tool }), few)
                .await
                .unwrap();
        }
        assert_eq!(tools(dir.path()), ["b", "c"]);
        // Each is 12 bytes and a comma: room for one.
        let small = Limits {
            bytes: 20,
            ..LIMITS
        };
        append(dir.path(), json!({ "tool": "d" }), small)
            .await
            .unwrap();
        assert_eq!(tools(dir.path()), ["d"]);
        // The newest is kept even if it alone is too big.
        let tiny = Limits { bytes: 1, ..LIMITS };
        append(dir.path(), json!({ "tool": "e" }), tiny)
            .await
            .unwrap();
        assert_eq!(tools(dir.path()), ["e"]);
    }

    #[tokio::test]
    async fn a_damaged_log_starts_again() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), b"[{").unwrap();
        assert!(read(dir.path()).is_empty());
        append(dir.path(), json!({ "tool": "a" }), LIMITS)
            .await
            .unwrap();
        assert_eq!(tools(dir.path()), ["a"]);
    }
}
