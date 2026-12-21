//! Tweak tab: live sliders for every `[Tweakable]` field in the open Unity Editor.
//!
//! * Polls `tweak_list` every 250 ms in Play Mode (1.5 s in Edit Mode) while the tab is open;
//!   slider moves update the UI at once and are sent debounced (`tweak_set`).
//! * When Play Mode ends, the bridge's captured changes appear in "Keep changes?" — nothing is
//!   written into scenes/prefabs/assets until you press Keep (`tweak_persist`).
//! * Presets (`Design/tweaks/<name>.json`) snapshot the values; A/B flips between two of them.
//! * The Feel section shows the feel kit's intensity sliders and starts a "Polish pass".

use super::{StudioApp, Tab};
use crate::widgets::{button, chip, primary, theme::*, TextInput};
use gpui::{div, prelude::*, px, rgb, Context, Div, Entity, SharedString};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};
use studio_core::{engine::Studio, events::Level};
use studio_core::tweak::{self, Change, Debouncer, PendingChange, TweakField, TweakKind, TweakList, TweakPreset, TweakReview, TweakTargetEntry};

/// Slider resolution (clickable cells).
const CELLS: usize = 24;
const CHANNEL_CELLS: usize = 12;
const COMPARISON_PAGE: usize = 8;

struct PresetComparison {
    a: TweakPreset,
    b: TweakPreset,
    changes: Vec<PresetDifference>,
}

struct PresetDifference {
    label: String,
    context: String,
    a: Option<String>,
    b: Option<String>,
}

fn compare_presets(a: &TweakPreset, b: &TweakPreset) -> anyhow::Result<Vec<PresetDifference>> {
    use tweak::{PresetValue, TweakTarget};

    fn collect(preset: &TweakPreset) -> anyhow::Result<BTreeMap<(&TweakTarget, &str), &PresetValue>> {
        let mut fields = BTreeMap::new();
        for value in &preset.values {
            if fields.insert((&value.target, value.field.as_str()), value).is_some() {
                anyhow::bail!("Preset {} lists {} more than once.", preset.name, value.field);
            }
        }
        Ok(fields)
    }

    let a = collect(a)?;
    let b = collect(b)?;
    let fields = a.keys().chain(b.keys()).copied().collect::<BTreeSet<_>>();
    Ok(fields.into_iter().filter_map(|(target, field)| {
        let a = a.get(&(target, field));
        let b = b.get(&(target, field));
        if a.map(|v| &v.value) == b.map(|v| &v.value) {
            return None;
        }
        let label = a.or(b).map(|v| v.label.as_str()).filter(|label| !label.is_empty()).unwrap_or(field);
        let context = format!("{} · {} · {} · {} · {}", target.path, target.object, target.component,
            u64::from(target.index) + 1, u64::from(target.occurrence) + 1);
        Some(PresetDifference {
            label: label.to_owned(),
            context,
            a: a.map(|v| v.value.to_string()),
            b: b.map(|v| v.value.to_string()),
        })
    }).collect())
}

pub struct TweakUi {
    owner: Option<Weak<Studio>>,
    list: Option<TweakList>,
    error: Option<String>,
    in_flight: bool,
    last_poll: Option<Instant>,
    ticking: bool,
    was_playing: bool,
    include_prefabs: bool,
    collapsed: BTreeSet<String>,
    pending: Vec<PendingChange>,
    review: Option<TweakReview>,
    retired_review: Option<TweakReview>,
    reading_pending: bool,
    deciding: bool,
    keep: BTreeSet<String>,
    deb: Debouncer,
    sending: bool,
    presets: Option<Vec<String>>,
    preset_name: Entity<TextInput>,
    ab: (Option<String>, Option<String>),
    preset_comparison: Option<Result<PresetComparison, String>>,
    comparison_page: usize,
    applied_preset: Option<String>,
    applying_preset: bool,
    polish: Entity<TextInput>,
    status: Option<(String, u32)>,
}

impl TweakUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        Self {
            owner: None,
            list: None,
            error: None,
            in_flight: false,
            last_poll: None,
            ticking: false,
            was_playing: false,
            include_prefabs: false,
            collapsed: BTreeSet::new(),
            pending: vec![],
            review: None,
            retired_review: None,
            reading_pending: false,
            deciding: false,
            keep: BTreeSet::new(),
            deb: Debouncer::default(),
            sending: false,
            presets: None,
            preset_name: cx.new(|cx| TextInput::new(cx, "Preset name (e.g. floaty-jump)", false)),
            ab: (None, None),
            preset_comparison: None,
            comparison_page: 0,
            applied_preset: None,
            applying_preset: false,
            polish: cx.new(|cx| TextInput::new(cx, "Polish pass: what should get juice? (e.g. player jump and landing, enemy hits)", false)),
            status: None,
        }
    }
}

fn hex(r: f64, g: f64, b: f64) -> u32 {
    let c = |x: f64| (x.clamp(0.0, 1.0) * 255.0).round() as u32;
    (c(r) << 16) | (c(g) << 8) | c(b)
}

fn sid(parts: &[&dyn std::fmt::Display]) -> SharedString {
    SharedString::from(parts.iter().map(|p| p.to_string()).collect::<Vec<_>>().join("-"))
}

impl StudioApp {
    fn bind_tweak_project(&mut self, cx: &mut Context<Self>) {
        let owner = self.backend.studio().as_ref().map(Arc::downgrade);
        let same = match (&self.tweak_ui.owner, &owner) {
            (Some(old), Some(new)) => old.ptr_eq(new),
            (None, None) => true,
            _ => false,
        };
        if !same {
            let ticking = self.tweak_ui.ticking;
            self.tweak_ui = TweakUi { owner, ticking, ..TweakUi::new(cx) };
        }
    }

