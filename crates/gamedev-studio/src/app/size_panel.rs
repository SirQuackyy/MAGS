//! Performance → Size: player build breakdown (category bars, largest assets, delta vs the
//! previous build of the same target, Addressables groups) and the per-platform import-settings
//! audit with confirmed one-click fixes, "Undo last fix" and auto-LOD for `.glb` models.
//!
//! The audit and fixes talk to an Editor that already has the project open (never batch mode).

use super::desk::Sections;
use super::workspace::draft_owner::Owner;
use super::StudioApp;
use crate::widgets::{button, chip, primary, section, theme::*};
use anyhow::{bail, Context as _, Result};
use gpui::{div, prelude::*, px, relative, rgb, Context, SharedString};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use studio_core::editor_session::EditorSession;
use studio_core::engine::Studio;
use studio_core::events::Level;
use studio_core::perf::fmt_bytes;
use studio_core::size_audit::addressables::{self, AddrReport};
use studio_core::size_audit::build_report::{self, BuildSizeReport, SizeDelta};
use studio_core::size_audit::lod::{self, LodPlan, LodReview};
use studio_core::size_audit::{self, ImportData, ImportFix, JournalEntry, Platform, SizeFinding};
use studio_core::unity::{CallOptions, UnityBridge};

struct BuildView {
    latest: Option<BuildSizeReport>,
    previous: Option<BuildSizeReport>,
    delta: Option<SizeDelta>,
    addressables: AddrReport,
    journal: usize,
}

fn build_asset_path(path: &str) -> Option<PathBuf> {
    let path = Path::new(path);
    (path.starts_with("Assets")
        && path.components().count() > 1
        && path.components().all(|component| matches!(component, Component::Normal(_))))
        .then(|| path.to_owned())
}

pub(super) struct SizeUi {
    platform: Platform,
    findings: Option<Arc<Vec<SizeFinding>>>,
    audited: Option<String>,
    error: Option<String>,
    confirm: Option<Arc<ImportReview>>,
    lod_review: Option<Arc<LodReview>>,
    lod_result: Option<(String, Vec<PathBuf>)>,
    build: Option<(Instant, Arc<BuildView>)>,
    owner: Owner<Studio>,
    activation: Arc<()>,
    in_flight: BTreeMap<PathBuf, &'static str>,
}

impl Default for SizeUi {
    fn default() -> Self {
        Self {
            platform: Platform::Standalone,
            findings: None,
            audited: None,
            error: None,
            confirm: None,
            lod_review: None,
            lod_result: None,
            build: None,
            owner: Owner::default(),
            activation: Arc::default(),
            in_flight: BTreeMap::new(),
        }
    }
}

struct ImportReview {
    label: String,
    platform: String,
    fixes: Vec<ImportFix>,
    undo: Option<JournalEntry>,
}

impl SizeUi {
    pub(super) fn retire(&mut self) {
        *self = Self {
            platform: self.platform,
            in_flight: std::mem::take(&mut self.in_flight),
            ..Self::default()
        };
    }

