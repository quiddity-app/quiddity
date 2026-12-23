//! Changing an entity's properties an entry at a time.
//!
//! An entry is a line of the entity's properties block as it is written: a
//! `key:: value` line, a line of tags or a `##` line. Naming one by what it
//! says, and not by its key, tells apart two of the same key, and means that a
//! caller working from an old reading of the block is refused rather than
//! changing something it hasn't seen.
//!
//! These only ever touch the properties block, and only the entry they are
//! asked about, so they can be offered to a caller that isn't trusted with the
//! rest of the page.

use quiddity_syntax::{nfc, normalise_name, parse_properties_block, parse_property_line};

use crate::merge::{active, append_lines, is_id, is_identity, remove_lines, squash};
use crate::{BlockId, Error, Graph};

type Result<T> = std::result::Result<T, EntryError>;

/// Why an entry can't be changed as asked. Nothing has been.
#[derive(Debug, thiserror::Error)]
pub enum EntryError {
    #[error(
        "{0:?} isn't an entry of a properties block: write one line, as `key:: value`, `#tag` or `##key(…)`"
    )]
    NotAnEntry(String),
    #[error("the title is the entity's name, not one of its properties: rename it instead")]
    Title,
    #[error("{0:?} says which journal or block this is, so it can't be added, changed or removed")]
    Identity(String),
    #[error("there is no entry {0:?} in the properties: give the whole line, as it is written")]
    Missing(String),
    #[error("prose in the properties block would stop entries being read, so nothing was changed")]
    Unread,
    #[error(transparent)]
    Graph(#[from] Error),
}

impl Graph {
    /// Adds an entry to the end of the entity's properties, making its
    /// properties block if it has none. Returns false, and changes nothing, if
    /// it is there already.
    pub fn add_entry(&self, entity: BlockId, entry: &str) -> Result<bool> {
        let entry = checked(entry)?;
        if let Some(block) = self.properties_block(entity)? {
            if find(&self.text(block)?, &entry).is_some() {
                return Ok(false);
            }
            if !append_lines(self, block, &[&entry])? {
                return Err(EntryError::Unread);
            }
            return Ok(true);
        }
        // An empty first block is what is left when the last entry is removed,
        // and what the UI makes to type the first one into.
        match self.children(entity).first() {
            Some(&first)
                if self.text(first)?.trim().is_empty() && self.children(first).is_empty() =>
            {
                self.set_text(first, &entry)?;
            }
            _ => {
                self.create_block(Some(entity), Some(0), &entry)?;
            }
        }
        Ok(true)
    }

    /// Replaces the entry `old` with `new`, in its place.
    pub fn replace_entry(&self, entity: BlockId, old: &str, new: &str) -> Result<()> {
        let new = checked(new)?;
        let (block, text, at) = self.entry(entity, old)?;
        let lines: String = text
            .split_inclusive('\n')
            .enumerate()
            .map(|(n, line)| {
                let said = line.trim_end_matches(['\n', '\r']);
                if n == at {
                    format!("{new}{}", &line[said.len()..])
                } else {
                    line.to_owned()
                }
            })
            .collect();
        self.set_text(block, &lines)?;
        Ok(())
    }

    /// Removes an entry. The block stays when its last one goes, as a joined
    /// one does: another device may be writing in it, and without it the block
    /// after might be read as the properties.
    pub fn remove_entry(&self, entity: BlockId, entry: &str) -> Result<()> {
        let (block, text, at) = self.entry(entity, entry)?;
        let before = active(&text);
        let left: Vec<&str> = text
            .lines()
            .enumerate()
            .filter(|&(n, _)| n != at)
            .map(|(_, line)| line)
            .collect();
        let left = left.join("\n");
        // Prose that comes first stops the whole block being read.
        let read = parse_properties_block(&left).map_or(0, |_| active(&left).len());
        if read + 1 != before.len() {
            return Err(EntryError::Unread);
        }
        let gone: Vec<_> = before.into_iter().filter(|&(n, _)| n == at).collect();
        remove_lines(self, block, &gone)?;
        Ok(())
    }

    /// The properties block, its text, and which line of it `entry` is.
    fn entry(&self, entity: BlockId, entry: &str) -> Result<(BlockId, String, usize)> {
        let entry = checked(entry)?;
        if let Some(block) = self.properties_block(entity)? {
            let text = self.text(block)?;
            if let Some(at) = find(&text, &entry) {
                return Ok((block, text, at));
            }
        }
        Err(EntryError::Missing(entry))
    }
}

/// The number of the line of `text` that is `entry`, whatever its spacing.
fn find(text: &str, entry: &str) -> Option<usize> {
    let entry = squash(entry);
    active(text)
        .into_iter()
        .find(|(_, line)| squash(line) == entry)
        .map(|(at, _)| at)
}

