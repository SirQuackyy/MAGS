//! Environment tab: weather, day/night & water for the `environment` starter kit.
//!
//! * presets / saved specs (`Design/environment/<name>.toml`) and a name field
//! * a 24-hour timeline: sun colour, ambient sky and fog strips, sun elevation and intensity
//!   curves, key markers and a clickable hour scrubber (the preview hour)
//! * day keys: hour, lighting preset (cycles through the Lighting tab's presets), intensity, fog
//! * weather state cards (wind, light dimming, wetness, fog, particle rate) and a transition
//!   matrix (click a cell to cycle its blend time; "·" = the default)
//! * water settings, the weather timeline preview, validation
//! * Save, Build in Unity (`environment_build`), and live Play Mode control (`environment_live`:
//!   set the hour / weather, freeze for golden images)
//!
//! Everything here is also an agent tool (`environment_spec`, `environment_build`,
//! `environment_live`).

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Weak};

use super::StudioApp;
use crate::widgets::{button, chip, primary, theme::*, TextInput};
use gpui::{canvas, div, point, prelude::*, px, rgb, Bounds, Context, Entity, PathBuilder, Pixels, SharedString};
use studio_core::engine::Studio;
use studio_core::environment::{self as env, BuildOptions, EnvSpec, WeatherTransition};
use studio_core::lighting::LightingPreset;

const STRIP_H: f32 = 16.0;
const CURVE_H: f32 = 70.0;
/// Blend-time choices a transition-matrix cell cycles through (seconds); `None` = default.
const BLEND_STEPS: [Option<f32>; 7] = [None, Some(0.0), Some(5.0), Some(10.0), Some(20.0), Some(40.0), Some(90.0)];

pub struct EnvironmentUi {
    spec: EnvSpec,
    saved: Vec<String>,
    lighting: Vec<LightingPreset>,
    owner: super::workspace::draft_owner::Owner<Studio>,
    name: Entity<TextInput>,
    hour: f32,
    selected_key: usize,
    status: Option<(String, u32)>,
    pending: HashSet<PathBuf>,
    live: Option<serde_json::Value>,
}

impl EnvironmentUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        let spec = EnvSpec::default();
        let name = spec.name.clone();
        Self {
            spec,
            saved: vec![],
            lighting: studio_core::lighting::builtin_presets(),
            owner: Default::default(),
            name: cx.new(|cx| {
                let mut field = TextInput::new(cx, "Environment name (e.g. Island)", false);
                field.text = name;
                field
            }),
            hour: 12.0,
            selected_key: 0,
            status: None,
            pending: HashSet::new(),
            live: None,
        }
    }
}

#[derive(Clone)]
struct EnvironmentTarget {
    studio: Weak<Studio>,
    generation: u64,
}

impl EnvironmentTarget {
    fn resolve(&self, app: &StudioApp) -> Option<Arc<Studio>> {
        let active = app.backend.studio()?;
        (self.studio.ptr_eq(&Arc::downgrade(&active))
            && self.generation == app.backend.project_generation())
            .then_some(active)
    }
}

fn sid(parts: &[&dyn std::fmt::Display]) -> SharedString {
    SharedString::from(parts.iter().map(|p| p.to_string()).collect::<Vec<_>>().join("-"))
}

fn rgb3(c: [f32; 3]) -> u32 {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (b(c[0]) << 16) | (b(c[1]) << 8) | b(c[2])
}

fn hex_u32(h: &str) -> u32 {
    studio_core::lighting::parse_hex(h).map(rgb3).unwrap_or(MUTED)
}

