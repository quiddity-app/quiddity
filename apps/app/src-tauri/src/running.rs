//! What a session has running, so that switching graphs can stop it all.

use std::sync::{Arc, Mutex, MutexGuard};

use iroh::Endpoint;
use tauri::async_runtime::JoinHandle;
use tokio::sync::oneshot;

/// What a session has running: the UI's subscriptions hold the session, and
/// the network holds the graph's files and its endpoint, so a graph opened
/// again later would find them taken. Cloning shares it, which is how the
/// process can hold it beyond the window that started it (`process.rs`).
#[derive(Clone, Default)]
pub struct Running(Arc<Mutex<Tasks>>);

#[derive(Default)]
pub struct Tasks {
    /// Tells the network task to close its endpoint.
    pub stop: Option<oneshot::Sender<()>>,
    pub network: Option<JoinHandle<()>>,
    /// What the UI hears from other devices, and how this device stands. Each
    /// is the page's own, so a new page's replaces the last's: see `replace`.
    pub updates: Option<JoinHandle<()>>,
    pub status: Option<JoinHandle<()>>,
    /// What the UI hears of what has been picked: the page's own, as those are.
    pub picked: Option<JoinHandle<()>>,
    /// The network's endpoint while it is up, for `network_changed`. Shared
    /// with the network task, which fills it and empties it, so that a graph
    /// switched away from leaves nothing behind to be told.
    pub endpoint: Arc<Mutex<Option<Endpoint>>>,
}

impl Running {
    pub fn tasks(&self) -> MutexGuard<'_, Tasks> {
        self.0.lock().expect("running lock poisoned")
    }

    /// Takes the network out of this, to go on running without it, and stops
    /// what belonged to the page: its subscriptions. The result holds what keeps
    /// the graph in step with other devices, and is stopped as any is, by
    /// `stop`. What runs only beside the graph shown is stopped before this
    /// (`companions.rs`).
    ///
    /// For a graph that the window has stopped showing: it is kept running so
    /// that its changes go on being sent and received.
    pub fn shelve(&self) -> Running {
        let mut tasks = self.tasks();
        for task in [
            tasks.updates.take(),
            tasks.status.take(),
            tasks.picked.take(),
        ]
        .into_iter()
        .flatten()
        {
            task.abort();
        }
        Running(Arc::new(Mutex::new(Tasks {
            stop: tasks.stop.take(),
            network: tasks.network.take(),
            // The network task fills and empties this one, so it moves as it is.
            endpoint: std::mem::take(&mut tasks.endpoint),
            ..Tasks::default()
        })))
    }

    /// Takes over the network that [`Running::shelve`] took out, for the graph
    /// to be shown again.
    pub fn adopt(&self, other: &Running) {
        let mut kept = std::mem::take(&mut *other.tasks());
        let mut tasks = self.tasks();
        tasks.stop = kept.stop.take();
        tasks.network = kept.network.take();
        tasks.endpoint = kept.endpoint;
    }

    /// Stops the session's tasks, and waits for the network to close.
    pub async fn stop(&self) {
        let tasks = std::mem::take(&mut *self.tasks());
        for task in [&tasks.updates, &tasks.status, &tasks.picked]
            .into_iter()
            .flatten()
        {
            task.abort();
        }
        close(tasks.stop, tasks.network).await;
    }

    /// Takes the graph off the network, and waits for that to be done. The
    /// page still hears how the graph stands.
    pub async fn stop_network(&self) {
        let (stop, network) = {
            let mut tasks = self.tasks();
            (tasks.stop.take(), tasks.network.take())
        };
        close(stop, network).await;
    }
}

async fn close(stop: Option<oneshot::Sender<()>>, network: Option<JoinHandle<()>>) {
    if let Some(stop) = stop {
        // A network that has already ended has nothing to stop.
        let _ = stop.send(());
    }
    if let Some(network) = network {
        drop(network.await);
    }
}

/// Puts `task` in `slot` and stops what was there.
///
/// A page that reloads leaves its subscriptions behind: Tauri's `Channel::send`
/// goes on succeeding for a callback the page no longer has (the console says
/// `Couldn't find callback id`), so a task can't tell that its page has gone.
/// A dead page's task that went on would take what other devices changed, count
/// it as delivered, and leave the live page's task nothing to send.
pub fn replace(slot: &mut Option<JoinHandle<()>>, task: JoinHandle<()>) {
    if let Some(old) = slot.replace(task) {
        old.abort();
    }
}

