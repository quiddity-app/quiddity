//! Keeping a phone's copy of the contacts and the graph in step, against a
//! store that behaves as the phone does: it remembers what it was handed,
//! lets the user edit its copy, and says which rows were touched.

#![expect(
    clippy::unused_async_trait_impl,
    reason = "a fake store has nothing to wait for"
)]

use std::collections::BTreeMap;
use std::sync::Arc;

use proptest::prelude::*;
use quiddity_contacts::{
    Arrivals, Choice, Contact, Edited, Entry, Error, Held, Match, Report, Store, Waiting, accept,
    choose, contacts, places, reconcile,
};
use quiddity_core::contact::ContactField as F;
use quiddity_core::{BlockId, Graph, Result};

#[derive(Debug, Clone)]
struct Row {
    /// As handed over.
    held: Contact,
    /// What the user sees and edits.
    shown: Contact,
    dirty: bool,
    deleted: bool,
    mark: Mark,
}

/// What a row is besides a contact, as Android's `SYNC2` says.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
enum Mark {
    #[default]
    None,
    /// Left for the user to say which page it is.
    Waiting,
    /// What is left of a contact the graph had: not taken in again.
    Released,
}

#[derive(Debug, Default)]
struct Phone {
    rows: BTreeMap<String, Row>,
    next: usize,
    /// Rows put and removed, for the tests that count them.
    log: Vec<String>,
    /// How many more puts fail.
    failing: usize,
    /// Set when the rows handed over can't be read, as one was edited.
    busy: bool,
}

#[derive(Debug, thiserror::Error)]
#[error("the phone refused")]
struct Refused;

impl Store for Phone {
    type Error = Refused;

    async fn edited(&mut self) -> std::result::Result<Vec<Edited>, Refused> {
        Ok(self
            .rows
            .iter()
            .filter(|(_, r)| r.dirty && (r.deleted || r.mark != Mark::Released))
            .map(|(name, r)| Edited {
                row: name.clone(),
                id: (!r.held.id.is_empty()).then(|| r.held.id.clone()),
                base: (!r.held.id.is_empty()).then(|| r.held.clone()),
                contact: r.shown.clone(),
                deleted: r.deleted,
            })
            .collect())
    }

    async fn held(&mut self) -> std::result::Result<Vec<Held>, Refused> {
        // As the phone does: an edit that hasn't been read would be written
        // over.
        let unread = |r: &Row| !r.held.id.is_empty() && (r.dirty || r.deleted);
        if self.busy || self.rows.values().any(unread) {
            return Err(Refused);
        }
        Ok(self
            .rows
            .iter()
            .filter(|(_, r)| !r.held.id.is_empty())
            .map(|(row, r)| Held {
                row: row.clone(),
                contact: r.held.clone(),
            })
            .collect())
    }

    async fn put(
        &mut self,
        row: Option<&str>,
        contact: &Contact,
    ) -> std::result::Result<(), Refused> {
        let name = row.map_or_else(
            || {
                self.next += 1;
                format!("row{}", self.next)
            },
            str::to_owned,
        );
        if self.failing > 0 {
            self.failing -= 1;
            return Err(Refused);
        }
        self.log.push(format!("put {name}"));
        let mut shown = contact.clone();
        if let Some(r) = self.rows.get(&name) {
            shown.entries = replaced(&r.held.entries, &r.shown.entries, &contact.entries);
        }
        self.rows.insert(
            name,
            Row {
                held: contact.clone(),
                shown,
                dirty: false,
                deleted: false,
                mark: Mark::None,
            },
        );
        Ok(())
    }

    async fn waiting(&mut self) -> std::result::Result<Vec<Waiting>, Refused> {
        Ok(self
            .rows
            .iter()
            .filter(|(_, r)| r.mark == Mark::Waiting && !r.dirty)
            .map(|(row, r)| Waiting {
                row: row.clone(),
                contact: r.shown.clone(),
            })
            .collect())
    }

    async fn hold(&mut self, row: &str) -> std::result::Result<(), Refused> {
        self.log.push(format!("hold {row}"));
        if let Some(r) = self.rows.get_mut(row) {
            r.mark = Mark::Waiting;
            r.dirty = false;
        }
        Ok(())
    }

    async fn merge(&mut self, from: &str, into: &str) -> std::result::Result<(), Refused> {
        self.log.push(format!("merge {from} {into}"));
        let Some(from) = self.rows.remove(from) else {
            return Ok(());
        };
        if let Some(into) = self.rows.get_mut(into) {
            for e in from.shown.entries {
                let has =
                    |all: &[Entry]| all.iter().any(|h| h.field == e.field && h.value == e.value);
                if !has(&into.shown.entries) && !has(&from.held.entries) {
                    into.shown.entries.push(e);
                }
            }
        }
        Ok(())
    }

    async fn release(&mut self, row: &str) -> std::result::Result<(), Refused> {
        self.log.push(format!("release {row}"));
        let Some(r) = self.rows.get_mut(row) else {
            return Ok(());
        };
        if r.mark == Mark::Waiting {
            r.mark = Mark::None;
        }
        r.shown.entries = replaced(&r.held.entries, &r.shown.entries, &[]);
        if r.shown.entries.is_empty() && (r.shown.name.is_empty() || r.shown.name == r.held.name) {
            self.rows.remove(row);
        } else {
            if !r.held.id.is_empty() {
                r.mark = Mark::Released;
            }
            r.held = nothing();
            r.dirty = false;
        }
        Ok(())
    }

    async fn remove(&mut self, row: &str) -> std::result::Result<(), Refused> {
        self.log.push(format!("remove {row}"));
        self.rows.remove(row);
        Ok(())
    }
}