fn f2(v: f32) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn hhmm(h: f32) -> String {
    let minutes = ((env::wrap_hour(h) * 60.0).round() as u32) % (24 * 60);
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// Next blend step after `current` (cycling).
pub fn next_blend(current: Option<f32>) -> Option<f32> {
    let i = BLEND_STEPS.iter().position(|s| match (s, current) {
        (None, None) => true,
        (Some(a), Some(b)) => (a - b).abs() < 1e-3,
        _ => false,
    });
    BLEND_STEPS[(i.map(|i| i + 1).unwrap_or(0)) % BLEND_STEPS.len()]
}

/// Set (or clear) the exact `from → to` transition.
pub fn set_transition(spec: &mut EnvSpec, from: &str, to: &str, seconds: Option<f32>) {
    spec.weather.transitions.retain(|t| !(t.from == from && t.to == to));
    if let Some(s) = seconds {
        spec.weather.transitions.push(WeatherTransition { from: from.into(), to: to.into(), seconds: s });
    }
}

/// Exact `from → to` blend seconds, if set.
pub fn exact_transition(spec: &EnvSpec, from: &str, to: &str) -> Option<f32> {
    spec.weather.transitions.iter().find(|t| t.from == from && t.to == to).map(|t| t.seconds)
}

impl StudioApp {
    fn env_reload(&mut self, studio: &Studio) {
        self.env_ui.saved = env::list(&studio.paths.root);
        self.env_ui.lighting = env::lighting_presets(&studio.paths.root);
    }

    pub(super) fn env_track_project(&mut self, active: Option<&Arc<Studio>>, cx: &mut Context<Self>) {
        if self.env_ui.owner.owns(active) {
            return;
        }
        self.env_ui.owner.bind(active);
        self.env_ui.name.update(cx, |field, _| { field.take(); });
        self.env_set_spec(EnvSpec::default(), cx);
        self.env_ui.hour = 12.0;
        self.env_ui.live = None;
        self.env_ui.saved.clear();
        self.env_ui.lighting = studio_core::lighting::builtin_presets();
        if let Some(studio) = active {
            self.env_reload(studio);
        }
    }

    fn env_set_spec(&mut self, spec: EnvSpec, cx: &mut Context<Self>) {
        let name = spec.name.clone();
        self.env_ui.name.update(cx, |t, _| t.text = name);
        self.env_ui.hour = spec.day.start_hour;
        self.env_ui.selected_key = 0;
        self.env_ui.spec = spec;
        self.env_ui.status = None;
    }

    fn env_current(&self, cx: &Context<Self>) -> EnvSpec {
        let mut s = self.env_ui.spec.clone();
        let n = self.env_ui.name.read(cx).text.trim().to_owned();
        if !n.is_empty() {
            s.name = n;
        }
        s
    }

    fn env_run(
        &mut self,
        target: &EnvironmentTarget,
        live_args: Option<serde_json::Value>,
        cx: &mut Context<Self>,
    ) {
        let Some(studio) = target.resolve(self) else { return };
        let root = studio.paths.root.clone();
        if !self.env_ui.pending.insert(root.clone()) {
            return;
        }
        let is_live = live_args.is_some();
        let spec = self.env_current(cx);
        self.env_ui.status = Some((if is_live {
            "Waiting for Unity…"
        } else {
            "Building particles, water, profile and scene in Unity…"
        }.into(), MUTED));
        let handle = self.backend.rt.spawn(async move {
            match live_args {
                Some(args) => studio.environment_live(args).await,
                None => studio.environment_build(&spec, &BuildOptions::default()).await,
            }
        });
        let target = target.clone();
        cx.spawn(async move |this, cx| {
            let result = handle.await.unwrap_or_else(|error| Err(anyhow::anyhow!(error)));
            let _ = this.update(cx, |app, cx| {
                app.env_ui.pending.remove(&root);
                cx.notify();
                if target.resolve(app).is_none() {
                    // A return to the same project can have a newer selection epoch.
                    if app.backend.studio().is_some_and(|studio| target.studio.ptr_eq(&Arc::downgrade(&studio))) {
                        app.env_ui.status = Some(("Project selection changed. Check Unity for the earlier Environment result.".into(), WARN));
                        app.env_ui.live = None;
                    }
                    return;
                }
                app.env_ui.status = Some(match result {
                    Ok(value) if is_live => {
                        let mode = if value["playing"] == true { "Play Mode" } else { "Edit Mode" };
                        let hour = value["hour"].as_f64().map(|hour| hhmm(hour as f32)).unwrap_or_default();
                        let weather = value["weather"].as_str().unwrap_or("—");
                        let frozen = if value["frozen"] == true { " · frozen" } else { "" };
                        let status = format!("{mode} · {hour} · {weather}{frozen}");
                        app.env_ui.live = Some(value);
                        (status, OK)
                    }
                    Ok(value) => {
                        let path = value["path"].as_str().unwrap_or_default();
                        let scene = value["scene"]["root"].as_str().unwrap_or("not set up");
                        let warnings = value["warnings"].as_array().filter(|warnings| !warnings.is_empty());
                        match warnings {
                            Some(warnings) => (format!("Built {path} · Scene {scene} · Warnings {warnings:?}"), WARN),
                            None => (format!("Built {path} · Scene {scene}"), OK),
                        }
                    }
                    Err(error) => {
                        if is_live {
                            app.env_ui.live = None;
                        }
                        (format!("{error:#}"), ERR)
                    }
                });
            });
        }).detach();
    }

    pub(super) fn environment_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let desk = self.nav.sections.clone();
        let active = self.backend.studio();
        self.env_track_project(active.as_ref(), cx);
        let target = active.as_ref().map(|studio| EnvironmentTarget {
            studio: Arc::downgrade(studio),
            generation: self.backend.project_generation(),
        });
        let spec = self.env_ui.spec.clone();
        let lighting = self.env_ui.lighting.clone();
        let report = env::validate(&spec, &lighting);
        let keys = env::resolve_keys(&spec.day, &lighting).unwrap_or_default();
        let has_project = active.is_some();
        let mut root = div().flex().flex_col().w_full().min_w_0().gap_1().child(div().text_xs().text_color(rgb(MUTED)).child(
            "Design the world's day, weather and water. The sun follows latitude and season; keys set colours (or borrow a Lighting tab preset). Build in Unity creates the EnvironmentProfile, rain/snow particles, the water shader and an Environment object in the open scene (environment starter kit). Docs: docs/environment-and-vehicles.md.",
        ));

        // ------------------------------------------------------------ presets + saved + actions
        let mut presets = div().flex().flex_wrap().gap_1().items_center().child(div().text_xs().text_color(rgb(MUTED)).child("Start from:"));
        for (i, p) in env::presets().into_iter().enumerate() {
            let label = p.name.clone();
            presets = presets.child(button(sid(&[&"env-pre", &i]), label, ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                this.env_set_spec(p.clone(), cx);
                cx.notify();
            })));
        }
        for (i, n) in self.env_ui.saved.clone().into_iter().enumerate() {
            let target = target.clone();
            presets = presets.child(button(sid(&[&"env-saved", &i]), format!("📄 {n}"), MUTED).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(s) = target.as_ref().and_then(|target| target.resolve(this)) {
                    match env::load(&s.paths.root, &n) {
                        Ok(spec) => this.env_set_spec(spec, cx),
                        Err(e) => this.env_ui.status = Some((format!("{e:#}"), ERR)),
                    }
                }
                cx.notify();
            })));
        }
        root = root.child(presets);
        let busy = active.as_ref().is_some_and(|studio| self.env_ui.pending.contains(&studio.paths.root));
        let save_target = target.clone();
        let build_target = target.clone();
        root = root.child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .items_center()
                .child(div().w(px(220.)).max_w_full().child(self.env_ui.name.clone()))
                .child(button("env-save", "Save", if has_project { OK } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                    let spec = this.env_current(cx);
                    if let Some(s) = save_target.as_ref().and_then(|target| target.resolve(this)) {
                        let lp = env::lighting_presets(&s.paths.root);
                        let r = env::validate(&spec, &lp);
                        this.env_ui.status = Some(if !r.ok() {
                            (format!("not saved — {}", r.errors.join("; ")), ERR)
                        } else {
                            match env::save(&s.paths.root, &spec) {
                                Ok(rel) => (format!("saved {rel}"), OK),
                                Err(e) => (format!("{e:#}"), ERR),
                            }
                        });
                        this.env_ui.spec.name = spec.name;
                        this.env_reload(&s);
                    }
                    cx.notify();
                })))
                .child(primary("env-build", if busy { "Waiting for Unity…" } else { "Build in Unity" }, if has_project && !busy { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(target) = build_target.as_ref() {
                        this.env_run(target, None, cx);
                    }
                    cx.notify();
                })))
                .child(div().text_xs().text_color(rgb(MUTED)).child(env::asset_path(&self.env_current(cx).name))),
        );
        if let Some((m, c)) = &self.env_ui.status {
            root = root.child(div().text_xs().text_color(rgb(*c)).child(m.clone()));
        }
        if !has_project {
            root = root.child(div().text_xs().text_color(rgb(MUTED)).child("Open a project to save or build (the preview works without one)."));
        }

        // ------------------------------------------------------------ sun model
        let d = &spec.day;
        let mut sun_row = div().flex().flex_wrap().gap_1().items_center().child(desk.heading("Sun", "Sun"));
        for (key, label, step, unit, value) in [
            ("latitude", "Latitude", 5.0f32, "°", d.latitude),
            ("declination", "Season (declination)", 2.0, "°", d.declination),
            ("north_offset", "North offset", 15.0, "°", d.north_offset),
            ("start_hour", "Start hour", 0.5, "h", d.start_hour),
            ("day_length_minutes", "Day length", 2.0, "min", d.day_length_minutes),
        ] {
            sun_row = sun_row.child(self.env_stepper(key, label, value, step, unit, cx));
        }
        root = root.child(sun_row);

        // ------------------------------------------------------------ 24 h timeline
        let hour = self.env_ui.hour;
        root = root.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(desk.heading("Day preview", "Day preview"))
                .child(chip(hhmm(hour), ACCENT))
                .child(button("env-preview-earlier", "−30 min", MUTED).on_click(cx.listener(|this, _, _, cx| {
                    this.env_ui.hour = env::wrap_hour(this.env_ui.hour - 0.5);
                    cx.notify();
                })))
                .child(button("env-preview-later", "+30 min", MUTED).on_click(cx.listener(|this, _, _, cx| {
                    this.env_ui.hour = env::wrap_hour(this.env_ui.hour + 0.5);
                    cx.notify();
                }))),
        );
        root = root.child(timeline_view(&spec, &keys, hour));
        let mut scrub = div().flex().w_full().min_w_0().h(px(20.));
        for h in 0..48 {
            let at = h as f32 * 0.5;
            let on = (hour - at).abs() < 0.26;
            scrub = scrub.child(div().id(sid(&[&"env-scrub", &h])).flex_1().h_full().border_l_1().border_color(rgb(BORDER)).bg(rgb(if on { ACCENT } else { PANEL2 })).cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                this.env_ui.hour = at;
                cx.notify();
            })));
        }
        root = root.child(scrub).child(
            div()
                .flex()
                .justify_between()
                .text_xs()
                .text_color(rgb(MUTED))
                .children(["00:00", "06:00", "12:00", "18:00", "24:00"]),
        );
        if let Some(s) = env::evaluate_day(&keys, hour) {
            let (el, az) = env::sun_angles(hour, d.latitude, d.declination);
            root = root.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .items_center()
                    .child(chip(format!("phase {}", env::phase_at(d, hour).unwrap_or("—")), ACCENT))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(format!("sun {}° high, azimuth {}°", f2(el), f2(az))))
                    .child(div().w(px(14.)).h(px(14.)).rounded_sm().bg(rgb(rgb3(s.sun_color))))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(format!("intensity {}", f2(s.sun_intensity))))
                    .child(div().w(px(14.)).h(px(14.)).rounded_sm().bg(rgb(rgb3(s.ambient_sky))))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("fog {}", f2(s.fog_density)))),
            );
        }

        // ------------------------------------------------------------ keys
        root = root.child(desk.heading("Day keys", "DAY KEYS (click a key to edit it)"));
        let mut key_list = div().flex().flex_wrap().gap_1();
        for (i, k) in spec.day.keys.iter().enumerate() {
            let on = i == self.env_ui.selected_key;
            let label = format!("{} {}", hhmm(k.hour), k.lighting_preset.clone().unwrap_or_else(|| "custom".into()));
            key_list = key_list.child(button(sid(&[&"env-key", &i]), label, if on { WARN } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.env_ui.selected_key = i;
                this.env_ui.hour = this.env_ui.spec.day.keys.get(i).map(|k| k.hour).unwrap_or(12.0);
                cx.notify();
            })));
        }
        key_list = key_list
            .child(button("env-key-add", "+ key at preview hour", OK).on_click(cx.listener(|this, _, _, cx| {
                let h = (this.env_ui.hour * 2.0).round() / 2.0;
                let lp = this.env_ui.lighting.clone();
                let keys = env::resolve_keys(&this.env_ui.spec.day, &lp).unwrap_or_default();
                let mut k = env::DayKey { hour: env::wrap_hour(h), ..env::DayKey::default() };
                if let Some(s) = env::evaluate_day(&keys, h) {
                    k.sun_color = env::colour_hex(s.sun_color);
                    k.sun_intensity = s.sun_intensity;
                    k.ambient_sky = env::colour_hex(s.ambient_sky);
                    k.ambient_equator = env::colour_hex(s.ambient_equator);
                    k.ambient_ground = env::colour_hex(s.ambient_ground);
                    k.fog_color = env::colour_hex(s.fog_color);
                    k.fog_density = s.fog_density;
                    k.sky_exposure = s.sky_exposure;
                }
                if !this.env_ui.spec.day.keys.iter().any(|x| (x.hour - k.hour).abs() < 0.01) {
                    this.env_ui.spec.day.keys.push(k);
                    this.env_ui.spec.day.keys.sort_by(|a, b| a.hour.total_cmp(&b.hour));
                }
                cx.notify();
            })))
            .child(button("env-key-del", "− remove selected", ERR).on_click(cx.listener(|this, _, _, cx| {
                let i = this.env_ui.selected_key;
                if this.env_ui.spec.day.keys.len() > 1 && i < this.env_ui.spec.day.keys.len() {
                    this.env_ui.spec.day.keys.remove(i);
                    this.env_ui.selected_key = 0;
                }
                cx.notify();
            })));
        root = root.child(key_list);
        if let Some(k) = spec.day.keys.get(self.env_ui.selected_key).cloned() {
            let i = self.env_ui.selected_key;
            let preset_label = k.lighting_preset.clone().unwrap_or_else(|| "custom colours".into());
            let mut row = div()
                .flex()
                .flex_wrap()
                .gap_1()
                .items_center()
                .child(div().text_xs().text_color(rgb(TEXT)).child(format!("Key {}", hhmm(k.hour))))
                .child(button("env-k-hm", "−½h", MUTED).on_click(cx.listener(move |this, _, _, cx| this.env_key_nudge(i, "hour", -0.5, cx))))
                .child(button("env-k-hp", "+½h", MUTED).on_click(cx.listener(move |this, _, _, cx| this.env_key_nudge(i, "hour", 0.5, cx))))
                .child(button("env-k-pre", format!("look: {preset_label}"), ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                    let names: Vec<String> = this.env_ui.lighting.iter().map(|p| p.name.clone()).collect();
                    if let Some(k) = this.env_ui.spec.day.keys.get_mut(i) {
                        let cur = k.lighting_preset.as_deref().and_then(|c| names.iter().position(|n| n == c));
                        k.lighting_preset = match cur {
                            None => names.first().cloned(),
                            Some(j) if j + 1 < names.len() => Some(names[j + 1].clone()),
                            Some(_) => None,
                        };
                    }
                    cx.notify();
                })));
            if k.lighting_preset.is_none() {
                for (field, label, step) in [("sun_intensity", "sun", 0.05f32), ("fog_density", "fog", 0.001), ("sky_exposure", "sky exp.", 0.05)] {
                    let v = match field {
                        "sun_intensity" => k.sun_intensity,
                        "fog_density" => k.fog_density,
                        _ => k.sky_exposure,
                    };
                    row = row
                        .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{label} {}", f2(v))))
                        .child(button(sid(&[&"env-kd", &field]), "−", MUTED).on_click(cx.listener(move |this, _, _, cx| this.env_key_nudge(i, field, -step, cx))))
                        .child(button(sid(&[&"env-ki", &field]), "+", MUTED).on_click(cx.listener(move |this, _, _, cx| this.env_key_nudge(i, field, step, cx))));
                }
                for c in [&k.sun_color, &k.ambient_sky, &k.ambient_equator, &k.ambient_ground, &k.fog_color] {
                    row = row.child(div().w(px(14.)).h(px(14.)).rounded_sm().border_1().border_color(rgb(BORDER)).bg(rgb(hex_u32(c))));
                }
                row = row.child(div().text_xs().text_color(rgb(MUTED)).child("(sun / sky / equator / ground / fog — exact colours in the TOML)"));
            } else {
                row = row.child(div().text_xs().text_color(rgb(MUTED)).child("colours, intensity and fog come from that Lighting preset"));
            }
            root = root.child(row);
        }

        // ------------------------------------------------------------ weather
        root = root.child(desk.heading("Weather", format!("WEATHER — starts as `{}`", spec.weather.initial)));
        let mut cards = div().flex().flex_wrap().gap_1();
        for (i, st) in spec.weather.states.iter().enumerate() {
            let mut card = div()
                .flex()
                .flex_col()
                .gap_0p5()
                .p_1()
                .w(px(170.))
                .rounded_md()
                .border_1()
                .border_color(rgb(if st.id == spec.weather.initial { ACCENT } else { BORDER }))
                .bg(rgb(PANEL2))
                .child(div().flex().gap_1().items_center().child(div().text_sm().text_color(rgb(TEXT)).child(st.label.clone())).child(chip(if st.particles.is_empty() { "no particles".to_string() } else { st.particles.clone() }, MUTED)));
            for (field, label, step) in [("wind", "wind m/s", 1.0f32), ("light_dim", "dimming", 0.05), ("wetness", "wetness", 0.1), ("fog_density_add", "fog +", 0.002), ("particle_rate", "particles ×", 0.25)] {
                let v = match field {
                    "wind" => st.wind,
                    "light_dim" => st.light_dim,
                    "wetness" => st.wetness,
                    "fog_density_add" => st.fog_density_add,
                    _ => st.particle_rate,
                };
                card = card.child(
                    div()
                        .flex()
                        .gap_1()
                        .items_center()
                        .child(div().w(px(80.)).text_xs().text_color(rgb(MUTED)).child(label))
                        .child(button(sid(&[&"env-wd", &i, &field]), "−", MUTED).on_click(cx.listener(move |this, _, _, cx| this.env_weather_nudge(i, field, -step, cx))))
                        .child(div().w(px(36.)).text_xs().text_color(rgb(TEXT)).child(f2(v)))
                        .child(button(sid(&[&"env-wi", &i, &field]), "+", MUTED).on_click(cx.listener(move |this, _, _, cx| this.env_weather_nudge(i, field, step, cx)))),
                );
            }
            let id = st.id.clone();
            card = card.child(button(sid(&[&"env-winit", &i]), "start with this", if st.id == spec.weather.initial { OK } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.env_ui.spec.weather.initial = id.clone();
                cx.notify();
            })));
            cards = cards.child(card);
        }
        root = root.child(cards);

        // transition matrix
        let ids: Vec<String> = spec.weather.states.iter().map(|s| s.id.clone()).collect();
        let mut matrix = div().flex().flex_col().gap(px(1.)).child(
            div().flex().gap(px(1.)).child(div().w(px(70.)).text_xs().text_color(rgb(MUTED)).child("from \\ to")).children(ids.iter().map(|t| div().w(px(56.)).text_xs().text_color(rgb(MUTED)).child(t.clone()))),
        );
        for (r, from) in ids.iter().enumerate() {
            let mut row = div().flex().gap(px(1.)).child(div().w(px(70.)).text_xs().text_color(rgb(TEXT)).child(from.clone()));
            for (c, to) in ids.iter().enumerate() {
                if from == to {
                    row = row.child(div().w(px(56.)).h(px(18.)).bg(rgb(BG)));
                    continue;
                }
                let exact = exact_transition(&spec, from, to);
                let effective = env::transition_seconds(&spec.weather, from, to);
                let (f, t) = (from.clone(), to.clone());
                row = row.child(
                    div()
                        .id(sid(&[&"env-tm", &r, &c]))
                        .w(px(56.))
                        .h(px(18.))
                        .rounded_xs()
                        .bg(rgb(if exact.is_some() { PANEL2 } else { PANEL }))
                        .border_1()
                        .border_color(rgb(BORDER))
                        .cursor_pointer()
                        .text_xs()
                        .text_color(rgb(if exact.is_some() { ACCENT } else { MUTED }))
                        .child(if exact.is_some() { format!("{}s", f2(effective)) } else { format!("·{}s", f2(effective)) })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let cur = exact_transition(&this.env_ui.spec, &f, &t);
                            set_transition(&mut this.env_ui.spec, &f, &t, next_blend(cur));
                            cx.notify();
                        })),
                );
            }
            matrix = matrix.child(row);
        }
        root = root.child(div().text_xs().text_color(rgb(MUTED)).child(format!("Blend times (click to cycle; · = falls back to wildcards or the default {} s):", f2(spec.weather.default_blend_seconds)))).child(matrix);

        // schedule / random + timeline preview
        let tl = env::weather_timeline(&spec, 48.0, 7);
        let rnd = &spec.weather.random;
        let mut sched = div().flex().flex_col().gap_0p5().child(div().flex().gap_1().items_center().child(button("env-rand", if rnd.enabled { "random weather: on" } else { "random weather: off" }, if rnd.enabled { OK } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
            let r = &mut this.env_ui.spec.weather.random;
            r.enabled = !r.enabled;
            if r.enabled && r.weights.is_empty() {
                for s in &this.env_ui.spec.weather.states {
                    r.weights.insert(s.id.clone(), if s.id == "clear" { 3.0 } else { 1.0 });
                }
            }
            cx.notify();
        }))).child(div().text_xs().text_color(rgb(MUTED)).child(format!("every {}–{} real minutes · schedule: {}", f2(rnd.min_minutes), f2(rnd.max_minutes), if spec.weather.schedule.is_empty() { "none".into() } else { spec.weather.schedule.iter().map(|s| format!("{} {}", hhmm(s.hour), s.state)).collect::<Vec<_>>().join(", ") }))));
        let preview: Vec<String> = tl.iter().take(10).map(|e| format!("day {} {} → {} ({}s, {})", e.day + 1, hhmm(e.hour), e.to, f2(e.blend_seconds), e.reason)).collect();
        sched = sched.child(div().text_xs().text_color(rgb(TEXT)).child(if preview.is_empty() { "no weather changes in the next 48 game hours".into() } else { format!("next 48 h: {}", preview.join(" · ")) }));
        root = root.child(sched);

        // ------------------------------------------------------------ water
        let w = &spec.water;
        let mut water = div().flex().flex_wrap().gap_1().items_center().child(desk.heading("Water", "Water")).child(button("env-water", if w.enabled { "water: on" } else { "water: off" }, if w.enabled { OK } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
            this.env_ui.spec.water.enabled = !this.env_ui.spec.water.enabled;
            cx.notify();
        })));
        if w.enabled {
            for (key, label, step, unit, value) in [("water.level", "Level", 0.5f32, "m", w.level), ("water.wave_height", "Wave height", 0.02, "m", w.wave_height), ("water.wave_scale", "Wave scale", 0.1, "", w.wave_scale), ("water.wave_speed", "Wave speed", 0.1, "", w.wave_speed), ("water.displacement", "Buoyancy", 0.25, "×", w.displacement)] {
                water = water.child(self.env_stepper(key, label, value, step, unit, cx));
            }
            water = water.child(div().w(px(14.)).h(px(14.)).rounded_sm().bg(rgb(hex_u32(&w.shallow_color)))).child(div().w(px(14.)).h(px(14.)).rounded_sm().bg(rgb(hex_u32(&w.deep_color))));
            if let Some(d) = env::equilibrium_depth(w) {
                water = water.child(div().text_xs().text_color(rgb(MUTED)).child(format!("bodies float {} m deep", f2(d))));
            }
        }
        root = root.child(water);

        // ------------------------------------------------------------ live (Play Mode)
        let mut live = div().flex().flex_wrap().gap_1().items_center().child(desk.heading("Live", "LIVE (open Unity; Play Mode for weather)"));
        let mut actions = vec![
            ("env-l-status".into(), "Status".into(), MUTED, serde_json::json!({"action": "status"})),
            ("env-l-time".into(), format!("Set time {}", hhmm(hour)), ACCENT, serde_json::json!({"action": "set_time", "hour": hour})),
        ];
        for (i, id) in ids.iter().enumerate() {
            actions.push((sid(&[&"env-l-w", &i]), id.clone(), MUTED, serde_json::json!({"action": "set_weather", "weather": id})));
        }
        let deterministic = &spec.deterministic;
        actions.extend([
            ("env-l-freeze".into(), "Freeze (golden images)".into(), WARN, serde_json::json!({
                "action": "freeze", "hour": deterministic.hour, "weather": deterministic.weather
            })),
            ("env-l-unfreeze".into(), "Unfreeze".into(), MUTED, serde_json::json!({"action": "unfreeze"})),
        ]);
        for (id, label, color, args) in actions {
            let target = target.clone();
            live = live.child(button(id, label, if has_project && !busy { color } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(target) = target.as_ref() {
                    this.env_run(target, Some(args.clone()), cx);
                }
            })));
        }
        root = root.child(live);
        if let Some(v) = &self.env_ui.live {
            root = root.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "live: hour {} · phase {} · weather {} (blend {}) · sun {}° · dim {} · wind {} m/s · wetness {}",
                v["hour"].as_f64().map(|h| hhmm(h as f32)).unwrap_or_default(),
                v["phase"].as_str().unwrap_or("—"),
                v["weather"].as_str().unwrap_or("—"),
                v["blend"],
                v["sunElevation"],
                v["lightDim"],
                v["wind"],
                v["wetness"]
            )));
        }

        // ------------------------------------------------------------ validation
        root = root.child(desk.heading("Checks", "Checks"));
        if report.errors.is_empty() && report.warnings.is_empty() {
            root = root.child(chip("no problems", OK));
        }
        for e in &report.errors {
            root = root.child(div().text_xs().text_color(rgb(ERR)).child(format!("✗ {e}")));
        }
        for w in &report.warnings {
            root = root.child(div().text_xs().text_color(rgb(WARN)).child(format!("• {w}")));
        }
        root
    }

    fn env_stepper(&self, key: &'static str, label: &'static str, value: f32, step: f32, unit: &'static str, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .gap_0p5()
            .items_center()
            .child(div().text_xs().text_color(rgb(MUTED)).child(label))
            .child(button(sid(&[&"env-sd", &key]), "−", MUTED).on_click(cx.listener(move |this, _, _, cx| this.env_field_nudge(key, -step, cx))))
            .child(div().min_w(px(42.)).text_xs().text_color(rgb(ACCENT)).child(format!("{} {unit}", f2(value))))
            .child(button(sid(&[&"env-si", &key]), "+", MUTED).on_click(cx.listener(move |this, _, _, cx| this.env_field_nudge(key, step, cx))))
    }

    fn env_field_nudge(&mut self, key: &str, delta: f32, cx: &mut Context<Self>) {
        let s = &mut self.env_ui.spec;
        match key {
            "latitude" => s.day.latitude = (s.day.latitude + delta).clamp(-90.0, 90.0),
            "declination" => s.day.declination = (s.day.declination + delta).clamp(-23.44, 23.44),
            "north_offset" => s.day.north_offset = (s.day.north_offset + delta).rem_euclid(360.0),
            "start_hour" => s.day.start_hour = env::wrap_hour(s.day.start_hour + delta),
            "day_length_minutes" => s.day.day_length_minutes = (s.day.day_length_minutes + delta).clamp(0.5, 240.0),
            "water.level" => s.water.level += delta,
            "water.wave_height" => s.water.wave_height = (s.water.wave_height + delta).clamp(0.0, 1.0),
            "water.wave_scale" => s.water.wave_scale = (s.water.wave_scale + delta).clamp(0.05, 10.0),
            "water.wave_speed" => s.water.wave_speed = (s.water.wave_speed + delta).clamp(0.0, 5.0),
            "water.displacement" => s.water.displacement = (s.water.displacement + delta).clamp(0.25, 10.0),
            _ => {}
        }
        cx.notify();
    }

    fn env_key_nudge(&mut self, i: usize, field: &str, delta: f32, cx: &mut Context<Self>) {
        if let Some(k) = self.env_ui.spec.day.keys.get_mut(i) {
            match field {
                "hour" => {
                    k.hour = env::wrap_hour(k.hour + delta);
                    self.env_ui.hour = k.hour;
                }
                "sun_intensity" => k.sun_intensity = (k.sun_intensity + delta).clamp(0.0, 8.0),
                "fog_density" => k.fog_density = (k.fog_density + delta).clamp(0.0, 1.0),
                _ => k.sky_exposure = (k.sky_exposure + delta).clamp(0.0, 8.0),
            }
        }
        cx.notify();
    }

    fn env_weather_nudge(&mut self, i: usize, field: &str, delta: f32, cx: &mut Context<Self>) {
        if let Some(s) = self.env_ui.spec.weather.states.get_mut(i) {
            match field {
                "wind" => s.wind = (s.wind + delta).clamp(0.0, 60.0),
                "light_dim" => s.light_dim = (s.light_dim + delta).clamp(0.0, 1.0),
                "wetness" => s.wetness = (s.wetness + delta).clamp(0.0, 1.0),
                "fog_density_add" => s.fog_density_add = (s.fog_density_add + delta).clamp(0.0, 0.5),
                _ => s.particle_rate = (s.particle_rate + delta).clamp(0.0, 4.0),
            }
        }
        cx.notify();
    }
}

