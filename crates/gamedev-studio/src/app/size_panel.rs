//! Performance → Size: player build breakdown (category bars, largest assets, delta vs the
//! previous build of the same target, Addressables groups) and the per-platform import-settings
//! audit with confirmed one-click fixes, "Undo last fix" and auto-LOD for `.glb` models.
//!
//! The audit and fixes talk to an Editor that already has the project open (never batch mode).

use super::StudioApp;
use crate::widgets::{button, chip, primary, section, theme::*};
use anyhow::{bail, Result};
use gpui::{div, prelude::*, px, relative, rgb, Context, SharedString};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use studio_core::events::Level;
use studio_core::perf::fmt_bytes;
use studio_core::size_audit::addressables::{self, AddrReport};
use studio_core::size_audit::build_report::{self, BuildSizeReport, SizeDelta};
use studio_core::size_audit::lod::{self, LodPlan};
use studio_core::size_audit::{self, ImportData, ImportFix, JournalEntry, Platform, SizeFinding};
use studio_core::unity::{CallOptions, UnityBridge};

type BuildView = (Option<BuildSizeReport>, Option<SizeDelta>, AddrReport, usize);

pub(super) struct SizeUi {
    platform: Platform,
    findings: Option<Arc<Vec<SizeFinding>>>,
    audited: Option<String>,
    busy: Option<&'static str>,
    error: Option<String>,
    /// (label, fixes) waiting for the user to confirm.
    confirm: Option<(String, Vec<ImportFix>)>,
    build: Option<(Instant, BuildView)>,
}

impl Default for SizeUi {
    fn default() -> Self {
        Self { platform: Platform::Standalone, findings: None, audited: None, busy: None, error: None, confirm: None, build: None }
    }
}

fn opts(secs: u64) -> CallOptions {
    CallOptions { timeout: Duration::from_secs(secs), role: "studio".into(), allow_batch: false }
}

async fn audit(project: PathBuf, editor: Option<PathBuf>, platform: Platform) -> Result<(ImportData, Vec<SizeFinding>)> {
    let bridge = UnityBridge::new(&project, editor);
    if !bridge.is_online() {
        bail!("open the project in Unity first — the import audit reads the Editor's importers (never a batch-mode Editor)");
    }
    let v = bridge.call_live("import_audit", json!({"platform": platform.unity_name(), "limit": 8000}), &opts(600)).await?.into_result()?;
    let data: ImportData = serde_json::from_value(v)?;
    let f = size_audit::audit(&data, platform);
    Ok((data, f))
}

async fn apply(project: PathBuf, editor: Option<PathBuf>, platform: String, fixes: Vec<ImportFix>, journal: bool) -> Result<(usize, Vec<String>)> {
    let bridge = UnityBridge::new(&project, editor);
    if !bridge.is_online() {
        bail!("open the project in Unity first");
    }
    let r = bridge.call_live("import_fix", json!({"platform": platform, "fixes": fixes}), &opts(900)).await?.into_result()?;
    let items: Vec<Value> = r["applied"].as_array().cloned().unwrap_or_default();
    let errors: Vec<String> = r["errors"].as_array().map(|a| a.iter().map(|e| format!("{}: {}", e["path"].as_str().unwrap_or("?"), e["error"].as_str().unwrap_or(""))).collect()).unwrap_or_default();
    if journal && !items.is_empty() {
        size_audit::journal_append(&project, &JournalEntry { ts_ms: studio_core::db::now_ms(), platform, items: items.clone() })?;
    }
    Ok((items.len(), errors))
}