fn nothing() -> Contact {
    Contact {
        id: String::new(),
        name: String::new(),
        entries: vec![],
    }
}

/// What a row has once what it was handed over as is replaced with `wanted`,
/// as `PhoneBook` does it: an entry that is wanted stays as it is, even with
/// a label of the phone's own; one that was handed over and isn't wanted
/// goes; anything else is the user's and stays. Each entry handed over
/// accounts for one on the phone.
fn replaced(held: &[Entry], shown: &[Entry], wanted: &[Entry]) -> Vec<Entry> {
    let value = |a: &Entry, b: &Entry| a.field == b.field && a.value == b.value;
    let take = |from: &mut Vec<Entry>, matching: &dyn Fn(&Entry) -> bool| {
        let at = from.iter().position(matching);
        if let Some(at) = at {
            from.remove(at);
        }
        at.is_some()
    };
    let all = wanted;
    let mut wanted = wanted.to_vec();
    let mut before = held.to_vec();
    let mut left = Vec::new();
    let mut kept = Vec::new();
    for s in shown {
        if take(&mut wanted, &|w| w.same(s)) {
            take(&mut before, &|h| h.same(s));
            kept.push(s.clone());
        } else {
            left.push(s);
        }
    }
    for s in left {
        let handed = before.iter().any(|h| h.same(s));
        if !handed && take(&mut wanted, &|w| value(w, s)) {
            take(&mut before, &|h| value(h, s));
            kept.push(s.clone());
        } else if handed {
            take(&mut before, &|h| h.same(s));
        } else if all.iter().any(|w| value(w, s)) || !take(&mut before, &|h| value(h, s)) {
            kept.push(s.clone());
        }
    }
    kept.extend(wanted);
    kept
}

impl Phone {
    fn edit(&mut self, row: &str, f: impl FnOnce(&mut Contact)) {
        let r = self.rows.get_mut(row).expect("a row");
        f(&mut r.shown);
        r.dirty = true;
    }

    fn delete(&mut self, row: &str) {
        let r = self.rows.get_mut(row).expect("a row");
        r.deleted = true;
        r.dirty = true;
    }

    /// A contact made on the phone.
    fn create(&mut self, contact: Contact) -> String {
        self.next += 1;
        let name = format!("made{}", self.next);
        self.rows.insert(
            name.clone(),
            Row {
                held: nothing(),
                shown: contact,
                dirty: true,
                deleted: false,
                mark: Mark::None,
            },
        );
        name
    }

    fn row_of(&self, name: &str) -> String {
        self.rows
            .iter()
            .find(|(_, r)| r.shown.name == name)
            .map_or_else(
                || panic!("no row for {name}: {self:?}"),
                |(row, _)| row.clone(),
            )
    }

    fn shown(&self) -> Vec<Contact> {
        let mut all: Vec<_> = self.rows.values().map(|r| r.shown.clone()).collect();
        all.sort_by(|a, b| a.id.cmp(&b.id));
        for c in &mut all {
            c.entries.sort();
        }
        all
    }
}

/// Runs `work` as the app does, in a runtime.
fn block_on<T>(work: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a runtime")
        .block_on(work)
}

fn graph() -> Result<Arc<Graph>> {
    let graph = Arc::new(Graph::new());
    for (name, field) in [
        ("mobile", "phone:mobile"),
        ("phone", "phone"),
        ("email", "email"),
        ("nickname", "nickname"),
    ] {
        let entity = graph.create_block(None, None, name)?;
        graph.create_block(Some(entity), None, &format!("##contact({field})"))?;
    }
    Ok(graph)
}

fn person(graph: &Arc<Graph>, name: &str, properties: &str) -> Result<BlockId> {
    let id = graph.create_block(None, None, name)?;
    graph.create_block(Some(id), None, properties)?;
    Ok(id)
}

fn entry(field: F, label: Option<&str>, value: &str) -> Entry {
    Entry {
        field,
        label: label.map(str::to_owned),
        value: value.to_owned(),
    }
}

/// [`reconcile`], with the report it gives when nothing fails.
fn reconciled<S: Store>(
    graph: &Arc<Graph>,
    store: &mut S,
    arrivals: Arrivals,
) -> std::result::Result<Report, Error<S::Error>> {
    let mut report = Report::default();
    block_on(reconcile(graph, store, arrivals, &mut report))?;
    Ok(report)
}

/// As [`reconciled`], for [`choose`].
fn chosen<S: Store>(
    graph: &Arc<Graph>,
    store: &mut S,
    row: &str,
    choice: Choice,
) -> std::result::Result<Report, Error<S::Error>> {
    let mut report = Report::default();
    block_on(choose(graph, store, row, choice, &mut report))?;
    Ok(report)
}

fn sync(graph: &Arc<Graph>, phone: &mut Phone) -> Report {
    reconciled(graph, phone, Arrivals::Take).expect("the fake store doesn't fail")
}

fn current(graph: &Arc<Graph>) -> Vec<Contact> {
    let mut all = block_on(contacts(graph)).expect("indexed");
    all.sort_by(|a, b| a.id.cmp(&b.id));
    for c in &mut all {
        c.entries.sort();
    }
    all
}

fn properties(graph: &Arc<Graph>, id: BlockId) -> String {
    graph
        .text(
            graph
                .properties_block(id)
                .expect("an entity")
                .expect("a properties block"),
        )
        .expect("a block")
}

#[test]
fn contacts_are_handed_over_once() -> Result<()> {
    let graph = graph()?;
    person(&graph, "Jane", "mobile:: 111")?;
    person(&graph, "Bob", "email:: b@x.example")?;
    person(&graph, "Nobody", "nickname::")?;
    let mut phone = Phone::default();

    let first = sync(&graph, &mut phone);
    assert_eq!((first.put, first.removed, first.changed), (2, 0, false));
    assert_eq!(phone.shown(), current(&graph));

    phone.log.clear();
    let second = sync(&graph, &mut phone);
    assert_eq!(second, Report::default());
    assert_eq!(phone.log, Vec::<String>::new(), "nothing touched");
    Ok(())
}

