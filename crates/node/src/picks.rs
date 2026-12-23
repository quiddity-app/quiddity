//! What has been picked from the lists on offer, kept beside the graph.
//!
//! The counting is `quiddity_sync`'s [`Habits`]. What is here is where a device
//! keeps them: a file of their own beside the graph's, so that losing it
//! costs some habits and nothing else, and so that a graph's file given to
//! someone doesn't say what its owner looks at. A [`Peer`](crate::Peer) given
//! them shares them with the graph's other devices.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write as _};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use jiff::Timestamp;
pub use quiddity_sync::Choice;
use quiddity_sync::Habits;
use tokio::sync::watch;
use tracing::{debug, warn};

use crate::store::{Store, with_suffix};

/// Numbers the files written aside, so that no two have the same name.
static STAGING: AtomicU64 = AtomicU64::new(0);

/// What has been picked, as this device knows it.
#[derive(Debug)]
pub struct Picks {
    file: PathBuf,
    /// This device's ID, which its own picks are counted under.
    device: String,
    habits: Mutex<Habits>,
    changed: watch::Sender<()>,
}

impl Picks {
    /// What is kept beside `store`'s graph for `device`: nothing, if there is
    /// no file yet or it can't be read. It is never worth refusing to open a
    /// graph for.
    #[must_use]
    pub fn open(store: &Store, device: impl Into<String>) -> Self {
        // One file, whichever symlink the graph is opened by.
        let real = store.real_file().unwrap_or_else(|_| store.file());
        let file = with_suffix(&real, ".picks");
        let habits = match fs::read(&file) {
            Ok(bytes) => Habits::decode(&bytes).unwrap_or_else(|e| {
                warn!(error = %e, file = %file.display(), "starting the picks again");
                Habits::default()
            }),
            // As often as not there is no file yet.
            Err(e) => {
                debug!(error = %e, file = %file.display(), "no picks to read");
                Habits::default()
            }
        };
        Self {
            file,
            device: device.into(),
            habits: Mutex::new(habits),
            changed: watch::Sender::new(()),
        }
    }

    fn habits(&self) -> MutexGuard<'_, Habits> {
        self.habits.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Counts `choices`, picked together on this device, and keeps the result.
    /// They count while the app runs even if they can't be kept.
    pub fn pick(&self, choices: impl IntoIterator<Item = Choice>, now: Timestamp) {
        let mut habits = self.habits();
        for choice in choices {
            habits.pick(&self.device, choice, now);
        }
        self.changed(habits);
    }

    /// Takes in what another device sent.
    pub(crate) fn merge(&self, theirs: &Habits, now: Timestamp) {
        let mut habits = self.habits();
        let before = habits.clone();
        habits.merge(theirs, now);
        // Every device passes on what it hears, so being told what is known
        // already must come to nothing.
        if *habits != before {
            self.changed(habits);
        }
    }

    /// What there is to tell a device that has been told `told`.
    pub(crate) fn news(&self, told: &Habits, now: Timestamp) -> Habits {
        self.habits().newer_than(told, now)
    }

    /// Keeps `habits`, which have changed, and says that they have.
    fn changed(&self, habits: MutexGuard<'_, Habits>) {
        if let Err(e) = self.keep(&habits) {
            warn!(error = %e, file = %self.file.display(), "couldn't keep the picks");
        }
        drop(habits);
        self.changed.send_replace(());
    }

