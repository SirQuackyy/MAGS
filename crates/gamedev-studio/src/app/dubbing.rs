//! Localization tab → VOICE DUBBING: every voiced line × target locale with status chips
//! (missing / needs translation / no source clip / needs review / ready / too long / stale /
//! failed), a method switch (translated text → character voice, or dub the source recording),
//! "Plan dubs…" with a cost preview and explicit confirmation, a review queue with A/B
//! playback against the source line and Accept / Reject per line or locale, and "Update voice
//! library" (bridge → the lipsync kit's VoiceLibrary + the VoiceLines Asset Table).
//! Agents do the same through `voice_dub` / `voice_dub_status`.

mod waveforms;

use super::StudioApp;
use crate::widgets::{button, chip, primary, theme::*};
use gpui::{div, prelude::*, rgb, Context, SharedString};
use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Weak};
use studio_core::engine::Studio;
use studio_core::dubbing::{self, CellStatus, DubFilter, DubMethod, DubPending, DubPlan, DubSettings, Matrix, Translations};
use studio_core::events::Level;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Refresh {
    Passive,
    Saved,
    Unity,
}

#[derive(Default)]
pub struct DubUi {
    owner: Option<Weak<Studio>>,
    loaded_ms: i64,
    loading: bool,
    translations: Option<Translations>,
    translations_note: Option<String>,
    matrix: Option<Matrix>,
    settings: DubSettings,
    pending: DubPending,
    plan: Option<DubPlan>,
    plan_inputs: Arc<()>,
    running: bool,
    deciding: bool,
    status: Option<String>,
    player: Option<studio_media::player::AudioPlayer>,
    playing: Option<String>,
    playback_error: Option<String>,
    selected_line: Option<(String, String)>,
    waveforms: Option<waveforms::Comparison>,
    show_all: bool,
}

pub fn status_color(s: CellStatus) -> u32 {
    match s {
        CellStatus::Ready => OK,
        CellStatus::NeedsReview => ACCENT,
        CellStatus::TooLong | CellStatus::Stale => WARN,
        CellStatus::Failed => ERR,
        CellStatus::Missing => 0x6b7280,
        CellStatus::NeedsTranslation | CellStatus::NoSourceClip => 0x4b5263,
    }
}

/// Short chip text per status.
pub fn status_short(s: CellStatus) -> &'static str {
    match s {
        CellStatus::Ready => "ready",
        CellStatus::NeedsReview => "review",
        CellStatus::TooLong => "long",
        CellStatus::Stale => "stale",
        CellStatus::Failed => "failed",
        CellStatus::Missing => "—",
        CellStatus::NeedsTranslation => "no text",
        CellStatus::NoSourceClip => "no clip",
    }
}

#[derive(Clone)]
struct DubDecision {
    owner: Option<Weak<Studio>>,
    line: Option<String>,
    locale: String,
    reviewed: Vec<dubbing::PendingDub>,
    waveform_digest: Option<String>,
    accept: bool,
}

