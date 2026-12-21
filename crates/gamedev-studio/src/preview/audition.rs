//! One review owns its decoded snapshots. Switching sides drops the transport,
//! keeps the listening mode and never opens an output until the user presses Play.
#[cfg(debug_assertions)]
mod seam_check;
use super::*;
use std::path::Path;
use studio_media::player::{
    AudioPlayer,
    audition::{Clip, Level, Monitor, Stream},
};

type Prepared = Result<Arc<Clip>, String>;

pub(super) struct Session {
    primary: PathBuf,
    peer: Option<PathBuf>,
    owner: Arc<()>,
    clips: Option<(Prepared, Option<Prepared>)>,
    matched: bool,
    looped: bool,
    pub(super) initial_cue_s: f64,
}

impl Session {
    fn content(&self, path: &Path) -> Content {
        let Some((primary, peer)) = &self.clips else {
            return Content::Loading;
        };
        let (clip, other) = if path == self.primary {
            (primary, peer.as_ref())
        } else if let Some(other) = peer.as_ref().filter(|_| self.peer.as_deref() == Some(path)) {
            (other, Some(primary))
        } else {
            return Content::Error("Audio selection changed.".into());
        };
        let clip = match clip {
            Ok(c) => c,
            Err(e) => return Content::Error(e.clone()),
        };
        let level = match other {
            Some(Ok(other)) => clip.level(Some(other)),
            Some(Err(_)) => None,
            None => clip.level(None),
        };
        Content::Audio(Box::new(AudioState {
            clip: clip.clone(),
            level,
            paired: other.is_some(),
            matched: self.matched && level.is_some(),
            looped: self.looped,
            seam: false,
            cue_s: self.initial_cue_s.min(clip.stats.duration_s),
            activation: None,
            player: None,
            monitor: None,
            player_err: (!cfg!(any(windows, target_os = "macos")))
                .then(|| "Audio output is unavailable on this platform".to_owned()),
            #[cfg(debug_assertions)]
            targets: Default::default(),
            #[cfg(debug_assertions)]
            probe: Default::default(),
        }))
    }
}

pub struct AudioState {
    pub(super) clip: Arc<Clip>,
    pub(super) player: Option<AudioPlayer>,
    pub(super) player_err: Option<String>,
    pub(super) looped: bool,
    pub(super) seam: bool,
    cue_s: f64,
    monitor: Option<Monitor>,
    level: Option<Level>,
    paired: bool,
    matched: bool,
    activation: Option<(gpui::AnyWindowHandle, gpui::Subscription)>,
    #[cfg(debug_assertions)]
    probe: seam_check::Probe,
    #[cfg(debug_assertions)]
    targets: std::rc::Rc<std::cell::RefCell<[Option<Bounds<Pixels>>; 2]>>,
}

impl AudioState {
    pub(super) fn duration(&self) -> f32 {
        self.clip.stats.duration_s as f32
    }

    pub(super) fn seam_view(&self) -> Option<&studio_media::player::audition::Seam> {
        self.seam.then(|| self.clip.seam()).flatten()
    }

    fn switch_seam(&mut self, expected: bool) -> bool {
        if self.seam != expected || self.clip.seam().is_none() {
            return false;
        }
        self.stop();
        self.seam = !expected;
        true
    }

    fn source(&self) -> anyhow::Result<(Monitor, Stream)> {
        if self.seam {
            self.clip
                .seam_stream(self.selected_level())
                .ok_or_else(|| anyhow::anyhow!("A loop boundary needs at least two audio frames."))
        } else {
            Ok(self
                .clip
                .stream_from(self.selected_level(), self.looped, self.cue_s))
        }
    }

    pub(super) fn progress(&self, seconds: f64) -> f32 {
        if !seconds.is_finite() || seconds < 0. {
            return 0.;
        }
        if let Some(s) = self.seam_view() {
            // The one-pass excerpt must never wrap to zero with the source
            // loop preference, even while an output is draining its buffer.
            (seconds / (2. * s.seconds_per_side)).min(1.) as f32
        } else {
            let f = seconds / self.clip.stats.duration_s;
            (if self.looped || f > 1. { f.fract() } else { f }) as f32
        }
    }

