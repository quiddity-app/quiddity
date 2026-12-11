//! Whether the endpoint is listening, which on Android is when the multicast
//! lock is held (`plugins/connectivity`): the wifi chip drops the multicast
//! packets mDNS lookup needs unless an app holds it, and holding it costs
//! battery, so it is held for as long as the endpoint is up and no longer.
//!
//! The state is kept here as well as told to Kotlin, since the endpoint may
//! come up before the plugin has started and asked (`android::attach`).

use std::sync::{Mutex, PoisonError};

/// What the lock should be doing: held while any endpoint is listening.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Multicast {
    Held,
    Released,
}

/// How many endpoints are listening. Two can overlap, when a graph is
/// switched while the one before is still closing, so the lock goes when the
/// last one does and not the first. Told to Kotlin under the lock, so that what
/// it hears is in the order it happened.
static LISTENING: Mutex<usize> = Mutex::new(0);

fn state(listening: usize) -> Multicast {
    if listening > 0 {
        Multicast::Held
    } else {
        Multicast::Released
    }
}

/// An endpoint has come up. Does nothing more than count it where there is no
/// Android to tell.
pub fn up() {
    let mut listening = LISTENING.lock().unwrap_or_else(PoisonError::into_inner);
    *listening += 1;
    tell(state(*listening));
}

/// An endpoint has gone.
pub fn down() {
    let mut listening = LISTENING.lock().unwrap_or_else(PoisonError::into_inner);
    *listening = listening.saturating_sub(1);
    tell(state(*listening));
}

/// Tells the plugin what the endpoints last said, for when it has started
/// and asked. Under the lock, like [`up`] and [`down`], so that it is in order
/// with them: a snapshot taken first and told afterwards could set the lock
/// again after the last endpoint had gone.
#[cfg(any(target_os = "android", test))]
pub fn replay() {
    let listening = LISTENING.lock().unwrap_or_else(PoisonError::into_inner);
    tell(state(*listening));
}

/// What the endpoints last said.
#[cfg(test)]
fn current() -> Multicast {
    state(*LISTENING.lock().unwrap_or_else(PoisonError::into_inner))
}

#[cfg(target_os = "android")]
fn tell(state: Multicast) {
    crate::android::set_multicast(state);
}

#[cfg(not(target_os = "android"))]
const fn tell(_state: Multicast) {}

#[cfg(test)]
mod tests {
    use super::*;

    /// One test, since the count is the process's and tests run together.
    #[test]
    fn is_held_until_the_last_endpoint_goes() {
        up();
        up();
        assert_eq!(current(), Multicast::Held);
        down();
        assert_eq!(current(), Multicast::Held, "one is still listening");
        down();
        assert_eq!(current(), Multicast::Released);
        down();
        assert_eq!(current(), Multicast::Released, "never below none");
        replay();
        assert_eq!(current(), Multicast::Released, "telling changes nothing");
    }
}