impl StudioApp {
    fn dub_refresh(&mut self, refresh: Refresh, cx: &mut Context<Self>) {
        let studio = self.backend.studio();
        let owner = studio.as_ref().map(Arc::downgrade);
        let changed = match (&self.dub_ui.owner, &owner) {
            (Some(old), Some(new)) => !old.ptr_eq(new),
            (None, None) => false,
            _ => true,
        };
        if changed {
            self.dub_ui = DubUi { owner: owner.clone(), ..Default::default() };
        }
        let (Some(studio), Some(owner)) = (studio, owner) else { return };
        let now = studio_core::db::now_ms();
        if self.dub_ui.loading || (refresh == Refresh::Passive && now - self.dub_ui.loaded_ms < 5000) {
            return;
        }
        self.dub_ui.loaded_ms = now;
        self.dub_ui.loading = true;
        let root = studio.paths.root.clone();
        let cached = if refresh == Refresh::Passive {
            self.dub_ui.translations.clone().zip(self.dub_ui.translations_note.clone())
        } else {
            self.dub_ui.plan = None;
            self.dub_ui.waveforms = None;
            self.dub_ui.plan_inputs = Arc::new(());
            None
        };
        self.run_bg(
            "dubbing",
            async move {
                let from_unity = if refresh == Refresh::Unity {
                    Some(studio.dub_translations_attached().await)
                } else {
                    None
                };
                Ok(tokio::task::spawn_blocking(move || {
                    let (tr, note) = match (cached, from_unity) {
                        (Some(cached), _) => cached,
                        (_, Some(Ok(translations))) => (translations, "Dialogue loaded from Unity".into()),
                        (None, unity_result) => {
                            let from_disk = dubbing::saved_dialogue_translations(&root);
                            let (tr, mut note) = match from_disk {
                                Ok(translations) => (translations, String::from("Dialogue from saved CSV")),
                                Err(error) if error.downcast_ref::<io::Error>().is_some_and(|e| e.kind() == io::ErrorKind::NotFound) => (
                                    BTreeMap::new(),
                                    "No saved Dialogue CSV. Export Dialogue or load tables from the attached Editor.".into(),
                                ),
                                Err(error) => (BTreeMap::new(), format!("Unable to read saved Dialogue CSV: {error:#}")),
                            };
                            if let Some(Err(error)) = unity_result {
                                note = format!("Unity tables unavailable. {note} · {error:#}");
                            }
                            (tr, note)
                        }
                    };
                    let snap = dubbing::Snapshot::load(&root);
                    let matrix = dubbing::matrix(&snap.inputs(&tr, &dubbing::empty_durations()));
                    (tr, note, matrix, snap.settings, snap.pending)
                }).await)
            },
            cx,
            move |app, loaded| {
                if !app.backend.studio().is_some_and(|studio| owner.ptr_eq(&Arc::downgrade(&studio))) {
                    return;
                }
                let ui = &mut app.dub_ui;
                ui.loading = false;
                match loaded {
                    Ok((tr, note, matrix, settings, pending)) => {
                        ui.translations_note = Some(note);
                        ui.translations = Some(tr);
                        ui.matrix = Some(matrix);
                        ui.settings = settings;
                        ui.pending = pending;
                    }
                    Err(error) => ui.status = Some(format!("Could not load dubbing preview: {error}")),
                }
            },
        );
    }