async fn make_lods(project: PathBuf, editor: Option<PathBuf>, rel: String, mode: String) -> Result<String> {
    let written = lod::generate_gltf_lods(&project, &rel, &mode).await?;
    let bridge = UnityBridge::new(&project, editor);
    if !bridge.is_online() {
        return Ok(format!("wrote {} — open Unity and run Generate LODs again to build the LODGroup prefab", written.join(", ")));
    }
    // import the new files, then build the prefab
    let _ = bridge.call_live("compile", json!({}), &opts(600)).await;
    let (stem, _) = rel.rsplit_once('.').unwrap_or((&rel, ""));
    let prefab = format!("{stem}_LODs.prefab");
    let mut lods = vec![rel.clone()];
    lods.extend(written);
    bridge.call_live("lod_group_create", json!({"lods": lods, "output": prefab, "heights": lod::HEIGHTS}), &opts(300)).await?.into_result()?;
    Ok(format!("created {prefab} (LOD0 + {} simplified levels)", lods.len() - 1))
}

fn bar(frac: f64, color: u32) -> gpui::Div {
    div().h(px(6.)).w_full().rounded_sm().bg(rgb(PANEL)).child(div().h_full().rounded_sm().w(relative(frac.clamp(0.0, 1.0) as f32)).bg(rgb(color)))
}

fn signed(d: i64) -> String {
    if d >= 0 { format!("+{}", fmt_bytes(d as f64)) } else { format!("−{}", fmt_bytes((-d) as f64)) }
}

impl StudioApp {
    fn size_build_view(&mut self) -> Option<BuildView> {
        let s = self.backend.studio()?;
        if let Some((at, v)) = &self.size_ui.build {
            if at.elapsed() < Duration::from_secs(5) {
                return Some(v.clone());
            }
        }
        let root = s.paths.root.clone();
        let latest = build_report::latest(&root, None);
        let delta = latest.as_ref().and_then(|l| {
            let same = build_report::load_reports(&root, Some(&l.target));
            (same.len() >= 2).then(|| build_report::delta(&same[same.len() - 2], l, 8))
        });
        let addr = addressables::report(&root, None);
        let journal = size_audit::journal_entries(&root).len();
        let v = (latest, delta, addr, journal);
        self.size_ui.build = Some((Instant::now(), v.clone()));
        Some(v)
    }

