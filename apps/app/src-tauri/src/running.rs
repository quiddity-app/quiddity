//! What a session has running, so that switching graphs can stop it all.

use std::sync::{Arc, Mutex, MutexGuard};

use iroh::Endpoint;
use tauri::async_runtime::JoinHandle;
use tokio::sync::oneshot;

use crate::mcp_server;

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
    /// The network's endpoint while it is up, for `network_changed`. Shared
    /// with the network task, which fills it and empties it, so that a graph
    /// switched away from leaves nothing behind to be told.
    pub endpoint: Arc<Mutex<Option<Endpoint>>>,
    /// The MCP server, if the settings turned one on, and where it stands.
    pub mcp: Option<mcp_server::Task>,
    pub mcp_status: mcp_server::Status,
}

impl Running {
    pub fn tasks(&self) -> MutexGuard<'_, Tasks> {
        self.0.lock().expect("running lock poisoned")
    }

    /// Stops the MCP server, and waits for what it was doing to finish. Before
    /// a graph is saved to be left, so that nothing is written after it.
    pub async fn stop_mcp(&self) {
        let task = {
            let mut tasks = self.tasks();
            tasks.mcp_status = mcp_server::Status::Off;
            tasks.mcp.take()
        };
        if let Some(task) = task {
            task.stop().await;
        }
    }

    /// Stops the session's tasks, and waits for the network to close.
    pub async fn stop(&self) {
        self.stop_mcp().await;
        let tasks = std::mem::take(&mut *self.tasks());
        for task in [&tasks.updates, &tasks.status].into_iter().flatten() {
            task.abort();
        }
        if let Some(stop) = tasks.stop {
            // A network that has already ended has nothing to stop.
            let _ = stop.send(());
        }
        if let Some(network) = tasks.network {
            drop(network.await);
        }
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

#[cfg(test)]
mod tests {
    use std::time::Duration;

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
}
