//! Keeping the phone's contacts in step with a graph, while the app runs.
//!
//! The phone has one account for all its contacts and the device can have
//! several graphs, so one graph has the phone: the one this device's settings
//! name ([`Phone::graph`]), whichever is shown. Every graph is kept open while
//! the app runs, so [`Contacts`] is a resident (`companions.rs`) and not a
//! companion of the graph shown: it goes on while another is in front.
//!
//! The graph is in this process and nowhere else, so the contacts can only be
//! reconciled while the app is running: when the graph changes, when the user
//! has turned contacts on, and now and then to look for an edit made in the
//! contacts app. `quiddity-contacts` does the reconciling; this decides when,
//! and knows nothing of Tauri's or Android's workings, so that it can be tested
//! on its own (`phone.rs` is the real phone).

use async_trait::async_trait;
use quiddity_contacts::{Arrivals, Choice, Match, Report, Store, Waiting};
use quiddity_core::BlockId;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tauri_plugin_quiddity_contacts::Status;
use tokio::sync::{Mutex, MutexGuard, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep_until, timeout, timeout_at};
use tracing::{debug, warn};

use crate::companions::{Change, Resident};
use crate::library::Library;
use crate::process::Lent;
use crate::session::{Error, Session};

/// How often the contacts app is looked at for an edit, when nothing else has
/// woken the loop. It is a cheap question: which rows are dirty.
const POLL: Duration = Duration::from_secs(5);

/// How long the graph is left alone after a change before the contacts are
/// reconciled, so that typing is one reconcile and not one a keystroke.
const QUIET: Duration = Duration::from_secs(2);

/// The phone's contacts, and which graph this device has them be. Every call
/// may block.
pub trait Phone: Send + Sync + 'static {
    type Rows<'a>: Store;

    /// The contacts kept under Quiddity's account.
    fn rows(&self) -> Self::Rows<'_>;
    fn status(&self) -> impl Future<Output = Result<Status, Error>> + Send;
    /// Makes the account, asking for the permission if it hasn't been given.
    fn enable(&self) -> impl Future<Output = Result<Status, Error>> + Send;
    /// Removes the account, and its contacts with it.
    fn disable(&self) -> impl Future<Output = Result<Status, Error>> + Send;
    /// The name of the graph whose contacts these are, if one's are.
    fn graph(&self) -> Option<String>;
    fn set_graph(&self, name: Option<&str>) -> impl Future<Output = Result<(), Error>> + Send;
    /// What is to be done with contacts made on the phone.
    fn arrivals(&self) -> Arrivals;
    fn set_arrivals(&self, arrivals: Arrivals) -> impl Future<Output = Result<(), Error>> + Send;
}

/// What the user has said to do with waiting contacts.
enum Settle {
    Choose { row: String, choice: Choice },
    Accept(Vec<(String, Choice)>),
}

/// Where contacts stand, for the page.
#[derive(Debug, Serialize)]
pub struct View {
    /// `enabled` is whether they are on: there is an account, and a graph that
    /// has it.
    #[serde(flatten)]
    status: Status,
    /// The graph whose contacts are the phone's, which needn't be the one
    /// shown.
    graph: Option<String>,
    /// The graph shown.
    current: String,
    /// Contacts made on the phone that the user is to say the page of.
    waiting: Vec<Arrival>,
    /// Whether contacts made on the phone wait to be looked over.
    review: bool,
    /// What has become of contacts made on the phone since contacts were
    /// turned on, or the app started.
    recent: Recent,
}

/// A contact that is waiting.
#[derive(Debug, Serialize)]
pub struct Arrival {
    row: String,
    name: String,
    /// Its values, to tell it from others of the name.
    values: Vec<String>,
    /// The pages it may be.
    pages: Vec<Page>,
    /// What accepting it would do, if there is no doubt.
    suggested: Option<Suggested>,
}

/// What would be done with a waiting contact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Suggested {
    NewPage,
    /// It joins the page with this ID.
    Join(String),
}

/// A page a waiting contact may be.
#[derive(Debug, Serialize)]
pub struct Page {
    id: String,
    name: String,
}

/// What has become of contacts made on the phone, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Recent {
    /// Added to a page that was there.
    matched: Vec<String>,
    /// Given a page of their own.
    made: Vec<String>,
    /// Values that are on the phone and in no page.
    kept: Vec<Kept>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Kept {
    name: String,
    value: String,
}

impl Recent {
    fn add(&mut self, report: &Report) {
        self.matched.extend(report.matched.iter().cloned());
        self.made.extend(report.made.iter().cloned());
        for (name, entry) in &report.dropped {
            let kept = Kept {
                name: name.clone(),
                value: entry.value.clone(),
            };
            // An edit to the contact reports it again.
            if !self.kept.contains(&kept) {
                self.kept.push(kept);
            }
        }
    }
}

/// What is known of the phone's contacts beyond what is on the phone, shared
/// with the loop. It is held for each go at them, so that there is one at a
/// time.
type Tally = Arc<Mutex<Recent>>;

async fn tally(of: &Tally) -> MutexGuard<'_, Recent> {
    of.lock().await
}

/// Finds the graph in a directory, if it is open, shown or not.
type Find = fn(&Path, Lent) -> Option<Session>;

/// The resident that keeps the phone's contacts in step, and what turns that
/// on and off.
pub struct Contacts<P> {
    phone: Arc<P>,
    library: Library,
    find: Find,
    looping: Mutex<Option<Looping>>,
    recent: Tally,
}

/// The user's leave to keep the contacts of the graph in a directory. Another
/// may be shown by the time they give it, and it isn't for that one.
pub struct Asked(PathBuf);

/// The loop that is running, and how to stop it.
struct Looping {
    stop: oneshot::Sender<()>,
    ended: JoinHandle<()>,
}

impl<P: Phone> Contacts<P> {
    pub fn new(phone: P, library: Library, find: Find) -> Self {
        Self {
            phone: Arc::new(phone),
            library,
            find,
            looping: Mutex::new(None),
            recent: Tally::default(),
        }
    }

    fn name(&self, session: &Session) -> String {
        self.library.listed_as(session.store().dir())
    }

    /// Whether the phone's contacts are those of the graph called `name`.
    pub fn is_of(&self, name: &str) -> bool {
        self.phone.graph().as_deref() == Some(name)
    }

    /// Where they stand, while `session` is the graph shown.
    pub async fn view(&self, session: &Session) -> Result<View, Error> {
        let mut status = self.phone.status().await?;
        let graph = self.phone.graph();
        status.enabled &= graph.is_some();
        let waiting = match graph.as_deref().filter(|_| status.enabled) {
            Some(name) => self.arrivals(name).await?,
            None => Vec::new(),
        };
        // Removing the account in the system's settings ends what is listed.
        let recent = if status.enabled {
            tally(&self.recent).await.clone()
        } else {
            Recent::default()
        };
        Ok(View {
            status,
            graph,
            current: self.name(session),
            waiting,
            review: self.phone.arrivals() == Arrivals::Review,
            recent,
        })
    }

    /// The contacts waiting on the user, if the graph they are for is open.
    async fn arrivals(&self, graph: &str) -> Result<Vec<Arrival>, Error> {
        let Some(session) = (self.find)(&self.library.dir_listed(graph), Lent::LeftOut) else {
            return Ok(Vec::new());
        };
        let waiting = self
            .phone
            .rows()
            .waiting()
            .await
            .map_err(|e| Error::Contacts(e.to_string()))?;
        if waiting.is_empty() {
            return Ok(Vec::new());
        }
        let contacts = waiting.iter().map(|w| w.contact.clone()).collect();
        let pages = session.places(contacts).await?;
        Ok(waiting.into_iter().zip(pages).map(arrival).collect())
    }

    /// Makes the waiting contact in `row` the page `page`, or with none a new
    /// one. `graph` is the one the user was shown it for: the phone's contacts
    /// may have moved to another since, where the page isn't.
    pub async fn choose(
        &self,
        current: &Session,
        graph: String,
        row: String,
        page: Option<String>,
    ) -> Result<View, Error> {
        let choice = choice(page)?;
        self.settle(current, graph, Settle::Choose { row, choice })
            .await
    }

    /// Does what was suggested for waiting contacts of `graph`. `shown` is
    /// what the user saw and said yes to: each row, and the page it was to
    /// join, or none for a new one.
    pub async fn accept(
        &self,
        current: &Session,
        graph: String,
        shown: Vec<(String, Option<String>)>,
    ) -> Result<View, Error> {
        let shown = shown
            .into_iter()
            .map(|(row, page)| Ok((row, choice(page)?)))
            .collect::<Result<Vec<_>, Error>>()?;
        self.settle(current, graph, Settle::Accept(shown)).await
    }