    pub(super) fn position_s(&self) -> f64 {
        let Some(player) = &self.player else {
            return if self.seam { 0. } else { self.cue_s };
        };
        let receiving = player.is_playing() || player.is_paused();
        if let Some(seam) = self.seam_view() {
            return if receiving {
                player.position_s()
            } else {
                seam.seconds_per_side * 2.
            };
        }
        let duration = self.clip.stats.duration_s;
        if !receiving {
            return duration;
        }
        let time = self.cue_s + player.position_s();
        if self.looped || time > duration {
            time % duration
        } else {
            time
        }
    }

    pub(super) fn comparison_cue(&self) -> f64 {
        if self.seam {
            self.cue_s
        } else {
            self.position_s()
        }
    }

    pub(super) fn seek(&mut self, seconds: f64) -> bool {
        if self.seam || !seconds.is_finite() {
            return false;
        }
        self.stop();
        self.cue_s = seconds.clamp(0., self.clip.stats.duration_s);
        true
    }

    pub(super) fn time_bar(&self, progress: f32) -> gpui::Div {
        let row = div()
            .flex()
            .justify_between()
            .text_xs()
            .text_color(rgb(MUTED));
        if let Some(s) = self.seam_view() {
            let ms = s.seconds_per_side * 1000.;
            let span = if ms < 1. {
                format!("{ms:.3}")
            } else {
                format!("{ms:.1}")
            };
            row.child(format!("Last {span} ms"))
                .child(div().text_color(rgb(WARN)).child("Loop point"))
                .child(format!("First {span} ms"))
        } else {
            row.child(format!("{:.2} s", progress * self.duration()))
                .child(format!("{:.2} s", self.duration()))
        }
    }

    pub(super) fn seam_button(
        &self,
        generation: u64,
        cx: &mut Context<AssetPreview>,
    ) -> impl IntoElement {
        let enabled = self.clip.seam().is_some();
        let active = self.seam;
        let hint = if active {
            "Stop the excerpt and return to the full clip. The original loop preference is kept."
        } else if enabled {
            "Stop and inspect the last half-second into the first, or half of a shorter clip on each side. Press Play seam to hear one pass without a fade."
        } else {
            "Inspecting the loop point requires at least two audio frames."
        };
        let control = button(
            "audio-seam",
            if active { "Full clip" } else { "Inspect seam" },
            ACCENT,
        );
        #[cfg(debug_assertions)]
        let control = self.measure_seam(control);
        control
            .tooltip(crate::app::tooltip(hint))
            .when(enabled, |b| {
                b.on_click(cx.listener(move |view, _, w, cx| {
                    if view.generation != generation || !w.is_window_active() {
                        return;
                    }
                    let Content::Audio(audio) = &mut view.content else {
                        return;
                    };
                    if audio.switch_seam(active) {
                        cx.notify();
                    }
                }))
            })
            .when(!enabled, |b| b.opacity(0.45).cursor_default())
    }

    pub(super) fn stop(&mut self) {
        if let Some(mut player) = self.player.take() {
            player.stop();
        }
        self.monitor = None;
        self.cue_s = 0.;
    }

    fn selected_level(&self) -> Option<Level> {
        self.level.filter(|_| self.matched)
    }

    pub(super) fn toggle(&mut self, connect: impl FnOnce() -> anyhow::Result<AudioPlayer>) {
        if let Some(player) = self.player.as_ref() {
            if player.is_paused() || player.is_playing() {
                player.set_paused(!player.is_paused());
                return;
            }
        }
        let cue = self.cue_s;
        self.stop();
        if cue < self.clip.stats.duration_s {
            self.cue_s = cue;
        }
        // Connect on explicit input only and pick up a new OS output after Stop.
        let result = self.source().and_then(|(monitor, stream)| {
            let mut player = connect()?;
            player.play_preview(stream)?;
            self.monitor = Some(monitor);
            Ok(player)
        });
        match result {
            Ok(player) => {
                self.player = Some(player);
                self.player_err = None;
            }
            Err(e) => {
                #[cfg(debug_assertions)]
                if std::env::var_os("MAGS_EDITOR_LAB").is_some() {
                    eprintln!("MAGS_AUDIO unavailable · {}", e.root_cause());
                }
                self.player_err = Some(format!("{e:#}"));
            }
        }
    }

