use crate::{BlockId, Graph, Index, NodeId, Result};

/// Folds duplicate entities (those sharing an [`crate::Identity`]) into the
/// one with the lowest ID, by moving their content across. Returns the number
/// of blocks and properties-block lines moved.
///
/// A duplicate's properties block stays where it is, since it carries the
/// identity that makes the entity a duplicate. Its other property, tag and
/// `##` lines are moved into the kept entity's properties block. Lines the
/// parser reads as prose (stray, or inside a code fence) stay where they are,
/// and so does a line if putting it in the kept block would make it prose.
///
/// Moving lines is editing text, which two devices doing it at once would do
/// twice, and Loro keeps both. So only a replica that speaks for the node that
/// made the kept entity moves them: its own node, or one of `writes_as`, the
/// others it has claimed (a UI's replica is a new node each launch, and the
/// device claims it as its changes arrive). The rest leave the lines for it.
/// Until it has, the lines are still in the duplicate, which the export
/// doesn't treat as spent.
pub fn merge_duplicates(graph: &Graph, index: &Index, writes_as: &[NodeId]) -> Result<usize> {
    let mut moved = 0;
    for group in index.duplicates() {
        let (&keep, dups) = group
            .split_first()
            .expect("duplicate groups have two or more members");
        let writes = writes(graph, keep, writes_as);
        for &dup in dups {
            let props = graph.properties_block(dup)?;
            for child in graph.children(dup) {
                if Some(child) != props {
                    graph.move_block(child, Some(keep), None)?;
                    moved += 1;
                }
            }
            if let Some(props) = props.filter(|_| writes) {
                moved += move_lines(graph, props, keep)?;
            }
        }
    }
    graph.commit();
    Ok(moved)
}

/// Whether this replica speaks for the node that made `block`: its own, or one
/// of `writes_as`.
pub(crate) fn writes(graph: &Graph, block: BlockId, writes_as: &[NodeId]) -> bool {
    let maker = NodeId::new(block.parts().0);
    maker == graph.node_id() || writes_as.contains(&maker)
}

/// Whether a line added to the end of `text` would be read as prose.
pub(crate) fn swallows(text: &str) -> bool {
    active(&format!("{text}\nx:: y")).len() == active(text).len()
}

/// Adds `lines` to the end of the properties block `block`, unless they would
/// be read as prose there: an unclosed fence in it would swallow them. Says
/// whether it did.
///
/// They go at the end as it is now, not written back as the whole text, which
/// would take out what an import put there since it was read.
pub(crate) fn append_lines(graph: &Graph, block: BlockId, lines: &[&str]) -> Result<bool> {
    let now = graph.text(block)?;
    let sep = if now.ends_with('\n') { "" } else { "\n" };
    let added = format!("{sep}{}", lines.join("\n"));
    if active(&format!("{now}{added}")).len() != active(&now).len() + lines.len() {
        return Ok(false);
    }
    graph.splice_text(block, graph.text_len_utf16(block)?, 0, &added)?;
    Ok(true)
}

/// Moves the lines of the properties block `from` that the entity `keep`
/// doesn't have into its properties block, making one if it has none.
fn move_lines(graph: &Graph, from: BlockId, keep: BlockId) -> Result<usize> {
    let text = graph.text(from)?;
    let target = graph.properties_block(keep)?;
    let kept = match target {
        Some(block) => graph.text(block)?,
        None => String::new(),
    };
    let have: Vec<String> = active(&kept)
        .into_iter()
        .map(|(_, line)| squash(line))
        .collect();
    let moving: Vec<usize> = active(&text)
        .into_iter()
        .filter(|&(_, line)| !is_identity(line) && !is_id(line) && !have.contains(&squash(line)))
        .map(|(at, _)| at)
        .collect();
    if moving.is_empty() {
        return Ok(0);
    }
    let all: Vec<&str> = text.lines().collect();
    let added: Vec<&str> = moving.iter().map(|&at| all[at]).collect();
    let staying: Vec<&str> = all
        .iter()
        .enumerate()
        .filter(|(at, _)| !moving.contains(at))
        .map(|(_, line)| *line)
        .collect();
    let staying = staying.join("\n");
    // Taking lines out must leave a properties block that is still the same
    // day's journal: a property gone from in front of prose would leave the
    // block unread.
    if identity_of(&staying) != identity_of(&text) {
        return Ok(0);
    }
    match target {
        Some(block) => {
            // Still the journal of the day it was when the group was made.
            // So it isn't empty either: it has the journal's marker.
            if identity_of(&graph.text(block)?) != identity_of(&text)
                || !append_lines(graph, block, &added)?
            {
                return Ok(0);
            }
        }
        None => {
            graph.create_block(Some(keep), Some(0), &added.join("\n"))?;
        }
    }
    remove_lines(
        graph,
        from,
        &moving.iter().map(|&at| (at, all[at])).collect::<Vec<_>>(),
    )?;
    Ok(moving.len())
}

