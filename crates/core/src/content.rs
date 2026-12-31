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
//!
//! **A [`Digest`] is the BLAKE3 hash of exactly the bytes it names**, which is
//! how a blob store addresses them, so a chunk or a manifest can be kept and
//! fetched as a blob under its own digest. What keeps one from passing for the
//! other is the tag each begins with.

use rayon::prelude::*;
use std::fmt;

use loro::ExportMode;

use crate::{BlockId, Error, Graph, Result, Scanned, Version};

/// What a chunk and a manifest begin with, so that one can't pass for the
/// other and neither for anything else that happens to be kept as a blob.
const CHUNK_TAG: &[u8] = b"quiddity 2026 history chunk v1\n";
const MANIFEST_TAG: &[u8] = b"quiddity 2026 history manifest v1\n";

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

fn digest(bytes: &[u8]) -> Digest {
    Digest(*blake3::hash(bytes).as_bytes())
}

/// One entity's outline: its blocks depth first, each as its ID, its depth
/// below the entity, and its text, after the chunk tag.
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

impl Graph {
    /// The graph as it was at `version`: the state a commit stands for.
    ///
    /// This replica must have everything in `version`, and its history must
    /// reach back that far: a version from before compaction is
    /// [`Error::BeforeHistory`], which is why a commit's content is written
    /// down before the history it needs is dropped.
    pub fn content_at(&self, version: &Version) -> Result<Content> {
        Content::of(&self.at(version)?)
    }

    /// A replica of the graph as it was at `version`, with no history from
    /// before it. The same limits apply as to [`Graph::content_at`].
    pub(crate) fn at(&self, version: &Version) -> Result<Graph> {
        self.commit();
        if !self.version().includes(version) {
            return Err(Error::NotApplied);
        }
        if !version.includes(&self.history_start()) {
            return Err(Error::BeforeHistory);
        }
        let frontiers = self.doc().vv_to_frontiers(&version.0);
        let state = self
            .doc()
            .export(ExportMode::state_only(Some(&frontiers)))?;
        Graph::from_snapshot(&state)
    }
}

