//! Keeping a store of contacts, which is somebody else's copy, in step with
//! the graph.
//!
//! The store is a phone's contacts: it keeps a row for each contact, can say
//! which rows were edited since it was last told, and remembers each contact
//! as it was handed over, so that an edit can be told from what was already
//! there. [`reconcile`] takes the edits into the graph, then makes the store
//! match the graph.

use std::borrow::Borrow;
use std::collections::{HashMap, HashSet};

use quiddity_core::{BlockId, Graph, Index};
use quiddity_offload::offload;
use serde::{Deserialize, Serialize};

use crate::matching::{Match, find, suggest};
use crate::model::{Contact, Entry, contact_of, listed};
use crate::write::{apply, forget};

/// A row of the store, which was edited, made or deleted since it was last put.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edited {
    /// The store's own name for the row.
    pub row: String,
    /// The entity it was handed over as, if it was handed over: a row made in
    /// the store has none.
    pub id: Option<String>,
    /// The contact as it was handed over.
    pub base: Option<Contact>,
    /// The contact now, in the store.
    pub contact: Contact,
    /// Deleted in the store.
    pub deleted: bool,
}

/// A row made in the store that is waiting for the user to say which page it
/// is of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waiting {
    pub row: String,
    /// The contact as it is in the store.
    pub contact: Contact,
}

/// What [`reconcile`] does with a contact made in the store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrivals {
    /// Takes it in, unless which page it is of is in doubt.
    Take,
    /// Leaves it waiting, for the user to look over what would be done.
    Review,
}

/// What the user says a waiting contact is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// A page of its own, whatever else has its name.
    New,
    /// This page.
    Into(BlockId),
}

/// A row of the store, as it was handed over.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    pub row: String,
    pub contact: Contact,
}

/// Somebody's copy of the contacts.
///
/// Its user can give a row more than the graph can say: a kind of data no
/// property fills, or one Quiddity has no notion of. That is theirs, and a
/// store never takes off a row what it didn't hand over to it.
///
/// Its user can edit it while it is being reconciled. A row is named as it was
/// read, and a store whose rows can change meanwhile fails a write to one that
/// has, rather than lose an edit that nothing has read. The next [`reconcile`]
/// takes the edit in.
pub trait Store: Send {
    type Error: std::error::Error + Send + 'static;

    /// The rows that were edited, made or deleted since they were last put.
    fn edited(&mut self) -> impl Future<Output = Result<Vec<Edited>, Self::Error>> + Send;

    /// Every row that was handed over, and as what. Fails if one has been
    /// edited since [`Store::edited`] was asked.
    fn held(&mut self) -> impl Future<Output = Result<Vec<Held>, Self::Error>> + Send;

    /// The rows that are waiting. A row that is edited is no longer one of
    /// them: it is among the edited.
    fn waiting(&mut self) -> impl Future<Output = Result<Vec<Waiting>, Self::Error>> + Send;