/// Takes the given lines (by line number and what they said) out of a block's
/// text as it is now, one range at a time rather than by writing the text
/// back, so that what was added to the block since it was read stays. A line
/// that isn't what it was is left.
pub(crate) fn remove_lines(graph: &Graph, block: BlockId, lines: &[(usize, &str)]) -> Result<()> {
    let text = graph.text(block)?;
    let mut ranges = Vec::new();
    let mut at = 0;
    let all: Vec<&str> = text.split_inclusive('\n').collect();
    for (number, line) in all.iter().enumerate() {
        let units = line.encode_utf16().count();
        if lines
            .iter()
            .any(|&(n, said)| n == number && said == line.trim_end_matches(['\n', '\r']))
        {
            // The last line has no newline of its own: take the one before.
            let back = usize::from(!line.ends_with('\n') && at > 0);
            ranges.push((at - back, units + back));
        }
        at += units;
    }
    for (start, len) in ranges.into_iter().rev() {
        // An earlier range may have taken the newline this one ends with.
        let len = len.min(graph.text_len_utf16(block)?.saturating_sub(start));
        graph.splice_text(block, start, len, "")?;
    }
    Ok(())
}

/// Whether `id` is a duplicate with nothing left that its canonical entity
/// doesn't have, so it can be left out of exports. Every line of its
/// properties block counts, `##` lines and prose included.
pub(crate) fn is_spent_duplicate(graph: &Graph, index: &Index, id: BlockId) -> Result<bool> {
    let keep = index.canonical(id);
    if keep == id || graph.children(id).len() > usize::from(graph.properties_block(id)?.is_some()) {
        return Ok(false);
    }
    let Some(props) = graph.properties_block(id)? else {
        return Ok(true);
    };
    // Blocks under the properties block aren't moved, so they would be lost.
    if !graph.children(props).is_empty() {
        return Ok(false);
    }
    let text = graph.text(props)?;
    if active(&text).len() < text.lines().filter(|l| !l.trim().is_empty()).count() {
        // Prose in the copy is something the kept one has no way to hold.
        return Ok(false);
    }
    let have: Vec<String> = match graph.properties_block(keep)? {
        Some(block) => active(&graph.text(block)?)
            .into_iter()
            .map(|(_, line)| squash(line))
            .collect(),
        None => Vec::new(),
    };
    Ok(active(&text)
        .into_iter()
        .all(|(_, line)| is_identity(line) || have.contains(&squash(line))))
}

/// The lines of a properties block that the parser reads as properties, tags
/// or `##` lines, with their line numbers: not blank, not prose, and not in a
/// code fence.
pub(crate) fn active(text: &str) -> Vec<(usize, &str)> {
    let stray = quiddity_syntax::parse_properties_block(text)
        .map(|p| p.stray)
        .unwrap_or_default();
    let mut offset = 0;
    let mut out = Vec::new();
    for (at, line) in text.split_inclusive('\n').enumerate() {
        let content = line.trim_end_matches(['\n', '\r']);
        if !content.trim().is_empty() && !stray.iter().any(|r| r.start == offset) {
            out.push((at, content));
        }
        offset += line.len();
    }
    out
}