    pub(super) fn watch(
        &mut self,
        window: &mut Window,
        cx: &mut Context<AssetPreview>,
        generation: u64,
    ) {
        let handle = window.window_handle();
        if self
            .activation
            .as_ref()
            .is_some_and(|(owner, _)| *owner == handle)
        {
            return;
        }
        if self.activation.is_some() {
            self.stop();
        }
        self.activation = Some((
            handle,
            cx.observe_window_activation(window, move |view, window, cx| {
                if !window.is_window_active() && view.generation == generation {
                    view.stop_audio();
                    cx.notify();
                }
            }),
        ));
    }

    pub(super) fn controls(&self, generation: u64, cx: &mut Context<AssetPreview>) -> gpui::Div {
        let row = div().flex().flex_wrap().gap_1().items_center();
        let Some(plan) = self.level else {
            return row.text_xs().text_color(rgb(MUTED)).child(if self.paired {
                "Original levels · Matching needs measurable loudness and peak on both clips."
            } else {
                "Original level · No measurable loudness or peak to match."
            });
        };
        let option = |matched: bool, name: &'static str| {
            let control = button(
                if matched {
                    "listen-match"
                } else {
                    "listen-original"
                },
                name,
                if matched == self.matched {
                    ACCENT
                } else {
                    MUTED
                },
            );
            #[cfg(debug_assertions)]
            let control = if std::env::var_os("MAGS_CHECK_AUDIO_LEVELS").is_some() {
                let targets = self.targets.clone();
                control.relative().child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, _, _| {
                            targets.borrow_mut()[usize::from(matched)] = Some(bounds);
                        },
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                )
            } else {
                control
            };
            control.on_click(cx.listener(move |view, _, _, cx| {
                if view.generation != generation {
                    return;
                }
                let Content::Audio(audio) = &mut view.content else {
                    return;
                };
                if audio.level.is_none() {
                    return;
                }
                audio.matched = matched;
                if let Some(monitor) = &audio.monitor {
                    monitor.level(audio.selected_level());
                }
                if let Some(session) = &mut view.audio_session {
                    session.matched = matched;
                }
                cx.notify();
            }))
        };
        let status = if self.matched {
            format!(
                "Monitor {:+.1} dB · {:.1} LUFS target",
                plan.gain_db, plan.target_lufs
            )
        } else {
            format!("Original · Match {:+.1} dB", plan.gain_db)
        };
        row.child(option(false, "Original"))
            .child(option(
                true,
                if self.paired {
                    "Match A/B"
                } else {
                    "Level match"
                },
            ))
            .child(div().text_xs().text_color(rgb(TEXT)).child(status))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("Preview only · No boost"),
            )
    }
}

impl AssetPreview {
    #[cfg(debug_assertions)]
    pub(crate) fn level_probe(&self) -> Option<(Value, [gpui::Point<Pixels>; 2])> {
        let Content::Audio(audio) = &self.content else {
            return None;
        };
        let targets = audio.targets.borrow();
        let level = audio.level?;
        // Exercise the exact playback iterator, without opening an audio device.
        let (_, source) = audio.clip.stream(audio.selected_level(), false);
        let mut sum = 0f64;
        let mut count = 0;
        for sample in source.take(4800) {
            sum += f64::from(sample).powi(2);
            count += 1;
        }
        let snapshot = serde_json::json!({
            "paired":audio.paired, "matched":audio.matched,
            "samples":count, "rms":(sum / f64::from(count)).sqrt(),
            "duration":audio.duration(), "lufs":audio.clip.stats.integrated_lufs,
            "target":level.target_lufs, "applied_db":audio.selected_level().map_or(0.,|l|l.gain_db),
            "output_open":audio.player.is_some(), "output_error":audio.player_err.is_some(), "looped":audio.looped,
        });
        Some((snapshot, [targets[0]?.center(), targets[1]?.center()]))
    }

    pub(crate) fn open_verified_audio(
        &mut self,
        path: PathBuf,
        clip: Arc<Clip>,
        cx: &mut Context<Self>,
    ) {
        self.clear(cx);
        self.path = Some(path.clone());
        self.kind = Some(AssetKind::Audio);
        let session = Session {
            primary: path.clone(),
            peer: None,
            owner: Arc::new(()),
            clips: Some((Ok(clip), None)),
            matched: false,
            looped: false,
            initial_cue_s: 0.,
        };
        self.content = session.content(&path);
        self.audio_session = Some(session);
        cx.notify();
    }

