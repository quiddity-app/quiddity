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

use jni::objects::{GlobalRef, JClass, JString, JValue};
use jni::sys::{jboolean, jint};
use jni::{JNIEnv, JavaVM};
use tauri::Manager;

use crate::multicast::{self, Multicast};
use crate::{background, process};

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

fn string(env: &mut JNIEnv<'_>, from: &JString<'_>) -> Option<String> {
    env.get_string(from).ok().map(String::from)
}

/// Syncs once and says how it went (`Outcome::code`), blocking until it has.
/// `blobs` is whether to fetch files as well, which the plugin turns off on a
/// metered network.
#[unsafe(no_mangle)]
pub extern "system" fn Java_uk_co_aylett_quiddity_sync_Native_syncOnce<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    data_dir: JString<'local>,
    identifier: JString<'local>,
    timeout_secs: jint,
    blobs: jboolean,
) -> jint {
    let (Some(data_dir), Some(identifier)) =
        (string(&mut env, &data_dir), string(&mut env, &identifier))
    else {
        return background::FAILED;
    };
    let dir = background::android_dir(&PathBuf::from(data_dir), &identifier);
    let timeout = Duration::from_secs(u64::try_from(timeout_secs).unwrap_or(0));
    // A panic must not unwind into the JVM.
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        tauri::async_runtime::block_on(background::sync_in(&dir, &dir, timeout, blobs != 0))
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
    _env: JNIEnv<'local>,
    _class: JClass<'local>,
) -> jboolean {
    jboolean::from(catch_unwind(background::outstanding).unwrap_or(false))
}

/// The device's network may have changed (`process::network_changed`): the
/// connectivity plugin says so when Android's default network is a new one or
/// has new addresses. It returns at once, since the system calls it on a thread
/// it needs back, and the endpoint's rebinding is async.
#[unsafe(no_mangle)]
pub extern "system" fn Java_uk_co_aylett_quiddity_connectivity_Native_networkChanged<'local>(
    _env: JNIEnv<'local>,
    _class: JClass<'local>,
) {
    // A panic must not unwind into the JVM.
    drop(catch_unwind(|| {
        tauri::async_runtime::spawn(process::network_changed());
    }));
}

/// The JVM and the plugin's `Native` class, kept so that the library can call
/// `Native.setMulticast` from its own threads: a thread the library made can't
/// look a class up by name (it has no app class loader), so the class is kept
/// from a call that Java made.
static NATIVE: OnceLock<(JavaVM, GlobalRef)> = OnceLock::new();

/// The connectivity plugin has started and can be told when the endpoint is
/// listening: tells it now, since the endpoint may be up already.
#[unsafe(no_mangle)]
pub extern "system" fn Java_uk_co_aylett_quiddity_connectivity_Native_attach<'local>(
    env: JNIEnv<'local>,
    class: JClass<'local>,
) {
    // A panic must not unwind into the JVM.
    drop(catch_unwind(AssertUnwindSafe(|| {
        if let (Ok(vm), Ok(class)) = (env.get_java_vm(), env.new_global_ref(&class)) {
            // A second call (the process outlives the plugin only in tests)
            // finds the first's, which is the same JVM and class.
            drop(NATIVE.set((vm, class)));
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
    let Some((vm, class)) = NATIVE.get() else {
        return;
    };
    let Ok(mut env) = vm.attach_current_thread() else {
        return;
    };
    // SAFETY: the global reference is to a class, and outlives this borrow.
    let class = unsafe { JClass::from_raw(class.as_obj().as_raw()) };
    let held = JValue::Bool(jboolean::from(state == Multicast::Held));
    if let Err(e) = env.call_static_method(&class, "setMulticast", "(Z)V", &[held]) {
        // A Kotlin exception left pending would be thrown in the next JNI call.
        drop(env.exception_clear());
        tracing::warn!(error = %e, "couldn't tell the plugin about the multicast lock");
    }
}