#[test]
fn the_graphs_changes_reach_the_phone() -> Result<()> {
    let graph = graph()?;
    let jane = person(&graph, "Jane", "mobile:: 111")?;
    let bob = person(&graph, "Bob", "email:: b@x.example")?;
    let mut phone = Phone::default();
    sync(&graph, &mut phone);

    graph.set_text(graph.properties_block(jane)?.unwrap(), "mobile:: 222")?;
    graph.rename_entity(bob, "Robert")?;
    graph.set_text(graph.properties_block(bob)?.unwrap(), "email::")?;
    person(&graph, "Cat", "phone:: 333")?;
    let report = sync(&graph, &mut phone);

    assert_eq!((report.put, report.released), (2, 1));
    assert_eq!(phone.shown(), current(&graph));
    assert_eq!(phone.rows.len(), 2, "Bob is no contact now");
    Ok(())
}

#[test]
fn an_edit_on_the_phone_reaches_the_graph() -> Result<()> {
    let graph = graph()?;
    let jane = person(&graph, "Jane", "mobile:: 111\nnickname:: J")?;
    let mut phone = Phone::default();
    sync(&graph, &mut phone);

    let row = phone.row_of("Jane");
    phone.edit(&row, |c| {
        c.name = "Jane Smith".to_owned();
        c.entries.remove(0);
        c.entries.push(entry(F::Email, None, "jane@x.example"));
    });
    let report = sync(&graph, &mut phone);

    assert!(report.changed);
    assert_eq!(
        (report.made.len(), report.put, report.removed),
        (0, 1, 0),
        "the row was edited, so it was put back as the graph has it, once"
    );
    assert_eq!(graph.entity_name(jane)?, "Jane Smith");
    assert_eq!(
        properties(&graph, jane),
        "nickname:: J\nemail:: jane@x.example\nalias:: Jane",
        "a rename keeps the old name"
    );
    assert!(!phone.rows[&row].dirty, "put back as the graph has it");
    assert_eq!(phone.shown(), current(&graph));
    Ok(())
}

#[test]
fn both_sides_changing_keeps_both() -> Result<()> {
    let graph = graph()?;
    let jane = person(&graph, "Jane", "mobile:: 111")?;
    let mut phone = Phone::default();
    sync(&graph, &mut phone);

    // The graph gains a nickname while the phone gains an email.
    graph.set_text(
        graph.properties_block(jane)?.unwrap(),
        "mobile:: 111\nnickname:: J",
    )?;
    let row = phone.row_of("Jane");
    phone.edit(&row, |c| {
        c.entries.push(entry(F::Email, None, "j@x.example"));
    });
    sync(&graph, &mut phone);

    let jane_now = current(&graph).remove(0);
    assert_eq!(jane_now.entries.len(), 3, "{jane_now:?}");
    assert_eq!(phone.shown(), current(&graph));
    Ok(())
}

#[test]
fn a_contact_made_on_the_phone_is_made_in_the_graph() -> Result<()> {
    let graph = graph()?;
    let mut phone = Phone::default();
    let row = phone.create(Contact {
        id: String::new(),
        name: "Dee".to_owned(),
        entries: vec![
            entry(F::Phone, Some("mobile"), "444"),
            entry(F::Website, None, "https://dee.example"),
        ],
    });
    let report = sync(&graph, &mut phone);

    assert_eq!((report.made.len(), report.changed), (1, true));
    assert_eq!(
        report.dropped.len(),
        1,
        "nothing in the graph fills website"
    );
    assert_eq!(report.dropped[0].0, "Dee");
    assert!(
        phone.rows[&row]
            .shown
            .entries
            .contains(&entry(F::Website, None, "https://dee.example")),
        "what the graph has nowhere for stays on the phone"
    );
    let made = current(&graph);
    assert_eq!(made.len(), 1);
    assert_eq!(
        phone.rows[&row].held.id, made[0].id,
        "the row is the entity's now"
    );
    assert_eq!(phone.rows[&row].held, made[0]);
    assert_eq!(phone.rows.len(), 1, "no second row for it");
    Ok(())
}

#[test]
fn a_contact_the_graph_has_nowhere_for_stays_on_the_phone() -> Result<()> {
    let graph = graph()?;
    let mut phone = Phone::default();
    let website = entry(F::Website, None, "https://dee.example");
    let row = phone.create(Contact {
        id: String::new(),
        name: "Dee".to_owned(),
        entries: vec![website.clone()],
    });
    let report = sync(&graph, &mut phone);
    assert_eq!(report.dropped, vec![("Dee".to_owned(), website.clone())]);
    assert_eq!((report.made.len(), report.released), (0, 1));
    assert_eq!(phone.rows[&row].shown.entries, vec![website]);
    assert_eq!(graph.roots().len(), 4, "no entity made");

    phone.log.clear();
    assert_eq!(sync(&graph, &mut phone), Report::default());
    assert_eq!(phone.log, Vec::<String>::new(), "left alone from then on");
    Ok(())
}

