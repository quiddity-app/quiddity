//! CPU-bound work, done on Rayon's pool so that it doesn't hold up an async
//! thread.

use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

#[cfg(test)]
use std::sync::mpsc;

use tokio::sync::oneshot;

/// Does `work` on Rayon's pool. A panic in it is the caller's, as it would be
/// had the caller done the work: left in the pool it would abort the app.
pub async fn offload<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let (done, result) = oneshot::channel();
    // A test's paused clock runs ahead whenever the runtime has nothing to do,
    // and it can't see the pool. It does wait for a blocking task.
    #[cfg(test)]
    let (_working, finished) = mpsc::channel::<()>();
    #[cfg(test)]
    tokio::task::spawn_blocking(move || finished.recv());
    rayon::spawn(move || drop(done.send(catch_unwind(AssertUnwindSafe(work)))));
    match result.await.expect("Rayon runs what it is given") {
        Ok(value) => value,
        Err(panic) => resume_unwind(panic),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[tokio::test]
    async fn the_work_is_done_on_the_pool() {
        let on_pool = offload(|| rayon::current_thread_index().is_some());
        assert!(on_pool.await);
    }

    #[tokio::test(start_paused = true)]
    async fn a_paused_clock_waits_for_the_pool() {
        let started = tokio::time::Instant::now();
        tokio::select! {
            () = offload(|| std::thread::sleep(Duration::from_millis(50))) => {}
            () = tokio::time::sleep(Duration::from_secs(1)) => panic!("the clock ran ahead"),
        }
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[tokio::test]
    #[should_panic = "oh dear"]
    async fn a_panic_reaches_the_caller() {
        offload(|| panic!("oh dear")).await;
    }
}
