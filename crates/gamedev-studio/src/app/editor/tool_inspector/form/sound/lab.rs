//! Debug-only receipt for the actual waveform canvas. The probe belongs to
//! one specific render ticket, so a late paint cannot prove the next take.
use super::*;
use std::{cell::RefCell, rc::Rc};

pub(super) type Probe = Option<Rc<RefCell<Option<Value>>>>;

pub(super) fn probe() -> Probe {
    favorite_check::sound::enabled().then(Default::default)
}

pub(super) fn record(
    probe: &RefCell<Option<Value>>,
    bounds: Bounds<Pixels>,
    mask: Bounds<Pixels>,
    samples: &[(f32, f32)],
) {
    let mut painted = probe.borrow_mut();
    *painted = None;
    if bounds.size.width < px(80.)
        || bounds.size.height < px(50.)
        || !mask.contains(&bounds.origin)
        || !mask.contains(&gpui::point(
            bounds.right() - px(1.),
            bounds.bottom() - px(1.),
        ))
        || samples.len() != 480
        || !samples
            .iter()
            .all(|(l, h)| l.is_finite() && h.is_finite() && *l <= 0. && *h >= 0.)
    {
        return;
    }
    // Keep the trace small and independent of GPUI's display scale.
    let bytes: Vec<u8> = samples
        .iter()
        .flat_map(|&(lo, hi)| [lo, hi])
        .flat_map(|v| ((v * 1000.).round() as i16).to_le_bytes())
        .collect();
    *painted = Some(json!({
        "sha256":studio_core::golden::sha256_hex(&bytes),"columns":samples.len(),
        "bounds":[f32::from(bounds.left()),f32::from(bounds.top()),f32::from(bounds.size.width),f32::from(bounds.size.height)]
    }));
}

impl Form {
    pub(in crate::app::editor) fn sound_receipt(
        &self,
        app: &StudioApp,
        cx: &Context<StudioApp>,
        require_paint: bool,
    ) -> Result<Option<Value>> {
        ensure!(
            self.scope.current(app)
                && self.scope.tool == "sfx_generate"
                && !self.show_options
                && self
                    .fields
                    .iter()
                    .all(|e| !e.input.read(cx).composition_pending()),
            "form changed"
        );
        let field = |key| {
            self.fields
                .iter()
                .find(|entry| entry.name == key)
                .map(|entry| entry.input.read(cx).text.clone())
                .unwrap_or_default()
        };
        let preset = field("preset");
        let seed = field("seed");
        ensure!(
            matches!(preset.as_str(), "" | "coin" | "laser")
                && (seed.is_empty() || seed == "426496268"),
            "unexpected effect inputs"
        );
        let args = self.payload(cx).ok();
        let expected = if preset.is_empty() {
            None
        } else if seed.is_empty() {
            Some(json!({"preset":preset}))
        } else {
            Some(json!({"preset":preset,"seed":426496268}))
        };
        ensure!(
            args.as_deref()
                .map(serde_json::from_str::<Value>)
                .transpose()?
                == expected,
            "unexpected payload"
        );
        let mut row = json!({"preset":preset,"seed":seed,"preview":null});
        if let Some(s) = &self.sound {
            ensure!(
                self.shown.is_some() && self.shown == args && s.player.is_none() && !s.device_error,
                "stale preview or unexpected player"
            );
            let plan = s
                .plan
                .as_ref()
                .map_err(|_| anyhow::anyhow!("invalid effect plan"))?;
            let Some(result) = &s.ready else {
                return Ok(None);
            };
            let take = result
                .as_ref()
                .map_err(|_| anyhow::anyhow!("render failed"))?;
            let paint = s.painted.as_ref().and_then(|v| v.borrow_mut().take());
            if require_paint && paint.is_none() {
                return Ok(None);
            }
            ensure!(!s.mastered || take.mastered.is_some(), "missing master");
            let stats = &take.pair(s.mastered).0.stats;
            row["preview"] = json!({
                "preset":plan.options.preset.name(), "index":s.index, "variations":plan.options.variations,
                "seed":plan.options.seed,"pinned":plan.pinned,"master":plan.master,"mastered":s.mastered,
                "wave":format!("{:?}",take.wave),"rate":stats.sample_rate,"channels":stats.channels,
                "frames":(stats.duration_s*f64::from(stats.sample_rate)).round() as u64,
                "peak":stats.sample_peak_dbfs,"paint":paint, "player":s.player.is_some()
            });
        } else {
            ensure!(self.shown.is_none(), "stale inputs survived the edit");
        }
        Ok(Some(row))
    }
}
