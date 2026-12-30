//! A Quiddity graph replica for the browser.
//!
//! The UI holds its own copy of the graph, so a typed character never waits on the shell.
//! It loads a snapshot, answers every query from it, applies edits to it, and
//! sends the shell the updates those edits make. This wraps
//! [`quiddity_view::View`] for JavaScript: queries return plain objects, ids
//! are strings and offsets are UTF-16 code units, which is what JavaScript and
//! `CodeMirror` count in.

use jiff::Timestamp;
use quiddity_core::{DeviceId, Graph, Version};
use quiddity_view::{Error, Picked, View};
use serde::Serialize;
use wasm_bindgen::prelude::*;

/// Converts to a plain JavaScript value: objects rather than `Map`s, and `null`
/// for a missing value (rather than `undefined`) to match the TypeScript types.
fn js<T: Serialize>(value: &T) -> Result<JsValue, JsError> {
    let serializer = serde_wasm_bindgen::Serializer::new()
        .serialize_maps_as_objects(true)
        .serialize_missing_as_null(true);
    Ok(value.serialize(&serializer)?)
}

fn date(text: &str) -> Result<jiff::civil::Date, Error> {
    text.parse().map_err(|_| Error::NotADate(text.to_owned()))
}

#[wasm_bindgen]
#[derive(Debug)]
pub struct Replica {
    view: View,
}

/// The version that has everything either has seen.
#[wasm_bindgen(js_name = mergeVersions)]
pub fn merge_versions(a: &[u8], b: &[u8]) -> Result<Vec<u8>, JsError> {
    let mut a = Version::decode(a).map_err(Error::from)?;
    a.merge(&Version::decode(b).map_err(Error::from)?);
    Ok(a.encode())
}

/// Whether `version` has everything `other` does. Versions are compared with
/// this and never byte for byte: the same version can be written in more than
/// one order.
#[wasm_bindgen(js_name = versionCovers)]
pub fn version_covers(version: &[u8], other: &[u8]) -> Result<bool, JsError> {
    let version = Version::decode(version).map_err(Error::from)?;
    Ok(version.includes(&Version::decode(other).map_err(Error::from)?))
}

/// A device's ID as it is shown to a person, from the form a graph lists it
/// in. Text that isn't an ID is given back as it is.
#[wasm_bindgen(js_name = writtenDevice)]
#[must_use]
pub fn written_device(id: &str) -> String {
    DeviceId::written(id)
}

/// Reads a device's ID as a person gives it, and gives the form a graph lists
/// it in. Fails if it isn't one, or was mistyped, and says which.
#[wasm_bindgen(js_name = readDevice)]
pub fn read_device(text: &str) -> Result<String, JsError> {
    Ok(DeviceId::parse(text.trim())?.to_bare())
}

#[wasm_bindgen]
impl Replica {
    /// A replica of the graph in `snapshot`.
    #[wasm_bindgen(constructor)]
    pub fn new(snapshot: &[u8]) -> Result<Replica, JsError> {
        console_error_panic_hook::set_once();
        let view = View::new(Graph::from_snapshot(snapshot).map_err(Error::from)?)?;
        view.graph().enable_undo();
        Ok(Self { view })
    }

    /// A replica of a new, empty graph. For development outside the app.
    pub fn empty() -> Result<Replica, JsError> {
        console_error_panic_hook::set_once();
        let view = View::new(Graph::new())?;
        view.graph().enable_undo();
        Ok(Self { view })
    }

    /// A replica that has joined no graph: nothing is in it, and nothing
    /// should be made in it until something is. For trying the app's start
    /// before it has joined another device, outside the app.
    pub fn blank() -> Result<Replica, JsError> {
        console_error_panic_hook::set_once();
        let view = View::new(Graph::blank())?;
        view.graph().enable_undo();
        Ok(Self { view })
    }

    /// Whether this replica has joined no graph yet.
    #[wasm_bindgen(js_name = isBlank)]
    pub fn is_blank(&self) -> bool {
        self.view.is_blank()
    }

    /// Which graph this is, as text (`qgi_…`), for what is kept about one graph
    /// outside it. Undefined in a graph from before graphs had IDs, and in a
    /// replica that has joined none.
    #[wasm_bindgen(js_name = graphId)]
    pub fn graph_id(&self) -> Option<String> {
        self.view.graph().graph_id().map(|id| id.to_string())
    }