#[test]
fn a_label_the_graph_has_nowhere_for_is_kept_on_the_phone() -> Result<()> {
    let graph = graph()?;
    let mut phone = Phone::default();
    let car = entry(F::Phone, Some("car"), "555");
    let row = phone.create(Contact {
        id: String::new(),
        name: "Dee".to_owned(),
        entries: vec![car.clone()],
    });
    sync(&graph, &mut phone);
    assert_eq!(phone.rows[&row].shown.entries, vec![car.clone()]);
    let id = current(&graph)[0].id.parse().expect("an ID");
    assert_eq!(properties(&graph, id), "phone:: 555");

    // Edited again, the number isn't written a second time.
    phone.edit(&row, |c| {
        c.entries.push(entry(F::Email, None, "d@x.example"));
    });
    sync(&graph, &mut phone);
    assert_eq!(properties(&graph, id), "phone:: 555\nemail:: d@x.example");

    // And taken off on the phone, it goes from the graph.
    phone.edit(&row, |c| c.entries.retain(|e| *e != car));
    sync(&graph, &mut phone);
    assert_eq!(properties(&graph, id), "email:: d@x.example");
    Ok(())
}

#[test]
fn a_contact_the_graph_no_longer_has_keeps_what_is_only_on_the_phone() -> Result<()> {
    let graph = graph()?;
    let jane = person(&graph, "Jane", "mobile:: 111")?;
    let mut phone = Phone::default();
    sync(&graph, &mut phone);
    let row = phone.row_of("Jane");
    let website = entry(F::Website, None, "https://jane.example");
    phone.edit(&row, |c| c.entries.push(website.clone()));
    sync(&graph, &mut phone);

    graph.delete_block(jane)?;
    let report = sync(&graph, &mut phone);
    assert_eq!(report.released, 1);
    assert_eq!(phone.rows[&row].shown.entries, vec![website]);
    Ok(())
}

fn arriving() -> impl Strategy<Value = Entry> {
    let field = prop_oneof![
        Just(F::Phone),
        Just(F::Email),
        Just(F::Nickname),
        Just(F::Website),
    ];
    let label = prop_oneof![Just(None), Just(Some("mobile")), Just(Some("car"))];
    (field, label, "[a-c]").prop_map(|(f, l, v)| entry(f, l, &v))
}

proptest! {
    /// Nothing that arrives is lost: each entry is still on the phone, label
    /// and all, after it is taken in and after a later edit.
    #[test]
    fn nothing_that_arrives_is_lost(
        entries in proptest::collection::vec(arriving(), 0..6),
        later in arriving(),
    ) {
        let graph = graph()?;
        let mut phone = Phone::default();
        let row = phone.create(Contact {
            id: String::new(),
            name: "Dee".to_owned(),
            entries: entries.clone(),
        });
        sync(&graph, &mut phone);
        for e in &entries {
            prop_assert!(phone.rows[&row].shown.entries.contains(e), "{e:?} {phone:?}");
        }

        phone.edit(&row, |c| c.entries.push(later.clone()));
        sync(&graph, &mut phone);
        for e in entries.iter().chain([&later]) {
            prop_assert!(phone.rows[&row].shown.entries.contains(e), "{e:?} {phone:?}");
        }
        let graphs: usize = current(&graph).iter().map(|c| c.entries.len()).sum();
        prop_assert!(graphs <= entries.len() + 1, "nothing written twice over");
    }
}

#[test]
fn a_contact_edited_down_to_nothing_is_no_contact() -> Result<()> {
    let graph = graph()?;
    let jane = person(&graph, "Jane", "type:: person\nmobile:: 111")?;
    let mut phone = Phone::default();
    sync(&graph, &mut phone);

    let row = phone.row_of("Jane");
    phone.edit(&row, |c| c.entries.clear());
    let report = sync(&graph, &mut phone);

    assert_eq!((report.released, report.made.len(), report.put), (1, 0, 0));
    assert!(report.changed);
    assert!(phone.rows.is_empty());
    assert_eq!(properties(&graph, jane), "type:: person");
    Ok(())
}

#[test]
fn deleting_on_the_phone_keeps_the_page() -> Result<()> {
    let graph = graph()?;
    let jane = person(&graph, "Jane", "type:: person\nmobile:: 111")?;
    let mut phone = Phone::default();
    sync(&graph, &mut phone);

    let row = phone.row_of("Jane");
    phone.delete(&row);
    let report = sync(&graph, &mut phone);

    assert_eq!(report.removed, 1);
    assert!(report.changed, "the values came off the entity");
    assert!(phone.rows.is_empty());
    assert_eq!(properties(&graph, jane), "type:: person");
    assert!(graph.contains(jane));

    phone.log.clear();
    sync(&graph, &mut phone);
    assert!(phone.rows.is_empty(), "she doesn't come back");
    Ok(())
}

#[test]
fn an_edit_to_a_contact_deleted_in_the_graph_makes_it_again() -> Result<()> {
    let graph = graph()?;
    let jane = person(&graph, "Jane", "mobile:: 111")?;
    let mut phone = Phone::default();
    sync(&graph, &mut phone);
    graph.delete_block(jane)?;
    let row = phone.row_of("Jane");
    phone.edit(&row, |c| {
        c.entries.push(entry(F::Email, None, "j@x.example"));
    });
    let report = sync(&graph, &mut phone);
    assert_eq!(
        report.made.len(),
        1,
        "a new entity, not the one that was edited"
    );
    let now = current(&graph);
    assert_eq!(now.len(), 1);
    assert_eq!(now[0].entries.len(), 2);
    assert_eq!(phone.shown(), now);
    Ok(())
}

#[test]
fn an_untouched_contact_deleted_in_the_graph_goes_from_the_phone() -> Result<()> {
    let graph = graph()?;
    let jane = person(&graph, "Jane", "mobile:: 111")?;
    let mut phone = Phone::default();
    sync(&graph, &mut phone);
    graph.delete_block(jane)?;
    let report = sync(&graph, &mut phone);
    assert_eq!(report.released, 1);
    assert!(phone.rows.is_empty());
    Ok(())
}