    /// Leaves a row as it is, waiting, and no longer edited.
    fn hold(&mut self, row: &str) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Moves what only the row `from` has on to the row `into`, which is of
    /// the same contact, and removes `from`.
    fn merge(
        &mut self,
        from: &str,
        into: &str,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Makes a row, or replaces what `row` was handed over as with `contact`:
    /// the row is no longer edited, and `contact` is what it was handed over
    /// as. Whatever else is on the row stays.
    fn put(
        &mut self,
        row: Option<&str>,
        contact: &Contact,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Takes off a row what it was handed over as, when the graph has no
    /// contact for it. A row with anything else on it stays, no longer edited
    /// and handed over as nothing, and one with nothing else is removed.
    fn release(&mut self, row: &str) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Removes a row, and all that is on it: it was deleted in the store.
    fn remove(&mut self, row: &str) -> impl Future<Output = Result<(), Self::Error>> + Send;
}

#[derive(Debug, thiserror::Error)]
pub enum Error<E: std::error::Error + 'static> {
    #[error("{0}")]
    Graph(#[from] quiddity_core::Error),
    #[error("the contacts store failed: {0}")]
    Store(#[source] E),
}

/// What [`reconcile`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// Whether the graph was changed, which is for the caller to save and
    /// send on.
    pub changed: bool,
    /// Entities made from contacts made in the store, by name.
    pub made: Vec<String>,
    /// Contacts made in the store that were of a page there already, by name.
    pub matched: Vec<String>,
    /// Contacts made in the store that are now waiting, by name.
    pub held: Vec<String>,
    /// Rows merged into another of the same contact.
    pub merged: usize,
    /// Rows put, because they were new or the graph's contact differed.
    pub put: usize,
    /// Rows deleted in the store and so removed from it.
    pub removed: usize,
    /// Rows released, because the graph has no contact for them.
    pub released: usize,
    /// Entries that are in the store and not in the graph, because no property
    /// fills their field, with the name of the contact. The store keeps them.
    pub dropped: Vec<(String, Entry)>,
    /// The store couldn't be brought up to date after what was done, and is
    /// for another [`reconcile`] to finish.
    pub unfinished: bool,
}

/// Takes what was edited in the store into the graph, then makes the store
/// have exactly the graph's contacts.
///
/// Edits go first, as a three-way merge ([`apply`]), so that what the graph
/// gained since it handed a contact over survives an edit made to an older
/// copy, and the store is then given the result.
///
/// `report` is added to as rows are done, so that it tells of those even if a
/// later one fails.
pub async fn reconcile<G, S>(
    graph: &G,
    store: &mut S,
    arrivals: Arrivals,
    report: &mut Report,
) -> Result<(), Error<S::Error>>
where
    G: Borrow<Graph> + Clone + Send + Sync + 'static,
    S: Store,
{
    let edits = store.edited().await.map_err(Error::Store)?;
    // The rows that arrived this time, which have all the user gave them.
    let mut arrived = HashSet::new();
    let mut index = index_of(graph).await?;
    for edit in edits {
        if edit.id.is_none() && !edit.deleted {
            arrived.insert(edit.row.clone());
        }
        take(graph, &mut index, store, edit, arrivals, report).await?;
    }
    hand_over(index, store, &arrived, report).await
}

/// Makes a waiting row what the user says it is, and then makes the store have
/// exactly the graph's contacts. A row that isn't waiting any longer is left
/// for [`reconcile`], and one said to be a page that has gone stays waiting.
///
/// `report` is added to as [`reconcile`]'s is.
pub async fn choose<G, S>(
    graph: &G,
    store: &mut S,
    row: &str,
    choice: Choice,
    report: &mut Report,
) -> Result<(), Error<S::Error>>
where
    G: Borrow<Graph> + Clone + Send + Sync + 'static,
    S: Store,
{
    let waiting = store.waiting().await.map_err(Error::Store)?;
    let Some(waiting) = waiting.into_iter().find(|w| w.row == row) else {
        return Ok(());
    };
    let mut index = index_of(graph).await?;
    // Listed, and gone since: to make another would not be what was asked.
    if let Choice::Into(id) = choice
        && index.entity(index.canonical(id)).is_none()
    {
        return Ok(());
    }
    let edit = Edited {
        row: waiting.row.clone(),
        id: None,
        base: None,
        contact: waiting.contact,
        deleted: false,
    };
    let to = match choice {
        Choice::New => Match::New,
        Choice::Into(id) => Match::Into(id),
    };
    put_into(graph, &mut index, store, edit, to, report).await?;
    let arrived = HashSet::from([waiting.row]);
    // The choice is made, and is reported. The rest of the store can be left
    // to `reconcile` if it can't be had now, say for an edit made meanwhile.
    report.unfinished = hand_over(index, store, &arrived, report).await.is_err();
    Ok(())
}

/// Does what the user was `shown` for waiting rows and said yes to, and then
/// makes the store have exactly the graph's contacts. A row that wasn't shown,
/// or that would now be suggested something else, stays waiting.
///
/// `report` is added to as rows are done, so that it tells of those even if a
/// later one fails.
pub async fn accept<G, S>(
    graph: &G,
    store: &mut S,
    shown: &[(String, Choice)],
    report: &mut Report,
) -> Result<(), Error<S::Error>>
where
    G: Borrow<Graph> + Clone + Send + Sync + 'static,
    S: Store,
{
    let mut index = index_of(graph).await?;
    // All judged before any is taken, as taking one can settle the doubt about
    // another, which the user was never asked about.
    let mut agreed = store.waiting().await.map_err(Error::Store)?;
    agreed.retain(|w| {
        let to = match suggest(&index, &w.contact) {
            Match::New => Choice::New,
            Match::Into(id) => Choice::Into(id),
            Match::Unsure(_) => return false,
        };
        shown.iter().any(|(row, of)| *row == w.row && *of == to)
    });
    let mut arrived = HashSet::new();
    for waiting in agreed {
        // Found again, so that two of one new name make one page.
        let to = find(&index, &waiting.contact);
        if matches!(to, Match::Unsure(_)) {
            continue;
        }
        arrived.insert(waiting.row.clone());
        let edit = Edited {
            row: waiting.row,
            id: None,
            base: None,
            contact: waiting.contact,
            deleted: false,
        };
        put_into(graph, &mut index, store, edit, to, report).await?;
    }
    // As in `choose`.
    report.unfinished = hand_over(index, store, &arrived, report).await.is_err();
    Ok(())
}

/// An index of the graph as it is now. Building one reads the whole graph, so
/// it is done on Rayon.
async fn index_of<G>(graph: &G) -> quiddity_core::Result<Index>
where
    G: Borrow<Graph> + Clone + Send + 'static,
{
    let graph = graph.clone();
    offload(move || Index::build(graph.borrow())).await
}

/// Makes the store have exactly the graph's contacts, one row for each.
async fn hand_over<S: Store>(
    index: Index,
    store: &mut S,
    arrived: &HashSet<String>,
    report: &mut Report,
) -> Result<(), Error<S::Error>> {
    let wanted = offload(move || listed(&index)).await;
    let mut rows: HashMap<String, Vec<Held>> = HashMap::new();
    for h in store.held().await.map_err(Error::Store)? {
        if !h.contact.id.is_empty() {
            rows.entry(h.contact.id.clone()).or_default().push(h);
        }
    }
    let mut held = HashMap::new();
    for (id, mut of_one) in rows {
        // One just arrived is kept, as it has the most that is nowhere else.
        of_one.sort_by_key(|h| (!arrived.contains(&h.row), h.row.clone()));
        let mut of_one = of_one.into_iter();
        let Some(keep) = of_one.next() else { continue };
        for surplus in of_one {
            store
                .merge(&surplus.row, &keep.row)
                .await
                .map_err(Error::Store)?;
            report.merged += 1;
        }
        held.insert(id, keep);
    }

    // Merging changes the row merged into, so it is put even if it says what
    // is wanted already.
    for contact in &wanted {
        match held.get(&contact.id) {
            Some(h) if h.contact == *contact => {}
            Some(h) => {
                store
                    .put(Some(&h.row), contact)
                    .await
                    .map_err(Error::Store)?;
                report.put += 1;
            }
            None => {
                store.put(None, contact).await.map_err(Error::Store)?;
                report.put += 1;
            }
        }
    }
    let kept: HashSet<_> = wanted.iter().map(|c| c.id.as_str()).collect();
    for (id, h) in &held {
        if !kept.contains(id.as_str()) {
            store.release(&h.row).await.map_err(Error::Store)?;
            report.released += 1;
        }
    }
    Ok(())
}

/// One edit in the store, made to the graph. The row it came from is put or
/// removed after, by the pass over the whole store, unless it has no entity
/// yet to be found by. `index` is of the graph, and is kept so.
async fn take<G, S>(
    graph: &G,
    index: &mut Index,
    store: &mut S,
    edit: Edited,
    arrivals: Arrivals,
    report: &mut Report,
) -> Result<(), Error<S::Error>>
where
    G: Borrow<Graph> + Clone + Send + Sync + 'static,
    S: Store,
{
    let id: Option<BlockId> = edit.id.as_deref().and_then(|id| id.parse().ok());
    if edit.deleted {
        if let Some(id) = id
            && forget(graph.borrow(), index, id)?
        {
            report.changed = true;
            *index = index_of(graph).await?;
        }
        store.remove(&edit.row).await.map_err(Error::Store)?;
        report.removed += 1;
        return Ok(());
    }
    // A row with no entity was made in the store, and may be of a page that is
    // there already: one of an earlier try, if this one is a second.
    let to = match id {
        Some(id) => Match::Into(id),
        None if arrivals == Arrivals::Review => Match::Unsure(Vec::new()),
        None => find(index, &edit.contact),
    };
    put_into(graph, index, store, edit, to, report).await
}

/// Makes an edit to the page it is of, and puts the row as the graph then has
/// it.
async fn put_into<G, S>(
    graph: &G,
    index: &mut Index,
    store: &mut S,
    edit: Edited,
    to: Match,
    report: &mut Report,
) -> Result<(), Error<S::Error>>
where
    G: Borrow<Graph> + Clone + Send + Sync + 'static,
    S: Store,
{
    let name = edit.contact.name.clone();
    let into = match to {
        Match::Into(id) => Some(id),
        Match::New => None,
        Match::Unsure(_) => {
            store.hold(&edit.row).await.map_err(Error::Store)?;
            report.held.push(name);
            return Ok(());
        }
    };
    let applied = apply(
        graph.borrow(),
        index,
        into,
        edit.base.as_ref(),
        &edit.contact,
    )?;
    report.changed |= applied.changed;
    report.dropped.extend(
        applied
            .dropped
            .into_iter()
            .map(|entry| (name.clone(), entry)),
    );
    if applied.changed {
        *index = index_of(graph).await?;
    }
    let Some(entity) = applied.id else {
        // Nothing to make an entity of. What is on the row stays there.
        store.release(&edit.row).await.map_err(Error::Store)?;
        report.released += 1;
        return Ok(());
    };
    // The entity is the row's now, however it got here: put it as what the
    // graph says it is, which also clears what was edited.
    if edit.id.is_none() && into.is_some() {
        report.matched.push(name);
    } else if Some(entity) != into {
        report.made.push(name);
    }
    if let Some(contact) = contact_of(index, entity) {
        store
            .put(Some(&edit.row), &contact)
            .await
            .map_err(Error::Store)?;
        report.put += 1;
    } else {
        // Edited down to nothing: it is no contact any longer.
        store.release(&edit.row).await.map_err(Error::Store)?;
        report.released += 1;
    }
    Ok(())
}