    fn tweak_owns(&self, studio: &Arc<Studio>) -> bool {
        self.tweak_ui.owner.as_ref().is_some_and(|owner| owner.ptr_eq(&Arc::downgrade(studio)))
    }

    /// Like `run_bg`, but the result (error included) goes to `done` — offline polls must not spam the log.
    fn tweak_bg<T: Send + 'static>(
        &mut self,
        owner: Weak<Studio>,
        fut: impl std::future::Future<Output = anyhow::Result<T>> + Send + 'static,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut StudioApp, anyhow::Result<T>, &mut Context<StudioApp>) + 'static,
    ) {
        let handle = self.backend.rt.spawn(fut);
        cx.spawn(async move |this, cx| {
            let r = handle.await.unwrap_or_else(|e| Err(anyhow::anyhow!("background task failed: {e}")));
            let _ = this.update(cx, |app, cx| {
                if app.backend.studio().is_some_and(|studio| {
                    owner.ptr_eq(&Arc::downgrade(&studio)) && app.tweak_owns(&studio)
                }) {
                    done(app, r, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Keep polling while the Tweak tab is visible.
    fn tweak_ensure_ticker(&mut self, cx: &mut Context<Self>) {
        if self.tweak_ui.ticking {
            return;
        }
        self.tweak_ui.ticking = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            let alive = this
                .update(cx, |app, cx| {
                    if app.tab != Tab::Tweak {
                        app.tweak_ui.ticking = false;
                        return false;
                    }
                    app.bind_tweak_project(cx);
                    app.tweak_flush(cx);
                    app.tweak_poll(false, cx);
                    true
                })
                .unwrap_or(false);
            if !alive {
                break;
            }
        })
        .detach();
    }

    fn tweak_poll(&mut self, force: bool, cx: &mut Context<Self>) {
        self.bind_tweak_project(cx);
        let ui = &self.tweak_ui;
        let playing = ui.list.as_ref().is_some_and(|l| l.playing);
        let every = if ui.error.is_some() { 3000 } else if playing { 250 } else { 1500 };
        if ui.in_flight || (!force && ui.last_poll.is_some_and(|t| t.elapsed() < Duration::from_millis(every))) {
            return;
        }
        let Some(s) = self.backend.studio() else {
            self.tweak_ui.error = Some("open a project first".into());
            return;
        };
        self.tweak_ui.in_flight = true;
        self.tweak_ui.last_poll = Some(Instant::now());
        let prefabs = self.tweak_ui.include_prefabs;
        self.tweak_bg(Arc::downgrade(&s), async move { s.tweak_list(prefabs, None).await }, cx, |app, r, cx| {
            app.tweak_ui.in_flight = false;
            match r {
                Ok(mut list) => {
                    let previous = app.tweak_ui.list.as_ref().and_then(TweakList::write_scope);
                    if previous != list.write_scope() {
                        app.tweak_ui.deb = Debouncer::default();
                    }
                    // Optimistic values belong only to this Editor and Play interval.
                    if !app.tweak_ui.deb.is_empty() {
                        if let Some(old) = &app.tweak_ui.list {
                            for t in &old.targets {
                                for f in &t.fields {
                                    if app.tweak_ui.deb.contains(&tweak::change_id(&t.target, &f.field)) {
                                        list.set_local(&t.key, &f.field, f.value.clone());
                                    }
                                }
                            }
                        }
                    }
                    let stopped = app.tweak_ui.was_playing && !list.playing;
                    app.tweak_ui.was_playing = list.playing;
                    let obsolete = app.tweak_ui.review.as_ref()
                        .is_some_and(|review| list.write_scope() != Some(review.scope.as_str()));
                    if list.playing || obsolete {
                        app.tweak_ui.pending.clear();
                        app.tweak_ui.keep.clear();
                        app.tweak_ui.review = None;
                    }
                    let fetch_pending = !list.playing && (stopped || (list.pending > 0 && app.tweak_ui.pending.is_empty()));
                    app.tweak_ui.list = Some(list);
                    app.tweak_ui.error = None;
                    if fetch_pending {
                        app.tweak_fetch_pending(cx);
                    }
                }
                Err(e) => {
                    app.tweak_ui.deb = Debouncer::default();
                    app.tweak_ui.error = Some(format!("{e:#}"));
                }
            }
        });
    }

    fn tweak_fetch_pending(&mut self, cx: &mut Context<Self>) {
        if self.tweak_ui.reading_pending || self.tweak_ui.deciding {
            return;
        }
        let Some(s) = self
            .backend
            .studio()
            .filter(|studio| self.tweak_owns(studio))
        else {
            return;
        };
        self.tweak_ui.reading_pending = true;
        self.tweak_bg(
            Arc::downgrade(&s),
            async move { s.tweak_pending().await },
            cx,
            |app, r, _cx| {
                let ui = &mut app.tweak_ui;
                ui.reading_pending = false;
                match r {
                    Ok((pending, review)) => {
                        if let Some(review) = &review {
                            if !ui.list.as_ref().is_some_and(|list| {
                                !list.playing && list.write_scope() == Some(review.scope.as_str())
                            }) {
                                return;
                            }
                        }
                        let reviewed_scene =
                            review.is_some() && pending.iter().any(|row| row.reviewable);
                        if reviewed_scene {
                            if ui.review != review {
                                ui.keep.clear();
                            }
                        } else {
                            ui.keep = pending
                                .iter()
                                .filter(|row| row.persistable && !row.is_noop())
                                .map(|row| row.id.clone())
                                .collect();
                        }
                        ui.pending = pending;
                        ui.review = review;
                    }
                    Err(e) => {
                        ui.status = Some((format!("Could not read Play Mode changes. {e:#}"), ERR))
                    }
                }
            },
        );
    }

    fn tweak_apply_review(
        &mut self,
        review: TweakReview,
        keep: BTreeSet<String>,
        head: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(s) = self
            .backend
            .studio()
            .filter(|studio| self.tweak_owns(studio))
        else {
            return;
        };
        let ui = &mut self.tweak_ui;
        if self.tab != Tab::Tweak
            || ui.deciding
            || ui.error.is_some()
            || ui.review.as_ref() != Some(&review)
            || ui.retired_review.as_ref() == Some(&review)
            || keep.is_empty()
            || keep != ui.keep
            || !ui.list.as_ref().is_some_and(|list| {
                !list.playing && list.write_scope() == Some(review.scope.as_str())
            })
        {
            return;
        }

        ui.deciding = true;
        ui.retired_review = Some(review.clone());
        self.tweak_bg(
            Arc::downgrade(&s),
            async move { s.tweak_apply_review(review, keep, head).await },
            cx,
            |app, result, cx| {
                let ui = &mut app.tweak_ui;
                ui.deciding = false;
                ui.keep.clear();
                ui.last_poll = None;
                ui.status = Some(match result {
                    Ok(value) => {
                        let count = value["kept"].as_array().map_or(0, Vec::len);
                        (
                            format!(
                                "Applied {count} scene change(s) · Save separately to keep them."
                            ),
                            OK,
                        )
                    }
                    Err(error) => (format!("Unity did not confirm this review. {error:#}"), ERR),
                });
                app.tweak_fetch_pending(cx);
            },
        );
    }

    fn tweak_push(&mut self, owner: &Weak<Studio>, scope: &str, key: &str, field: &str, value: Value) {
        if self.tab != Tab::Tweak || self.tweak_ui.error.is_some()
            || !self.backend.studio().is_some_and(|studio| {
                owner.ptr_eq(&Arc::downgrade(&studio)) && self.tweak_owns(&studio)
            })
        {
            return;
        }
        let Some(list) = self.tweak_ui.list.as_mut().filter(|list| list.write_scope() == Some(scope))
            else { return };
        let Some((t, _)) = list.find(key, field) else { return };
        let change = Change { target: t.target.clone(), field: field.to_owned(), value: value.clone() };
        list.set_local(key, field, value);
        self.tweak_ui.deb.push(change, studio_core::db::now_ms());
    }

    fn tweak_flush(&mut self, cx: &mut Context<Self>) {
        if self.tweak_ui.sending || self.tweak_ui.error.is_some() {
            return;
        }
        let Some(scope) = self.tweak_ui.list.as_ref().and_then(TweakList::write_scope).map(str::to_owned)
            else { return };
        let Some(s) = self.backend.studio().filter(|studio| self.tweak_owns(studio))
            else { return };
        let due = self.tweak_ui.deb.take_due(studio_core::db::now_ms());
        if due.is_empty() {
            return;
        }
        self.tweak_ui.sending = true;
        self.tweak_bg(Arc::downgrade(&s), async move { s.tweak_set(due, &scope).await }, cx, |app, r, _cx| {
            app.tweak_ui.sending = false;
            match r {
                Ok(v) => {
                    if let Some(e) = v["errors"].as_array().and_then(|e| e.first()) {
                        app.tweak_ui.status = Some((e["error"].as_str().unwrap_or("tweak failed").to_owned(), WARN));
                    }
                }
                Err(e) => {
                    app.tweak_ui.deb = Debouncer::default();
                    app.tweak_ui.last_poll = None;
                    app.tweak_ui.status = Some((format!("{e:#}"), ERR));
                }
            }
        });
    }

    fn tweak_keep(
        &mut self,
        keep_all: bool,
        snapshot: Option<TweakReview>,
        cx: &mut Context<Self>,
    ) {
        if self.tab != Tab::Tweak
            || self.tweak_ui.deciding
            || self.tweak_ui.error.is_some()
            || self.tweak_ui.review != snapshot
        {
            return;
        }
        let Some(s) = self
            .backend
            .studio()
            .filter(|studio| self.tweak_owns(studio))
        else {
            return;
        };
        let pending = std::mem::take(&mut self.tweak_ui.pending);
        let keep = if keep_all {
            std::mem::take(&mut self.tweak_ui.keep)
        } else {
            BTreeSet::new()
        };
        self.tweak_ui.keep.clear();
        let discard_review = if keep_all { None } else { snapshot };
        self.tweak_ui.deciding = true;
        self.tweak_bg(
            Arc::downgrade(&s),
            async move { s.tweak_keep(&pending, &keep, discard_review).await },
            cx,
            move |app, r, cx| {
                app.tweak_ui.deciding = false;
                app.tweak_ui.last_poll = None;
                match r {
                    Ok(v) => {
                        let n = v["kept"].as_array().map(Vec::len).unwrap_or(0);
                        let saved: Vec<&str> = v["savedScenes"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .chain(v["savedAssets"].as_array().into_iter().flatten())
                            .filter_map(Value::as_str)
                            .collect();
                        let unsaved: Vec<&str> = v["unsavedScenes"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Value::as_str)
                            .collect();
                        let mut msg = if n > 0 {
                            format!(
                                "kept {n} change(s){}",
                                if saved.is_empty() {
                                    String::new()
                                } else {
                                    format!(" — saved {}", saved.join(", "))
                                }
                            )
                        } else {
                            "discarded the play-mode changes".to_owned()
                        };
                        if !unsaved.is_empty() {
                            msg.push_str(&format!(
                                " · {} had other unsaved edits: changed but not saved",
                                unsaved.join(", ")
                            ));
                        }
                        if let Some(e) = v["errors"].as_array().and_then(|e| e.first()) {
                            msg.push_str(&format!(" · {}", e["error"].as_str().unwrap_or("error")));
                        }
                        app.tweak_ui.status = Some((msg, OK));
                    }
                    Err(e) => {
                        app.tweak_ui.status =
                            Some((format!("Could not confirm the decision. {e:#}"), ERR));
                    }
                }
                app.tweak_fetch_pending(cx);
            },
        );
    }

    fn tweak_presets(&mut self) -> Vec<String> {
        if self.tweak_ui.presets.is_none() {
            self.tweak_ui.presets = Some(self.backend.studio().map(|s| tweak::list_presets(&s.paths.root)).unwrap_or_default());
        }
        self.tweak_ui.presets.clone().unwrap_or_default()
    }

    fn tweak_save_preset(&mut self, cx: &mut Context<Self>) {
        let name = self.tweak_ui.preset_name.read(cx).text.clone();
        let (Some(s), Some(list)) = (self.backend.studio().filter(|studio| self.tweak_owns(studio)), self.tweak_ui.list.as_ref())
            else { return };
        let r = tweak::preset_from_list(&name, list, None, studio_core::db::now_ms()).and_then(|p| tweak::save_preset(&s.paths.root, &p).map(|path| (p.name, p.values.len(), path)));
        match r {
            Ok((name, n, _)) => {
                self.tweak_ui.status = Some((format!("saved preset {name} ({n} values) in {}/", tweak::PRESET_DIR), OK));
                self.tweak_ui.presets = None;
                self.tweak_refresh_comparison();
            }
            Err(e) => self.tweak_ui.status = Some((format!("{e:#}"), ERR)),
        }
    }

    fn tweak_refresh_comparison(&mut self) {
        self.tweak_ui.comparison_page = 0;
        self.tweak_ui.preset_comparison = self.tweak_ui.ab.0.as_ref()
            .zip(self.tweak_ui.ab.1.as_ref())
            .zip(self.backend.studio().filter(|studio| self.tweak_owns(studio)))
            .map(|((a, b), studio)| {
                let root = &studio.paths.root;
                let compare = || -> anyhow::Result<PresetComparison> {
                    let a = tweak::load_preset(root, a)?;
                    let b = tweak::load_preset(root, b)?;
                    let changes = compare_presets(&a, &b)?;
                    Ok(PresetComparison { a, b, changes })
                };
                compare().map_err(|error| format!("{error:#}"))
            });
    }

    fn tweak_apply_preset(&mut self, name: String, reviewed: Option<TweakPreset>, cx: &mut Context<Self>) {
        if self.tweak_ui.applying_preset {
            return;
        }
        let Some(s) = self.backend.studio().filter(|studio| self.tweak_owns(studio))
            else { return };
        let Some(scope) = self.tweak_ui.list.as_ref().and_then(TweakList::write_scope).map(str::to_owned)
            else {
                self.tweak_ui.status = Some(("Wait for a current Editor session before applying a preset.".into(), WARN));
                return;
            };
        let n2 = name.clone();
        self.tweak_ui.applying_preset = true;
        self.tweak_bg(
            Arc::downgrade(&s),
            async move { s.tweak_apply_preset_checked(&n2, &scope, reviewed.as_ref()).await },
            cx,
            move |app, r, _cx| {
                app.tweak_ui.applying_preset = false;
                match r {
                    Ok((_, missing)) => {
                        app.tweak_ui.applied_preset = missing.is_empty().then(|| name.clone());
                        let message = if missing.is_empty() {
                            format!("Applied {name}.")
                        } else {
                            format!("Applied available values from {name}. {} values no longer exist.", missing.len())
                        };
                        app.tweak_ui.status = Some((message, if missing.is_empty() { OK } else { WARN }));
                        app.tweak_ui.last_poll = None;
                    }
                    Err(error) => {
                        app.tweak_ui.applied_preset = None;
                        app.tweak_ui.status = Some((format!("{error:#}"), ERR));
                    }
                }
            },
        );
    }

    fn tweak_comparison_view(&self, cx: &mut Context<Self>) -> Div {
        let ui = &self.tweak_ui;
        let mut panel = div().flex().flex_col().gap_2().p_2().rounded_md().bg(rgb(PANEL2))
            .child(div().flex().flex_wrap().items_center().gap_2()
                .child(div().text_sm().text_color(rgb(TEXT)).child("Saved preset comparison"))
                .child(button("tw-compare-reload", "Reload comparison", MUTED).on_click(cx.listener(|this, _, _, cx| {
                    this.tweak_refresh_comparison();
                    cx.notify();
                }))));
        let rows = match ui.preset_comparison.as_ref() {
            Some(Ok(comparison)) => &comparison.changes,
            Some(Err(error)) => return panel.child(div().text_xs().text_color(rgb(WARN)).child(error.clone())),
            None => return panel.child(div().text_xs().text_color(rgb(MUTED)).child("Choose a preset for A and B.")),
        };
        let a = ui.ab.0.as_deref().unwrap_or_default();
        let b = ui.ab.1.as_deref().unwrap_or_default();
        panel = panel.child(div().text_xs().text_color(rgb(MUTED)).child(format!("A · {a}     B · {b}")));
        if rows.is_empty() {
            return panel.child(div().text_xs().text_color(rgb(TEXT)).child("The saved values match."));
        }
        let start = ui.comparison_page.min((rows.len() - 1) / COMPARISON_PAGE) * COMPARISON_PAGE;
        let end = (start + COMPARISON_PAGE).min(rows.len());
        panel = panel.child(div().text_xs().text_color(rgb(MUTED))
            .child(format!("Changed fields {}–{} of {}", start + 1, end, rows.len())));
        for row in &rows[start..end] {
            panel = panel.child(div().flex().flex_col().gap_1().border_t_1().border_color(rgb(BORDER)).pt_1()
                .child(div().text_xs().text_color(rgb(TEXT)).child(row.label.clone()))
                .child(div().text_xs().text_color(rgb(MUTED)).child(row.context.clone()))
                .child(div().flex().flex_wrap().gap_3()
                    .child(div().text_xs().text_color(rgb(WARN))
                        .child(format!("A  {}", row.a.as_deref().unwrap_or("Absent"))))
                    .child(div().text_xs().text_color(rgb(ACCENT))
                        .child(format!("B  {}", row.b.as_deref().unwrap_or("Absent"))))));
        }
        let previous = button("tw-compare-previous", "Previous changes", MUTED);
        let next = button("tw-compare-next", "Next changes", MUTED);
        let controls = div().flex().flex_wrap().gap_2()
            .child(if start > 0 {
                previous.on_click(cx.listener(|this, _, _, cx| {
                    this.tweak_ui.comparison_page = this.tweak_ui.comparison_page.saturating_sub(1);
                    cx.notify();
                }))
            } else {
                previous.cursor_default().opacity(0.45)
            })
            .child(if end < rows.len() {
                next.on_click(cx.listener(|this, _, _, cx| {
                    this.tweak_ui.comparison_page += 1;
                    cx.notify();
                }))
            } else {
                next.cursor_default().opacity(0.45)
            });
        panel.child(controls)
    }

    fn tweak_polish(&mut self, cx: &mut Context<Self>) {
        let feature = self.tweak_ui.polish.read(cx).text.trim().to_owned();
        let Some(s) = self.backend.studio() else { return };
        // runs on the tokio runtime: the quick task spawns its executor there
        self.run_bg("polish", async move { s.polish_pass(&feature, "") }, cx, |app, idea: String| {
            app.backend.log(Level::Info, "polish", format!("{idea}: Unity Systems is adding game feel — review the diff when it is ready"));
            app.tweak_ui.status = Some((format!("polish pass started ({idea}) — follow it in the Blueprint tab"), OK));
        });
    }

    // ------------------------------------------------------------------ render

    pub(super) fn tweak_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let desk = self.nav.sections.clone();
        self.bind_tweak_project(cx);
        self.tweak_ensure_ticker(cx);
        if self.tweak_ui.list.is_none() && self.tweak_ui.error.is_none() {
            self.tweak_poll(false, cx);
        }
        let presets = self.tweak_presets();
        let ui = &self.tweak_ui;
        let playing = ui.list.as_ref().is_some_and(|l| l.playing);
        let (mode, mode_color) = match (&ui.error, &ui.list) {
            (Some(e), _) => (format!("Unity not reachable — {e}"), WARN),
            (None, None) => ("connecting to the Unity Editor…".to_owned(), MUTED),
            (None, Some(snapshot)) if snapshot.write_scope().is_none() =>
                ("Read-only fields. Wait for Play or Edit Mode to settle, or update Agent Bridge.".to_owned(), WARN),
            (None, Some(_)) if playing => ("● Play Mode — changes are live; when you stop playing you choose which ones to keep".to_owned(), OK),
            (None, Some(_)) => ("Edit Mode — changes use Undo and mark the scene/asset dirty (save in Unity)".to_owned(), MUTED),
        };

        let mut root = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Live-tune every field marked [Tweakable(min, max, step, \"Group\")] (using Studio.Tweaks;). Agents can tune them too (tweak_set) and you see it here.",
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().text_xs().text_color(rgb(mode_color)).child(mode))
                    .child(button("tw-refresh", "Refresh", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.tweak_ui.error = None;
                        this.tweak_poll(true, cx);
                        cx.notify();
                    })))
                    .child(
                        button("tw-prefabs", format!("{}prefabs", if ui.include_prefabs { "● " } else { "○ " }), if ui.include_prefabs { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                            this.tweak_ui.include_prefabs = !this.tweak_ui.include_prefabs;
                            this.tweak_poll(true, cx);
                            cx.notify();
                        })),
                    ),
            );
        if let Some((msg, color)) = &ui.status {
            root = root.child(div().text_xs().text_color(rgb(*color)).child(msg.clone()));
        }

        // ---------------------------------------------------------- keep changes
        if !ui.pending.is_empty() && !playing {
            let review = ui.review.clone().filter(|_| ui.pending.iter().any(|row| row.reviewable));
            let head = self.backend.studio().and_then(|studio| self.editor.tweak_play_head(&studio.paths.root).map(str::to_owned));
            let settled = !ui.deciding && !ui.reading_pending && ui.error.is_none();
            let retired = review.as_ref().is_some_and(|review| ui.retired_review.as_ref() == Some(review));
            let writable = settled && !retired;
            let mut card = div().flex().flex_col().gap_1().p_2().rounded_md().border_1().border_color(rgb(WARN)).child(
                div().text_sm().text_color(rgb(WARN)).child(format!("Keep changes from Play Mode? ({} captured)", ui.pending.len())),
            );
            if review.is_some() {
                let source = head.as_deref().map_or("Play source Git unavailable".to_owned(),
                    |head| format!("Play source Git {}", head.chars().take(12).collect::<String>()));
                card = card.child(div().text_xs().text_color(rgb(MUTED)).child(source));
            }
            for (i, p) in ui.pending.iter().enumerate() {
                let on = ui.keep.contains(&p.id);
                let id = p.id.clone();
                let can = if review.is_some() { p.reviewable } else { p.persistable && !p.is_noop() };
                let mut row = div().flex().gap_2().items_center();
                row = if can && writable {
                    row.child(button(("tw-keep", i as u64), if on { "● keep" } else { "○ keep" }, if on { OK } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                        if !this.tweak_ui.keep.remove(&id) {
                            this.tweak_ui.keep.insert(id.clone());
                        }
                        cx.notify();
                    })))
                } else {
                    row.child(chip(if p.is_noop() { "unchanged" } else if can && retired { "Review expired" } else if can { "waiting" } else { "unavailable" }, MUTED))
                };
                let summary = if review.is_some() { p.reviewed_summary() } else { p.summary() };
                row = row.child(div().flex_1().text_xs().text_color(rgb(if can { TEXT } else { MUTED })).child(summary));
                card = card.child(row);
                if let Some(r) = p.review_reason.as_ref().or(p.reason.as_ref().filter(|_| !p.persistable)) {
                    card = card.child(div().pl_8().text_xs().text_color(rgb(MUTED)).child(r.clone()));
                }
            }
            let n = ui.keep.len();
            let mut actions = div().flex().flex_wrap().gap_2().pt_1();
            if let Some(review) = review {
                let keep = ui.keep.clone();
                let apply = primary("tw-apply-review", format!("Apply selected ({n})"), OK);
                actions = actions.child(if writable && n > 0 {
                    apply.on_click(cx.listener(move |app, _, _, cx| {
                        app.tweak_apply_review(review.clone(), keep.clone(), head.clone(), cx);
                        cx.notify();
                    }))
                } else {
                    apply.cursor_default().opacity(0.45)
                });
                card = card.child(div().text_xs().text_color(rgb(MUTED))
                    .child("Apply adds one Unity Undo entry. Save the scene separately. Unselected changes stay in review."));
            } else if writable {
                let snapshot = ui.review.clone();
                actions = actions.child(primary("tw-keep-go", format!("Keep selected ({n})"), OK)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tweak_keep(true, snapshot.clone(), cx);
                        cx.notify();
                    })));
                card = card.child(div().text_xs().text_color(rgb(MUTED))
                    .child("Keep writes and saves eligible scene or asset values. Discard restores changed prefab and asset values."));
            }
            if settled {
                let snapshot = ui.review.clone();
                actions = actions.child(button("tw-discard", "Discard all", ERR)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tweak_keep(false, snapshot.clone(), cx);
                        cx.notify();
                    })));
            }
            card = card.child(actions);
            root = root.child(card);
        }

        // ---------------------------------------------------------------- presets
        let can_apply_preset = !ui.applying_preset && ui.error.is_none()
            && ui.list.as_ref().and_then(TweakList::write_scope).is_some();
        let mut preset_row = div().flex().flex_wrap().gap_1().items_center();
        for (i, name) in presets.iter().enumerate() {
            let (n1, n2, n3) = (name.clone(), name.clone(), name.clone());
            let is_a = ui.ab.0.as_deref() == Some(name.as_str());
            let is_b = ui.ab.1.as_deref() == Some(name.as_str());
            let apply = button(("tw-pre", i as u64), format!("Apply {name}"), ACCENT);
            let apply = if can_apply_preset {
                apply.on_click(cx.listener(move |this, _, _, cx| {
                    this.tweak_apply_preset(n1.clone(), None, cx);
                    cx.notify();
                }))
            } else {
                apply.cursor_default().opacity(0.45)
            };
            preset_row = preset_row.child(
                div()
                    .flex()
                    .gap_0p5()
                    .items_center()
                    .child(apply)
                    .child(button(("tw-pre-a", i as u64), if is_a { "✓ A" } else { "Compare as A" }, if is_a { WARN } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                        this.tweak_ui.ab.0 = Some(n2.clone());
                        this.tweak_refresh_comparison();
                        cx.notify();
                    })))
                    .child(button(("tw-pre-b", i as u64), if is_b { "✓ B" } else { "Compare as B" }, if is_b { WARN } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                        this.tweak_ui.ab.1 = Some(n3.clone());
                        this.tweak_refresh_comparison();
                        cx.notify();
                    }))),
            );
        }
        let apply_b = ui.applied_preset.as_ref().is_some_and(|name| Some(name) == ui.ab.0.as_ref());
        let switch_to = if apply_b { ui.ab.1.as_ref() } else { ui.ab.0.as_ref() };
        let switch = button("tw-ab", switch_to.map_or_else(|| "Apply comparison preset".into(),
            |name| format!("Apply {name} from A/B")), WARN);
        let switch = if let Some(name) = switch_to.filter(|_| can_apply_preset && matches!(ui.preset_comparison.as_ref(), Some(Ok(_)))) {
            let name = name.clone();
            switch.on_click(cx.listener(move |this, _, _, cx| {
                let Some(Ok(comparison)) = this.tweak_ui.preset_comparison.as_ref() else { return };
                let selected = if apply_b { &comparison.b } else { &comparison.a };
                this.tweak_apply_preset(name.clone(), Some(selected.clone()), cx);
                cx.notify();
            }))
        } else {
            switch.cursor_default().opacity(0.45)
        };
        root = root
            .child(desk.heading("Presets", "PRESETS (Design/tweaks/)"))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .items_center()
                    .child(div().flex_1().child(ui.preset_name.clone()))
                    .child(button("tw-save", "Save current values", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        this.tweak_save_preset(cx);
                        cx.notify();
                    }))),
            )
            .child(if presets.is_empty() { div().text_xs().text_color(rgb(MUTED)).child("No presets yet — save one, tweak, save another, then compare them with A/B.") } else { preset_row })
            .when(!presets.is_empty(), |panel| panel.child(self.tweak_comparison_view(cx)).child(switch));

        // ------------------------------------------------------------------- feel
        let list = ui.list.clone();
        let mut feel = div().flex().flex_col().gap_1();
        if let Some(l) = &list {
            let rows = l.feel_intensities();
            if rows.is_empty() {
                feel = feel.child(div().text_xs().text_color(rgb(MUTED)).child("No feel yet: install the feel starter kit and run a Polish pass (or ask an agent to feel_apply an object)."));
            }
            for (i, (t, f)) in rows.into_iter().enumerate() {
                feel = feel.child(self.tweak_row(t, f, &format!("feel-{i}"), Some(&t.label), cx));
            }
        }
        feel = feel.child(
            div().flex().gap_1().items_center().child(div().flex_1().child(ui.polish.clone())).child(primary("tw-polish", "Polish pass", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                this.tweak_polish(cx);
                cx.notify();
            }))),
        );
        root = root.child(desk.heading("Feel", "Feel")).child(feel);

        // ---------------------------------------------------------------- targets
        root = root.child(desk.heading("Fields", "Fields"));
        match &list {
            None => {}
            Some(l) if l.targets.is_empty() => {
                root = root.child(div().text_xs().text_color(rgb(MUTED)).child(
                    "Nothing is [Tweakable] yet. Add `using Studio.Tweaks;` and e.g. [Tweakable(0f, 20f, 0.1f, \"Jump\")] to a serialized field, then let Unity compile.",
                ));
            }
            Some(l) => {
                let many = l.targets.len() > 4;
                for (ti, t) in l.targets.iter().enumerate() {
                    // with many targets only the first three start open (click a header to toggle)
                    let collapsed = self.tweak_ui.collapsed.contains(&t.key) != (many && ti >= 3);
                    let key = t.key.clone();
                    let kind_chip = match t.target.kind.as_str() {
                        "asset" => chip("asset", ACCENT),
                        "prefab" => chip("prefab", ACCENT),
                        _ if l.playing => chip("live", OK),
                        _ => chip("scene", MUTED),
                    };
                    let mut card = div().flex().flex_col().gap_0p5().p_2().rounded_md().bg(rgb(PANEL2)).child(
                        div()
                            .id(sid(&[&"tw-h", &ti]))
                            .flex()
                            .gap_2()
                            .items_center()
                            .cursor_pointer()
                            .child(div().text_xs().text_color(rgb(MUTED)).child(if collapsed { "▸" } else { "▾" }))
                            .child(div().flex_1().text_sm().text_color(rgb(TEXT)).truncate().child(t.label.clone()))
                            .child(kind_chip)
                            .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} field(s)", t.fields.len())))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !this.tweak_ui.collapsed.remove(&key) {
                                    this.tweak_ui.collapsed.insert(key.clone());
                                }
                                cx.notify();
                            })),
                    );
                    if !collapsed {
                        for (group, fields) in t.groups() {
                            if !group.is_empty() {
                                card = card.child(div().pt_1().text_xs().text_color(rgb(ACCENT)).child(group.to_uppercase()));
                            }
                            for f in fields {
                                card = card.child(self.tweak_row(t, f, &format!("{ti}"), None, cx));
                            }
                        }
                    }
                    root = root.child(card);
                }
                if l.truncated {
                    root = root.child(div().text_xs().text_color(rgb(WARN)).child("List truncated — too many tweakable objects; narrow it in Unity or ask an agent with tweak_list filter."));
                }
                if !l.skipped.is_empty() {
                    root = root.child(div().text_xs().text_color(rgb(MUTED)).child(format!("Skipped: {}", l.skipped.join(" · "))));
                }
            }
        }
        root
    }

    /// One field: label, value and its control.
    fn tweak_row(&self, t: &TweakTargetEntry, f: &TweakField, scope: &str, prefix: Option<&str>, cx: &mut Context<Self>) -> Div {
        let label = match prefix {
            Some(p) => format!("{} · {}", p.split(" (").next().unwrap_or(p), f.label),
            None => f.label.clone(),
        };
        let row = div().flex().gap_2().items_center().child(div().w(px(150.)).text_xs().text_color(rgb(TEXT)).truncate().child(label));
        let write_scope = self.tweak_ui.list.as_ref().and_then(TweakList::write_scope);
        let (Some(owner), Some(write_scope), None) = (&self.tweak_ui.owner, write_scope, &self.tweak_ui.error)
            else { return row.child(div().text_xs().text_color(rgb(MUTED)).child(f.display())); };
        let id = |part: &str, i: usize| sid(&[&"tw", &scope, &f.field, &part, &i]);
        let push = |key: String, field: String, v: Value| {
            let owner = owner.clone();
            let write_scope = write_scope.to_owned();
            cx.listener(move |this: &mut StudioApp, _: &gpui::ClickEvent, _: &mut gpui::Window, cx: &mut Context<StudioApp>| {
                this.tweak_push(&owner, &write_scope, &key, &field, v.clone());
                cx.notify();
            })
        };
        let (key, field) = (t.key.clone(), f.field.clone());
        match f.kind {
            TweakKind::Float | TweakKind::Int => {
                let mut r = row.child(div().w(px(56.)).text_xs().text_color(rgb(ACCENT)).child(f.display()));
                if let Some(v) = f.nudged(-1.0) {
                    r = r.child(button(id("dec", 0), "−", MUTED).on_click(push(key.clone(), field.clone(), v)));
                }
                if f.range().is_some() {
                    let frac = f.fraction().unwrap_or(0.0);
                    let mut bar = div().flex().flex_1().h(px(14.)).gap(px(1.));
                    for i in 0..CELLS {
                        let lit = (i as f64 + 0.5) / CELLS as f64 <= frac + 1e-9;
                        let v = f.at_fraction((i as f64 + 0.5) / CELLS as f64).unwrap_or(Value::Null);
                        bar = bar.child(div().id(id("cell", i)).flex_1().h_full().rounded_xs().bg(rgb(if lit { ACCENT } else { BORDER })).cursor_pointer().on_click(push(key.clone(), field.clone(), v)));
                    }
                    r = r.child(bar);
                } else {
                    r = r.child(div().flex_1());
                }
                if let Some(v) = f.nudged(1.0) {
                    r = r.child(button(id("inc", 0), "+", MUTED).on_click(push(key, field, v)));
                }
                r
            }
            TweakKind::Bool => {
                let on = f.value.as_bool() == Some(true);
                row.child(button(id("bool", 0), if on { "● on" } else { "○ off" }, if on { OK } else { MUTED }).on_click(push(key, field, json!(!on))))
            }
            TweakKind::Enum => {
                let current = f.value.as_str().unwrap_or_default().to_owned();
                let mut r = row.child(div().flex().flex_wrap().gap_1());
                if f.enum_names.len() <= 6 {
                    for (i, n) in f.enum_names.iter().enumerate() {
                        let sel = *n == current;
                        r = r.child(button(id("enum", i), n.clone(), if sel { ACCENT } else { MUTED }).on_click(push(key.clone(), field.clone(), json!(n))));
                    }
                } else {
                    let next = f.enum_names.iter().position(|n| *n == current).map(|i| (i + 1) % f.enum_names.len()).unwrap_or(0);
                    r = r.child(button(id("enum", 0), format!("{current} ▸"), ACCENT).on_click(push(key, field, json!(f.enum_names.get(next).cloned().unwrap_or_default()))));
                }
                r
            }
            TweakKind::Color | TweakKind::Vector2 | TweakKind::Vector3 | TweakKind::Vector4 => {
                let comps: Vec<f64> = f.value.as_array().map(|a| a.iter().map(|v| v.as_f64().unwrap_or(0.0)).collect()).unwrap_or_default();
                let n = f.kind.components();
                let is_color = f.kind == TweakKind::Color;
                let names: &[&str] = if is_color { &["r", "g", "b", "a"] } else { &["x", "y", "z", "w"] };
                let mut col = div().flex().flex_col().flex_1().gap_0p5();
                for c in 0..n.min(comps.len()) {
                    let with = |x: f64| -> Value {
                        let mut v = comps.clone();
                        v[c] = x;
                        f.coerce(&json!(v)).unwrap_or(Value::Null)
                    };
                    let mut line = div().flex().gap_1().items_center().child(div().w(px(10.)).text_xs().text_color(rgb(MUTED)).child(names[c])).child(div().w(px(44.)).text_xs().text_color(rgb(ACCENT)).child(format!("{:.3}", comps[c]).trim_end_matches('0').trim_end_matches('.').to_owned()));
                    let range = if is_color { Some((0.0, 1.0)) } else { f.range() };
                    let step = if is_color { 1.0 / 255.0 * 5.0 } else { f.nudge_step() };
                    line = line.child(button(id(&format!("dec{c}"), 0), "−", MUTED).on_click(push(key.clone(), field.clone(), with(comps[c] - step))));
                    if let Some((a, b)) = range {
                        let cells = if is_color { CHANNEL_CELLS } else { CELLS / 2 };
                        let frac = ((comps[c] - a) / (b - a)).clamp(0.0, 1.0);
                        let mut bar = div().flex().flex_1().h(px(10.)).gap(px(1.));
                        for i in 0..cells {
                            let at = (i as f64 + 0.5) / cells as f64;
                            bar = bar.child(div().id(id(&format!("c{c}"), i)).flex_1().h_full().rounded_xs().bg(rgb(if at <= frac + 1e-9 { ACCENT } else { BORDER })).cursor_pointer().on_click(push(key.clone(), field.clone(), with(a + (b - a) * at))));
                        }
                        line = line.child(bar);
                    } else {
                        line = line.child(div().flex_1());
                    }
                    line = line.child(button(id(&format!("inc{c}"), 0), "+", MUTED).on_click(push(key.clone(), field.clone(), with(comps[c] + step))));
                    col = col.child(line);
                }
                let mut r = row;
                if is_color && comps.len() >= 3 {
                    r = r.child(div().w(px(18.)).h(px(18.)).rounded_sm().border_1().border_color(rgb(BORDER)).bg(rgb(hex(comps[0], comps[1], comps[2]))));
                }
                r.child(col)
            }
            TweakKind::String => row.child(div().flex_1().text_xs().text_color(rgb(MUTED)).truncate().child(format!("\"{}\" (edit text in Unity)", f.value.as_str().unwrap_or_default()))),
        }
    }
}


