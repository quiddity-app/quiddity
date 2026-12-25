//! Bringing in the files of a Logseq graph: `quiddity_core::logseq_files` finds
//! them and changes the links, and the bytes go in the store here.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use quiddity_core::logseq_files::{attach_files, linked_files};
use quiddity_core::{Asset, Graph};

use crate::blob_store::MAX_BLOB;
use crate::blobs::{BlobError, Blobs};

/// What [`attach_from`] did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Attached {
    /// The files that are now in the graph, by their paths within `assets/`.
    pub files: BTreeSet<String>,
    /// How many links went to them.
    pub links: usize,
    /// The paths that are linked to and have no file.
    pub missing: BTreeSet<String>,
    /// The files that no block links to.
    pub unlinked: BTreeSet<String>,
    /// The files that are too large to keep.
    pub too_large: BTreeSet<String>,
}

/// Keeps the files that `graph`'s blocks link to in `dir`, a Logseq graph's
/// directory, and changes the links so that the graph has the files. The bytes
/// are kept first, so if this stops part way the links still say what they did.
/// The graph is for the caller to save.
pub async fn attach_from(graph: &Graph, blobs: &Blobs, dir: &Path) -> Result<Attached, BlobError> {
    let linked = linked_files(graph, dir)?;
    let mut done = Attached {
        missing: linked.missing,
        unlinked: linked.unlinked,
        ..Attached::default()
    };
    let mut kept = BTreeMap::new();
    for (name, path) in linked.found {
        let size = tokio::fs::metadata(&path).await?.len();
        if !(0..=MAX_BLOB).contains(&size) {
            done.too_large.insert(name);
            continue;
        }
        let bytes = tokio::fs::read(&path).await?;
        let size = bytes.len() as u64;
        let hash = blobs.put(bytes).await?.to_string();
        let asset = Asset {
            hash,
            mime: Asset::type_of(&name).to_owned(),
            size,
            name: None,
        };
        done.files.insert(name.clone());
        kept.insert(name, asset);
    }
    done.links = attach_files(graph, &kept)?;
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file that is too large to keep is said to be, and its link left.
    #[tokio::test]
    async fn a_file_too_large_to_keep_is_left() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("assets")).unwrap();
        // All hole, so it takes no room on the disk.
        std::fs::File::create(dir.path().join("assets/film.mp4"))
            .unwrap()
            .set_len(MAX_BLOB + 2)
            .unwrap();
        let graph = Graph::new();
        let page = graph.create_block(None, None, "Films").unwrap();
        let link = "[film](../assets/film.mp4)";
        let block = graph.create_block(Some(page), None, link).unwrap();
        let blobs = Blobs::open(dir.path()).unwrap();

        let done = attach_from(&graph, &blobs, dir.path()).await.unwrap();
        blobs.shutdown().await.unwrap();
        assert_eq!(done.too_large, BTreeSet::from(["film.mp4".to_owned()]));
        assert_eq!((done.files.len(), done.links), (0, 0));
        assert_eq!(graph.text(block).unwrap(), link);
    }
}
