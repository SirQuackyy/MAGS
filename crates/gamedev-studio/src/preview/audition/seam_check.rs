//! A read-only snapshot of the decoded monitor iterator and the GPUI paint
//! behind it. Never connect a device or keep the review's PCM alive.
use super::*;
use gpui::{Bounds, Pixels};
use std::cell::Cell;
use std::rc::Rc;

type Hit = Rc<Cell<Option<(bool, bool, Bounds<Pixels>)>>>;

#[derive(Default)]
pub(in crate::preview) struct Probe {
    wave: Hit,
    button: Hit,
}

fn record(hit: &Hit, mode: (bool, bool), b: Bounds<Pixels>, w: &Window) {
    let mask = w.content_mask().bounds;
    let visible = b.size.width >= px(9.)
        && b.size.height >= px(9.)
        && mask.contains(&b.origin)
        && mask.contains(&(b.bottom_right() - point(px(0.1), px(0.1))));
    hit.set(visible.then_some((mode.0, mode.1, b)));
}

fn rect(b: Bounds<Pixels>) -> Value {
    serde_json::json!([
        f32::from(b.origin.x),
        f32::from(b.origin.y),
        f32::from(b.size.width),
        f32::from(b.size.height)
    ])
}

impl AudioState {
    pub(in crate::preview) fn wave_measure(&self) -> impl Fn(Bounds<Pixels>, &Window) + 'static {
        let hit = self.probe.wave.clone();
        let mode = (self.seam, self.matched);
        move |b, w| record(&hit, mode, b, w)
    }

    pub(super) fn measure_seam(
        &self,
        view: gpui::Stateful<gpui::Div>,
    ) -> gpui::Stateful<gpui::Div> {
        if std::env::var("MAGS_CHECK_AUDIO_SEAM").as_deref() != Ok("1") {
            return view;
        }
        let hit = self.probe.button.clone();
        let mode = (self.seam, self.matched);
        view.relative().child(
            canvas(|_, _, _| {}, move |b, _, w, _| record(&hit, mode, b, w))
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
        )
    }
}

impl AssetPreview {
    pub(crate) fn cue_point(&self, ratio: f32) -> Option<gpui::Point<Pixels>> {
        let Content::Audio(audio) = &self.content else {
            return None;
        };
        let (seam, matched, bounds) = audio.probe.wave.get()?;
        if seam || audio.seam || matched != audio.matched || !(0. ..=1.).contains(&ratio) {
            return None;
        }
        Some(point(
            bounds.origin.x + bounds.size.width * ratio,
            bounds.center().y,
        ))
    }

    pub(crate) fn seam_observation(&self) -> Option<(Value, [Bounds<Pixels>; 3])> {
        let Content::Audio(a) = &self.content else {
            return None;
        };
        let ready = |hit: &Hit| {
            let (seam, matched, b) = hit.get()?;
            (seam == a.seam && matched == a.matched).then_some(b)
        };
        let wave = ready(&a.probe.wave)?;
        let button = ready(&a.probe.button)?;
        let targets = a.targets.borrow();
        let controls = [targets[0]?, targets[1]?, button];
        let clip = &a.clip;
        let stats = &clip.stats;
        if stats.channels != 1
            || stats.sample_rate != 24_000
            || a.player.is_some()
            || a.monitor.is_some()
            || a.player_err.is_some()
            || a.looped
        {
            return None;
        }
        let (_, source) = a.source().ok()?;
        let bytes: Vec<_> = source.take(72_001).flat_map(f32::to_le_bytes).collect();
        let seam = a.seam_view();
        let columns = seam.map_or(&clip.envelope, |v| &v.envelope);
        let signal: Vec<_> = columns
            .iter()
            .flat_map(|&(lo, hi)| [lo, hi])
            .flat_map(f32::to_le_bytes)
            .collect();
        use studio_core::golden::sha256_hex;
        let sample = serde_json::json!({
            "generation":self.generation, "seam":a.seam, "paired":a.paired, "matched":a.matched,
            "player":a.player.is_some(), "monitor":a.monitor.is_some(), "error":a.player_err.is_some(),
            "looped":a.looped, "rate":stats.sample_rate, "channels":stats.channels, "duration":stats.duration_s,
            "samples":bytes.len()/4, "pcm_sha":sha256_hex(&bytes),
            "columns":columns.len(), "wave_sha":sha256_hex(&signal),
            "applied_db":a.selected_level().map_or(0.,|l|l.gain_db),
            "target":a.level?.target_lufs, "lufs":stats.integrated_lufs?,
            "boundary":seam.is_some(), "wave":rect(wave), "button":rect(button)
        });
        Some((sample, controls))
    }
}
