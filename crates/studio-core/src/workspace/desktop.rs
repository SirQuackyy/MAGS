//! The desktop pump can wake after a switch. Keep full events in the producing
//! Studio slot until its GPUI draft is active. The shared queue carries only
//! global events and the existing, project-labelled background notifications.
use super::*;
use async_channel::{Receiver, Sender};
use std::collections::VecDeque;

const BATCH: usize = 4096;

#[derive(Clone)]
pub struct DesktopEvents {
    global: events::EventRx,
    wake: Receiver<()>,
}

impl DesktopEvents {
    /// Consume notifications when running without a desktop event consumer.
    pub fn discard_pending(&self) {
        for _ in 0..BATCH {
            if self.global.try_recv().is_err() {
                break;
            }
        }
        let _ = self.wake.try_recv();
    }

    /// A wake contains no project data. Resolve the foreground slot only on
    /// the UI thread, after the backend and its UI have completed handoff.
    pub async fn next_batch(&self) -> Option<Vec<StudioEvent>> {
        let mut batch = vec![];
        tokio::select! {
            first = self.global.recv() => batch.push(first.ok()?),
            ready = self.wake.recv() => ready.ok()?,
        }
        while batch.len() < BATCH {
            let Ok(event) = self.global.try_recv() else {
                break;
            };
            batch.push(event);
        }
        Some(batch)
    }
}

pub(super) struct Inbox {
    events: Mutex<VecDeque<StudioEvent>>,
    wake: Sender<()>,
}

impl Inbox {
    pub(super) fn new(wake: &Sender<()>) -> Arc<Self> {
        Arc::new(Self {
            events: Default::default(),
            wake: wake.clone(),
        })
    }

    /// Resolve active status under the same lock as deactivation and drain.
    pub(super) fn route(
        &self,
        active: &AtomicBool,
        project: &str,
        event: StudioEvent,
    ) -> Option<StudioEvent> {
        let mut events = self.events.lock();
        if !active.load(Ordering::SeqCst) {
            return background_event(project, &event);
        }
        events.push_back(event);
        // The signal is coalesced. Every original event remains in the inbox.
        let _ = self.wake.try_send(());
        None
    }

    pub(super) fn leave(&self, active: &AtomicBool, project: &str, ui: &EventTx) {
        let mut events = self.events.lock();
        active.store(false, Ordering::SeqCst);
        // Exactly the same policy as if each notification arrived one tick
        // later. Committed tasks, gates, reviews and merges stay in the
        // originating database and are reloaded when its draft is restored.
        for event in events.drain(..) {
            if let Some(notice) = background_event(project, &event) {
                // for_desktop creates an unbounded global queue. A failed send
                // therefore means its last receiver has shut down.
                let _ = ui.try_send(notice);
            }
        }
    }

    fn drain(&self) -> Vec<StudioEvent> {
        let mut events = self.events.lock();
        let count = events.len().min(BATCH);
        let batch = events.drain(..count).collect();
        if !events.is_empty() {
            let _ = self.wake.try_send(());
        }
        batch
    }
}

impl Engines {
    /// Opt-in desktop event policy. Other hosts keep their existing channel.
    pub fn for_desktop() -> (Self, EventTx, DesktopEvents) {
        let (tx, global) = events::channel();
        let (ready, wake) = async_channel::bounded(1);
        let mut engines = Self::new(tx.clone());
        engines.wake = Some(ready);
        (engines, tx, DesktopEvents { global, wake })
    }

    /// A newly opened slot may publish before the app receives SetupChanged.
    /// Keep those events queued until the exact instance has been installed.
    pub fn desktop_events(&self, owner: &Arc<Studio>) -> Vec<StudioEvent> {
        let slots = self.slots.lock();
        let Some(root) = self.active_root() else {
            return vec![];
        };
        let Some(slot) = slots.get(&root) else {
            return vec![];
        };
        if !Arc::ptr_eq(owner, &slot.studio) || !slot.active.load(Ordering::SeqCst) {
            return vec![];
        }
        slot.inbox
            .as_ref()
            .map_or_else(Vec::new, |inbox| inbox.drain())
    }
}

#[cfg(test)]
mod tests;
