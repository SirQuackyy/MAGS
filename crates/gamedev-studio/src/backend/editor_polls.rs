//! Lifetime of periodic Unity status reads, shared by all this desktop's
//! connections. No project path, mailbox handle, command or reply is retained.
use std::{
    future::Future,
    time::{Duration, Instant},
};
use tokio::sync::watch;

// Older peers can have a 45 s play_mode timeout. Neither that timeout nor
// the number of views should determine how long it takes to exit MAGS.
const BUDGET: Duration = Duration::from_millis(750);

#[derive(Clone, Copy, Default)]
struct State {
    deadline: Option<Instant>,
    pending: usize,
    failed: usize,
}

#[derive(Clone)]
pub(crate) struct EditorPolls(watch::Sender<State>);

impl Default for EditorPolls {
    fn default() -> Self {
        Self(watch::channel(State::default()).0)
    }
}

struct Read<'a> {
    polls: &'a EditorPolls,
    complete: bool,
}

impl Drop for Read<'_> {
    fn drop(&mut self) {
        self.polls.0.send_modify(|state| {
            state.pending -= 1;
            // Cancellation is not evidence of a completed read. Previously
            // delivered errors stay with the normal connection history.
            if !self.complete && state.deadline.is_some() {
                state.failed += 1;
            }
        });
    }
}

impl EditorPolls {
    // The original worker alone awaits its original request, including
    // identity checks and receipt handling. Never race it against a timer.
    pub(crate) async fn monitor<T, E>(
        &self,
        read: impl Future<Output = Result<T, E>>,
    ) -> Option<Result<T, E>> {
        // Admission and retirement share one lock, never held across await.
        if !self.0.send_if_modified(|state| {
            if state.deadline.is_some() {
                return false;
            }
            state.pending += 1;
            true
        }) {
            return None;
        }
        let mut guard = Read {
            polls: self,
            complete: false,
        };
        let result = read.await;
        guard.complete = result.is_ok();
        // Release the permit before any send to a potentially closed GPUI
        // update channel. A bridge error must still reach the caller.
        Some(result)
    }

    /// Stop admission immediately when the platform announces quit, before
    /// GPUI drops the windows. A second hook cannot renew the budget.
    pub(crate) fn retire(&self) -> Closing {
        self.0.send_if_modified(|state| {
            if state.deadline.is_some() {
                return false;
            }
            state.deadline = Some(Instant::now() + BUDGET);
            true
        });
        Closing(self.0.subscribe())
    }
}

pub(crate) struct Closing(watch::Receiver<State>);

impl Closing {
    pub(crate) fn remaining(&self) -> Duration {
        self.0
            .borrow()
            .deadline
            .unwrap()
            .saturating_duration_since(Instant::now())
    }

    async fn observe(mut self, timeout: impl Future<Output = ()>) -> State {
        let pending = self.0.borrow().pending;
        if pending > 0 && !self.remaining().is_zero() {
            tokio::select! {
                biased;
                _ = self.0.wait_for(|state| state.pending == 0) => {}
                _ = timeout => {}
            }
        }
        let state = *self.0.borrow();
        state
    }

    pub(crate) async fn finish(self, timeout: impl Future<Output = ()>) {
        let state = self.observe(timeout).await;
        if state.pending > 0 || state.failed > 0 {
            // No project, request ID or raw Editor error in shutdown logs.
            tracing::warn!(
                pending = state.pending,
                failed = state.failed,
                "Unity status reads were not confirmed during desktop shutdown"
            );
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod mailbox;