    /// Writes the file whole, aside and then into place, so that a crash
    /// leaves the old one or the new. It isn't flushed to disk: a pick or two
    /// lost to a power cut is no loss.
    fn keep(&self, habits: &Habits) -> io::Result<()> {
        // A name of its own, for a new file only, so that this never writes
        // through a link that something else has left there.
        let n = STAGING.fetch_add(1, Ordering::Relaxed);
        let aside = with_suffix(&self.file, &format!(".{}.{n}.new", std::process::id()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&aside)?;
        let kept = file
            .write_all(&habits.encode())
            .and_then(|()| fs::rename(&aside, &self.file));
        if kept.is_err() {
            drop(fs::remove_file(&aside));
        }
        kept
    }

    /// What each choice counts for now: see [`Habits::totals`].
    #[must_use]
    pub fn totals(&self, now: Timestamp) -> BTreeMap<Choice, f64> {
        self.habits().totals(now)
    }

    /// Fires whenever what is counted changes.
    #[must_use]
    pub fn subscribe(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keyring::Keyring;

    fn now() -> Timestamp {
        Timestamp::from_second(1_800_000_000).unwrap()
    }

    #[test]
    fn picks_are_kept_beside_the_graph() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path(), Keyring::new(tmp.path().join("keys")));
        let picks = Picks::open(&store, "a");
        assert!(picks.totals(now()).is_empty());
        let heard = picks.subscribe();
        picks.pick(
            [Choice::qualifier("class"), Choice::qualifier("born")],
            now(),
        );
        picks.pick([Choice::qualifier("class")], now());
        assert!(heard.has_changed().unwrap());

        let again = Picks::open(&store, "a");
        assert_eq!(again.totals(now()), picks.totals(now()));
        assert!((again.totals(now())[&Choice::qualifier("class")] - 2.0).abs() < 1e-3);
        let names: Vec<_> = fs::read_dir(tmp.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["graph.quiddity.picks"], "nothing is left aside");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let file = tmp.path().join("graph.quiddity.picks");
            let mode = fs::metadata(file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_graph_opened_by_a_symlink_has_the_same_picks() {
        use std::os::unix::fs::symlink;

        let tmp = tempfile::tempdir().unwrap();
        let (real, alias) = (tmp.path().join("real"), tmp.path().join("alias"));
        fs::create_dir(&real).unwrap();
        fs::create_dir(&alias).unwrap();
        let store = |dir| Store::new(dir, Keyring::new(tmp.path().join("keys")));
        let (real, alias) = (store(&real), store(&alias));
        fs::write(real.file(), "a graph").unwrap();
        symlink(real.file(), alias.file()).unwrap();
        Picks::open(&real, "a").pick([Choice::qualifier("class")], now());
        assert_eq!(Picks::open(&alias, "a").totals(now()).len(), 1);
    }

    /// Otherwise two devices would tell each other the same thing for ever.
    #[test]
    fn only_what_is_new_is_announced() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path(), Keyring::new(tmp.path().join("keys")));
        let picks = Picks::open(&store, "a");
        let mut theirs = Habits::default();
        theirs.pick("b", Choice::qualifier("class"), now());
        let mut heard = picks.subscribe();
        picks.merge(&theirs, now());
        assert!(heard.has_changed().unwrap());
        assert_eq!(Picks::open(&store, "a").totals(now()).len(), 1);
        heard.mark_unchanged();
        picks.merge(&theirs, now());
        assert!(!heard.has_changed().unwrap());
    }

    #[test]
    fn a_file_that_cannot_be_read_is_started_again() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path(), Keyring::new(tmp.path().join("keys")));
        fs::write(tmp.path().join("graph.quiddity.picks"), "nonsense").unwrap();
        let picks = Picks::open(&store, "a");
        assert!(picks.totals(now()).is_empty());
        picks.pick([Choice::qualifier("class")], now());
        assert_eq!(Picks::open(&store, "a").totals(now()).len(), 1);
    }

    #[test]
    fn picks_that_cannot_be_kept_still_count() {
        let tmp = tempfile::tempdir().unwrap();
        let store = Store::new(tmp.path(), Keyring::new(tmp.path().join("keys")));
        // Nothing can be renamed over a folder.
        fs::create_dir(tmp.path().join("graph.quiddity.picks")).unwrap();
        let picks = Picks::open(&store, "a");
        picks.pick([Choice::qualifier("class")], now());
        assert_eq!(picks.totals(now()).len(), 1);
        assert_eq!(
            fs::read_dir(tmp.path()).unwrap().count(),
            1,
            "nothing is left aside"
        );
    }
}
