//! What the Android plugins (`plugins/background-sync` and
//! `plugins/connectivity`) call in this library, through JNI. **A thin shim**: it turns strings and numbers into what
//! `background.rs` takes and back, and the logic is there, where it is tested.
//! It needs a JVM to run, so nothing here is, but it is compiled by the tests
//! on any platform (`lib.rs`), so that a change that breaks it fails there and
//! not first in the release build.
//!
//! The names are each plugin's package and class (`uk.co.aylett.quiddity.sync`
//! and `uk.co.aylett.quiddity.connectivity`, each with a `Native`): change one
//! and the other, or the call fails to link at run time.
//!
//! A run in a process that has no window installs no JNI context for iroh to
//! read the system's DNS from: iroh falls back to its own nameservers (its
//! documentation on `Endpoint` says so). Installing one here would instead
//! panic the app if its window then started in the same process, since the
//! window's glue installs the same.

#![allow(unsafe_code, reason = "JNI exports are `no_mangle`, which is unsafe")]

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use jni::errors::LogErrorAndDefault;
use jni::objects::{JClass, JString, JValue};
use jni::refs::Global;
use jni::sys::{jboolean, jint};
use jni::{EnvUnowned, JavaVM, jni_sig, jni_str};
use tauri::Manager;

use crate::multicast::{self, Multicast};
use crate::{background, local_network, process};

/// Warns if Tauri keeps the app's data and configuration anywhere but where a
/// background run, which has no Tauri to ask, looks (`background::android_dir`):
/// such a run would find no graph, and say so, and never make one.
#[cfg_attr(
    not(target_os = "android"),
    allow(
        dead_code,
        reason = "only the tests compile this elsewhere, to check it builds"
    )
)]
pub fn check_dirs(app: &tauri::App) {
    let paths = app.path();
    let (Ok(base), Ok(data), Ok(config)) = (
        paths.data_dir(),
        paths.app_data_dir(),
        paths.app_config_dir(),
    ) else {
        return;
    };
    let ours = background::android_dir(&base, &app.config().identifier);
    if data != ours || config != ours {
        tracing::warn!(
            data = %data.display(),
            config = %config.display(),
            expected = %ours.display(),
            "Tauri keeps the app's files elsewhere than background sync looks"
        );
    }
}

fn string(env: &jni::Env<'_>, from: &JString<'_>) -> Option<String> {
    from.try_to_string(env).ok()
}

/// Syncs once and says how it went (`Outcome::code`), blocking until it has.
/// `blobs` is whether to fetch files as well, which the plugin turns off on a
/// metered network.
#[unsafe(no_mangle)]
pub extern "system" fn Java_uk_co_aylett_quiddity_sync_Native_syncOnce<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    data_dir: JString<'local>,
    identifier: JString<'local>,
    timeout_secs: jint,
    blobs: jboolean,
    local: jboolean,
) -> jint {
    let strings = env
        .with_env_no_catch(|env| -> jni::errors::Result<_> {
            Ok((string(env, &data_dir), string(env, &identifier)))
        })
        .resolve::<LogErrorAndDefault>();
    let (Some(data_dir), Some(identifier)) = strings else {
        return background::FAILED;
    };
    let dir = background::android_dir(&PathBuf::from(data_dir), &identifier);
    let timeout = Duration::from_secs(u64::try_from(timeout_secs).unwrap_or(0));
    // A panic must not unwind into the JVM.
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        tauri::async_runtime::block_on(async {
            // No plugin is there to have said, if this process has no window.
            local_network::set(local_network::Access::from(local));
            background::sync_in(&dir, &dir, timeout, blobs).await
        })
    }));
    match outcome {
        Ok(Ok(outcome)) => outcome.code(),
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "background sync failed");
            background::FAILED
        }
        Err(_) => background::FAILED,
    }
}

/// Whether the live session has a sync the user shouldn't interrupt
/// (`background::outstanding`).
#[unsafe(no_mangle)]
pub extern "system" fn Java_uk_co_aylett_quiddity_sync_Native_outstanding<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
) -> jboolean {
    catch_unwind(background::outstanding).unwrap_or(false)
}

/// The device's network may have changed (`process::network_changed`): the
/// connectivity plugin says so when Android's default network is a new one or
/// has new addresses. It returns at once, since the system calls it on a thread
/// it needs back, and the endpoint's rebinding is async.
#[unsafe(no_mangle)]
pub extern "system" fn Java_uk_co_aylett_quiddity_connectivity_Native_networkChanged<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
) {
    // A panic must not unwind into the JVM.
    drop(catch_unwind(|| {
        tauri::async_runtime::spawn(process::network_changed());
    }));
}

/// The system now lets the app use the local network, or doesn't
/// (`local_network::set`): the connectivity plugin says so when it loads and
/// whenever it is asked after.
#[unsafe(no_mangle)]
pub extern "system" fn Java_uk_co_aylett_quiddity_connectivity_Native_localNetwork<'local>(
    _env: EnvUnowned<'local>,
    _class: JClass<'local>,
    allowed: jboolean,
) {
    // A panic must not unwind into the JVM.
    drop(catch_unwind(|| {
        // Lookup starts tasks, so it needs the runtime this thread isn't on.
        tauri::async_runtime::spawn(async move {
            if local_network::set(local_network::Access::from(allowed)) {
                // Dial again: there are paths now that there weren't.
                process::network_changed().await;
            }
        });
    }));
}

/// The plugin's `Native` class, kept so that the library can call
/// `Native.setMulticast` from its own threads: a thread the library made can't
/// look a class up by name (it has no app class loader), so the class is kept
/// from a call that Java made.
static NATIVE: OnceLock<Global<JClass<'static>>> = OnceLock::new();

/// The connectivity plugin has started and can be told when the endpoint is
/// listening: tells it now, since the endpoint may be up already.
#[unsafe(no_mangle)]
pub extern "system" fn Java_uk_co_aylett_quiddity_connectivity_Native_attach<'local>(
    mut env: EnvUnowned<'local>,
    class: JClass<'local>,
) {
    // A panic must not unwind into the JVM.
    drop(catch_unwind(AssertUnwindSafe(|| {
        let global = env
            .with_env_no_catch(|env| env.new_global_ref(&class))
            .resolve::<LogErrorAndDefault>();
        if !global.is_null() {
            // A second call (the process outlives the plugin only in tests)
            // finds the first's, which is the same class.
            drop(NATIVE.set(global));
        }
        multicast::replay();
    })));
}

/// Tells the plugin to hold the multicast lock, or let it go
/// (`multicast::up` and `down`). Does nothing before the plugin has called `attach`,
/// which then says what the state is.
#[cfg_attr(
    not(target_os = "android"),
    allow(
        dead_code,
        reason = "only the tests compile this elsewhere, to check it builds"
    )
)]
pub fn set_multicast(state: Multicast) {
    let Some(class) = NATIVE.get() else {
        return;
    };
    let Ok(vm) = JavaVM::singleton() else {
        return;
    };
    let result = vm.attach_current_thread(|env| {
        let result = env.call_static_method(
            class,
            jni_str!("setMulticast"),
            jni_sig!((jboolean) -> void),
            &[JValue::Bool(state == Multicast::Held)],
        );
        if result.is_err() {
            // A Kotlin exception left pending would be thrown in the next JNI call.
            env.exception_clear();
        }
        result.map(drop)
    });
    if let Err(e) = result {
        tracing::warn!(error = %e, "couldn't tell the plugin about the multicast lock");
    }
}
