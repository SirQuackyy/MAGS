//! Voice Quick Edit: hold the push-to-talk key (default Ctrl+Shift+Space, Cmd+Shift+Space on
//! macOS) or click the mic next to the prompt, speak, release — the transcript lands in the
//! prompt box for review (or is sent as a Quick Edit with "send on release").

use super::StudioApp;
use crate::widgets::{button, primary, section, theme::*};
use gpui::{div, prelude::*, px, rgb, Context, KeyDownEvent, KeyUpEvent, Keystroke, SharedString, Window};
use studio_core::events::Level;
use studio_core::voice::{self as v, VoiceBackend};
use studio_media::voice::Recorder;

#[derive(Default)]
pub struct VoiceUi {
    recorder: Option<Recorder>,
    /// Started by holding the push-to-talk key (release stops) vs. the mic button (toggle).
    by_key: bool,
    transcribing: bool,
    pub last_error: Option<String>,
    /// Recording-session counter (stale meter loops stop themselves).
    session: u64,
}

/// `ctrl-shift-space` / `cmd-shift-space` style spec → does this keystroke match?
pub fn ptt_matches(spec: &str, ks: &Keystroke) -> bool {
    let mut want = (false, false, false, false); // control, alt, shift, platform
    let mut key = None;
    for part in spec.split('-').map(str::trim).filter(|p| !p.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => want.0 = true,
            "alt" | "option" => want.1 = true,
            "shift" => want.2 = true,
            "cmd" | "super" | "win" | "platform" => want.3 = true,
            k => key = Some(k.to_owned()),
        }
    }
    let m = &ks.modifiers;
    key.as_deref() == Some(ks.key.as_str()) && (m.control, m.alt, m.shift, m.platform) == want
}

/// Just the non-modifier key of a spec (release of it ends push-to-talk).
pub fn ptt_key(spec: &str) -> String {
    spec.split('-').map(str::trim).rfind(|p| !matches!(p.to_ascii_lowercase().as_str(), "ctrl" | "control" | "alt" | "option" | "shift" | "cmd" | "super" | "win" | "platform")).unwrap_or("space").to_ascii_lowercase()
}

