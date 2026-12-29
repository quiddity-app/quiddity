//! What is chosen for this device, whichever graph it shows.
//!
//! A graph's own settings are in the graph and reach every device that has it.
//! These are for what is only true here, such as which graph the phone's
//! contacts are. They are kept through Tauri's store plugin, in one file beside
//! the device's key.

use std::path::{Path, PathBuf, absolute};
use std::sync::Arc;

use quiddity_contacts::Arrivals;
use serde_json::Value;
use tauri::{AppHandle, Runtime};
use tauri_plugin_store::{Error, Store, StoreBuilder};

use crate::private_file;

const FILE: &str = "device-settings.json";
/// The name of the graph the phone's contacts are.
const CONTACTS_GRAPH: &str = "contacts-graph";
/// Whether contacts made on the phone wait to be looked over.
const CONTACTS_REVIEW: &str = "contacts-review";

/// The settings, with a method for each. A file that is missing or can't be
/// read is one with nothing chosen.
pub struct DeviceSettings<R: Runtime> {
    store: Arc<Store<R>>,
    file: PathBuf,
}

impl<R: Runtime> DeviceSettings<R> {
    /// The settings kept in `dir`.
    pub fn open(app: &AppHandle<R>, dir: &Path) -> Result<Self, Error> {
        // The plugin takes a relative path to be in the app's data directory.
        let file = absolute(dir.join(FILE))?;
        // Saved as each is chosen, so that failing to is known then.
        let store = StoreBuilder::new(app, &file).disable_auto_save().build()?;
        // The plugin saves over the old file, and as the app exits, so a
        // failure partway would lose what was chosen. It lets go of the store,
        // and `save` is what writes the file.
        store.close_resource();
        Ok(Self { store, file })
    }

    /// The graph whose contacts are the phone's, if one's are.
    pub fn contacts_graph(&self) -> Option<String> {
        self.store.get(CONTACTS_GRAPH)?.as_str().map(str::to_owned)
    }

    pub async fn set_contacts_graph(&self, name: Option<&str>) -> Result<(), Error> {
        self.choose(CONTACTS_GRAPH, name.map(Value::from)).await
    }

    /// What is to be done with contacts made on the phone: they wait to be
    /// looked over unless it has been said that they needn't.
    pub fn contacts_arrivals(&self) -> Arrivals {
        let chosen = self.store.get(CONTACTS_REVIEW).and_then(|v| v.as_bool());
        if chosen.unwrap_or(true) {
            Arrivals::Review
        } else {
            Arrivals::Take
        }
    }

    pub async fn set_contacts_arrivals(&self, arrivals: Arrivals) -> Result<(), Error> {
        let review = arrivals == Arrivals::Review;
        self.choose(CONTACTS_REVIEW, Some(Value::from(review)))
            .await
    }

    /// Keeps `value`, or nothing, under `key`. If it can't be saved, what was
    /// chosen before stands.
    async fn choose(&self, key: &str, value: Option<Value>) -> Result<(), Error> {
        let before = self.store.get(key);
        self.put(key, value);
        self.save().await.inspect_err(|_| self.put(key, before))
    }

    async fn save(&self) -> Result<(), Error> {
        let settings = Value::Object(self.store.entries().into_iter().collect());
        Ok(private_file::write(&self.file, settings.to_string().as_bytes()).await?)
    }

    fn put(&self, key: &str, value: Option<Value>) {
        match value {
            Some(value) => self.store.set(key, value),
            None => {
                self.store.delete(key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tauri::App;
    use tauri::test::{MockRuntime, mock_builder, mock_context, noop_assets};
    use tauri_plugin_store::Builder;

    use super::*;

    /// A new process, as far as the plugin's own memory goes.
    fn app() -> App<MockRuntime> {
        mock_builder()
            .plugin(Builder::new().build())
            .build(mock_context(noop_assets()))
            .unwrap()
    }

    fn open(app: &App<MockRuntime>, dir: &Path) -> DeviceSettings<MockRuntime> {
        DeviceSettings::open(app.handle(), dir).unwrap()
    }

    #[tokio::test]
    async fn what_is_chosen_is_there_the_next_time_the_app_runs() {
        let tmp = tempfile::tempdir().unwrap();
        // Not there until something is chosen.
        let dir = tmp.path().join("config");
        let first = app();
        let settings = open(&first, &dir);
        assert_eq!(settings.contacts_graph(), None);
        settings.set_contacts_graph(Some("Work")).await.unwrap();
        assert_eq!(settings.contacts_arrivals(), Arrivals::Review);
        settings
            .set_contacts_arrivals(Arrivals::Take)
            .await
            .unwrap();

        let second = app();
        let settings = open(&second, &dir);
        assert_eq!(settings.contacts_graph().as_deref(), Some("Work"));
        assert_eq!(settings.contacts_arrivals(), Arrivals::Take);
        settings
            .set_contacts_arrivals(Arrivals::Review)
            .await
            .unwrap();
        assert_eq!(settings.contacts_arrivals(), Arrivals::Review);
        settings.set_contacts_graph(None).await.unwrap();

        let third = app();
        assert_eq!(open(&third, &dir).contacts_graph(), None);
    }

    #[tokio::test]
    async fn a_choice_that_cant_be_saved_is_not_made() {
        let dir = tempfile::tempdir().unwrap();
        let first = app();
        let settings = open(&first, dir.path());
        settings.set_contacts_graph(Some("Work")).await.unwrap();
        // A directory where the new file would be is refused whoever runs the
        // test.
        fs::create_dir(dir.path().join(FILE).with_extension("json.new")).unwrap();
        assert!(settings.set_contacts_graph(Some("Home")).await.is_err());
        assert_eq!(settings.contacts_graph().as_deref(), Some("Work"));

        let second = app();
        let settings = open(&second, dir.path());
        assert_eq!(settings.contacts_graph().as_deref(), Some("Work"));
    }
}