#[cfg(test)]
mod preset_comparison_tests {
    use super::*;

    fn preset(values: &[(u32, &str, Value)]) -> TweakPreset {
        let values: Vec<_> = values.iter().map(|(occurrence, field, value)| json!({
            "target": {"path": "Assets/Test.unity", "object": "Player", "component": "Motion", "occurrence": occurrence},
            "field": field, "label": format!("Player · {field}"), "value": value,
        })).collect();
        serde_json::from_value(json!({"name": "motion", "values": values})).unwrap()
    }

    #[test]
    fn comparison_uses_full_target_and_shows_removed_added_and_changed_values() {
        let a = preset(&[(0, "speed", json!(5)), (1, "speed", json!(9)), (0, "grounded", json!(true))]);
        let b = preset(&[(0, "speed", json!(6)), (1, "speed", json!(9)), (0, "fall", json!(null))]);
        let changes = compare_presets(&a, &b).unwrap();
        assert_eq!(changes.len(), 3);
        assert_eq!((changes[0].a.as_deref(), changes[0].b.as_deref()), (None, Some("null")));
        assert_eq!((changes[1].a.as_deref(), changes[1].b.as_deref()), (Some("true"), None));
        assert_eq!((changes[2].a.as_deref(), changes[2].b.as_deref()), (Some("5"), Some("6")));
        assert!(compare_presets(&a, &a).unwrap().is_empty());
    }

    #[test]
    fn comparison_rejects_duplicate_target_fields() {
        let a = preset(&[(0, "speed", json!(5)), (0, "speed", json!(6))]);
        let b = preset(&[(0, "speed", json!(5))]);
        assert!(compare_presets(&a, &b).is_err());
    }
}
