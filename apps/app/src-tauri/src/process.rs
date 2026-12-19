//! The session that is live, kept for as long as the process is.
//!
//! The graph's file and the device's endpoint can each be held once, but the
//! window that shows the graph can be made again while the process goes on:
//! on Android the activity is destroyed and recreated (turning the screen, say)
//! without the process ending, and the app's entry point runs again. Setting
//! up from scratch then would open the graph a second time, beside the first
//! that is still on the network, so the first is kept here and found again.
//!
//! The graphs the window isn't showing are kept here too, running, so that all
//! the graphs on the device stay in step with the others while one is shown. A
//! graph is held once, shown or not: its file's lock and its endpoint can each
//! be held once, so a graph that is switched back to is taken from here, not
//! opened again.
//!
//! It knows nothing about Tauri, like `session.rs`, so it is tested on its own.

use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::running::Running;
use crate::session::Session;

/// An open graph and what runs for it.
#[derive(Clone)]
pub struct Live {
    pub session: Session,
    pub running: Running,
}

impl Live {
    /// Tells the session's network that the device's may have changed, and
    /// starts the dialler's waits again. A phone's sockets and relay
    /// connection don't survive the screen being off, or a move from wifi to
    /// mobile data, and iroh can't see that on Android (its network changes
    /// aren't visible to native code), so without this it dials on a dead
    /// socket until it gives up. The dialler's waits grow to a day
    /// (`Peer::retry_now`), so a device that was out of reach is tried now and
    /// not then. It does no harm when nothing changed, and does nothing for a
    /// network that is off.
    pub async fn network_changed(&self) {
        let endpoint = self
            .running
            .tasks()
            .endpoint
            .lock()
            .expect("endpoint lock poisoned")
            .clone();
        if let Some(endpoint) = endpoint {
            endpoint.network_change().await;
        }
        self.session.peer().retry_now();
    }
}

/// [`Live::network_changed`] for every live session: there are none before a
/// graph is chosen, or in a process a background run has ended.
pub async fn network_changed() {
    for live in everyone() {
        live.network_changed().await;
    }
}

/// The live session, and whether a window has taken it. One a background run
/// started and no window has taken is the run's to stop when it is done; once
/// a window has it, it is the window's, and stopping it would leave the window
/// without a network.
struct Held {
    live: Live,
    taken: bool,
}

static LIVE: Mutex<Option<Held>> = Mutex::new(None);

/// The graphs that were shown and are running still, but aren't now.
static SHELVED: Mutex<Vec<Live>> = Mutex::new(Vec::new());

fn shelved() -> MutexGuard<'static, Vec<Live>> {
    SHELVED.lock().unwrap_or_else(PoisonError::into_inner)
}

fn held() -> MutexGuard<'static, Option<Held>> {
    LIVE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keeps `live` as the one that is running, for a window: it is called each
/// time a session begins there, so switching graphs changes it too.
pub fn hold(live: Live) {
    *held() = Some(Held { live, taken: true });
}

/// Keeps `live` as the one that is running, for a background run, which stops
/// it when it is done unless a window has taken it by then (`release`).
pub fn lend(live: Live) {
    *held() = Some(Held { live, taken: false });
}

/// Keeps `live`, a graph the window has stopped showing, running in the
/// background. A graph already kept here is replaced.
pub fn shelve(live: Live) {
    let mut shelved = shelved();
    let dir = live.session.store().dir().to_owned();
    shelved.retain(|other| other.session.store().dir() != dir);
    shelved.push(live);
}

/// The kept graph in `dir`, taken out to be shown again.
pub fn unshelve(dir: &Path) -> Option<Live> {
    let mut shelved = shelved();
    let at = shelved
        .iter()
        .position(|live| live.session.store().dir() == dir)?;
    Some(shelved.remove(at))
}

/// Every live session: the one a window shows, or a run's, and those kept in
/// the background.
pub fn everyone() -> Vec<Live> {
    let shown = held().as_ref().map(|h| h.live.clone());
    shown.into_iter().chain(shelved().iter().cloned()).collect()
}

/// The live session, if it is the graph in `dir`, for a window to take. A
/// different graph is none: whatever is asking will open its own, as it would
/// have without this.
pub fn take_for(dir: &Path) -> Option<Live> {
    let mut held = held();
    let held = held
        .as_mut()
        .filter(|h| h.live.session.store().dir() == dir)?;
    held.taken = true;
    Some(held.live.clone())
}

/// The live session, if it is the graph in `dir`, for a background run to
/// sync with. It is not taken: whoever started it still owns it.
pub fn look_for(dir: &Path) -> Option<Live> {
    everyone()
        .into_iter()
        .find(|live| live.session.store().dir() == dir)
}

