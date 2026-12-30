//! CPU-bound work, done on Rayon's pool so that it doesn't hold up an async
//! thread.

use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use tokio::sync::oneshot;

/// Does `work` on Rayon's pool. A panic in it is the caller's, as it would be
/// had the caller done the work: left in the pool it would abort the process.
pub async fn offload<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let (done, result) = oneshot::channel();
    rayon::spawn(move || drop(done.send(catch_unwind(AssertUnwindSafe(work)))));
    match result.await {
        Ok(Ok(value)) => value,
        Ok(Err(panic)) => resume_unwind(panic),
        Err(e) => panic!("Rayon dropped what it was given: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_work_is_done_on_the_pool() {
        let on_pool = offload(|| rayon::current_thread_index().is_some());
        assert!(on_pool.await);
    }

    #[tokio::test]
    #[should_panic = "oh dear"]
    async fn a_panic_reaches_the_caller() {
        offload(|| panic!("oh dear")).await;
    }
}
