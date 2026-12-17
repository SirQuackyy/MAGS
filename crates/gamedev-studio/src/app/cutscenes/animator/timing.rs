//! Move only the trigger time field. Use the projected camera clip, since
//! its pre-roll and final holds are absent from the editable shot clock.
use super::*;
use gpui::EntityInputHandler;

#[derive(Clone, Copy)]
enum Change {
    Toggle,
    Frame(bool),
    Key(bool),
}

#[derive(Debug)]
struct Point {
    tick: i64,
    local: f64,
    xyz: [f64; 3],
}

#[derive(Debug)]
pub(in crate::app::cutscenes) struct Guide {
    keys: Vec<Point>,
    source: &'static str,
    space: &'static str,
    duration: f64,
}

fn tick(seconds: f64) -> i64 {
    (seconds * 1000.).round() as i64
}

fn decimal(seconds: f64) -> f64 {
    (seconds * 1e9).round() / 1e9
}

impl Guide {
    fn new(script: &CutsceneScript, name: &str, index: usize) -> Result<Self> {
        Self::for_plan(script, &cutscene::plan(script, name)?, index)
    }

    pub(in crate::app::cutscenes) fn for_plan(
        script: &CutsceneScript,
        plan: &cutscene::CutscenePlan,
        index: usize,
    ) -> Result<Self> {
        let shot = script.shots.get(index).context(STALE)?;
        let p = plan
            .shots
            .get(index)
            .filter(|p| p.id == shot.id)
            .context(STALE)?;
        let mut guide = Self {
            keys: vec![],
            source: "Tracking · position follows the subject",
            space: if p.camera.space == "subject" {
                "Subject"
            } else {
                "World"
            },
            duration: shot.duration,
        };
        if p.camera.follow {
            return Ok(guide);
        }

        let authored = &shot.camera_keys;
        let clip = tick(p.clip_start);
        let start = tick(p.start);
        let end = tick(p.end);
        let points = if let Some(first) = authored.first() {
            // project_camera_keys adds a constant lead when the first authored
            // key is later than the clip start, and may append a tail hold.
            // Neither is an artist key, even when all positions are identical.
            let skip = usize::from(clip < start || tick(first.t) > 0);
            guide.source = "Camera key";
            p.camera
                .keys
                .get(skip..skip + authored.len())
                .context(STALE)?
        } else {
            guide.source = "Preset key";
            p.camera.keys.as_slice()
        };
        let cut = script.shots[..index]
            .iter()
            .map(|s| s.duration)
            .sum::<f64>();
        for (i, key) in points.iter().enumerate() {
            let target = clip + tick(key.t);
            if !(start..=end).contains(&target) {
                ensure!(authored.is_empty(), STALE);
                continue; // no trigger in procedural pre-roll or beyond the cut
            }
            // Camera offsets round before addition. Trigger offsets round
            // after addition. A fractional cut can make the two differ by
            // one millisecond. Preserve the input value whenever it hits.
            let matches =
                |at: f64| cutscene::cue_time(script, index, at).is_ok_and(|t| tick(t) == target);
            let local = if let Some(a) = authored.get(i).filter(|a| matches(a.t)) {
                a.t
            } else if target == start {
                0.
            } else if target == end {
                shot.duration
            } else {
                decimal(target as f64 / 1000. - cut).clamp(0., shot.duration)
            };
            ensure!(
                matches(local),
                "Cannot align this key on Unity’s Timeline clock."
            );
            guide.keys.push(Point {
                tick: target,
                local,
                xyz: key.offset,
            });
        }
        Ok(guide)
    }

    // Clip ends can be fractional milliseconds. Compare them without
    // rounding away an adjacent key, unlike an already projected signal.
    pub(in crate::app::cutscenes) fn neighbor(
        &self,
        time: f64,
        later: bool,
    ) -> Option<(f64, f64, String)> {
        let at = |k: &Point| k.tick as f64 / 1000.;
        let i = if later {
            self.keys.partition_point(|k| at(k) <= time + 1e-9)
        } else {
            self.keys
                .partition_point(|k| at(k) < time - 1e-9)
                .checked_sub(1)?
        };
        let k = self.keys.get(i)?;
        Some((at(k), k.local, self.label(k.tick)))
    }

    pub(in crate::app::cutscenes) fn summary(&self, time: f64) -> String {
        if !self.keys.is_empty() && (time - tick(time) as f64 / 1000.).abs() > 1e-9 {
            return format!("Timeline {time:.6} s · Between keys");
        }
        self.label(tick(time))
    }

    fn position(&self, script: &CutsceneScript, index: usize, text: &str) -> Option<(f64, i64)> {
        let local = text.trim().parse::<f64>().ok()?;
        if !(0.0..=self.duration).contains(&local) {
            return None;
        }
        Some((local, tick(cutscene::cue_time(script, index, local).ok()?)))
    }

    fn adjusted(&self, (local, at): (f64, i64), change: Change) -> Option<f64> {
        match change {
            Change::Toggle => None,
            Change::Frame(later) => {
                // Round in frames, not seconds, to prevent drift across
                // repeated 1/30 steps while retaining the original subframe.
                let t = decimal(local * transport::RATE + if later { 1. } else { -1. })
                    / transport::RATE;
                if !(-1e-9..=self.duration + 1e-9).contains(&t) {
                    return None;
                }
                Some(if t.abs() < 1e-9 {
                    0.
                } else if (self.duration - t).abs() < 1e-9 {
                    self.duration
                } else if (t - decimal(t)).abs() < 1e-12 {
                    // Recover a short decimal input after an inverse nudge.
                    decimal(t)
                } else {
                    t
                })
            }
            Change::Key(later) => {
                let i = if later {
                    self.keys.partition_point(|k| k.tick <= at)
                } else {
                    self.keys.partition_point(|k| k.tick < at).checked_sub(1)?
                };
                Some(self.keys.get(i)?.local)
            }
        }
    }

