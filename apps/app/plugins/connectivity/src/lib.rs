//! Connectivity on Android: its changes, and the local network. The plugin is
//! its Kotlin (`android/`), which Tauri starts with the activity; this
//! registers it and asks it how the local network stands. Elsewhere it does
//! nothing, since iroh sees the network change for itself on the other
//! systems, and none of them makes an app ask for the local one.
//!
//! What it does and why is `docs/Background.md`.

#[cfg(not(target_os = "android"))]
use std::future::{Ready, ready};
#[cfg(not(target_os = "android"))]
use std::marker::PhantomData;

use serde::{Deserialize, Serialize};
use tauri::plugin::{Builder, TauriPlugin};
use tauri::{Manager, Runtime};

/// The Kotlin package, which is also what the JNI name in the app's
/// `android.rs` spells out.
#[cfg(target_os = "android")]
const PACKAGE: &str = "uk.co.aylett.quiddity.connectivity";

/// Whether the system lets the app find devices on the local network.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LocalNetwork {
    /// It doesn't ask the app to have permission.
    Unneeded,
    Allowed,
    /// Not allowed, and the system will put the question if asked to.
    Askable,
    /// Refused for good: only the system's settings can change it.
    Refused,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[cfg(target_os = "android")]
    #[error("{0}")]
    Android(#[from] tauri::plugin::mobile::PluginInvokeError),
}

/// The plugin, as an app's state. Get it with [`ConnectivityExt`].
pub struct Connectivity<R: Runtime> {
    #[cfg(target_os = "android")]
    handle: tauri::plugin::PluginHandle<R>,
    #[cfg(not(target_os = "android"))]
    _marker: PhantomData<fn() -> R>,
}

impl<R: Runtime> std::fmt::Debug for Connectivity<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Connectivity")
    }
}

#[cfg(target_os = "android")]
impl<R: Runtime> Connectivity<R> {
    async fn call(&self, command: &str) -> Result<LocalNetwork, Error> {
        #[derive(Deserialize)]
        struct Answer {
            state: LocalNetwork,
        }
        let answer: Answer = self.handle.run_mobile_plugin_async(command, ()).await?;
        Ok(answer.state)
    }

    /// How the local network stands, which the plugin also tells the
    /// app's library.
    pub async fn local_network(&self) -> Result<LocalNetwork, Error> {
        self.call("localNetwork").await
    }

    /// Asks the user to allow it, if the system will still ask, and waits for
    /// the answer.
    pub async fn allow_local_network(&self) -> Result<LocalNetwork, Error> {
        self.call("allowLocalNetwork").await
    }
}

#[cfg(not(target_os = "android"))]
impl<R: Runtime> Connectivity<R> {
    /// How the local network stands: nothing to allow here.
    pub fn local_network(&self) -> Ready<Result<LocalNetwork, Error>> {
        ready(Ok(LocalNetwork::Unneeded))
    }

    /// Nothing to ask.
    pub fn allow_local_network(&self) -> Ready<Result<LocalNetwork, Error>> {
        ready(Ok(LocalNetwork::Unneeded))
    }
}

/// The plugin from anything that has the app.
pub trait ConnectivityExt<R: Runtime> {
    fn connectivity(&self) -> &Connectivity<R>;
}

impl<R: Runtime, T: Manager<R>> ConnectivityExt<R> for T {
    fn connectivity(&self) -> &Connectivity<R> {
        self.state::<Connectivity<R>>().inner()
    }
}

/// The plugin, for `tauri::Builder::plugin`.
#[must_use]
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("connectivity")
        .setup(|app, _api| {
            #[cfg(target_os = "android")]
            let connectivity = Connectivity {
                handle: _api.register_android_plugin(PACKAGE, "ConnectivityPlugin")?,
            };
            #[cfg(not(target_os = "android"))]
            let connectivity = Connectivity::<R> {
                _marker: PhantomData,
            };
            app.manage(connectivity);
            Ok(())
        })
        .build()
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use tauri::test::{mock_builder, mock_context, noop_assets};

    use super::*;

    #[tokio::test]
    async fn a_system_that_does_not_ask_needs_nothing_allowed() {
        let app = mock_builder()
            .plugin(init())
            .build(mock_context(noop_assets()))
            .unwrap();
        let plugin = app.connectivity();
        assert_eq!(
            plugin.local_network().await.unwrap(),
            LocalNetwork::Unneeded
        );
        assert_eq!(
            plugin.allow_local_network().await.unwrap(),
            LocalNetwork::Unneeded
        );
        assert_eq!(format!("{plugin:?}"), "Connectivity");
    }
}
