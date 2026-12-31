//! Which graph each page is of.
//!
//! The window's page holds a replica of the graph that was shown when it
//! loaded. Switching graphs swaps the shell's session first and the page
//! after, so for a moment the old page can still send edits, and closing the
//! app then makes it send them all (`leaving.rs`). They belong to the graph
//! they were made in, which goes on running in the background (`process.rs`),
//! and not to the one shown now: so a page names itself when it loads the
//! graph, with each push and with each pick, which go to the graph it loaded.

use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::PathBuf;

use tauri::http::HeaderMap;

use crate::process;
use crate::session::{Error, Pick, Session};

/// The directory of the graph each page loaded, by the name the page gave.
/// Pages that have gone stay in it: there is one more for each reload, which
/// is not worth forgetting.
#[derive(Default)]
pub struct Pages(Mutex<HashMap<String, PathBuf>>);

impl Pages {
    /// `page` is loading the graph of `session`.
    pub fn loaded(&self, page: String, session: &Session) {
        self.0.lock().insert(page, session.store().dir().to_owned());
    }

    /// Applies a push of `updates` to the graph its page loaded, given the
    /// session that is shown.
    pub async fn push(
        &self,
        headers: &HeaderMap,
        updates: Vec<u8>,
        shown: &Session,
    ) -> Result<(), Error> {
        let (page, typed) = said_of(headers);
        self.session(page, shown)?.apply(updates, typed).await
    }

    /// Counts what the person picked in the graph `page` loaded, given the
    /// session that is shown.
    pub fn pick(&self, page: &str, pick: Pick, shown: &Session) -> Result<(), Error> {
        self.session(page, shown)?.pick(pick)
    }

    /// The session for the graph `page` loaded, given the one that is shown.
    /// Refused if that graph isn't running, or the page loaded none.
    fn session(&self, page: &str, shown: &Session) -> Result<Session, Error> {
        let pages = self.0.lock();
        let dir = pages.get(page).ok_or(Error::NotItsGraph)?;
        if dir == shown.store().dir() {
            return Ok(shown.clone());
        }
        process::look_for(dir)
            .map(|live| live.session)
            .ok_or(Error::NotItsGraph)
    }
}

/// What the headers of a push say of it: which page it is from, and the blocks
/// it was typed in, if that is all it is.
fn said_of(headers: &HeaderMap) -> (&str, Vec<String>) {
    let header = |name| headers.get(name).and_then(|value| value.to_str().ok());
    let typed =
        header("x-typed").map_or_default(|value| value.split(',').map(str::to_owned).collect());
    (header("x-page").unwrap_or_default(), typed)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use quiddity_core::Graph;
    use quiddity_node::keyring::Keyring;

    use super::*;
    use crate::running::Running;

    async fn open(dir: &Path) -> Session {
        Session::open(dir, Keyring::new(dir.join("keys")))
            .await
            .unwrap()
    }

    #[test]
    fn a_push_says_its_page_and_what_was_typed_in() {
        let mut headers = HeaderMap::new();
        assert_eq!(said_of(&headers), ("", vec![]));
        headers.insert("x-page", "p".parse().unwrap());
        assert_eq!(said_of(&headers), ("p", vec![]));
        headers.insert("x-typed", "1@2,3@4".parse().unwrap());
        assert_eq!(
            said_of(&headers),
            ("p", vec!["1@2".to_owned(), "3@4".to_owned()])
        );
    }

    #[tokio::test]
    async fn a_page_goes_on_with_the_graph_it_loaded() {
        let _alone = process::TESTING.lock().await;
        process::forget();
        let tmp = tempfile::tempdir().unwrap();
        let (old, new) = (
            open(&tmp.path().join("old")).await,
            open(&tmp.path().join("new")).await,
        );
        let dir = |session: &Session| session.store().dir().to_owned();
        let pages = Pages::default();
        pages.loaded("before".to_owned(), &old);
        assert_eq!(dir(&pages.session("before", &old).unwrap()), dir(&old));

        // The shell shows another graph, and the page is still the old one's.
        process::shelve(process::Live {
            session: old.clone(),
            running: Running::default(),
        });
        assert_eq!(dir(&pages.session("before", &new).unwrap()), dir(&old));
        let ui = Graph::from_snapshot(&old.snapshot().await.unwrap()).unwrap();
        let before = ui.version();
        let made = ui.create_entity("Made in the old graph", &[]).unwrap();
        ui.commit();
        let mut headers = HeaderMap::new();
        headers.insert("x-page", "before".parse().unwrap());
        pages
            .push(&headers, ui.updates_since(&before).unwrap(), &new)
            .await
            .unwrap();
        let name = |session: &Session| session.peer().graph().entity_name(made).ok();
        assert_eq!(name(&old).as_deref(), Some("Made in the old graph"));
        assert_eq!(name(&new), None);
        let pick = Pick {
            entity: None,
            qualifiers: vec!["class".to_owned()],
        };
        pages.pick("before", pick, &new).unwrap();
        assert_eq!(old.picked().qualifiers.len(), 1);
        assert!(new.picked().qualifiers.is_empty());
        pages.loaded("after".to_owned(), &new);
        assert_eq!(dir(&pages.session("after", &new).unwrap()), dir(&new));

        // Nothing is given to a graph it wasn't made in.
        process::forget();
        assert!(matches!(
            pages.session("before", &new),
            Err(Error::NotItsGraph)
        ));
        assert!(matches!(
            pages.session("unheard of", &new),
            Err(Error::NotItsGraph)
        ));
    }
}
