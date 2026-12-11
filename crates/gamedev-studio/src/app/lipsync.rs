//! Narrative tab → LIP-SYNC: viseme tracks for every voice line (free audio estimate, or exact
//! timing through ElevenLabs forced alignment after a cost confirmation), a per-character
//! face mapping editor (auto-detect from the Unity mesh's blendshapes), and a per-line
//! preview: waveform, viseme timeline and a 2D mouth that follows playback.
//! Agents do the same through `lipsync_generate` / `lipsync_map` / `lipsync_bake`.

use super::StudioApp;
use crate::widgets::{button, chip, primary, section, theme::*, TextInput};
use gpui::{div, prelude::*, px, relative, rgb, Context, Entity, SharedString};
use std::path::PathBuf;
use std::time::Duration;
use studio_core::events::Level;
use studio_core::lipsync::{self, LipsyncJob, LipsyncPlan, ShapeWeight, VisemeMapping, VISEMES};
use studio_media::lipsync::{blended_mouth, mouth_shape, weights_at, Viseme, VisemeTrack, BLEND_S, LEAD_S};

#[derive(Default)]
pub struct LipsyncUi {
    loaded_ms: i64,
    plan: Option<LipsyncPlan>,
    /// Exact-timing confirmation: jobs + seconds of audio to upload.
    confirm: Option<(Vec<LipsyncJob>, f64)>,
    running: bool,
    status: Option<String>,
    mappings: Vec<VisemeMapping>,
    characters: Vec<String>,
    edit: Option<VisemeMapping>,
    target: Option<Entity<TextInput>>,
    /// `(line id, locale, clip, track)` for clips that have a track.
    tracks: Vec<(String, String, String, String)>,
    selected: Option<usize>,
    track: Option<VisemeTrack>,
    waveform: Vec<(f32, f32)>,
    player: Option<studio_media::player::AudioPlayer>,
    playing: bool,
    position: f64,
    ticking: bool,
}

/// One coloured block of the viseme timeline: `(viseme, start, width)` as fractions of the clip.
pub fn segments(t: &VisemeTrack) -> Vec<(Viseme, f32, f32)> {
    let total = t.duration_s.max(1e-6);
    let mut out = vec![];
    for (i, k) in t.keys.iter().enumerate() {
        let end = t.keys.get(i + 1).map(|n| n.t).unwrap_or(total).min(total);
        let w = ((end - k.t) / total).max(0.0);
        if w > 0.0 {
            out.push((k.v, (k.t / total) as f32, w as f32));
        }
    }
    out
}

pub fn viseme_color(v: Viseme) -> u32 {
    match v {
        Viseme::Rest => 0x3a3f4b,
        Viseme::Aa => 0xf78c6c,
        Viseme::E => 0xffcb6b,
        Viseme::I => 0xc3e88d,
        Viseme::O => 0x82aaff,
        Viseme::U => 0xc792ea,
        Viseme::Mbp => 0xff5370,
        Viseme::Fv => 0x89ddff,
        Viseme::L => 0x7fdbca,
        Viseme::Wq => 0xbb80b3,
    }
}

/// Mouth preview size in px for a weight vector: `(width, height)`.
pub fn mouth_px(w: &[f32; 10]) -> (f32, f32) {
    let m = blended_mouth(w);
    (18.0 + 52.0 * m.width * (1.0 - 0.35 * m.round), 3.0 + 40.0 * m.open)
}

fn input(cx: &mut Context<StudioApp>, placeholder: &str) -> Entity<TextInput> {
    cx.new(|cx| TextInput::new(cx, placeholder, false))
}

