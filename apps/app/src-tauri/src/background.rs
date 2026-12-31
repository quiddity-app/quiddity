//! Syncing once, for a run that has a few minutes and then goes: on Android, a
//! job the system starts, possibly in a process the app isn't running in.
//!
//! It opens the graph if nothing has, puts it on the network, waits for the
//! devices it can reach to have what it has and the other way round
//! ([`quiddity_node::Peer::settled`]), saves, and shuts the network down
//! gracefully, so that what was sent is not lost in the closing. It knows
//! nothing about Tauri's windows, so it is tested on its own.

use std::path::{Path, PathBuf};
use std::task::Poll;
use std::time::Duration;

use quiddity_node::SyncState;
use quiddity_node::keyring::Keyring;
use tracing::warn;

use crate::library::Library;
use crate::process::{self, Live};
use crate::running::Running;
use crate::session::{Error, Session};

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// There is no graph on this device yet, so there was nothing to sync.
    NoGraph,
    /// The state it was in at the end, which is what the caller decides
    /// whether to try again from: settled (see [`SyncState::is_settled`]), or
    /// `Connecting` or `Offline` if nobody was reached, or `Behind` if it was
    /// cut off.
    Done(SyncState),
}

impl Outcome {
    /// The outcome as the number the Android plugin reads (`Native.kt` has the
    /// same numbers): `SETTLED` when it is done, `OFFLINE` when nobody was
    /// reached and `BEHIND` when it was cut off, which are both worth another
    /// try before long, and `NO_GRAPH`.
    #[must_use]
    pub const fn code(self) -> i32 {
        match self {
            Self::Done(state) if state.is_settled() => SETTLED,
            Self::Done(SyncState::Behind) => BEHIND,
            Self::Done(_) => OFFLINE,
            Self::NoGraph => NO_GRAPH,
        }
    }
}

impl Outcome {
    /// Which of several graphs' outcomes to report: the one that most needs
    /// another try (`BEHIND`, then `OFFLINE`, then settled), and no graph at
    /// all only if that is every one's.
    #[must_use]
    pub fn most_to_do(outcomes: impl IntoIterator<Item = Self>) -> Self {
        let mut outcomes = outcomes.into_iter().filter(|o| *o != Self::NoGraph);
        let first = outcomes.next().unwrap_or(Self::NoGraph);
        outcomes.fold(first, |worst, next| {
            if next.code() > worst.code() {
                next
            } else {
                worst
            }
        })
    }
}

pub const SETTLED: i32 = 0;
pub const OFFLINE: i32 = 1;
pub const BEHIND: i32 = 2;
pub const NO_GRAPH: i32 = 3;
/// The run itself failed: the graph wouldn't open, say.
pub const FAILED: i32 = 4;

/// Where Tauri puts the app's data and its configuration on Android: both are
/// the app's data directory (`Context.dataDir`) and then the app's identifier
/// (`Context.packageName`, which `tauri android init` makes the identifier). A
/// run with no window has no Tauri to ask, so it works them out; **the app
/// checks it against what Tauri says at startup**, so a change in Tauri's
/// layout is logged, and a wrong place finds no graph (`NoGraph`) and never
/// makes one.
#[must_use]
pub fn android_dir(data_dir: &Path, identifier: &str) -> PathBuf {
    data_dir.join(identifier)
}

/// Syncs every graph the app has on this device, all at once, keeping the
/// device's key in `config_dir`. See [`sync_once`].
///
/// A graph that won't open is skipped, and its error reported only if none of
/// the others could be synced, so that one bad graph doesn't leave the rest
/// behind. The outcome is the one that most needs another try.
pub async fn sync_in(
    data_dir: &Path,
    config_dir: &Path,
    timeout: Duration,
    blobs: bool,
) -> Result<Outcome, Error> {
    sync_in_with(data_dir, config_dir, timeout, async |session, running| {
        crate::start(session, running, blobs);
    })
    .await
}

