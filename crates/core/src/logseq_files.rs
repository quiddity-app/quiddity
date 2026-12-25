//! The files of a Logseq graph.
//!
//! Logseq keeps a graph's pictures and documents in `assets/`, and a page
//! shows one with a Markdown link to its path, `![cat.png](../assets/cat.png)`.
//! Here a file is a block (see [`crate::Asset`]) and its bytes are kept outside
//! the graph, so each link is changed to what does the same: a block that is
//! nothing but the link becomes the file, and a link among other words becomes
//! a link to a file put under the block.
//!
//! It works on the graph and not on the pages as they are read, so that a
//! graph imported before this existed can be given its files too. Once a link
//! has been changed it is no longer one of Logseq's, so doing it again finds
//! only what was missing.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::{fs, io};

use quiddity_syntax::{markdown_links, nfc};
use tracing::debug;

use crate::files::percent_decode;
use crate::{Asset, BlockId, Graph, Result};

/// Where Logseq keeps files, in a graph's directory and in its links.
const ASSETS: &str = "assets";

/// The files that a graph's blocks link to as Logseq does, as a Logseq graph's
/// directory has them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkedFiles {
    /// Those that are there, by their path within `assets/`.
    pub found: BTreeMap<String, PathBuf>,
    /// The paths within `assets/`, as linked to, that nothing is at.
    pub missing: BTreeSet<String>,
    /// The files in `assets/` that no block's text links to.
    pub unlinked: BTreeSet<String>,
}

/// A Markdown link to a file in `assets/`.
#[derive(Debug, PartialEq, Eq)]
struct FileLink {
    /// Where it is in the text, in bytes, with the `!` before it and the size
    /// Logseq writes after it (`{:height 100, :width 200}`).
    span: Range<usize>,
    label: String,
    /// The path within `assets/`, as written.
    path: String,
}

/// Which of the files that a graph's blocks link to are in `dir`, a Logseq
/// graph's directory. Symbolic links in it aren't followed.
pub fn linked_files(graph: &Graph, dir: &Path) -> Result<LinkedFiles> {
    let mut files = BTreeMap::new();
    collect(&dir.join(ASSETS), "", &mut files)?;
    let mut linked = LinkedFiles::default();
    for (_, text) in blocks(graph)? {
        for link in file_links(&text) {
            match find(&files, &link.path) {
                Some((name, path)) => {
                    linked.found.insert(name.clone(), path.clone());
                }
                None => {
                    linked.missing.insert(link.path);
                }
            }
        }
    }
    linked.unlinked = files
        .into_keys()
        .filter(|name| !linked.found.contains_key(name))
        .collect();
    Ok(linked)
}

/// Changes every link to one of `files`, which are by their path within
/// `assets/`, so that the file is in the graph where the link was. Returns how
/// many links that was. The bytes are for the caller to have kept.
pub fn attach_files(graph: &Graph, files: &BTreeMap<String, Asset>) -> Result<usize> {
    let mut changed = 0;
    // The block that links to each file go to, so that a file mentioned in
    // several places is one block.
    let mut mentioned = HashMap::new();
    for (block, text) in blocks(graph)? {
        let links: Vec<_> = file_links(&text)
            .into_iter()
            .filter_map(|link| find(files, &link.path).map(|(name, file)| (link, name, file)))
            .collect();
        let first_line = text.split('\n').next().unwrap_or_default();
        let is_file = Asset::line_of(&text).is_some();
        let mut edits = Vec::new();
        for (link, path, file) in links {
            let name = file_name(&link.label, path);
            let caption = Some(&link.label).filter(|l| !l.is_empty() && **l != name);
            let asset = Asset {
                name: Some(name.clone()),
                ..file.clone()
            };
            // The first line is nothing but the link, so the block is the file.
            let alone =
                link.span.end <= first_line.len() && first_line.trim() == &text[link.span.clone()];
            if alone && !is_file {
                let mut line = asset.line();
                if let Some(caption) = caption {
                    line.push('\n');
                    line.push_str(caption);
                }
                edits.push((0..first_line.len(), line));
                continue;
            }
            let id = if let Some(id) = mentioned.get(path) {
                String::clone(id)
            } else {
                let id = graph.ensure_ref_id(graph.create_blob(block, &asset)?)?;
                mentioned.insert(path.clone(), id.clone());
                id
            };
            let label = caption.unwrap_or(&name);
            edits.push((link.span, format!("[{label}]((({id})))")));
        }
        changed += edits.len();
        // From the end, so that the places of those before stay true. Only the
        // links are replaced, so what another device types meanwhile merges.
        for (span, with) in edits.into_iter().rev() {
            let units = |s: &str| s.encode_utf16().count();
            graph.splice_text(block, units(&text[..span.start]), units(&text[span]), &with)?;
        }
    }
    graph.commit();
    debug!(changed, "links to files changed");
    Ok(changed)
}

