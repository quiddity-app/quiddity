//! Saving what was typed before the app goes away.
//!
//! The UI sends edits to the shell a moment after they are made, and the shell
//! saves them a moment after that (`quiddity_node::save_on_change`), so closing
//! the window can land in either gap. When the window or the app is asked to
//! close, the shell holds it, asks the page to push what it has (the `flush`
//! event), waits for the page's answer (the `flushed` command) for a short
//! while, saves, and only then lets go. Installing an update leaves the same
//! way (`updates.rs`).
//!
//! This holds the handshake and knows nothing about Tauri, so it is tested on
//! its own; `lib.rs` wires it to the window's events.

use std::time::Duration;

use tokio::sync::{Notify, watch};
use tracing::warn;

/// How long to wait for the page before leaving without it: a page that has
/// hung must not make the app impossible to close.
pub const GRACE: Duration = Duration::from_secs(3);

#[derive(Debug, PartialEq)]
enum Stage {
    Open,
    Asked,
    /// As `Asked`, but whoever took over ends the process, not who asked.
    TakenOver,
    Done,
}

/// What `Leaving::depart` does about a leaving already under way, once it has
/// saved.
#[derive(Debug, PartialEq)]
pub enum UnderWay {
    /// Lets it end the process, as it was going to.
    Finishes,
    /// Keeps it from ending the process, which the caller will do.
    HandsOver,
}

/// What a request to leave should do.
#[derive(Debug, PartialEq)]
enum Begin {
    /// Hold it, and ask the page to flush: this is the first request.
    Ask,
    /// Hold it: the page has been asked, and will be let go when it answers.
    Wait,
    /// Let it through: everything has been saved.
    Go,
}

/// What the shell does to leave, so that the order it does it in can be tested
/// without a window.
pub trait Departure {
    /// Why the page couldn't be asked.
    type Error: std::fmt::Display;

    /// Asks the page to push what it has and answer (`Leaving::answered`).
    fn ask(&self) -> Result<(), Self::Error>;
    /// Stops whatever else writes to the graph, and waits for it, so that
    /// nothing is written after the save.
    async fn stop_writers(&self);
    /// Writes the graph out.
    fn save(&self);
    /// Lets the process end, or restart. If that asks to leave again, `begin`
    /// lets it through.
    fn exit(&self);
}

/// Where the shell is in leaving.
pub struct Leaving {
    stage: watch::Sender<Stage>,
    answered: Notify,
}

impl Default for Leaving {
    fn default() -> Self {
        Self {
            stage: watch::Sender::new(Stage::Open),
            answered: Notify::new(),
        }
    }
}

impl Leaving {
    /// Called for each request to close or exit: `prevent` holds it, and
    /// `start` begins leaving, which is only the first request's to do. A
    /// request that comes once everything is saved is let through.
    pub fn request(&self, prevent: impl FnOnce(), start: impl FnOnce()) {
        match self.begin() {
            Begin::Go => {}
            Begin::Wait => prevent(),
            Begin::Ask => {
                prevent();
                start();
            }
        }
    }

    fn begin(&self) -> Begin {
        let mut begin = Begin::Ask;
        self.stage.send_modify(|stage| match stage {
            Stage::Open => *stage = Stage::Asked,
            Stage::Asked | Stage::TakenOver => begin = Begin::Wait,
            Stage::Done => begin = Begin::Go,
        });
        begin
    }

    /// Leaves for a reason of the shell's own, rather than a request it could
    /// hold. If the app is being left already, this returns once that has
    /// saved everything, and `under_way` says which of them then ends the
    /// process.
    pub async fn depart<D: Departure>(&self, grace: Duration, to: &D, under_way: UnderWay) {
        match self.begin() {
            Begin::Ask => self.leave(grace, to).await,
            Begin::Wait | Begin::Go => {
                if under_way == UnderWay::HandsOver {
                    self.stage.send_modify(|stage| {
                        if *stage == Stage::Asked {
                            *stage = Stage::TakenOver;
                        }
                    });
                }
                let mut stage = self.stage.subscribe();
                // It can't be closed: `self` holds the sender.
                drop(stage.wait_for(|stage| *stage == Stage::Done).await);
            }
        }
    }

