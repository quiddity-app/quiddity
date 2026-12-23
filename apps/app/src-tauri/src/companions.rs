//! What runs beside the graph the window shows, and only that one.
//!
//! A companion is something like the MCP server: it works on the open graph,
//! for as long as that graph is the one shown, if this device's settings say
//! so. What opens, switches and leaves graphs has to stop them before the
//! graph is saved and start them on the next, but not to know what they are:
//! it has them all from [`Companions`], and each decides for itself whether
//! there is anything to do.
//!
//! A [`Resident`] is for what isn't tied to the graph shown: the phone's
//! contacts, which are one graph's whichever is in front. It is started and
//! stopped under the same lock, and stopped for good with the rest, but
//! switching graphs leaves it alone.
//!
//! The network is neither: each graph has its own, for as long as the graph is
//! open (`running.rs`).
//!
//! It knows nothing about Tauri, like `session.rs`, so it is tested on its own.

use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::{Mutex, MutexGuard};

use crate::session::Session;

/// What a companion's methods return: a trait that is used as `dyn` can't
/// have an `async fn`.
pub type Doing<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

/// Something that runs beside the graph shown.
pub trait Companion: Send + Sync {
    /// Starts on `session`, if this device's settings say to. What stops it
    /// starting is its own to report: a graph opens whether or not its
    /// companions do.
    fn start<'a>(&'a self, session: &'a Session) -> Doing<'a>;

    /// Stops, if it is running, and returns once it will write nothing more
    /// to the graph and has saved what it wrote.
    fn stop(&self) -> Doing<'_>;
}

/// Something that runs for as long as the app does, whichever graph is shown.
pub trait Resident: Send + Sync {
    /// Starts, if this device's settings say to.
    fn start(&self) -> Doing<'_>;

    /// Stops, if it is running, and returns once it will write nothing more to
    /// any graph and has saved what it wrote.
    fn stop(&self) -> Doing<'_>;
}

/// Every companion and resident. Cloning shares them.
#[derive(Clone)]
pub struct Companions(Arc<Inner>);

struct Inner {
    all: Vec<Arc<dyn Companion>>,
    residents: Vec<Arc<dyn Resident>>,
    /// Held for the whole of a change to what is running: see [`Change`].
    changing: Mutex<()>,
    /// Set when the app is leaving: nothing is started after that.
    retired: AtomicBool,
}

/// The right to start and stop companions, which one caller has at a time.
///
/// It is held for the whole of a change: a settings change with its restart, a
/// graph being replaced, the app leaving. Without it a restart could start a
/// companion on the graph being left, two starts could race for a port, or a
/// start could outlive the turning off that followed.
pub struct Change<'a> {
    companions: &'a Inner,
    _held: MutexGuard<'a, ()>,
}

impl Companions {
    pub fn new(all: Vec<Arc<dyn Companion>>, residents: Vec<Arc<dyn Resident>>) -> Self {
        Self(Arc::new(Inner {
            all,
            residents,
            changing: Mutex::new(()),
            retired: AtomicBool::new(false),
        }))
    }

    /// Waits for any other change to finish, and holds the others off until
    /// what it returns is dropped. Not to be called again meanwhile: it would
    /// wait for itself.
    pub async fn change(&self) -> Change<'_> {
        Change {
            companions: &self.0,
            _held: self.0.changing.lock().await,
        }
    }
}

