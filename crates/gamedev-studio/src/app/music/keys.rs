//! Local Music navigation and transport intent. No player or device is opened here.
use crate::app::editor::shortcuts::Command;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Intent {
    Start,
    Stop,
    Select(bool),
    Mute,
    Solo,
    Intensity(bool),
}

// Cancel must never start playback. An active preview may be stopped even
// while a background job is busy, but editing, IME and confirmation own input.
pub(super) fn intent(
    cmd: Command,
    blocked: bool,
    busy: bool,
    playing_or_pending: bool,
) -> Option<Intent> {
    if blocked {
        return None;
    }
    match cmd {
        Command::Cancel | Command::PreviewPlayback if playing_or_pending => Some(Intent::Stop),
        _ if busy => None,
        Command::PreviewPlayback => Some(Intent::Start),
        Command::MusicLayer(next) => Some(Intent::Select(next)),
        Command::MusicMute => Some(Intent::Mute),
        Command::MusicSolo => Some(Intent::Solo),
        Command::Row(up) | Command::Branch(up) => Some(Intent::Intensity(up)),
        _ => None,
    }
}

// A cue, stinger or other non-layer starts at the nearest end of this cue.
// Clamp at the edges so holding a key never cycles back to an unrelated stem.
pub(super) fn adjacent(total: usize, selected: Option<usize>, next: bool) -> Option<usize> {
    let last = total.checked_sub(1)?;
    match selected {
        None => Some(if next { 0 } else { last }),
        Some(i) if i > last => None,
        Some(i) => Some(if next {
            (i + 1).min(last)
        } else {
            i.saturating_sub(1)
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layers_enter_from_either_end_and_never_wrap() {
        assert_eq!(adjacent(0, None, true), None);
        assert_eq!(adjacent(1, None, false), Some(0));
        assert_eq!(adjacent(3, None, true), Some(0));
        assert_eq!(adjacent(3, None, false), Some(2));
        assert_eq!(adjacent(3, Some(0), true), Some(1));
        assert_eq!(adjacent(3, Some(0), false), Some(0));
        assert_eq!(adjacent(3, Some(2), true), Some(2));
        assert_eq!(adjacent(3, Some(2), false), Some(1));
        assert_eq!(adjacent(3, Some(usize::MAX), true), None);
    }

    #[test]
    fn cancel_only_stops_an_existing_preview_and_busy_cannot_start_a_new_one() {
        for busy in [true, false] {
            assert_eq!(intent(Command::Cancel, false, busy, false), None);
            for cmd in [Command::Cancel, Command::PreviewPlayback] {
                assert_eq!(intent(cmd, false, busy, true), Some(Intent::Stop));
            }
        }
        assert_eq!(intent(Command::PreviewPlayback, false, true, false), None);
        assert_eq!(
            intent(Command::PreviewPlayback, false, false, false),
            Some(Intent::Start)
        );
        assert_eq!(intent(Command::Play, false, false, false), None);
    }

    #[test]
    fn text_and_modal_ownership_take_priority_over_every_preview_action() {
        for cmd in [
            Command::PreviewPlayback,
            Command::Cancel,
            Command::MusicMute,
            Command::MusicSolo,
            Command::MusicLayer(false),
            Command::MusicLayer(true),
            Command::Row(true),
            Command::Branch(false),
        ] {
            for pending in [false, true] {
                assert_eq!(intent(cmd, true, false, pending), None);
            }
        }
    }

    #[test]
    fn navigation_never_changes_intensity_or_gains() {
        for dir in [true, false] {
            assert_eq!(
                intent(Command::MusicLayer(dir), false, false, true),
                Some(Intent::Select(dir))
            );
            for cmd in [Command::Row(dir), Command::Branch(dir)] {
                assert_eq!(
                    intent(cmd, false, false, true),
                    Some(Intent::Intensity(dir))
                );
            }
            assert_eq!(intent(Command::MusicLayer(dir), false, true, false), None);
        }
    }
}