/// A line with its spacing made uniform, so that lines are compared by what
/// they say.
pub(crate) fn squash(line: &str) -> String {
    // A quoted value keeps its spacing, so a line with a quote is compared as
    // it is, apart from the ends.
    if line.contains('"') {
        return line.trim_matches([' ', '\t']).to_owned();
    }
    // Only the spaces and tabs the parser skips: other whitespace is part of
    // a value.
    line.split([' ', '\t'])
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether a line is what makes the entity a duplicate of the day, which
/// stays where it is.
pub(crate) fn is_identity(line: &str) -> bool {
    quiddity_syntax::parse_block(line)
        .meta
        .iter()
        .any(crate::journal::is_journal)
}

/// Whether a line is the ID that `((…))` refers to the block by. It stays
/// where it is, since a block has one, and a copy that has one the kept copy
/// lacks isn't spent: an export without it would leave the reference with no
/// target.
pub(crate) fn is_id(line: &str) -> bool {
    quiddity_syntax::parse_block(line)
        .meta
        .iter()
        .any(crate::ref_id::is_id)
}

/// The day a properties block is the journal of, if it is a properties block.
fn identity_of(text: &str) -> Option<jiff::civil::Date> {
    quiddity_syntax::parse_properties_block(text).and_then(|p| crate::journal::date(&p.block.meta))
}

// Merging is property-tested across replicas in tests/merge.rs.

#[cfg(test)]
mod tests {
    use super::*;

    fn block(text: &str) -> (Graph, BlockId) {
        let graph = Graph::blank();
        let id = graph.create_block(None, None, text).unwrap();
        (graph, id)
    }

    #[test]
    fn active_lines_are_those_the_parser_reads() {
        // One prose line among properties: only it is left out.
        assert_eq!(
            active("a:: 1\nsome prose\nb:: 2"),
            [(0, "a:: 1"), (2, "b:: 2")]
        );
        assert_eq!(active("a:: 1\n\n#t\n"), [(0, "a:: 1"), (2, "#t")]);
    }

    #[test]
    fn removing_takes_the_line_and_its_newline() {
        for (text, line, left) in [
            ("a:: 1\nb:: 2", 1, "a:: 1"),
            ("a:: 1\nb:: 2", 0, "b:: 2"),
            ("a:: 1", 0, ""),
            ("a:: 1\nb:: 2\nc:: 3", 1, "a:: 1\nc:: 3"),
        ] {
            let (graph, id) = block(text);
            let said = text.lines().nth(line).unwrap();
            remove_lines(&graph, id, &[(line, said)]).unwrap();
            assert_eq!(graph.text(id).unwrap(), left, "{text:?} line {line}");
        }
    }

    #[test]
    fn a_line_that_is_not_what_it_was_is_left() {
        // The right number saying something else, and the right words on
        // another line, are both somebody else's.
        let (graph, id) = block("a:: 1\nb:: 2");
        remove_lines(&graph, id, &[(1, "b:: 3"), (0, "b:: 2")]).unwrap();
        assert_eq!(graph.text(id).unwrap(), "a:: 1\nb:: 2");
    }

    /// Whether the second of two journals of the same day is spent, given
    /// what each one's properties block says after the marker.
    fn spent(kept: &str, dup: &str) -> bool {
        let graph = Graph::blank();
        let day = "2026-11-12".parse().unwrap();
        let mut made = Vec::new();
        for text in [kept, dup] {
            let journal = crate::create_journal(&graph, day).unwrap();
            let props = graph.properties_block(journal).unwrap().unwrap();
            graph
                .set_text(props, &format!("##journal(2026-11-12)\n{text}"))
                .unwrap();
            made.push(journal);
        }
        let index = Index::build(&graph).unwrap();
        let (keep, dup) = (index.canonical(made[0]), made[0].max(made[1]));
        assert_ne!(keep, dup);
        is_spent_duplicate(&graph, &index, dup).unwrap()
    }

    #[test]
    fn spacing_inside_a_quoted_value_is_part_of_it() {
        assert_eq!(squash("a::  1   2 "), "a:: 1 2");
        assert_ne!(squash(r#"a:: "x  y""#), squash(r#"a:: "x y""#));
        assert!(!spent(r#"a:: "x y""#, r#"a:: "x  y""#));
        assert!(spent("a::  1", "a:: 1"));
    }

    #[test]
    fn a_duplicate_with_prose_is_not_spent() {
        assert!(!spent("a:: 1", "a:: 1\nsome prose"));
    }

    #[test]
    fn blank_lines_do_not_stop_a_duplicate_being_spent() {
        assert!(spent("a:: 1", "a:: 1\n\n"));
        assert!(spent("a:: 1", "\na:: 1"));
    }
}
