//! Direct camera-key inspection on the shared storyboard. Only script keys
//! are targets. Generated lead/tail holds remain thin guide ticks, and key
//! inspection never adds synthetic events to the ordinary cue order.
use super::*;
use crate::app::perf::tip;

#[cfg(test)]
mod tests;

const COLOR: u32 = 0x75e1d5;
const TOP: f32 = 10.;
const BOTTOM: f32 = 18.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Mark {
    pub shot: usize,
    pub index: usize,
    count: usize,
    pub local: f64,
    pub offset: [f64; 3],
    pub time: f64,
}

#[derive(Default, Clone)]
pub(super) struct KeyLane {
    bytes: Option<Arc<str>>,
    marks: Arc<[Mark]>,
    pub(super) selected: Option<usize>,
}

impl KeyLane {
    fn collect(text: &str, p: &CutscenePlan) -> Option<Vec<Mark>> {
        let script = cutscene::parse(text).ok()?;
        if !script.shots.iter().any(|s| !s.camera_keys.is_empty())
            || cutscene::plan(&script, &p.name).ok().as_ref() != Some(p)
        {
            return None;
        }
        let ms = |s: f64| (s * 1000.).round() as i64;
        let mut marks = vec![];
        for (i, s) in script.shots.iter().enumerate() {
            let Some(first) = s.camera_keys.first() else {
                continue;
            };
            let shot = p.shots.get(i)?;
            let clip = ms(shot.clip_start);
            // Match project_camera_keys' generated lead, including a key
            // authored at local zero after a pre-roll. Never infer ownership
            // by value: a camera may hold identical XYZ through several keys.
            let skip = usize::from(clip < ms(shot.start) || ms(first.t) > 0);
            for (index, key) in s.camera_keys.iter().enumerate() {
                let projected = shot.camera.keys.get(skip + index)?;
                let time = (clip + ms(projected.t)) as f64 / 1000.;
                if projected.offset != key.offset || time < shot.start || time > shot.end {
                    return None;
                }
                marks.push(Mark {
                    shot: i,
                    index,
                    count: s.camera_keys.len(),
                    time,
                    local: key.t,
                    offset: key.offset,
                });
            }
        }
        Some(marks)
    }

    pub(super) fn refresh(&mut self, saved: Option<&Arc<str>>, plan: &CutscenePlan) {
        if self.bytes.as_ref() == saved {
            return;
        }
        self.bytes = saved.cloned();
        self.marks = saved
            .and_then(|s| Self::collect(s, plan))
            .unwrap_or_default()
            .into();
        self.selected = None;
    }

    pub(super) fn current(&self) -> Option<Mark> {
        self.marks.get(self.selected?).copied()
    }

    pub(super) fn visible(&self) -> bool {
        !self.marks.is_empty()
    }

    // Only the lower band of the Camera row is for authored keys. Preserve
    // shot-start selection above it, even at a shared endpoint.
    pub(super) fn hit(&self, y: f32, at: f64, tolerance: f64) -> Option<usize> {
        if !(TOP..BOTTOM).contains(&y)
            || !at.is_finite()
            || !tolerance.is_finite()
            || tolerance < 0.
        {
            return None;
        }
        let right = self.marks.partition_point(|m| m.time < at);
        let nearest = [right.checked_sub(1), Some(right)]
            .into_iter()
            .flatten()
            .filter_map(|i| self.marks.get(i))
            .min_by(|a, b| (a.time - at).abs().total_cmp(&(b.time - at).abs()))?;
        if (nearest.time - at).abs() > tolerance {
            return None;
        }
        // A shared cut can have two owners. Start with the outgoing key
        // regardless of pointer roundoff. Next key visits the incoming one.
        Some(self.marks.partition_point(|m| m.time < nearest.time))
    }