    fn size_run_audit(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        if self.size_ui.busy.is_some() {
            return;
        }
        self.size_ui.busy = Some("Auditing import settings…");
        self.size_ui.error = None;
        let (project, editor, platform) = (s.paths.root.clone(), s.config().unity.editor_path.clone(), self.size_ui.platform);
        let h = self.backend.rt.spawn(audit(project, editor, platform));
        cx.spawn(async move |this, cx| {
            let r = h.await.map_err(|e| anyhow::anyhow!("worker failed: {e}")).and_then(|r| r);
            let _ = this.update(cx, |app, cx| {
                app.size_ui.busy = None;
                match r {
                    Ok((data, f)) => {
                        let saving: u64 = f.iter().filter_map(|x| x.saving_bytes).sum();
                        app.size_ui.audited = Some(format!(
                            "{} textures, {} audio clips, {} models audited for {}{} — {} finding(s), ~{} to save",
                            data.textures.len(),
                            data.audio.len(),
                            data.models.len(),
                            platform.label(),
                            if data.truncated { " (truncated)" } else { "" },
                            f.len(),
                            fmt_bytes(saving as f64)
                        ));
                        app.size_ui.findings = Some(Arc::new(f));
                    }
                    Err(e) => app.size_ui.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn size_apply(&mut self, fixes: Vec<ImportFix>, platform: String, journal: bool, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        self.size_ui.confirm = None;
        self.size_ui.busy = Some(if journal { "Applying import settings…" } else { "Undoing…" });
        let (project, editor) = (s.paths.root.clone(), s.config().unity.editor_path.clone());
        let h = self.backend.rt.spawn(apply(project.clone(), editor, platform, fixes, journal));
        cx.spawn(async move |this, cx| {
            let r = h.await.map_err(|e| anyhow::anyhow!("worker failed: {e}")).and_then(|r| r);
            let _ = this.update(cx, |app, cx| {
                app.size_ui.busy = None;
                match r {
                    Ok((n, errors)) => {
                        if !journal {
                            let _ = size_audit::journal_pop(&project);
                        }
                        app.backend.log(Level::Info, "size", format!("{} {n} asset(s){}", if journal { "updated import settings of" } else { "restored import settings of" }, if errors.is_empty() { String::new() } else { format!("; {} error(s): {}", errors.len(), errors.join("; ")) }));
                        app.size_ui.build = None;
                        app.size_run_audit(cx);
                    }
                    Err(e) => app.size_ui.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn size_undo(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        match size_audit::journal_entries(&s.paths.root).pop() {
            Some(e) => {
                let fixes = e.undo_fixes();
                self.size_apply(fixes, e.platform, false, cx);
            }
            None => self.backend.log(Level::Info, "size", "nothing to undo"),
        }
    }

    fn size_lods(&mut self, rel: String, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let caps = studio_core::capabilities::ProjectCapabilities::load(&s.paths.root).unwrap_or_default();
        let plan = lod::plan(&rel, caps.is_enabled("meshoptimizer"), studio_core::capabilities::gltfpack_exe().is_some());
        match plan {
            LodPlan::Gltfpack { .. } => {}
            LodPlan::Blender { hint } => return self.backend.log(Level::Info, "size", hint),
            LodPlan::Unsupported { reason } => return self.backend.log(Level::Warn, "size", reason),
        }
        let mode = caps.settings("meshoptimizer").str_opt("compression_mode").unwrap_or("cc").to_owned();
        self.size_ui.busy = Some("Generating LODs…");
        let (project, editor) = (s.paths.root.clone(), s.config().unity.editor_path.clone());
        let h = self.backend.rt.spawn(make_lods(project, editor, rel, mode));
        cx.spawn(async move |this, cx| {
            let r = h.await.map_err(|e| anyhow::anyhow!("worker failed: {e}")).and_then(|r| r);
            let _ = this.update(cx, |app, cx| {
                app.size_ui.busy = None;
                match r {
                    Ok(msg) => app.backend.log(Level::Info, "size", msg),
                    Err(e) => app.size_ui.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn size_panel(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((latest, delta, addr, journal)) = self.size_build_view() else { return div() };
        let ui = &self.size_ui;
        let mut col = div().flex().flex_col().gap_1();

        // ---- build breakdown
        col = col.child(section("BUILD SIZE BREAKDOWN"));
        match &latest {
            None => col = col.child(div().text_xs().text_color(rgb(MUTED)).child("No build report yet — build from the studio (per-asset sizes) or from Unity once (Editor.log Build Report).")),
            Some(r) => {
                col = col.child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                    "{} · {} · {} total · {} user assets · from {}",
                    r.target,
                    super::perf::when(r.ts_ms),
                    if r.total_bytes > 0 { fmt_bytes(r.total_bytes as f64) } else { "?".into() },
                    fmt_bytes(r.assets_bytes as f64),
                    if r.source == "bridge" { "the studio build" } else { "Editor.log" }
                )));
                let max = r.categories.values().copied().max().unwrap_or(1).max(1);
                let mut cats: Vec<(&String, &u64)> = r.categories.iter().filter(|(_, b)| **b > 0).collect();
                cats.sort_by(|a, b| b.1.cmp(a.1));
                for (c, b) in cats {
                    col = col.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().w(px(110.)).text_xs().text_color(rgb(TEXT)).child(c.clone()))
                            .child(div().flex_1().child(bar(*b as f64 / max as f64, ACCENT)))
                            .child(div().w(px(72.)).text_xs().font_family(MONO).text_color(rgb(TEXT)).child(fmt_bytes(*b as f64))),
                    );
                }
                for a in r.assets.iter().take(12) {
                    col = col.child(
                        div()
                            .flex()
                            .gap_1()
                            .child(div().w(px(72.)).text_xs().font_family(MONO).text_color(rgb(TEXT)).child(fmt_bytes(a.bytes as f64)))
                            .child(div().flex_1().min_w_0().truncate().text_xs().font_family(MONO).text_color(rgb(MUTED)).child(a.path.clone())),
                    );
                }
                if let Some(d) = &delta {
                    let color = if d.assets_delta > 0 { WARN } else { OK };
                    col = col.child(div().text_xs().text_color(rgb(color)).child(format!(
                        "vs previous {} build: total {}, user assets {}{}",
                        r.target,
                        signed(d.total_delta),
                        signed(d.assets_delta),
                        d.categories.iter().take(3).map(|(c, v)| format!(" · {c} {}", signed(*v))).collect::<String>()
                    )));
                    for (p, before, after) in d.grown.iter().take(5) {
                        col = col.child(div().text_xs().font_family(MONO).text_color(rgb(WARN)).child(format!("▲ {} → {}  {p}", fmt_bytes(*before as f64), fmt_bytes(*after as f64))));
                    }
                    for a in d.added.iter().take(5) {
                        col = col.child(div().text_xs().font_family(MONO).text_color(rgb(WARN)).child(format!("+ {}  {}", fmt_bytes(a.bytes as f64), a.path)));
                    }
                    for a in d.removed.iter().take(3) {
                        col = col.child(div().text_xs().font_family(MONO).text_color(rgb(OK)).child(format!("− {}  {}", fmt_bytes(a.bytes as f64), a.path)));
                    }
                }
            }
        }
        if addr.installed {
            col = col.child(section(format!("ADDRESSABLES ({} groups)", addr.groups.len())));
            if addr.bundle_dirs.is_empty() {
                col = col.child(div().text_xs().text_color(rgb(MUTED)).child("No built bundles yet (Addressables → Build → New Build)."));
            }
            for g in &addr.groups {
                col = col.child(div().flex().gap_2().child(div().flex_1().text_xs().text_color(rgb(TEXT)).child(format!("{} ({} entries, {} bundle(s))", g.name, g.entries, g.bundles.len()))).child(div().text_xs().font_family(MONO).text_color(rgb(TEXT)).child(fmt_bytes(g.bytes as f64))));
            }
            if !addr.other_bundles.is_empty() {
                let b: u64 = addr.other_bundles.iter().map(|(_, b)| b).sum();
                col = col.child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} other bundle(s) (built-in shaders, scripts, custom names): {}", addr.other_bundles.len(), fmt_bytes(b as f64))));
            }
        }

        // ---- import audit
        col = col.child(section("IMPORT SETTINGS AUDIT"));
        let mut row = div().flex().flex_wrap().gap_1().items_center();
        for (i, p) in Platform::ALL.into_iter().enumerate() {
            let on = ui.platform == p;
            row = row.child(button(SharedString::from(format!("sz-p{i}")), p.label(), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.size_ui.platform = p;
                this.size_ui.findings = None;
                this.size_ui.audited = None;
                cx.notify();
            })));
        }
        row = row.child(primary("sz-audit", ui.busy.unwrap_or("Audit (Unity open)"), ACCENT).on_click(cx.listener(|this, _, _, cx| this.size_run_audit(cx))));
        if journal > 0 {
            row = row.child(button("sz-undo", format!("Undo last fix ({journal} in history)"), WARN).on_click(cx.listener(|this, _, _, cx| this.size_undo(cx))));
        }
        col = col.child(row);
        if let Some(e) = &ui.error {
            col = col.child(div().text_xs().text_color(rgb(ERR)).child(e.clone()));
        }
        if let Some(a) = &ui.audited {
            col = col.child(div().text_xs().text_color(rgb(MUTED)).child(a.clone()));
        }
        if let Some((label, fixes)) = ui.confirm.clone() {
            let platform = ui.platform.unity_name().to_owned();
            col = col.child(
                div()
                    .flex()
                    .gap_1()
                    .items_center()
                    .p_1()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(WARN))
                    .child(div().flex_1().text_xs().text_color(rgb(TEXT)).child(format!("{label} — {} asset(s) on {}. Previous values are kept for Undo.", fixes.len(), ui.platform.label())))
                    .child(primary("sz-ok", "Apply", WARN).on_click(cx.listener(move |this, _, _, cx| this.size_apply(fixes.clone(), platform.clone(), true, cx))))
                    .child(button("sz-no", "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.size_ui.confirm = None;
                        cx.notify();
                    }))),
            );
        }
        if let Some(f) = ui.findings.clone() {
            let mut by_rule: BTreeMap<&str, Vec<&SizeFinding>> = BTreeMap::new();
            for x in f.iter() {
                by_rule.entry(x.rule.as_str()).or_default().push(x);
            }
            let mut groups: Vec<(&str, Vec<&SizeFinding>)> = by_rule.into_iter().collect();
            groups.sort_by_key(|(_, v)| std::cmp::Reverse(v.iter().filter_map(|x| x.saving_bytes).sum::<u64>()));
            for (gi, (rule, items)) in groups.into_iter().enumerate() {
                let saving: u64 = items.iter().filter_map(|x| x.saving_bytes).sum();
                let desc = size_audit::RULES.iter().find(|r| r.0 == rule).map(|r| r.1).unwrap_or("");
                let fixes = size_audit::merge_fixes(items.iter().copied());
                let label = format!("Fix all: {rule}");
                col = col.child(
                    div()
                        .flex()
                        .gap_1()
                        .items_center()
                        .pt_1()
                        .child(chip(format!("{} × {rule}", items.len()), super::code_health::severity_color(items[0].severity)))
                        .child(div().flex_1().text_xs().text_color(rgb(MUTED)).child(format!("{desc}{}", if saving > 0 { format!(" · ~{}", fmt_bytes(saving as f64)) } else { String::new() })))
                        .when(!fixes.is_empty(), |d| {
                            d.child(button(SharedString::from(format!("sz-all{gi}")), format!("Fix all ({})", fixes.len()), ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                                this.size_ui.confirm = Some((label.clone(), fixes.clone()));
                                cx.notify();
                            })))
                        }),
                );
                for (ii, x) in items.iter().take(6).enumerate() {
                    let fix = x.fix.clone();
                    let lod_path = x.lod.then(|| x.path.clone());
                    let one = format!("Fix {}", x.path.rsplit('/').next().unwrap_or(&x.path));
                    col = col.child(
                        div()
                            .flex()
                            .gap_1()
                            .items_center()
                            .pl_2()
                            .child(div().flex_1().min_w_0().flex().flex_col().child(div().truncate().text_xs().font_family(MONO).text_color(rgb(TEXT)).child(x.path.clone())).child(div().text_xs().text_color(rgb(MUTED)).child(x.message.clone())))
                            .when_some(x.saving_bytes, |d, s| d.child(div().text_xs().font_family(MONO).text_color(rgb(OK)).child(format!("−{}", fmt_bytes(s as f64)))))
                            .when_some(fix, |d, fix| {
                                d.child(button(SharedString::from(format!("sz-f{gi}-{ii}")), "Fix", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                                    this.size_ui.confirm = Some((one.clone(), vec![fix.clone()]));
                                    cx.notify();
                                })))
                            })
                            .when_some(lod_path, |d, p| {
                                d.child(button(SharedString::from(format!("sz-l{gi}-{ii}")), "Generate LODs", ACCENT).on_click(cx.listener(move |this, _, _, cx| this.size_lods(p.clone(), cx))))
                            }),
                    );
                }
                if items.len() > 6 {
                    col = col.child(div().pl_2().text_xs().text_color(rgb(MUTED)).child(format!("… {} more (Fix all covers them)", items.len() - 6)));
                }
            }
        }
        col
    }
}