    /// Says what is to be done with contacts made on the phone from now on.
    pub async fn review(&self, current: &Session, arrivals: Arrivals) -> Result<View, Error> {
        {
            // In turn with the loop, which mustn't act on a setting that isn't
            // kept yet, and with a move, which writes the same file.
            let _turn = tally(&self.recent).await;
            self.phone.set_arrivals(arrivals).await?;
        }
        self.view(current).await
    }

    /// Does `settle` to the contacts' graph and the phone, in turn with the
    /// loop, if that graph is still `graph`, which the user was shown.
    async fn settle(
        &self,
        current: &Session,
        graph: String,
        settle: Settle,
    ) -> Result<View, Error> {
        let session = (self.find)(&self.library.dir_listed(&graph), Lent::LeftOut);
        {
            // Held from the check to the end, so that they can't move between.
            let mut recent = tally(&self.recent).await;
            if self.phone.graph() != Some(graph) {
                return Err(Error::Contacts(
                    "the phone's contacts are another graph's now".to_owned(),
                ));
            }
            let session = session
                .ok_or_else(|| Error::Contacts("the contacts' graph isn't open".to_owned()))?;
            let mut rows = self.phone.rows();
            let record = |report: &Report| recent.add(report);
            match settle {
                Settle::Choose { row, choice } => {
                    session
                        .choose_contact(&mut rows, &row, choice, record)
                        .await?
                }
                Settle::Accept(shown) => session.accept_contacts(&mut rows, &shown, record).await?,
            };
        }
        self.view(current).await
    }

    /// Asks the user for what keeping the contacts of the graph in `dir` needs,
    /// which can take as long as they like. [`Contacts::keep`] is what then turns
    /// them on. `meant` is the graph the user was looking at, which `dir` isn't
    /// if another was opened while their answer was on its way.
    pub async fn ask(&self, dir: PathBuf, meant: &str) -> Result<Asked, Error> {
        if self.library.listed_as(&dir) != meant {
            return Err(another_opened());
        }
        if self.phone.enable().await?.enabled {
            Ok(Asked(dir))
        } else {
            Err(Error::Contacts(
                "the phone made no account for contacts".to_owned(),
            ))
        }
    }

    /// Makes the phone's contacts those of `session`, the graph shown, if it is
    /// the one `asked` for. The graph they were of is first given what has been
    /// edited on the phone, as nothing there says which graph a contact is from.
    pub async fn keep(
        &self,
        change: &Change<'_>,
        asked: Asked,
        session: &Session,
    ) -> Result<View, Error> {
        if asked.0 != session.store().dir() {
            return Err(another_opened());
        }
        self.stop().await;
        let kept = self.hand_over(self.name(session)).await;
        change.restart_resident(self).await;
        kept?;
        self.view(session).await
    }

    /// The phone has none of the first graph's contacts by the time it is the
    /// other's. Any left would be taken for the other's if they were edited, and
    /// so be sent to the devices that have it.
    async fn hand_over(&self, to: String) -> Result<(), Error> {
        let from = self.phone.graph().filter(|from| *from != to);
        let session = from.as_ref().and_then(|name| self.running(name));
        let phone = &*self.phone;
        let mut recent = tally(&self.recent).await;
        if let Some(from) = from {
            match session {
                Some(session) => drop(step(&session, phone, Look::Edits, &mut recent).await?),
                None if !edited(phone).await? => {}
                None => {
                    return Err(Error::Contacts(format!(
                        "contacts have been edited on this phone for the graph {from}, which \
                         isn't open to take the edits: turn contacts off first to lose them"
                    )));
                }
            }
            clear(phone).await?;
        }
        phone.set_graph(Some(&to)).await?;
        // What is listed is of the contacts now here.
        *recent = Recent::default();
        Ok(())
    }

    /// Turns contacts off, whichever graph they are of. Edits made on the phone
    /// are taken into it first if they can be: they go with the account.
    pub async fn turn_off(&self, change: &Change<'_>, session: &Session) -> Result<View, Error> {
        self.stop().await;
        let of = self.phone.graph().and_then(|name| self.running(&name));
        let off = self.remove_account(of).await;
        change.restart_resident(self).await;
        off?;
        self.view(session).await
    }

    async fn remove_account(&self, of: Option<Session>) -> Result<(), Error> {
        let phone = &*self.phone;
        let mut recent = tally(&self.recent).await;
        if let Some(of) = of
            && let Err(e) = step(&of, phone, Look::Edits, &mut recent).await
        {
            // A row is cleared only once the graph has what it said, so one
            // still dirty has what is nowhere else.
            if edited(phone).await? {
                return Err(Error::Contacts(format!(
                    "edits made on this phone couldn't be taken in, and would be lost: {e}"
                )));
            }
            warn!(error = %e, "the phone's contacts couldn't be brought up to date");
        }
        // Removing the account would take these with it, and they are nowhere
        // else.
        let waiting = phone.rows().waiting().await.map_or(0, |rows| rows.len());
        if waiting > 0 {
            return Err(Error::Contacts(format!(
                "{waiting} contacts made on this phone are waiting for you, and would be \
                 lost: add them, or delete them on the phone, then turn this off"
            )));
        }
        if phone.disable().await?.enabled {
            return Err(Error::Contacts(
                "the phone kept the account and its contacts".to_owned(),
            ));
        }
        phone.set_graph(None).await?;
        *recent = Recent::default();
        Ok(())
    }

    /// The graph called `name`, to take in the phone's edits while contacts are
    /// changed. One that a background run lent will do for that: it is let go
    /// straight after, and the caller holds `process::opening`.
    fn running(&self, name: &str) -> Option<Session> {
        (self.find)(&self.library.dir_listed(name), Lent::Included)
    }

    async fn looping(&self) -> Option<Looping> {
        self.looping.lock().await.take()
    }
}

#[async_trait]
impl<P: Phone> Resident for Contacts<P> {
    async fn start(&self) {
        // The setting changes only with this stopped (`keep`, `turn_off`).
        let Some(name) = self.phone.graph() else {
            return;
        };
        let (stop, stopped) = oneshot::channel();
        let (find, dir) = (self.find, self.library.dir_listed(&name));
        let phone = Arc::clone(&self.phone);
        let recent = Arc::clone(&self.recent);
        let go = move |session: Session, look| {
            let (phone, recent) = (Arc::clone(&phone), Arc::clone(&recent));
            async move {
                let mut recent = tally(&recent).await;
                step(&session, &*phone, look, &mut recent).await
            }
        };
        let ended = tokio::spawn(run(
            move || find(&dir, Lent::LeftOut),
            stopped,
            POLL,
            QUIET,
            go,
        ));
        *self.looping.lock().await = Some(Looping { stop, ended });
    }

    async fn stop(&self) {
        if let Some(Looping { stop, ended }) = self.looping().await {
            // Either fails only if the loop has gone already.
            let _ = stop.send(());
            drop(ended.await);
        }
    }
}

/// What a go at it looks at.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Look {
    /// The whole phone: the graph changed, or contacts were just turned on.
    Everything,
    /// Only whether the phone has an edit, and nothing more if it hasn't: a
    /// poll. One it gave before that couldn't be saved is as good as one it has.
    Edits,
}

async fn edited<P: Phone>(phone: &P) -> Result<bool, Error> {
    let edited = phone.rows().edited().await;
    Ok(!edited
        .map_err(|e| Error::Contacts(e.to_string()))?
        .is_empty())
}

fn arrival((waiting, (to, pages)): (Waiting, (Match, Vec<(String, String)>))) -> Arrival {
    let suggested = match to {
        Match::New => Some(Suggested::NewPage),
        Match::Into(id) => Some(Suggested::Join(id.to_string())),
        Match::Unsure(_) => None,
    };
    Arrival {
        row: waiting.row,
        name: waiting.contact.name,
        values: waiting
            .contact
            .entries
            .into_iter()
            .map(|e| e.value)
            .collect(),
        pages: pages
            .into_iter()
            .map(|(id, name)| Page { id, name })
            .collect(),
        suggested,
    }
}

fn another_opened() -> Error {
    Error::Contacts("another graph has been opened since contacts were asked for".to_owned())
}

