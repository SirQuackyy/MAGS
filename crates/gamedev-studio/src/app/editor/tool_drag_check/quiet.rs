//! Before the first pointer command, allow a briefly held modifier or
//! unfinished shortcut to clear. A loss of ownership is always terminal.
#[derive(Clone, Copy)]
pub(super) struct Sample {
    pub(super) app: i32,
    pub(super) lost: bool,
    pub(super) active: bool,
    pub(super) owner: bool,
    pub(super) pending: bool,
    pub(super) modified: bool,
}

impl Sample {
    fn foreground(self) -> Result<(), &'static str> {
        if self.app < 0 {
            return Err("application resigned or focus observer unavailable");
        }
        if self.app != 1 {
            return Err("application has no active key window");
        }
        if self.lost {
            return Err("window activation was lost");
        }
        if !self.active {
            return Err("inactive GPUI window");
        }
        if !self.owner {
            return Err("another window owns input");
        }
        Ok(())
    }

    pub(super) fn idle(self) -> Result<(), &'static str> {
        self.foreground()?;
        if self.pending {
            return Err("pending GPUI shortcut");
        }
        if self.modified {
            return Err("modifier held");
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct FirstPress {
    first_quiet: Option<u128>,
    samples: usize,
}

impl FirstPress {
    pub(super) fn ready(
        &mut self,
        elapsed_ms: u128,
        sample: Sample,
        typed: bool,
    ) -> Result<bool, &'static str> {
        sample.foreground()?;
        if typed {
            return Err("keyboard input before first press");
        }
        if elapsed_ms >= 2200 {
            sample.idle()?;
            return Err("unstable input before first press");
        }
        if sample.pending || sample.modified {
            *self = Self::default();
            return Ok(false);
        }
        self.samples += 1;
        let since = *self.first_quiet.get_or_insert(elapsed_ms);
        Ok(self.samples >= 3 && elapsed_ms.saturating_sub(since) >= 160)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const READY: Sample = Sample {
        app: 1,
        lost: false,
        active: true,
        owner: true,
        pending: false,
        modified: false,
    };
    #[test]
    fn first_tool_press_requires_consecutive_quiet_samples_and_bounded_delay() {
        let mut press = FirstPress::default();
        for (ms, s) in [
            (0, READY),
            (90, READY),
            (
                180,
                Sample {
                    pending: true,
                    ..READY
                },
            ),
            (270, READY),
            (
                360,
                Sample {
                    modified: true,
                    ..READY
                },
            ),
            (450, READY),
            (540, READY),
            (550, READY),
        ] {
            assert_eq!(press.ready(ms, s, false), Ok(false));
        }
        assert_eq!(press.ready(630, READY, false), Ok(true));
        assert!(press.ready(2200, READY, false).is_err());
        assert_eq!(
            press.ready(
                2201,
                Sample {
                    pending: true,
                    ..READY
                },
                false
            ),
            Err("pending GPUI shortcut")
        );
        assert_eq!(
            press.ready(
                2300,
                Sample {
                    modified: true,
                    ..READY
                },
                false
            ),
            Err("modifier held")
        );
    }

    #[test]
    fn first_tool_press_never_waits_out_a_blur_or_external_keypress() {
        for s in [
            Sample { app: -1, ..READY },
            Sample { app: 0, ..READY },
            Sample { app: 2, ..READY },
            Sample {
                active: false,
                ..READY
            },
            Sample {
                lost: true,
                ..READY
            },
            Sample {
                owner: false,
                ..READY
            },
        ] {
            let mut press = FirstPress::default();
            assert_eq!(press.ready(0, READY, false), Ok(false));
            assert!(press
                .ready(
                    90,
                    Sample {
                        modified: true,
                        ..s
                    },
                    false
                )
                .is_err());
            assert!(s.idle().is_err());
        }
        let mut press = FirstPress::default();
        assert!(press.ready(30, READY, true).is_err());
    }

    #[test]
    fn after_startup_every_tool_gesture_requires_immediate_idle() {
        assert!(READY.idle().is_ok());
        assert!(Sample {
            pending: true,
            ..READY
        }
        .idle()
        .is_err());
        assert!(Sample {
            modified: true,
            ..READY
        }
        .idle()
        .is_err());
    }
}
