//! The phone the app is running on, as `contacts.rs` needs it: the contacts
//! plugin for what is on the phone, and the device's settings for which graph
//! it is of. Off Android the plugin says that there are no contacts.

use quiddity_contacts::Arrivals;
use tauri::{AppHandle, Wry};
use tauri_plugin_quiddity_contacts::{ContactsExt as _, Phone as Rows, Status};

use crate::contacts::Phone;
use crate::device_settings::DeviceSettings;
use crate::session::Error;

pub struct ThisPhone {
    app: AppHandle,
    settings: DeviceSettings<Wry>,
}

impl ThisPhone {
    pub fn new(app: AppHandle, settings: DeviceSettings<Wry>) -> Self {
        Self { app, settings }
    }
}

fn failed(e: impl ToString) -> Error {
    Error::Contacts(e.to_string())
}

impl Phone for ThisPhone {
    type Rows<'a> = Rows<'a, Wry>;

    fn rows(&self) -> Rows<'_, Wry> {
        Rows(self.app.contacts())
    }

    fn status(&self) -> impl Future<Output = Result<Status, Error>> + Send {
        async { self.app.contacts().status().await.map_err(failed) }
    }

    async fn enable(&self) -> Result<Status, Error> {
        self.app.contacts().enable().await.map_err(failed)
    }

    async fn disable(&self) -> Result<Status, Error> {
        self.app.contacts().disable().await.map_err(failed)
    }

    fn graph(&self) -> Option<String> {
        self.settings.contacts_graph()
    }

    async fn set_graph(&self, name: Option<&str>) -> Result<(), Error> {
        self.settings.set_contacts_graph(name).await.map_err(failed)
    }

    fn arrivals(&self) -> Arrivals {
        self.settings.contacts_arrivals()
    }

    async fn set_arrivals(&self, arrivals: Arrivals) -> Result<(), Error> {
        self.settings
            .set_contacts_arrivals(arrivals)
            .await
            .map_err(failed)
    }
}
