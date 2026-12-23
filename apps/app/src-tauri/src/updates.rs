//! Updates for the desktop app, from the releases `release.yml` publishes.
//!
//! The UI asks [`check_for_update`] and, if the user says yes, calls
//! [`install_update`], which downloads the update the check found, verifies
//! its signature against the public key in `tauri.conf.json`, installs it and
//! restarts. Nothing is installed without that call. The app stays usable
//! until it is installed, and is then left as closing it does (`leaving.rs`),
//! so that what was typed meanwhile is saved before it goes.
//!
//! Neither mobile platform lets an app replace itself, so there the commands
//! say there is nothing to install.

use serde::{Deserialize, Serialize};

/// Which releases the app offers to install, as chosen in Settings. The UI
/// keeps the choice and says it with each check, so the shell holds none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    /// Production releases only: the feed in `tauri.conf.json`, which is the
    /// latest release GitHub knows of, and that skips pre-releases.
    Stable,
    /// Every release, pre-releases included.
    Unstable,
}

/// The feed for [`Channel::Unstable`]. GitHub has no URL for "the newest
/// release of any kind", so `release.yml` copies each release's `latest.json`
/// to a release of this name, if the release is the newest.
#[cfg(desktop)]
const UNSTABLE_FEED: &str =
    "https://github.com/quiddity-app/quiddity/releases/download/unstable/latest.json";

/// What the UI is told about an update that is there to install.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Available {
    version: String,
    /// The release's notes, as its author wrote them.
    notes: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[cfg(desktop)]
    #[error("{0}")]
    Updater(#[from] tauri_plugin_updater::Error),
    /// Installing it panicked, or was cancelled.
    #[cfg(desktop)]
    #[error("{0}")]
    Install(#[from] tauri::Error),
    // Only `install_update` on the desktop makes it, so elsewhere it would be
    // dead code, which the Android build (with `-D warnings`) refuses.
    #[cfg(desktop)]
    #[error("no update has been found to install")]
    NothingFound,
    #[cfg(mobile)]
    #[error("this platform is updated some other way")]
    Unsupported,
}

impl Serialize for Error {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

/// Whether this app can update itself, which the UI asks before offering to
/// check: the desktop app can, and a phone is updated some other way.
#[tauri::command]
pub fn updates_supported() -> bool {
    cfg!(desktop)
}

/// The update the last check found, for [`install_update`] to install.
#[cfg(desktop)]
#[derive(Default)]
pub struct Pending(std::sync::Mutex<Option<tauri_plugin_updater::Update>>);

/// Asks the channel's release feed whether there is a newer version. A feed
/// that can't be reached, or has nothing yet (there is no release to look at
/// until the first), is an error the UI may ignore.
#[cfg(desktop)]
#[tauri::command]
pub async fn check_for_update(
    app: tauri::AppHandle,
    pending: tauri::State<'_, Pending>,
    channel: Channel,
) -> Result<Option<Available>, Error> {
    use tauri_plugin_updater::UpdaterExt;

    // Windows can't replace a running program, so there the installer is
    // started and the plugin ends the process, calling this just before. It is
    // called from `install_update`'s blocking thread, so it may block.
    let leaving = app.clone();
    let mut updater = app.updater_builder().on_before_exit(move || {
        tauri::async_runtime::block_on(crate::depart(&leaving, crate::Then::Return));
    });
    match channel {
        Channel::Stable => {}
        Channel::Unstable => {
            let feed = tauri::Url::parse(UNSTABLE_FEED).expect("the unstable feed is a URL");
            updater = updater.endpoints(vec![feed])?;
        }
    }
    let update = updater.build()?.check().await?;
    let available = update.as_ref().map(|update| Available {
        version: update.version.clone(),
        notes: update.body.clone(),
    });
    if let Some(available) = &available {
        tracing::info!(version = %available.version, "an update is available");
    }
    // Replaces what was found before, so a later check never leaves an older
    // update to be installed.
    *pending.0.lock().expect("update lock poisoned") = update;
    Ok(available)
}

/// Installs the update the last check found and restarts the app.
#[cfg(desktop)]
#[tauri::command]
pub async fn install_update(
    app: tauri::AppHandle,
    pending: tauri::State<'_, Pending>,
) -> Result<(), Error> {
    use tauri::Manager;

    // Copied out, so the lock isn't held across the download, and left there
    // so that the user can try again if this fails.
    let update = pending
        .0
        .lock()
        .expect("update lock poisoned")
        .clone()
        .ok_or(Error::NothingFound)?;
    let bytes = update.download(|_, _| {}, || {}).await?;
    let installed = tauri::async_runtime::spawn_blocking(move || update.install(bytes)).await?;
    if let Err(e) = installed {
        // Windows' installer couldn't be started, or was refused, after the app
        // had been left. All is saved and the page has stopped, so begin again.
        if app.state::<crate::Leaving>().done() {
            tracing::error!(error = %e, "couldn't start the installer");
            app.request_restart();
        }
        return Err(e.into());
    }
    crate::depart(&app, crate::Then::Restart).await;
    Ok(())
}

#[cfg(mobile)]
#[tauri::command]
pub async fn check_for_update(_channel: Channel) -> Result<Option<Available>, Error> {
    Ok(None)
}

#[cfg(mobile)]
#[tauri::command]
pub async fn install_update() -> Result<(), Error> {
    Err(Error::Unsupported)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The updater plugin refuses to start without a public key and
    /// endpoints, so a config that lost either would stop the app opening.
    #[cfg(desktop)]
    #[test]
    fn the_config_names_a_feed_the_plugin_accepts() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let updater = &config["plugins"]["updater"];
        assert!(updater["pubkey"].is_string(), "the plugin needs a pubkey");
        let endpoints = updater["endpoints"].as_array().expect("endpoints");
        assert!(!endpoints.is_empty());
        for endpoint in endpoints {
            let url = endpoint.as_str().expect("an endpoint is a string");
            assert!(url.starts_with("https://"), "{url} is not https");
        }
    }

    /// The UI says the channel as a word, and `release.yml` publishes the
    /// unstable feed under the name the app looks for.
    #[cfg(desktop)]
    #[test]
    fn the_channels_are_named_as_the_ui_says_them() {
        let said = |word: &str| serde_json::from_str::<Channel>(&format!("\"{word}\""));
        assert_eq!(said("stable").unwrap(), Channel::Stable);
        assert_eq!(said("unstable").unwrap(), Channel::Unstable);
        assert!(said("beta").is_err());
    }

    #[cfg(desktop)]
    #[test]
    fn the_unstable_feed_is_a_secure_url_the_workflow_publishes() {
        let url = tauri::Url::parse(UNSTABLE_FEED).unwrap();
        assert_eq!(url.scheme(), "https");
        let workflow = include_str!("../../../../.github/workflows/release.yml");
        let tag = url.path_segments().unwrap().nth_back(1).unwrap();
        assert!(
            workflow.contains(&format!("UNSTABLE_TAG: {tag}")),
            "release.yml doesn't publish the feed to the {tag} release"
        );
    }

    #[cfg(desktop)]
    #[test]
    fn the_desktop_app_says_it_can_update() {
        assert!(updates_supported());
    }

    #[cfg(desktop)]
    #[test]
    fn errors_reach_the_ui_as_words() {
        let json = serde_json::to_string(&Error::NothingFound).unwrap();
        assert_eq!(json, "\"no update has been found to install\"");
    }
}