/// `entry` as it is stored, if it is one line that a properties block can hold
/// and that is a property rather than what the entity or the block is.
fn checked(entry: &str) -> Result<String> {
    let entry = nfc(entry.trim()).into_owned();
    if entry.contains(['\n', '\r']) || parse_properties_block(&entry).is_none() {
        return Err(EntryError::NotAnEntry(entry));
    }
    if parse_property_line(&entry).is_some_and(|(key, _)| normalise_name(&key) == "title") {
        return Err(EntryError::Title);
    }
    if is_identity(&entry) || is_id(&entry) {
        return Err(EntryError::Identity(entry));
    }
    Ok(entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// An entity whose first child says `text`, with a block of prose after.
    fn page(text: &str) -> (Graph, BlockId) {
        let graph = Graph::new();
        let entity = graph.create_entity("Jane", &[]).unwrap();
        graph.create_block(Some(entity), None, text).unwrap();
        graph.create_block(Some(entity), None, "body").unwrap();
        (graph, entity)
    }

    fn texts(graph: &Graph, entity: BlockId) -> Vec<String> {
        let children = graph.children(entity);
        children.iter().map(|&b| graph.text(b).unwrap()).collect()
    }

    proptest! {
        /// Whatever is around an entry, prose and repeated keys included, only
        /// it changes.
        #[test]
        fn only_the_entry_named_is_changed(
            lines in proptest::collection::vec(
                prop_oneof![
                    3 => "[ab]:: [xyz]",
                    1 => "#[ab]( #[ab])?",
                    1 => Just("some prose".to_owned()),
                    1 => Just(String::new()),
                ],
                0..6,
            ),
            at in any::<prop::sample::Index>(),
        ) {
            let lines = [vec!["first:: 1".to_owned()], lines, vec!["last:: 1".to_owned()]].concat();
            let entries: Vec<&String> = lines[1..]
                .iter()
                .filter(|l| !l.is_empty() && *l != "some prose")
                .collect();
            let entry = entries[at.index(entries.len())];
            let line = lines.iter().position(|l| l == entry).unwrap();

            let (graph, jane) = page(&lines.join("\n"));
            graph.replace_entry(jane, entry, "new:: 2").unwrap();
            let mut want = lines.clone();
            want[line] = "new:: 2".to_owned();
            prop_assert_eq!(texts(&graph, jane), [want.join("\n"), "body".to_owned()]);

            graph.remove_entry(jane, "new:: 2").unwrap();
            want.remove(line);
            prop_assert_eq!(texts(&graph, jane), [want.join("\n"), "body".to_owned()]);

            prop_assert!(graph.add_entry(jane, "new:: 3").unwrap());
            // The end of the text, if it is a blank line, is where it goes.
            want.pop_if(|last| last.is_empty());
            want.push("new:: 3".to_owned());
            prop_assert_eq!(texts(&graph, jane), [want.join("\n"), "body".to_owned()]);
        }
    }

    #[test]
    fn the_first_entry_makes_the_block_and_the_last_leaves_it_empty() {
        let (graph, jane) = page("#todo and prose");
        assert!(graph.add_entry(jane, " type:: person ").unwrap());
        assert_eq!(
            texts(&graph, jane),
            ["type:: person", "#todo and prose", "body"]
        );
        // Spacing apart, it is there already.
        assert!(!graph.add_entry(jane, "type::  person").unwrap());
        graph.remove_entry(jane, "type:: person").unwrap();
        assert_eq!(texts(&graph, jane), ["", "#todo and prose", "body"]);
        assert!(graph.add_entry(jane, "#friend").unwrap());
        assert_eq!(texts(&graph, jane), ["#friend", "#todo and prose", "body"]);
    }

    #[test]
    fn an_empty_block_with_something_under_it_is_not_taken_for_the_properties() {
        let (graph, jane) = page("");
        graph
            .create_block(Some(graph.children(jane)[0]), None, "under")
            .unwrap();
        graph.add_entry(jane, "a:: 1").unwrap();
        assert_eq!(texts(&graph, jane), ["a:: 1", "", "body"]);
    }

    #[test]
    fn what_is_not_an_entry_is_refused() {
        let (graph, jane) = page("a:: 1");
        for bad in ["", "prose", "a:: 1\nb:: 2", "a:: 1\rb", "##blob(x)"] {
            for result in [
                graph.add_entry(jane, bad).map(drop),
                graph.replace_entry(jane, "a:: 1", bad),
                graph.replace_entry(jane, bad, "b:: 2"),
                graph.remove_entry(jane, bad),
            ] {
                assert!(matches!(result, Err(EntryError::NotAnEntry(_))), "{bad:?}");
            }
        }
        for missing in ["a:: 2", "a::", "body:: 1"] {
            let result = graph.remove_entry(jane, missing);
            assert!(matches!(result, Err(EntryError::Missing(_))), "{missing:?}");
        }
        assert_eq!(texts(&graph, jane), ["a:: 1", "body"]);
    }

    #[test]
    fn what_the_entity_or_block_is_stays_as_it_is() {
        let text = "##journal(2026-10-25)\n##id(x)\na:: 1";
        let (graph, day) = page(text);
        for line in ["##journal(2026-10-25)", "##id(x)"] {
            for result in [
                graph.add_entry(day, line).map(drop),
                graph.replace_entry(day, line, "b:: 2"),
                graph.replace_entry(day, "a:: 1", line),
                graph.remove_entry(day, line),
            ] {
                assert!(matches!(result, Err(EntryError::Identity(_))), "{line}");
            }
        }
        let title = graph.add_entry(day, "Title:: June");
        assert!(matches!(title, Err(EntryError::Title)));
        assert_eq!(texts(&graph, day), [text, "body"]);
        // The rest of the block is the entity's properties like any other.
        graph
            .replace_entry(day, "a:: 1", "##value-type(ref)")
            .unwrap();
    }

    #[test]
    fn prose_does_not_get_to_hide_entries() {
        // Without its first line, the block would start with prose.
        let (graph, jane) = page("a:: 1\nprose\nb:: 2");
        let result = graph.remove_entry(jane, "a:: 1");
        assert!(matches!(result, Err(EntryError::Unread)));
        // An unclosed fence would swallow what is added after it.
        let (graph, jane) = page("a:: 1\n```");
        let result = graph.add_entry(jane, "b:: 2");
        assert!(matches!(result, Err(EntryError::Unread)));
        assert_eq!(texts(&graph, jane), ["a:: 1\n```", "body"]);
    }
}