    pub(super) fn prepare_audio(
        &mut self,
        path: PathBuf,
        peer: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let owner = Arc::new(());
        let request = Arc::downgrade(&owner);
        self.audio_session = Some(Session {
            primary: path.clone(),
            peer: peer.clone(),
            owner,
            clips: None,
            matched: false,
            looped: false,
            initial_cue_s: 0.,
        });
        self.content = Content::Loading;
        cx.spawn(async move |this, cx| {
            let active = request.clone();
            let clips = cx
                .background_executor()
                .spawn(async move {
                    let read = |path: &Path| {
                        Clip::read(path, || active.strong_count() > 0)
                            .map(Arc::new)
                            .map_err(|e| format!("{e:#}"))
                    };
                    let first = read(&path);
                    let second = peer
                        .as_deref()
                        .filter(|_| active.strong_count() > 0)
                        .map(read);
                    (first, second)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                let Some(session) = view
                    .audio_session
                    .as_mut()
                    .filter(|s| request.ptr_eq(&Arc::downgrade(&s.owner)))
                else {
                    return;
                };
                let Some(path) = view.path.as_deref() else {
                    return;
                };
                session.clips = Some(clips);
                view.content = session.content(path);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn switch_audio(&mut self, path: &Path, cx: &mut Context<Self>) -> bool {
        let Some(session) = self.audio_session.as_ref() else {
            return false;
        };
        if session.peer.is_none()
            || (session.primary != path && session.peer.as_deref() != Some(path))
        {
            return false;
        }
        let mut content = session.content(path);
        if let (Content::Audio(current), Content::Audio(next)) = (&self.content, &mut content) {
            next.seek(current.comparison_cue());
        }
        self.stop_audio();
        self.generation = self.generation.wrapping_add(1);
        self.path = Some(path.to_owned());
        self.content = content;
        cx.notify();
        true
    }

    pub(super) fn toggle_loop(&mut self, generation: u64, cx: &mut Context<Self>) {
        if generation != self.generation {
            return;
        }
        let Content::Audio(a) = &mut self.content else {
            return;
        };
        if a.seam {
            return;
        }
        a.looped = !a.looped;
        if let Some(monitor) = &a.monitor {
            monitor.looped(a.looped);
        }
        if let Some(session) = &mut self.audio_session {
            session.looped = a.looped;
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use studio_media::audio::PcmBuffer;

    fn clip(amplitude: f32) -> Arc<Clip> {
        Arc::new(
            Clip::from_pcm(PcmBuffer {
                channels: 1,
                sample_rate: 24_000,
                samples: (0..4800)
                    .map(|i| (i as f32 * 0.1).sin() * amplitude)
                    .collect(),
            })
            .unwrap(),
        )
    }
    fn session() -> Session {
        Session {
            primary: "new.wav".into(),
            peer: Some("old.wav".into()),
            owner: Arc::new(()),
            clips: Some((Ok(clip(0.8)), Some(Ok(clip(0.02))))),
            matched: true,
            looped: true,
            initial_cue_s: 0.,
        }
    }

    #[test]
    fn independently_decoded_audio_variant_holds_the_cue_within_the_clip() {
        let mut s = session();
        s.peer = None;
        s.clips.as_mut().unwrap().1 = None;
        s.initial_cue_s = 0.12;
        let Content::Audio(audio) = s.content(Path::new("new.wav")) else {
            panic!()
        };
        assert_eq!(audio.position_s(), 0.12);
        assert!(audio.player.is_none());

        s.initial_cue_s = 1.;
        let Content::Audio(audio) = s.content(Path::new("new.wav")) else {
            panic!()
        };
        assert_eq!(audio.position_s(), 0.2);
        assert!(audio.player.is_none());
    }

    #[test]
    fn a_seek_is_silent_and_uses_the_exact_decoded_frame_on_play() {
        let s = session();
        let Content::Audio(mut audio) = s.content(Path::new("new.wav")) else {
            panic!()
        };
        assert!(!audio.seek(f64::NAN));
        assert!(audio.seek(120. / 24_000.));
        assert!(!audio.seam && audio.player.is_none());
        assert_eq!(audio.position_s(), 0.005);
        let (_, mut start) = audio.source().unwrap();
        let (_, mut full) = audio.clip.stream(audio.selected_level(), false);
        assert_eq!(start.next(), full.nth(120));
        assert!(audio.seek(100.));
        assert_eq!(audio.position_s(), audio.clip.stats.duration_s);
        assert!(audio.switch_seam(false));
        assert!(!audio.seek(0.));
    }

    #[test]
    fn matching_follows_the_review_pair_without_playback_or_fallback_to_an_unrelated_file() {
        let mut s = session();
        let Content::Audio(a) = s.content(Path::new("new.wav")) else {
            panic!()
        };
        let Content::Audio(b) = s.content(Path::new("old.wav")) else {
            panic!()
        };
        assert_eq!(
            a.selected_level().unwrap().target_lufs,
            b.selected_level().unwrap().target_lufs
        );
        assert!(a.player.is_none() && b.player.is_none() && a.looped && b.looped);
        assert!(matches!(
            s.content(Path::new("wrong.wav")),
            Content::Error(_)
        ));
        s.clips.as_mut().unwrap().1 = Some(Err("unavailable".into()));
        let Content::Audio(a) = s.content(Path::new("new.wav")) else {
            panic!()
        };
        assert!(a.level.is_none() && !a.matched);
        assert!(matches!(s.content(Path::new("old.wav")), Content::Error(_)));
    }

    #[test]
    fn output_failure_keeps_the_waveform_and_retries_only_on_explicit_input() {
        let s = session();
        let Content::Audio(mut audio) = s.content(Path::new("new.wav")) else {
            panic!()
        };
        let original = audio.clip.envelope.clone();
        let mut tries = 0;
        for expected in 1..=2 {
            audio.toggle(|| {
                tries += 1;
                anyhow::bail!("output unavailable {tries}");
            });
            assert_eq!(tries, expected);
            assert_eq!(
                audio.player_err,
                Some(format!("output unavailable {expected}"))
            );
            assert!(audio.player.is_none() && audio.looped);
            assert_eq!(audio.clip.envelope, original);
        }
    }

    #[test]
    fn seam_is_an_explicit_one_shot_and_switching_versions_restores_the_full_take() {
        let s = session();
        let Content::Audio(mut a) = s.content(Path::new("new.wav")) else {
            panic!()
        };
        let original = a.clip.envelope.clone();
        assert!(!a.seam && a.looped && a.matched);
        assert!(a.switch_seam(false));
        assert!(!a.switch_seam(false)); // Ignore a second click from the prior paint.
        assert!(a.player.is_none() && a.monitor.is_none());
        assert_eq!(a.seam_view().unwrap().seconds_per_side, 0.1);
        assert_eq!(a.progress(0.1), 0.5);
        for value in [0.2, 0.25, 1.] {
            assert_eq!(a.progress(value), 1.);
        }
        assert_eq!(a.progress(f64::NAN), 0.);
        let (monitor, source) = a.source().unwrap();
        assert_eq!(source.take(4_801).count(), 4_800);
        a.monitor = Some(monitor);
        assert!(a.switch_seam(true));
        assert!(a.monitor.is_none() && a.player.is_none());
        assert!(a.matched && a.looped && !a.seam);
        assert_eq!(a.source().unwrap().1.take(4_801).count(), 4_801);
        assert_eq!(a.clip.envelope, original);
        assert!(a.switch_seam(false));
        let Content::Audio(b) = s.content(Path::new("old.wav")) else {
            panic!()
        };
        assert!(!b.seam && b.player.is_none() && b.matched && b.looped);
    }

    #[test]
    fn unavailable_device_cannot_switch_to_whole_file_or_autoplay_on_return() {
        let s = session();
        let Content::Audio(mut a) = s.content(Path::new("new.wav")) else {
            panic!()
        };
        assert!(a.switch_seam(false));
        a.toggle(|| anyhow::bail!("no output"));
        assert_eq!(a.player_err.as_deref(), Some("no output"));
        assert!(a.seam_view().is_some() && a.monitor.is_none() && a.player.is_none());
        assert!(a.switch_seam(true));
        assert!(a.seam_view().is_none() && a.monitor.is_none() && a.player.is_none());
    }
}
