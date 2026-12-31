//! Starting again from another device's graph, for a device that is behind the
//! history the others have kept, without losing what it changed meanwhile. See
//! [Compaction](../../docs/Compaction.md).

use std::borrow::Borrow;
use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use iroh::{Endpoint, EndpointAddr};
use quiddity_core::files::export_dir;
use quiddity_core::{Graph, Rejoined};
use quiddity_offload::offload;
use tracing::info;

use crate::store::Store;
use crate::{Allowed, Peer, StoreError};

/// How long the other device may be quiet before it is taken to have sent all
/// it has.
const QUIET: Duration = Duration::from_secs(2);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Sync(#[from] crate::Error),
    #[error(transparent)]
    Graph(#[from] quiddity_core::Error),
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// Replaces the graph in `store`, which is `stranded`, with the one the device
/// at `from` holds and what `stranded` changed that the others never received.
///
/// `stranded` is written to `copy` as Markdown first, a directory that must be
/// new or empty: some edits have nowhere to go in the others' graph, such as
/// text typed into a block they have deleted. If anything fails before the
/// store is written, the graph is as it was.
///
/// Returns the store that has the result, to load it from. `store` and its
/// clones save nothing more ([`StoreError::Replaced`]). Nothing should be
/// editing `stranded` meanwhile: an edit made after this reads it is lost.
pub async fn rejoin<G>(
    store: &Store,
    stranded: &G,
    endpoint: &Endpoint,
    from: EndpointAddr,
    copy: &Path,
) -> Result<(Store, Rejoined), Error>
where
    G: Borrow<Graph> + Clone + Send + Sync + 'static,
{
    // As this device, which the other lists, but with nothing: so it is sent a
    // snapshot, as a device that is joining is.
    let fresh = Peer::new(
        Graph::blank(),
        Allowed::Only(HashSet::from([from.id])),
        endpoint.id().to_string(),
    );
    fresh.connect(endpoint, from, Some(QUIET)).await?;
    let done = {
        let (fresh, stranded) = (fresh.clone(), stranded.clone());
        offload(move || fresh.graph().rejoin(stranded.borrow())).await?
    };
    // As commits of this device's, before anything else can be recorded.
    fresh.record_history(Vec::new()).await?;
    {
        let (stranded, copy) = (stranded.clone(), copy.to_owned());
        // Mostly writing files, so on a blocking thread.
        match tokio::task::spawn_blocking(move || export_dir(stranded.borrow(), &copy)).await {
            Ok(written) => written?,
            Err(e) => std::panic::resume_unwind(e.into_panic()),
        };
    }
    let store = {
        let (store, fresh) = (store.clone(), fresh.clone());
        // On a blocking thread, as a save is.
        match tokio::task::spawn_blocking(move || store.replace(fresh.graph())).await {
            Ok(replaced) => replaced?,
            Err(e) => std::panic::resume_unwind(e.into_panic()),
        }
    };
    info!(
        made = done.rebased.renamed.len(),
        merged = done.rebased.merged.len(),
        unplaced = done.rebased.unplaced.len(),
        "started again from another device's graph"
    );
    Ok((store, done))
}