/// Lets go of what a background run lent, once it is done, and returns it to
/// be stopped. A window that took it meanwhile keeps it, and this returns none.
pub fn release() -> Option<Live> {
    let mut held = held();
    if held.as_ref()?.taken {
        return None;
    }
    held.take().map(|h| h.live)
}

/// Forgets what is held, for a test that needs there to be nothing.
#[cfg(test)]
pub fn forget() {
    *held() = None;
    shelved().clear();
}

/// Tests that use what is held take this first: it is the process's, and
/// they run side by side. Async, so that a test can hold it across an await.
#[cfg(test)]
pub static TESTING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg(test)]
mod tests {
    use quiddity_node::keyring::Keyring;

    use super::*;

    fn live(dir: &Path) -> Live {
        let session = Session::open(dir, Keyring::new(dir.join("keys"))).unwrap();
        Live {
            session,
            running: Running::default(),
        }
    }

    /// One test, since what it holds is the process's.
    #[test]
    fn what_is_held_is_found_for_its_graph_and_lent_only_until_a_window_takes_it() {
        let _alone = TESTING.blocking_lock();
        let (first, second) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (a, b) = (first.path().join("a"), second.path().join("b"));
        assert!(take_for(&a).is_none() && look_for(&a).is_none() && release().is_none());

        // A window's session is found again, and is the same graph, not
        // another opened from the file.
        let original = live(&a);
        hold(original.clone());
        let found = take_for(&a).expect("the graph that is open");
        found
            .session
            .peer()
            .graph()
            .create_block(None, None, "typed")
            .unwrap();
        assert_eq!(original.session.peer().graph().blocks().len(), 1);
        assert!(take_for(&b).is_none(), "another graph is not it");
        assert!(look_for(&b).is_none());
        assert!(release().is_none(), "a window's is not the run's to stop");
        assert!(look_for(&a).is_some(), "and it is still held");

        // A later one replaces it, and a run's is let go when it is done...
        lend(live(&b));
        assert!(take_for(&a).is_none(), "the one before was replaced");
        assert!(look_for(&b).is_some(), "looking doesn't take it");
        assert!(release().is_some());
        assert!(look_for(&b).is_none(), "and nothing is held after");

        // ...unless a window took it while the run was going.
        lend(live(&b));
        assert!(take_for(&b).is_some());
        assert!(release().is_none());
        assert!(look_for(&b).is_some());
    }

    /// One test, since what it holds is the process's.
    #[test]
    fn a_graph_kept_in_the_background_is_found_and_taken_out_to_be_shown_again() {
        let _alone = TESTING.blocking_lock();
        forget();
        let root = tempfile::tempdir().unwrap();
        let (a, b, c) = (
            root.path().join("a"),
            root.path().join("b"),
            root.path().join("c"),
        );
        assert!(everyone().is_empty());

        hold(live(&a));
        let kept = live(&b);
        shelve(kept.clone());
        let dirs = |lives: Vec<Live>| {
            lives
                .iter()
                .map(|l| l.session.store().dir().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(dirs(everyone()), [a.clone(), b.clone()]);
        assert!(look_for(&b).is_some(), "a run syncs it where it is");
        assert!(take_for(&b).is_none(), "but a window takes only the shown");
        assert!(unshelve(&c).is_none());

        // Kept once: the same graph again replaces it. (The graph's file is
        // locked, so it is the same session that is kept again.)
        kept.session
            .peer()
            .graph()
            .create_block(None, None, "typed")
            .unwrap();
        shelve(kept);
        assert_eq!(dirs(everyone()).len(), 2);
        let taken = unshelve(&b).expect("kept");
        assert_eq!(taken.session.peer().graph().blocks().len(), 1);
        assert!(look_for(&b).is_none(), "and it is no longer kept");
        assert_eq!(dirs(everyone()), [a]);
        forget();
    }

    /// There is nothing to observe of a network that may have changed (the
    /// endpoint rebinds, the dialler's waits start again), so this is that
    /// telling one that isn't there, or isn't up, neither fails nor waits.
    #[tokio::test]
    async fn telling_the_network_it_changed_needs_neither_a_session_nor_an_endpoint() {
        let _alone = TESTING.lock().await;
        forget();
        tokio::time::timeout(std::time::Duration::from_secs(5), network_changed())
            .await
            .expect("nothing held: nothing to wait for");

        let dir = tempfile::tempdir().unwrap();
        let held = live(&dir.path().join("a"));
        hold(held.clone());
        shelve(live(&dir.path().join("b")));
        tokio::time::timeout(std::time::Duration::from_secs(5), network_changed())
            .await
            .expect("sessions whose network isn't up, shown or kept");
        forget();
    }
}