    fn select_platform(&mut self, platform: Platform) {
        if self.platform == platform {
            return;
        }
        self.platform = platform;
        self.findings = None;
        self.audited = None;
        self.confirm = None;
        self.lod_review = None;
        self.lod_result = None;
        self.error = None;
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

async fn apply(project: PathBuf, review: Arc<ImportReview>) -> Result<(usize, Vec<String>)> {
    let session = EditorSession::attach(&project).await?;
    if !session.supports("import_fix") {
        bail!("Update AgentBridge to change import settings from MAGS.");
    }
    session.reconcile_pending_writes()?;
    if let Some(entry) = &review.undo {
        if size_audit::journal_entries(&project).last() != Some(entry) {
            bail!("import fix history changed; review the newest entry again");
        }
    }
    let r = session.request("import_fix", json!({"platform": review.platform, "fixes": review.fixes})).await?;
    let items = r["applied"].as_array().context("Unity did not return an import fix receipt")?;
    let errors: Vec<String> = r["errors"].as_array().context("Unity did not return import fix errors")?
        .iter().map(|e| format!("{}: {}", e["path"].as_str().unwrap_or("?"), e["error"].as_str().unwrap_or(""))).collect();
    if let Some(entry) = &review.undo {
        if !errors.is_empty() || !restored_all(items, &review.fixes) {
            bail!("Unity reported {} of {} restores; kept the recovery entry. {}", items.len(), review.fixes.len(), errors.join("; "));
        }
        if !size_audit::journal_pop_if_latest(&project, entry)? {
            bail!("Unity restored {} assets while import fix history changed. The recovery entry was kept.", items.len());
        }
    } else if !items.is_empty() {
        let entry = JournalEntry {
            ts_ms: studio_core::db::now_ms(),
            platform: review.platform.clone(),
            items: items.clone(),
        };
        size_audit::journal_append(&project, &entry).map_err(|error| {
            anyhow::anyhow!("Unity updated {} assets but the Undo history could not be recorded: {error:#}", items.len())
        })?;
    }
    Ok((items.len(), errors))
}

fn restored_all(items: &[Value], fixes: &[ImportFix]) -> bool {
    items.len() == fixes.len() && items.iter().zip(fixes).all(|(item, fix)| {
        item["path"].as_str() == Some(fix.path.as_str())
            && item["kind"].as_str() == Some(fix.kind.as_str())
            && item["applied"].as_object() == Some(&fix.settings)
    })
}

async fn make_lods(project: PathBuf, editor: Option<PathBuf>, rel: String, mode: String) -> Result<String> {
    let written = lod::generate_gltf_lods(&project, &rel, &mode).await?;
    let bridge = UnityBridge::new(&project, editor);
    if !bridge.is_online() {
        return Ok(format!("Wrote {}. Open Unity and assemble these levels into an LODGroup prefab.", written.join(", ")));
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

async fn publish_lods(project: PathBuf, review: Arc<LodReview>) -> Result<(String, Vec<PathBuf>)> {
    let session = EditorSession::attach(&project).await?;
    if !session.supports("lod_group_create_reviewed") {
        bail!("Update AgentBridge to apply reviewed LODs from MAGS.");
    }
    session.reconcile_pending_writes()?;
    if session.validate()?.is_playing {
        bail!("Stop Play Mode before applying reviewed LODs.");
    }
    review.publish_variants()?;
    let names: Vec<_> = review.targets().map(|(path, _)| path).collect();
    let hashes: Vec<_> = review.targets().map(|(_, hash)| hash).collect();
    let result = session.request("lod_group_create_reviewed", json!({
        "lods": names, "output": review.prefab, "heights": lod::HEIGHTS, "sha256": hashes,
    })).await.with_context(|| format!(
        "Variant files were published. Check {} and the Unity command receipt before trying again",
        review.prefab
    ))?;
    let levels = result["lods"].as_array().filter(|levels|
        levels.len() == names.len() && levels.iter().zip(lod::HEIGHTS).all(|(level, height)|
            level["renderers"].as_u64().is_some_and(|count| count > 0)
                && level["height"].as_f64().is_some_and(|actual| (actual - height).abs() < 0.0001)
        )
    );
    if result["prefab"] != review.prefab || levels.is_none() {
        bail!("Prefab receipt could not be verified. Check {} in Unity before trying again.", review.prefab);
    }
    let paths = names.into_iter().chain([review.prefab.as_str()]).map(PathBuf::from).collect();
    Ok((format!("Created {} · LOD0, LOD1 and LOD2", review.prefab), paths))
}

fn bar(frac: f64, color: u32) -> gpui::Div {
    div().h(px(6.)).w_full().rounded_sm().bg(rgb(PANEL)).child(div().h_full().rounded_sm().w(relative(frac.clamp(0.0, 1.0) as f32)).bg(rgb(color)))
}

fn signed(d: i64) -> String {
    if d >= 0 { format!("+{}", fmt_bytes(d as f64)) } else { format!("−{}", fmt_bytes((-d) as f64)) }
}

impl StudioApp {
    fn size_build_view(&mut self) -> Option<Arc<BuildView>> {
        let studio = self.size_owner()?;
        if let Some((at, view)) = &self.size_ui.build {
            if at.elapsed() < Duration::from_secs(5) {
                return Some(view.clone());
            }
        }
        let root = &studio.paths.root;
        // The user's global Unity Editor.log can describe another project.
        let mut reports = build_report::load_reports(root, None);
        let latest = reports.pop();
        let previous = latest.as_ref().and_then(|report| {
            reports.into_iter().rev().find(|earlier| earlier.target == report.target)
        });
        let delta = previous.as_ref().zip(latest.as_ref()).map(|(before, after)| {
            build_report::delta(before, after, 8)
        });
        let view = Arc::new(BuildView {
            latest,
            previous,
            delta,
            addressables: addressables::report(root, None),
            journal: size_audit::journal_entries(root).len(),
        });
        self.size_ui.build = Some((Instant::now(), view.clone()));
        Some(view)
    }

    fn size_asset_row(
        &self,
        view: &Arc<BuildView>,
        id: (&'static str, usize),
        path: &str,
        value: String,
        color: u32,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let source = view.clone();
        let preview = self.editor_visible().then(|| build_asset_path(path)).flatten();
        div().flex().items_center().flex_wrap().gap_2()
            .child(div().text_xs().font_family(MONO).text_color(rgb(color)).child(value))
            .child(div().flex_1().min_w_0().text_xs().font_family(MONO).text_color(rgb(TEXT)).child(path.to_owned()))
            .when_some(preview, |row, path| {
                row.child(button(id, "Preview source", ACCENT).on_click(cx.listener(move |app, _, _, cx| {
                    if !app.size_ui.build.as_ref().is_some_and(|(_, current)| Arc::ptr_eq(current, &source)) {
                        return;
                    }
                    let Some(studio) = app.size_owner() else { return };
                    if app.output_root().as_ref() == Some(&studio.paths.root) {
                        app.inspect_tool_files_at(vec![path.clone()], Some(0), "Current project source", cx);
                    }
                })))
            })
    }

    fn size_owner(&self) -> Option<Arc<Studio>> {
        let current = self.backend.studio()?;
        self.size_ui.owner.owns(Some(&current)).then_some(current)
    }

    fn size_busy(&self, studio: &Studio) -> Option<&'static str> {
        self.size_ui.in_flight.get(&studio.paths.root).copied()
    }

    fn size_spawn<T: Send + 'static>(
        &mut self,
        studio: &Studio,
        busy: &'static str,
        work: impl std::future::Future<Output = Result<T>> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.size_busy(studio).is_some() {
            return;
        }
        let root = studio.paths.root.clone();
        let activation = self.size_ui.activation.clone();
        self.size_ui.in_flight.insert(root.clone(), busy);
        self.size_ui.error = None;
        self.size_ui.confirm = None;
        let worker = self.backend.rt.spawn(work);
        cx.spawn(async move |this, cx| {
            let result = worker.await.map_err(|e| anyhow::anyhow!("worker failed: {e}")).and_then(|r| r);
            let _ = this.update(cx, |app, cx| {
                app.size_ui.in_flight.remove(&root);
                if Arc::ptr_eq(&activation, &app.size_ui.activation) && app.size_owner().is_some() {
                    match result {
                        Ok(value) => done(app, value, cx),
                        Err(error) => app.size_ui.error = Some(format!("{error:#}")),
                    }
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn size_run_audit(&mut self, cx: &mut Context<Self>) {
        let Some(studio) = self.size_owner() else { return };
        if self.size_busy(&studio).is_some() {
            return;
        }
        self.size_ui.findings = None;
        self.size_ui.audited = None;
        self.size_clear_lod_review(cx);
        let platform = self.size_ui.platform;
        let work = audit(studio.paths.root.clone(), studio.config().unity.editor_path.clone(), platform);
        self.size_spawn(&studio, "Auditing import settings…", work, move |app, (data, findings), _| {
            let saving: u64 = findings.iter().filter_map(|f| f.saving_bytes).sum();
            app.size_ui.audited = Some(format!(
                "{} textures, {} audio clips, {} models audited for {}{} · {} finding(s), ~{} to save",
                data.textures.len(), data.audio.len(), data.models.len(), platform.label(),
                if data.truncated { " (truncated)" } else { "" }, findings.len(), fmt_bytes(saving as f64)
            ));
            app.size_ui.findings = Some(Arc::new(findings));
        }, cx);
    }

    fn size_clear_lod_review(&mut self, cx: &mut Context<Self>) {
        if let Some(review) = self.size_ui.lod_review.take() {
            self.dismiss_saved_capture(&review.previews(), cx);
        }
    }

    fn size_review_fixes(&mut self, findings: &Arc<Vec<SizeFinding>>, label: String, fixes: Vec<ImportFix>, cx: &mut Context<Self>) -> bool {
        let Some(studio) = self.size_owner() else { return false };
        if self.size_busy(&studio).is_some()
            || !self.size_ui.findings.as_ref().is_some_and(|current| Arc::ptr_eq(current, findings))
        {
            return false;
        }
        self.size_ui.confirm = Some(Arc::new(ImportReview {
            label, platform: self.size_ui.platform.unity_name().to_owned(), fixes, undo: None,
        }));
        self.size_clear_lod_review(cx);
        cx.notify();
        true
    }

    fn size_undo(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(studio) = self.size_owner() else { return false };
        if self.size_busy(&studio).is_some() {
            return false;
        }
        let Some(entry) = size_audit::journal_entries(&studio.paths.root).pop() else { return false };
        let fixes = entry.undo_fixes();
        if fixes.is_empty() || fixes.len() != entry.items.len() {
            self.size_ui.error = Some("The newest recovery entry is incomplete and was kept.".into());
        } else {
            self.size_ui.lod_review = None;
            self.size_ui.confirm = Some(Arc::new(ImportReview {
                label: "Restore previous import settings".into(),
                platform: entry.platform.clone(),
                fixes,
                undo: Some(entry),
            }));
        }
        cx.notify();
        true
    }

    fn size_confirm(&mut self, review: Arc<ImportReview>, cx: &mut Context<Self>) {
        let Some(studio) = self.size_owner() else { return };
        if self.size_busy(&studio).is_some()
            || !self.size_ui.confirm.as_ref().is_some_and(|current| Arc::ptr_eq(current, &review))
        {
            return;
        }
        self.size_ui.findings = None;
        self.size_ui.audited = None;
        let undo = review.undo.is_some();
        let work = apply(studio.paths.root.clone(), review);
        self.size_spawn(&studio, if undo { "Restoring import settings…" } else { "Applying import settings…" }, work, move |app, (count, errors), cx| {
            let message = format!("{} {count} asset(s)", if undo { "Restored import settings for" } else { "Updated import settings for" });
            app.backend.log(if errors.is_empty() { Level::Info } else { Level::Warn }, "size", message);
            app.size_ui.build = None;
            if errors.is_empty() {
                app.size_run_audit(cx);
            } else {
                app.size_ui.error = Some(format!("Updated {count} asset(s); {} failed. {}", errors.len(), errors.join("; ")));
            }
        }, cx);
    }

    fn size_lods(&mut self, findings: &Arc<Vec<SizeFinding>>, rel: String, cx: &mut Context<Self>) -> bool {
        let Some(studio) = self.size_owner() else { return false };
        if self.size_busy(&studio).is_some()
            || !self.size_ui.findings.as_ref().is_some_and(|current| Arc::ptr_eq(current, findings))
        {
            return false;
        }
        let caps = studio_core::capabilities::ProjectCapabilities::load(&studio.paths.root).unwrap_or_default();
        let plan = lod::plan(&rel, caps.is_enabled("meshoptimizer"), studio_core::capabilities::gltfpack_exe().is_some());
        match plan {
            LodPlan::Gltfpack { .. } => {}
            LodPlan::Blender { hint } | LodPlan::Unsupported { reason: hint } => {
                self.size_ui.error = Some(hint);
                cx.notify();
                return true;
            }
        }
        let mode = caps.settings("meshoptimizer").str_opt("compression_mode").unwrap_or("cc").to_owned();
        self.size_ui.lod_review = None;
        self.size_ui.lod_result = None;
        let project = studio.paths.root.clone();
        if self.editor_visible() {
            self.size_spawn(&studio, "Preparing LOD review…", async move {
                LodReview::prepare(&project, rel, &mode).await
            }, |app, review, _| app.size_ui.lod_review = Some(Arc::new(review)), cx);
        } else {
            let work = make_lods(project, studio.config().unity.editor_path.clone(), rel, mode);
            self.size_spawn(&studio, "Generating LODs…", work, |app, message, _| {
                app.backend.log(Level::Info, "size", message);
            }, cx);
        }
        true
    }

    fn size_publish_lods(&mut self, review: Arc<LodReview>, cx: &mut Context<Self>) {
        let Some(studio) = self.size_owner() else { return };
        if self.size_busy(&studio).is_some()
            || !self.size_ui.lod_review.as_ref().is_some_and(|r| Arc::ptr_eq(r, &review))
        {
            return;
        }
        self.size_ui.findings = None;
        self.size_ui.audited = None;
        let work = publish_lods(studio.paths.root.clone(), review);
        self.size_spawn(&studio, "Applying reviewed LODs…", work, |app, done, cx| {
            app.size_clear_lod_review(cx);
            app.size_ui.lod_result = Some(done);
            app.size_ui.build = None;
            app.size_run_audit(cx);
        }, cx);
    }

    pub(super) fn size_panel(&mut self, sections: &Sections, cx: &mut Context<Self>) -> impl IntoElement {
        let studio = self.backend.studio();
        if !self.size_ui.owner.owns(studio.as_ref()) {
            self.size_ui.retire();
            self.size_ui.owner.bind(studio.as_ref());
        }
        let busy = studio.as_ref().and_then(|studio| self.size_busy(studio));
        let Some(view) = self.size_build_view() else { return div() };
        let BuildView { latest, previous, delta, addressables: addr, journal } = view.as_ref();
        let ui = &self.size_ui;
        let mut col = sections.panel("Size analysis");
        match latest {
            None => col = col.child(div().text_xs().text_color(rgb(MUTED))
                .child("No size report for this project. Build from Studio to record per-asset sizes.")),
            Some(r) => {
                col = col.child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                    "{} · {} · {} · {} total · {} packed assets",
                    r.target,
                    super::perf::when(r.ts_ms),
                    if r.result.is_empty() { "Result unavailable" } else { &r.result },
                    if r.total_bytes > 0 { fmt_bytes(r.total_bytes as f64) } else { "size unavailable".into() },
                    fmt_bytes(r.assets_bytes as f64)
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
                if !r.assets.is_empty() {
                    col = col.child(div().text_xs().text_color(rgb(MUTED))
                        .child("Largest packed assets · previews show the current project file."));
                }
                for (i, asset) in r.assets.iter().take(12).enumerate() {
                    col = col.child(self.size_asset_row(&view, ("size-asset", i), &asset.path,
                        fmt_bytes(asset.bytes as f64), MUTED, cx));
                }
                if let Some((before, change)) = previous.as_ref().zip(delta.as_ref()) {
                    let color = if change.assets_delta > 0 { WARN } else { OK };
                    col = col.child(div().text_xs().text_color(rgb(color)).child(format!(
                        "vs {} build from {} · total {} · packed assets {}{}",
                        before.target, super::perf::when(before.ts_ms),
                        signed(change.total_delta), signed(change.assets_delta),
                        change.categories.iter().take(3).map(|(c, v)| format!(" · {c} {}", signed(*v))).collect::<String>()
                    )));
                    for (i, (path, old, new)) in change.grown.iter().take(5).enumerate() {
                        col = col.child(self.size_asset_row(&view, ("size-grown", i), path,
                            format!("{} → {} · {}", fmt_bytes(*old as f64), fmt_bytes(*new as f64), signed((*new - *old) as i64)), WARN, cx));
                    }
                    for (i, asset) in change.added.iter().take(5).enumerate() {
                        col = col.child(self.size_asset_row(&view, ("size-added", i), &asset.path,
                            format!("Added · {}", fmt_bytes(asset.bytes as f64)), WARN, cx));
                    }
                    for asset in change.removed.iter().take(3) {
                        col = col.child(div().text_xs().font_family(MONO).text_color(rgb(OK))
                            .child(format!("Removed · {} · {}", fmt_bytes(asset.bytes as f64), asset.path)));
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

        let report = col;
        col = sections.panel("Import audit");
        let audit_anchor = sections.anchor("Import audit").expect("import audit heading");

        let mut row = div().flex().flex_wrap().gap_1().items_center();
        for (i, p) in Platform::ALL.into_iter().enumerate() {
            let on = ui.platform == p;
            row = row.child(button(SharedString::from(format!("sz-p{i}")), p.label(), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                if this.size_owner().is_some_and(|studio| this.size_busy(&studio).is_none()) {
                    if this.size_ui.platform != p {
                        this.size_clear_lod_review(cx);
                    }
                    this.size_ui.select_platform(p);
                    cx.notify();
                }
            })));
        }
        row = row.child(primary("sz-audit", busy.unwrap_or("Audit (Unity open)"), ACCENT).on_click(cx.listener(|this, _, _, cx| this.size_run_audit(cx))));
        if *journal > 0 {
            let anchor = audit_anchor.clone();
            row = row.child(button("sz-undo", format!("Undo last fix ({journal} in history)"), WARN)
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.size_undo(cx) {
                        anchor.scroll_to(window, cx);
                    }
                })));
        }
        col = col.child(row);
        if let Some(e) = &ui.error {
            col = col.child(div().text_xs().text_color(rgb(ERR)).child(e.clone()));
        }
        if let Some(a) = &ui.audited {
            col = col.child(div().text_xs().text_color(rgb(MUTED)).child(a.clone()));
        }
        if let Some(review) = ui.lod_review.as_ref().filter(|_| busy.is_none()).cloned() {
            let mut card = div().flex().flex_col().gap_1().p_2().rounded_md().border_1().border_color(rgb(ACCENT))
                .child(div().text_sm().text_color(rgb(TEXT)).child("Review simplified meshes"))
                .child(div().text_xs().text_color(rgb(MUTED)).child(
                    "Geometry Preview opens beside Scene. Unity creates the prefab only after Apply.",
                ));
            let preview = review.clone();
            let cancel = review.clone();
            let apply = review.clone();
            let actions = div().flex().flex_wrap().gap_1()
                .child(button("sz-lod-preview", "Geometry Preview", ACCENT).on_click(cx.listener(move |app, _, _, cx| {
                    let Some(studio) = app.size_owner() else { return };
                    if app.output_root().as_ref() == Some(&studio.paths.root)
                        && app.size_ui.lod_review.as_ref().is_some_and(|r| Arc::ptr_eq(r, &preview))
                        && app.size_busy(&studio).is_none()
                    {
                        app.inspect_saved_capture(preview.previews(), "LOD geometry · Unity lighting and materials may differ", cx);
                    }
                })))
                .child(primary("sz-lod-apply", "Apply in Unity", WARN).on_click(cx.listener(move |app, _, _, cx| {
                    app.size_publish_lods(apply.clone(), cx);
                })))
                .child(button("sz-lod-cancel", "Cancel", MUTED).on_click(cx.listener(move |app, _, _, cx| {
                    if app.size_owner().is_some()
                        && app.size_ui.lod_review.as_ref().is_some_and(|r| Arc::ptr_eq(r, &cancel)) {
                        app.size_clear_lod_review(cx);
                        cx.notify();
                    }
                })));
            card = card.child(actions);
            for (level, ((path, _), height)) in review.targets().zip(lod::HEIGHTS).enumerate() {
                card = card.child(div().text_xs().font_family(MONO).text_color(rgb(TEXT))
                    .child(format!("LOD{level} · {:.0}% screen height · {path}", height * 100.0)));
            }
            col = col.child(card);
        }
        if let Some((message, files)) = &ui.lod_result {
            col = col.child(div().flex().flex_wrap().gap_2().items_center()
                .child(div().text_xs().text_color(rgb(OK)).child(message.clone()))
                .when(self.editor_visible(), |row| row.child(
                    button("sz-lod-result", "Inspect created files", ACCENT)
                        .on_click(cx.listener(self.tool_result_click(files.clone(), "Created LOD files"))),
                )));
        }
        if let Some(review) = ui.confirm.clone() {
            let restoring = review.undo.is_some();
            let mut preview = div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_md()
                .border_1()
                .border_color(rgb(WARN))
                .child(div().text_sm().text_color(rgb(TEXT)).child(review.label.clone()))
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                    "{} asset(s) · {} · {}", review.fixes.len(), review.platform,
                    if restoring { "restore values from the last fix" } else { "record previous settings for Undo" }
                )));
            for fix in review.fixes.iter().take(8) {
                let settings = fix.settings.iter().map(|(key, value)| format!("{key} = {value}")).collect::<Vec<_>>().join(" · ");
                preview = preview.child(div().text_xs().font_family(MONO).text_color(rgb(TEXT)).child(fix.path.clone()))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(settings));
            }
            if review.fixes.len() > 8 {
                preview = preview.child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} more assets in this reviewed batch", review.fixes.len() - 8)));
            }
            let cancel = review.clone();
            col = col.child(preview.child(
                div().flex().gap_1()
                    .child(primary("sz-ok", if restoring { "Restore in Unity" } else { "Apply in Unity" }, WARN)
                        .on_click(cx.listener(move |this, _, _, cx| this.size_confirm(review.clone(), cx))))
                    .child(button("sz-no", "Cancel", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                        if this.size_ui.confirm.as_ref().is_some_and(|current| Arc::ptr_eq(current, &cancel)) {
                            this.size_ui.confirm = None;
                            cx.notify();
                        }
                    }))),
            ));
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
                let batch_source = f.clone();
                let batch_anchor = audit_anchor.clone();
                col = col.child(
                    div()
                        .flex()
                        .gap_1()
                        .items_center()
                        .pt_1()
                        .child(chip(format!("{} × {rule}", items.len()), super::code_health::severity_color(items[0].severity)))
                        .child(div().flex_1().text_xs().text_color(rgb(MUTED)).child(format!("{desc}{}", if saving > 0 { format!(" · ~{}", fmt_bytes(saving as f64)) } else { String::new() })))
                        .when(!fixes.is_empty(), |d| {
                            d.child(button(SharedString::from(format!("sz-all{gi}")), format!("Fix all ({})", fixes.len()), ACCENT).on_click(cx.listener(move |this, _, window, cx| {
                                if this.size_review_fixes(&batch_source, label.clone(), fixes.clone(), cx) {
                                    batch_anchor.scroll_to(window, cx);
                                }
                            })))
                        }),
                );
                for (ii, x) in items.iter().take(6).enumerate() {
                    let fix = x.fix.clone();
                    let fix_source = f.clone();
                    let fix_anchor = audit_anchor.clone();
                    let lod_source = f.clone();
                    let lod_path = x.lod.then(|| x.path.clone());
                    let lod_anchor = audit_anchor.clone();
                    let lod_title = if self.editor_visible() { "Review LODs" } else { "Generate LODs" };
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
                                d.child(button(SharedString::from(format!("sz-f{gi}-{ii}")), "Fix", ACCENT).on_click(cx.listener(move |this, _, window, cx| {
                                    if this.size_review_fixes(&fix_source, one.clone(), vec![fix.clone()], cx) {
                                        fix_anchor.scroll_to(window, cx);
                                    }
                                })))
                            })
                            .when_some(lod_path, |d, p| {
                                d.child(button(SharedString::from(format!("sz-l{gi}-{ii}")), lod_title, ACCENT)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if this.size_lods(&lod_source, p.clone(), cx) {
                                            lod_anchor.scroll_to(window, cx);
                                        }
                                    })))
                            }),
                    );
                }
                if items.len() > 6 {
                    col = col.child(div().pl_2().text_xs().text_color(rgb(MUTED)).child(format!("… {} more (Fix all covers them)", items.len() - 6)));
                }
            }
        }
        div().flex().flex_col().gap_3().child(report).child(col)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texture_fix() -> ImportFix {
        ImportFix {
            path: "Assets/Harbor/Beacon.png".into(),
            kind: "texture".into(),
            settings: json!({"maxSize": 1024}).as_object().unwrap().clone(),
        }
    }

    #[test]
    fn changing_platform_and_project_retire_reviews_but_preserve_worker_ownership() {
        let review = Arc::new(ImportReview {
            label: "Beacon".into(),
            platform: Platform::Standalone.unity_name().into(),
            fixes: vec![texture_fix()],
            undo: None,
        });
        let root = PathBuf::from("harbor");
        let mut ui = SizeUi { confirm: Some(review.clone()), ..SizeUi::default() };
        ui.select_platform(Platform::Android);
        assert!(ui.confirm.is_none());
        ui.in_flight.insert(root.clone(), "Auditing");
        ui.confirm = Some(review);
        let previous = ui.activation.clone();
        ui.retire();
        assert!(ui.confirm.is_none());
        assert!(!Arc::ptr_eq(&previous, &ui.activation));
        assert_eq!(ui.in_flight.get(&root), Some(&"Auditing"));
    }

    #[test]
    fn build_size_preview_only_accepts_project_asset_paths() {
        assert_eq!(build_asset_path("Assets/Harbor/Beacon.png"), Some(PathBuf::from("Assets/Harbor/Beacon.png")));
        for path in ["Assets", "Packages/com.example/Beacon.png", "Assets/../Secrets", "/Assets/Beacon.png"] {
            assert_eq!(build_asset_path(path), None);
        }
    }

    #[test]
    fn recovery_requires_receipts_for_the_exact_assets_and_values() {
        let fixes = [texture_fix()];
        let target = &fixes[0];
        let mut receipt = json!({"path": target.path, "kind": target.kind, "applied": target.settings});
        assert!(restored_all(&[receipt.clone()], &fixes));
        assert!(!restored_all(&[], &fixes));
        receipt["applied"]["maxSize"] = json!(512);
        assert!(!restored_all(&[receipt], &fixes));
    }
}
