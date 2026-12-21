//! Upgrades tab: the Unity upgrade assistant (pick a newer installed Editor, or install one via
//! Hub/CLI after confirming), the dependency update bot (Check now / weekly, safe vs major,
//! changelog links, queue on the backlog or run now) and the studio's own pins (report only,
//! with a PR-ready patch for gltfpack). Every run works in a worktree; you Review and Apply.

use super::{editor::PreviewScope, StudioApp};
use crate::backend::deps::{self as bd, DepsUi};
use crate::widgets::{button, chip, primary, section, theme::*, TextInput};
use gpui::{div, prelude::*, rgb, Context, Div, Entity, SharedString};
use std::collections::BTreeSet;
use std::sync::{Arc, Weak};
use std::time::Instant;
use studio_core::deps_update::{BumpKind, DependencyUpdate, DepsCheck, MaintenanceSettings, PinStatus};
use studio_core::engine::upgrade::DepsRun;
use studio_core::engine::Studio;
use studio_core::upgrade::{self as up, UpgradeReport};

struct Snapshot {
    project_version: Option<String>,
    reports: Vec<UpgradeReport>,
    running: BTreeSet<String>,
    merged: BTreeSet<String>,
    runs: Vec<DepsRun>,
    check: Option<DepsCheck>,
    settings: MaintenanceSettings,
}

pub struct UpgradesUi {
    version: Entity<TextInput>,
    selected: BTreeSet<String>,
    show_skipped: bool,
    owner: Weak<Studio>,
    cache: Option<(Instant, Snapshot)>,
    dock_report: Option<String>,
    dock_update: Option<String>,
}

impl UpgradesUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        Self {
            version: cx.new(|cx| TextInput::new(cx, "Editor version to install, e.g. 6000.7.0f1", false)),
            selected: BTreeSet::new(),
            show_skipped: false,
            owner: Weak::new(),
            cache: None,
            dock_report: None,
            dock_update: None,
        }
    }
}

fn muted(t: impl Into<SharedString>) -> Div {
    div().text_xs().text_color(rgb(MUTED)).child(t.into())
}

fn stage_color(stage: &str) -> u32 {
    match stage {
        "ready" => OK,
        "failed" => ERR,
        _ => WARN,
    }
}

/// "Upgrade" rows: installed Editors newer than the project's, newest first.
pub fn newer_editors(installed: &[toolchain_manager::UnityEditor], project: Option<&str>) -> Vec<toolchain_manager::UnityEditor> {
    let mut v: Vec<_> = installed.iter().filter(|e| project.is_none_or(|p| up::is_newer_editor(p, &e.version))).cloned().collect();
    v.sort_by_key(|e| std::cmp::Reverse(up::editor_version_key(&e.version)));
    v.dedup_by(|a, b| a.version == b.version);
    v
}

impl StudioApp {
    pub(super) fn invalidate_upgrade_snapshot(&mut self) {
        self.upgrades_ui.cache = None;
    }

    fn upgrades_snapshot(&mut self, force: bool) -> Option<&Snapshot> {
        let s = self.backend.studio()?;
        let owner = Arc::downgrade(&s);
        if !self.upgrades_ui.owner.ptr_eq(&owner) {
            self.upgrades_ui.owner = owner;
            self.upgrades_ui.cache = None;
            self.upgrades_ui.selected.clear();
            self.upgrades_ui.show_skipped = false;
            self.upgrades_ui.dock_report = None;
            self.upgrades_ui.dock_update = None;
        }
        let stale = self.upgrades_ui.cache.as_ref().is_none_or(|(t, _)| t.elapsed().as_millis() > 1500);
        if force || stale {
            let reports = s.upgrade_reports();
            let runs = s.dependency_runs();
            let running = reports.iter().filter(|r| s.upgrade_running(&r.idea)).map(|r| r.idea.clone()).collect();
            let merged = reports.iter().map(|r| r.idea.clone()).chain(runs.iter().map(|r| r.idea.clone())).filter(|i| s.main_merge_commit(i).is_some()).collect();
            let snap = Snapshot {
                project_version: up::read_project_version(&s.paths.root).map(|p| p.editor_version),
                reports,
                running,
                merged,
                runs,
                check: s.last_deps_check(),
                settings: MaintenanceSettings::load(&s.paths.root),
            };
            self.upgrades_ui.cache = Some((Instant::now(), snap));
        }
        self.upgrades_ui.cache.as_ref().map(|(_, s)| s)
    }