/// "ctrl-shift-space" → "Ctrl+Shift+Space".
pub fn ptt_label(spec: &str) -> String {
    spec.split('-')
        .map(|p| match p.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => "Ctrl".to_owned(),
            "cmd" | "platform" | "super" => "Cmd".to_owned(),
            "alt" | "option" => if cfg!(target_os = "macos") { "Option".to_owned() } else { "Alt".to_owned() },
            "shift" => "Shift".to_owned(),
            k => {
                let mut c = k.chars();
                c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

impl StudioApp {
    /// Root capture handler: push-to-talk key down.
    pub(super) fn voice_key_down(&mut self, ev: &KeyDownEvent, _w: &mut Window, cx: &mut Context<Self>) {
        let spec = self.backend.config().voice.push_to_talk;
        if !ptt_matches(&spec, &ev.keystroke) {
            return;
        }
        cx.stop_propagation();
        if ev.is_held || self.voice.recorder.is_some() {
            return;
        }
        self.voice_start(true, cx);
    }

    /// Root capture handler: push-to-talk key released.
    pub(super) fn voice_key_up(&mut self, ev: &KeyUpEvent, _w: &mut Window, cx: &mut Context<Self>) {
        if self.voice.recorder.is_none() || !self.voice.by_key {
            return;
        }
        if ev.keystroke.key == ptt_key(&self.backend.config().voice.push_to_talk) {
            cx.stop_propagation();
            self.voice_stop(cx);
        }
    }

    fn voice_start(&mut self, by_key: bool, cx: &mut Context<Self>) {
        if self.voice.transcribing {
            return;
        }
        let cfg = self.backend.config().voice;
        if let Err(why) = self.backend.voice_status().ready(&cfg) {
            self.voice.last_error = Some(why.clone());
            self.backend.log(Level::Warn, "voice", why);
            cx.notify();
            return;
        }
        match Recorder::start(cfg.max_seconds) {
            Ok(r) => {
                self.voice.recorder = Some(r);
                self.voice.by_key = by_key;
                self.voice.last_error = None;
                self.voice.session += 1;
                let session = self.voice.session;
                // ~20 fps meter; stops the take when the cap is reached
                cx.spawn(async move |this, cx| loop {
                    cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                    let keep = this
                        .update(cx, |app, cx| {
                            if app.voice.session != session || app.voice.recorder.is_none() {
                                return false;
                            }
                            if app.voice.recorder.as_ref().is_some_and(|r| r.finished()) {
                                app.voice_stop(cx);
                                return false;
                            }
                            cx.notify();
                            true
                        })
                        .unwrap_or(false);
                    if !keep {
                        break;
                    }
                })
                .detach();
            }
            Err(e) => {
                let msg = format!("{e:#}");
                self.voice.last_error = Some(msg.clone());
                self.backend.log(Level::Error, "voice", msg);
            }
        }
        cx.notify();
    }

    fn voice_stop(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.voice.recorder.take() else { return };
        let by_key = self.voice.by_key;
        let rec = match r.stop() {
            Ok(rec) => rec,
            Err(e) => {
                self.voice.last_error = Some(format!("{e:#}"));
                cx.notify();
                return;
            }
        };
        if rec.capped {
            self.backend.log(Level::Info, "voice", format!("recording stopped at the {:.0} s cap", rec.seconds));
        }
        if rec.is_silent() {
            self.voice.last_error = Some("didn't catch that (too short or too quiet)".into());
            cx.notify();
            return;
        }
        self.voice.transcribing = true;
        let send = by_key && self.backend.config().voice.send_on_release;
        let handle = self.backend.transcribe(rec);
        cx.spawn(async move |this, cx| {
            let r = handle.await;
            let _ = this.update(cx, |app, cx| {
                app.voice.transcribing = false;
                match r {
                    Ok(Ok(text)) if !text.trim().is_empty() => {
                        if send {
                            app.quick_edit(text, cx);
                        } else {
                            app.prompt.update(cx, |p, _| {
                                if !p.text.is_empty() && !p.text.ends_with(' ') {
                                    p.text.push(' ');
                                }
                                p.text.push_str(&text);
                            });
                        }
                    }
                    Ok(Ok(_)) => app.voice.last_error = Some("no speech recognised".into()),
                    Ok(Err(e)) => {
                        let msg = format!("{e:#}");
                        app.backend.log(Level::Error, "voice", msg.clone());
                        app.voice.last_error = Some(msg);
                    }
                    Err(e) => app.voice.last_error = Some(format!("transcription task failed: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// The mic button (with level meter) next to the prompt box.
    pub(super) fn mic_button(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let cfg = self.backend.config().voice;
        let label = ptt_label(&cfg.push_to_talk);
        if let Some(r) = &self.voice.recorder {
            let level = r.level();
            let secs = r.elapsed().as_secs_f32();
            return div()
                .flex()
                .flex_col()
                .gap_1()
                .child(button("mic", format!("■ {secs:.1}s"), ERR).on_click(cx.listener(|this, _, _, cx| this.voice_stop(cx))))
                .child(div().w(px(64.)).h(px(4.)).rounded_sm().bg(rgb(PANEL2)).child(div().h_full().rounded_sm().bg(rgb(OK)).w(px(64. * level))))
                .into_any_element();
        }
        if self.voice.transcribing {
            return button("mic", "… transcribing", MUTED).into_any_element();
        }
        let tip = self.voice.last_error.clone();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(button("mic", "🎙 Voice", if tip.is_some() { WARN } else { MUTED }).on_click(cx.listener(|this, _, _, cx| this.voice_start(false, cx))))
            .child(div().text_xs().text_color(rgb(if tip.is_some() { WARN } else { MUTED })).max_w(px(160.)).truncate().child(tip.unwrap_or_else(|| format!("hold {label}"))))
            .into_any_element()
    }

    /// Settings → Voice.
    pub(super) fn voice_settings_section(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let d = self.settings.draft.voice.clone();
        let status = self.backend.voice_status();
        let mut backends = vec![];
        for b in [VoiceBackend::Local, VoiceBackend::Openai] {
            let on = d.backend == b;
            backends.push(button(SharedString::from(format!("vb-{b:?}")), b.label(), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.settings.draft.voice.backend = b;
                cx.notify();
            })));
        }
        let mut models = vec![];
        for m in v::WHISPER_MODELS {
            let on = d.local_model == m.id;
            models.push(button(SharedString::from(format!("vm-{}", m.id)), m.title, if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.settings.draft.voice.local_model = m.id.to_owned();
                cx.notify();
            })));
        }
        let send = d.send_on_release;
        let local_line = match (&status.whisper_cli, &status.model) {
            (Some(w), Some(_)) => format!("✓ whisper.cpp at {} · model {}", w.display(), d.local_model),
            (Some(w), None) => format!("whisper.cpp at {} · model {} not downloaded", w.display(), d.local_model),
            (None, _) => "whisper.cpp not installed".to_owned(),
        };
        let local_ready = status.whisper_cli.is_some() && status.model.is_some();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section(format!("VOICE QUICK EDIT (hold {} or click 🎙 next to the prompt)", ptt_label(&d.push_to_talk))))
            .child(div().flex().flex_wrap().gap_1().children(backends))
            .when(d.backend == VoiceBackend::Openai, |e| {
                e.child(div().text_xs().text_color(rgb(WARN)).child(format!(
                    "Your recording is uploaded to OpenAI ({}) with OPENAI_API_KEY{}. Pick Local to keep audio on this machine.",
                    d.openai_model,
                    if status.openai_key { "" } else { " — not set yet: Toolchain → API keys" }
                )))
            })
            .child(div().flex().flex_wrap().gap_1().children(models))
            .child(div().text_xs().text_color(rgb(if local_ready { OK } else { MUTED })).child(local_line))
            .when(!local_ready, |e| {
                e.child(primary("voice-install", "Install local speech-to-text (once for this machine)", OK).on_click(cx.listener(|this, _, _, cx| {
                    // the selected model must be saved first so the installer fetches it
                    let mut c = this.backend.config();
                    c.voice.local_model = this.settings.draft.voice.local_model.clone();
                    this.backend.save_config(c);
                    this.backend.install_voice();
                    cx.notify();
                })))
                .child(div().text_xs().text_color(rgb(MUTED)).child(if cfg!(windows) {
                    format!("Downloads whisper.cpp {} (SHA-256 pinned) and the model (pinned) into the studio data folder.", v::WHISPER_CLI_WINDOWS.version)
                } else {
                    format!("Runs `{}` and downloads the model (SHA-256 pinned) into the studio data folder.", v::WHISPER_BREW.install_hint())
                }))
            })
            .child(
                button("voice-send", format!("{}Send as Quick Edit when the key is released (off: review the text first)", if send { "● " } else { "○ " }), if send { ACCENT } else { MUTED })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings.draft.voice.send_on_release = !this.settings.draft.voice.send_on_release;
                        cx.notify();
                    })),
            )
            .when(cfg!(target_os = "macos"), |e| e.child(div().text_xs().text_color(rgb(MUTED)).child("macOS asks for microphone access the first time you record.")))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_to_talk_spec_parsing() {
        let ks = Keystroke::parse("ctrl-shift-space").unwrap();
        assert!(ptt_matches("ctrl-shift-space", &ks));
        assert!(!ptt_matches("ctrl-space", &ks));
        assert!(!ptt_matches("cmd-shift-space", &ks));
        let mac = Keystroke::parse("cmd-shift-space").unwrap();
        assert!(ptt_matches("cmd-shift-space", &mac));
        assert!(ptt_matches("ctrl-alt-f13", &Keystroke::parse("ctrl-alt-f13").unwrap()));
        assert_eq!(ptt_key("ctrl-shift-space"), "space");
        assert_eq!(ptt_key("cmd-f13"), "f13");
        assert_eq!(ptt_label("ctrl-shift-space"), "Ctrl+Shift+Space");
        assert_eq!(ptt_label("cmd-shift-space"), "Cmd+Shift+Space");
    }
}