#[test]
fn what_is_left_of_a_released_contact_is_never_taken_in() -> Result<()> {
    let graph = graph()?;
    let jane = person(&graph, "Jane", "mobile:: 111")?;
    let mut phone = Phone::default();
    sync(&graph, &mut phone);
    let row = phone.row_of("Jane");
    let website = entry(F::Website, None, "https://jane.example");
    phone.edit(&row, |c| c.entries.push(website));
    sync(&graph, &mut phone);
    graph.set_text(graph.properties_block(jane)?.unwrap(), "type:: person")?;
    sync(&graph, &mut phone);

    graph.set_text(graph.properties_block(jane)?.unwrap(), "mobile:: 222")?;
    sync(&graph, &mut phone);
    phone.edit(&row, |c| c.entries.push(entry(F::Phone, None, "333")));
    assert_eq!(sync(&graph, &mut phone), Report::default());

    phone.delete(&row);
    let report = sync(&graph, &mut phone);
    assert_eq!((report.removed, report.changed), (1, false));
    assert_eq!(properties(&graph, jane), "mobile:: 222");
    Ok(())
}

fn arrive(name: &str, entries: Vec<Entry>) -> Contact {
    Contact {
        id: String::new(),
        name: name.to_owned(),
        entries,
    }
}

fn mobile(value: &str) -> Entry {
    entry(F::Phone, Some("mobile"), value)
}

#[test]
fn a_contact_for_someone_with_a_page_adds_to_it() -> Result<()> {
    let graph = graph()?;
    let jane = person(&graph, "Jane Doe", "alias:: Janey Doe\ntype:: person")?;
    for name in ["jane doe", "Janey Doe"] {
        let mut phone = Phone::default();
        phone.create(arrive(name, vec![mobile("111")]));
        let report = sync(&graph, &mut phone);
        assert_eq!(
            (report.matched, report.made.len()),
            (vec![name.to_owned()], 0)
        );
        assert_eq!(phone.rows.len(), 1);
    }
    assert_eq!(current(&graph).len(), 1);
    assert_eq!(
        properties(&graph, jane),
        "alias:: Janey Doe\ntype:: person\nmobile:: 111",
        "and the second time adds nothing"
    );
    Ok(())
}

#[test]
fn a_contact_for_someone_who_is_one_already_leaves_one_row() -> Result<()> {
    let graph = graph()?;
    person(&graph, "Jane", "mobile:: 111 222")?;
    let mut phone = Phone::default();
    sync(&graph, &mut phone);
    let website = entry(F::Website, None, "https://jane.example");
    phone.create(arrive("Jane", vec![mobile("111 222"), website.clone()]));
    let old = phone.row_of("Jane");
    let report = sync(&graph, &mut phone);
    assert_eq!((report.matched.len(), report.merged), (1, 1));
    assert_eq!(phone.rows.len(), 1, "{phone:?} was {old}");
    let row = phone.rows.values().next().unwrap();
    assert!(row.shown.entries.contains(&website), "{row:?}");
    assert_eq!(current(&graph)[0].entries.len(), 1);
    Ok(())
}

#[test]
fn a_name_that_may_not_be_the_page_waits_for_the_user() -> Result<()> {
    let graph = graph()?;
    person(&graph, "Acme", "type:: company")?;
    person(&graph, "Sam Hill", "type:: person")?;
    person(&graph, "Sam Hill", "type:: hill")?;
    person(&graph, "Big Widgets", "type:: company")?;
    let before = graph.roots().len();
    let mut phone = Phone::default();
    let organisation = entry(F::Organisation, None, "Big Widgets");
    let rows = [
        phone.create(arrive("Acme", vec![mobile("1")])),
        phone.create(arrive("Sam Hill", vec![mobile("2")])),
        phone.create(arrive("Big Widgets", vec![mobile("3"), organisation])),
    ];
    let report = sync(&graph, &mut phone);

    assert_eq!(report.held.len(), 3, "{report:?}");
    assert!(!report.changed);
    assert_eq!(graph.roots().len(), before);
    assert!(
        rows.iter()
            .all(|r| phone.rows[r].mark == Mark::Waiting && !phone.rows[r].dirty)
    );
    phone.log.clear();
    assert_eq!(sync(&graph, &mut phone), Report::default());
    assert_eq!(phone.log, Vec::<String>::new());
    Ok(())
}

#[test]
fn the_user_says_what_a_waiting_contact_is() -> Result<()> {
    let graph = graph()?;
    let acme = person(&graph, "Acme", "type:: company")?;
    let mut phone = Phone::default();
    let first = phone.create(arrive("Acme", vec![mobile("1")]));
    sync(&graph, &mut phone);

    let report = chosen(&graph, &mut phone, &first, Choice::Into(acme)).unwrap();
    assert_eq!(report.matched, vec!["Acme".to_owned()]);
    assert_eq!(properties(&graph, acme), "type:: company\nmobile:: 1");

    let second = phone.create(arrive("Acme", vec![mobile("2")]));
    sync(&graph, &mut phone);
    assert_eq!(phone.rows[&second].mark, Mark::Waiting);
    let gone = person(&graph, "Gone", "type:: company")?;
    graph.delete_block(gone)?;
    assert_eq!(
        chosen(&graph, &mut phone, &second, Choice::Into(gone)).unwrap(),
        Report::default()
    );
    assert_eq!(current(&graph).len(), 1, "no page is made in its place");
    assert_eq!(phone.rows[&second].mark, Mark::Waiting);
    let report = chosen(&graph, &mut phone, &second, Choice::New).unwrap();
    assert_eq!(report.made, vec!["Acme".to_owned()]);
    assert_eq!(current(&graph).len(), 2);

    assert_eq!(
        chosen(&graph, &mut phone, &second, Choice::New).unwrap(),
        Report::default(),
        "it waits no longer"
    );
    Ok(())
}