    /// Whether everything has been saved and the page let go, after which the
    /// process has to end: nothing more is saved.
    pub fn done(&self) -> bool {
        *self.stage.borrow() == Stage::Done
    }

    /// The page has pushed everything it had. An answer nobody asked for is
    /// ignored, so that it can't cut a later wait short.
    pub fn answered(&self) {
        match *self.stage.borrow() {
            Stage::Asked | Stage::TakenOver => self.answered.notify_one(),
            Stage::Open | Stage::Done => {}
        }
    }

    /// Waits for the page's answer, or `grace`, whichever is first.
    pub async fn wait(&self, grace: Duration) {
        // A timeout is the page not answering, which is what `grace` is for.
        drop(tokio::time::timeout(grace, self.answered.notified()).await);
    }

    /// Asks the page to flush, waits for it (unless it couldn't be asked), saves,
    /// and exits, unless that has been taken over. The save comes after the
    /// wait, so it holds what the page sent.
    pub async fn leave<D: Departure>(&self, grace: Duration, to: &D) {
        match to.ask() {
            Ok(()) => self.wait(grace).await,
            Err(e) => warn!(error = %e, "couldn't ask the page to save before leaving"),
        }
        to.stop_writers().await;
        to.save();
        if self.finish() != Stage::TakenOver {
            to.exit();
        }
    }

    /// Everything is saved: further requests go through. Returns the stage it
    /// was at.
    fn finish(&self) -> Stage {
        self.stage.send_replace(Stage::Done)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[test]
    fn a_request_is_held_and_only_the_first_starts_leaving() {
        let leaving = Leaving::default();
        let (mut held, mut started) = (0, 0);
        for _ in 0..3 {
            leaving.request(|| held += 1, || started += 1);
        }
        assert_eq!((held, started), (3, 1));
        leaving.finish();
        leaving.request(|| held += 1, || started += 1);
        assert_eq!((held, started), (3, 1));
    }

    #[test]
    fn only_the_first_request_asks_and_a_finished_one_goes() {
        let leaving = Leaving::default();
        assert_eq!(leaving.begin(), Begin::Ask);
        assert_eq!(leaving.begin(), Begin::Wait);
        leaving.finish();
        assert_eq!(leaving.begin(), Begin::Go);
    }

    /// Records what it was told to do, and answers the page's question as told.
    struct Recorder<'a> {
        leaving: &'a Leaving,
        steps: Mutex<Vec<&'static str>>,
        answers: bool,
        asks: bool,
    }

    impl Departure for Recorder<'_> {
        type Error = &'static str;

        fn ask(&self) -> Result<(), Self::Error> {
            self.steps.lock().unwrap().push("ask");
            if self.answers {
                self.leaving.answered();
            }
            if self.asks { Ok(()) } else { Err("no window") }
        }

        async fn stop_writers(&self) {
            self.steps.lock().unwrap().push("stop");
        }

        fn save(&self) {
            self.steps.lock().unwrap().push("save");
        }

