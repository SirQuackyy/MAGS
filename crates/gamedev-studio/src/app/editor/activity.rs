//! The socket worker must stop renewing a held key if the UI thread stalls.
//! A redraw of the same Game frame does not count as a new frame.
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::time::Instant;

const GAME: u8 = 64;
const CAPTURE: u8 = 128;
const IDLE: u8 = 32;
const INPUT_LEASE_MS: u64 = 450;
const HIDDEN_MS: u64 = 1_200;

pub(super) struct Activity {
    start: Instant,
    painted: AtomicU64,
    game_time: AtomicU64,
    game_sequence: AtomicU64,
}
impl Default for Activity {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            painted: AtomicU64::new(0),
            game_time: AtomicU64::new(0),
            game_sequence: AtomicU64::new(0),
        }
    }
}
impl Activity {
    fn elapsed(&self) -> u64 {
        self.start.elapsed().as_millis() as u64 + 1
    }
    pub(super) fn mark(&self, game: Option<u64>) {
        self.mark_at(game, self.elapsed());
    }
    fn mark_at(&self, game: Option<u64>, ms: u64) {
        self.painted.store(ms, Ordering::Release);
        if let Some(seq) = game {
            if self.game_sequence.swap(seq, Ordering::AcqRel) != seq {
                self.game_time.store(ms, Ordering::Release);
            }
        }
    }
    #[cfg(unix)]
    pub(super) fn packet(&self, keys: &AtomicU8, supports_idle: bool) -> u8 {
        self.packet_at(keys, supports_idle, self.elapsed())
    }
    fn packet_at(&self, keys: &AtomicU8, supports_idle: bool, ms: u64) -> u8 {
        let state = keys.load(Ordering::Acquire);
        let last = self.game_time.load(Ordering::Acquire);
        let hidden = ms.saturating_sub(self.painted.load(Ordering::Acquire)) >= HIDDEN_MS;
        let expired = last == 0 || ms.saturating_sub(last) >= INPUT_LEASE_MS;
        if (expired || hidden) && state & CAPTURE != 0 {
            // Clear direction bits as well as capture. A later frame must not
            // resume an interrupted gesture without another deliberate click.
            keys.fetch_and(GAME, Ordering::AcqRel);
        }
        if hidden && supports_idle {
            return IDLE;
        }
        if expired || hidden || state & CAPTURE == 0 {
            state & GAME
        } else {
            state
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicate_game_paint_cannot_renew_input_after_a_stall() {
        let a = Activity::default();
        let keys = AtomicU8::new(GAME | CAPTURE | 1);
        a.mark_at(Some(1), 10);
        assert_eq!(a.packet_at(&keys, true, 459), GAME | CAPTURE | 1);
        a.mark_at(Some(1), 460);
        a.mark_at(None, 460);
        assert_eq!(a.packet_at(&keys, true, 460), GAME);
        a.mark_at(Some(2), 480);
        assert_eq!(a.packet_at(&keys, true, 481), GAME);
        keys.store(GAME | CAPTURE | 8, Ordering::Release);
        assert_eq!(a.packet_at(&keys, true, 482), GAME | CAPTURE | 8);
    }
    #[test]
    fn idle_control_requires_capability_and_a_new_paint_resumes_preview() {
        let a = Activity::default();
        let keys = AtomicU8::new(GAME | CAPTURE | 2);
        assert_eq!(a.packet_at(&keys, false, 2000), GAME);
        assert_eq!(a.packet_at(&keys, true, 2000), IDLE);
        assert_eq!(keys.load(Ordering::Acquire), GAME);
        a.mark_at(None, 2100);
        assert_eq!(a.packet_at(&keys, true, 2101), GAME);
        keys.store(0, Ordering::Release);
        assert_eq!(a.packet_at(&keys, true, 2102), 0);
    }
}
