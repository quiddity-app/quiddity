//! A read-only check of a whole graph for what earlier versions could have
//! left in it. Flags say what is odd about one page as it is shown; this
//! walks every page, so that someone can find out whether a graph needs a
//! look, and nothing is changed.

use std::fmt;

use jiff::civil::Date;

use crate::{BlockId, Graph, Index, Result};

/// Something in a graph that earlier versions could have left behind.
#[derive(Debug, Clone, PartialEq)]
pub enum Finding {
    /// A page with a `##journal(day)` line that isn't named for the day. Until
    /// journals were identified by name as well as day, such a page was merged
    /// into the day's journal: its blocks may have been moved there, or the
    /// day's blocks moved into it.
    JournalNotNamedForDay {
        page: BlockId,
        name: String,
        day: Date,
    },
    /// A page hidden as a duplicate that still holds something its kept page
    /// doesn't: blocks, or properties, or prose. The index hides it.
    /// Whether an export writes it is decided separately, by whether the copy is
    /// spent, so keep the graph rather than relying on an export of it.
    DuplicateWithContent {
        page: BlockId,
        name: String,
        kept: String,
    },
}

impl Finding {
    /// The page the finding is about.
    #[must_use]
    pub fn page(&self) -> BlockId {
        match self {
            Self::JournalNotNamedForDay { page, .. } | Self::DuplicateWithContent { page, .. } => {
                *page
            }
        }
    }
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::JournalNotNamedForDay { name, day, .. } => write!(
                f,
                "{name}: has ##journal({day}) but is not named {day}; \
                 it may have been merged into that day's journal"
            ),
            Self::DuplicateWithContent { name, kept, .. } => write!(
                f,
                "{name}: hidden as a duplicate of {kept}, but holds content {kept} doesn't"
            ),
        }
    }
}

/// Every [`Finding`] in the graph, in the order of the pages.
pub fn check_consistency(graph: &Graph) -> Result<Vec<Finding>> {
    let index = Index::build(graph)?;
    let mut findings = Vec::new();
    for page in graph.roots() {
        let Some(info) = index.entity(page) else {
            continue;
        };
        let name = info.name.lines().next().unwrap_or("").trim().to_owned();
        if let Some(day) = crate::journal::date(&info.meta)
            && !crate::journal::is_named_for(&info.name, day)
        {
            findings.push(Finding::JournalNotNamedForDay { page, name, day });
        } else if index.canonical(page) != page
            && (!crate::merge::is_spent_duplicate(graph, &index, page)?
                || has_text_beyond_name(&graph.text(page)?))
        {
            let kept = index
                .entity(index.canonical(page))
                .map_or_else(String::new, |e| e.name.trim().to_owned());
            findings.push(Finding::DuplicateWithContent { page, name, kept });
        }
    }
    Ok(findings)
}

/// Whether a page's own text goes on after the line that names it, which the
/// index doesn't read and the merge doesn't move.
fn has_text_beyond_name(text: &str) -> bool {
    text.lines().skip(1).any(|l| !l.trim().is_empty())
}
