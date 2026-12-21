//! Explicit, voice-only audition. The regular storyboard remains silent.
//! The mix uses the saved cue clock and opens no device until explicit playback.
use super::*;
use anyhow::{ensure, Context as _, Result};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, time::Duration};
use studio_media::player::timeline::{Builder, Mix, Peak, Sink};

#[cfg(debug_assertions)]
mod check;
mod output;
pub(super) mod peaks;
struct Revision {
    root: PathBuf,
    script: String,
    text: Arc<str>,
    assets: BTreeMap<String, (waves::Stamp, [u8; 32])>,
}
impl Revision {
    fn valid(&self) -> bool {
        if trim::script_bytes(&self.root, &self.script).as_deref() != Some(self.text.as_ref()) {
            return false;
        }
        self.assets.iter().all(|(path, (stamp, digest))| {
            waves::stamp(&self.root, path).ok() == Some(*stamp)
                && waves::bytes(&self.root, path, *stamp)
                    .is_ok_and(|b| <[u8; 32]>::from(Sha256::digest(b)) == *digest)
        })
    }
}

fn prepare(
    root: PathBuf,
    script: String,
    text: Arc<str>,
    p: &CutscenePlan,
    solo: Option<usize>,
    active: impl Fn() -> bool,
) -> Result<(Mix, Arc<Revision>)> {
    ensure!(active(), "Mix closed");
    ensure!(
        cutscene::plan(&cutscene::parse(&text)?, &p.name)? == *p,
        "Script changed before preparation"
    );
    let cues = match solo {
        Some(i) => std::slice::from_ref(p.audio.get(i).context("Voice cue changed")?),
        None => p.audio.as_slice(),
    };
    ensure!(cues.len() <= 128, "Mix supports up to 128 voice cues");
    ensure!(active(), "Mix closed");
    let mut builder = Builder::new(p.duration)?;
    let mut remaining = 32 * 1024 * 1024;
    let mut assets = BTreeMap::new();
    let mut clips = BTreeMap::new();
    for cue in cues {
        ensure!(active(), "Mix closed");
        let bytes = match clips.entry(cue.path.clone()) {
            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::btree_map::Entry::Vacant(e) => {
                let check = |s: &'static str| anyhow::anyhow!("{} · {s}", cue.line);
                let stamp = waves::stamp(&root, &cue.path).map_err(check)?;
                let data = waves::bytes(&root, &cue.path, stamp).map_err(check)?;
                ensure!(data.len() <= remaining, "Combined clips exceed 32 MiB");
                remaining -= data.len();
                assets.insert(cue.path.clone(), (stamp, Sha256::digest(&data).into()));
                e.insert(data)
            }
        };
        ensure!(active(), "Mix closed");
        builder
            .add(cue.time, bytes)
            .with_context(|| format!("Voice cue {}", cue.line))?;
    }
    let receipt = Arc::new(Revision {
        root,
        script,
        text,
        assets,
    });
    ensure!(active(), "Mix closed");
    ensure!(receipt.valid(), "Source changed during preparation");
    Ok((builder.finish()?, receipt))
}

