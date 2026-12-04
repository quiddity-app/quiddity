//! A graph's state written down in a form of Quiddity's own, and hashed.
//!
//! Loro's snapshots aren't the same bytes from two replicas that hold the same
//! state, so nothing that must agree across devices can be a hash of one. This
//! is a [`Content`]: a manifest of the graph's entities, each pointing at a
//! [`Chunk`] that holds that entity's outline with every block's ID. Both are
//! hashed with [BLAKE3](https://github.com/BLAKE3-team/BLAKE3), so replicas
//! that hold the same changes, imported in any order, make the same content and
//! the same hash, and a state that changes one entity shares every other
//! entity's chunk with the one before it.

use std::fmt;

use crate::{BlockId, Graph, Result};

/// Domain separation: a chunk's hash can't be taken for a manifest's.
const CHUNK_CONTEXT: &str = "quiddity 2026 history chunk v1";
const MANIFEST_CONTEXT: &str = "quiddity 2026 history manifest v1";

/// A BLAKE3 hash.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Digest([u8; 32]);

impl Digest {
    #[must_use]
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    #[must_use]
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    #[must_use]
    pub fn to_hex(&self) -> String {
        blake3::Hash::from_bytes(self.0).to_hex().to_string()
    }
}

impl fmt::Debug for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Digest({})", self.to_hex())
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

fn digest(context: &str, bytes: &[u8]) -> Digest {
    let mut hasher = blake3::Hasher::new_derive_key(context);
    hasher.update(bytes);
    Digest(*hasher.finalize().as_bytes())
}

/// One entity's outline: its blocks depth first, each as its ID, its depth
/// below the entity, and its text.
///
/// The encoding is fixed, and so are the hashes of it: changing it changes
/// every hash ever recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    entity: BlockId,
    bytes: Vec<u8>,
    hash: Digest,
}

impl Chunk {
    /// The entity's root block.
    #[must_use]
    pub fn entity(&self) -> BlockId {
        self.entity
    }

    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    #[must_use]
    pub fn hash(&self) -> Digest {
        self.hash
    }
}

/// The whole graph: its chunks in document order, and the manifest that lists
/// them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Content {
    chunks: Vec<Chunk>,
}

impl Content {
    /// The graph as it is now, including anything not yet committed.
    pub fn of(graph: &Graph) -> Result<Self> {
        // Depth is worked out from parents, since a scan is in document order
        // and a block's parent always comes before it.
        let mut chunks: Vec<(BlockId, Vec<u8>)> = Vec::new();
        let mut path: Vec<BlockId> = Vec::new();
        for block in graph.scan()? {
            match block.parent {
                None => {
                    path.clear();
                    chunks.push((block.id, Vec::new()));
                }
                Some(parent) => {
                    // The block is a child of something on the path to the
                    // previous block, which it replaces from there down.
                    let depth = path.iter().rposition(|&p| p == parent).map_or(0, |d| d + 1);
                    path.truncate(depth);
                }
            }
            path.push(block.id);
            if let Some((_, bytes)) = chunks.last_mut() {
                write_block(bytes, block.id, path.len() - 1, &block.text);
            }
        }
        Ok(Self {
            chunks: chunks
                .into_iter()
                .map(|(entity, bytes)| Chunk {
                    entity,
                    hash: digest(CHUNK_CONTEXT, &bytes),
                    bytes,
                })
                .collect(),
        })
    }

    #[must_use]
    pub fn chunks(&self) -> &[Chunk] {
        &self.chunks
    }

    /// The list of entities and their chunks' hashes, which is what the
    /// content's hash is of.
    #[must_use]
    pub fn manifest(&self) -> Vec<u8> {
        let mut out = Vec::new();
        write_len(&mut out, self.chunks.len());
        for chunk in &self.chunks {
            write_id(&mut out, chunk.entity);
            out.extend_from_slice(chunk.hash.as_bytes());
        }
        out
    }

    /// Identifies the state: equal for graphs with the same blocks, IDs, text
    /// and order, and nothing else.
    #[must_use]
    pub fn hash(&self) -> Digest {
        digest(MANIFEST_CONTEXT, &self.manifest())
    }
}

fn write_block(out: &mut Vec<u8>, id: BlockId, depth: usize, text: &str) {
    write_id(out, id);
    write_len(out, depth);
    write_len(out, text.len());
    out.extend_from_slice(text.as_bytes());
}

/// A block's ID as its node and counter, fixed width and little-endian.
fn write_id(out: &mut Vec<u8>, id: BlockId) {
    let (node, counter) = id.parts();
    out.extend_from_slice(&node.to_le_bytes());
    out.extend_from_slice(&counter.to_le_bytes());
}