    fn upgrades_dock_snapshot(&self) -> Option<&Snapshot> {
        let studio = self.backend.studio()?;
        if !self.upgrades_ui.owner.ptr_eq(&Arc::downgrade(&studio)) {
            return None;
        }
        self.upgrades_ui.cache.as_ref().map(|(_, snapshot)| snapshot)
    }

    pub(in crate::app) fn upgrades_dock_preview(
        &self,
        scope: &PreviewScope,
        cx: &Context<Self>,
    ) -> Div {
        let mut panel = div().flex().flex_col().gap_2();
        let Some(snapshot) = self.upgrades_dock_snapshot() else {
            return panel.child(muted("Open Upgrades controls to load this project’s reports."));
        };
        panel = panel.child(muted(match &snapshot.project_version {
            Some(version) => format!("Unity {version} · Last loaded project version"),
            None => "Project has no recorded Unity version".into(),
        }));
        panel = panel.child(section("Editor migration reports"));
        let reports = &snapshot.reports[..snapshot.reports.len().min(5)];
        if reports.is_empty() {
            panel = panel.child(muted("No recorded migrations."));
        }
        let active_report = reports
            .iter()
            .find(|r| self.upgrades_ui.dock_report.as_ref() == Some(&r.idea))
            .or_else(|| reports.first());
        for (index, report) in reports.iter().enumerate() {
            let expected = report.clone();
            let scope = scope.clone();
            let active = active_report.is_some_and(|r| r.idea == report.idea);
            panel = panel.child(button(
                SharedString::from(format!("upgrades-dock-report-{index}")),
                format!("{} → {}", report.from, report.to),
                if active { ACCENT } else { MUTED },
            ).truncate().on_click(cx.listener(move |app, _, w, cx| {
                if scope.current(app, w, cx)
                    && app.upgrades_dock_snapshot().is_some_and(|s| s.reports.contains(&expected))
                {
                    app.upgrades_ui.dock_report = Some(expected.idea.clone());
                    cx.notify();
                }
            })));
        }
        if let Some(report) = active_report {
            panel = panel.child(muted(report.headline()));
            if snapshot.merged.contains(&report.idea) {
                panel = panel.child(muted("Applied at last observation"));
            } else if !snapshot.running.contains(&report.idea)
                && !matches!(report.stage.as_str(), "ready" | "failed")
            {
                panel = panel.child(muted("Run was interrupted at last observation"));
            }
            panel = panel.child(muted(format!(
                "{} package changes · {} tracked files changed by the Editor",
                report.packages.len(), report.editor_changes.total()
            )));
            for package in report.packages.iter().take(5) {
                panel = panel.child(muted(format!("{} {} → {}", package.name, package.from, package.to)));
            }
            if report.packages.len() > 5 {
                panel = panel.child(muted("Open controls for the full migration report."));
            }
        }

        panel = panel.child(section("Dependency candidates"));
        let Some(check) = &snapshot.check else {
            return panel.child(muted("No saved dependency check."));
        };
        panel = panel.child(muted(format!("Saved check for Unity {} · {}", check.editor_version, check.headline())));
        if snapshot.project_version.as_ref().is_some_and(|v| v != &check.editor_version) {
            panel = panel.child(muted("Check used a different Editor version."));
        }
        if !check.skipped.is_empty() || !check.errors.is_empty() {
            panel = panel.child(muted(format!("{} skipped · {} check errors", check.skipped.len(), check.errors.len())));
        }
        let updates = &check.updates[..check.updates.len().min(8)];
        let active_update = updates
            .iter()
            .find(|u| self.upgrades_ui.dock_update.as_ref() == Some(&u.id))
            .or_else(|| updates.first());
        for (index, update) in updates.iter().enumerate() {
            let expected = update.clone();
            let checked_ms = check.checked_ms;
            let scope = scope.clone();
            let active = active_update.is_some_and(|u| u.id == update.id);
            panel = panel.child(button(
                SharedString::from(format!("upgrades-dock-dependency-{index}")),
                update.name.clone(),
                if active { ACCENT } else { MUTED },
            ).truncate().on_click(cx.listener(move |app, _, w, cx| {
                if scope.current(app, w, cx)
                    && app.upgrades_dock_snapshot().and_then(|s| s.check.as_ref()).is_some_and(|check| {
                        check.checked_ms == checked_ms && check.updates.contains(&expected)
                    })
                {
                    app.upgrades_ui.dock_update = Some(expected.id.clone());
                    cx.notify();
                }
            })));
        }
        if let Some(update) = active_update {
            panel = panel.child(muted(update.summary()))
                .child(muted(format!("{} · {}", update.file, if update.auto { "Safe candidate" } else { "Manual review" })));
        }
        if check.updates.len() > 8 {
            panel = panel.child(muted("Open controls for all dependency candidates."));
        }
        panel
    }

