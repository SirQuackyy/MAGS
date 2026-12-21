//! Align a draft boundary to a projected camera key. The point in time
//! belongs to the cue's shot even at a shared cut or during a blend.
use super::*;
use crate::app::perf::tip;

#[cfg(debug_assertions)]
pub(super) mod replay;
#[cfg(test)]
mod tests;

pub(super) fn validate_motion(
    plan: &CutscenePlan,
    index: usize,
    start: f64,
    duration: f64,
    offset: f64,
    shot_length: f64,
) -> Result<()> {
    let selected = plan.animations.get(index).context(STALE)?;
    ensure!(
        duration >= 0.05
            && offset >= -1e-10
            && offset + duration <= shot_length + 1e-9
            && plan.shots.iter().any(|s| s.id == selected.shot
                && start >= s.start - 1e-9
                && start + duration <= s.end + 1e-9)
            && !plan.animations.iter().enumerate().any(|(i, a)| {
                i != index
                    && selected.target == a.target
                    && a.time < start + duration - 1e-9
                    && a.duration.is_none_or(|n| a.time + n > start + 1e-9)
            }),
        "Keep at least 50 ms inside this shot, clear of other clips on this actor."
    );
    Ok(())
}

struct Destination {
    frame: TimingFrame,
    at: f64,
    label: String,
}

impl Timing {
    fn boundary(&self, event: &tracks::Marker) -> f64 {
        event.time
            + if self.length {
                self.times().1.unwrap_or(0.)
            } else {
                0.
            }
    }

    fn destination(
        &self,
        plan: &CutscenePlan,
        m: &tracks::Marker,
        later: bool,
    ) -> Result<Destination> {
        ensure!(
            self.review.is_none() && Key::for_event(plan, m).as_ref() == Some(&self.source.key),
            STALE
        );
        let guide = self
            .source
            .guide
            .as_ref()
            .context("No camera guide for this shot.")?;
        let (at, local, label) = guide.neighbor(self.boundary(m), later).context(if later {
            "No later key in this shot."
        } else {
            "No earlier key in this shot."
        })?;
        let mut frame = self.frame.clone();
        let (offset, length) = self.times();
        let limit = ((at - m.time) * 1000.).round() / 1000.;
        if m.lane == Lane::Animation {
            let duration =
                length.context("Set a clip duration in the script or read a Unity trim first.")?;
            let (start, cap, local_start) = if self.length {
                (m.time, limit, offset)
            } else {
                (at, duration, local)
            };
            validate_motion(
                plan,
                m.index,
                start,
                cap,
                local_start,
                self.source.shot_length,
            )?;
            if let Some(asset) = frame.imported.as_deref().and_then(|v| v.source_duration) {
                ensure!(
                    cap <= asset + 1e-9,
                    "This key would extend the trim past its source animation."
                );
            }
        }
        let k = self.length as usize;
        let value = if self.length { limit } else { local };
        // Revisiting a script boundary must retain its original token,
        // including sub-millisecond offsets projecting to that same key.
        let original = if self.length {
            self.source
                .times([0; 2])
                .1
                .is_some_and(|n| (n - limit).abs() < 1e-9)
        } else {
            self.source.original == at
        };
        let imported = frame.imported.as_ref().is_some_and(|receipt| {
            if self.length {
                frame.part != cue_read::Part::Start && receipt.clip_duration.is_some()
            } else {
                frame.part != cue_read::Part::Length && receipt.time != receipt.original
            }
        });
        frame.anchor[k] = (!original || imported).then_some(value);
        frame.delta[k] = 0;
        Ok(Destination { frame, at, label })
    }
}

impl Transport {
    pub(super) fn align_cue(&mut self, later: Option<bool>) -> Result<()> {
        let Some(Draft {
            edit: Edit::Timing(d),
            stale: false,
        }) = &mut self.draft
        else {
            anyhow::bail!(STALE)
        };
        ensure!(d.review.is_none() && d.source.guide.is_some(), STALE);
        let Some(later) = later else {
            d.aligning = !d.aligning;
            d.revision = Arc::new(());
            self.notice = None;
            return Ok(());
        };
        ensure!(d.aligning, STALE);
        let (root, rel, p) = self.source.as_ref().context(STALE)?;
        ensure!(source::read(root, rel)? == d.source.base, STALE);
        let marker = self
            .selected
            .and_then(|i| self.tracks.events.get(i))
            .context(STALE)?;
        let dest = d.destination(p, marker, later)?;
        self.install_at(dest.frame, None, Some(dest.at))
    }

    pub(super) fn alignment_controls(
        &self,
        header: Div,
        mut actions: Div,
        d: &Timing,
        stale: bool,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let body = div().flex().flex_col().gap_1().min_w_0().child(header);
        let Some(guide) = d.source.guide.as_ref() else {
            return body.child(actions);
        };
        let ticket = d.revision.clone();
        actions = actions.child(
            button("trim-align", if d.aligning { "Hide keys" } else { "Align to key" }, LILAC)
                .relative().child(self.target(8))
                .tooltip(tip("Align this cue with a camera position key in its own shot. Only the local script draft changes."))
                .when(!stale, |b| b.on_click(cx.listener(move |s, _, w, cx| {
                    s.timeline_read_click(&ticket, Act::Align(None), w, cx);
                })))
                .when(stale, |b| b.opacity(0.45).cursor_default()),
        );
        let body = body.child(actions);
        if !d.aligning || stale {
            return body;
        }
        let Some(m) = self.selected_event() else {
            return body;
        };
        let plan = &self.source.as_ref().unwrap().2;
        let mut row = div().flex().flex_wrap().items_center().gap_1().min_w_0();
        let what = if d.length { "Length cap" } else { "Cue start" };
        let info = if m.lane == Lane::Animation && d.times().1.is_none() {
            "Set a duration or read a Unity trim first".to_owned()
        } else {
            format!("{what} · {}", guide.summary(d.boundary(m)))
        };
        let help = if d.length {
            format!("{info}\nThe animation may end earlier if the source clip is shorter.")
        } else {
            format!("{info}\nKey times use the saved script and exclude blend pre-roll.")
        };
        for (id, later, slot) in [("align-prev", false, 9), ("align-next", true, 10)] {
            let dest = d.destination(plan, m, later);
            let (title, hint) = match &dest {
                Ok(p) => (
                    if later {
                        format!("{:.3} s →", p.at)
                    } else {
                        format!("← {:.3} s", p.at)
                    },
                    format!("Align {} to {}", what.to_lowercase(), p.label),
                ),
                Err(e) => (
                    if later {
                        "Next key →"
                    } else {
                        "← Prev key"
                    }
                    .to_owned(),
                    e.to_string(),
                ),
            };
            let ticket = d.revision.clone();
            row = row.child(
                button(id, title, ACCENT)
                    .flex_none()
                    .relative()
                    .child(self.target(slot))
                    .tooltip(tip(hint))
                    .when(dest.is_err(), |b| b.opacity(0.45).cursor_default())
                    .when(dest.is_ok(), |b| {
                        b.on_click(cx.listener(move |s, _, w, cx| {
                            s.timeline_read_click(&ticket, Act::Align(Some(later)), w, cx);
                        }))
                    }),
            );
        }
        body.child(
            row.child(
                div()
                    .id("cue-key-location")
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_xs()
                    .text_color(rgb(LILAC))
                    .child(info)
                    .tooltip(tip(help)),
            ),
        )
    }
}