/// What the user says a waiting contact is: the page `page`, or with none a
/// new one.
fn choice(page: Option<String>) -> Result<Choice, Error> {
    let Some(id) = page else {
        return Ok(Choice::New);
    };
    id.parse::<BlockId>()
        .map(Choice::Into)
        .map_err(|_| Error::Contacts(format!("{id} isn't a page")))
}

/// Takes what was handed over off the phone, and leaves the account and what
/// is only on the phone. It fails on a contact that has been edited, rather
/// than lose the edit.
async fn clear<P: Phone>(phone: &P) -> Result<(), Error> {
    let failed = |e: <P::Rows<'_> as Store>::Error| Error::Contacts(e.to_string());
    let mut rows = phone.rows();
    for held in rows.held().await.map_err(failed)? {
        rows.release(&held.row).await.map_err(failed)?;
    }
    Ok(())
}

/// One go at it. Nothing if contacts are off, as they are when the user has
/// removed the account in the system's settings.
async fn step<P: Phone>(
    session: &Session,
    phone: &P,
    look: Look,
    recent: &mut Recent,
) -> Result<Option<Report>, Error> {
    if !phone.status().await?.enabled {
        return Ok(None);
    }
    if look == Look::Edits && !session.unsaved() && !edited(phone).await? {
        return Ok(None);
    }
    session
        .reconcile_contacts(&mut phone.rows(), phone.arrivals(), |report| {
            recent.add(report);
        })
        .await
        .map(Some)
}

/// Runs `go` (a step, told what to look at) on the graph `find` gives: when it
/// is first there, each time it changes, and each time `poll` has passed. A graph
/// that isn't open is looked for again as often. It ends when it is `stopped`,
/// once the go it is in the middle of is done.
///
/// The session isn't held between goes, so that a graph can be closed and opened
/// again meanwhile: that needs the last of it gone.
async fn run<F, G>(
    find: impl Fn() -> Option<Session>,
    mut stopped: oneshot::Receiver<()>,
    poll: Duration,
    quiet: Duration,
    go: F,
) where
    F: Fn(Session, Look) -> G,
    G: Future<Output = Result<Option<Report>, Error>> + Send + 'static,
{
    let mut watched: Option<watch::Receiver<u64>> = None;
    loop {
        if let Some(session) = find() {
            let fresh = session.peer().subscribe();
            // The phone may lack anything from a graph that wasn't there last
            // time, or that has changed since it was looked at.
            let seen = watched.take().filter(|seen| seen.same_channel(&fresh));
            let again = seen.is_some();
            let mut changes = seen.unwrap_or(fresh);
            // What changed before now is dealt with by what follows. A change
            // during it, including the step's own, is not: it makes another.
            // Asked and marked as seen at once, or one between would be missed.
            let changed = changes.borrow_and_update().has_changed();
            let look = if again && !changed {
                Look::Edits
            } else {
                Look::Everything
            };
            watched = Some(changes);
            // A task of its own, so that a panic in it doesn't end the loop.
            let failed = match tokio::spawn(go(session, look)).await {
                Ok(Ok(report)) => {
                    if let Some(report) = report {
                        debug!(?report, "reconciled the contacts");
                    }
                    None
                }
                Ok(Err(e)) => Some(e.to_string()),
                Err(e) => Some(e.to_string()),
            };
            if let Some(error) = failed {
                warn!(error, "couldn't reconcile the contacts");
                // The phone may lack anything, as with a graph that wasn't there.
                watched = None;
            }
        } else {
            watched = None;
        }
        // Cloned, so that what is waited for here still counts as a change above.
        let mut changes = watched.clone();
        let deadline = Instant::now() + poll;
        let next = async {
            tokio::select! {
                () = changed(changes.as_mut()) => {
                    // Let a burst of changes finish, but one that goes on can't
                    // keep the phone's edits waiting.
                    let burst = async {
                        while timeout(quiet, changed(changes.as_mut())).await.is_ok() {}
                    };
                    let _ = timeout_at(deadline, burst).await;
                }
                () = sleep_until(deadline) => {}
            }
        };
        tokio::select! {
            _ = &mut stopped => return,
            () = next => {}
        }
    }
}

