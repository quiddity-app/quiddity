//! What removing a graph needs of the graphs that are open: another to show
//! if it is the one shown, and letting go of it. The files are the library's
//! to move (`Library::remove`).
//!
//! It knows nothing about Tauri, like `session.rs`, so it is tested on its own.

use quiddity_node::keyring::Keyring;
use tracing::warn;

use crate::library::Library;
use crate::process::{self, Live};
use crate::session::{Error, Session};

/// A graph to show in place of one being removed.
pub enum Another {
    /// One that has been running in the background, taken to be shown.
    Kept(Live),
    /// One that wasn't running, opened for this.
    Opened(Session),
}

/// The first graph other than `name` that can be shown, with its name: one
/// that is running, or else one that opens. A directory with no graph in it is
/// passed over, so that removing a graph never makes one. The caller holds
/// `process::opening`.
pub async fn another(
    library: &Library,
    name: &str,
    keys: &Keyring,
) -> Result<(String, Another), Error> {
    let others = library.others(name)?;
    for other in &others {
        if let Some(live) = process::unshelve(&library.dir(other)) {
            return Ok((other.clone(), Another::Kept(live)));
        }
    }
    let mut failure = Error::LastGraph;
    for other in others {
        match Session::find(&library.dir(&other), keys.clone()).await {
            Ok(Some(session)) => return Ok((other, Another::Opened(session))),
            Ok(None) => {}
            Err(e) => {
                warn!(error = %e, graph = other, "couldn't open a graph to show");
                failure = e;
            }
        }
    }
    Err(failure)
}

/// Takes a graph that is no longer kept off the network, saves it and lets go
/// of its files.
pub async fn close(live: Live) {
    live.running.stop().await;
    if let Err(e) = live.session.save().await {
        warn!(error = %e, "couldn't save the graph being removed");
    }
    live.session.close().await;
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::running::Running;

    #[tokio::test]
    async fn another_graph_is_one_that_is_running_or_one_that_opens() {
        let _alone = process::TESTING.lock().await;
        process::forget();
        let root = tempfile::tempdir().unwrap();
        let library = Library::new(root.path().join("data"), None);
        let keys = Keyring::new(root.path().join("config"));
        // No graph in the first, and the second is damaged.
        fs::create_dir_all(library.dir("A")).unwrap();
        fs::create_dir_all(library.dir("B")).unwrap();
        fs::write(library.dir("B").join("graph.quiddity"), "not a graph").unwrap();
        fs::create_dir_all(library.dir("Gone")).unwrap();
        assert!(another(&library, "Gone", &keys).await.is_err());
        assert!(
            !library.dir("A").join("graph.quiddity").exists(),
            "none was made"
        );

        Session::create(&library.dir("C"), keys.clone(), false)
            .await
            .unwrap();
        let (name, found) = another(&library, "Gone", &keys).await.unwrap();
        assert_eq!(name, "C");
        assert!(matches!(found, Another::Opened(_)));
        drop(found);

        let session = Session::create(&library.dir("D"), keys.clone(), false)
            .await
            .unwrap();
        process::shelve(Live {
            session,
            running: Running::default(),
        });
        let (name, found) = another(&library, "Gone", &keys).await.unwrap();
        assert_eq!(name, "D", "one that is running is preferred");
        assert!(matches!(found, Another::Kept(_)));
        process::forget();
    }

    #[tokio::test]
    async fn a_closed_graph_can_be_moved_and_opened_again_where_it_is_put() {
        let root = tempfile::tempdir().unwrap();
        let keys = Keyring::new(root.path().join("config"));
        let (old, new) = (root.path().join("old"), root.path().join("new"));
        let session = Session::create(&old, keys.clone(), false).await.unwrap();
        session.keep_blobs().unwrap();
        let blob = session.put_blob(b"kept".to_vec()).await.unwrap();
        session
            .peer()
            .graph()
            .create_block(None, None, "typed")
            .unwrap();
        close(Live {
            session,
            running: Running::default(),
        })
        .await;
        fs::rename(old, &new).unwrap();
        let session = Session::open(&new, keys).await.unwrap();
        session.keep_blobs().unwrap();
        assert_eq!(session.peer().graph().blocks().len(), 1);
        assert_eq!(session.blob(&blob).await.unwrap(), b"kept");
    }
}