    /// The whole graph, to start another replica from.
    pub fn snapshot(&self) -> Result<Vec<u8>, JsError> {
        Ok(self.view.graph().snapshot().map_err(Error::from)?)
    }

    /// What this replica has seen, to pass to `exportUpdates` later.
    pub fn version(&self) -> Vec<u8> {
        self.view.graph().version().encode()
    }

    /// The edits made since `since` (or all of them), for another replica.
    #[wasm_bindgen(js_name = exportUpdates)]
    pub fn export_updates(&self, since: Option<Vec<u8>>) -> Result<Vec<u8>, JsError> {
        let since = match since {
            Some(bytes) => Version::decode(&bytes).map_err(Error::from)?,
            None => Version::default(),
        };
        Ok(self
            .view
            .graph()
            .updates_since(&since)
            .map_err(Error::from)?)
    }

    /// Applies updates or a snapshot from another replica, and says what they
    /// brought (a version), so a caller that must not send them back knows
    /// where to send from.
    #[wasm_bindgen(js_name = import)]
    pub fn import(&self, bytes: &[u8]) -> Result<Vec<u8>, JsError> {
        let before = self.view.graph().version();
        self.view.graph().import(bytes).map_err(Error::from)?;
        self.view.imported(&before);
        Ok(Graph::version_of_updates(bytes)
            .map_err(Error::from)?
            .encode())
    }

    pub fn entities(&self) -> Result<JsValue, JsError> {
        js(&self.view.entities()?)
    }

    /// Entities whose titles match `query`, best first.
    #[wasm_bindgen(js_name = searchTitles)]
    pub fn search_titles(&self, query: &str, limit: usize) -> Result<JsValue, JsError> {
        js(&self.view.search_titles(query, limit)?)
    }

    /// Blocks whose text matches `query`, best first.
    #[wasm_bindgen(js_name = searchText)]
    pub fn search_text(&self, query: &str, limit: usize) -> Result<JsValue, JsError> {
        js(&self.view.search_text(query, limit)?)
    }

    /// Every entity with its tags, word count and incoming links, for listing.
    pub fn summaries(&self) -> Result<JsValue, JsError> {
        js(&self.view.summaries()?)
    }

    /// Every entity and the links between them, for drawing as a graph.
    pub fn connections(&self) -> Result<JsValue, JsError> {
        js(&self.view.connections()?)
    }

    /// Numbers about the graph, and each virtual entity's incoming links.
    pub fn stats(&self) -> Result<JsValue, JsError> {
        js(&self.view.stats()?)
    }

    /// Checks what is derived from the graph against it, and what is written
    /// against its schemas. Reads the whole graph again.
    pub fn check(&self) -> Result<JsValue, JsError> {
        js(&self.view.check()?)
    }

    /// What the retained history says happened, by node and by entity.
    pub fn audit(&self) -> Result<JsValue, JsError> {
        js(&self.view.audit()?)
    }

    /// What the retained history says about one entity, every change of it.
    #[wasm_bindgen(js_name = entityAudit)]
    pub fn entity_audit(&self, id: &str) -> Result<JsValue, JsError> {
        js(&self.view.entity_audit(id)?)
    }

    /// What one retained change did, block by block, or only what it did in the
    /// entity `only`.
    #[wasm_bindgen(js_name = changeContents)]
    pub fn change_contents(
        &self,
        node: &str,
        counter: i32,
        ops: usize,
        only: Option<String>,
    ) -> Result<JsValue, JsError> {
        js(&self
            .view
            .change_contents(node, counter, ops, only.as_deref())?)
    }

    /// The devices the graph lists, most recently seen first.
    pub fn devices(&self) -> Result<JsValue, JsError> {
        js(&self.view.devices())
    }