    pub(super) fn paint(
        &self,
        width: f32,
        duration: f64,
        mut paint: impl FnMut(f32, f32, f32, f32, u32),
    ) {
        if width < 2. || !width.is_finite() || !duration.is_finite() || duration <= 0. {
            return;
        }
        let x = |k: &Mark| (k.time / duration) as f32 * width;
        let mut draw = |at: f32, w: f32, y: f32, h: f32, color| {
            let w = w.min(width);
            paint((at - w / 2.).clamp(0., width - w), y, w, h, color);
        };
        let mut last = -10.;
        for m in self.marks.iter() {
            let at = x(m);
            // Limit overdraw for densely keyed shots. Navigation retains
            // every key even when several project to a single screen pixel.
            if at - last < 3. {
                continue;
            }
            draw(at, 4., TOP + 2., 4., COLOR);
            last = at;
        }
        if let Some(m) = self.current() {
            draw(x(&m), 10., TOP, 8., COLOR);
            draw(x(&m), 6., TOP + 2., 4., 0x152433);
        }
    }
}

impl Transport {
    pub(super) fn camera_owner(&self) -> usize {
        self.key_lane
            .current()
            .map_or_else(|| self.shot(), |m| m.shot)
    }

    pub(super) fn select_key(&mut self, i: usize) -> bool {
        let Some(key) = self.key_lane.marks.get(i).copied() else {
            return false;
        };
        if self.draft.is_some() || self.mix.open || self.source.is_none() {
            return false;
        }
        self.seek((key.time * RATE + 1e-8).floor() as u64);
        self.key_lane.selected = Some(i);
        true
    }

    pub(super) fn key_card(&self, p: &CutscenePlan, key: Mark, cx: &mut Context<StudioApp>) -> Div {
        let shot = &p.shots[key.shot];
        let title = format!(
            "Camera key {}/{} · Shot {:02} · {}",
            key.index + 1,
            key.count,
            key.shot + 1,
            shot.id
        );
        let [x, y, z] = key.offset;
        let space = if shot.camera.space == "subject" {
            "Subject"
        } else {
            "World"
        };
        let pose = format!("{space} XYZ   {x:.3}   {y:.3}   {z:.3}");
        let clock = format!("Timeline {:.3} s · +{} s from cut", key.time, key.local);
        let line = |id: &'static str, text: String, color| {
            div()
                .id(id)
                .text_xs()
                .text_color(rgb(color))
                .min_w_0()
                .truncate()
                .tooltip(tip(text.clone()))
                .child(text)
        };
        let mut body = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .child(line("lane-key-id", title, COLOR))
            .child(line("lane-key-time", clock, TEXT))
            .child(line("lane-key-xyz", pose, TEXT));
        if self.shot() != key.shot {
            body = body.child(line(
                "lane-key-board",
                format!("Board · Shot {:02}", self.shot() + 1),
                WARN,
            ));
        }
        let mut row = div().flex().flex_wrap().gap_1();
        let current = self.key_lane.selected.unwrap();
        for (id, text, next, slot) in [
            ("lane-key-prev", "← Key", current.checked_sub(1), 28),
            (
                "lane-key-next",
                "Key →",
                (current + 1 < self.key_lane.marks.len()).then_some(current + 1),
                29,
            ),
        ] {
            let marks = self.key_lane.marks.clone();
            let hint = next.map_or_else(
                || "No more script keys in that direction.".to_owned(),
                |i| {
                    let target = marks[i];
                    format!(
                        "Go to Shot {:02} · Key {} · {:.3} s",
                        target.shot + 1,
                        target.index + 1,
                        target.time
                    )
                },
            );
            row = row.child(
                button(id, text, ACCENT)
                    .relative()
                    .child(self.target(slot))
                    .tooltip(tip(hint))
                    .when(next.is_none(), |d| d.opacity(0.45).cursor_default())
                    .when_some(next, |d, i| {
                        d.on_click(cx.listener(move |app, _, w, cx| {
                            if app.tab != crate::app::Tab::Cutscenes
                                || app.palette_open
                                || !w.is_window_active()
                                || app.cutscene_ui.busy.is_some()
                                || app.cutscene_ui.loaded_root != app.output_root()
                            {
                                return;
                            }
                            let t = &mut app.cutscene_ui.transport;
                            if Arc::ptr_eq(&t.key_lane.marks, &marks)
                                && t.key_lane.selected == Some(current)
                                && t.select_key(i)
                            {
                                w.focus(&app.focus, cx);
                                cx.notify();
                            }
                        }))
                    }),
            );
        }
        body.child(row)
    }
}
