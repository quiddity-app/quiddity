//! The lock that keeps a graph to one process at a time.
//!
//! A process that loads the graph, changes it in memory and saves it whole
//! (`serve`, the app, `mcp`, and the commands that write) would lose what
//! another such process saved in between, so only one may do so. The lock is
//! the `owner` row of the graph's own file: who holds it, on which machine,
//! and when that process started.
//!
//! `SQLite` has no way to have a row removed when its connection dies, so a
//! crash leaves the row behind. It is not trusted for its own sake: whoever
//! finds it asks whether the process it names is still there, and takes the
//! lock over if not. A process ID alone would be wrong after the system reuses
//! it, so the row also records when the process began, and a process that
//! began at another time is not the one that wrote the row. A row written on
//! another machine can't be checked, so it is believed until [`Store::unlock`]
//! says otherwise.

use std::fmt;

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

use crate::StoreError;
use crate::store::Store;

/// The process holding a graph's lock, as its row records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owner {
    pub pid: u32,
    /// The machine it is on. Process IDs mean nothing on another one.
    pub host: String,
    /// When the process began, in seconds since the epoch.
    pub started: u64,
}

impl fmt::Display for Owner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "process {} on {}", self.pid, self.host)
    }
}

/// What can be told about the process a row names.
#[derive(Debug, PartialEq)]
enum Presence {
    /// It is there, and began when the row says.
    Running,
    /// There is no such process, or one that began at another time.
    Gone,
    /// It is on another machine.
    Elsewhere,
}

impl Owner {
    /// The calling process.
    fn this() -> Result<Self, StoreError> {
        let pid = std::process::id();
        // A row with no start time would be taken for a reused process ID.
        let started = began(pid).ok_or_else(|| {
            std::io::Error::other(
                "this process's start time can't be read, so it can't hold a lock",
            )
        })?;
        Ok(Self {
            pid,
            host: host(),
            started,
        })
    }

    fn presence(&self) -> Presence {
        if self.host != host() {
            return Presence::Elsewhere;
        }
        match began(self.pid) {
            Some(started) if started == self.started => Presence::Running,
            _ => Presence::Gone,
        }
    }
}

fn host() -> String {
    System::host_name().unwrap_or_default()
}

/// When process `pid` began, if it is there.
fn began(pid: u32) -> Option<u64> {
    let pid = Pid::from_u32(pid);
    let mut system = System::new().ok()?;
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[pid]),
        true,
        ProcessRefreshKind::nothing(),
    );
    system.process(pid).map(sysinfo::Process::start_time)
}

/// The lock on a graph, held until this is dropped. A process that is killed
/// drops nothing, which is what [`Owner`] having a start time is for.
#[derive(Debug)]
pub struct Lock {
    store: Store,
    token: [u8; 16],
}

impl Drop for Lock {
    fn drop(&mut self) {
        // Only a row that is still ours: another process may have taken over
        // from this one if it was thought gone. Failing to release leaves a
        // row that the next process finds stale.
        if let Ok(db) = self.store.connection() {
            db.execute(
                "DELETE FROM owner WHERE id = 1 AND token = ?1",
                params![self.token.as_slice()],
            )
            .ok();
        }
    }
}

impl Store {
    /// Takes the graph's lock for this process, or says who has it. A lock
    /// whose process has gone is taken over.
    pub fn lock(&self) -> Result<Lock, StoreError> {
        let mut db = self.connection()?;
        // Immediate, so that two processes looking at a stale row together
        // don't both decide it is theirs: the second waits, and then sees the
        // first's row.
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(held) = read(&tx)?
            && held.presence() != Presence::Gone
        {
            return Err(StoreError::InUse(self.file(), held));
        }
        let mine = Owner::this()?;
        let mut token = [0; 16];
        getrandom::fill(&mut token).map_err(|e| std::io::Error::other(e.to_string()))?;
        tx.execute(
            "INSERT OR REPLACE INTO owner (id, pid, host, started, token) VALUES (1, ?1, ?2, ?3, ?4)",
            params![
                mine.pid,
                mine.host,
                i64::try_from(mine.started).unwrap_or_default(),
                token.as_slice()
            ],
        )?;
        tx.commit()?;
        Ok(Lock {
            store: self.clone(),
            token,
        })
    }