    #[cfg(debug_assertions)]
    pub(super) fn check_timing(
        &self,
        script: &CutsceneScript,
        index: usize,
        text: &str,
    ) -> Option<(f64, i64, usize)> {
        let (local, at) = self.position(script, index, text)?;
        Some((
            local,
            at,
            self.keys
                .iter()
                .position(|k| k.tick == at)
                .map_or(0, |i| i + 1),
        ))
    }

    fn label(&self, at: i64) -> String {
        let time = at as f64 / 1000.;
        if self.keys.is_empty() {
            return format!("Timeline {time:.3} s · {}", self.source);
        }
        let count = self.keys.len();
        if let Some((i, key)) = self.keys.iter().enumerate().find(|(_, k)| k.tick == at) {
            let [x, y, z] = key.xyz;
            format!(
                "Timeline {time:.3} s · {} {}/{count} · {} XYZ {x:.2}, {y:.2}, {z:.2}",
                self.source,
                i + 1,
                self.space
            )
        } else {
            format!(
                "Timeline {time:.3} s · {count} {}{} in shot",
                self.source.to_lowercase(),
                if count == 1 { "" } else { "s" }
            )
        }
    }
}

impl Draft {
    fn timing_control(
        &self,
        id: &'static str,
        title: &'static str,
        change: Change,
        enabled: bool,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let wrap = div().flex().items_center();
        if !enabled
            || self.composing(cx)
            || self.fields.iter().any(|f| f.read(cx).text.len() > 4096)
        {
            return wrap.child(note(title, MUTED).px_2());
        }
        let values = self.fields.each_ref().map(|f| f.read(cx).text.clone());
        let key = self.key.clone();
        let control = button(id, title, ACCENT);
        #[cfg(debug_assertions)]
        let control = check::button(id, control, cx);
        wrap.child(control.on_click(cx.listener(move |app, _, w, cx| {
            app.time_trigger(&key, &values, change, w, cx);
        })))
    }

    pub(super) fn timing_toggle(&self, cx: &mut Context<StudioApp>) -> Div {
        self.timing_control(
            "cs-trigger-timing",
            if self.timing.is_some() {
                "Hide timing"
            } else {
                "Timing"
            },
            Change::Toggle,
            true,
            cx,
        )
    }

    pub(super) fn timing_panel(&self, guide: &Guide, cx: &mut Context<StudioApp>) -> Div {
        let pos = guide.position(
            &self.source.script,
            self.index,
            &self.fields[2].read(cx).text,
        );
        let mut controls = div().flex().flex_wrap().gap_1().items_center();
        for (id, title, change) in [
            ("cs-trigger-frame-prev", "−1f", Change::Frame(false)),
            ("cs-trigger-frame-next", "+1f", Change::Frame(true)),
            ("cs-trigger-key-prev", "← Key", Change::Key(false)),
            ("cs-trigger-key-next", "Key →", Change::Key(true)),
        ] {
            let enabled = pos.and_then(|p| guide.adjusted(p, change)).is_some();
            controls = controls.child(self.timing_control(id, title, change, enabled, cx));
        }
        let caption = pos
            .map(|(_, at)| guide.label(at))
            .unwrap_or_else(|| "Enter a valid time inside this shot.".into());
        div()
            .flex()
            .flex_col()
            .gap_1()
            .min_w_0()
            .child(controls.child(note(
                format!("{} fps · script preview", transport::RATE),
                MUTED,
            )))
            .child(note(caption, LILAC))
    }
}

impl StudioApp {
    fn time_trigger(
        &mut self,
        key: &Rc<()>,
        values: &[String; 3],
        change: Change,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(d) = self.cutscene_ui.animator_link.as_ref() else {
            return;
        };
        if !Rc::ptr_eq(key, &d.key)
            || d.review.is_some()
            || matches!(d.edit, Edit::Remove(_))
            || !self.animator_window(w)
            || d.picker.running()
            || d.composing(cx)
            || d.fields
                .iter()
                .zip(values)
                .any(|(f, old)| f.read(cx).text != *old)
        {
            return;
        }
        let current = d.source.current(self, cx);
        let d = self.cutscene_ui.animator_link.as_mut().unwrap();
        d.key = Rc::new(());
        d.error = None;
        cx.notify();
        if !current {
            d.picker.clear();
            d.error = Some(STALE.into());
            return;
        }
        if matches!(change, Change::Toggle) {
            if d.timing.take().is_none() {
                match Guide::new(&d.source.script, &d.source.name, d.index) {
                    Ok(guide) => d.timing = Some(guide),
                    Err(_) => {
                        d.error = Some(
                            "Validate the script before aligning keys. Manual timing is available."
                                .into(),
                        )
                    }
                }
            }
            return;
        }
        let Some(guide) = d.timing.as_ref() else {
            return;
        };
        let Some(at) = guide
            .position(&d.source.script, d.index, &values[2])
            .and_then(|p| guide.adjusted(p, change))
        else {
            return;
        };
        // A field change invalidates the previously inspected controller.
        // Keep the editing session and its text Undo history intact.
        d.picker.clear();
        let length = values[2].encode_utf16().count();
        d.fields[2].update(cx, |input, cx| {
            input.replace_text_in_range(Some(0..length), &at.to_string(), w, cx)
        });
        w.focus(&d.fields[2].read(cx).focus_handle(), cx);
    }
}

#[cfg(test)]
mod tests;