impl StudioApp {
    fn lipsync_refresh(&mut self, force: bool) {
        let now = studio_core::db::now_ms();
        if !force && now - self.lipsync_ui.loaded_ms < 4000 {
            return;
        }
        self.lipsync_ui.loaded_ms = now;
        let Some(s) = self.backend.studio() else { return };
        let root = s.paths.root.clone();
        self.lipsync_ui.mappings = lipsync::load_mappings(&root);
        self.lipsync_ui.characters = studio_core::narrative::characters::load(&root).into_iter().map(|c| c.name).collect();
        let (clips, _) = crate::backend::voice_dub::lipsync_clips(&root);
        self.lipsync_ui.tracks = clips.into_iter().filter_map(|(id, loc, clip, _)| {
            let t = lipsync::track_rel(&clip);
            root.join(&t).is_file().then_some((id, loc, clip, t))
        }).collect();
        self.lipsync_ui.plan = Some(crate::backend::voice_dub::lipsync_plan(&root, false));
    }

    fn lipsync_select(&mut self, ix: usize) {
        let Some(s) = self.backend.studio() else { return };
        let Some((_, _, clip, track)) = self.lipsync_ui.tracks.get(ix).cloned() else { return };
        let root = s.paths.root.clone();
        self.lipsync_ui.selected = Some(ix);
        self.lipsync_ui.track = std::fs::read_to_string(root.join(&track)).ok().and_then(|t| serde_json::from_str(&t).ok());
        self.lipsync_ui.waveform = studio_media::audio::waveform(&root.join(&clip), 96).unwrap_or_default();
        self.lipsync_ui.position = 0.0;
    }

    fn lipsync_play(&mut self, cx: &mut Context<Self>) {
        let (Some(s), Some(ix)) = (self.backend.studio(), self.lipsync_ui.selected) else { return };
        let Some((_, _, clip, _)) = self.lipsync_ui.tracks.get(ix).cloned() else { return };
        let path: PathBuf = s.paths.root.join(clip);
        if self.lipsync_ui.player.is_none() {
            match studio_media::player::AudioPlayer::new() {
                Ok(p) => self.lipsync_ui.player = Some(p),
                Err(e) => {
                    self.lipsync_ui.status = Some(format!("preview audio unavailable: {e:#}"));
                    return;
                }
            }
        }
        if let Some(p) = self.lipsync_ui.player.as_mut() {
            if let Err(e) = p.play(&path, false) {
                self.lipsync_ui.status = Some(format!("{e:#}"));
                return;
            }
        }
        self.lipsync_ui.playing = true;
        if !self.lipsync_ui.ticking {
            self.lipsync_ui.ticking = true;
            cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(Duration::from_millis(33)).await;
                let alive = this
                    .update(cx, |app, cx| {
                        let ui = &mut app.lipsync_ui;
                        let playing = ui.player.as_ref().is_some_and(|p| p.is_playing());
                        ui.position = ui.player.as_ref().map(|p| p.position_s()).unwrap_or(0.0);
                        if !playing {
                            ui.playing = false;
                            ui.ticking = false;
                        }
                        cx.notify();
                        playing
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            })
            .detach();
        }
    }

    fn lipsync_detect(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let target = self.lipsync_ui.target.as_ref().map(|e| e.read(cx).text.trim().to_owned()).unwrap_or_default();
        if target.is_empty() {
            self.lipsync_ui.status = Some("type the face's scene path (e.g. Characters/Ann) or Assets/… prefab first".into());
            return;
        }
        let character = self.lipsync_ui.edit.as_ref().map(|m| m.character.clone()).unwrap_or_default();
        self.run_bg("lipsync", async move { s.lipsync_blendshapes(&target).await }, cx, move |app, r: serde_json::Value| {
            let list = r["renderers"].as_array().cloned().unwrap_or_default();
            let best = list.iter().max_by_key(|x| x["blendShapes"].as_array().map(Vec::len).unwrap_or(0));
            let Some(best) = best else {
                app.lipsync_ui.status = Some("no blendshapes on that object — pick the face mesh (SkinnedMeshRenderer)".into());
                return;
            };
            let names: Vec<String> = best["blendShapes"].as_array().map(|v| v.iter().filter_map(|x| x.as_str().map(str::to_owned)).collect()).unwrap_or_default();
            let mut m = lipsync::detect(&names);
            m.character = character.clone();
            m.renderer = best["path"].as_str().map(str::to_owned);
            app.lipsync_ui.status = Some(format!("{} blendshapes · scheme {} · {} viseme(s) unmapped", names.len(), m.scheme, m.unmapped.len()));
            app.lipsync_ui.edit = Some(m);
        });
    }