#[test]
fn a_choice_is_reported_though_the_other_rows_cant_be_read() -> Result<()> {
    let graph = graph()?;
    let acme = person(&graph, "Acme", "type:: company")?;
    let mut phone = Phone::default();
    let row = phone.create(arrive("Acme", vec![mobile("1")]));
    sync(&graph, &mut phone);

    phone.busy = true;
    let report = chosen(&graph, &mut phone, &row, Choice::Into(acme)).unwrap();
    assert_eq!(report.matched, vec!["Acme".to_owned()]);
    Ok(())
}

#[test]
fn of_two_rows_for_one_page_the_one_just_arrived_is_kept() -> Result<()> {
    let graph = graph()?;
    let mut phone = Phone::default();
    let first = phone.create(arrive("Jane Doe", vec![mobile("111")]));
    sync(&graph, &mut phone);
    // An edit to the old row doesn't make it the new one.
    phone.edit(&first, |c| c.entries.push(mobile("222")));
    let second = phone.create(arrive("Jane Doe", vec![mobile("111")]));
    let report = sync(&graph, &mut phone);
    assert_eq!(report.merged, 1);
    assert_eq!(phone.rows.keys().collect::<Vec<_>>(), [&second]);
    Ok(())
}

#[test]
fn a_shared_number_is_one_however_it_is_spaced() -> Result<()> {
    let graph = graph()?;
    person(&graph, "Sam", "mobile:: 07700 900123")?;
    let mut phone = Phone::default();
    phone.create(arrive("Sam", vec![mobile("07700-900123")]));
    let report = sync(&graph, &mut phone);
    assert_eq!((report.matched.len(), report.held.len()), (1, 0));
    Ok(())
}

#[test]
fn someone_elses_company_is_not_their_name() -> Result<()> {
    let graph = graph()?;
    person(&graph, "Jane Doe", "type:: person")?;
    let mut phone = Phone::default();
    let organisation = entry(F::Organisation, None, "Acme");
    phone.create(arrive("Jane Doe", vec![organisation]));
    let report = sync(&graph, &mut phone);
    assert_eq!((report.matched.len(), report.held.len()), (1, 0));
    Ok(())
}

#[test]
fn an_arrival_the_page_has_under_another_label_adds_nothing() -> Result<()> {
    let graph = graph()?;
    let jane = person(&graph, "Jane Doe", "mobile:: 111")?;
    let mut phone = Phone::default();
    // Nor under a label the graph has nowhere for.
    for label in [None, Some("car")] {
        phone.create(arrive("Jane Doe", vec![entry(F::Phone, label, "111")]));
        sync(&graph, &mut phone);
        assert_eq!(properties(&graph, jane), "mobile:: 111");
    }
    // One the graph has a property for is another entry.
    let office = person(&graph, "Sam Hill", "phone:: 111")?;
    phone.create(arrive("Sam Hill", vec![mobile("111")]));
    sync(&graph, &mut phone);
    assert_eq!(properties(&graph, office), "phone:: 111\nmobile:: 111");
    Ok(())
}

#[test]
fn a_refused_put_makes_no_second_page() -> Result<()> {
    for name in ["Dee", "Dee Smith"] {
        let graph = graph()?;
        let mut phone = Phone::default();
        phone.create(arrive(name, vec![mobile("444")]));
        phone.failing = 1;
        assert!(reconciled(&graph, &mut phone, Arrivals::Take).is_err());
        let pages = graph.roots().len();

        sync(&graph, &mut phone);
        assert_eq!(graph.roots().len(), pages);
        assert_eq!(current(&graph)[0].entries.len(), 1);
        assert_eq!(sync(&graph, &mut phone), Report::default());
    }
    Ok(())
}

#[test]
fn two_of_one_name_arriving_together_make_one_page() -> Result<()> {
    for (name, held) in [("Dee", 1), ("Dee Smith", 0)] {
        let graph = graph()?;
        let mut phone = Phone::default();
        phone.create(arrive(name, vec![mobile("1")]));
        phone.create(arrive(name, vec![mobile("2")]));
        let report = sync(&graph, &mut phone);
        assert_eq!((report.made.len(), report.held.len()), (1, held));
        assert_eq!(current(&graph).len(), 1);
        assert_eq!(phone.rows.len(), 1 + held);
    }
    Ok(())
}

/// Accepts all that would be suggested now, as the user who has just been
/// shown it does.
fn accept_all(
    graph: &Arc<Graph>,
    phone: &mut Phone,
) -> std::result::Result<Report, Error<Refused>> {
    let shown = shown(graph, phone);
    let mut report = Report::default();
    block_on(accept(graph, phone, &shown, &mut report)).map(|()| report)
}

/// What each waiting row would be suggested as.
fn shown(graph: &Arc<Graph>, phone: &mut Phone) -> Vec<(String, Choice)> {
    let waiting = block_on(phone.waiting()).expect("the fake store doesn't fail");
    let (rows, arrived): (Vec<_>, Vec<_>) = waiting.into_iter().map(|w| (w.row, w.contact)).unzip();
    let suggested = block_on(places(graph, arrived)).expect("indexed");
    rows.into_iter()
        .zip(suggested)
        .filter_map(|(row, (to, _))| match to {
            Match::New => Some((row, Choice::New)),
            Match::Into(id) => Some((row, Choice::Into(id))),
            Match::Unsure(_) => None,
        })
        .collect()
}