impl Content {
    /// The graph as it is now, including anything not yet committed.
    pub fn of(graph: &Graph) -> Result<Self> {
        Ok(Self {
            chunks: chunks(graph.scan()?),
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
        let mut out = MANIFEST_TAG.to_vec();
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
        digest(&self.manifest())
    }
}

/// The chunks of `blocks`, which are whole entities as a scan has them.
pub(crate) fn chunks(blocks: Vec<Scanned>) -> Vec<Chunk> {
    // Depth is worked out from parents, since a scan is in document order
    // and a block's parent always comes before it.
    let mut chunks: Vec<(BlockId, Vec<u8>)> = Vec::new();
    let mut path: Vec<BlockId> = Vec::new();
    for block in blocks {
        match block.parent {
            None => {
                path.clear();
                chunks.push((block.id, CHUNK_TAG.to_vec()));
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
    chunks
        .into_par_iter()
        .with_min_len(crate::SPLIT)
        .map(|(entity, bytes)| Chunk {
            entity,
            hash: digest(&bytes),
            bytes,
        })
        .collect()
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

/// A block as a chunk holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkBlock {
    pub id: BlockId,
    /// How far below the entity's root the block is: 0 for the root.
    pub depth: usize,
    pub text: String,
}

impl Chunk {
    /// The blocks a chunk's bytes hold, in order, or an error if they aren't a
    /// chunk. The bytes may have come from another device, so nothing in them
    /// is trusted: a length is checked against what is left before it is used.
    pub fn read(bytes: &[u8]) -> Result<Vec<ChunkBlock>> {
        let mut rest = bytes.strip_prefix(CHUNK_TAG).ok_or(Error::BadContent)?;
        let mut blocks = Vec::new();
        while !rest.is_empty() {
            let id = read_id(&mut rest)?;
            let depth = read_len(&mut rest)?;
            let len = read_len(&mut rest)?;
            let (text, after) = rest.split_at_checked(len).ok_or(Error::BadContent)?;
            rest = after;
            let text = String::from_utf8(text.to_vec()).map_err(|_| Error::BadContent)?;
            blocks.push(ChunkBlock { id, depth, text });
        }
        Ok(blocks)
    }
}

impl Chunk {
    /// An entity's blocks, as [`Graph::scan`] read them when the chunk was
    /// made: each block with the parent its depth puts it under. This is the
    /// base a returning replica rebases from, so that it needs only the
    /// content of the commit it shares with the others, not the op log that
    /// would rebuild it.
    ///
    /// The blocks may have come from another device, so a chunk that isn't an
    /// outline is refused: it must begin with the entity's root, which is the
    /// only block at depth 0, and no block may be more than one level below
    /// the one before it.
    pub fn scan(blocks: Vec<ChunkBlock>) -> Result<Vec<Scanned>> {
        if blocks.is_empty() {
            return Err(Error::BadContent);
        }
        // The blocks from the root down to the last one dealt with.
        let mut path: Vec<BlockId> = Vec::new();
        let mut scanned = Vec::with_capacity(blocks.len());
        for (index, block) in blocks.into_iter().enumerate() {
            if (block.depth == 0) != (index == 0) || block.depth > path.len() {
                return Err(Error::BadContent);
            }
            path.truncate(block.depth);
            scanned.push(Scanned {
                id: block.id,
                parent: path.last().copied(),
                text: block.text,
            });
            path.push(block.id);
        }
        Ok(scanned)
    }
}

impl Content {
    /// The entities a manifest's bytes list, each with the digest of its chunk,
    /// in document order, or an error if they aren't a manifest.
    pub fn read_manifest(bytes: &[u8]) -> Result<Vec<(BlockId, Digest)>> {
        let mut rest = bytes.strip_prefix(MANIFEST_TAG).ok_or(Error::BadContent)?;
        let count = read_len(&mut rest)?;
        let mut entities = Vec::new();
        for _ in 0..count {
            let entity = read_id(&mut rest)?;
            let (hash, after) = rest.split_first_chunk::<32>().ok_or(Error::BadContent)?;
            rest = after;
            entities.push((entity, Digest(*hash)));
        }
        if rest.is_empty() {
            Ok(entities)
        } else {
            Err(Error::BadContent)
        }
    }
}

fn read_id(rest: &mut &[u8]) -> Result<BlockId> {
    let (node, after) = rest.split_first_chunk::<8>().ok_or(Error::BadContent)?;
    let (counter, after) = after.split_first_chunk::<4>().ok_or(Error::BadContent)?;
    *rest = after;
    Ok(BlockId::from_parts(
        u64::from_le_bytes(*node),
        i32::from_le_bytes(*counter),
    ))
}

/// A LEB128 varint, as [`write_len`] writes it, that fits a length.
fn read_len(rest: &mut &[u8]) -> Result<usize> {
    let mut len = 0u64;
    for shift in (0..u64::BITS).step_by(7) {
        let (&byte, after) = rest.split_first().ok_or(Error::BadContent)?;
        *rest = after;
        let part = u64::from(byte & 0x7f);
        let placed = part << shift;
        // Bits shifted out of the top would be a different length.
        if placed >> shift != part {
            return Err(Error::BadContent);
        }
        len += placed;
        if byte & 0x80 == 0 {
            return usize::try_from(len).map_err(|_| Error::BadContent);
        }
    }
    Err(Error::BadContent)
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
    fn varints_read_back_and_refuse_what_does_not_fit() {
        for n in [0, 1, 127, 128, 300, usize::MAX >> 1, usize::MAX] {
            let mut out = Vec::new();
            write_len(&mut out, n);
            let mut rest = out.as_slice();
            assert_eq!(read_len(&mut rest).unwrap(), n);
            assert!(rest.is_empty());
        }
        // Ten bytes whose last would put bits past the sixty-fourth, and one
        // that never ends.
        let mut too_big = vec![0xff; 9];
        too_big.push(0x02);
        assert!(read_len(&mut too_big.as_slice()).is_err());
        assert!(read_len(&mut [0xff; 20].as_slice()).is_err());
        assert!(read_len(&mut [0x80].as_slice()).is_err());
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
        let mut expected = CHUNK_TAG.to_vec();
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
        let mut expected = CHUNK_TAG.to_vec();
        write_block(&mut expected, other, 0, "Q");
        assert_eq!(content.chunks()[1].bytes(), expected);
        assert_eq!(content.chunks()[1].hash(), digest(&expected));
        Ok(())
    }

    /// The v1 encoding, byte for byte. Hashes recorded in history are of
    /// these bytes, so a change that breaks this test breaks every one of
    /// them: version the encoding instead.
    #[test]
    fn the_v1_encoding_is_pinned() -> Result<()> {
        let (page, child): (BlockId, BlockId) = ("2@1".parse()?, "300@258".parse()?);
        assert_eq!(CHUNK_TAG, b"quiddity 2026 history chunk v1\n");
        assert_eq!(MANIFEST_TAG, b"quiddity 2026 history manifest v1\n");
        let mut bytes = CHUNK_TAG.to_vec();
        write_block(&mut bytes, page, 0, "A");
        write_block(&mut bytes, child, 1, "bé");
        // The tag, then each block: node (8 bytes, little-endian), counter (4,
        // likewise), depth and the text's length as varints, and the text.
        let body: &[u8] = &[
            1, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 1, b'A', //
            2, 1, 0, 0, 0, 0, 0, 0, 44, 1, 0, 0, 1, 3, b'b', 0xc3, 0xa9,
        ];
        assert_eq!(bytes, [CHUNK_TAG, body].concat());
        let chunk = Chunk {
            entity: page,
            hash: digest(&bytes),
            bytes,
        };
        // Worked out by another program from these bytes, so that it checks
        // the code and not only itself.
        assert_eq!(
            chunk.hash().to_hex(),
            "7932b0e4f82bc07a484ea1d5ad5beeba30303c49c7691c26819c74b0d44232b6"
        );
        let content = Content {
            chunks: vec![chunk.clone()],
        };
        let mut manifest = MANIFEST_TAG.to_vec();
        manifest.extend_from_slice(&[1, 1, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0]);
        manifest.extend_from_slice(chunk.hash().as_bytes());
        assert_eq!(content.manifest(), manifest);
        assert_eq!(
            content.hash().to_hex(),
            "bc23a73a4b6808e61744516dfdd45eaee448d75501877e4387d522b80ecbe277"
        );
        Ok(())
    }
}
