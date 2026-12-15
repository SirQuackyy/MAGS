//! Own one macOS precision request for each continuous burst of Scene input.
//! A held button with no samples must not leave high precision enabled.
use std::ffi::c_void;
use std::ptr::NonNull;
use std::time::{Duration, Instant};

unsafe extern "C" {
    fn mags_scene_motion_begin() -> *mut c_void;
    fn mags_scene_motion_end(token: *mut c_void);
}

#[derive(Default)]
pub(super) struct MotionLease {
    last: Option<Instant>,
    token: Option<NonNull<c_void>>,
}

impl MotionLease {
    pub(super) fn sample(&mut self) {
        if self.last.replace(Instant::now()).is_none() {
            // SAFETY: the GPUI thread owns this lease. The ARC implementation
            // returns a retained object, or null when the power policy declines.
            self.token = NonNull::new(unsafe { mags_scene_motion_begin() });
        }
    }

    pub(super) fn update(&mut self, active: bool, now: Instant) {
        if self.last.is_some_and(|last| {
            !active || now.saturating_duration_since(last) >= Duration::from_millis(350)
        }) {
            self.end();
        }
    }

    fn end(&mut self) {
        self.last = None;
        if let Some(token) = self.token.take() {
            // SAFETY: only begin populates this slot. Taking it transfers
            // ownership back to ARC exactly once, even on disconnect or drop.
            unsafe { mags_scene_motion_end(token.as_ptr()) };
        }
    }
}

impl Drop for MotionLease {
    fn drop(&mut self) {
        self.end();
    }
}

#[test]
fn dragging_requires_recent_samples_and_a_live_connection() {
    let mut lease = MotionLease::default();
    lease.sample();
    let first = lease.token;
    lease.sample();
    assert_eq!(first, lease.token);
    let start = lease.last.unwrap();
    lease.update(true, start + Duration::from_millis(349));
    assert!(lease.last.is_some());
    lease.update(true, start + Duration::from_millis(350));
    assert!(lease.last.is_none() && lease.token.is_none());
    lease.sample();
    lease.update(false, Instant::now());
    assert!(lease.last.is_none() && lease.token.is_none());
    lease.end();
}
