//! The key editor replaces the storyboard. Keep its distinct events available
//! on the shot ruler without rounding them to 30 fps or changing the selected key.
use super::*;
use crate::app::perf::tip;

#[derive(Clone, Copy)]
pub(super) struct Cue {
    pub(super) marker: tracks::Marker,
    pub(super) local: f64,
    pub(super) color: u32,
}

pub(super) fn for_shot(
    plan: &CutscenePlan,
    index: usize,
    duration: f64,
    tracks: &Tracks,
) -> Arc<[Cue]> {
    let shot = &plan.shots[index];
    let ms = |seconds: f64| (seconds * 1000.).round() as i64;
    tracks
        .events
        .iter()
        .filter_map(|&marker| {
            // A cue on a cut still belongs to its source shot. A neighboring
            // shot can own a different cue on that very same Timeline tick.
            let owner = match marker.lane {
                Lane::Camera => return None,
                Lane::Voice => &plan.audio.get(marker.index)?.shot,
                Lane::Animation => &plan.animations.get(marker.index)?.shot,
                Lane::Dialogue | Lane::Signal => &plan.signals.get(marker.index)?.shot,
            };
            if owner != &shot.id || !(shot.start..=shot.end).contains(&marker.time) {
                return None;
            }
            // Invert ShotPlan::project_camera_keys. The authored endpoint is
            // unrounded. Blend pre-roll is on the clip clock, never the edit clock.
            let local = if ms(marker.time) == ms(shot.end) {
                duration
            } else {
                (ms(marker.time) - ms(shot.start)) as f64 / 1000.
            };
            let color = if marker.trigger(plan).is_some() {
                tracks::TRIGGER
            } else {
                marker.style().1
            };
            Some(Cue {
                marker,
                local,
                color,
            })
        })
        .collect()
}

impl Session {
    pub(super) fn current_cue(&self) -> Option<usize> {
        self.cue.filter(|&i| {
            self.cues
                .get(i)
                .is_some_and(|cue| cue.local == self.frame.cursor)
        })
    }

    pub(super) fn adjacent_cue(&self, previous: bool) -> Option<usize> {
        let cursor = self.frame.cursor;
        let i = match (self.current_cue(), previous) {
            (Some(i), true) => i.checked_sub(1)?,
            (Some(i), false) => i + 1,
            (None, true) => self
                .cues
                .partition_point(|c| c.local <= cursor)
                .checked_sub(1)?,
            (None, false) => self.cues.partition_point(|c| c.local < cursor),
        };
        (i < self.cues.len()).then_some(i)
    }

    pub(super) fn cue_strip(&self, _transport: &Transport, cx: &mut Context<StudioApp>) -> Div {
        let (label, color) = if let Some(i) = self.current_cue() {
            let cue = self.cues[i];
            let m = cue.marker;
            let category = if m.trigger(&self.original).is_some() {
                "◆"
            } else {
                m.style().0
            };
            (
                format!(
                    "{}/{} · {category} {} · {:.3} s on Timeline",
                    i + 1,
                    self.cues.len(),
                    m.title(&self.original),
                    m.time
                ),
                cue.color,
            )
        } else {
            (
                format!("{} cues · Click a tick to seek", self.cues.len()),
                MUTED,
            )
        };
        let navigate = |previous, id: &'static str, caption: &'static str| {
            let index = self.adjacent_cue(previous);
            let revision = self.revision.clone();
            let b = button(id, caption, ACCENT);
            // Trim controls are not mounted in the camera editor. Reuse
            // their slots only while the dedicated cue replay is armed.
            #[cfg(debug_assertions)]
            let b = b.when(std::env::var_os("MAGS_CAMERA_CUES").is_some(), |b| {
                b.relative()
                    .child(_transport.target(if previous { 4 } else { 5 }))
            });
            b.flex_none()
                .tooltip(tip(if previous {
                    "Previous cue in this shot"
                } else {
                    "Next cue in this shot"
                }))
                .when(index.is_none(), |b| b.opacity(0.45).cursor_default())
                .when_some(index, |b, i| {
                    b.on_click(cx.listener(move |app, _, w, cx| {
                        if app.cutscene_ui.transport.current_camera(&revision) {
                            w.focus(&app.focus, cx);
                            app.cue_action(Act::Key(Action::Cue(i)), cx);
                        }
                    }))
                })
        };
        let hint = format!(
            "{label}\nClick the ruler to seek by frame or a colored tick to seek by cue. \
             Use Insert here or Move here to align a key."
        );
        div()
            .flex()
            .items_center()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(navigate(true, "camera-cue-prev", "‹ Cue"))
            .child(
                div()
                    .id("camera-cue")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(color))
                    .tooltip(tip(hint))
                    .child(label),
            )
            .child(navigate(false, "camera-cue-next", "Cue ›"))
    }
}