    pub(super) fn lipsync_section(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        if self.lipsync_ui.target.is_none() {
            self.lipsync_ui.target = Some(input(cx, "Face in Unity: scene path (Characters/Ann) or Assets/…/Ann.prefab"));
        }
        self.lipsync_refresh(false);
        let ui = &self.lipsync_ui;
        let has_project = self.backend.studio().is_some();
        let mut root = div().flex().flex_col().gap_2().child(section("LIP-SYNC — mouth animation for every voice line"));
        if !has_project {
            return root.child(div().text_xs().text_color(rgb(MUTED)).child("Open a project first."));
        }
        let plan = ui.plan.clone().unwrap_or_default();
        let todo = plan.jobs.len();
        root = root
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "{} track(s) ready · {} clip(s) need a track{} — tracks are <line>.visemes.json next to each clip; the lipsync starter kit's LipSyncPlayer plays them on the face.",
                plan.up_to_date,
                todo,
                if plan.unmapped_speakers.is_empty() { String::new() } else { format!(" · faces not mapped yet: {}", plan.unmapped_speakers.join(", ")) }
            )))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .flex_wrap()
                    .child(primary("ls-build", if ui.running { "Building…".to_string() } else { format!("Build {todo} missing track(s) — free") }, if todo > 0 && !ui.running { OK } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                        let (Some(s), false) = (this.backend.studio(), this.lipsync_ui.running) else { return };
                        let jobs = this.lipsync_ui.plan.as_ref().map(|p| p.jobs.clone()).unwrap_or_default();
                        if jobs.is_empty() {
                            return;
                        }
                        this.lipsync_ui.running = true;
                        let fut = this.backend.build_tracks(s.paths.root.clone(), jobs, false);
                        this.run_bg("lipsync", fut, cx, |app, r: crate::backend::voice_dub::TrackRun| {
                            app.lipsync_ui.running = false;
                            app.lipsync_ui.loaded_ms = 0;
                            app.lipsync_ui.status = Some(format!("{} track(s) built{}", r.built, if r.failed.is_empty() { String::new() } else { format!(", {} failed: {}", r.failed.len(), r.failed[0].1) }));
                        });
                        cx.notify();
                    })))
                    .child(button("ls-exact", "Exact timing (ElevenLabs)…", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        let Some(s) = this.backend.studio() else { return };
                        let root = s.paths.root.clone();
                        this.run_bg("lipsync", async move { Ok(tokio::task::spawn_blocking(move || {
                            let p = crate::backend::voice_dub::lipsync_plan(&root, true);
                            let jobs: Vec<LipsyncJob> = p.jobs.into_iter().filter(|j| j.text.is_some()).collect();
                            let secs = crate::backend::voice_dub::alignment_seconds(&root, &jobs);
                            (jobs, secs)
                        }).await?) }, cx, |app, c: (Vec<LipsyncJob>, f64)| {
                            if c.0.is_empty() {
                                app.lipsync_ui.status = Some("no voice lines with text to align".into());
                            } else {
                                app.lipsync_ui.confirm = Some(c);
                            }
                        });
                        cx.notify();
                    })))
                    .child(button("ls-refresh", "Refresh", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.lipsync_refresh(true);
                        cx.notify();
                    }))),
            );
        if let Some((jobs, secs)) = ui.confirm.clone() {
            let n = jobs.len();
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
                    .child(div().text_sm().text_color(rgb(TEXT)).child(format!("Align {n} line(s) with ElevenLabs forced alignment?")))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("Uploads ≈ {secs:.1} s of audio plus each line's text (billed per second of audio, ELEVENLABS_API_KEY from Settings → API keys). Rebuilds those tracks with exact word timing; non-Latin scripts keep the audio estimate.")))
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(primary("ls-exact-go", format!("Align {n} line(s)"), OK).on_click(cx.listener(|this, _, _, cx| {
                                let (Some(s), Some((jobs, _))) = (this.backend.studio(), this.lipsync_ui.confirm.take()) else { return };
                                this.lipsync_ui.running = true;
                                let fut = this.backend.build_tracks(s.paths.root.clone(), jobs, true);
                                this.run_bg("lipsync", fut, cx, |app, r: crate::backend::voice_dub::TrackRun| {
                                    app.lipsync_ui.running = false;
                                    app.lipsync_ui.loaded_ms = 0;
                                    let msg = format!("{} track(s) rebuilt, {} with exact timing{}", r.built, r.alignment, if r.failed.is_empty() { String::new() } else { format!("; {} failed: {}", r.failed.len(), r.failed[0].1) });
                                    app.backend.log(if r.failed.is_empty() { Level::Info } else { Level::Warn }, "lipsync", msg.clone());
                                    app.lipsync_ui.status = Some(msg);
                                });
                                cx.notify();
                            })))
                            .child(button("ls-exact-no", "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                                this.lipsync_ui.confirm = None;
                                cx.notify();
                            }))),
                    ),
            );
        }
        if let Some(st) = &ui.status {
            root = root.child(div().text_xs().text_color(rgb(ACCENT)).child(st.clone()));
        }

        // ---- faces
        root = root.child(div().text_xs().text_color(rgb(MUTED)).mt_1().child("CHARACTER FACES — which blendshapes make each mouth shape"));
        let chars = ui.characters.clone();
        let mappings = ui.mappings.clone();
        root = root.child(div().flex().flex_wrap().gap_1().children(chars.iter().enumerate().map(|(i, name)| {
            let m = mappings.iter().find(|m| m.character.eq_ignore_ascii_case(name)).cloned();
            let label = match &m {
                Some(m) if m.unmapped.is_empty() => format!("{name} ✓ {}", m.scheme),
                Some(m) => format!("{name} · {} ({} missing)", m.scheme, m.unmapped.len()),
                None => format!("{name} · not mapped"),
            };
            let color = if m.as_ref().is_some_and(|m| m.unmapped.is_empty()) { OK } else if m.is_some() { WARN } else { MUTED };
            let name = name.clone();
            button(SharedString::from(format!("ls-ch-{i}")), label, color).on_click(cx.listener(move |this, _, _, cx| {
                this.lipsync_ui.edit = Some(m.clone().unwrap_or(VisemeMapping { character: name.clone(), scheme: "custom".into(), ..Default::default() }));
                cx.notify();
            }))
        })));
        if chars.is_empty() {
            root = root.child(div().text_xs().text_color(rgb(MUTED)).child("No character bibles yet (Design/characters/) — add one above."));
        }
        if let Some(m) = ui.edit.clone() {
            let target = ui.target.clone();
            let mut editor = div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_md()
                .bg(rgb(PANEL2))
                .child(div().text_sm().text_color(rgb(TEXT)).child(format!("{} — scheme {}{}", m.character, m.scheme, m.renderer.as_ref().map(|r| format!(" · face {r}")).unwrap_or_default())))
                .when_some(target, |d, e| d.child(e))
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(button("ls-detect", "Auto-detect from Unity", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                            this.lipsync_detect(cx);
                            cx.notify();
                        })))
                        .child(primary("ls-save", "Save mapping", OK).on_click(cx.listener(|this, _, _, cx| {
                            let (Some(s), Some(m)) = (this.backend.studio(), this.lipsync_ui.edit.clone()) else { return };
                            match lipsync::save_mapping(&s.paths.root, &m) {
                                Ok(rel) => {
                                    this.lipsync_ui.status = Some(format!("saved {rel}"));
                                    this.lipsync_ui.loaded_ms = 0;
                                }
                                Err(e) => this.lipsync_ui.status = Some(format!("{e:#}")),
                            }
                            cx.notify();
                        })))
                        .child(button("ls-close", "Close", MUTED).on_click(cx.listener(|this, _, _, cx| {
                            this.lipsync_ui.edit = None;
                            cx.notify();
                        }))),
                );
            for (vi, v) in VISEMES.iter().enumerate().skip(1) {
                let shapes: Vec<ShapeWeight> = m.map.get(*v).cloned().unwrap_or_default();
                let vis = Viseme::parse(v).unwrap_or(Viseme::Rest);
                let shape = mouth_shape(vis);
                let mut row = div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(div().w(px(46.)).flex().justify_center().child(div().w(px(10. + 24. * shape.width)).h(px(2. + 16. * shape.open)).rounded_full().bg(rgb(viseme_color(vis)))))
                    .child(div().w(px(40.)).text_xs().font_family(MONO).text_color(rgb(if shapes.is_empty() { WARN } else { TEXT })).child(vis.label()));
                if shapes.is_empty() {
                    row = row.child(div().text_xs().text_color(rgb(MUTED)).child(if *v == "mbp" { "closed mouth = no shape (fine for VRM)" } else { "no blendshape — falls back to rest" }));
                }
                for (si, sw) in shapes.iter().enumerate() {
                    let (vk, vk2) = (v.to_string(), v.to_string());
                    row = row
                        .child(div().text_xs().text_color(rgb(TEXT)).child(format!("{} × {:.1}", sw.shape, sw.weight)))
                        .child(button(SharedString::from(format!("ls-w-{vi}-{si}-m")), "−", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(s) = this.lipsync_ui.edit.as_mut().and_then(|m| m.map.get_mut(&vk)).and_then(|l| l.get_mut(si)) {
                                s.weight = ((s.weight - 0.1) * 10.0).round().max(0.0) / 10.0;
                            }
                            cx.notify();
                        })))
                        .child(button(SharedString::from(format!("ls-w-{vi}-{si}-p")), "+", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(s) = this.lipsync_ui.edit.as_mut().and_then(|m| m.map.get_mut(&vk2)).and_then(|l| l.get_mut(si)) {
                                s.weight = ((s.weight + 0.1) * 10.0).round().min(10.0) / 10.0;
                            }
                            cx.notify();
                        })));
                }
                editor = editor.child(row);
            }
            if !m.blink.is_empty() {
                editor = editor.child(div().text_xs().text_color(rgb(MUTED)).child(format!("blink (FaceIdle): {}", m.blink.join(", "))));
            }
            root = root.child(editor);
        }

        // ---- line preview
        let tracks = ui.tracks.clone();
        root = root.child(div().text_xs().text_color(rgb(MUTED)).mt_1().child(format!("LINE PREVIEW — {} line(s) with a track (click one, then ▶)", tracks.len())));
        root = root.child(div().flex().flex_wrap().gap_1().children(tracks.iter().take(48).enumerate().map(|(i, (id, loc, _, _))| {
            let sel = ui.selected == Some(i);
            button(SharedString::from(format!("ls-line-{i}")), if loc.is_empty() { id.clone() } else { format!("{id} · {loc}") }, if sel { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.lipsync_select(i);
                cx.notify();
            }))
        })));
        if let Some(t) = ui.track.clone() {
            let dur = t.duration_s.max(1e-6);
            let pos = ui.position.min(dur);
            let frac = (pos / dur) as f32;
            let peak = ui.waveform.iter().map(|(a, b)| a.abs().max(b.abs())).fold(0.0f32, f32::max).max(1e-4);
            let wave = div().flex().items_center().h(px(40.)).gap(px(1.)).children(ui.waveform.iter().map(|(lo, hi)| {
                let h = (lo.abs().max(hi.abs()) / peak * 38.0).max(1.0);
                div().w(px(4.)).h(px(h)).bg(rgb(0x4b5263))
            }));
            let bar = div().relative().flex().h(px(18.)).w(px(96. * 5.)).rounded_xs().overflow_hidden().bg(rgb(PANEL)).children(segments(&t).into_iter().map(|(v, _, w)| {
                div().h_full().w(relative(w)).bg(rgb(viseme_color(v))).border_r_1().border_color(rgb(PANEL)).child(div().text_xs().text_color(rgb(BG)).pl(px(2.)).child(if w > 0.04 { v.label() } else { "" }))
            })).child(div().absolute().top_0().bottom_0().left(relative(frac)).w(px(2.)).bg(rgb(TEXT)));
            let w = weights_at(&t.keys, pos, BLEND_S, LEAD_S);
            let (mw, mh) = mouth_px(&w);
            let current = studio_media::lipsync::ALL.into_iter().max_by(|a, b| w[a.index()].total_cmp(&w[b.index()])).unwrap_or(Viseme::Rest);
            let playing = ui.playing;
            root = root.child(
                div()
                    .flex()
                    .gap_3()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(PANEL2))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(wave)
                            .child(bar)
                            .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{:.2} / {:.2} s · {} · {} keys · source: {}", pos, dur, current.label(), t.keys.len(), match t.source { studio_media::lipsync::TrackSource::Alignment => "text alignment", studio_media::lipsync::TrackSource::Audio => "audio estimate" }))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_1()
                            .child(div().w(px(84.)).h(px(64.)).rounded_lg().bg(rgb(0xe8c4a0)).flex().items_center().justify_center().child(div().w(px(mw)).h(px(mh)).rounded_full().bg(rgb(0x5a1e24))))
                            .child(
                                div()
                                    .flex()
                                    .gap_1()
                                    .child(primary("ls-play", if playing { "Playing…" } else { "▶ Play" }, OK).on_click(cx.listener(|this, _, _, cx| {
                                        this.lipsync_play(cx);
                                        cx.notify();
                                    })))
                                    .child(button("ls-stop", "■", MUTED).on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(p) = this.lipsync_ui.player.as_mut() {
                                            p.stop();
                                        }
                                        this.lipsync_ui.playing = false;
                                        cx.notify();
                                    }))),
                            ),
                    ),
            );
        }
        root.child(chip("Unity: install the `lipsync` starter kit, add LipSyncPlayer (+ VisemeMap from the mapping) to the character; agents can bake clips for cutscenes with lipsync_bake.", MUTED))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use studio_media::lipsync::{TrackSource, VisemeKey};

    #[test]
    fn timeline_segments_cover_the_clip() {
        let t = VisemeTrack {
            version: 1,
            line_id: "a".into(),
            locale: String::new(),
            duration_s: 2.0,
            source: TrackSource::Audio,
            clip_hash: String::new(),
            keys: vec![VisemeKey { t: 0.0, v: Viseme::Rest, w: 1.0 }, VisemeKey { t: 0.5, v: Viseme::Aa, w: 1.0 }, VisemeKey { t: 1.5, v: Viseme::Rest, w: 1.0 }],
            words: vec![],
        };
        let s = segments(&t);
        assert_eq!(s.len(), 3);
        assert!((s.iter().map(|x| x.2).sum::<f32>() - 1.0).abs() < 1e-6);
        assert_eq!(s[1].0, Viseme::Aa);
        assert!((s[1].1 - 0.25).abs() < 1e-6 && (s[1].2 - 0.5).abs() < 1e-6);
        let mut w = [0f32; 10];
        w[Viseme::Aa.index()] = 1.0;
        let (ow, oh) = mouth_px(&w);
        w = [0.0; 10];
        w[Viseme::Mbp.index()] = 1.0;
        let (_, ch) = mouth_px(&w);
        assert!(oh > 30.0 && ch < 4.0 && ow > 40.0);
    }
}
