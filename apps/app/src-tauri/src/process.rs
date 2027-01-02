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

use parking_lot::{Mutex, MutexGuard};
use std::path::{Path, PathBuf};

use crate::companions::Companions;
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
        let endpoint = self.running.tasks().endpoint.lock().clone();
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

/// Has every live session try again the devices that have refused it:
/// [`quiddity_node::Peer::retry_refused`].
pub fn retry_refused() {
    for live in everyone() {
        live.session.peer().retry_refused();
    }
}

/// A graph that is live without being the one shown.
struct Other {
    live: Live,
    /// Whether a background run opened it and is to stop it when it is done,
    /// unless a window has taken it by then. Stopping one a window has taken
    /// would leave the window without a network.
    lent: bool,
}

/// What is live: the graph a window shows, and the others, which are kept
/// running so that every graph on the device stays in step.
struct Registry {
    shown: Option<Live>,
    others: Vec<Other>,
    /// What runs beside the graph shown, for the window that was made last.
    companions: Option<Companions>,
}

static LIVE: Mutex<Registry> = Mutex::new(Registry {
    shown: None,
    others: Vec::new(),
    companions: None,
});

fn registry() -> MutexGuard<'static, Registry> {
    LIVE.lock()
}

fn dir_of(live: &Live) -> &Path {
    live.session.store().dir()
}

/// Taken by whatever opens a graph, for as long as it takes to open it and
/// say that it is live: a graph's file and endpoint can each be held once, so
/// two that would open the same graph must not run side by side. Whoever has
/// it looks first (`look_for`) and opens only if the graph isn't live.
pub async fn opening() -> tokio::sync::MutexGuard<'static, ()> {
    static OPENING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    OPENING.lock().await
}

impl Registry {
    fn forget_other(&mut self, dir: &Path) -> Option<Other> {
        let at = self.others.iter().position(|o| dir_of(&o.live) == dir)?;
        Some(self.others.remove(at))
    }
}

/// Keeps `live` as the one that is shown, for a window: it is called each time
/// a session begins there, so switching graphs changes it too.
pub fn hold(live: Live) {
    let mut registry = registry();
    registry.forget_other(dir_of(&live));
    registry.shown = Some(live);
}

/// Keeps `companions` as those of the window now being made, and returns the
/// last window's, to be stopped: they would otherwise go on beside the new
/// ones, on the same graph.
pub fn accompany(companions: Companions) -> Option<Companions> {
    registry().companions.replace(companions)
}

/// Keeps `live`, which a background run opened, running until the run is done
/// with it (`release`), unless a window has taken it by then.
pub fn lend(live: Live) {
    let mut registry = registry();
    registry.forget_other(dir_of(&live));
    registry.others.push(Other { live, lent: true });
}

/// Keeps `live`, a graph that isn't the one shown, running in the background.
/// A graph already kept here is replaced.
pub fn shelve(live: Live) {
    let mut registry = registry();
    registry.forget_other(dir_of(&live));
    registry.others.push(Other { live, lent: false });
}

/// The kept graph in `dir`, taken out to be shown. A background run that lent
/// it finds it gone, and leaves it alone.
pub fn unshelve(dir: &Path) -> Option<Live> {
    registry().forget_other(dir).map(|other| other.live)
}

/// Every live session: the one shown, and the others.
pub fn everyone() -> Vec<Live> {
    let registry = registry();
    let others = registry.others.iter().map(|o| o.live.clone());
    registry.shown.iter().cloned().chain(others).collect()
}

/// Where each live graph is and how it stands with the other devices, for the
/// graph picker.
pub fn standing() -> Vec<(PathBuf, &'static str)> {
    everyone()
        .iter()
        .map(|live| live.session.standing())
        .collect()
}

/// The live session, if it is the graph in `dir`, for a window to take. A
/// different graph is none: whatever is asking will open its own, as it would
/// have without this. A graph a run lent or kept is the one shown from now on.
pub fn take_for(dir: &Path) -> Option<Live> {
    let mut registry = registry();
    if let Some(shown) = registry.shown.as_ref().filter(|l| dir_of(l) == dir) {
        return Some(shown.clone());
    }
    let taken = registry.forget_other(dir)?.live;
    // Whatever was shown is kept running, as it is when the window switches.
    if let Some(before) = registry.shown.replace(taken.clone()) {
        registry.others.push(Other {
            live: before,
            lent: false,
        });
    }
    Some(taken)
}

/// The live session, if it is the graph in `dir`, for a background run to
/// sync with. It is not taken: whoever started it still owns it.
pub fn look_for(dir: &Path) -> Option<Live> {
    everyone().into_iter().find(|live| dir_of(live) == dir)
}

/// Whether a graph that a background run has lent will do. The run needs the
/// last of its session gone when it is done with it, so whoever takes one holds
/// [`opening`] until they have let it go: the run waits for that to finish.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Lent {
    Included,
    LeftOut,
}

/// The live session in `dir`: the graph shown, one the app keeps running, or, if
/// `lent` says so, one that a background run is to let go.
pub fn session_in(dir: &Path, lent: Lent) -> Option<Session> {
    let registry = registry();
    let others = registry.others.iter();
    let others = others.filter(|o| !o.lent || lent == Lent::Included);
    let mut live = registry.shown.iter().chain(others.map(|o| &o.live));
    live.find(|live| dir_of(live) == dir)
        .map(|live| live.session.clone())
}