    fn dub_play(&mut self, rel: &str) {
        let Some(s) = self.backend.studio() else { return };
        if !self.dub_ui.owner.as_ref().is_some_and(|owner| owner.ptr_eq(&Arc::downgrade(&s))) {
            return;
        }
        self.dub_stop();
        let path = s.paths.root.canonicalize().and_then(|root| {
            let path = root.join(rel).canonicalize()?;
            if !path.starts_with(&root) || !path.is_file() {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "file is outside the project or is not a recording"));
            }
            Ok(path)
        });
        let Ok(path) = path else {
            self.dub_ui.playback_error = Some("Recording unavailable inside the current project. Refresh the preview to check for changes.".into());
            return;
        };
        if self.dub_ui.player.is_none() {
            match studio_media::player::AudioPlayer::new() {
                Ok(p) => self.dub_ui.player = Some(p),
                Err(e) => {
                    self.dub_ui.playback_error = Some(format!("Playback unavailable: {e:#}"));
                    return;
                }
            }
        }
        if let Some(p) = self.dub_ui.player.as_mut() {
            match p.play(&path, false) {
                Ok(()) => self.dub_ui.playing = Some(rel.to_owned()),
                Err(e) => self.dub_ui.playback_error = Some(format!("Could not play the recording: {e:#}")),
            }
        }
    }

    fn dub_stop(&mut self) {
        if let Some(player) = self.dub_ui.player.as_mut() {
            player.stop();
        }
        self.dub_ui.playing = None;
        self.dub_ui.playback_error = None;
    }

    fn dub_line_preview(&self, row: &dubbing::Row, cell: &dubbing::Cell, cx: &mut Context<Self>) -> impl IntoElement {
        let text = self.dub_ui.translations.as_ref()
            .and_then(|lines| lines.get(&row.line_id))
            .and_then(|line| line.get(&cell.locale))
            .filter(|s| !s.trim().is_empty());
        let source = row.source_clip.clone();
        let dub = cell.path.clone();
        let queued = self.dub_ui.pending.items.iter().any(|item| {
            item.line_id == row.line_id && item.locale == cell.locale
                && dub.as_deref() == Some(item.staged.as_str())
        });
        let comparison = |label: String, text: Option<&str>, empty: &'static str| {
            let text = text.map(|s| {
                let mut chars = s.chars();
                let mut shown: String = chars.by_ref().take(1200).collect();
                if chars.next().is_some() {
                    shown.push('…');
                }
                shown
            });
            div().flex_1().min_w_0().p_2().rounded_md().bg(rgb(PANEL))
                .child(div().text_xs().text_color(rgb(MUTED)).child(label))
                .child(div().text_sm().text_color(rgb(if text.is_some() { TEXT } else { MUTED }))
                    .child(text.unwrap_or_else(|| empty.into())))
        };
        div().flex().flex_col().gap_2().p_2().rounded_md().bg(rgb(PANEL2)).border_1().border_color(rgb(BORDER))
            .child(self.nav.sections.heading("Line preview", "Line preview"))
            .when_some(self.dub_ui.playback_error.clone(), |card, error| card.child(div().text_xs().text_color(rgb(WARN)).child(error)))
            .child(div().flex().flex_wrap().gap_2().items_center()
                .child(div().text_sm().text_color(rgb(TEXT)).child(format!("{} · {}", row.speaker, row.line_id)))
                .child(chip(cell.status.label(), status_color(cell.status)))
                .when_some(cell.ratio, |header, ratio| header.child(chip(format!("{:+.0}% vs source", (ratio - 1.0) * 100.0), MUTED))))
            .child(div().flex().gap_2()
                .child(comparison("Source dialogue".into(), Some(&row.text), "No source text"))
                .child(comparison(format!("{} translation", cell.locale), text.map(String::as_str), "No saved translation")))
            .when_some(cell.note.clone(), |card, note| card.child(div().text_xs().text_color(rgb(WARN)).child(note)))
            .when(queued, |card| card.child(div().text_xs().text_color(rgb(MUTED))
                .child("Compare this take in the review queue above.")))
            .when(!queued, |card| card.child(self.dub_waveforms(
                waveforms::Take::new(row, cell), "dub-waveforms".into(), cx,
            )))
            .child(div().flex().flex_wrap().gap_2().items_center()
                .when_some(source, |bar, path| bar.child(button("dub-line-source", "Play source", MUTED)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.dub_play(&path);
                        cx.notify();
                    }))))
                .when(row.source_clip.is_none(), |bar| bar.child(div().text_xs().text_color(rgb(MUTED)).child("No source recording")))
                .when_some(dub, |bar, path| bar.child(button("dub-line-localized", "Play localized clip", ACCENT)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.dub_play(&path);
                        cx.notify();
                    }))))
                .when(cell.path.is_none(), |bar| bar.child(div().text_xs().text_color(rgb(MUTED)).child("No localized recording")))
                .when(self.dub_ui.playing.is_some(), |bar| bar.child(button("dub-line-stop", "Stop audio", MUTED)
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.dub_stop();
                        cx.notify();
                    })))))
    }

    fn dub_set_method(&mut self, m: DubMethod, cx: &mut Context<Self>) {
        if self.dub_ui.loading || self.dub_ui.running {
            return;
        }
        let Some(s) = self.backend.studio() else { return };
        let mut st = DubSettings::load(&s.paths.root);
        st.method = m;
        match st.save(&s.paths.root) {
            Ok(()) => {
                self.dub_ui.settings = st;
                self.dub_ui.plan = None;
                self.dub_ui.plan_inputs = Arc::new(());
            }
            Err(e) => self.backend.log(Level::Error, "dubbing", format!("{e:#}")),
        }
        self.dub_ui.loaded_ms = 0;
        self.dub_refresh(Refresh::Passive, cx);
    }

    fn dub_decide(&mut self, decision: DubDecision, cx: &mut Context<Self>) {
        let Some(studio) = self.backend.studio() else { return };
        let owner = Arc::downgrade(&studio);
        if self.dub_ui.deciding || self.dub_ui.running
            || !decision.owner.as_ref().is_some_and(|old| old.ptr_eq(&owner))
            || !self.dub_ui.owner.as_ref().is_some_and(|old| old.ptr_eq(&owner))
        {
            return;
        }
        let root = studio.paths.root.clone();
        self.dub_ui.deciding = true;
        self.dub_ui.status = Some("Checking the queued take…".into());
        self.run_bg(
            "dubbing decision",
            async move {
                let result = tokio::task::spawn_blocking(move || {
                    dubbing::PendingWriter::open(&root)?.decide(
                        decision.line.as_deref(), &decision.locale, &decision.reviewed,
                        decision.accept, decision.waveform_digest.as_deref(),
                    )
                }).await;
                Ok(result.map_err(anyhow::Error::from).and_then(|decision| decision))
            },
            cx,
            move |app, result| {
                if !app.backend.studio().is_some_and(|s| owner.ptr_eq(&Arc::downgrade(&s))) {
                    return;
                }
                app.dub_ui.deciding = false;
                app.dub_ui.status = Some(match result {
                    Ok(message) => {
                        app.backend.log(Level::Info, "dubbing", message.clone());
                        message
                    }
                    Err(error) => format!("{error:#}"),
                });
                app.dub_ui.waveforms = None;
                app.dub_ui.loaded_ms = 0;
            },
        );
        cx.notify();
    }

    pub(super) fn dubbing_section(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let studio = self.backend.studio();
        let has_project = studio.is_some();
        let attached = studio.as_ref().is_some_and(|studio| {
            studio_core::unity::UnityBridge::new(&studio.paths.root, None).is_online()
        });
        self.dub_refresh(Refresh::Passive, cx);
        let ui = &self.dub_ui;
        let mut root = div().flex().flex_col().gap_2().child(self.nav.sections.heading("Voice Dubbing", "Voice dubbing — voiced lines in every target locale (ElevenLabs)"));
        if !has_project {
            return root.child(div().text_xs().text_color(rgb(MUTED)).child("Open a project first."));
        }
        let method = ui.settings.method;
        root = root.child(
            div()
                .flex()
                .gap_1()
                .flex_wrap()
                .items_center()
                .child(div().text_xs().text_color(rgb(MUTED)).child("Method:"))
                .child(button("dub-m-tts", DubMethod::Tts.label(), if method == DubMethod::Tts { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                    this.dub_set_method(DubMethod::Tts, cx);
                    cx.notify();
                })))
                .child(button("dub-m-dub", DubMethod::Dub.label(), if method == DubMethod::Dub { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                    this.dub_set_method(DubMethod::Dub, cx);
                    cx.notify();
                }))),
        );
        root = root.child(div().text_xs().text_color(rgb(MUTED)).child(match method {
            DubMethod::Tts => format!("Speaks each line's translation from the Dialogue table in the character's voice · billed per character · exact lip-sync · flags dubs > {}% longer than the source", ui.settings.max_growth_pct),
            DubMethod::Dub => format!("Sends the source recording to ElevenLabs Dubbing (keeps the performance, no translation needed) · billed per minute of audio · flags dubs > {}% longer", ui.settings.max_growth_pct),
        }));
        if let Some(n) = &ui.translations_note {
            root = root.child(div().text_xs().text_color(rgb(WARN)).child(n.clone()));
        }
        // counts
        if let Some(m) = &ui.matrix {
            root = root.child(div().flex().flex_wrap().gap_1().children(m.counts.iter().map(|(s, n)| chip(format!("{} {}", n, s.label()), status_color(*s)))));
            if m.locales.is_empty() {
                root = root.child(div().text_xs().text_color(rgb(MUTED)).child("No target locales yet — add them in LOCALES above."));
            }
        }
        root = root.child(
            div()
                .flex()
                .gap_1()
                .flex_wrap()
                .child(primary("dub-plan", if ui.running { "Dubbing…" } else { "Plan dubs…" }, if ui.running { MUTED } else { OK }).on_click(cx.listener(|this, _, _, cx| {
                    let Some(s) = this.backend.studio() else { return };
                    let owner = Arc::downgrade(&s);
                    if this.dub_ui.running || this.dub_ui.loading
                        || !this.dub_ui.owner.as_ref().is_some_and(|current| owner.ptr_eq(current))
                    {
                        return;
                    }
                    let root = s.paths.root.clone();
                    let tr = this.dub_ui.translations.clone().unwrap_or_default();
                    let plan_inputs = this.dub_ui.plan_inputs.clone();
                    this.run_bg("dubbing", async move {
                        Ok(tokio::task::spawn_blocking(move || {
                            let snap = dubbing::Snapshot::load(&root);
                            let durs = crate::backend::voice_dub::source_durations(&root, &snap);
                            dubbing::plan(&snap.inputs(&tr, &durs), &DubFilter::default())
                        }).await?)
                    }, cx, move |app, p: DubPlan| {
                        if !app.backend.studio().is_some_and(|studio| owner.ptr_eq(&Arc::downgrade(&studio)))
                            || !Arc::ptr_eq(&app.dub_ui.plan_inputs, &plan_inputs)
                            || app.dub_ui.running
                        {
                            return;
                        }
                        if p.jobs.is_empty() {
                            app.dub_ui.status = Some(dubbing::estimate(&p));
                            app.dub_ui.plan = None;
                        } else {
                            app.dub_ui.plan = Some(p);
                        }
                    });
                    cx.notify();
                })))
                .when(ui.running, |d| d.child(button("dub-stop", "Stop after this line", ERR).on_click(cx.listener(|_, _, _, cx| {
                    crate::backend::voice_dub::cancel();
                    cx.notify();
                }))))
                .child(button("dub-lib", "Update voice library in Unity", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                    if let Some(s) = this.backend.studio() {
                        this.run_bg("dubbing", async move { s.voice_library_build(true).await }, cx, |app, r: serde_json::Value| {
                            app.dub_ui.status = Some(format!("VoiceLibrary: {} clip(s), locales {}{}", r["clips"], r["locales"], r["assetTableError"].as_str().map(|e| format!(" · Asset Table: {e}")).unwrap_or_default()));
                        });
                    }
                    cx.notify();
                })))
                .child(button("dub-refresh", "Read saved Dialogue", MUTED).on_click(cx.listener(|this, _, _, cx| {
                    this.dub_refresh(Refresh::Saved, cx);
                    cx.notify();
                })))
                .when(attached, |row| row.child(button("dub-load-unity", "Load Unity tables", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                    this.dub_refresh(Refresh::Unity, cx);
                    cx.notify();
                })))),
        );
        if let Some(p) = ui.plan.clone() {
            let n = p.jobs.len();
            root = root.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(PANEL2))
                    .border_1()
                    .border_color(rgb(WARN))
                    .child(div().text_sm().text_color(rgb(TEXT)).child(format!("Generate {n} dubbed clip(s) with ElevenLabs?")))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(dubbing::estimate(&p)))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("Clips are staged in {} and wait for your review below · ELEVENLABS_API_KEY from Settings → API keys", dubbing::STAGE_DIR)))
                    .children(p.jobs.iter().take(8).map(|j| div().text_xs().text_color(rgb(MUTED)).truncate().child(format!("{} · {} · {}: {}", j.line_id, j.locale, j.speaker, j.text))))
                    .when(n > 8, |d| d.child(div().text_xs().text_color(rgb(MUTED)).child(format!("… and {} more", n - 8))))
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(primary("dub-go", format!("Generate {n} clip(s)"), OK).on_click(cx.listener(|this, _, _, cx| {
                                let Some(s) = this.backend.studio() else { return };
                                let owner = Arc::downgrade(&s);
                                if this.dub_ui.running || this.dub_ui.deciding
                                    || !this.dub_ui.owner.as_ref().is_some_and(|current| owner.ptr_eq(current))
                                {
                                    return;
                                }
                                let Some(p) = this.dub_ui.plan.take() else { return };
                                this.dub_ui.running = true;
                                let fut = this.backend.run_dubs(s.paths.root.clone(), p);
                                this.run_bg("dubbing", async move { Ok(fut.await) }, cx, move |app, result| {
                                    if !app.backend.studio().is_some_and(|studio| owner.ptr_eq(&Arc::downgrade(&studio))) {
                                        return;
                                    }
                                    app.dub_ui.running = false;
                                    app.dub_ui.loaded_ms = 0;
                                    let r = match result {
                                        Ok(run) => run,
                                        Err(error) => {
                                            let message = format!("Dubbing stopped · {error:#}");
                                            app.backend.log(Level::Warn, "dubbing", message.clone());
                                            app.dub_ui.status = Some(message);
                                            return;
                                        }
                                    };
                                    let msg = format!(
                                        "{} dub(s) ready for review{}{}{}",
                                        r.generated.len(),
                                        if r.flagged > 0 { format!(", {} flagged too long/short", r.flagged) } else { String::new() },
                                        if r.failed.is_empty() { String::new() } else { format!("; {} failed: {}", r.failed.len(), r.failed[0].2) },
                                        if r.cancelled { " (stopped)" } else { "" }
                                    );
                                    app.backend.log(if r.failed.is_empty() { Level::Info } else { Level::Warn }, "dubbing", msg.clone());
                                    app.dub_ui.status = Some(msg);
                                });
                                cx.notify();
                            })))
                            .child(button("dub-cancel", "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                                this.dub_ui.plan = None;
                                cx.notify();
                            }))),
                    ),
            );
        }
        if let Some(st) = &ui.status {
            root = root.child(div().text_xs().text_color(rgb(ACCENT)).child(st.clone()));
        }

        // ---- review queue
        let pending = ui.pending.clone();
        root = root.child(div().text_xs().text_color(rgb(MUTED)).mt_1().child(format!("REVIEW — {} dub(s) waiting (play the source and the dub, then Accept or Reject)", pending.items.len())));
        for (loc, n) in pending.by_locale() {
            let reviewed = pending.items.iter().filter(|item| item.locale == loc).cloned().collect();
            let accept = DubDecision { owner: ui.owner.clone(), line: None, locale: loc.clone(), reviewed, waveform_digest: None, accept: true };
            let reject = DubDecision { accept: false, ..accept.clone() };
            root = root.child(
                div()
                    .flex()
                    .gap_1()
                    .items_center()
                    .child(div().text_xs().text_color(rgb(TEXT)).w(gpui::px(70.)).child(format!("{loc} ({n})")))
                    .child(button(SharedString::from(format!("dub-acc-all-{loc}")), "Accept all", OK).on_click(cx.listener(move |this, _, _, cx| {
                        this.dub_decide(accept.clone(), cx);
                    })))
                    .child(button(SharedString::from(format!("dub-rej-all-{loc}")), "Reject all", ERR).on_click(cx.listener(move |this, _, _, cx| {
                        this.dub_decide(reject.clone(), cx);
                    }))),
            );
        }
        let playing = ui.playing.clone();
        if ui.selected_line.is_none() {
            if let Some(error) = &ui.playback_error {
                root = root.child(div().text_xs().text_color(rgb(WARN)).child(error.clone()));
            }
        }
        for (i, it) in pending.items.iter().take(40).enumerate() {
            let flagged = !it.flags.is_empty();
            let (src, dub) = (it.source_clip.clone(), it.staged.clone());
            let accept = DubDecision {
                owner: ui.owner.clone(),
                line: Some(it.line_id.clone()),
                locale: it.locale.clone(),
                reviewed: vec![it.clone()],
                waveform_digest: ui.waveforms.as_ref().and_then(|preview| preview.reviewed_digest(it)),
                accept: true,
            };
            let reject = DubDecision { accept: false, ..accept.clone() };
            let ratio = it.ratio.map(|r| format!("{:+.0}%", (r - 1.0) * 100.0)).unwrap_or_default();
            root = root.child(
                div()
                    .flex()
                    .flex_col()
                    .p_1()
                    .rounded_md()
                    .bg(rgb(PANEL2))
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .items_center()
                            .child(chip(it.locale.clone(), ACCENT))
                            .child(div().text_xs().font_family(MONO).text_color(rgb(MUTED)).child(it.line_id.clone()))
                            .child(div().text_xs().text_color(rgb(TEXT)).truncate().child(format!("{}: {}", it.speaker, it.text)))
                            .child(chip(format!("{:.1}s vs {:.1}s {}", it.duration_s, it.source_duration_s, ratio), if flagged { WARN } else { MUTED })),
                    )
                    .when(flagged, |d| d.child(div().text_xs().text_color(rgb(WARN)).child(it.flags.join(" · "))))
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(button(SharedString::from(format!("dub-a-{i}")), if playing.as_deref() == Some(src.as_str()) { "▶ source…" } else { "▶ Source" }, MUTED).on_click(cx.listener(move |this, _, _, cx| {
                                this.dub_play(&src);
                                cx.notify();
                            })))
                            .child(button(SharedString::from(format!("dub-b-{i}")), if playing.as_deref() == Some(dub.as_str()) { "▶ dub…" } else { "▶ Dub" }, ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                                this.dub_play(&dub);
                                cx.notify();
                            })))
                            .child(primary(SharedString::from(format!("dub-acc-{i}")), "Accept", OK).on_click(cx.listener(move |this, _, _, cx| {
                                this.dub_decide(accept.clone(), cx);
                            })))
                            .child(button(SharedString::from(format!("dub-rej-{i}")), "Reject", ERR).on_click(cx.listener(move |this, _, _, cx| {
                                this.dub_decide(reject.clone(), cx);
                            }))),
                    )
                    .child(self.dub_waveforms(
                        waveforms::Take::staged(it),
                        SharedString::from(format!("dub-staged-waveforms-{i}")),
                        cx,
                    )),
            );
        }

        // ---- matrix
        if let Some(m) = ui.matrix.clone() {
            let show_all = ui.show_all;
            let rows: Vec<_> = m.rows.iter().take(if show_all { 400 } else { 40 }).cloned().collect();
            root = root.child(div().text_xs().text_color(rgb(MUTED)).mt_1().child(format!("LINES × LOCALES — {} line(s){}", m.rows.len(), if m.rows.len() > rows.len() { format!(", showing {}", rows.len()) } else { String::new() })));
            root = root.child(
                div()
                    .flex()
                    .gap_1()
                    .child(div().w(gpui::px(220.)).text_xs().text_color(rgb(MUTED)).child("line"))
                    .children(m.locales.iter().map(|l| div().w(gpui::px(64.)).text_xs().text_color(rgb(MUTED)).child(l.clone()))),
            );
            for (ri, r) in rows.iter().enumerate() {
                let mut row = div().flex().gap_1().items_center().child(div().w(gpui::px(220.)).text_xs().text_color(rgb(TEXT)).truncate().child(format!("{} · {}: {}", r.line_id, r.speaker, r.text)));
                let mut selected_cell = None;
                for (ci, c) in r.cells.iter().enumerate() {
                    let key = (r.line_id.clone(), c.locale.clone());
                    let selected = ui.selected_line.as_ref() == Some(&key);
                    if selected {
                        selected_cell = Some(c);
                    }
                    row = row.child(button(
                        SharedString::from(format!("dub-c-{ri}-{ci}")),
                        status_short(c.status),
                        if selected { ACCENT } else { status_color(c.status) },
                    ).w(gpui::px(64.)).on_click(cx.listener(move |app, _, _, cx| {
                        app.dub_stop();
                        app.dub_ui.waveforms = None;
                        app.dub_ui.selected_line = (app.dub_ui.selected_line.as_ref() != Some(&key)).then(|| key.clone());
                        cx.notify();
                    })));
                }
                root = root.child(row);
                if let Some(cell) = selected_cell {
                    root = root.child(self.dub_line_preview(r, cell, cx));
                }
            }
            if m.rows.len() > 40 {
                root = root.child(button("dub-more", if show_all { "Show fewer" } else { "Show all lines" }, MUTED).on_click(cx.listener(|this, _, _, cx| {
                    this.dub_ui.show_all = !this.dub_ui.show_all;
                    cx.notify();
                })));
            }
        } else {
            root = root.child(div().text_xs().text_color(rgb(MUTED)).child("Loading voice lines…"));
        }
        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_status_has_a_chip() {
        for s in [CellStatus::Missing, CellStatus::NeedsTranslation, CellStatus::NoSourceClip, CellStatus::NeedsReview, CellStatus::Ready, CellStatus::TooLong, CellStatus::Stale, CellStatus::Failed] {
            assert!(!status_short(s).is_empty());
            assert_ne!(status_color(s), 0);
        }
        assert_eq!(status_color(CellStatus::Ready), OK);
    }
}