/// [`sync_in`], told how to start a session: tests don't use the network.
async fn sync_in_with(
    data_dir: &Path,
    config_dir: &Path,
    timeout: Duration,
    start: impl AsyncFn(&Session, &Running),
) -> Result<Outcome, Error> {
    let dirs = Library::new(data_dir.to_owned(), None).all()?;
    let keys = Keyring::new(config_dir);
    let start = &start;
    let runs = dirs.iter().map(|dir| {
        let keys = keys.clone();
        Box::pin(async move {
            sync_with(dir, keys, timeout, async |session, running| {
                start(session, running).await;
            })
            .await
        }) as std::pin::Pin<Box<dyn Future<Output = Result<Outcome, Error>> + '_>>
    });
    let results = all_of(runs.collect()).await;
    let mut outcomes = Vec::new();
    let mut failure = None;
    for (dir, result) in dirs.iter().zip(results) {
        match result {
            Ok(outcome) => outcomes.push(outcome),
            Err(e) => {
                warn!(error = %e, dir = %dir.display(), "couldn't sync a graph");
                failure.get_or_insert(e);
            }
        }
    }
    // A graph that wouldn't open is a failure to try again from, even beside
    // a directory with no graph in it: only a graph that was synced says the
    // run got anywhere.
    let synced = outcomes.iter().any(|outcome| match outcome {
        Outcome::Done(_) => true,
        Outcome::NoGraph => false,
    });
    match failure {
        Some(e) if !synced => Err(e),
        _ => Ok(Outcome::most_to_do(outcomes)),
    }
}