    /// Lists a device as one that has stored nothing, seen at `seen_ms`
    /// (milliseconds since the epoch), unless it is listed already.
    #[wasm_bindgen(js_name = listDevice)]
    #[allow(
        clippy::cast_possible_truncation,
        reason = "a JavaScript date is a whole number of milliseconds well within i64"
    )]
    pub fn list_device(&self, id: &str, seen_ms: f64) -> Result<(), JsError> {
        let seen = Timestamp::from_millisecond(seen_ms as i64)
            .map_err(|e| JsError::new(&e.to_string()))?;
        Ok(self.view.list_device(id, seen)?)
    }

    /// Names a listed device, or clears its name if `name` is blank. False if
    /// the device isn't listed.
    #[wasm_bindgen(js_name = nameDevice)]
    pub fn name_device(&self, id: &str, name: &str) -> Result<bool, JsError> {
        Ok(self.view.name_device(id, name)?)
    }

    /// Takes a device out of the list. False if it wasn't listed.
    #[wasm_bindgen(js_name = removeDevice)]
    pub fn remove_device(&self, id: &str) -> Result<bool, JsError> {
        Ok(self.view.remove_device(id)?)
    }

    pub fn favourites(&self) -> Result<JsValue, JsError> {
        js(&self.view.favourites()?)
    }

    /// Where the UI opens, from the graph's settings.
    pub fn start(&self) -> Result<JsValue, JsError> {
        js(&self.view.start()?)
    }

    /// Journal pages from `today` (`YYYY-MM-DD`) back, newest first.
    pub fn journals(&self, today: &str) -> Result<JsValue, JsError> {
        js(&self.view.journals(date(today)?)?)
    }

    /// The journal page for `day` (`YYYY-MM-DD`), created if there isn't one.
    #[wasm_bindgen(js_name = ensureJournal)]
    pub fn ensure_journal(&self, day: &str) -> Result<JsValue, JsError> {
        js(&self.view.ensure_journal(date(day)?)?)
    }

    /// The days with a journal that has something written in it, oldest first.
    #[wasm_bindgen(js_name = journalDays)]
    pub fn journal_days(&self) -> Result<JsValue, JsError> {
        js(&self.view.journal_days()?)
    }

    /// The other ways a journal's day may be written in a link, as formats
    /// like the journal title's: a setting of the graph.
    #[wasm_bindgen(js_name = journalAliases)]
    pub fn journal_aliases(&self) -> Vec<String> {
        self.view.journal_aliases()
    }

    /// Sets them.
    #[wasm_bindgen(js_name = setJournalAliases)]
    pub fn set_journal_aliases(&self, formats: Vec<String>) -> Result<(), JsError> {
        Ok(self.view.set_journal_aliases(formats)?)
    }

    /// The day `id` is the journal of, or null.
    #[wasm_bindgen(js_name = journalDay)]
    pub fn journal_day(&self, id: &str) -> Result<JsValue, JsError> {
        js(&self.view.journal_day(id)?)
    }

    pub fn entity(&self, id: &str) -> Result<JsValue, JsError> {
        js(&self.view.entity(id)?)
    }

    pub fn references(&self, id: &str) -> Result<JsValue, JsError> {
        js(&self.view.references(id)?)
    }

    /// The property keys to offer for what has been typed in a properties block.
    #[wasm_bindgen(js_name = propertyKeys)]
    pub fn property_keys(&self, query: &str, limit: usize) -> Result<JsValue, JsError> {
        js(&self.view.property_keys(query, limit)?)
    }

    /// Whether `key` holds references, so its values are completed with pages.
    #[wasm_bindgen(js_name = propertyTakesRefs)]
    pub fn property_takes_refs(&self, key: &str) -> Result<bool, JsError> {
        Ok(self.view.property_takes_refs(key)?)
    }

    /// The values already given to `key`, to offer for what is typed after it.
    #[wasm_bindgen(js_name = propertyValues)]
    pub fn property_values(
        &self,
        key: &str,
        query: &str,
        limit: usize,
    ) -> Result<JsValue, JsError> {
        js(&self.view.property_values(key, query, limit)?)
    }

    /// Who has the property the entity defines, grouped by entity.
    pub fn uses(&self, id: &str) -> Result<JsValue, JsError> {
        js(&self.view.uses(id)?)
    }

    #[wasm_bindgen(js_name = unlinkedReferences)]
    pub fn unlinked_references(&self, id: &str) -> Result<JsValue, JsError> {
        js(&self.view.unlinked_references(id)?)
    }

    /// Deletes an entity's first block if it is empty, as the offer of a
    /// properties block that nothing was typed in. Returns whether it went.
    #[wasm_bindgen(js_name = dropEmptyFirstBlock)]
    pub fn drop_empty_first_block(&self, id: &str) -> Result<bool, JsError> {
        Ok(self.view.drop_empty_first_block(id)?)
    }

    /// Ends a burst of typing, so the next typing is a new undo step. Call
    /// when typing pauses.
    #[wasm_bindgen(js_name = endTyping)]
    pub fn end_typing(&self) {
        self.view.end_typing();
    }

    /// Undoes this replica's latest step. False if there is none.
    pub fn undo(&self) -> Result<bool, JsError> {
        Ok(self.view.undo()?)
    }

    pub fn redo(&self) -> Result<bool, JsError> {
        Ok(self.view.redo()?)
    }

    /// The entities something in has changed since `before` (a `version`), as
    /// a list of `EntityRef`, leaving out those that have gone.
    #[wasm_bindgen(js_name = changedSince)]
    pub fn changed_since(&self, before: &[u8]) -> Result<JsValue, JsError> {
        let before = Version::decode(before).map_err(Error::from)?;
        js(&self.view.changed_since(&before)?)
    }

    /// Forgets what could be undone: for edits that aren't the user's, such
    /// as creating today's journal when the app starts.
    #[wasm_bindgen(js_name = clearUndo)]
    pub fn clear_undo(&self) {
        self.view.graph().clear_undo();
    }

    /// A block's current text.
    #[wasm_bindgen(js_name = blockText)]
    pub fn block_text(&self, id: &str) -> Result<String, JsError> {
        Ok(self.view.block_text(id)?)
    }

    /// Replaces `len` UTF-16 units of a block's text from `pos` with `insert`.
    /// True if that left every entity as it was, so that the list of them and
    /// what depends only on their names and properties is still true.
    #[wasm_bindgen(js_name = spliceText)]
    pub fn splice_text(
        &self,
        id: &str,
        pos: usize,
        len: usize,
        insert: &str,
    ) -> Result<bool, JsError> {
        Ok(self.view.splice_text(id, pos, len, insert)?)
    }

    #[wasm_bindgen(js_name = createBlock)]
    pub fn create_block(
        &self,
        parent: &str,
        index: Option<usize>,
        text: &str,
    ) -> Result<String, JsError> {
        Ok(self.view.create_block(parent, index, text)?)
    }

    #[wasm_bindgen(js_name = createEntity)]
    pub fn create_entity(&self, name: &str) -> Result<String, JsError> {
        Ok(self.view.create_entity(name)?)
    }

    /// Adds a file the shell has kept to a page, as a block at its end that is
    /// the file: `hash` is the shell's answer for its bytes, and `size` a
    /// `BigInt`. One undo step. Returns the block's ID.
    #[wasm_bindgen(js_name = attachBlob)]
    pub fn attach_blob(
        &self,
        page: &str,
        hash: &str,
        mime: &str,
        size: u64,
        name: Option<String>,
    ) -> Result<String, JsError> {
        Ok(self
            .view
            .attach_blob(page, hash, mime, size, name.as_deref())?)
    }

    /// Renames an entity, keeping the old name as an alias. False if the name
    /// is the same.
    #[wasm_bindgen(js_name = renameEntity)]
    pub fn rename_entity(&self, id: &str, name: &str) -> Result<bool, JsError> {
        Ok(self.view.rename_entity(id, name)?)
    }

    /// Puts entities in the trash with everything in them, as one undo step.
    /// `now` is `Date.now()`. Returns how many went.
    #[wasm_bindgen(js_name = deleteEntities)]
    pub fn delete_entities(&self, ids: Vec<String>, now: f64) -> Result<usize, JsError> {
        #[expect(clippy::cast_possible_truncation, reason = "whole milliseconds")]
        let now = Timestamp::from_millisecond(now as i64)?;
        Ok(self.view.delete_entities(&ids, now)?)
    }

    /// What in the rest of the graph depends on these entities (`Dependents`).
    pub fn dependents(&self, ids: Vec<String>) -> Result<JsValue, JsError> {
        js(&self.view.dependents(&ids)?)
    }

    /// The files in the graph (`FileItem[]`), whether or not their bytes are here.
    pub fn files(&self) -> Result<JsValue, JsError> {
        js(&self.view.files()?)
    }

    /// What is in the trash (`TrashItem[]`), the latest deleted first.
    pub fn trash(&self) -> Result<JsValue, JsError> {
        js(&self.view.trash()?)
    }

    /// Takes entities out of the trash. Returns how many were there.
    #[wasm_bindgen(js_name = restoreEntities)]
    pub fn restore_entities(&self, ids: Vec<String>) -> Result<usize, JsError> {
        Ok(self.view.restore_entities(&ids)?)
    }

    /// Deletes entities in the trash for good. Returns how many went.
    #[wasm_bindgen(js_name = purgeEntities)]
    pub fn purge_entities(&self, ids: Vec<String>) -> Result<usize, JsError> {
        Ok(self.view.purge_entities(&ids)?)
    }

    /// The entity a link goes to, made first if there is none. `key` is the
    /// text between the brackets, as the entity's `links` has it.
    #[wasm_bindgen(js_name = followLink)]
    pub fn follow_link(&self, key: &str) -> Result<String, JsError> {
        Ok(self.view.follow_link(key)?)
    }

    /// The entities a link matches, for choosing between them when it is
    /// ambiguous. `key` is as for `followLink`.
    #[wasm_bindgen(js_name = linkMatches)]
    pub fn link_matches(&self, key: &str) -> Result<Vec<String>, JsError> {
        Ok(self.view.link_matches(key)?)
    }

    /// Says what has been picked from lists before, in place of what it was told
    /// last: `{ entities, qualifiers }`, each an object of counts.
    #[wasm_bindgen(js_name = setPicked)]
    pub fn set_picked(&self, picked: JsValue) -> Result<(), JsError> {
        let picked: Picked = serde_wasm_bindgen::from_value(picked)?;
        self.view.set_picked(picked);
        Ok(())
    }

    /// Every way of writing a link so that it reaches an entity it reaches
    /// now: each title and alias, with the qualifiers that tell it apart.
    #[wasm_bindgen(js_name = linkChoices)]
    pub fn link_choices(&self, key: &str) -> Result<JsValue, JsError> {
        js(&self.view.link_choices(key)?)
    }

    /// The aliases on the `alias::` line at a UTF-16 offset in a properties
    /// block, which renaming its entity could take as the title.
    #[wasm_bindgen(js_name = aliasChoices)]
    pub fn alias_choices(&self, block: &str, pos: usize) -> Result<JsValue, JsError> {
        js(&self.view.alias_choices(block, pos)?)
    }

    /// The names an entity answers to besides its title.
    #[wasm_bindgen(js_name = aliasNames)]
    pub fn alias_names(&self, entity: &str) -> Result<JsValue, JsError> {
        js(&self.view.alias_names(entity)?)
    }

    /// The property keys a properties block probably lacks, likeliest first.
    #[wasm_bindgen(js_name = suggestProperties)]
    pub fn suggest_properties(&self, block: &str, limit: usize) -> Result<JsValue, JsError> {
        js(&self.view.suggest_properties(block, limit)?)
    }

    /// The entity holding the block whose `##id` is `id`: where a block
    /// reference goes. An error if there is no such block.
    #[wasm_bindgen(js_name = followBlockRef)]
    pub fn follow_block_ref(&self, id: &str) -> Result<String, JsError> {
        Ok(self.view.follow_block_ref(id)?)
    }

    /// The entity that defines the property `key`, made first if there is
    /// none.
    #[wasm_bindgen(js_name = defineProperty)]
    pub fn define_property(&self, key: &str) -> Result<String, JsError> {
        Ok(self.view.define_property(key)?)
    }

    /// Settles a block after editing, given its text from before: makes an
    /// entity for each link it gained that goes nowhere, or corrects the
    /// name of one made from a link just edited. Returns the ids made.
    #[wasm_bindgen(js_name = commitBlock)]
    pub fn commit_block(&self, id: &str, before: &str) -> Result<Vec<String>, JsError> {
        Ok(self.view.commit_block(id, before)?)
    }

    /// Splits a block at `at`; returns the new block (an empty one before it
    /// if `at` is the start of a block with text).
    pub fn split(&self, id: &str, at: usize) -> Result<String, JsError> {
        Ok(self.view.split(id, at)?)
    }

    pub fn indent(&self, id: &str) -> Result<bool, JsError> {
        Ok(self.view.indent(id)?)
    }

    pub fn outdent(&self, id: &str) -> Result<bool, JsError> {
        Ok(self.view.outdent(id)?)
    }

    /// Indents each block, with its children, as one undo step.
    #[wasm_bindgen(js_name = indentBlocks)]
    pub fn indent_blocks(&self, ids: Vec<String>) -> Result<bool, JsError> {
        Ok(self.view.indent_blocks(&ids)?)
    }

    /// Outdents each block, with its children, as one undo step.
    #[wasm_bindgen(js_name = outdentBlocks)]
    pub fn outdent_blocks(&self, ids: Vec<String>) -> Result<bool, JsError> {
        Ok(self.view.outdent_blocks(&ids)?)
    }

    /// Swaps a block with the sibling `delta` places away.
    #[wasm_bindgen(js_name = moveSibling)]
    pub fn move_sibling(&self, id: &str, delta: i32) -> Result<bool, JsError> {
        Ok(self.view.move_sibling(id, delta as isize)?)
    }

    /// Deletes each block with its children, as one undo step. Returns how
    /// many were deleted, not counting their children.
    #[wasm_bindgen(js_name = deleteBlocks)]
    pub fn delete_blocks(&self, ids: Vec<String>) -> Result<usize, JsError> {
        Ok(self.view.delete_blocks(&ids)?)
    }

    /// The blocks, with their children, as the Markdown outline to copy.
    #[wasm_bindgen(js_name = copyBlocks)]
    pub fn copy_blocks(&self, ids: Vec<String>) -> Result<String, JsError> {
        Ok(self.view.copy_blocks(&ids)?)
    }

    /// Adds the blocks that `text` is an outline of after `after`, as one
    /// undo step. Returns the IDs of every block made.
    #[wasm_bindgen(js_name = pasteBlocks)]
    pub fn paste_blocks(&self, after: &str, text: &str) -> Result<Vec<String>, JsError> {
        Ok(self.view.paste_blocks(after, text)?)
    }

    /// What pasting `text` into a block being edited should do, as
    /// `{ kind: "plain" }`, `{ kind: "block", text }` or `{ kind: "outline" }`.
    #[wasm_bindgen(js_name = classifyPaste)]
    pub fn classify_paste(&self, text: &str) -> Result<JsValue, JsError> {
        js(&quiddity_view::classify_paste(text))
    }

    /// Pastes the outline `text` into the block being edited, replacing it
    /// if it is empty, as one undo step. Returns every block made.
    #[wasm_bindgen(js_name = pasteIntoBlock)]
    pub fn paste_into_block(&self, id: &str, text: &str) -> Result<Vec<String>, JsError> {
        Ok(self.view.paste_into_block(id, text)?)
    }

    /// Moves each block, with its children, `delta` places among its
    /// siblings, as one undo step.
    #[wasm_bindgen(js_name = moveBlocks)]
    pub fn move_blocks(&self, ids: Vec<String>, delta: i32) -> Result<bool, JsError> {
        Ok(self.view.move_blocks(&ids, delta as isize)?)
    }

    /// Joins a block to the one before it. Returns `{ into, at }`, or
    /// `undefined` if it can't be.
    #[wasm_bindgen(js_name = mergeIntoPrevious)]
    pub fn merge_into_previous(&self, id: &str) -> Result<JsValue, JsError> {
        match self.view.merge_into_previous(id)? {
            Some(merged) => js(&merged),
            None => Ok(JsValue::UNDEFINED),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the UI does with it, minus JavaScript: load a snapshot, edit,
    /// send the updates on.
    #[test]
    fn the_replica_undoes_its_own_edits_only() {
        let shell = Graph::new();
        let page = shell.create_entity("Page", &[]).unwrap();
        let block = shell.create_block(Some(page), None, "hi").unwrap();
        let replica = Replica::new(&shell.snapshot().unwrap()).unwrap();
        let id = block.to_string();

        assert!(!replica.undo().unwrap(), "nothing of its own yet");
        replica.splice_text(&id, 2, 0, "!").unwrap();
        replica.end_typing();
        assert!(replica.undo().unwrap());
        assert_eq!(replica.block_text(&id).unwrap(), "hi");
        assert!(replica.redo().unwrap());
        replica.clear_undo();
        assert!(!replica.undo().unwrap(), "cleared");
        assert_eq!(replica.block_text(&id).unwrap(), "hi!");
    }

    /// A file the shell kept becomes a block that says what it is, at the end
    /// of its page, in an edit the UI can undo. It makes no entity.
    #[test]
    fn a_kept_file_becomes_a_block_that_can_be_undone() {
        let shell = Graph::new();
        let page = shell.create_entity("Page", &[]).unwrap();
        let replica = Replica::new(&shell.snapshot().unwrap()).unwrap();
        let page = page.to_string();
        let hash = "ea8f163db38682925e4491c5e58d4bb3506ef8c14eb78a86e908c5624a67200f";
        let entities = replica.view.entities().unwrap().len();
        let id = replica
            .attach_blob(&page, hash, "image/png", 12, Some("cat.png".into()))
            .unwrap();
        let blocks = replica.view.entity(&page).unwrap().blocks;
        assert_eq!(blocks.last().unwrap().id, id);
        assert_eq!(blocks.last().unwrap().blob.as_ref().unwrap().hash, hash);
        assert_eq!(replica.view.entities().unwrap().len(), entities);
        assert!(replica.undo().unwrap());
        assert!(replica.view.entity(&page).unwrap().blocks.is_empty());
    }

    #[test]
    fn a_name_nobody_has_is_virtual_and_a_qualified_link_makes_an_entity() {
        let shell = Graph::new();
        let page = shell.create_entity("Page", &[]).unwrap();
        let block = shell.create_block(Some(page), None, "").unwrap();
        let replica = Replica::new(&shell.snapshot().unwrap()).unwrap();
        let id = block.to_string();
        let entities = replica.view.entities().unwrap().len();

        let followed = replica.follow_link("Nowhere").unwrap();
        assert_eq!(replica.follow_link("Nowhere").unwrap(), followed);
        assert_eq!(replica.view.entities().unwrap().len(), entities);
        replica.splice_text(&id, 0, 0, "[[Else #kind(a)]]").unwrap();
        let made = replica.commit_block(&id, "").unwrap();
        assert_eq!(made.len(), 1);
        assert_ne!(made[0], followed);
    }

    /// A replica that joined a compacted graph can't send its whole history:
    /// it has to send from what it was given.
    #[test]
    fn what_was_imported_is_where_sending_starts() {
        let source = Graph::new();
        let page = source.create_entity("Page", &[]).unwrap();
        let block = source.create_block(Some(page), None, "hi").unwrap();
        source.commit();
        let at = source.version();
        source.create_block(Some(page), None, "later").unwrap();
        let compacted = Graph::from_snapshot(&source.shallow_snapshot(&at).unwrap()).unwrap();

        let replica = Replica::blank().unwrap();
        let given = replica.import(&compacted.snapshot().unwrap()).unwrap();
        replica.splice_text(&block.to_string(), 2, 0, "!").unwrap();
        // (Not through `export_updates`: its error is a JavaScript one.)
        let all = replica.view.graph().updates_since(&Version::default());
        assert!(all.is_err(), "history was dropped");
        let updates = replica.export_updates(Some(given)).unwrap();
        compacted.import(&updates).unwrap();
        assert_eq!(compacted.text(block).unwrap(), "hi!");
    }

    #[test]
    fn updates_carry_edits_between_replicas() {
        let shell = Graph::new();
        let page = shell.create_entity("Page", &[]).unwrap();
        let block = shell.create_block(Some(page), None, "hi").unwrap();
        let replica = Replica::new(&shell.snapshot().unwrap()).unwrap();

        let before = replica.version();
        replica.splice_text(&block.to_string(), 2, 0, "!").unwrap();
        let updates = replica.export_updates(Some(before)).unwrap();
        shell.import(&updates).unwrap();
        assert_eq!(shell.text(block).unwrap(), "hi!");
        assert!(!replica.export_updates(None).unwrap().is_empty());
    }
}