/// Stops `task`, and waits until it has stopped.
pub async fn stop(task: Option<JoinHandle<()>>) {
    if let Some(task) = task {
        task.abort();
        // Cancelled, as it was asked to be, or it had ended.
        drop(task.await);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::sync::oneshot::error::TryRecvError;
    use tokio::time::timeout;

    use super::*;

    /// A task that never ends, and a signal that fires when it is dropped.
    fn forever() -> (JoinHandle<()>, oneshot::Receiver<()>) {
        let (guard, dropped) = oneshot::channel::<()>();
        let task = tauri::async_runtime::spawn(async move {
            let _guard = guard;
            std::future::pending::<()>().await;
        });
        (task, dropped)
    }

    /// Shelving takes the network out and stops the page's subscriptions;
    /// adopting puts the network back, and stopping that stops it.
    #[tokio::test]
    async fn a_network_is_taken_out_to_run_on_and_put_back() {
        let running = Running::default();
        let (network, network_dropped) = forever();
        let (stop, mut stopped) = oneshot::channel();
        let (updates, updates_dropped) = forever();
        let (status, status_dropped) = forever();
        {
            let mut tasks = running.tasks();
            tasks.network = Some(network);
            tasks.stop = Some(stop);
            tasks.updates = Some(updates);
            tasks.status = Some(status);
        }
        let slot = Arc::clone(&running.tasks().endpoint);

        let kept = running.shelve();
        for dropped in [updates_dropped, status_dropped] {
            assert!(
                timeout(Duration::from_secs(5), dropped).await.is_ok(),
                "the page's subscription still runs"
            );
        }
        {
            let left = running.tasks();
            assert!(left.network.is_none() && left.stop.is_none());
            assert!(!Arc::ptr_eq(&left.endpoint, &slot), "a fresh slot is left");
        }
        {
            let tasks = kept.tasks();
            assert!(tasks.network.is_some() && tasks.stop.is_some());
            assert!(Arc::ptr_eq(&tasks.endpoint, &slot), "the network's slot");
            assert!(tasks.updates.is_none() && tasks.status.is_none());
        }
        assert!(stopped.try_recv().is_err(), "the network goes on");

        // Shown again: what was kept is the running one's, and the kept is empty.
        let again = Running::default();
        again.adopt(&kept);
        assert!(kept.tasks().network.is_none());
        assert!(Arc::ptr_eq(&again.tasks().endpoint, &slot));
        // A network task that ends when told to, as the real one does.
        let ends = tauri::async_runtime::spawn(async move {
            let _ = stopped.await;
            drop(network_dropped);
        });
        again.tasks().network = Some(ends);
        again.stop().await;
        assert!(again.tasks().stop.is_none());
    }

    /// The page still hears how the graph stands while it is off the network.
    #[tokio::test]
    async fn only_the_network_is_stopped_for_a_graph_that_stays_shown() {
        let running = Running::default();
        let (status, mut status_dropped) = forever();
        let (stop, stopped) = oneshot::channel();
        let (ending, mut ended) = oneshot::channel::<()>();
        running.tasks().status = Some(status);
        running.tasks().stop = Some(stop);
        running.tasks().network = Some(tauri::async_runtime::spawn(async move {
            let _ending = ending;
            let _ = stopped.await;
        }));
        running.stop_network().await;
        assert_eq!(ended.try_recv(), Err(TryRecvError::Closed));
        assert_eq!(status_dropped.try_recv(), Err(TryRecvError::Empty));
        // One that is off the network already has nothing to stop.
        running.stop_network().await;
    }

    #[tokio::test]
    async fn a_new_subscription_stops_the_one_before() {
        let mut slot = None;
        let (old, old_dropped) = forever();
        replace(&mut slot, old);
        let (new, mut new_dropped) = forever();
        replace(&mut slot, new);
        assert!(
            timeout(Duration::from_secs(5), old_dropped).await.is_ok(),
            "the old subscription still runs"
        );
        assert!(new_dropped.try_recv().is_err(), "the new one was stopped");
        assert!(slot.is_some());
    }

    /// It has ended by the time stopping it returns, not merely been told to.
    #[tokio::test]
    async fn a_stopped_task_has_ended() {
        let (task, mut dropped) = forever();
        assert_eq!(dropped.try_recv(), Err(TryRecvError::Empty));
        stop(Some(task)).await;
        assert_eq!(dropped.try_recv(), Err(TryRecvError::Closed));
        stop(None).await;
    }
}