#[test]
fn only_what_was_shown_and_is_still_so_is_accepted() -> Result<()> {
    let graph = graph()?;
    let acme = person(&graph, "Acme", "type:: company\nmobile:: 1")?;
    let mut phone = Phone::default();
    // Clear, by the number it shares; the next is only so once that is in.
    phone.create(arrive("Acme", vec![mobile("1"), mobile("2")]));
    let doubtful = phone.create(arrive("Acme", vec![mobile("2"), mobile("3")]));
    reconciled(&graph, &mut phone, Arrivals::Review).unwrap();
    let seen = shown(&graph, &mut phone);
    let late = phone.create(arrive("Sam Hill", vec![mobile("4")]));
    reconciled(&graph, &mut phone, Arrivals::Review).unwrap();

    let mut report = Report::default();
    block_on(accept(&graph, &mut phone, &seen, &mut report)).unwrap();
    assert_eq!(report.matched, vec!["Acme".to_owned()]);
    assert_eq!(phone.rows[&doubtful].mark, Mark::Waiting);
    assert_eq!(phone.rows[&late].mark, Mark::Waiting, "never shown");

    // Shown as a new page, and there is one of the name by now.
    let mut seen = shown(&graph, &mut phone);
    seen.retain(|(row, _)| *row == late);
    person(&graph, "Sam Hill", "type:: person")?;
    let mut report = Report::default();
    block_on(accept(&graph, &mut phone, &seen, &mut report)).unwrap();
    assert_eq!(phone.rows[&late].mark, Mark::Waiting);
    assert_eq!(
        properties(&graph, acme),
        "type:: company\nmobile:: 1\nmobile:: 2"
    );
    Ok(())
}

#[test]
fn a_contact_with_nothing_to_make_a_page_of_is_not_offered_one() -> Result<()> {
    let graph = graph()?;
    let nothing = [
        arrive("Sam", vec![]),
        arrive("Sam", vec![mobile(" ")]),
        arrive("Sam", vec![entry(F::Website, None, "x.example")]),
        arrive("", vec![mobile("\n1")]),
    ];
    let suggested = |contacts| -> Result<Vec<Match>> {
        let places = block_on(places(&graph, contacts))?;
        Ok(places.into_iter().map(|(to, _)| to).collect())
    };
    assert_eq!(
        suggested(nothing.to_vec())?,
        vec![Match::Unsure(Vec::new()); nothing.len()]
    );
    assert_eq!(
        suggested(vec![arrive("Sam", vec![mobile("1")])])?,
        [Match::New]
    );
    Ok(())
}

#[test]
fn what_is_accepted_before_a_failure_is_reported() -> Result<()> {
    let graph = graph()?;
    let mut phone = Phone::default();
    phone.create(arrive("Ann Lee", vec![mobile("1")]));
    phone.create(arrive("Bob Ray", vec![mobile("2")]));
    reconciled(&graph, &mut phone, Arrivals::Review).unwrap();
    let seen = shown(&graph, &mut phone);
    phone.failing = 1;
    let mut report = Report::default();
    assert!(block_on(accept(&graph, &mut phone, &seen, &mut report)).is_err());
    assert!(report.changed);
    assert_eq!(report.made, vec!["Ann Lee".to_owned()]);
    Ok(())
}

#[test]
fn under_review_nothing_is_done_until_the_user_says() -> Result<()> {
    let graph = graph()?;
    let jane = person(&graph, "Jane Doe", "type:: person")?;
    person(&graph, "Acme", "type:: company")?;
    let before = graph.roots().len();
    let mut phone = Phone::default();
    phone.create(arrive("Jane Doe", vec![mobile("1")]));
    phone.create(arrive("Sam Hill", vec![mobile("2")]));
    let doubtful = phone.create(arrive("Acme", vec![mobile("3")]));

    let report = reconciled(&graph, &mut phone, Arrivals::Review).unwrap();
    assert_eq!((report.held.len(), report.changed), (3, false));
    assert_eq!(graph.roots().len(), before);

    let report = accept_all(&graph, &mut phone).unwrap();
    assert_eq!(report.matched, vec!["Jane Doe".to_owned()]);
    assert_eq!(report.made, vec!["Sam Hill".to_owned()]);
    assert_eq!(properties(&graph, jane), "type:: person\nmobile:: 1");
    assert_eq!(
        phone.rows[&doubtful].mark,
        Mark::Waiting,
        "the doubtful one still waits"
    );
    assert_eq!(accept_all(&graph, &mut phone).unwrap(), Report::default());

    // What was handed over is edited as ever, review or not.
    let row = phone.row_of("Sam Hill");
    phone.edit(&row, |c| c.entries.push(mobile("4")));
    let report = reconciled(&graph, &mut phone, Arrivals::Review).unwrap();
    assert!(report.changed && report.held.is_empty());
    Ok(())
}

#[derive(Debug, Clone)]
enum Op {
    /// Something happens to the graph's `n`th entity.
    GraphAdd(usize, String),
    GraphRename(usize, String),
    GraphDelete(usize),
    /// Something happens to the phone's `n`th row.
    PhoneAdd(usize, String),
    PhoneRemoveFirst(usize),
    PhoneRename(usize, String),
    PhoneDelete(usize),
    PhoneCreate(String, String),
    /// An entry of any field and label, the graph's or not.
    PhoneAddAny(usize, Entry),
    /// The next write of a row fails.
    Refuse,
    /// Contacts made on the phone are left to be looked over.
    Review,
    /// The user says yes to all that is suggested.
    Accept,
    Sync,
}

/// A name for a contact made on the phone: often one a page has.
fn name() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("Ann".to_owned()),
        Just("Ben Bo".to_owned()),
        Just("Dee".to_owned()),
        "[a-z]{1,4}( [a-z]{1,4})?",
    ]
}