#[derive(Default)]
pub(super) struct Monitor {
    pub open: bool,
    silent: bool,
    output: output::Route,
    pub(super) solo: Option<usize>,
    mix: Option<Mix>,
    receipt: Option<Arc<Revision>>,
    pending: Option<Arc<()>>,
    check_due: Option<Instant>,
    sink: Option<Sink>,
    pub cursor: Option<f64>,
    inspected: Option<Peak>,
    #[cfg(debug_assertions)]
    jumps: [Rc<Cell<Option<Bounds<Pixels>>>>; 2],
    start_requested: bool,
    checking_start: bool,
    window_active: bool,
    activation: Option<gpui::Subscription>,
    focus: Option<gpui::Subscription>,
    #[cfg(debug_assertions)]
    lab: check::ReplayFocus,
    error: Option<String>,
    #[cfg(debug_assertions)]
    pub button: Rc<Cell<Option<Bounds<Pixels>>>>,
}
impl Monitor {
    pub(super) fn playing(&self) -> bool {
        self.sink.is_some()
    }
    pub(super) fn cue(&mut self) {
        self.pause();
        self.cursor = None;
        self.inspected = None;
    }
    pub(super) fn pause(&mut self) {
        if let Some(mut active) = self.sink.take() {
            self.cursor = Some(active.position(Instant::now()).0);
        }
        if self.checking_start {
            self.pending = None;
            self.checking_start = false;
        }
        self.start_requested = false;
    }
    pub(super) fn toggle(&mut self) {
        if self.playing() || self.start_requested || self.checking_start {
            self.pause();
        } else if self.window_active && self.mix.is_some() {
            self.inspected = None;
            self.start_requested = true;
            self.pending = None;
        }
    }
    fn fail(&mut self, reason: String) {
        self.pause();
        self.pending = None;
        self.inspected = None;
        self.receipt = None;
        self.mix = None;
        self.error = Some(reason);
    }
    pub(super) fn tick(&mut self, now: Instant, cx: &mut Context<StudioApp>) {
        if !self.open || self.pending.is_some() {
            return;
        }
        let play = std::mem::take(&mut self.start_requested);
        if !play && self.check_due.is_none_or(|due| now < due) {
            return;
        }
        let Some(receipt) = self.receipt.clone() else {
            return;
        };
        let request = Arc::new(());
        let token = Arc::downgrade(&request);
        self.checking_start = play;
        self.pending = Some(request);
        cx.spawn(async move |owner, cx| {
            let pending = token.clone();
            let good = cx
                .background_executor()
                .spawn(async move { pending.strong_count() > 0 && receipt.valid() })
                .await;
            let _ = owner.update(cx, |s, cx| {
                let visible = s.tab == crate::app::Tab::Cutscenes
                    && !s.palette_open
                    && s.editor_visible()
                    && s.cutscene_ui.loaded_root == s.output_root();
                let t = &mut s.cutscene_ui.transport;
                let seconds = t.position();
                let m = &mut t.mix;
                if !m
                    .pending
                    .as_ref()
                    .is_some_and(|r| token.ptr_eq(&Arc::downgrade(r)))
                {
                    return;
                }
                m.pending = None;
                m.checking_start = false;
                m.check_due = Some(Instant::now() + Duration::from_secs(2));
                if !good {
                    m.fail(format!(
                        "Source changed · {} and prepare again",
                        m.close_label()
                    ));
                    t.sync_voice_frame();
                    t.waves.refresh = true;
                    cx.notify();
                } else if play && visible && m.window_active {
                    let Some(buffer) = &m.mix else {
                        return;
                    };
                    let now = Instant::now();
                    let play = buffer.play_on(
                        seconds,
                        m.solo.is_some(),
                        m.silent,
                        m.output.selected(),
                        now,
                    );
                    match play {
                        Ok(sink) => {
                            m.sink = Some(sink);
                            m.error = None;
                        }
                        Err(e) => m.error = Some(e.to_string()),
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn label(&self) -> &'static str {
        match (self.solo.is_some(), self.silent) {
            (true, true) => "Solo cue · Silent lab",
            (true, false) => "Solo cue · Local",
            (false, true) => "Voice mix · Silent lab",
            (false, false) => "Voice mix · Local",
        }
    }

    pub(super) fn play_label(&self) -> &'static str {
        if self.solo.is_some() {
            "Play cue"
        } else {
            "Play mix"
        }
    }

    fn close_label(&self) -> &'static str {
        if self.solo.is_some() {
            "Close cue"
        } else {
            "Close mix"
        }
    }

    pub(super) fn checking(&self) -> bool {
        self.start_requested || self.checking_start
    }
    pub(super) fn at_end(&self, seconds: f64) -> bool {
        self.mix.as_ref().is_some_and(|m| {
            (seconds * studio_media::player::timeline::RATE as f64).round() as usize >= m.frames()
        })
    }
    pub(super) fn playable(&self) -> bool {
        self.mix.is_some()
    }
}

impl Transport {
    pub(super) fn audio_tick(&mut self, now: Instant) -> bool {
        let Some(active) = &mut self.mix.sink else {
            return false;
        };
        let (seconds, done) = active.position(now);
        self.mix.cursor = Some(seconds);
        if done {
            self.mix.sink = None;
        }
        self.sync_voice_frame() || done
    }

    // Pausing samples a more recent device clock than the preceding draw.
    // Clamp and display that exact cursor, even while there are no ticks.
    pub(super) fn sync_voice_frame(&mut self) -> bool {
        let Some(seconds) = self.mix.cursor else {
            return false;
        };
        let next = ((seconds * RATE + 1e-8).floor() as u64).min(self.last());
        if self.frame == next {
            return false;
        }
        self.frame = next;
        self.selected = None;
        true
    }

    pub(super) fn retain_voice_owner(&mut self, same_project: bool) -> bool {
        if same_project || !self.mix.open {
            return false;
        }
        // Dropping the whole monitor releases the sink, PCM and subscriptions,
        // including when another project becomes active on a different tab.
        self.mix = Monitor::default();
        self.started = None;
        self.dragging = false;
        true
    }

    pub(super) fn pause_voice(&mut self) {
        self.mix.pause();
        self.sync_voice_frame();
    }

    pub(super) fn mix_button(&self, cx: &mut Context<StudioApp>) -> impl IntoElement {
        let button = button(
            "story-audio",
            if self.mix.open {
                self.mix.close_label()
            } else {
                "Mix voices"
            },
            ACCENT,
        )
        .relative();
        #[cfg(debug_assertions)]
        let button = {
            let target = self.mix.button.clone();
            button.child(
                gpui::canvas(|_, _, _| {}, move |b, _, _, _| target.set(Some(b)))
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
        };
        button.on_click(cx.listener(|s, _, w, cx| {
            w.focus(&s.focus, cx);
            s.open_story_mix(None, w, cx);
        }))
    }
}

impl StudioApp {
    pub(super) fn open_story_mix(
        &mut self,
        cue: Option<(usize, &Arc<CutscenePlan>)>,
        w: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let silent = self.backend.studio().is_none() || crate::app::editor::lab().is_some();
        if self.tab != crate::app::Tab::Cutscenes
            || self.palette_open
            || self.cutscene_ui.loaded_root != self.output_root()
        {
            return;
        }
        let solo_visible = self.editor_visible() && w.is_window_active();
        let t = &mut self.cutscene_ui.transport;
        if let Some((index, source)) = cue {
            if !solo_visible
                || t.solo_target() != Some(index)
                || !t
                    .source
                    .as_ref()
                    .is_some_and(|(_, _, p)| Arc::ptr_eq(p, source))
            {
                return;
            }
        }
        if t.draft.is_some() {
            return;
        }
        t.started = None;
        t.key_lane.selected = None;
        t.dragging = false;
        t.notice = None;
        if t.mix.open {
            t.mix = Monitor::default();
            cx.notify();
            return;
        }
        let Some((root, rel, plan)) = t.source.clone() else {
            return;
        };
        let Some(text) = t.saved.clone() else {
            t.notice = Some("Local script required".into());
            cx.notify();
            return;
        };
        let request = Arc::new(());
        let token = Arc::downgrade(&request);
        let solo = cue.map(|(index, _)| index);
        t.mix = Monitor {
            open: true,
            silent,
            solo,
            pending: Some(request),
            window_active: w.is_window_active(),
            ..Monitor::default()
        };
        t.mix.activation = Some(cx.observe_window_activation(w, |s, w, cx| {
            // A queued transport command can arrive after the deactivation callback.
            // Re-activation permits a new command and never resumes a paused voice.
            s.cutscene_ui.transport.mix.window_active = w.is_window_active();
            if !w.is_window_active() {
                #[cfg(debug_assertions)]
                s.cutscene_ui.transport.mix.note_focus_loss(w);
                s.cutscene_ui.transport.mix.output.dismiss();
                s.cutscene_ui.transport.pause_voice();
                cx.notify();
            }
        }));
        t.mix.focus = Some(cx.on_blur(&self.focus, w, |s, _w, cx| {
            #[cfg(debug_assertions)]
            s.cutscene_ui.transport.mix.note_focus_loss(_w);
            s.cutscene_ui.transport.mix.output.dismiss();
            s.cutscene_ui.transport.pause_voice();
            cx.notify();
        }));
        cx.spawn(async move |owner, cx| {
            let pending = token.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    prepare(root, rel, text, &plan, solo, || pending.strong_count() > 0)
                })
                .await;
            let _ = owner.update(cx, |s, cx| {
                let m = &mut s.cutscene_ui.transport.mix;
                if !m
                    .pending
                    .as_ref()
                    .is_some_and(|r| token.ptr_eq(&Arc::downgrade(r)))
                {
                    return;
                }
                m.pending = None;
                match result {
                    Ok((buffer, receipt)) => {
                        m.mix = Some(buffer);
                        m.receipt = Some(receipt);
                        m.check_due = Some(Instant::now() + Duration::from_secs(2));
                    }
                    Err(e) => m.fail(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use studio_media::audio::{write_wav, PcmBuffer};
    #[test]
    fn a_pause_between_draws_keeps_the_frame_and_sample_clock_together() {
        let plan = cutscene::plan(
            &cutscene::parse(&TEMPLATE.replace("NAME", "voices")).unwrap(),
            "voices",
        )
        .unwrap();
        let mut t = Transport {
            source: Some((".".into(), "test".into(), Arc::new(plan))),
            frame: 103,
            selected: Some(0),
            ..Default::default()
        };
        t.mix.cursor = Some(3.4715833333333332);
        t.pause_voice();
        assert_eq!(t.frame, 104);
        assert_eq!(t.selected, None);
        assert_eq!(t.position(), 3.4715833333333332);
    }

    #[test]
    fn voice_receipt_binds_plan_and_clip_bytes_and_refuses_partial_mixes() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let rel = "Design/cutscenes/voices.toml";
        let script = Arc::<str>::from(TEMPLATE.replace("NAME", "voices").replace(
            "at = 0.5, speaker",
            "at = 0.5, audio = \"Assets/Tone.wav\", speaker",
        ));
        fs::create_dir_all(root.join("Design/cutscenes")).unwrap();
        fs::create_dir(root.join("Assets")).unwrap();
        let file = root.join("Assets/Tone.wav");
        fs::write(root.join(rel), script.as_bytes()).unwrap();
        let p = cutscene::plan(&cutscene::parse(&script).unwrap(), "voices").unwrap();
        let build = || {
            prepare(
                root.clone(),
                rel.to_owned(),
                script.clone(),
                &p,
                None,
                || true,
            )
        };
        assert!(build().is_err());
        fs::write(&file, "version https://git-lfs.github.com/spec/v1\n").unwrap();
        assert!(build().is_err());
        let pcm = PcmBuffer {
            channels: 1,
            sample_rate: 44_100,
            samples: vec![0.25; 4410],
        };
        write_wav(&pcm, &file, 16).unwrap();
        let (mix, r) = build().unwrap();
        assert!(r.valid());
        assert_eq!(mix.count, 1);
        let mut t = Transport::default();
        let token = Arc::new(());
        let pending = Arc::downgrade(&token);
        t.mix = Monitor {
            open: true,
            silent: true,
            sink: Some(mix.play(4.5, true, Instant::now()).unwrap()),
            mix: Some(mix),
            receipt: Some(r.clone()),
            pending: Some(token),
            ..Monitor::default()
        };
        assert!(!t.retain_voice_owner(true));
        assert!(t.mix.playing() && t.mix.playable());
        t.mix.pause();
        t.mix.toggle();
        assert!(
            !t.mix.start_requested,
            "An inactive window must reject a late Play"
        );
        t.mix.window_active = true;
        assert!(
            !t.mix.start_requested,
            "Activation must not resume the previous voice"
        );
        let held = t.mix.pending.take();
        t.mix.toggle();
        assert!(t.mix.start_requested);
        t.mix.pending = held;
        assert_eq!(pending.strong_count(), 1);
        assert!(t.retain_voice_owner(false));
        assert!(!t.mix.playing() && !t.mix.playable() && !t.mix.open);
        assert_eq!(pending.strong_count(), 0);
        assert!(prepare(
            root.clone(),
            rel.to_owned(),
            script.clone(),
            &p,
            None,
            || pending.strong_count() > 0
        )
        .is_err());
        let polls = std::cell::Cell::new(0);
        let canceled = prepare(
            root.clone(),
            rel.to_owned(),
            script.clone(),
            &p,
            None,
            || {
                polls.set(polls.get() + 1);
                polls.get() < 4
            },
        );
        assert_eq!(canceled.err().unwrap().to_string(), "Mix closed");
        let partial = Arc::<str>::from(script.replace(
            "dialogue = [",
            r#"dialogue = [{line="missing", at=2.5, audio="Assets/Unknown.wav"}, "#,
        ));
        fs::write(root.join(rel), partial.as_bytes()).unwrap();
        let partial_plan = cutscene::plan(&cutscene::parse(&partial).unwrap(), "voices").unwrap();
        let error = prepare(
            root.clone(),
            rel.to_owned(),
            partial.clone(),
            &partial_plan,
            None,
            || true,
        )
        .err()
        .unwrap();
        assert!(error.to_string().contains("missing · Missing clip"));
        let index = partial_plan
            .audio
            .iter()
            .position(|cue| cue.path == "Assets/Tone.wav")
            .unwrap();
        let (solo, receipt) = prepare(
            root.clone(),
            rel.to_owned(),
            partial,
            &partial_plan,
            Some(index),
            || true,
        )
        .unwrap();
        assert_eq!(receipt.assets.len(), 1);
        assert_eq!(solo.count, 1);
        let now = Instant::now();
        let mut playback = solo.play_solo(3., true, now).unwrap();
        assert_eq!(playback.position(now), (4.5, false));
        assert_eq!(playback.position(now + Duration::from_secs(1)), (4.6, true));
        assert!(playback.silent_peak().unwrap() > 0.);
        let mut replay = solo.play_solo(4.6, true, now).unwrap();
        assert_eq!(replay.position(now), (4.5, false));
        fs::write(root.join("Assets/Unknown.wav"), b"Unrelated cue").unwrap();
        assert!(receipt.valid());
        fs::write(root.join(rel), script.replace("Hero", "Lead")).unwrap();
        assert!(!r.valid());
        assert!(build().is_err());
        fs::write(root.join(rel), script.as_bytes()).unwrap();
        let (_, r) = build().unwrap();
        let mut swapped = fs::read(&file).unwrap();
        *swapped.last_mut().unwrap() ^= 1;
        fs::write(&file, swapped).unwrap();
        assert!(!r.valid());
    }
}