/// A length as a LEB128 varint, so that no two sequences of fields can be
/// written the same way.
fn write_len(out: &mut Vec<u8>, len: usize) {
    // Seven bits at a time, low first. `low` is under 0x80, so adding the
    // continuation bit is setting it. A recursion, not a loop, so that a
    // mutant of the test for the last byte fails a test instead of looping.
    let low = u8::try_from(len & 0x7f).expect("seven bits fit a byte");
    let rest = len >> 7;
    if rest == 0 {
        out.push(low);
    } else {
        out.push(low + 0x80);
        write_len(out, rest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varints_are_leb128() {
        let mut out = Vec::new();
        for n in [0, 1, 127, 128, 300] {
            write_len(&mut out, n);
        }
        assert_eq!(out, [0, 1, 127, 0x80, 1, 0xac, 2]);
    }

    #[test]
    fn a_change_to_one_entity_leaves_the_other_chunks_alone() -> Result<()> {
        let graph = Graph::new();
        let a = graph.create_block(None, None, "A")?;
        graph.create_block(Some(a), None, "child")?;
        let b = graph.create_block(None, None, "B")?;
        let before = Content::of(&graph)?;
        graph.create_block(Some(b), None, "new")?;
        let after = Content::of(&graph)?;
        assert_eq!(before.chunks()[0], after.chunks()[0]);
        assert_ne!(before.chunks()[1].hash(), after.chunks()[1].hash());
        assert_ne!(before.hash(), after.hash());
        Ok(())
    }

    #[test]
    fn nesting_is_part_of_the_content() -> Result<()> {
        let nested = Graph::new_as(crate::NodeId::new(1));
        let page = nested.create_block(None, None, "P")?;
        let one = nested.create_block(Some(page), None, "x")?;
        nested.create_block(Some(one), None, "y")?;
        let flat = Graph::new_as(crate::NodeId::new(1));
        let page = flat.create_block(None, None, "P")?;
        flat.create_block(Some(page), None, "x")?;
        flat.create_block(Some(page), None, "y")?;
        assert_ne!(Content::of(&nested)?.hash(), Content::of(&flat)?.hash());
        Ok(())
    }

    /// A chunk is each block of the entity in order, with its depth below the
    /// entity: back to a shallower depth after a deeper one, and a new chunk
    /// for each root.
    #[test]
    fn a_chunk_is_the_entitys_blocks_with_their_depths() -> Result<()> {
        let graph = Graph::new_as(crate::NodeId::new(1));
        let page = graph.create_block(None, None, "P")?;
        let one = graph.create_block(Some(page), None, "x")?;
        let two = graph.create_block(Some(one), None, "y")?;
        let three = graph.create_block(Some(two), None, "w")?;
        let four = graph.create_block(Some(page), None, "z")?;
        let other = graph.create_block(None, None, "Q")?;
        let content = Content::of(&graph)?;
        let mut expected = Vec::new();
        for (block, depth, text) in [
            (page, 0, "P"),
            (one, 1, "x"),
            (two, 2, "y"),
            (three, 3, "w"),
            (four, 1, "z"),
        ] {
            write_block(&mut expected, block, depth, text);
        }
        assert_eq!(content.chunks()[0].bytes(), expected);
        assert_eq!(content.chunks()[0].entity(), page);
        let mut expected = Vec::new();
        write_block(&mut expected, other, 0, "Q");
        assert_eq!(content.chunks()[1].bytes(), expected);
        assert_eq!(content.chunks()[1].hash(), digest(CHUNK_CONTEXT, &expected));
        Ok(())
    }

    /// The v1 encoding, byte for byte. Hashes recorded in history are of
    /// these bytes, so a change that breaks this test breaks every one of
    /// them: version the encoding instead.
    #[test]
    fn the_v1_encoding_is_pinned() -> Result<()> {
        let (page, child): (BlockId, BlockId) = ("2@1".parse()?, "300@258".parse()?);
        let mut bytes = Vec::new();
        write_block(&mut bytes, page, 0, "A");
        write_block(&mut bytes, child, 1, "bé");
        // Each block: node (8 bytes, little-endian), counter (4, likewise),
        // depth and the text's length as varints, and the text.
        let expected: &[u8] = &[
            1, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 1, b'A', //
            2, 1, 0, 0, 0, 0, 0, 0, 44, 1, 0, 0, 1, 3, b'b', 0xc3, 0xa9,
        ];
        assert_eq!(bytes, expected);
        let chunk = Chunk {
            entity: page,
            hash: digest(CHUNK_CONTEXT, &bytes),
            bytes,
        };
        assert_eq!(
            chunk.hash().to_hex(),
            "7ad6dd490015499ee77276438cfb9b03f050d57e45de8f1fd0ea0cdc3e210f37"
        );
        let content = Content {
            chunks: vec![chunk.clone()],
        };
        let mut manifest = vec![1, 1, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0];
        manifest.extend_from_slice(chunk.hash().as_bytes());
        assert_eq!(content.manifest(), manifest);
        assert_eq!(
            content.hash().to_hex(),
            "ce86819fa7688e6658e16efd405be02575a6c4e72615cd1a8545e36101db1aef"
        );
        Ok(())
    }
}