fn op() -> impl Strategy<Value = Op> {
    let value = "[a-z0-9 ]{1,6}".prop_filter("something", |s| !s.trim().is_empty());
    prop_oneof![
        (0..4usize, value.clone()).prop_map(|(i, v)| Op::GraphAdd(i, v)),
        (0..4usize, value.clone()).prop_map(|(i, v)| Op::GraphRename(i, v)),
        (0..4usize).prop_map(Op::GraphDelete),
        (0..4usize, value.clone()).prop_map(|(i, v)| Op::PhoneAdd(i, v)),
        (0..4usize).prop_map(Op::PhoneRemoveFirst),
        (0..4usize, value.clone()).prop_map(|(i, v)| Op::PhoneRename(i, v)),
        (0..4usize).prop_map(Op::PhoneDelete),
        (name(), value).prop_map(|(n, v)| Op::PhoneCreate(n, v)),
        Just(Op::Refuse),
        Just(Op::Review),
        Just(Op::Accept),
        ((0..4usize), arriving()).prop_map(|(i, e)| Op::PhoneAddAny(i, e)),
        Just(Op::Sync),
    ]
}

proptest! {
    /// Whatever happens on either side, a reconcile ends with the phone
    /// showing exactly the graph's contacts and nothing left to do, and
    /// another one touches nothing.
    #[test]
    fn it_always_converges(ops in proptest::collection::vec(op(), 0..14)) {
        let graph = graph()?;
        let mut people = vec![
            person(&graph, "Ann", "mobile:: 1")?,
            person(&graph, "Ben", "email:: b@x.example")?,
            person(&graph, "Cat", "phone:: 3\nnickname:: C")?,
        ];
        let mut phone = Phone::default();
        sync(&graph, &mut phone);

        for op in ops {
            let rows: Vec<String> = phone.rows.keys().cloned().collect();
            match op {
                Op::GraphAdd(i, v) => {
                    if let Some(&id) = people.get(i).filter(|&&id| graph.contains(id)) {
                        // There is no block left once its lines are all gone.
                        match graph.properties_block(id)? {
                            Some(block) => {
                                let text = graph.text(block)?;
                                graph.set_text(block, &format!("{text}\nphone:: {v}"))?;
                            }
                            None => {
                                graph.create_block(Some(id), Some(0), &format!("phone:: {v}"))?;
                            }
                        }
                    }
                }
                Op::GraphRename(i, v) => {
                    if let Some(&id) = people.get(i).filter(|&&id| graph.contains(id)) {
                        graph.rename_entity(id, v.trim())?;
                    }
                }
                Op::GraphDelete(i) => {
                    if let Some(&id) = people.get(i).filter(|&&id| graph.contains(id)) {
                        graph.delete_block(id)?;
                    }
                }
                Op::PhoneAdd(i, v) => {
                    if let Some(row) = rows.get(i) {
                        phone.edit(row, |c| c.entries.push(entry(F::Phone, Some("mobile"), v.trim())));
                    }
                }
                Op::PhoneRemoveFirst(i) => {
                    if let Some(row) = rows.get(i) {
                        phone.edit(row, |c| {
                            if !c.entries.is_empty() {
                                c.entries.remove(0);
                            }
                        });
                    }
                }
                Op::PhoneRename(i, v) => {
                    if let Some(row) = rows.get(i) {
                        phone.edit(row, |c| c.name = v.trim().to_owned());
                    }
                }
                Op::PhoneDelete(i) => {
                    if let Some(row) = rows.get(i) {
                        phone.delete(row);
                    }
                }
                Op::PhoneCreate(name, v) => {
                    phone.create(Contact {
                        id: String::new(),
                        name: name.trim().to_owned(),
                        entries: vec![entry(F::Email, None, v.trim())],
                    });
                }
                Op::PhoneAddAny(i, e) => {
                    if let Some(row) = rows.get(i) {
                        phone.edit(row, |c| c.entries.push(e));
                    }
                }
                Op::Refuse => phone.failing = 1,
                Op::Review => drop(reconciled(&graph, &mut phone, Arrivals::Review)),
                Op::Accept => drop(accept_all(&graph, &mut phone)),
                Op::Sync => drop(reconciled(&graph, &mut phone, Arrivals::Take)),
            }
            people.retain(|&id| graph.contains(id));
        }

        phone.failing = 0;
        sync(&graph, &mut phone);
        prop_assert!(phone.rows.values().all(|r| !r.deleted && (r.mark == Mark::Released || !r.dirty)));
        let mut ids: Vec<_> = phone.rows.values().map(|r| &r.held.id).filter(|id| !id.is_empty()).collect();
        let rows = ids.len();
        ids.sort();
        ids.dedup();
        prop_assert_eq!(ids.len(), rows, "one row for an entity");
        for row in phone.rows.values().filter(|r| !r.held.id.is_empty()) {
            for e in &row.held.entries {
                let count = |entries: &[Entry]| {
                    entries.iter().filter(|s| s.field == e.field && s.value == e.value).count()
                };
                prop_assert!(
                    count(&row.shown.entries) >= count(&row.held.entries),
                    "{e:?} isn't shown: {row:?}"
                );
            }
        }
        let mut held: Vec<_> = phone
            .rows
            .values()
            .map(|r| r.held.clone())
            .filter(|c| !c.id.is_empty())
            .collect();
        held.sort_by(|a, b| a.id.cmp(&b.id));
        for c in &mut held {
            c.entries.sort();
        }
        prop_assert_eq!(held, current(&graph), "it was handed the graph's contacts");

        phone.log.clear();
        let again = sync(&graph, &mut phone);
        prop_assert_eq!(again, Report::default());
        prop_assert_eq!(phone.log, Vec::<String>::new());
    }
}