/// Lets go of what a background run lent in `dir`, once it is done, and
/// returns it to be stopped. A graph that a window took meanwhile, or that was
/// never lent, stays, and this returns none.
pub fn release(dir: &Path) -> Option<Live> {
    let mut registry = registry();
    let at = registry
        .others
        .iter()
        .position(|o| o.lent && dir_of(&o.live) == dir)?;
    Some(registry.others.remove(at).live)
}

/// Makes a graph that a background run lent in `dir` the app's own, so that
/// the run finishing no longer lets it go. A graph that isn't lent is left as
/// it is, as one the window shows or the app keeps already is.
pub fn keep(dir: &Path) {
    let mut registry = registry();
    if let Some(other) = registry
        .others
        .iter_mut()
        .find(|o| o.lent && dir_of(&o.live) == dir)
    {
        other.lent = false;
    }
}

/// Forgets what is held, for a test that needs there to be nothing.
#[cfg(test)]
pub fn forget() {
    let mut registry = registry();
    registry.shown = None;
    registry.others.clear();
    registry.companions = None;
}

/// Tests that use what is held take this first: it is the process's, and
/// they run side by side. Async, so that a test can hold it across an await.
#[cfg(test)]
pub static TESTING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg(test)]
mod tests {
    use quiddity_node::keyring::Keyring;

    use super::*;

    async fn live(dir: &Path) -> Live {
        let session = Session::open(dir, Keyring::new(dir.join("keys")))
            .await
            .unwrap();
        Live {
            session,
            running: Running::default(),
        }
    }

    #[test]
    fn a_window_made_again_is_handed_the_companions_of_the_one_before() {
        let _alone = TESTING.blocking_lock();
        forget();
        assert!(accompany(Companions::new(vec![], vec![])).is_none());
        assert!(accompany(Companions::new(vec![], vec![])).is_some());
        forget();
    }

    /// One test, since what it holds is the process's.
    #[tokio::test]
    async fn what_is_held_is_found_for_its_graph_and_lent_only_until_a_window_takes_it() {
        let _alone = TESTING.lock().await;
        forget();
        let (first, second) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (a, b) = (first.path().join("a"), second.path().join("b"));
        assert!(take_for(&a).is_none() && look_for(&a).is_none() && release(&a).is_none());

        // A window's session is found again, and is the same graph, not
        // another opened from the file.
        let original = live(&a).await;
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
        assert!(release(&a).is_none(), "a window's is not the run's to stop");
        assert!(look_for(&a).is_some(), "and it is still held");

        // A run's is let go when it is done, and the window's is not touched...
        lend(live(&b).await);
        assert!(take_for(&a).is_some(), "the window's graph is still there");
        assert!(session_in(&a, Lent::LeftOut).is_some());
        assert!(
            session_in(&b, Lent::LeftOut).is_none(),
            "the run is to let it go"
        );
        assert!(session_in(&b, Lent::Included).is_some());
        assert!(look_for(&b).is_some(), "looking doesn't take it");
        assert!(release(&a).is_none(), "it was not lent");
        assert!(release(&b).is_some());
        assert!(
            look_for(&b).is_none(),
            "and nothing of the run's is held after"
        );

        // ...unless a window took it while the run was going.
        lend(live(&b).await);
        assert!(take_for(&b).is_some());
        assert!(release(&b).is_none());
        assert!(look_for(&b).is_some());
        assert_eq!(
            everyone()[0].session.store().dir(),
            b,
            "it is the one shown now"
        );

        // ...or it was shown by being switched to.
        forget();
        lend(live(&b).await);
        assert!(unshelve(&b).is_some());
        assert!(release(&b).is_none(), "it went to be shown");
        forget();
    }

    /// One test, since what it holds is the process's.
    #[tokio::test]
    async fn a_graph_kept_in_the_background_is_found_and_taken_out_to_be_shown_again() {
        let _alone = TESTING.lock().await;
        forget();
        let root = tempfile::tempdir().unwrap();
        let (a, b, c) = (
            root.path().join("a"),
            root.path().join("b"),
            root.path().join("c"),
        );
        assert!(everyone().is_empty());

        hold(live(&a).await);
        let kept = live(&b).await;
        shelve(kept.clone());
        let dirs = |lives: Vec<Live>| {
            lives
                .iter()
                .map(|l| l.session.store().dir().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(dirs(everyone()), [a.clone(), b.clone()]);
        assert_eq!(
            standing(),
            [(a.clone(), "alone"), (b.clone(), "alone")],
            "each says how it stands, for the picker"
        );
        assert!(look_for(&b).is_some(), "a run syncs it where it is");
        assert!(session_in(&b, Lent::LeftOut).is_some());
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
        assert_eq!(dirs(everyone()), std::slice::from_ref(&a));

        // A window made again that finds its graph kept makes it the one
        // shown, and what was shown is kept in its place.
        shelve(taken);
        let taken = take_for(&b).expect("kept");
        assert_eq!(taken.session.store().dir(), b);
        assert_eq!(dirs(everyone()), [b.clone(), a]);
        assert_eq!(take_for(&b).unwrap().session.store().dir(), b, "once");
        assert_eq!(everyone().len(), 2);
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
        let held = live(&dir.path().join("a")).await;
        hold(held.clone());
        shelve(live(&dir.path().join("b")).await);
        tokio::time::timeout(std::time::Duration::from_secs(5), network_changed())
            .await
            .expect("sessions whose network isn't up, shown or kept");
        retry_refused();
        forget();
    }
}