/// Colour strips (sun, ambient sky, fog) over 24 h, the sun elevation and intensity curves,
/// day-key ticks and the preview hour marker.
fn timeline_view(spec: &EnvSpec, keys: &[env::DaySample], hour: f32) -> impl IntoElement {
    const SAMPLES: usize = 96;
    let mut strips = div().flex().flex_col().gap(px(1.));
    for (label, pick) in [("Sun", 0u8), ("Sky", 1), ("Fog", 2)] {
        let mut row = div().relative().flex().w_full().min_w_0().h(px(STRIP_H));
        for i in 0..SAMPLES {
            let h = i as f32 * 24.0 / SAMPLES as f32;
            let c = env::evaluate_day(keys, h).map(|s| match pick {
                0 => rgb3([s.sun_color[0] * s.sun_intensity.min(1.0), s.sun_color[1] * s.sun_intensity.min(1.0), s.sun_color[2] * s.sun_intensity.min(1.0)]),
                1 => rgb3(s.ambient_sky),
                _ => rgb3(s.fog_color),
            });
            row = row.child(div().flex_1().h_full().bg(rgb(c.unwrap_or(BG))));
        }
        strips = strips.child(row.child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .h_full()
                .px_1()
                .bg(rgb(PANEL2))
                .text_xs()
                .text_color(rgb(TEXT))
                .child(label),
        ));
    }
    let elev: Vec<(f32, f32)> = (0..=SAMPLES)
        .map(|i| {
            let h = i as f32 * 24.0 / SAMPLES as f32;
            let (el, _) = env::sun_angles(h, spec.day.latitude, spec.day.declination);
            (h / 24.0, CURVE_H / 2.0 - el / 90.0 * (CURVE_H / 2.0 - 4.0))
        })
        .collect();
    let max_i = keys.iter().map(|k| k.sun_intensity).fold(0.5f32, f32::max);
    let inten: Vec<(f32, f32)> = (0..=SAMPLES)
        .map(|i| {
            let h = i as f32 * 24.0 / SAMPLES as f32;
            let v = env::evaluate_day(keys, h).map(|s| s.sun_intensity).unwrap_or(0.0);
            (h / 24.0, CURVE_H - 4.0 - v / max_i * (CURVE_H - 8.0))
        })
        .collect();
    let ticks: Vec<f32> = keys.iter().map(|k| k.hour / 24.0).collect();
    let marker = env::wrap_hour(hour) / 24.0;
    let curves = div()
        .relative()
        .w_full()
        .min_w_0()
        .h(px(CURVE_H))
        .bg(rgb(BG))
        .rounded_md()
        .border_1()
        .border_color(rgb(BORDER))
        .child(
            canvas(
                |_, _, _| {},
                move |b: Bounds<Pixels>, _, window, _| {
                    let at = |p: (f32, f32)| point(b.origin.x + b.size.width * p.0, b.origin.y + px(p.1));
                    let mut line = |pts: &[(f32, f32)], width: f32, color: u32| {
                        if pts.len() < 2 {
                            return;
                        }
                        let mut pb = PathBuilder::stroke(px(width));
                        pb.move_to(at(pts[0]));
                        for p in &pts[1..] {
                            pb.line_to(at(*p));
                        }
                        if let Ok(path) = pb.build() {
                            window.paint_path(path, rgb(color));
                        }
                    };
                    line(&[(0.0, CURVE_H / 2.0), (1.0, CURVE_H / 2.0)], 1.0, BORDER);
                    for h in [6.0f32, 12.0, 18.0] {
                        line(&[(h / 24.0, 0.0), (h / 24.0, CURVE_H)], 1.0, PANEL2);
                    }
                    line(&elev, 1.5, WARN);
                    line(&inten, 2.0, ACCENT);
                    for t in &ticks {
                        line(&[(*t, CURVE_H - 8.0), (*t, CURVE_H)], 2.0, TEXT);
                    }
                    line(&[(marker, 0.0), (marker, CURVE_H)], 2.0, OK);
                },
            )
            .absolute()
            .size_full(),
        );
    div()
        .flex()
        .flex_col()
        .gap_0p5()
        .child(strips)
        .child(curves)
        .child(div().flex().flex_wrap().gap_2().child(div().text_xs().text_color(rgb(WARN)).child("━ sun elevation (horizon = middle line)")).child(div().text_xs().text_color(rgb(ACCENT)).child("━ sun intensity")).child(div().text_xs().text_color(rgb(TEXT)).child("| day keys")).child(div().text_xs().text_color(rgb(OK)).child("| preview hour")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blend_cycle_and_transition_editing() {
        assert_eq!(next_blend(None), Some(0.0));
        assert_eq!(next_blend(Some(0.0)), Some(5.0));
        assert_eq!(next_blend(Some(90.0)), None, "wraps back to the default");
        assert_eq!(next_blend(Some(33.0)), None, "unknown values restart the cycle");
        let mut s = env::preset("Temperate").unwrap();
        set_transition(&mut s, "rain", "fog", Some(12.0));
        assert_eq!(exact_transition(&s, "rain", "fog"), Some(12.0));
        set_transition(&mut s, "rain", "fog", None);
        assert_eq!(exact_transition(&s, "rain", "fog"), None);
        assert_eq!(hhmm(13.5), "13:30");
        assert_eq!(hhmm(25.0), "01:00");
        assert_eq!(hhmm(23.5), "23:30");
        assert_eq!(hhmm(23.999), "00:00");
        assert_eq!(rgb3([1.0, 0.5, 0.0]), 0xFF8000);
    }
}