/// Waits for a change, or for ever if there is nothing to change: no graph, or
/// one that has gone.
async fn changed(changes: Option<&mut watch::Receiver<u64>>) {
    if let Some(changes) = changes
        && changes.changed().await.is_ok()
    {
        return;
    }
    std::future::pending::<()>().await;
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::unused_async_trait_impl,
        reason = "a fake store has nothing to wait for"
    )]

    use std::convert::Infallible;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    use quiddity_contacts::{Contact, Edited, Entry, Held, Waiting};
    use quiddity_core::contact::ContactField;
    use quiddity_core::syntax::Value;
    use quiddity_core::{Graph, Index};
    use quiddity_node::keyring::Keyring;

    use std::future::ready;

    use tokio::task::spawn_blocking;

    use super::*;
    use crate::companions::Companions;

    async fn open(dir: &Path) -> Session {
        Session::open(dir, Keyring::new(dir.join("keys")))
            .await
            .unwrap()
    }

    /// A session whose graph has a `mobile` property that fills a phone
    /// number, and someone called `who` with one.
    async fn with(dir: &Path, who: &str) -> Session {
        let session = open(dir).await;
        let ui = Graph::from_snapshot(&session.snapshot().await.unwrap()).unwrap();
        let before = ui.version();
        let mobile = ui.create_block(None, None, "mobile").unwrap();
        ui.create_block(Some(mobile), None, "##contact(phone:mobile)")
            .unwrap();
        ui.create_entity(who, &[("mobile", Some(Value::Text("111".into())))])
            .unwrap();
        ui.commit();
        session
            .apply(ui.updates_since(&before).unwrap(), Vec::new())
            .await
            .unwrap();
        session
    }

    /// The contacts of the graph in `session`: each one's name, and how many
    /// values it has.
    async fn contacts_in(session: &Session) -> Vec<(String, usize)> {
        let graph = Graph::from_snapshot(&session.snapshot().await.unwrap()).unwrap();
        quiddity_contacts::contacts(&Arc::new(graph))
            .await
            .unwrap()
            .into_iter()
            .map(|c| (c.name, c.entries.len()))
            .collect()
    }

    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let to = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy(&entry.path(), &to);
            } else {
                std::fs::copy(entry.path(), to).unwrap();
            }
        }
    }

    /// What is on the pretend phone, and what has been asked of it.
    #[derive(Default)]
    struct On {
        account: bool,
        graph: Option<String>,
        /// Row by row, as handed over.
        rows: Vec<Contact>,
        edited: Vec<Edited>,
        waiting: Vec<Waiting>,
        asked: usize,
        /// It leaves the account as it is, whatever it is told.
        stuck: bool,
        /// Contacts made on the phone wait to be looked over.
        review: bool,
        /// A graph's directory, and where to copy it as it stands at the next
        /// write to the phone: what an app that died then would leave.
        dies_writing: Option<(PathBuf, PathBuf)>,
    }

    #[derive(Clone, Default)]
    struct Fake(Arc<parking_lot::Mutex<On>>);

    impl Fake {
        fn on(&self) -> parking_lot::MutexGuard<'_, On> {
            self.0.lock()
        }

        /// The user gives the contact called `name` another number.
        fn edit(&self, name: &str) {
            let mut on = self.on();
            let base = on.rows.iter().find(|c| c.name == name).unwrap().clone();
            let mut contact = base.clone();
            contact.entries.push(Entry {
                field: ContactField::Phone,
                label: Some("mobile".into()),
                value: "222".into(),
            });
            on.edited = vec![Edited {
                row: base.id.clone(),
                id: Some(base.id.clone()),
                base: Some(base),
                contact,
                deleted: false,
            }];
        }

        fn names(&self) -> Vec<String> {
            self.on().rows.iter().map(|c| c.name.clone()).collect()
        }
    }

    impl Store for Fake {
        type Error = Infallible;

        async fn edited(&mut self) -> Result<Vec<Edited>, Infallible> {
            let mut on = self.on();
            on.asked += 1;
            // Rows stay dirty until they are put.
            Ok(on.edited.clone())
        }

        async fn held(&mut self) -> Result<Vec<Held>, Infallible> {
            let mut on = self.on();
            on.asked += 1;
            Ok(on
                .rows
                .iter()
                .map(|c| Held {
                    row: c.id.clone(),
                    contact: c.clone(),
                })
                .collect())
        }

        async fn put(&mut self, row: Option<&str>, contact: &Contact) -> Result<(), Infallible> {
            let mut on = self.on();
            if let Some((dir, to)) = on.dies_writing.take() {
                copy(&dir, &to);
            }
            on.waiting.retain(|w| Some(w.row.as_str()) != row);
            on.edited.retain(|e| e.row != contact.id);
            on.rows.retain(|c| c.id != contact.id);
            on.rows.push(contact.clone());
            Ok(())
        }

        async fn waiting(&mut self) -> Result<Vec<Waiting>, Infallible> {
            Ok(self.on().waiting.clone())
        }

        async fn hold(&mut self, _: &str) -> Result<(), Infallible> {
            Ok(())
        }

        async fn merge(&mut self, from: &str, _: &str) -> Result<(), Infallible> {
            self.remove(from).await
        }

        async fn release(&mut self, row: &str) -> Result<(), Infallible> {
            self.remove(row).await
        }

        async fn remove(&mut self, row: &str) -> Result<(), Infallible> {
            self.on().rows.retain(|c| c.id != row);
            Ok(())
        }
    }

    impl Phone for Fake {
        type Rows<'a> = Self;

        fn rows(&self) -> Self {
            self.clone()
        }

        async fn status(&self) -> Result<Status, Error> {
            Ok(Status {
                available: true,
                permission: "granted".into(),
                enabled: self.on().account,
            })
        }

        async fn enable(&self) -> Result<Status, Error> {
            {
                let mut on = self.on();
                on.account |= !on.stuck;
            }
            self.status().await
        }

        async fn disable(&self) -> Result<Status, Error> {
            {
                let mut on = self.on();
                if !on.stuck {
                    on.account = false;
                    on.rows.clear();
                    on.edited.clear();
                }
            }
            self.status().await
        }

        fn arrivals(&self) -> Arrivals {
            if self.on().review {
                Arrivals::Review
            } else {
                Arrivals::Take
            }
        }

        async fn set_arrivals(&self, arrivals: Arrivals) -> Result<(), Error> {
            self.on().review = arrivals == Arrivals::Review;
            Ok(())
        }

        fn graph(&self) -> Option<String> {
            self.on().graph.clone()
        }

        async fn set_graph(&self, name: Option<&str>) -> Result<(), Error> {
            self.on().graph = name.map(str::to_owned);
            Ok(())
        }
    }

    #[tokio::test]
    async fn nothing_happens_while_contacts_are_off() {
        let dir = tempfile::tempdir().unwrap();
        let session = with(dir.path(), "Jane").await;
        let phone = Fake::default();
        assert!(
            step(&session, &phone, Look::Everything, &mut Recent::default())
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(phone.on().asked, 0);
        assert!(phone.names().is_empty());
    }

    #[tokio::test]
    async fn a_poll_looks_only_for_edits() {
        let dir = tempfile::tempdir().unwrap();
        let session = with(dir.path(), "Jane").await;
        let phone = Fake::default();
        phone.on().account = true;
        assert!(
            step(&session, &phone, Look::Edits, &mut Recent::default())
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(phone.on().asked, 1, "it asked which rows are dirty");
        assert!(phone.names().is_empty(), "and nothing more");

        let full = step(&session, &phone, Look::Everything, &mut Recent::default())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(full.put, 1);
        assert_eq!(phone.names(), ["Jane"]);
    }

    #[tokio::test]
    async fn an_edit_on_the_phone_is_kept_and_sent_on() {
        let dir = tempfile::tempdir().unwrap();
        let session = with(dir.path(), "Jane").await;
        let phone = Fake::default();
        phone.on().account = true;
        step(&session, &phone, Look::Everything, &mut Recent::default())
            .await
            .unwrap();
        // The UI has all there is.
        session.snapshot().await.unwrap();
        assert!(session.ui_updates().await.unwrap().is_none());

        phone.edit("Jane");
        let report = step(&session, &phone, Look::Edits, &mut Recent::default())
            .await
            .unwrap()
            .unwrap();

        assert!(report.changed);
        assert!(
            session.ui_updates().await.unwrap().is_some(),
            "the UI is told, as of an edit from another device"
        );
        drop(session);
        let reopened = open(dir.path()).await;
        assert_eq!(
            contacts_in(&reopened).await,
            [("Jane".to_owned(), 2)],
            "saved"
        );
    }

    /// The phone's flag went when it gave the edit, so only a poll that finds
    /// nothing to take is left to save it.
    #[tokio::test]
    async fn an_edit_that_couldnt_be_saved_is_saved_when_it_can_be() {
        let dir = tempfile::tempdir().unwrap();
        let session = with(dir.path(), "Jane").await;
        let phone = Fake::default();
        phone.on().account = true;
        step(&session, &phone, Look::Everything, &mut Recent::default())
            .await
            .unwrap();
        phone.edit("Jane");
        let file = dir.path().join("graph.quiddity");
        let kept = dir.path().join("kept");
        std::fs::rename(&file, &kept).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(
            step(&session, &phone, Look::Edits, &mut Recent::default())
                .await
                .is_err()
        );
        assert_eq!(
            phone.on().edited.len(),
            1,
            "the phone keeps it until the graph does"
        );

        // While it can't be, trying again isn't news, or each would wake the next.
        let changes = session.peer().subscribe();
        assert!(
            step(&session, &phone, Look::Edits, &mut Recent::default())
                .await
                .is_err()
        );
        assert!(!changes.has_changed().unwrap());
        assert_eq!(phone.on().edited.len(), 1, "nor is it given up");

        std::fs::remove_dir(&file).unwrap();
        std::fs::rename(&kept, &file).unwrap();
        step(&session, &phone, Look::Edits, &mut Recent::default())
            .await
            .unwrap();
        assert!(!session.unsaved());
        drop((changes, session));
        assert_eq!(
            contacts_in(&open(dir.path()).await).await,
            [("Jane".to_owned(), 2)]
        );
    }

    #[tokio::test]
    async fn an_app_that_dies_as_it_writes_to_the_phone_has_saved_the_graph() {
        let dir = tempfile::tempdir().unwrap();
        let session = with(dir.path(), "Jane").await;
        let phone = Fake::default();
        phone.on().account = true;
        step(&session, &phone, Look::Everything, &mut Recent::default())
            .await
            .unwrap();
        phone.edit("Jane");

        let left = tempfile::tempdir().unwrap();
        phone.on().dies_writing = Some((dir.path().to_owned(), left.path().to_owned()));
        step(&session, &phone, Look::Edits, &mut Recent::default())
            .await
            .unwrap();
        assert!(phone.on().dies_writing.is_none(), "the phone was written");
        assert_eq!(
            contacts_in(&open(left.path()).await).await,
            [("Jane".to_owned(), 2)]
        );
    }

    async fn until(what: &str, done: impl Fn() -> bool) {
        for _ in 0..2000 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{what}");
    }

    #[tokio::test]
    async fn the_loop_goes_at_once_on_a_change_and_on_a_poll_until_it_is_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let session = with(dir.path(), "Jane").await;
        let (full, polled) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let (f, p) = (Arc::clone(&full), Arc::clone(&polled));
        let (stop, stopped) = oneshot::channel();
        let shared = session.clone();
        let looping = tokio::spawn(run(
            move || Some(shared.clone()),
            stopped,
            Duration::from_millis(40),
            Duration::from_millis(5),
            move |_, look| {
                let counter = if look == Look::Everything { &f } else { &p };
                counter.fetch_add(1, Ordering::SeqCst);
                ready(Ok(None))
            },
        ));
        let full = || full.load(Ordering::SeqCst);
        until("it starts with a full go", || full() == 1).await;
        until("it polls", || polled.load(Ordering::SeqCst) >= 2).await;
        assert_eq!(full(), 1, "a poll isn't a full go");
        session.peer().changed();
        until("a change is a full go", || full() == 2).await;

        stop.send(()).unwrap();
        assert!(timeout(Duration::from_secs(5), looping).await.is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn changes_that_keep_coming_are_one_go_once_they_stop() {
        let dir = tempfile::tempdir().unwrap();
        let session = with(dir.path(), "Jane").await;
        let goes = Arc::new(AtomicUsize::new(0));
        let g = Arc::clone(&goes);
        let (_stop, stopped) = oneshot::channel();
        let hour = Duration::from_hours(1);
        let quiet = Duration::from_secs(2);
        let found = session.clone();
        tokio::spawn(run(
            move || Some(found.clone()),
            stopped,
            hour,
            quiet,
            move |_, _| {
                g.fetch_add(1, Ordering::SeqCst);
                ready(Ok(None))
            },
        ));
        let goes = || goes.load(Ordering::SeqCst);
        until("it starts", || goes() == 1).await;
        for _ in 0..5 {
            session.peer().changed();
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        assert_eq!(goes(), 1, "it went before they stopped");
        until("they stopped", || goes() == 2).await;
    }

    #[tokio::test(start_paused = true)]
    async fn changes_that_dont_stop_dont_keep_the_phone_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let session = with(dir.path(), "Jane").await;
        let goes = Arc::new(AtomicUsize::new(0));
        let g = Arc::clone(&goes);
        let (_stop, stopped) = oneshot::channel();
        let found = session.clone();
        tokio::spawn(run(
            move || Some(found.clone()),
            stopped,
            POLL,
            QUIET,
            move |_, _| {
                g.fetch_add(1, Ordering::SeqCst);
                ready(Ok(None))
            },
        ));
        for _ in 0..30 {
            session.peer().changed();
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let goes = goes.load(Ordering::SeqCst);
        assert!((4..=8).contains(&goes), "{goes} goes in thirty seconds");
    }

    /// The phone still lacks what it was to be given, and no poll for edits
    /// would find that.
    #[tokio::test(start_paused = true)]
    async fn a_go_that_failed_is_had_again_in_full() {
        let dir = tempfile::tempdir().unwrap();
        let looks: Arc<parking_lot::Mutex<Vec<Look>>> = Arc::default();
        let l = Arc::clone(&looks);
        let (_stop, stopped) = oneshot::channel();
        let found = open(dir.path()).await;
        let find = move || Some(found.clone());
        tokio::spawn(run(find, stopped, POLL, QUIET, move |_, look| {
            let mut looks = l.lock();
            looks.push(look);
            ready(if looks.len() == 1 {
                Err(Error::Contacts("the phone didn't answer".to_owned()))
            } else {
                Ok(None)
            })
        }));
        until("it polls", || looks.lock().len() >= 3).await;
        assert_eq!(
            looks.lock()[..3],
            [Look::Everything, Look::Everything, Look::Edits]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_graph_is_waited_for_and_looked_at_afresh_when_it_is_opened_again() {
        let dir = tempfile::tempdir().unwrap();
        let open_now: Arc<parking_lot::Mutex<Option<Session>>> = Arc::default();
        let looks: Arc<parking_lot::Mutex<Vec<Look>>> = Arc::default();
        let (finds, l) = (Arc::clone(&open_now), Arc::clone(&looks));
        let (_stop, stopped) = oneshot::channel();
        tokio::spawn(run(
            move || finds.lock().clone(),
            stopped,
            POLL,
            QUIET,
            move |_, look| {
                l.lock().push(look);
                ready(Ok(None))
            },
        ));
        let looked = |n| looks.lock().len() >= n;
        tokio::time::sleep(POLL * 3).await;
        assert!(!looked(1), "there is no graph to look at");

        *open_now.lock() = Some(open(dir.path()).await);
        until("it is found", || looked(2)).await;
        assert_eq!(looks.lock()[..2], [Look::Everything, Look::Edits]);

        // Its lock is free once the go is over, or it couldn't be opened again.
        drop(open_now.lock().take());
        let again = parking_lot::Mutex::new(None);
        for _ in 0..2000 {
            let opened = Session::open(dir.path(), Keyring::new(dir.path().join("keys"))).await;
            *again.lock() = opened.ok();
            if again.lock().is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(again.lock().is_some(), "its lock is free");
        looks.lock().clear();
        *open_now.lock() = again.into_inner();
        until("it is found again", || looked(1)).await;
        assert_eq!(looks.lock()[0], Look::Everything);
    }

    #[tokio::test]
    async fn stopping_waits_for_the_go_in_progress() {
        let dir = tempfile::tempdir().unwrap();
        let session = with(dir.path(), "Jane").await;
        let started = Arc::new(AtomicUsize::new(0));
        let s = Arc::clone(&started);
        // The go waits to be let finish.
        let (finish, held) = mpsc::channel();
        let held = Arc::new(parking_lot::Mutex::new(held));
        let (stop, stopped) = oneshot::channel();
        let long = Duration::from_mins(1);
        let mut looping = tokio::spawn(run(
            move || Some(session.clone()),
            stopped,
            long,
            long,
            move |_, _| {
                s.fetch_add(1, Ordering::SeqCst);
                let held = Arc::clone(&held);
                async move {
                    let finished = spawn_blocking(move || held.lock().recv());
                    finished.await.unwrap().unwrap();
                    Ok(None)
                }
            },
        ));
        until("it starts", || started.load(Ordering::SeqCst) == 1).await;
        stop.send(()).unwrap();
        let early = timeout(Duration::from_millis(100), &mut looping).await;
        assert!(early.is_err(), "it ended with a go in progress");
        finish.send(()).unwrap();
        looping.await.unwrap();
    }

    /// `QUIDDITY_GRAPH` names a graph that isn't among the library's.
    #[tokio::test]
    async fn a_graph_outside_the_library_takes_its_edits_too() {
        let root = tempfile::tempdir().unwrap();
        let outside = root.path().join("elsewhere/Family");
        let family = with(&outside, "Jane").await;
        RUNNING.with(|all| *all.lock() = vec![family.clone()]);
        let phone = Fake::default();
        let library = Library::new(root.path().to_owned(), Some(outside));
        let contacts = Contacts::new(phone.clone(), library, find);
        let companions = Companions::new(vec![], vec![]);
        let change = companions.change().await;
        phone.on().account = true;
        phone.set_graph(Some("Family")).await.unwrap();
        step(&family, &phone, Look::Everything, &mut Recent::default())
            .await
            .unwrap();
        phone.edit("Jane");

        contacts.turn_off(&change, &family).await.unwrap();
        assert_eq!(contacts_in(&family).await, [("Jane".to_owned(), 2)]);
    }

    /// Two graphs on one phone, both running, and what keeps its contacts.
    struct Two {
        home: Session,
        work: Session,
        phone: Fake,
        contacts: Arc<Contacts<Fake>>,
        companions: Companions,
        _root: tempfile::TempDir,
    }

    thread_local! {
        /// The graphs that are running, for `find`.
        static RUNNING: parking_lot::Mutex<Vec<Session>> = const { parking_lot::Mutex::new(Vec::new()) };
        /// The one of them that a background run has lent, if one is.
        static LENT: parking_lot::Mutex<Option<PathBuf>> = const { parking_lot::Mutex::new(None) };
    }

    fn find(dir: &Path, lent: Lent) -> Option<Session> {
        let is_lent = LENT.with(|of| of.lock().as_deref() == Some(dir));
        if is_lent && lent == Lent::LeftOut {
            return None;
        }
        RUNNING.with(|all| {
            let all = all.lock();
            all.iter().find(|s| s.store().dir() == dir).cloned()
        })
    }

    impl Two {
        async fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let library = Library::new(root.path().to_owned(), None);
            let dir = |name: &str| -> PathBuf { library.dir(name) };
            let home = with(&dir("Home"), "Jane").await;
            let work = with(&dir("Work.v2"), "Bob").await;
            RUNNING.with(|all| *all.lock() = vec![home.clone(), work.clone()]);
            let phone = Fake::default();
            let contacts = Arc::new(Contacts::new(phone.clone(), library, find));
            let resident: Arc<dyn Resident> = Arc::<Contacts<Fake>>::clone(&contacts);
            Self {
                home,
                work,
                phone,
                contacts,
                companions: Companions::new(vec![], vec![resident]),
                _root: root,
            }
        }

        async fn keep(&self, session: &Session) -> Result<View, Error> {
            let (dir, name) = (session.store().dir(), self.contacts.name(session));
            let asked = self.contacts.ask(dir.to_owned(), &name).await?;
            let change = self.companions.change().await;
            self.contacts.keep(&change, asked, session).await
        }

        async fn turn_off(&self, session: &Session) -> Result<View, Error> {
            let change = self.companions.change().await;
            self.contacts.turn_off(&change, session).await
        }

        /// Shows `session`, as switching to it does.
        async fn show(&self, session: &Session) {
            let change = self.companions.change().await;
            change.stop().await;
            change.start(session).await;
        }

        async fn phone_has(&self, name: &str) {
            until(&format!("the phone has {name} alone"), || {
                self.phone.names() == [name]
            })
            .await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn only_the_graph_the_setting_names_has_the_phone_whichever_is_shown() {
        let two = Two::new().await;
        two.show(&two.home).await;
        let off = two.contacts.view(&two.home).await.unwrap();
        assert!(!off.status.enabled && off.graph.is_none());

        let on = two.keep(&two.home).await.unwrap();
        assert!(on.status.enabled);
        assert_eq!((on.graph.as_deref(), &*on.current), (Some("Home"), "Home"));
        two.phone_has("Jane").await;

        // Another graph is shown: the phone goes on with the one it had.
        two.show(&two.work).await;
        let elsewhere = two.contacts.view(&two.work).await.unwrap();
        assert!(elsewhere.status.enabled);
        assert_eq!(
            (elsewhere.graph.as_deref(), &*elsewhere.current),
            (Some("Home"), "Work.v2")
        );
        two.phone.edit("Jane");
        until("the edit is taken in", || two.phone.on().edited.is_empty()).await;
        two.companions.change().await.retire().await;
        assert_eq!(two.phone.names(), ["Jane"]);
        assert_eq!(contacts_in(&two.home).await, [("Jane".to_owned(), 2)]);
        assert_eq!(contacts_in(&two.work).await, [("Bob".to_owned(), 1)]);
    }

    /// The user was asked about the graph they were looking at.
    #[tokio::test]
    async fn leave_given_for_one_graph_isnt_for_the_next_one_shown() {
        let two = Two::new().await;
        let dir = || two.home.store().dir().to_owned();
        let asked = two.contacts.ask(dir(), "Home").await.unwrap();
        let change = two.companions.change().await;

        assert!(two.contacts.keep(&change, asked, &two.work).await.is_err());
        assert_eq!(two.phone.graph(), None);
        // It may be the next one by the time the shell hears of it.
        assert!(two.contacts.ask(dir(), "Work.v2").await.is_err());
    }

    /// Android can decline without an error.
    #[tokio::test]
    async fn a_phone_that_doesnt_do_as_asked_isnt_taken_to_have() {
        let two = Two::new().await;
        two.phone.on().stuck = true;
        assert!(two.keep(&two.home).await.is_err());
        assert_eq!(two.phone.graph(), None, "there is no account");

        two.phone.on().stuck = false;
        two.keep(&two.home).await.unwrap();
        two.phone.on().stuck = true;
        let change = two.companions.change().await;
        assert!(two.contacts.turn_off(&change, &two.home).await.is_err());
        assert_eq!(
            two.phone.graph().as_deref(),
            Some("Home"),
            "its contacts are still there"
        );
    }

    #[tokio::test]
    async fn contacts_that_are_on_go_on_when_the_app_starts_again() {
        let two = Two::new().await;
        two.companions.change().await.settle().await;
        assert!(
            two.contacts.looping().await.is_none(),
            "no graph has the phone"
        );
        two.phone.enable().await.unwrap();
        two.phone.set_graph(Some("Work.v2")).await.unwrap();
        two.companions.change().await.settle().await;
        two.phone_has("Bob").await;
    }

    #[tokio::test]
    async fn moving_the_phone_to_another_graph_gives_the_first_its_edits() {
        let two = Two::new().await;
        two.keep(&two.home).await.unwrap();
        two.phone_has("Jane").await;
        two.show(&two.work).await;
        two.phone.edit("Jane");

        let moved = two.keep(&two.work).await.unwrap();
        assert_eq!(moved.graph.as_deref(), Some("Work.v2"));
        two.phone_has("Bob").await;
        two.companions.change().await.retire().await;
        assert_eq!(contacts_in(&two.home).await, [("Jane".to_owned(), 2)]);
        assert_eq!(contacts_in(&two.work).await, [("Bob".to_owned(), 1)]);
    }

    /// The next graph's loop may take a while to have its first go, or fail.
    #[tokio::test]
    async fn a_phone_that_is_moved_has_none_of_the_first_graphs_contacts() {
        let two = Two::new().await;
        two.keep(&two.home).await.unwrap();
        two.phone_has("Jane").await;
        two.contacts.stop().await;

        two.contacts.hand_over("Work.v2".to_owned()).await.unwrap();
        assert!(two.phone.names().is_empty());
        assert_eq!(contacts_in(&two.home).await, [("Jane".to_owned(), 1)]);
    }

    #[tokio::test]
    async fn the_phone_isnt_moved_from_a_graph_that_cant_take_its_edits() {
        let two = Two::new().await;
        two.keep(&two.home).await.unwrap();
        two.phone_has("Jane").await;
        two.show(&two.work).await;
        two.phone.edit("Jane");
        RUNNING.with(|all| all.lock().remove(0));

        let refused = two.keep(&two.work).await.unwrap_err();
        assert!(refused.to_string().contains("Home"), "{refused}");
        assert_eq!(two.phone.graph().as_deref(), Some("Home"));
        assert_eq!(two.phone.on().edited.len(), 1, "the edit is still there");

        // With nothing to lose, it is.
        two.phone.on().edited.clear();
        two.keep(&two.work).await.unwrap();
        two.phone_has("Bob").await;
    }

    #[tokio::test]
    async fn turning_contacts_off_keeps_the_edits_and_clears_the_phone() {
        let two = Two::new().await;
        two.keep(&two.home).await.unwrap();
        two.phone_has("Jane").await;
        // From the other graph's window, which is where they may be noticed.
        two.show(&two.work).await;
        two.phone.edit("Jane");

        let change = two.companions.change().await;
        let off = two.contacts.turn_off(&change, &two.work).await.unwrap();
        assert!(!off.status.enabled && off.graph.is_none());
        assert!(two.phone.names().is_empty());
        assert_eq!(contacts_in(&two.home).await, [("Jane".to_owned(), 2)]);
        assert!(
            two.contacts.looping().await.is_none(),
            "no graph has the phone"
        );
    }

    /// The loop leaves it alone, but the edits would go with the account.
    #[tokio::test]
    async fn a_graph_a_background_run_lent_takes_the_edits_when_contacts_go() {
        let two = Two::new().await;
        let home = two.home.store().dir().to_owned();
        LENT.with(|of| *of.lock() = Some(home));
        two.phone.on().account = true;
        two.phone.set_graph(Some("Home")).await.unwrap();
        step(
            &two.home,
            &two.phone,
            Look::Everything,
            &mut Recent::default(),
        )
        .await
        .unwrap();
        two.phone.edit("Jane");
        let change = two.companions.change().await;
        change.settle().await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(two.phone.on().edited.len(), 1, "the loop took it");

        two.contacts.turn_off(&change, &two.work).await.unwrap();
        assert_eq!(contacts_in(&two.home).await, [("Jane".to_owned(), 2)]);
    }

    #[tokio::test]
    async fn a_waiting_contact_is_listed_until_the_user_says_what_it_is() {
        let two = Two::new().await;
        {
            let mut on = two.phone.on();
            (on.account, on.graph) = (true, Some("Home".into()));
            on.waiting = vec![Waiting {
                row: "new".into(),
                contact: Contact {
                    id: String::new(),
                    name: "Jane".into(),
                    entries: vec![Entry {
                        field: ContactField::Phone,
                        label: Some("mobile".into()),
                        value: "999".into(),
                    }],
                },
            }];
        }

        let view = two.contacts.view(&two.home).await.unwrap();
        let [arrival] = &view.waiting[..] else {
            panic!("{view:?}");
        };
        assert_eq!(
            (&*arrival.name, &arrival.values[..]),
            ("Jane", &["999".to_owned()][..])
        );
        let [page] = &arrival.pages[..] else {
            panic!("{view:?}");
        };
        assert!(
            two.contacts
                .choose(&two.home, "Home".into(), "new".into(), Some("?".into()))
                .await
                .is_err()
        );
        let another = two
            .contacts
            .choose(&two.home, "Work.v2".into(), "new".into(), None)
            .await;
        assert!(another.is_err(), "it was listed for the phone's graph");
        assert_eq!(two.phone.on().waiting.len(), 1);

        let view = two
            .contacts
            .choose(
                &two.home,
                "Home".into(),
                "new".into(),
                Some(page.id.clone()),
            )
            .await
            .unwrap();
        assert!(view.waiting.is_empty(), "{view:?}");
        assert_eq!(view.recent.matched, ["Jane"]);
        assert_eq!(contacts_in(&two.home).await, [("Jane".to_owned(), 2)]);

        // Another graph that isn't open can't take an edit, so they don't move,
        // and what was listed stays.
        two.phone.edit("Jane");
        RUNNING.with(|all| {
            all.lock()
                .retain(|s| s.store().dir() != two.home.store().dir());
        });
        assert!(two.keep(&two.work).await.is_err());
        let view = two.contacts.view(&two.work).await.unwrap();
        assert_eq!(view.recent.matched, ["Jane"]);

        // Until the account goes, in the system's settings.
        two.phone.on().account = false;
        let view = two.contacts.view(&two.work).await.unwrap();
        assert_eq!(view.recent, Recent::default());
    }

    #[tokio::test]
    async fn what_was_done_is_recorded_though_it_cant_be_saved() {
        let dir = tempfile::tempdir().unwrap();
        let session = with(dir.path(), "Jane").await;
        let phone = Fake::default();
        phone.on().account = true;
        step(&session, &phone, Look::Everything, &mut Recent::default())
            .await
            .unwrap();
        phone.edit("Jane");
        // Deleting takes nothing to the phone, so only the save is left to fail.
        phone.on().edited[0].deleted = true;
        let file = dir.path().join("graph.quiddity");
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        let mut report = None;
        let done = session
            .reconcile_contacts(&mut phone.rows(), Arrivals::Take, |r| {
                report = Some(r.changed);
            })
            .await;
        assert!(done.is_err());
        assert_eq!(report, Some(true));
    }

    fn unsaveable(dir: &Path) {
        let file = dir.join("graph.quiddity");
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(file).unwrap();
    }

    fn made_on_the_phone(name: &str) -> Contact {
        Contact {
            id: String::new(),
            name: name.into(),
            entries: vec![Entry {
                field: ContactField::Phone,
                label: Some("mobile".into()),
                value: "999".into(),
            }],
        }
    }

    /// The page is made before the row is written, so a later pass would call
    /// it one the contact joined.
    #[tokio::test]
    async fn a_new_page_is_recorded_as_made_though_its_row_cant_be_written() {
        let dir = tempfile::tempdir().unwrap();
        let session = with(dir.path(), "Jane").await;
        let phone = Fake::default();
        phone.on().edited = vec![Edited {
            row: "new".into(),
            id: None,
            base: None,
            contact: made_on_the_phone("Sam Hill"),
            deleted: false,
        }];
        unsaveable(dir.path());
        let mut recent = Recent::default();
        let done = session
            .reconcile_contacts(&mut phone.rows(), Arrivals::Take, |r| {
                recent.add(r);
            })
            .await;
        assert!(done.is_err());
        assert_eq!(recent.made, ["Sam Hill"]);
    }

    /// A phone that reads, and takes no writes to a row.
    struct Refusing(Fake);

    impl Store for Refusing {
        type Error = std::io::Error;

        async fn edited(&mut self) -> std::io::Result<Vec<Edited>> {
            Ok(self.0.edited().await.unwrap())
        }

        async fn held(&mut self) -> std::io::Result<Vec<Held>> {
            Ok(self.0.held().await.unwrap())
        }

        async fn waiting(&mut self) -> std::io::Result<Vec<Waiting>> {
            Ok(self.0.waiting().await.unwrap())
        }

        async fn hold(&mut self, _: &str) -> std::io::Result<()> {
            Err(std::io::Error::other("full"))
        }

        async fn merge(&mut self, _: &str, _: &str) -> std::io::Result<()> {
            Err(std::io::Error::other("full"))
        }

        async fn put(&mut self, _: Option<&str>, _: &Contact) -> std::io::Result<()> {
            Err(std::io::Error::other("full"))
        }

        async fn release(&mut self, _: &str) -> std::io::Result<()> {
            Err(std::io::Error::other("full"))
        }

        async fn remove(&mut self, _: &str) -> std::io::Result<()> {
            Err(std::io::Error::other("full"))
        }
    }

    fn waiting_for(name: &str) -> Vec<Waiting> {
        vec![Waiting {
            row: "new".into(),
            contact: made_on_the_phone(name),
        }]
    }

    fn pages_called(session: &Session, name: &str) -> usize {
        let index = Index::build(session.peer().graph()).unwrap();
        index.named(name).len()
    }

    /// The first try makes the page and then can't write the row, which is
    /// left waiting. The app may have been closed before the second.
    #[tokio::test]
    async fn a_new_page_asked_for_again_is_the_one_already_made() {
        let dir = tempfile::tempdir().unwrap();
        let session = with(dir.path(), "Jane").await;
        let phone = Fake::default();
        phone.on().waiting = waiting_for("Sam Hill");
        let mut refusing = Refusing(phone.clone());
        let chosen = session
            .choose_contact(&mut refusing, "new", Choice::New, |_| {})
            .await;
        assert!(chosen.is_err());
        assert_eq!(pages_called(&session, "Sam Hill"), 1);

        let keys = Keyring::new(dir.path().join("keys"));
        drop(session);
        let session = Session::open(dir.path(), keys).await.unwrap();
        session
            .choose_contact(&mut phone.rows(), "new", Choice::New, |_| {})
            .await
            .unwrap();
        assert_eq!(pages_called(&session, "Sam Hill"), 1);
        assert!(phone.on().waiting.is_empty());

        // The row was written, so what it was given is no longer kept.
        phone.on().waiting = waiting_for("Sam Hill");
        session
            .choose_contact(&mut phone.rows(), "new", Choice::New, |_| {})
            .await
            .unwrap();
        assert_eq!(pages_called(&session, "Sam Hill"), 2);
    }

    #[tokio::test]
    async fn a_new_page_is_made_again_if_the_one_made_has_gone() {
        let dir = tempfile::tempdir().unwrap();
        let session = with(dir.path(), "Jane").await;
        let phone = Fake::default();
        phone.on().waiting = waiting_for("Sam Hill");
        let mut refusing = Refusing(phone.clone());
        let chosen = session
            .choose_contact(&mut refusing, "new", Choice::New, |_| {})
            .await;
        assert!(chosen.is_err());
        let graph = session.peer().graph();
        let made = Index::build(graph).unwrap().named("Sam Hill")[0];
        graph.delete_block(made).unwrap();

        session
            .choose_contact(&mut phone.rows(), "new", Choice::New, |_| {})
            .await
            .unwrap();
        assert_eq!(pages_called(&session, "Sam Hill"), 1);
        assert!(phone.on().waiting.is_empty());
    }

    /// A contact taken in without being asked about, whose row then changes
    /// and is left to be looked over.
    #[tokio::test]
    async fn a_new_page_asked_for_after_one_was_taken_in_is_that_one() {
        let dir = tempfile::tempdir().unwrap();
        let session = with(dir.path(), "Jane").await;
        let phone = Fake::default();
        phone.on().edited = vec![Edited {
            row: "new".into(),
            id: None,
            base: None,
            contact: made_on_the_phone("Sam Hill"),
            deleted: false,
        }];
        let mut refusing = Refusing(phone.clone());
        let done = session
            .reconcile_contacts(&mut refusing, Arrivals::Take, |_| {})
            .await;
        assert!(done.is_err());

        phone.on().edited.clear();
        phone.on().waiting = waiting_for("Sam Hill");
        session
            .choose_contact(&mut phone.rows(), "new", Choice::New, |_| {})
            .await
            .unwrap();
        assert_eq!(pages_called(&session, "Sam Hill"), 1);
    }

    /// A row is named with its version, which an edit moves on.
    #[tokio::test]
    async fn a_new_page_asked_for_again_is_found_though_the_row_has_been_edited() {
        let dir = tempfile::tempdir().unwrap();
        let session = with(dir.path(), "Jane").await;
        let phone = Fake::default();
        let at = |row: &str| {
            vec![Waiting {
                row: row.into(),
                contact: made_on_the_phone("Sam"),
            }]
        };
        phone.on().waiting = at("7:1");
        let mut refusing = Refusing(phone.clone());
        let chosen = session
            .choose_contact(&mut refusing, "7:1", Choice::New, |_| {})
            .await;
        assert!(chosen.is_err());

        phone.on().waiting = at("7:2");
        session
            .choose_contact(&mut phone.rows(), "7:2", Choice::New, |_| {})
            .await
            .unwrap();
        assert_eq!(pages_called(&session, "Sam"), 1);
    }

    #[tokio::test]
    async fn each_row_is_given_back_its_own_page() {
        let dir = tempfile::tempdir().unwrap();
        let session = with(dir.path(), "Jane").await;
        let phone = Fake::default();
        phone.on().waiting = [("1:1", "Sam"), ("2:1", "Kim")]
            .map(|(row, name)| Waiting {
                row: row.into(),
                contact: made_on_the_phone(name),
            })
            .into();
        let mut refusing = Refusing(phone.clone());
        for row in ["1:1", "2:1"] {
            let chosen = session
                .choose_contact(&mut refusing, row, Choice::New, |_| {})
                .await;
            assert!(chosen.is_err());
        }
        // Kim's row was given no page yet, whatever Sam's was.
        assert_eq!(pages_called(&session, "Kim"), 1);

        for row in ["1:1", "2:1"] {
            session
                .choose_contact(&mut phone.rows(), row, Choice::New, |_| {})
                .await
                .unwrap();
        }
        assert_eq!(pages_called(&session, "Sam"), 1);
        assert_eq!(pages_called(&session, "Kim"), 1);
    }

    /// Joining a page made nothing, so it is no page to go back to.
    #[tokio::test]
    async fn a_new_page_is_made_after_joining_another_failed() {
        let dir = tempfile::tempdir().unwrap();
        let session = with(dir.path(), "Jane").await;
        let phone = Fake::default();
        phone.on().waiting = waiting_for("Sam Hill");
        let jane = Index::build(session.peer().graph()).unwrap().named("Jane")[0];
        let mut refusing = Refusing(phone.clone());
        let chosen = session
            .choose_contact(&mut refusing, "new", Choice::Into(jane), |_| {})
            .await;
        assert!(chosen.is_err());

        session
            .choose_contact(&mut phone.rows(), "new", Choice::New, |_| {})
            .await
            .unwrap();
        assert_eq!(pages_called(&session, "Sam Hill"), 1);
    }

    #[tokio::test]
    async fn writing_rows_the_graph_made_keeps_no_note_of_them() {
        let dir = tempfile::tempdir().unwrap();
        let session = with(dir.path(), "Jane").await;
        let phone = Fake::default();
        session
            .reconcile_contacts(&mut phone.rows(), Arrivals::Take, |_| {})
            .await
            .unwrap();
        assert_eq!(phone.names(), ["Jane"]);
        // Nor does an edit to one of them, though it can't be written back.
        phone.edit("Jane");
        let mut refusing = Refusing(phone.clone());
        let done = session
            .reconcile_contacts(&mut refusing, Arrivals::Take, |_| {})
            .await;
        assert!(done.is_err());
        assert!(!dir.path().join("contact-pages.json").exists());
    }

    #[tokio::test]
    async fn no_page_is_made_for_a_choice_that_cant_be_saved() {
        let dir = tempfile::tempdir().unwrap();
        let session = with(dir.path(), "Jane").await;
        let phone = Fake::default();
        phone.on().waiting = vec![Waiting {
            row: "new".into(),
            contact: made_on_the_phone("Sam Hill"),
        }];
        unsaveable(dir.path());
        let chosen = session
            .choose_contact(&mut phone.rows(), "new", Choice::New, |_| {})
            .await;
        assert!(chosen.is_err());
        let shown = [("new".to_owned(), Choice::New)];
        let accepted = session
            .accept_contacts(&mut phone.rows(), &shown, |_| {})
            .await;
        assert!(accepted.is_err());
        assert_eq!(contacts_in(&session).await, [("Jane".to_owned(), 1)]);
    }

    #[tokio::test]
    async fn contacts_stay_on_while_the_phone_has_edits_that_cant_be_saved() {
        let two = Two::new().await;
        two.show(&two.home).await;
        two.keep(&two.home).await.unwrap();
        two.phone_has("Jane").await;
        unsaveable(two.home.store().dir());
        two.phone.edit("Jane");
        assert!(two.turn_off(&two.home).await.is_err());
        assert!(two.phone.on().account);
        assert_eq!(two.phone.on().edited.len(), 1);

        // With nothing left that is only on the phone, the failure is no bar.
        two.phone.on().edited.clear();
        two.turn_off(&two.home).await.unwrap();
        assert!(!two.phone.on().account);
    }

    #[test]
    fn a_value_left_on_the_phone_is_listed_once() {
        let report = Report {
            dropped: vec![(
                "Jane".into(),
                Entry {
                    field: ContactField::Phone,
                    label: Some("car".into()),
                    value: "111".into(),
                },
            )],
            ..Report::default()
        };
        let mut recent = Recent::default();
        recent.add(&report);
        recent.add(&report);
        assert_eq!(recent.kept.len(), 1);
    }

    #[tokio::test]
    async fn a_change_of_mind_about_review_waits_its_turn() {
        let two = Two::new().await;
        // Another thread has the turn until it is told to let go.
        let (took, taken) = mpsc::channel();
        let (let_go, told) = mpsc::channel::<()>();
        let recent = Arc::clone(&two.contacts.recent);
        let other = std::thread::spawn(move || {
            let _turn = recent.blocking_lock();
            took.send(()).unwrap();
            told.recv().unwrap();
        });
        taken.recv().unwrap();
        let review = two.contacts.review(&two.home, Arrivals::Review);
        let waited = timeout(Duration::from_millis(100), review).await;
        assert!(waited.is_err());
        assert!(!two.phone.on().review, "kept only when its turn comes");
        let_go.send(()).unwrap();
        other.join().unwrap();
    }

    #[tokio::test]
    async fn a_contact_with_no_name_is_listed_with_the_page_it_would_join() {
        let dir = tempfile::tempdir().unwrap();
        let session = with(dir.path(), "111").await;
        let contact = Contact {
            id: String::new(),
            name: String::new(),
            entries: vec![Entry {
                field: ContactField::Phone,
                label: Some("mobile".into()),
                value: "111".into(),
            }],
        };
        let places = session.places(vec![contact]).await.unwrap();
        assert_eq!(places[0].1.len(), 1);
    }

    #[tokio::test]
    async fn a_pass_that_couldnt_be_finished_is_signalled() {
        let dir = tempfile::tempdir().unwrap();
        let session = with(dir.path(), "Jane").await;
        let mut changes = session.peer().subscribe();
        changes.borrow_and_update();
        let mut phone = Fake::default().rows();
        session
            .accept_contacts(&mut Unfinished(&mut phone), &[], |_| {})
            .await
            .unwrap();
        assert!(changes.has_changed().unwrap());
    }

    /// A store that won't say what it holds.
    struct Unfinished<'a>(&'a mut Fake);

    impl Store for Unfinished<'_> {
        type Error = std::io::Error;

        async fn edited(&mut self) -> std::io::Result<Vec<Edited>> {
            Ok(Vec::new())
        }

        async fn held(&mut self) -> std::io::Result<Vec<Held>> {
            Err(std::io::Error::other("busy"))
        }

        async fn waiting(&mut self) -> std::io::Result<Vec<Waiting>> {
            Ok(self.0.on().waiting.clone())
        }

        async fn hold(&mut self, _: &str) -> std::io::Result<()> {
            Ok(())
        }

        async fn merge(&mut self, _: &str, _: &str) -> std::io::Result<()> {
            Ok(())
        }

        async fn put(&mut self, _: Option<&str>, _: &Contact) -> std::io::Result<()> {
            Ok(())
        }

        async fn release(&mut self, _: &str) -> std::io::Result<()> {
            Ok(())
        }

        async fn remove(&mut self, _: &str) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn waiting_contacts_with_no_doubt_are_accepted_together() {
        let two = Two::new().await;
        {
            let mut on = two.phone.on();
            (on.account, on.graph) = (true, Some("Home".into()));
            on.waiting = vec![Waiting {
                row: "new".into(),
                contact: Contact {
                    id: String::new(),
                    name: "Sam Hill".into(),
                    entries: vec![Entry {
                        field: ContactField::Phone,
                        label: Some("mobile".into()),
                        value: "999".into(),
                    }],
                },
            }];
        }
        let view = two
            .contacts
            .review(&two.home, Arrivals::Review)
            .await
            .unwrap();
        assert!(view.review);
        assert_eq!(view.waiting[0].suggested, Some(Suggested::NewPage));

        let shown = vec![("new".to_owned(), None)];
        let another = two
            .contacts
            .accept(&two.home, "Work.v2".into(), shown.clone())
            .await;
        assert!(another.is_err(), "they were listed for the phone's graph");
        let off = two.turn_off(&two.home).await;
        assert!(off.is_err(), "the waiting one would be lost");
        assert!(two.phone.on().account);
        let bad = vec![("new".to_owned(), Some("nowhere".to_owned()))];
        assert!(
            two.contacts
                .accept(&two.home, "Home".into(), bad)
                .await
                .is_err()
        );
        let view = two
            .contacts
            .accept(&two.home, "Home".into(), shown)
            .await
            .unwrap();
        assert!(view.waiting.is_empty(), "{view:?}");
        assert_eq!(view.recent.made, ["Sam Hill"]);
        assert_eq!(contacts_in(&two.home).await.len(), 2);
        let view = two
            .contacts
            .review(&two.home, Arrivals::Take)
            .await
            .unwrap();
        assert!(!view.review);
    }
}
