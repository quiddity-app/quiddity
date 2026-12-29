//! Quiddity's contacts, in Android's.
//!
//! Android has one contacts provider, which the system owns, so an app that
//! has contacts of its own doesn't *be* a contacts provider: it keeps an
//! account, and puts its contacts in the system's under that account, where
//! every contacts app shows them and can edit them. This is the phone's side
//! of [`quiddity_contacts`]: [`Phone`] is its [`Store`], which the Android
//! library (`android/`) does the work of.
//!
//! On anything but Android there is no such thing, and [`Contacts::status`]
//! says so.

#[cfg(not(target_os = "android"))]
use std::marker::PhantomData;
#[cfg(any(target_os = "android", test))]
use std::time::Duration;

use quiddity_contacts::{Contact, Edited, Held, Store, Waiting};
use serde::{Deserialize, Serialize};
use tauri::plugin::{Builder, TauriPlugin};
use tauri::{Manager, Runtime};

#[cfg(target_os = "android")]
use tauri::plugin::{PluginHandle, mobile::PluginInvokeError};
#[cfg(any(target_os = "android", test))]
use tokio::time::timeout;

#[cfg(target_os = "android")]
const PLUGIN_IDENTIFIER: &str = "uk.co.aylett.quiddity.contacts";

/// How long the phone has to answer anything that doesn't wait on the user. A
/// call made as the activity goes away may never be answered, and whoever made
/// it has a graph to finish with.
#[cfg(any(target_os = "android", test))]
const ANSWER: Duration = Duration::from_secs(10);

/// What a call to the phone answers, or that it didn't within [`ANSWER`]. Apart
/// from the call so that it is tested where there is no phone.
#[cfg(any(target_os = "android", test))]
async fn answer<T, E>(call: impl Future<Output = Result<T, E>>) -> Result<T, Error>
where
    Error: From<E>,
{
    Ok(timeout(ANSWER, call).await.map_err(|_| Error::NoAnswer)??)
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Not Android, so there are no contacts to keep.
    #[error("there are no contacts to keep on this system")]
    Unavailable,
    #[cfg(target_os = "android")]
    #[error("{0}")]
    Android(#[from] PluginInvokeError),
    #[cfg(any(target_os = "android", test))]
    #[error("the phone's contacts didn't answer")]
    NoAnswer,
}

impl Serialize for Error {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

/// Where contacts stand on this system, for the page to show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    /// Whether this system has contacts to put them in.
    pub available: bool,
    /// Whether the app may use them: `granted`, `denied` or `prompt` (not
    /// yet asked).
    pub permission: String,
    /// Whether the account the contacts are kept under exists, which is
    /// what it means for them to be on: removing the account in the
    /// system's settings turns them off.
    pub enabled: bool,
}

#[cfg(not(target_os = "android"))]
impl Status {
    const NONE: Self = Self {
        available: false,
        permission: String::new(),
        enabled: false,
    };
}

/// The phone's contacts, as an app's state. Get it with [`ContactsExt`].
pub struct Contacts<R: Runtime> {
    #[cfg(target_os = "android")]
    handle: PluginHandle<R>,
    #[cfg(not(target_os = "android"))]
    _marker: PhantomData<fn() -> R>,
}

impl<R: Runtime> std::fmt::Debug for Contacts<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Contacts")
    }
}

#[cfg(target_os = "android")]
impl<R: Runtime> Contacts<R> {
    /// Waits for the answer, and gives up on it after [`ANSWER`].
    async fn call<T: serde::de::DeserializeOwned>(
        &self,
        command: &str,
        args: impl Serialize + Send,
    ) -> Result<T, Error> {
        answer(self.handle.run_mobile_plugin_async(command, args)).await
    }

    pub async fn status(&self) -> Result<Status, Error> {
        self.call("status", ()).await
    }

    /// Asks for the permission if it hasn't been given, then makes the
    /// account the contacts are kept under. Waits while the user answers.
    pub async fn enable(&self) -> Result<Status, Error> {
        Ok(self.handle.run_mobile_plugin_async("enable", ()).await?)
    }

    /// Removes the account, and with it every contact kept under it. The
    /// graph is untouched.
    pub async fn disable(&self) -> Result<Status, Error> {
        self.call("disable", ()).await
    }
}

#[cfg(not(target_os = "android"))]
#[expect(
    clippy::unused_async,
    clippy::unused_async_trait_impl,
    reason = "as on Android, where there is something to wait for"
)]
impl<R: Runtime> Contacts<R> {
    pub async fn status(&self) -> Result<Status, Error> {
        Ok(Status::NONE)
    }

    pub async fn enable(&self) -> Result<Status, Error> {
        Err(Error::Unavailable)
    }

    pub async fn disable(&self) -> Result<Status, Error> {
        Err(Error::Unavailable)
    }
}

/// What the Android side answers with for a list: a result is an object.
#[cfg(target_os = "android")]
#[derive(Deserialize)]
struct Rows<T> {
    rows: Vec<T>,
}