    /// Who holds the graph's lock, if anyone does, whether or not they are
    /// still there. Takes nothing.
    pub fn owner(&self) -> Result<Option<Owner>, StoreError> {
        read(&self.connection()?)
    }

    /// Clears a lock left by a process on another machine, which can't be
    /// told to have gone. Returns who held it. Refuses a process on this
    /// machine that is still running: stop that one instead.
    pub fn unlock(&self) -> Result<Option<Owner>, StoreError> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let held = read(&tx)?;
        if let Some(held) = &held {
            if held.presence() == Presence::Running {
                return Err(StoreError::InUse(self.file(), held.clone()));
            }
            tx.execute("DELETE FROM owner WHERE id = 1", [])?;
        }
        tx.commit()?;
        Ok(held)
    }
}

fn read(db: &rusqlite::Connection) -> Result<Option<Owner>, StoreError> {
    Ok(db
        .query_row(
            "SELECT pid, host, started FROM owner WHERE id = 1",
            [],
            |r| {
                Ok(Owner {
                    pid: r.get(0)?,
                    host: r.get(1)?,
                    started: u64::try_from(r.get::<_, i64>(2)?).unwrap_or_default(),
                })
            },
        )
        .optional()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keyring::Keyring;

    fn store(dir: &std::path::Path) -> Store {
        Store::new(dir, Keyring::new(dir.join("keys")))
    }

    /// Writes `owner` as the row, as a process that has since died would have.
    fn leave(store: &Store, owner: &Owner) {
        store
            .connection()
            .unwrap()
            .execute(
                "INSERT OR REPLACE INTO owner (id, pid, host, started, token) VALUES (1, ?1, ?2, ?3, zeroblob(16))",
                params![owner.pid, owner.host, i64::try_from(owner.started).unwrap()],
            )
            .unwrap();
    }

    /// The row says which machine it was written on, as the system does.
    #[test]
    fn the_row_names_this_machine() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store(tmp.path());
        let _held = store.lock().unwrap();
        let named = System::host_name().unwrap_or_default();
        assert!(!named.is_empty());
        assert_eq!(store.owner().unwrap().unwrap().host, named);
    }

    #[test]
    fn a_second_holder_is_refused_until_the_first_lets_go() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store(tmp.path());
        let first = store.lock().unwrap();
        let Err(StoreError::InUse(_, owner)) = store.lock() else {
            panic!("a second lock was given");
        };
        assert_eq!(owner, Owner::this().unwrap());
        assert_eq!(store.owner().unwrap(), Some(Owner::this().unwrap()));
        drop(first);
        assert_eq!(store.owner().unwrap(), None);
        drop(store.lock().unwrap());
    }

    #[test]
    fn a_process_that_has_gone_loses_the_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store(tmp.path());
        let me = Owner::this().unwrap();
        // The same process ID, started at another time: reused.
        leave(
            &store,
            &Owner {
                started: me.started + 1,
                ..me.clone()
            },
        );
        drop(store.lock().unwrap());
        // A process ID nothing has.
        leave(
            &store,
            &Owner {
                pid: u32::MAX - 1,
                ..me
            },
        );
        drop(store.lock().unwrap());
    }

    #[test]
    fn a_process_on_another_machine_is_believed_until_told_otherwise() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store(tmp.path());
        let away = Owner {
            pid: 1,
            host: format!("not-{}", host()),
            started: 1,
        };
        leave(&store, &away);
        assert!(matches!(store.lock(), Err(StoreError::InUse(..))));
        assert_eq!(store.unlock().unwrap(), Some(away));
        drop(store.lock().unwrap());
    }

    #[test]
    fn a_running_process_can_not_be_unlocked() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store(tmp.path());
        let _held = store.lock().unwrap();
        assert!(matches!(store.unlock(), Err(StoreError::InUse(..))));
        assert_eq!(store.owner().unwrap(), Some(Owner::this().unwrap()));
    }

    #[test]
    fn a_lock_taken_over_is_not_released_by_the_one_that_lost_it() {
        let tmp = tempfile::tempdir().unwrap();
        let store = store(tmp.path());
        let lost = store.lock().unwrap();
        // Something else decides the row is stale and replaces it.
        store.unlock().unwrap_err();
        store
            .connection()
            .unwrap()
            .execute("UPDATE owner SET token = zeroblob(16)", [])
            .unwrap();
        drop(lost);
        assert!(store.owner().unwrap().is_some());
    }
}
