//! Which page a contact that arrives from elsewhere is of, if any.
//!
//! A name alone is weak evidence, so it takes more to join two things than to
//! keep them apart: a contact that might be a page that exists, and might not,
//! is left for the user to say.

use std::borrow::Borrow;

use quiddity_core::contact::ContactField;
use quiddity_core::{BlockId, Graph, Index, Result};
use quiddity_offload::offload;

use crate::model::{Contact, Entry, contact_of};
use crate::write::{makes_a_page, name_of};

/// Where an arriving contact goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Match {
    /// Nothing has its name or alias: it is to have a page of its own.
    New,
    /// It is this page.
    Into(BlockId),
    /// It may be one of these, which is for the user to say.
    Unsure(Vec<BlockId>),
}

/// For a waiting contact, where accepting it would put it, and the pages it may
/// be: those of its name or an alias, as their IDs and names. A contact with
/// nothing to make a page of isn't offered one.
pub type Place = (Match, Vec<(String, String)>);

/// The [`Place`] of each of `contacts`, in order.
pub async fn places<G>(graph: &G, contacts: Vec<Contact>) -> Result<Vec<Place>>
where
    G: Borrow<Graph> + Clone + Send + 'static,
{
    let graph = graph.clone();
    offload(move || {
        let index = Index::build(graph.borrow())?;
        Ok(contacts
            .iter()
            .map(|contact| {
                let pages = pages_named(&index, contact)
                    .into_iter()
                    .filter_map(|id| index.entity(id))
                    .map(|page| (page.id.to_string(), page.name.clone()))
                    .collect();
                (suggest(&index, contact), pages)
            })
            .collect())
    })
    .await
}

/// The pages of the name, or an alias, that `contact` would make a page under.
pub(crate) fn pages_named(index: &Index, contact: &Contact) -> Vec<BlockId> {
    let mut named: Vec<BlockId> = index
        .named(name_of(contact))
        .into_iter()
        .map(|id| index.canonical(id))
        .collect();
    named.sort();
    named.dedup();
    named
}

/// What [`find`] says, as something to offer the user: a contact with nothing
/// to make a page of isn't offered one.
pub(crate) fn suggest(index: &Index, contact: &Contact) -> Match {
    match find(index, contact) {
        Match::New if !makes_a_page(index, contact) => Match::Unsure(Vec::new()),
        to => to,
    }
}

/// Finds the page `contact` is of, by the name it would make a page under.
///
/// One page of that name or alias is it if they share a value, such as a phone
/// number, or if the name is of two words or more. A contact named for its own
/// organisation needs the shared value, since any page may be named for a
/// company, and so does a page that says what others mean (a property, a class
/// or a journal).
pub(crate) fn find(index: &Index, contact: &Contact) -> Match {
    let name = name_of(contact);
    let named = pages_named(index, contact);
    let [id] = named[..] else {
        return if named.is_empty() {
            Match::New
        } else {
            Match::Unsure(named)
        };
    };
    let Some(page) = index.entity(id) else {
        return Match::New;
    };
    let shared = contact_of(index, id).is_some_and(|page| {
        let same = |e: &Entry| page.entries.iter().any(|p| same_value(p, e));
        contact.entries.iter().any(same)
    });
    let company = contact
        .entries
        .iter()
        .any(|e| e.field == ContactField::Organisation && e.value.eq_ignore_ascii_case(name));
    let person = name.split_whitespace().nth(1).is_some()
        && !company
        && page.meta.is_empty()
        && page.identity().is_none();
    if shared || person {
        Match::Into(id)
    } else {
        Match::Unsure(named)
    }
}

/// Whether two entries have one value, whatever their labels: phone numbers
/// and email addresses are compared without their spacing and punctuation.
fn same_value(a: &Entry, b: &Entry) -> bool {
    let bare = |e: &Entry| -> String {
        match e.field {
            ContactField::Phone => e
                .value
                .chars()
                .filter(|c| c.is_ascii_digit() || *c == '+')
                .collect(),
            _ => e.value.trim().to_lowercase(),
        }
    };
    a.field == b.field && !bare(a).is_empty() && bare(a) == bare(b)
}