/// Every block that text is written in, with its text: not the entities' own
/// names, nor their properties, whose blocks have no place for a file.
fn blocks(graph: &Graph) -> Result<Vec<(BlockId, String)>> {
    let mut properties = BTreeSet::new();
    for entity in graph.roots() {
        properties.extend(graph.properties_block(entity)?);
    }
    Ok(graph
        .scan()?
        .into_iter()
        .filter(|b| b.parent.is_some() && !properties.contains(&b.id))
        .map(|b| (b.id, b.text))
        .collect())
}

/// Collects the files under `dir` by their path below it, with `/` between its
/// parts. No directory, or one that is a link, has none.
fn collect(dir: &Path, below: &str, files: &mut BTreeMap<String, PathBuf>) -> io::Result<()> {
    if !fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) {
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        // As text in a graph is, whatever form the file system keeps it in.
        let name = nfc(&format!("{below}{name}")).into_owned();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            collect(&entry.path(), &format!("{name}/"), files)?;
        } else if kind.is_file() {
            files.insert(name, entry.path());
        }
    }
    Ok(())
}

/// The file that a link to `path` is to: the one with that name, or the one
/// it encodes (`My%20cat.png`).
fn find<'a, T>(files: &'a BTreeMap<String, T>, path: &str) -> Option<(&'a String, &'a T)> {
    [path, &percent_decode(path)]
        .into_iter()
        .find_map(|path| files.get_key_value(&*nfc(path)))
}

/// What to call the file at `path` that is linked to as `label`. Logseq adds a
/// number to a file's name to tell it from others, and leaves the label as it
/// was, so the label is the better name if it is one.
fn file_name(label: &str, path: &str) -> String {
    let extension = |name: &str| Some(Path::new(name).extension()?.to_ascii_lowercase());
    if extension(label).is_some() && extension(label) == extension(path) {
        return label.to_owned();
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    // It may be put in a link's brackets.
    name.replace('[', "(").replace(']', ")")
}

/// The links to files in `text`, in order.
fn file_links(text: &str) -> Vec<FileLink> {
    markdown_links(text)
        .into_iter()
        .filter_map(|link| {
            let mut span = link.span;
            let after = &text[span.end..];
            if after.starts_with("{:")
                && let Some(size) = after.lines().next().and_then(|l| l.find('}'))
            {
                span.end += size + 1;
            }
            Some(FileLink {
                span,
                label: link.label.trim().to_owned(),
                path: asset_path(&link.target)?.to_owned(),
            })
        })
        .collect()
}

/// The path within `assets/` of a link to `target`, if it goes there. Logseq
/// writes it from the page, which is a directory down: `../assets/cat.png`.
fn asset_path(target: &str) -> Option<&str> {
    let mut path = target;
    while let Some(up) = path.strip_prefix("../").or_else(|| path.strip_prefix("./")) {
        path = up;
    }
    path.trim_start_matches('/')
        .strip_prefix(ASSETS)?
        .strip_prefix('/')
        .filter(|p| !p.is_empty())
}

#[cfg(test)]
mod tests;