/// Runs `futures` side by side and returns what each gave, in order. There
/// is no spawning, so they needn't be `Send` or `'static`.
async fn all_of<T>(mut futures: Vec<std::pin::Pin<Box<dyn Future<Output = T> + '_>>>) -> Vec<T> {
    let mut done: Vec<Option<T>> = futures.iter().map(|_| None).collect();
    std::future::poll_fn(|context| {
        let mut pending = false;
        for (future, result) in futures.iter_mut().zip(&mut done) {
            if result.is_none() {
                match future.as_mut().poll(context) {
                    Poll::Ready(value) => *result = Some(value),
                    Poll::Pending => pending = true,
                }
            }
        }
        if pending {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    })
    .await;
    done.into_iter().flatten().collect()
}

/// Opens the graphs in `library` other than `shown`, which a window has, and
/// keeps them running in the background, so that every graph on the device
/// syncs and not only the one in front. One that has no graph in it, won't
/// open, or is already live is left alone (and a failure logged).
///
/// It starts them one at a time, behind [`process::opening`], so that a
/// graph the window or a background run is opening isn't opened twice.
pub(crate) async fn open_rest(
    library: &Library,
    shown: &Path,
    keys: &Keyring,
    start: impl AsyncFn(&Session, &Running),
) {
    let dirs = match library.all() {
        Ok(dirs) => dirs,
        Err(e) => {
            warn!(error = %e, "couldn't list the graphs to sync");
            return;
        }
    };
    for dir in dirs.iter().filter(|dir| dir.as_path() != shown) {
        let _opening = process::opening().await;
        if let Some(live) = process::look_for(dir) {
            // Lent to a background run that is still going: it is the app's
            // now, so the run finishing doesn't close it. Not if the run left
            // the binaries off (a metered network): a window that took it
            // over couldn't use files, so it is left to be let go and opened
            // afresh when it is shown.
            if live.session.keeps_blobs() {
                process::keep(dir);
            }
            continue;
        }
        match Session::find(dir, keys.clone()).await {
            Ok(Some(session)) => {
                let running = Running::default();
                start(&session, &running).await;
                process::shelve(Live { session, running });
            }
            Ok(None) => {}
            Err(e) => warn!(error = %e, dir = %dir.display(), "couldn't open a graph to sync"),
        }
    }
}

/// Whether a sync is under way that the user shouldn't interrupt: the live
/// sessions, if there are any, has a peer with something to fetch or typing to
/// send. The Android plugin asks it when the user leaves the app, to decide
/// whether to hold a short foreground service. A graph kept running in the
/// background counts as much as the one shown.
#[must_use]
pub fn outstanding() -> bool {
    process::everyone()
        .iter()
        .any(|live| live.session.peer().sync_state() == SyncState::Behind)
}

/// Syncs the graph in `dir` and stops, within `timeout`.
///
/// If a window has the graph open in this process it is used as it is, and
/// left running; it is only woken to try the devices it has been waiting to
/// retry. Otherwise the graph is opened and started here, and stopped before
/// returning unless a window took it meanwhile. Without `blobs` the graph is
/// synced and the files are not (for a metered network).
pub async fn sync_once(
    dir: &Path,
    keys: Keyring,
    timeout: Duration,
    blobs: bool,
) -> Result<Outcome, Error> {
    sync_with(dir, keys, timeout, async |session, running| {
        crate::start(session, running, blobs);
    })
    .await
}

/// [`sync_once`], told how to start a session: tests don't use the network.
async fn sync_with(
    dir: &Path,
    keys: Keyring,
    timeout: Duration,
    start: impl AsyncFnOnce(&Session, &Running),
) -> Result<Outcome, Error> {
    // Looked for and opened under the lock, so that nothing else opens it
    // between; the wait for it to settle is not.
    let session = {
        let opening = process::opening().await;
        if let Some(live) = process::look_for(dir) {
            drop(opening);
            // The wait between attempts can be as long as a day.
            live.session.peer().retry_now();
            return Ok(Outcome::Done(live.session.peer().settled(timeout).await));
        }
        let Some(session) = Session::find(dir, keys).await? else {
            return Ok(Outcome::NoGraph);
        };
        let running = Running::default();
        start(&session, &running).await;
        process::lend(Live {
            session: session.clone(),
            running,
        });
        session
    };
    let state = session.peer().settled(timeout).await;
    if let Err(e) = session.save().await {
        warn!(error = %e, "couldn't save the graph after syncing");
    }
    // Let go behind the opening lock, and only once the session's last
    // reference is gone: a graph opened while this one still holds its file
    // lock would be refused, and not tried again.
    let opening = process::opening().await;
    if let Some(live) = process::release(dir) {
        live.running.stop().await;
    }
    drop(session);
    drop(opening);
    Ok(Outcome::Done(state))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(dir: &Path) -> Keyring {
        Keyring::new(dir.join("keys"))
    }

    async fn once(dir: &Path, timeout: Duration) -> Result<Outcome, Error> {
        sync_with(dir, keys(dir), timeout, offline).await
    }

    /// A start that puts nothing on the network.
    async fn offline(_: &Session, _: &Running) {}

    /// The numbers the Kotlin side reads (`Native.kt`), which a change here
    /// must change there.
    #[test]
    fn outcomes_are_the_numbers_the_android_plugin_reads() {
        let cases = [
            (Outcome::Done(SyncState::Alone), 0),
            (Outcome::Done(SyncState::Synced), 0),
            (Outcome::Done(SyncState::Present), 0),
            (Outcome::Done(SyncState::Connecting), 1),
            (Outcome::Done(SyncState::Offline), 1),
            (Outcome::Done(SyncState::Behind), 2),
            (Outcome::NoGraph, 3),
        ];
        for (outcome, code) in cases {
            assert_eq!(outcome.code(), code, "{outcome:?}");
        }
        assert_eq!(
            [SETTLED, OFFLINE, BEHIND, NO_GRAPH, FAILED],
            [0, 1, 2, 3, 4]
        );
    }

    #[test]
    fn android_keeps_data_and_config_in_the_data_directory_under_the_identifier() {
        assert_eq!(
            android_dir(Path::new("/data/user/0/uk.co.example"), "uk.co.example"),
            Path::new("/data/user/0/uk.co.example/uk.co.example")
        );
    }

    /// The graph the app chose is the one synced, found as its startup does,
    /// and none is made where there is none.
    #[tokio::test]
    async fn it_syncs_the_graph_the_app_has_in_its_data_directory() {
        let _alone = process::TESTING.lock().await;
        let root = tempfile::tempdir().unwrap();
        let (data, config) = (root.path().join("data"), root.path().join("config"));
        let sync = |timeout| sync_in_with(&data, &config, timeout, offline);
        let quick = Duration::from_millis(200);

        assert_eq!(sync(quick).await.unwrap(), Outcome::NoGraph);
        assert!(!data.join("graphs").exists(), "nothing was made");

        let graph = data.join("graphs").join("Quiddity");
        Session::create(&graph, Keyring::new(&config), false)
            .await
            .unwrap();
        assert_eq!(
            sync(quick).await.unwrap(),
            Outcome::Done(SyncState::Alone),
            "found where the app keeps it, with the key where it keeps that"
        );
    }

    /// Nothing is outstanding for a session that is alone, or for none.
    #[tokio::test]
    async fn nothing_is_outstanding_unless_the_live_session_is_behind() {
        let _alone = process::TESTING.lock().await;
        process::forget();
        assert!(!outstanding(), "no session");

        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("graph");
        let session = Session::open(&dir, keys(&dir)).await.unwrap();
        process::hold(Live {
            session,
            running: Running::default(),
        });
        assert!(!outstanding(), "alone");
        process::forget();
    }

    /// One test, since what is held is the process's.
    #[tokio::test]
    async fn it_opens_syncs_and_lets_go_unless_a_window_has_the_graph() {
        let _alone = process::TESTING.lock().await;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("graph");

        // No graph is not made: a device must be told how to begin.
        assert_eq!(
            once(&dir, Duration::from_secs(5)).await.unwrap(),
            Outcome::NoGraph
        );
        assert!(!dir.join("graph.quiddity").exists());

        // A graph with nobody to sync with is done at once, and let go of.
        Session::create(&dir, keys(&dir), false).await.unwrap();
        assert_eq!(
            once(&dir, Duration::from_secs(5)).await.unwrap(),
            Outcome::Done(SyncState::Alone)
        );
        assert!(
            process::look_for(&dir).is_none(),
            "the run's session is let go"
        );

        // One a window has open is used and left held.
        let window = Session::open(&dir, keys(&dir)).await.unwrap();
        process::hold(Live {
            session: window.clone(),
            running: Running::default(),
        });
        window.peer().allow("somebody").unwrap();
        let started = std::time::Instant::now();
        let quick = once(&dir, Duration::from_millis(200)).await;
        // Nothing dials in this test, so nothing has failed: still waiting.
        assert_eq!(quick.unwrap(), Outcome::Done(SyncState::Connecting));
        assert!(started.elapsed() >= Duration::from_millis(200));
        assert!(
            process::look_for(&dir).is_some(),
            "the window's is not let go"
        );
        process::forget();
    }

    #[test]
    fn the_outcome_reported_is_the_one_that_most_needs_another_try() {
        use Outcome::{Done, NoGraph};
        let most = |list: &[Outcome]| Outcome::most_to_do(list.iter().copied());
        assert_eq!(most(&[]), NoGraph);
        assert_eq!(most(&[NoGraph, NoGraph]), NoGraph);
        assert_eq!(
            most(&[NoGraph, Done(SyncState::Synced)]),
            Done(SyncState::Synced),
            "a graph that isn't there doesn't count"
        );
        assert_eq!(
            most(&[Done(SyncState::Synced), Done(SyncState::Offline)]),
            Done(SyncState::Offline)
        );
        assert_eq!(
            most(&[Done(SyncState::Behind), Done(SyncState::Offline)]),
            Done(SyncState::Behind)
        );
        assert_eq!(
            most(&[Done(SyncState::Offline), Done(SyncState::Behind)]),
            Done(SyncState::Behind),
            "whichever order"
        );
    }

    /// Side by side, so that the one that finishes last doesn't hold up how
    /// long the others waited, and the answers come back in order.
    #[tokio::test(start_paused = true)]
    async fn futures_run_together_and_answer_in_order() {
        let started = tokio::time::Instant::now();
        let slow = |ms: u64, answer: u32| {
            Box::pin(async move {
                tokio::time::sleep(Duration::from_millis(ms)).await;
                answer
            }) as std::pin::Pin<Box<dyn Future<Output = u32>>>
        };
        let answers = all_of(vec![slow(300, 1), slow(100, 2), slow(200, 3)]).await;
        assert_eq!(answers, [1, 2, 3]);
        assert_eq!(started.elapsed(), Duration::from_millis(300));
        assert!(all_of::<u32>(vec![]).await.is_empty());
    }

    /// Every graph in the data directory is synced, not only the one last
    /// shown, and one that won't open doesn't stop the others.
    #[tokio::test]
    async fn it_syncs_every_graph_and_one_that_wont_open_does_not_stop_the_rest() {
        let _alone = process::TESTING.lock().await;
        process::forget();
        let root = tempfile::tempdir().unwrap();
        let (data, config) = (root.path().join("data"), root.path().join("config"));
        let graphs = data.join("graphs");
        let sync = || sync_in_with(&data, &config, Duration::from_millis(200), offline);
        for name in ["Home", "Work"] {
            Session::create(&graphs.join(name), Keyring::new(&config), false)
                .await
                .unwrap();
        }
        // One with somebody to wait for is not settled, so it is what is reported.
        let work = Session::open(&graphs.join("Work"), Keyring::new(&config))
            .await
            .unwrap();
        work.peer().allow("somebody").unwrap();
        work.save().await.unwrap();
        drop(work);
        assert_eq!(
            sync().await.unwrap(),
            Outcome::Done(SyncState::Connecting),
            "Home is alone and Work is waiting for a device, so the run is not done"
        );
        assert!(process::everyone().is_empty(), "and all are let go");

        // A graph that is damaged is skipped.
        std::fs::create_dir_all(graphs.join("Broken")).unwrap();
        std::fs::write(graphs.join("Broken").join("graph.quiddity"), "not a graph").unwrap();
        assert_eq!(
            sync().await.unwrap(),
            Outcome::Done(SyncState::Connecting),
            "the others are synced all the same"
        );
        // Where nothing opens, the error is the answer, and a directory with
        // no graph in it beside the one that won't open doesn't hide it.
        std::fs::remove_dir_all(graphs.join("Home")).unwrap();
        std::fs::remove_dir_all(graphs.join("Work")).unwrap();
        assert!(sync().await.is_err());
        std::fs::create_dir_all(graphs.join("Empty")).unwrap();
        assert!(sync().await.is_err(), "not the \"no graph\" answer");
    }

    /// A graph a background run has lent, which the window finds at startup,
    /// stays when the run lets go of it.
    #[tokio::test]
    async fn a_graph_lent_to_a_run_is_kept_when_startup_finds_it() {
        let _alone = process::TESTING.lock().await;
        process::forget();
        let root = tempfile::tempdir().unwrap();
        let (data, config) = (root.path().join("data"), root.path().join("config"));
        let graphs = data.join("graphs");
        for name in ["A", "B", "C"] {
            Session::create(&graphs.join(name), Keyring::new(&config), false)
                .await
                .unwrap();
        }
        // B is lent by a run that keeps binaries; C by one that doesn't (a
        // metered network), which a window couldn't use for files.
        let b = Session::open(&graphs.join("B"), Keyring::new(&config))
            .await
            .unwrap();
        b.keep_blobs().unwrap();
        let c = Session::open(&graphs.join("C"), Keyring::new(&config))
            .await
            .unwrap();
        for session in [b, c] {
            process::lend(Live {
                session,
                running: Running::default(),
            });
        }
        let library = Library::new(data.clone(), None);
        let opened = std::cell::Cell::new(0);
        let note = async |_: &Session, _: &Running| opened.set(opened.get() + 1);
        open_rest(&library, &graphs.join("A"), &Keyring::new(&config), note).await;
        assert_eq!(
            opened.get(),
            0,
            "both were already live, so not opened again"
        );
        assert!(
            process::release(&graphs.join("B")).is_none(),
            "B is the app's now, so the run can't let it go"
        );
        assert!(process::look_for(&graphs.join("B")).is_some());
        assert!(
            process::release(&graphs.join("C")).is_some(),
            "C stays the run's, to be opened afresh when it is shown"
        );
        process::forget();
    }

    /// The graphs the window isn't showing are opened and kept, once each,
    /// and what is live already is left as it is.
    #[tokio::test]
    async fn the_other_graphs_are_opened_and_kept_running_once() {
        let _alone = process::TESTING.lock().await;
        process::forget();
        let root = tempfile::tempdir().unwrap();
        let (data, config) = (root.path().join("data"), root.path().join("config"));
        let graphs = data.join("graphs");
        for name in ["A", "B", "C"] {
            Session::create(&graphs.join(name), Keyring::new(&config), false)
                .await
                .unwrap();
        }
        // A directory with no graph in it is passed over.
        std::fs::create_dir_all(graphs.join("Empty")).unwrap();
        let library = Library::new(data.clone(), None);
        let shown = graphs.join("A");
        let window = Session::open(&shown, Keyring::new(&config)).await.unwrap();
        process::hold(Live {
            session: window,
            running: Running::default(),
        });
        // One of them is live already.
        let c = Session::open(&graphs.join("C"), Keyring::new(&config))
            .await
            .unwrap();
        c.peer().graph().create_block(None, None, "typed").unwrap();
        process::shelve(Live {
            session: c,
            running: Running::default(),
        });

        let started = std::cell::RefCell::new(Vec::new());
        let note = async |session: &Session, _: &Running| {
            started.borrow_mut().push(session.store().dir().to_owned());
        };
        open_rest(&library, &shown, &Keyring::new(&config), note).await;
        assert_eq!(*started.borrow(), [graphs.join("B")], "only B was opened");
        let mut live: Vec<_> = process::everyone()
            .iter()
            .map(|l| l.session.store().dir().to_owned())
            .collect();
        live.sort();
        assert_eq!(live, [graphs.join("A"), graphs.join("B"), graphs.join("C")]);
        assert_eq!(
            process::look_for(&graphs.join("C"))
                .unwrap()
                .session
                .peer()
                .graph()
                .blocks()
                .len(),
            1,
            "C is the one that was there, not opened again"
        );
        process::forget();
    }
}