    /// Review / Apply / Discard for an upgrade or update idea.
    fn idea_actions(&self, key: &str, idea: &str, ready: bool, merged: bool, cx: &mut Context<Self>) -> Div {
        let mut row = div().flex().items_center().gap_1();
        if merged {
            return row.child(chip("applied", OK));
        }
        if ready {
            let id = idea.to_owned();
            row = row.child(primary(SharedString::from(format!("{key}-apply")), "Review and apply…", ACCENT)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.diff_review.as_ref().is_some_and(|r| r.applying) { return; }
                    this.open_diff_review(id.clone(), cx);
                    if let Some(review) = &mut this.diff_review {
                        review.upgrade = true;
                    }
                })));
        }
        let i3 = idea.to_owned();
        row.child(button(SharedString::from(format!("{key}-discard")), "Discard", MUTED).on_click(cx.listener(move |this, _, _, cx| {
            this.discard(i3.clone());
            this.upgrades_ui.cache = None;
            cx.notify();
        })))
    }

    fn unity_upgrade_section(&mut self, cx: &mut Context<Self>) -> Div {
        let installed = self.toolchain.as_ref().map(|t| t.unity_editors.clone()).unwrap_or_default();
        let Some(snap) = self.upgrades_snapshot(false) else {
            return div().flex().flex_col().gap_1().child(section("UNITY UPGRADE")).child(muted("Open a project first."));
        };
        let pv = snap.project_version.clone();
        let reports: Vec<UpgradeReport> = snap.reports.iter().take(5).cloned().collect();
        let running = snap.running.clone();
        let merged = snap.merged.clone();
        let busy = !running.is_empty();
        let st: DepsUi = bd::state();

        let mut col = div().flex().flex_col().gap_1().child(section("UNITY UPGRADE")).child(muted(match &pv {
            Some(v) => format!("This project uses Unity {v}. An upgrade runs in a worktree: ProjectVersion + the package versions the new Editor ships → one headless open with -accept-apiupdate (API Updater) → Unity Systems fixes what is left and runs EditMode/PlayMode tests → report → Review changes → Apply."),
            None => "No ProjectSettings/ProjectVersion.txt — is this a Unity project?".into(),
        }));
        let newer = newer_editors(&installed, pv.as_deref());
        if newer.is_empty() {
            col = col.child(muted("No newer Unity Editor is installed on this machine."));
        }
        for (i, e) in newer.into_iter().enumerate() {
            let label = format!("Upgrade to Unity {}", e.version);
            let ed = e.clone();
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().truncate().text_xs().text_color(rgb(TEXT)).child(format!("Unity {} — {}", e.version, e.path.display())))
                    .child(if busy {
                        button(SharedString::from(format!("upg-ed-{i}")), "upgrade running…", MUTED)
                    } else {
                        primary(SharedString::from(format!("upg-ed-{i}")), label, ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                            this.backend.start_unity_upgrade(ed.clone());
                            this.upgrades_ui.cache = None;
                            cx.notify();
                        }))
                    }),
            );
        }
        // install another Editor (explicit, confirmed)
        let mut install = div().flex().items_center().gap_1().child(div().flex_1().child(self.upgrades_ui.version.clone()));
        match &st.confirm_install {
            Some(v) => {
                let v1 = v.clone();
                install = install
                    .child(div().text_xs().text_color(rgb(WARN)).child(format!("Download and install Unity {v} (several GB)?")))
                    .child(primary("upg-inst-yes", "Install", WARN).on_click(cx.listener(move |this, _, _, cx| {
                        bd::set_confirm_install(None);
                        if let Err(e) = this.backend.install_unity_editor(&v1) {
                            this.backend.log(studio_core::events::Level::Warn, "upgrade", format!("{e:#}"));
                        }
                        cx.notify();
                    })))
                    .child(button("upg-inst-no", "Cancel", MUTED).on_click(cx.listener(|_, _, _, cx| {
                        bd::set_confirm_install(None);
                        cx.notify();
                    })));
            }
            None => {
                install = install.child(button("upg-inst", "Install via Hub/CLI…", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                    let v = this.upgrades_ui.version.read(cx).text.trim().to_owned();
                    if up::editor_version_key(&v).is_some() {
                        bd::set_confirm_install(Some(v));
                    } else {
                        this.backend.log(studio_core::events::Level::Warn, "upgrade", "type an Editor version such as 6000.7.0f1");
                    }
                    cx.notify();
                })));
            }
        }
        col = col.child(install).child(muted("After installing, click Rescan in the Toolchain tab; the new Editor appears above."));

        for (i, r) in reports.into_iter().enumerate() {
            let live = running.contains(&r.idea);
            let final_stage = matches!(r.stage.as_str(), "ready" | "failed");
            let headline = if !final_stage && !live { format!("{} (interrupted — Discard and start again)", r.headline()) } else { r.headline() };
            let path = self.backend.studio().map(|s| s.upgrade_report_path(&r.idea));
            let mut card = div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_md()
                .bg(rgb(PANEL2))
                .child(div().text_xs().text_color(rgb(stage_color(&r.stage))).child(headline));
            if !r.agent.manual_fixes.is_empty() {
                card = card.child(div().text_xs().text_color(rgb(WARN)).child(format!("Manual fixes: {}", r.agent.manual_fixes.join(" · "))));
            }
            let mut row = div().flex().items_center().gap_1();
            if let Some(p) = path.filter(|p| p.is_file()) {
                row = row.child(button(SharedString::from(format!("upg-rep-{i}")), "Open report", ACCENT).on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&p))));
            }
            if let Some(log) = r.editor_log.clone().filter(|p| p.is_file()) {
                row = row.child(button(SharedString::from(format!("upg-log-{i}")), "Editor.log", MUTED).on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&log))));
            }
            if !live {
                row = row.child(self.idea_actions(&format!("upg-{i}"), &r.idea, r.stage == "ready", merged.contains(&r.idea), cx));
            }
            col = col.child(card.child(row));
        }
        col
    }

    fn update_row(&mut self, i: usize, u: &DependencyUpdate, cx: &mut Context<Self>) -> Div {
        let sel = self.upgrades_ui.selected.contains(&u.id);
        let id = u.id.clone();
        let mut row = div()
            .flex()
            .items_center()
            .gap_1()
            .child(button(SharedString::from(format!("dep-sel-{i}")), if sel { "●" } else { "○" }, if sel { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                if !this.upgrades_ui.selected.remove(&id) {
                    this.upgrades_ui.selected.insert(id.clone());
                }
                cx.notify();
            })))
            .child(div().flex_1().min_w_0().truncate().text_xs().text_color(rgb(TEXT)).child(format!("{} {} → {}", u.name, u.current, u.candidate)))
            .child(chip(if u.auto { format!("{} · safe", u.bump.label()) } else { format!("{} · manual", u.bump.label()) }, if u.auto { OK } else if u.bump == BumpKind::Major { WARN } else { MUTED }))
            .child(chip(u.source.label(), MUTED));
        if let Some(url) = u.changelog_url.clone() {
            row = row.child(button(SharedString::from(format!("dep-cl-{i}")), "Changelog", ACCENT).on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))));
        }
        let mut col = div().flex().flex_col().child(row);
        if let Some(n) = u.notes.as_deref().and_then(|n| n.lines().find(|l| !l.trim().starts_with('#'))) {
            col = col.child(div().pl_6().text_xs().text_color(rgb(MUTED)).truncate().child(n.trim().to_owned()));
        }
        col
    }

    fn deps_section(&mut self, cx: &mut Context<Self>) -> Div {
        let st: DepsUi = bd::state();
        let Some(snap) = self.upgrades_snapshot(false) else {
            return div().flex().flex_col().gap_1().child(section("DEPENDENCY UPDATES")).child(muted("Open a project first."));
        };
        let check = snap.check.clone();
        let settings = snap.settings.clone();
        let runs: Vec<DepsRun> = snap.runs.iter().take(5).cloned().collect();
        let merged = snap.merged.clone();
        let now = toolchain_manager::update::now_ms();
        let last = check.as_ref().map(|c| c.checked_ms.max(0) as u64).unwrap_or(0);
        let mut col = div().flex().flex_col().gap_1().child(section("DEPENDENCY UPDATES")).child(muted(format!(
            "Unity registry, scoped registries (OpenUPM), git tags and NuGetForUnity, filtered to versions your Editor supports. Patch/minor = safe; majors need you. Each run updates a worktree, Unity Systems compiles + runs tests, you Review → Apply (playtest replays follow when Playtests → Replay after merge is on). Last check {}{}.",
            super::updates::ago(now, last),
            check.as_ref().map(|c| format!(" (Unity {})", c.editor_version)).unwrap_or_default()
        )));
        let (w, a) = (settings.weekly_check, settings.auto_queue_safe);
        col = col.child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(button("dep-weekly", format!("{}Check weekly when the project opens", if w { "● " } else { "○ " }), if w { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                    let mut s = MaintenanceSettings::load(&this.backend.studio().map(|s| s.paths.root.clone()).unwrap_or_default());
                    s.weekly_check = !w;
                    this.backend.save_maintenance(&s);
                    this.upgrades_ui.cache = None;
                    cx.notify();
                })))
                .child(button("dep-autoq", format!("{}Queue safe updates automatically", if a { "● " } else { "○ " }), if a { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                    let mut s = MaintenanceSettings::load(&this.backend.studio().map(|s| s.paths.root.clone()).unwrap_or_default());
                    s.auto_queue_safe = !a;
                    this.backend.save_maintenance(&s);
                    this.upgrades_ui.cache = None;
                    cx.notify();
                }))),
        );
        let mut actions = div().flex().items_center().gap_1().child(button("dep-check", if st.checking { "Checking…" } else { "Check now" }, if st.checking { MUTED } else { ACCENT }).on_click(cx.listener(|this, _, _, cx| {
            this.backend.deps_check(false);
            cx.notify();
        })));
        if let Some(p) = &st.progress {
            actions = actions.child(muted(p.clone()));
        }
        col = col.child(actions);
        if let Some(e) = &st.error {
            col = col.child(div().text_xs().text_color(rgb(ERR)).child(e.clone()));
        }

        if let Some(c) = check {
            let safe = c.safe();
            let chosen: Vec<DependencyUpdate> = c.updates.iter().filter(|u| self.upgrades_ui.selected.contains(&u.id)).cloned().collect();
            col = col.child(div().text_xs().text_color(rgb(TEXT)).child(c.headline()));
            let mut bulk = div().flex().items_center().gap_1();
            if !safe.is_empty() {
                let s1 = safe.clone();
                bulk = bulk.child(primary("dep-q-safe", format!("Queue {} safe update(s)", safe.len()), OK).on_click(cx.listener(move |this, _, _, cx| {
                    this.backend.deps_queue(s1.clone());
                    cx.notify();
                })));
            }
            if !chosen.is_empty() {
                let (c1, c2) = (chosen.clone(), chosen.clone());
                bulk = bulk
                    .child(button("dep-q-sel", format!("Queue selected ({})", chosen.len()), ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                        this.backend.deps_queue(c1.clone());
                        this.upgrades_ui.selected.clear();
                        cx.notify();
                    })))
                    .child(button("dep-run-sel", "Run selected now", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                        this.backend.deps_run_now(c2.clone());
                        this.upgrades_ui.selected.clear();
                        cx.notify();
                    })));
            }
            col = col.child(bulk);
            for (i, u) in c.updates.iter().enumerate() {
                col = col.child(self.update_row(i, u, cx));
            }
            if !c.skipped.is_empty() {
                let open = self.upgrades_ui.show_skipped;
                col = col.child(button("dep-skipped", format!("{} {} package(s) not checked", if open { "▾" } else { "▸" }, c.skipped.len()), MUTED).on_click(cx.listener(|this, _, _, cx| {
                    this.upgrades_ui.show_skipped = !this.upgrades_ui.show_skipped;
                    cx.notify();
                })));
                if open {
                    for (n, why) in &c.skipped {
                        col = col.child(muted(format!("{n}: {why}")));
                    }
                }
            }
            for e in c.errors.iter().take(8) {
                col = col.child(div().text_xs().text_color(rgb(WARN)).child(e.clone()));
            }
            col = col.child(self.pins_section(&c.pins, &st, cx));
        }

        if !runs.is_empty() {
            col = col.child(section("UPDATE RUNS"));
        }
        for (i, r) in runs.into_iter().enumerate() {
            let names = r.updates.iter().map(|u| format!("{} → {}", u.name, u.candidate)).collect::<Vec<_>>().join(", ");
            let tests = |t: &Option<up::TestCounts>| t.as_ref().map(|t| format!("{}/{}", t.passed, t.passed + t.failed)).unwrap_or_else(|| "–".into());
            let line = match r.stage.as_str() {
                "agent" => format!("{names}: verifying…"),
                "ready" => format!("{names}: ready · EditMode {} · PlayMode {}", tests(&r.agent.edit_mode), tests(&r.agent.play_mode)),
                _ => format!("{names}: {}", r.error.clone().unwrap_or_else(|| "failed".into())),
            };
            let mut card = div().flex().flex_col().gap_1().p_2().rounded_md().bg(rgb(PANEL2)).child(div().text_xs().text_color(rgb(stage_color(&r.stage))).child(line));
            if r.stage != "agent" {
                card = card.child(self.idea_actions(&format!("dep-run-{i}"), &r.idea, r.stage == "ready", merged.contains(&r.idea), cx));
            }
            col = col.child(card);
        }
        col
    }

    fn pins_section(&self, pins: &[PinStatus], st: &DepsUi, cx: &mut Context<Self>) -> Div {
        let mut col = div().flex().flex_col().gap_1().child(section("STUDIO PINS (report only)"));
        let current = pins.iter().filter(|p| p.latest.is_none() && p.note.is_none()).count();
        for (i, p) in pins.iter().enumerate().filter(|(_, p)| p.latest.is_some() || p.note.is_some()) {
            let cur = match &p.pin.pin {
                studio_core::deps_update::PinKind::ReleaseTag { current } => current.clone(),
                studio_core::deps_update::PinKind::Commit { current } => current.chars().take(12).collect(),
            };
            let latest: String = p.latest.clone().map(|l| l.chars().take(12).collect()).unwrap_or_else(|| "?".into());
            let mut row = div().flex().items_center().gap_1().child(div().flex_1().min_w_0().truncate().text_xs().text_color(rgb(TEXT)).child(format!("{}: {cur} → {latest}", p.pin.title)));
            if let Some(url) = p.compare_url.clone() {
                row = row.child(button(SharedString::from(format!("pin-cmp-{i}")), "Compare", ACCENT).on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))));
            }
            if p.pin.patchable && p.latest.is_some() {
                if st.patching.as_deref() == Some(p.pin.id.as_str()) {
                    row = row.child(muted("downloading + verifying…"));
                } else if let Some(path) = st.patches.get(&p.pin.id).cloned() {
                    row = row.child(button(SharedString::from(format!("pin-open-{i}")), "Open patch", OK).on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&path))));
                } else {
                    let pin = p.clone();
                    row = row.child(button(SharedString::from(format!("pin-patch-{i}")), "Make patch", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                        this.backend.make_pin_patch(pin.clone());
                        cx.notify();
                    })));
                }
            }
            col = col.child(row);
            if let Some(n) = &p.note {
                col = col.child(muted(n.clone()));
            }
        }
        col.child(muted(format!("{current} pin(s) up to date. Patches target the studio's own repo (git apply); they are never applied automatically.")))
    }

    pub(super) fn upgrades_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        div().flex().flex_col().gap_2().p_2()
            .child(sections.panel("Unity version")
                .child(self.unity_upgrade_section(cx)))
            .child(sections.panel("Dependencies")
                .child(self.deps_section(cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_editors_sorted_and_filtered() {
        let e = |v: &str| toolchain_manager::UnityEditor { version: v.into(), path: format!("/u/{v}").into() };
        let installed = vec![e("2022.3.62f3"), e("6000.3.30f1"), e("6000.7.0f1"), e("6000.7.0f1"), e("6000.0.1f1")];
        let v: Vec<String> = newer_editors(&installed, Some("6000.0.1f1")).into_iter().map(|e| e.version).collect();
        assert_eq!(v, ["6000.7.0f1", "6000.3.30f1"]);
        assert_eq!(newer_editors(&installed, None).len(), 4);
        assert!(newer_editors(&installed, Some("6000.7.0f1")).is_empty());
        assert_eq!(stage_color("ready"), OK);
        assert_eq!(stage_color("agent"), WARN);
    }
}
