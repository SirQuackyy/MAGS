//! Choose which saved camera channels enter the local draft. The authority
//! for Use and Save is always the original, complete Unity observation.
use super::*;
use anyhow::Context as _;

const LABELS: [&str; 5] = ["X", "Y", "Z", "Timing", "Curve"];

#[derive(Clone, Copy)]
pub(super) struct Selection {
    available: [bool; 5],
    included: [bool; 5],
    // Indices are stable only inside one complete, validated read. Remember
    // a skipped key even if a channel change temporarily hides its delta.
    omitted: [bool; MAX_CAMERA_KEYS],
}

impl Selection {
    pub(super) fn all(frame: &Frame, source: &CameraValues) -> Self {
        let mut available = [false; 5];
        for (a, b) in frame.keys.iter().zip(&source.keys) {
            for (i, element) in available[..3].iter_mut().enumerate() {
                *element |= a.offset[i] != b.offset[i];
            }
            available[3] |= a.t != b.t;
        }
        available[4] = source
            .position_curve
            .interpolation()
            .is_some_and(|mode| mode != frame.interpolation);
        Self {
            available,
            included: available,
            omitted: [false; MAX_CAMERA_KEYS],
        }
    }

    pub(super) fn any(&self) -> bool {
        self.included.contains(&true)
    }

    pub(super) fn multiple(&self) -> bool {
        self.available.into_iter().filter(|v| *v).count() > 1
    }

    pub(super) fn curve_excluded(&self) -> bool {
        self.available[4] && !self.included[4]
    }

    fn toggled(mut self, part: Option<usize>) -> Option<Self> {
        if let Some(i) = part {
            if !*self.available.get(i)? {
                return None;
            }
            self.included[i] = !self.included[i];
        } else {
            self.included = self.available;
        }
        self.any().then_some(self)
    }
}

impl Review {
    pub(in crate::app::cutscenes::transport::trim::camera) fn partial(&self) -> bool {
        self.channels.available != self.channels.included || self.skipping_keys()
    }

    pub(in crate::app::cutscenes::transport::trim::camera) fn graph_keys(
        &self,
    ) -> impl Iterator<Item = (usize, bool)> + '_ {
        self.changes.iter().map(|&i| (i, self.channels.omitted[i]))
    }

    pub(super) fn skipping_keys(&self) -> bool {
        self.changes.iter().any(|&i| self.channels.omitted[i])
    }

    fn included_keys(&self) -> usize {
        self.changes
            .iter()
            .filter(|&&i| !self.channels.omitted[i])
            .count()
    }

    fn picked(&self, pick: KeyPick) -> Option<Selection> {
        let i = *self.changes.get(self.at)?;
        let mut next = self.channels;
        match pick {
            KeyPick::Toggle => next.omitted[i] = !next.omitted[i],
            KeyPick::Only => {
                next.omitted.fill(true);
                next.omitted[i] = false;
            }
            KeyPick::All => next.omitted.fill(false),
        }
        // Ignore ineffective clicks, including dropping the very last
        // difference when the shot-level curve is unchanged or excluded.
        let visible = self
            .changes
            .iter()
            .any(|&k| next.omitted[k] != self.channels.omitted[k]);
        let any = next.included[4] || self.changes.iter().any(|&k| !next.omitted[k]);
        (visible && any).then_some(next)
    }
}

impl Session {
    pub(super) fn preview_channels(
        &self,
        source: Arc<CameraValues>,
        channels: Selection,
        focus: Option<usize>,
    ) -> Result<Review> {
        let shot = &self.original.shots[self.index];
        ensure!(
            source.keys.len() == self.frame.keys.len() && source.keys.len() <= MAX_CAMERA_KEYS,
            STALE
        );
        let mut frame = self.frame.clone();
        let mut changes = Vec::new();
        for (i, (key, saved)) in frame.keys.iter_mut().zip(&source.keys).enumerate() {
            for (axis, value) in key.offset.iter_mut().enumerate() {
                if channels.included[axis] {
                    *value = saved.offset[axis];
                }
            }
            if channels.included[3] {
                key.t = saved.t;
            }
            if *key != self.frame.keys[i] {
                changes.push(i);
                if channels.omitted[i] {
                    *key = self.frame.keys[i].clone();
                }
            }
        }
        if channels.included[4] {
            frame.interpolation = source.position_curve.interpolation().context(STALE)?;
        }
        ensure!(
            frame.keys != self.frame.keys || frame.interpolation != self.frame.interpolation,
            "Include a changed key or a changed curve."
        );
        frame.custom = true;
        frame.imported = Some(source);
        let at = focus
            .and_then(|key| changes.iter().position(|i| *i == key))
            .unwrap_or(0);
        if let Some(&index) = changes.get(at) {
            frame.select(index)?;
        }
        // Individually valid vectors can exceed the camera radius when mixed.
        // Rebuild with the real script patcher before replacing the visible graph.
        let (_, plan) = self.render(&frame)?;
        let projected = &plan.shots[self.index].camera.keys;
        ensure!(
            projected.len() == shot.camera.keys.len()
                && projected.first().map(|k| k.t) == shot.camera.keys.first().map(|k| k.t)
                && projected.last().map(|k| k.t) == shot.camera.keys.last().map(|k| k.t),
            "The edited move would change a generated boundary hold."
        );
        Ok(Review {
            frame,
            projected: projected.clone(),
            changes,
            at,
            channels,
        })
    }