impl Change<'_> {
    /// Starts every companion on `session`, which the window now shows.
    pub async fn start(&self, session: &Session) {
        for companion in &self.companions.all {
            self.start_one(companion.as_ref(), session).await;
        }
    }

    /// Stops every companion. Before a graph is saved to be left, so that
    /// nothing is written after it.
    pub async fn stop(&self) {
        for companion in &self.companions.all {
            companion.stop().await;
        }
    }

    /// Stops `companion` and starts it again as its settings now say, leaving
    /// the others alone. With no graph open there is nothing to start: it
    /// starts with the graph when there is one.
    pub async fn restart(&self, companion: &dyn Companion, session: Option<&Session>) {
        companion.stop().await;
        if let Some(session) = session {
            self.start_one(companion, session).await;
        }
    }

    /// Starts every resident, once, as the app starts.
    pub async fn settle(&self) {
        for resident in &self.companions.residents {
            self.restart_resident(resident.as_ref()).await;
        }
    }

    /// Stops `resident` and starts it again as its settings now say.
    pub async fn restart_resident(&self, resident: &dyn Resident) {
        resident.stop().await;
        if !self.companions.retired.load(Ordering::SeqCst) {
            resident.start().await;
        }
    }

    /// Stops every companion and resident for good, as the app is leaving: none
    /// is started after this.
    pub async fn retire(&self) {
        self.companions.retired.store(true, Ordering::SeqCst);
        self.stop().await;
        for resident in &self.companions.residents {
            resident.stop().await;
        }
    }

    async fn start_one(&self, companion: &dyn Companion, session: &Session) {
        if !self.companions.retired.load(Ordering::SeqCst) {
            companion.start(session).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use quiddity_node::keyring::Keyring;
    use tokio::time::timeout;

    use super::*;

    type Log = Arc<std::sync::Mutex<Vec<String>>>;

    /// A companion that writes down what it is told to do.
    struct Noted(&'static str, Log);

    impl Noted {
        fn note(&self, what: &str) -> Doing<'_> {
            let line = format!("{what} {}", self.0);
            Box::pin(async move { self.1.lock().unwrap().push(line) })
        }
    }

    impl Companion for Noted {
        fn start<'a>(&'a self, _: &'a Session) -> Doing<'a> {
            self.note("start")
        }

        fn stop(&self) -> Doing<'_> {
            self.note("stop")
        }
    }

    impl Resident for Noted {
        fn start(&self) -> Doing<'_> {
            self.note("start")
        }

        fn stop(&self) -> Doing<'_> {
            self.note("stop")
        }
    }

    fn session(dir: &Path) -> Session {
        Session::open(dir, Keyring::new(dir.join("keys"))).unwrap()
    }

    fn two() -> (Companions, Arc<Noted>, Log) {
        let log = Log::default();
        let a = Arc::new(Noted("a", Arc::clone(&log)));
        let b = Arc::new(Noted("b", Arc::clone(&log)));
        let first: Arc<dyn Companion> = Arc::<Noted>::clone(&a);
        (Companions::new(vec![first, b], vec![]), a, log)
    }

    fn said(log: &Log) -> Vec<String> {
        std::mem::take(&mut *log.lock().unwrap())
    }

    #[tokio::test]
    async fn all_are_started_and_stopped_and_one_is_restarted_alone() {
        let dir = tempfile::tempdir().unwrap();
        let session = session(dir.path());
        let (companions, a, log) = two();
        let change = companions.change().await;
        change.start(&session).await;
        assert_eq!(said(&log), ["start a", "start b"]);
        change.restart(a.as_ref(), Some(&session)).await;
        assert_eq!(said(&log), ["stop a", "start a"]);
        change.restart(a.as_ref(), None).await;
        assert_eq!(said(&log), ["stop a"], "no graph, so nothing to start on");
        change.stop().await;
        assert_eq!(said(&log), ["stop a", "stop b"]);
    }

    #[tokio::test]
    async fn nothing_starts_once_the_app_is_leaving() {
        let dir = tempfile::tempdir().unwrap();
        let session = session(dir.path());
        let (companions, a, log) = two();
        companions.change().await.retire().await;
        assert_eq!(said(&log), ["stop a", "stop b"]);
        let change = companions.change().await;
        change.start(&session).await;
        change.restart(a.as_ref(), Some(&session)).await;
        assert_eq!(said(&log), ["stop a"]);
    }

    #[tokio::test]
    async fn a_resident_stays_while_graphs_come_and_go() {
        let dir = tempfile::tempdir().unwrap();
        let session = session(dir.path());
        let log = Log::default();
        let resident = Arc::new(Noted("resident", Arc::clone(&log)));
        let companions = Companions::new(
            vec![Arc::new(Noted("companion", Arc::clone(&log)))],
            vec![Arc::<Noted>::clone(&resident)],
        );
        let change = companions.change().await;
        change.settle().await;
        assert_eq!(said(&log), ["stop resident", "start resident"]);
        change.start(&session).await;
        change.stop().await;
        assert_eq!(said(&log), ["start companion", "stop companion"]);
        change.retire().await;
        assert_eq!(said(&log), ["stop companion", "stop resident"]);
        change.restart_resident(resident.as_ref()).await;
        assert_eq!(said(&log), ["stop resident"], "the app is leaving");
    }

    #[tokio::test(start_paused = true)]
    async fn a_change_waits_for_the_one_before() {
        let (companions, _, _) = two();
        let first = companions.change().await;
        let wait = Duration::from_secs(1);
        assert!(timeout(wait, companions.change()).await.is_err());
        drop(first);
        assert!(timeout(wait, companions.change()).await.is_ok());
    }
}
