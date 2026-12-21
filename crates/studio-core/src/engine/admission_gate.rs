//! Atomically exclude new reservations while transferring a project.
//! Older reservations must publish their owner in the scheduler's protected
//! sets (or abandon admission) before a handoff may report idle.
use super::gate_atomic::{AtomicUsize, Ordering};

const CLOSED: usize = 1 << (usize::BITS - 1);
const REOPENING: usize = CLOSED >> 1;

#[derive(Default)]
pub(super) struct AdmissionGate(AtomicUsize);

pub(super) struct Admission<'a>(&'a AdmissionGate);

impl AdmissionGate {
    pub(super) fn enter(&self) -> Option<Admission<'_>> {
        let mut observed = self.0.load(Ordering::Acquire);
        loop {
            if observed >= REOPENING - 1 {
                return None;
            }
            match self.0.compare_exchange(
                observed, observed + 1, Ordering::AcqRel, Ordering::Acquire,
            ) {
                Ok(_) => return Some(Admission(self)),
                Err(next) => observed = next,
            }
        }
    }

    pub(super) fn close(&self) -> bool {
        self.0.fetch_or(CLOSED, Ordering::AcqRel) & CLOSED == 0
    }
    pub(super) fn idle(&self) -> bool {
        self.0.load(Ordering::Acquire) == 0
    }
    pub(super) fn close_if_idle(&self) -> bool {
        self.0.compare_exchange(0, CLOSED, Ordering::AcqRel, Ordering::Acquire).is_ok()
    }
    pub(super) fn begin_reopen(&self) -> bool {
        self.0
            .try_update(Ordering::AcqRel, Ordering::Acquire, |state| {
                (state & (CLOSED | REOPENING) == CLOSED).then_some(state | REOPENING)
            })
            .is_ok()
    }
    pub(super) fn reopen(&self) {
        self.0.fetch_and(!(CLOSED | REOPENING), Ordering::AcqRel);
    }
    pub(super) fn closed(&self) -> bool {
        self.0.load(Ordering::Acquire) & CLOSED != 0
    }
    pub(super) fn settled(&self) -> bool {
        self.0.load(Ordering::Acquire) == CLOSED
    }
}

impl Drop for Admission<'_> {
    fn drop(&mut self) {
        self.0.0.fetch_sub(1, Ordering::Release);
    }
}