/// The phone's contacts as a [`Store`]: what [`quiddity_contacts::reconcile`]
/// keeps in step with the graph.
#[derive(Debug)]
pub struct Phone<'a, R: Runtime>(pub &'a Contacts<R>);

#[cfg(target_os = "android")]
impl<R: Runtime> Store for Phone<'_, R> {
    type Error = Error;

    async fn edited(&mut self) -> Result<Vec<Edited>, Error> {
        Ok(self.0.call::<Rows<Edited>>("edited", ()).await?.rows)
    }

    async fn held(&mut self) -> Result<Vec<Held>, Error> {
        Ok(self.0.call::<Rows<Held>>("held", ()).await?.rows)
    }

    async fn put(&mut self, row: Option<&str>, contact: &Contact) -> Result<(), Error> {
        self.0
            .call::<serde_json::Value>("put", serde_json::json!({ "row": row, "contact": contact }))
            .await?;
        Ok(())
    }

    async fn waiting(&mut self) -> Result<Vec<Waiting>, Error> {
        Ok(self.0.call::<Rows<Waiting>>("waiting", ()).await?.rows)
    }

    async fn hold(&mut self, row: &str) -> Result<(), Error> {
        self.0
            .call::<serde_json::Value>("hold", serde_json::json!({ "row": row }))
            .await?;
        Ok(())
    }

    async fn merge(&mut self, from: &str, into: &str) -> Result<(), Error> {
        self.0
            .call::<serde_json::Value>("merge", serde_json::json!({ "from": from, "into": into }))
            .await?;
        Ok(())
    }

    async fn release(&mut self, row: &str) -> Result<(), Error> {
        self.0
            .call::<serde_json::Value>("release", serde_json::json!({ "row": row }))
            .await?;
        Ok(())
    }

    async fn remove(&mut self, row: &str) -> Result<(), Error> {
        self.0
            .call::<serde_json::Value>("remove", serde_json::json!({ "row": row }))
            .await?;
        Ok(())
    }
}

#[cfg(not(target_os = "android"))]
#[expect(
    clippy::unused_async_trait_impl,
    reason = "as on Android, where there is something to wait for"
)]
impl<R: Runtime> Store for Phone<'_, R> {
    type Error = Error;

    async fn edited(&mut self) -> Result<Vec<Edited>, Error> {
        Err(Error::Unavailable)
    }

    async fn held(&mut self) -> Result<Vec<Held>, Error> {
        Err(Error::Unavailable)
    }

    async fn put(&mut self, _: Option<&str>, _: &Contact) -> Result<(), Error> {
        Err(Error::Unavailable)
    }

    async fn waiting(&mut self) -> Result<Vec<Waiting>, Error> {
        Err(Error::Unavailable)
    }

    async fn hold(&mut self, _: &str) -> Result<(), Error> {
        Err(Error::Unavailable)
    }

    async fn merge(&mut self, _: &str, _: &str) -> Result<(), Error> {
        Err(Error::Unavailable)
    }

    async fn release(&mut self, _: &str) -> Result<(), Error> {
        Err(Error::Unavailable)
    }

    async fn remove(&mut self, _: &str) -> Result<(), Error> {
        Err(Error::Unavailable)
    }
}

/// Access to the phone's contacts from anything that can manage state.
pub trait ContactsExt<R: Runtime> {
    fn contacts(&self) -> &Contacts<R>;
}

impl<R: Runtime, T: Manager<R>> ContactsExt<R> for T {
    fn contacts(&self) -> &Contacts<R> {
        self.state::<Contacts<R>>().inner()
    }
}

/// The plugin, for `tauri::Builder::plugin`.
#[must_use]
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("quiddity-contacts")
        .setup(|app, api| {
            #[cfg(target_os = "android")]
            let contacts = Contacts {
                handle: api.register_android_plugin(PLUGIN_IDENTIFIER, "ContactsPlugin")?,
            };
            #[cfg(not(target_os = "android"))]
            let contacts = {
                drop(api);
                Contacts::<R> {
                    _marker: PhantomData,
                }
            };
            app.manage(contacts);
            Ok(())
        })
        .build()
}

#[cfg(test)]
mod tests {
    use std::future::pending;

    use tokio::time::{Instant, sleep};

    use super::*;

    // The clock is paused, so it jumps to whatever is waited for next.
    #[tokio::test(start_paused = true)]
    async fn a_phone_that_never_answers_is_given_up_on() {
        let asked = Instant::now();
        let answered = answer(pending::<Result<(), Error>>()).await;
        assert!(matches!(answered, Err(Error::NoAnswer)), "{answered:?}");
        assert_eq!(asked.elapsed().as_secs(), 10);
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_answer_is_waited_for() {
        let slow = |answer: Result<u8, Error>| async {
            sleep(Duration::from_secs(9)).await;
            answer
        };
        assert_eq!(answer(slow(Ok(7))).await.unwrap(), 7);
        // The phone's own failure isn't mistaken for silence.
        let failed = answer(slow(Err(Error::Unavailable))).await;
        assert!(matches!(failed, Err(Error::Unavailable)), "{failed:?}");
    }
}
