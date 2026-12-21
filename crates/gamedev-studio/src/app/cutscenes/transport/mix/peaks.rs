//! Jump to an actual sample in the prepared preview, without starting playback.
use super::*;

pub(in super::super) const HEIGHT: f32 = 23.;

fn level(v: f32) -> String {
    if v == 0. {
        "−∞".to_owned()
    } else {
        format!("{:+.1}", 20. * v.abs().log10())
    }
}

fn peak_at(m: &Mix, ratio: f64) -> Option<Peak> {
    if !ratio.is_finite() || !(0.0..=1.0).contains(&ratio) {
        return None;
    }
    let i = ((ratio * m.bins.len() as f64) as usize).min(m.bins.len().checked_sub(1)?);
    m.bins[i]
}

impl Monitor {
    pub(in super::super) fn bins(&self) -> Option<Arc<[Option<Peak>]>> {
        self.mix.as_ref().map(|m| m.bins.clone())
    }

    pub(in super::super) fn inspection(&self, plan: &CutscenePlan) -> Option<String> {
        let m = self.mix.as_ref()?;
        let p = self.inspected?;
        let mut lines = m
            .overlapping(p.frame)
            .filter_map(|i| plan.audio.get(self.solo.unwrap_or(i)));
        let mut names = lines
            .by_ref()
            .take(3)
            .map(|a| a.line.as_str())
            .collect::<Vec<_>>()
            .join(" · ");
        let more = lines.count();
        if more > 0 {
            names.push_str(&format!(" +{more}"));
        }
        Some(format!(
            "{:.6} s · L {} / R {} dBFS\nAt sample {} · {names}",
            p.seconds(),
            level(p.left),
            level(p.right),
            p.frame,
        ))
    }

    pub(in super::super) fn status(&self, plan: &CutscenePlan, cx: &mut Context<StudioApp>) -> Div {
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .text_xs()
            .text_color(rgb(MUTED));
        if let Some(cue) = self.solo.and_then(|i| plan.audio.get(i)) {
            row = row.child(
                div()
                    .max_w_full()
                    .truncate()
                    .child(format!("{} · {}", cue.line, cue.path)),
            );
        }
        if let Some(e) = &self.error {
            return row.text_color(rgb(WARN)).child(e.clone());
        }
        let Some(m) = &self.mix else {
            return row.child("Preparing local voice clips…");
        };
        let rates = m
            .rates
            .iter()
            .map(|r| format!("{}", *r as f64 / 1000.))
            .collect::<Vec<_>>()
            .join("/");
        let voices = if m.count == 1 { "voice" } else { "voices" };
        row = row.child(format!("{} {voices} · {rates} kHz", m.count));
        if m.loudest.is_none() {
            row = row.child("· Silent mix");
        }
        for (first, name, colour) in [
            (false, format!("Peak {} dBFS ↗", level(m.peak)), ACCENT),
            (true, format!("{} over 0 · First ↗", m.over), WARN),
        ] {
            if m.loudest.is_none() || (first && m.first_over.is_none()) {
                continue;
            }
            let id = if first {
                "story-first-over"
            } else {
                "story-peak"
            };
            let control = div()
                .id(id)
                .relative()
                .px_1()
                .py(px(2.))
                .rounded_sm()
                .bg(rgb(0x222e41))
                .text_color(rgb(colour))
                .hover(|d| d.bg(rgb(0x35435b)))
                .cursor_pointer()
                .child(name);
            #[cfg(debug_assertions)]
            let control = {
                let record = self.jumps[usize::from(first)].clone();
                control.child(
                    gpui::canvas(|_, _, _| {}, move |b, _, _, _| record.set(Some(b)))
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                )
            };
            row = row.child(control.on_click(cx.listener(move |s, _, w, cx| {
                if s.palette_open
                    || s.tab != crate::app::Tab::Cutscenes
                    || s.cutscene_ui.loaded_root != s.output_root()
                {
                    return;
                }
                w.focus(&s.focus, cx);
                s.cutscene_ui.transport.inspect_peak(None, first);
                cx.notify();
            })));
        }
        row = row.child(format!("Monitor {} dB", level(m.gain)));
        if m.cropped > 0 {
            row = row.child(
                div()
                    .text_color(rgb(WARN))
                    .child(format!("{} cut short", m.cropped)),
            );
        }
        row
    }
}

impl Transport {
    pub(in super::super) fn inspect_peak(&mut self, ratio: Option<f64>, first: bool) -> bool {
        if !self.mix.open || self.draft.is_some() {
            return false;
        }
        let Some(m) = &self.mix.mix else {
            return false;
        };
        let sample = match ratio {
            Some(x) => peak_at(m, x),
            None if first => m.first_over,
            None => m.loudest,
        };
        let Some(peak) = sample else {
            return false;
        };
        self.seek(0);
        self.mix.cursor = Some(peak.seconds());
        self.mix.inspected = Some(peak);
        self.sync_voice_frame();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use studio_media::audio::{write_wav, PcmBuffer};
    use studio_media::player::timeline::RATE as HZ;

    #[test]
    fn peak_jump_pauses_and_retains_last_subframe_until_playback_or_invalidation() {
        let plan = cutscene::plan(
            &cutscene::parse(&TEMPLATE.replace("NAME", "voices")).unwrap(),
            "voices",
        )
        .unwrap();
        let end = (plan.duration * HZ as f64).round() as usize;
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("tail.wav");
        let pcm = PcmBuffer {
            channels: 1,
            sample_rate: HZ as u32,
            samples: vec![0.25, 0.6, 0.8],
        };
        write_wav(&pcm, &file, 16).unwrap();
        let mut builder = Builder::new(plan.duration).unwrap();
        let bytes = std::fs::read(file).unwrap();
        for _ in 0..2 {
            builder.add((end - 3) as f64 / HZ as f64, &bytes).unwrap();
        }
        let mix = builder.finish().unwrap();
        let mut t = Transport {
            source: Some((".".into(), "test".into(), Arc::new(plan))),
            mix: Monitor {
                open: true,
                silent: true,
                sink: Some(mix.play(0., true, Instant::now()).unwrap()),
                mix: Some(mix),
                ..Default::default()
            },
            ..Default::default()
        };
        for x in [0., -1., f64::NAN, 1.2] {
            assert!(!t.inspect_peak(Some(x), false));
        }
        assert!(t.mix.playing());
        assert!(t.inspect_peak(None, true));
        assert_eq!(t.mix.inspected.unwrap().frame, end - 2);
        assert!(!t.mix.playing());
        assert!(t.inspect_peak(Some(1.), false));
        let final_sample = (end - 1) as f64 / HZ as f64;
        assert_eq!(t.frame, t.last());
        assert_eq!(t.position(), final_sample);
        // A delayed Play after losing activation must leave the inspected sample intact.
        t.drive(Command::PreviewPlayback, Instant::now());
        assert!(!t.mix.checking() && !t.mix.playing());
        assert_eq!(t.mix.inspected.unwrap().frame, end - 1);
        assert_eq!(t.position(), final_sample);
        t.mix.window_active = true;
        assert!(!t.mix.checking() && !t.mix.playing());
        t.drive(Command::PreviewPlayback, Instant::now());
        assert!(t.mix.checking());
        assert!(t.mix.inspected.is_none());
        assert_eq!(t.position(), final_sample);
        t.mix.fail("Changed".into());
        assert!(!t.inspect_peak(None, false));
        assert!(!t.mix.playable() && !t.mix.checking());
        assert!(t.mix.bins().is_none());
    }
}