        fn exit(&self) {
            self.steps.lock().unwrap().push("exit");
            // What the real exit does: ask again, and be let through.
            assert_eq!(self.leaving.begin(), Begin::Go);
        }
    }

    async fn left(answers: bool, asks: bool) -> (Vec<&'static str>, Duration) {
        let leaving = Leaving::default();
        assert_eq!(leaving.begin(), Begin::Ask);
        let to = Recorder {
            leaving: &leaving,
            steps: Mutex::new(vec![]),
            answers,
            asks,
        };
        let start = tokio::time::Instant::now();
        leaving.leave(GRACE, &to).await;
        (to.steps.into_inner().unwrap(), start.elapsed())
    }

    #[tokio::test(start_paused = true)]
    async fn leaving_asks_then_saves_then_exits() {
        let (steps, took) = left(true, true).await;
        assert_eq!(steps, ["ask", "stop", "save", "exit"]);
        assert!(took < GRACE);
    }

    #[tokio::test(start_paused = true)]
    async fn leaving_saves_and_exits_after_the_grace_if_the_page_is_silent() {
        let (steps, took) = left(false, true).await;
        assert_eq!(steps, ["ask", "stop", "save", "exit"]);
        assert_eq!(took, GRACE);
    }

    #[tokio::test(start_paused = true)]
    async fn leaving_does_not_wait_for_a_page_it_could_not_ask() {
        let (steps, took) = left(false, false).await;
        assert_eq!(steps, ["ask", "stop", "save", "exit"]);
        assert_eq!(took, Duration::ZERO);
    }

    /// Installing an update while the window is being closed must not let the
    /// installer end the process before the close has saved.
    #[tokio::test(start_paused = true)]
    async fn departing_leaves_once_and_waits_for_a_leaving_under_way() {
        let leaving = Leaving::default();
        let to = Recorder {
            leaving: &leaving,
            steps: Mutex::new(vec![]),
            answers: false,
            asks: true,
        };
        assert_eq!(leaving.begin(), Begin::Ask);
        let start = tokio::time::Instant::now();
        assert!(!leaving.done());
        let second = async {
            leaving.depart(GRACE, &to, UnderWay::Finishes).await;
            assert!(leaving.done());
            start.elapsed()
        };
        let ((), took) = tokio::join!(leaving.leave(GRACE, &to), second);
        assert_eq!(took, GRACE);
        leaving.depart(GRACE, &to, UnderWay::HandsOver).await;
        assert_eq!(*to.steps.lock().unwrap(), ["ask", "stop", "save", "exit"]);
    }

    /// The Windows installer is started once everything is saved, so a close
    /// under way must leave the process running for it. The page's answer still
    /// counts.
    #[tokio::test(start_paused = true)]
    async fn a_leaving_that_is_taken_over_saves_and_does_not_exit() {
        let leaving = Leaving::default();
        assert_eq!(leaving.begin(), Begin::Ask);
        let to = Recorder {
            leaving: &leaving,
            steps: Mutex::new(vec![]),
            answers: false,
            asks: true,
        };
        let start = tokio::time::Instant::now();
        tokio::join!(
            leaving.leave(GRACE, &to),
            leaving.depart(GRACE, &to, UnderWay::HandsOver),
            async {
                assert_eq!(leaving.begin(), Begin::Wait);
                leaving.answered();
            }
        );
        assert!(start.elapsed() < GRACE);
        assert!(leaving.done());
        assert_eq!(*to.steps.lock().unwrap(), ["ask", "stop", "save"]);
    }

    #[tokio::test(start_paused = true)]
    async fn waiting_ends_at_the_answer_even_if_it_came_first() {
        let leaving = Leaving::default();
        assert_eq!(leaving.begin(), Begin::Ask);
        leaving.answered();
        let start = tokio::time::Instant::now();
        leaving.wait(GRACE).await;
        assert!(start.elapsed() < GRACE);
    }

    #[tokio::test(start_paused = true)]
    async fn waiting_ends_at_the_grace_without_an_answer() {
        let leaving = Leaving::default();
        assert_eq!(leaving.begin(), Begin::Ask);
        let start = tokio::time::Instant::now();
        leaving.wait(GRACE).await;
        assert_eq!(start.elapsed(), GRACE);
    }

    #[tokio::test(start_paused = true)]
    async fn an_answer_nobody_asked_for_does_not_shorten_a_later_wait() {
        let leaving = Leaving::default();
        leaving.answered();
        assert_eq!(leaving.begin(), Begin::Ask);
        let start = tokio::time::Instant::now();
        leaving.wait(GRACE).await;
        assert_eq!(start.elapsed(), GRACE);
    }
}
