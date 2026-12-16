//! One review owns its decoded snapshots. Switching sides drops the transport,
//! keeps the listening mode and never opens an output until the user presses Play.
use super::*;
use std::path::Path;
use studio_media::player::{
    audition::{Clip, Level, Monitor},
    AudioPlayer,
};

type Prepared = Result<Arc<Clip>, String>;

pub(super) struct Session {
    primary: PathBuf,
    peer: Option<PathBuf>,
    owner: Arc<()>,
    clips: Option<(Prepared, Option<Prepared>)>,
    matched: bool,
    looped: bool,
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
            activation: None,
            player: None,
            monitor: None,
            player_err: (!cfg!(any(windows, target_os = "macos")))
                .then(|| "Audio output is unavailable on this platform".to_owned()),
            #[cfg(debug_assertions)]
            targets: Default::default(),
        }))
    }
}

pub struct AudioState {
    pub(super) clip: Arc<Clip>,
    pub(super) player: Option<AudioPlayer>,
    pub(super) player_err: Option<String>,
    pub(super) looped: bool,
    monitor: Option<Monitor>,
    level: Option<Level>,
    paired: bool,
    matched: bool,
    activation: Option<(gpui::AnyWindowHandle, gpui::Subscription)>,
    #[cfg(debug_assertions)]
    targets: std::rc::Rc<std::cell::RefCell<[Option<Bounds<Pixels>>; 2]>>,
}

impl AudioState {
    pub(super) fn duration(&self) -> f32 {
        self.clip.stats.duration_s as f32
    }

    pub(super) fn stop(&mut self) {
        if let Some(mut player) = self.player.take() {
            player.stop();
        }
        self.monitor = None;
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
        self.stop();
        // Connect on explicit input only and pick up a new OS output after Stop.
        let result = connect().and_then(|mut player| {
            let (monitor, stream) = self.clip.stream(self.selected_level(), self.looped);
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
        let content = session.content(path);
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
        }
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
}