    pub(super) fn choose_keys(&mut self, pick: KeyPick) -> Result<()> {
        self.revision = Arc::new(());
        let r = self.review.as_ref().context(STALE)?;
        let selection = r
            .picked(pick)
            .context("Keep at least one changed key or curve.")?;
        let source = r.frame.imported.clone().context(STALE)?;
        let next = self.preview_channels(source, selection, Some(r.frame.selected))?;
        self.review = Some(next);
        Ok(())
    }

    pub(super) fn choose_channels(&mut self, part: Option<usize>) -> Result<()> {
        // Invalidate callbacks from the prior paint even if this combination fails.
        self.revision = Arc::new(());
        let r = self.review.as_ref().context(STALE)?;
        let channels = r
            .channels
            .toggled(part)
            .context("Keep one changed channel or go Back.")?;
        let source = r.frame.imported.clone().context(STALE)?;
        let next = self.preview_channels(source, channels, Some(r.frame.selected))?;
        self.review = Some(next);
        Ok(())
    }
}

impl Transport {
    pub(super) fn key_buttons(
        &self,
        c: &Session,
        r: &Review,
        stale: bool,
        cx: &Context<StudioApp>,
    ) -> Div {
        let i = r.frame.selected;
        let skipped = r.channels.omitted[i];
        let mut row = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .items_center()
            .child(format!(
                "{} of {} keys included",
                r.included_keys(),
                r.changes.len()
            ));
        let toggle = if skipped {
            format!("Include #{}", i + 1)
        } else {
            format!("Skip #{}", i + 1)
        };
        for (slot, caption, pick) in [
            (15, toggle, KeyPick::Toggle),
            (16, format!("Only #{}", i + 1), KeyPick::Only),
            (17, "All keys".into(), KeyPick::All),
        ] {
            let token = c.revision.clone();
            let active = !stale && r.picked(pick).is_some();
            row = row.child(
                button(
                    ("camera-use-key", slot),
                    caption,
                    if slot == 15 && skipped { OK } else { MUTED },
                )
                .relative()
                .child(self.target(slot))
                .when(active, |b| {
                    b.on_click(cx.listener(move |s, _, w, cx| {
                        s.timeline_read_click(&token, Act::CameraKeys(pick), w, cx);
                    }))
                })
                .when(!active, |b| b.opacity(0.55).cursor_default()),
            );
        }
        row
    }

    pub(super) fn channel_buttons(
        &self,
        c: &Session,
        r: &Review,
        stale: bool,
        cx: &Context<StudioApp>,
    ) -> Div {
        let mut row = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .items_center()
            .child("Include");
        for (i, label) in LABELS.into_iter().chain(["All channels"]).enumerate() {
            let part = (i < LABELS.len()).then_some(i);
            if part.is_some() && !r.channels.available[i] {
                continue;
            }
            let checked = part.is_some() && r.channels.included[i];
            let token = c.revision.clone();
            let active = !stale
                && r.channels.toggled(part).is_some()
                && (part.is_some() || r.channels.available != r.channels.included);
            let label = if checked {
                format!("✓ {label}")
            } else {
                label.to_string()
            };
            row = row.child(
                button(
                    ("camera-channel", i),
                    label,
                    if checked { OK } else { MUTED },
                )
                .relative()
                .child(self.target(9 + i))
                .when(active, |b| {
                    b.on_click(cx.listener(move |s, _, w, cx| {
                        s.timeline_read_click(&token, Act::CameraChannel(part), w, cx);
                    }))
                })
                .when(!active, |b| b.opacity(0.55).cursor_default()),
            );
        }
        row
    }
}
