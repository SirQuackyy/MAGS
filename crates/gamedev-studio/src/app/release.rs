//! Release tab: the go/no-go checklist (every quality system in one list, with "Run now" and
//! "Open"), the player version with semver bump buttons, release notes since the last tag, the
//! local release branch + annotated tag (confirmed, never pushed), the release build matrix,
//! and hotfix branches cut from an older tag. Publishing hands off to the Ship tab.

use super::{StudioApp, Tab};
use crate::widgets::{button, chip, primary, theme::*, TextInput};
use gpui::{div, prelude::*, px, rgb, Context, Entity, SharedString};
use std::collections::BTreeSet;
use studio_core::build_targets::BuildTarget;
use studio_core::events::Level;
use studio_core::release::checks::{age_label, RunNow, OFFLINE_CHECKS};
use studio_core::release::{self, Bump, CheckStatus, Checklist, CommitInfo, HotfixPlan, PlayerVersion, ReleasePlan, ReleaseTag, Verdict};

pub(super) struct ReleaseUi {
    checklist: Option<Checklist>,
    loaded_ms: i64,
    version: Option<PlayerVersion>,
    version_loading: bool,
    running: BTreeSet<String>,
    message: Option<(u32, String)>,
    ver_input: Entity<TextInput>,
    notes_input: Entity<TextInput>,
    targets: BTreeSet<String>,
    targets_loaded: bool,
    plan: Option<ReleasePlan>,
    confirm_create: bool,
    override_nogo: bool,
    created: Option<ReleasePlan>,
    building: bool,
    tags: Vec<ReleaseTag>,
    hotfix_tag: Option<String>,
    candidates: Vec<CommitInfo>,
    picks: BTreeSet<String>,
    hotfix_plan: Option<HotfixPlan>,
    confirm_hotfix: bool,
}

impl ReleaseUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        Self {
            checklist: None,
            loaded_ms: 0,
            version: None,
            version_loading: false,
            running: BTreeSet::new(),
            message: None,
            ver_input: cx.new(|cx| TextInput::new(cx, "Version to release, e.g. 1.3.0", false)),
            notes_input: cx.new(|cx| TextInput::new(cx, "Release notes (Markdown) — Draft notes fills this from what was merged since the last tag", true)),
            targets: BTreeSet::new(),
            targets_loaded: false,
            plan: None,
            confirm_create: false,
            override_nogo: false,
            created: None,
            building: false,
            tags: vec![],
            hotfix_tag: None,
            candidates: vec![],
            picks: BTreeSet::new(),
            hotfix_plan: None,
            confirm_hotfix: false,
        }
    }
}

fn status_color(s: CheckStatus) -> u32 {
    match s {
        CheckStatus::Pass => OK,
        CheckStatus::Warn => WARN,
        CheckStatus::Fail => ERR,
        CheckStatus::NotConfigured => MUTED,
    }
}

fn verdict_color(v: Verdict) -> u32 {
    match v {
        Verdict::Go => OK,
        Verdict::GoWithWarnings => WARN,
        Verdict::NoGo => ERR,
    }
}

/// Checklist item tab name → studio tab.
fn tab_named(name: &str) -> Option<Tab> {
    Some(match name {
        "Golden tests" => Tab::Golden,
        "Soak" => Tab::Soak,
        "Performance" => Tab::Performance,
        "Licenses" => Tab::Licenses,
        "Accessibility" => Tab::Accessibility,
        "Crashes" => Tab::Crashes,
        "Balance" => Tab::Balance,
        "Localization" => Tab::Localization,
        "Ship" => Tab::Ship,
        "Code health" => Tab::CodeHealth,
        "Architecture" => Tab::Architecture,
        "Coverage" => Tab::Coverage,
        _ => return None,
    })
}

impl StudioApp {
    fn release_refresh(&mut self, force: bool) {
        let now = studio_core::db::now_ms();
        if !force && now - self.release_ui.loaded_ms < 5000 {
            return;
        }
        let Some(s) = self.backend.studio() else { return };
        self.release_ui.loaded_ms = now;
        self.release_ui.checklist = Some(s.release_checklist());
        self.release_ui.tags = s.release_tags();
        if !self.release_ui.targets_loaded {
            self.release_ui.targets = s.release_targets().into_iter().collect();
            self.release_ui.targets_loaded = true;
        }
    }

    fn release_load_version(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        if self.release_ui.version_loading {
            return;
        }
        self.release_ui.version_loading = true;
        self.run_bg("release", async move { Ok(s.release_version().await) }, cx, |app, v: PlayerVersion| {
            app.release_ui.version_loading = false;
            app.release_ui.version = Some(v);
        });
    }

    fn release_set_version(&mut self, v: PlayerVersion, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        self.release_ui.message = Some((ACCENT, format!("setting version {}…", v.bundle_version.clone().unwrap_or_default())));
        let s2 = s.clone();
        self.run_bg("release", async move { s2.release_set_version(&v).await }, cx, |app, how: String| {
            app.release_ui.message = Some((OK, format!("version {how}")));
            app.release_ui.version = None;
            app.release_ui.version_loading = false;
        });
    }

    fn release_run_check(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        if !self.release_ui.running.insert(id.clone()) {
            return;
        }
        let id2 = id.clone();
        let handle = self.backend.rt.spawn(async move { s.release_run_check(&id2).await });
        cx.spawn(async move |this, cx| {
            let r = handle.await;
            let _ = this.update(cx, |app, cx| {
                app.release_ui.running.remove(&id);
                match r {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => app.release_ui.message = Some((ERR, format!("{id}: {e:#}"))),
                    Err(e) => app.release_ui.message = Some((ERR, format!("{id}: {e}"))),
                }
                app.release_refresh(true);
                cx.notify();
            });
        })
        .detach();
    }

    fn release_draft_notes(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let v = self.release_version_text(cx);
        let notes = s.release_draft_notes(&v);
        self.release_ui.notes_input.update(cx, |t, _| t.text = notes);
    }

    fn release_version_text(&self, cx: &Context<Self>) -> String {
        let t = self.release_ui.ver_input.read(cx).text.trim().to_owned();
        if t.is_empty() {
            self.backend.studio().map(|s| s.release_suggested_version()).unwrap_or_else(|| "0.1.0".into())
        } else {
            t
        }
    }

    fn release_make_plan(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let v = self.release_version_text(cx);
        let notes = self.release_ui.notes_input.read(cx).text.clone();
        let notes = if notes.trim().is_empty() { s.release_draft_notes(&v) } else { notes };
        self.release_ui.plan = Some(s.release_plan(&v, self.release_ui.targets.iter().cloned().collect(), notes));
        self.release_ui.confirm_create = false;
        self.release_ui.override_nogo = false;
    }

    fn release_create(&mut self) {
        let (Some(s), Some(plan)) = (self.backend.studio(), self.release_ui.plan.clone()) else { return };
        match s.release_create(plan) {
            Ok(p) => {
                self.release_ui.message = Some((OK, format!("{} created on {} — build the targets below, then publish from the Ship tab", p.tag, p.branch)));
                self.release_ui.created = Some(p);
                self.release_ui.plan = None;
            }
            Err(e) => self.release_ui.message = Some((ERR, format!("{e:#}"))),
        }
        self.release_ui.confirm_create = false;
        self.release_refresh(true);
    }

    fn release_build(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let targets: Vec<String> = self.release_ui.targets.iter().cloned().collect();
        if targets.is_empty() {
            self.release_ui.message = Some((WARN, "pick at least one build target".into()));
            return;
        }
        self.release_ui.building = true;
        self.release_ui.message = Some((ACCENT, format!("building {}… (Unity runs them one after the other)", targets.join(", "))));
        self.run_bg("release", async move { s.release_build(targets).await }, cx, |app, built: Vec<(String, std::path::PathBuf)>| {
            app.release_ui.building = false;
            app.release_ui.message = Some((OK, format!("built {} — publish from the Ship tab", built.iter().map(|(t, p)| format!("{t} → {}", p.display())).collect::<Vec<_>>().join(", "))));
            app.backend.log(Level::Info, "release", "release builds finished");
        });
    }

    fn release_pick_hotfix_tag(&mut self, tag: String) {
        let Some(s) = self.backend.studio() else { return };
        match s.release_hotfix_candidates(&tag) {
            Ok(c) => {
                self.release_ui.candidates = c;
                self.release_ui.hotfix_tag = Some(tag);
                self.release_ui.picks.clear();
                self.release_ui.hotfix_plan = None;
                self.release_ui.confirm_hotfix = false;
            }
            Err(e) => self.release_ui.message = Some((ERR, format!("{e:#}"))),
        }
    }

    fn release_plan_hotfix(&mut self) {
        let (Some(s), Some(tag)) = (self.backend.studio(), self.release_ui.hotfix_tag.clone()) else { return };
        let picks: Vec<String> = self.release_ui.picks.iter().cloned().collect();
        match s.release_hotfix_plan(&tag, &picks) {
            Ok(p) => self.release_ui.hotfix_plan = Some(p),
            Err(e) => self.release_ui.message = Some((ERR, format!("{e:#}"))),
        }
        self.release_ui.confirm_hotfix = false;
    }

    fn release_create_hotfix(&mut self) {
        let (Some(s), Some(p)) = (self.backend.studio(), self.release_ui.hotfix_plan.clone()) else { return };
        match s.release_hotfix_create(&p) {
            Ok(tip) => {
                self.release_ui.message = Some((OK, format!("{} created ({}) — check it out, build and publish it like a release", p.branch, &tip[..tip.len().min(10)])));
                self.release_ui.hotfix_plan = None;
            }
            Err(e) => self.release_ui.message = Some((ERR, format!("{e:#}"))),
        }
        self.release_ui.confirm_hotfix = false;
    }

    pub(super) fn release_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let desk = self.nav.sections.clone();
        if self.backend.studio().is_none() {
            return div().text_xs().text_color(rgb(MUTED)).child("Open a Unity project first (Setup tab).").into_any_element();
        }
        self.release_refresh(false);
        if self.release_ui.version.is_none() && !self.release_ui.version_loading {
            self.release_load_version(cx);
        }
        let now = studio_core::db::now_ms();
        let ui = &self.release_ui;
        let mut col = div().flex().flex_col().gap_2();
        col = col.child(div().text_xs().text_color(rgb(MUTED)).child(
            "Everything that should be green before you ship, in one list — each line comes from the tab that owns it, with how old the answer is. Fix or knowingly accept the red ones, set the version, tag the release (local only), build it, then publish from the Ship tab.",
        ));
        if let Some((c, m)) = &ui.message {
            col = col.child(div().text_xs().text_color(rgb(*c)).child(m.clone()));
        }

        // ------------------------------------------------------------ verdict + checklist
        if let Some(c) = &ui.checklist {
            col = col.child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(PANEL2))
                    .child(div().text_lg().text_color(rgb(verdict_color(c.verdict))).child(c.verdict.label()))
                    .child(div().flex_1().text_xs().text_color(rgb(MUTED)).child(c.summary()))
                    .child(button("rel-refresh", "Refresh", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.release_refresh(true);
                        cx.notify();
                    })))
                    .child(button("rel-run-all", "Run offline checks", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        for id in OFFLINE_CHECKS {
                            this.release_run_check(id.to_string(), cx);
                        }
                        cx.notify();
                    }))),
            );
            col = col.child(desk.heading("Checklist", "GO / NO-GO CHECKLIST"));
            for (ix, it) in c.items.iter().enumerate() {
                let id = it.id.clone();
                let running = ui.running.contains(&it.id);
                let tab = tab_named(&it.tab);
                col = col.child(
                    div()
                        .flex()
                        .gap_1()
                        .items_center()
                        .p_1()
                        .rounded_md()
                        .bg(rgb(PANEL2))
                        .child(div().w(px(110.)).child(chip(it.status.label(), status_color(it.status))))
                        .child(div().w(px(150.)).text_xs().text_color(rgb(TEXT)).child(it.title.clone()))
                        .child(div().flex_1().min_w_0().text_xs().text_color(rgb(MUTED)).child(it.detail.clone()))
                        .when_some(it.at_ms, |d, at| d.child(div().text_xs().text_color(rgb(MUTED)).child(age_label(now, at))))
                        .when(it.run_now != RunNow::No, |d| {
                            let label = if running { "Running…".to_string() } else if it.run_now == RunNow::Unity { "Run now (Unity)".into() } else { "Run now".into() };
                            d.child(button(SharedString::from(format!("rel-run{ix}")), label, ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                                this.release_run_check(id.clone(), cx);
                                cx.notify();
                            })))
                        })
                        .when_some(tab, |d, t| {
                            d.child(button(SharedString::from(format!("rel-open{ix}")), "Open", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                                this.tab = t;
                                cx.notify();
                            })))
                        }),
                );
            }
        }

        // ------------------------------------------------------------ version
        col = col.child(desk.heading("Version", "Version"));
        match &ui.version {
            None => col = col.child(div().text_xs().text_color(rgb(MUTED)).child("reading PlayerSettings…")),
            Some(v) => {
                let shown = format!(
                    "bundleVersion {} · Android versionCode {} · iOS build {}",
                    v.bundle_version.clone().unwrap_or_else(|| "(not set)".into()),
                    v.android_version_code.map(|c| c.to_string()).unwrap_or_else(|| "—".into()),
                    v.ios_build_number.clone().unwrap_or_else(|| "—".into())
                );
                let mut row = div().flex().flex_wrap().gap_1().items_center().child(div().text_xs().text_color(rgb(TEXT)).child(shown));
                for (bump, label) in [(Bump::Patch, "Patch +0.0.1"), (Bump::Minor, "Minor +0.1.0"), (Bump::Major, "Major +1.0.0")] {
                    let next = release::bumped(v, bump);
                    let id = SharedString::from(format!("rel-bump-{label}"));
                    row = row.child(button(id, format!("{label} → {}", next.bundle_version.clone().unwrap_or_default()), ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                        this.release_set_version(next.clone(), cx);
                        cx.notify();
                    })));
                }
                col = col.child(row).child(div().text_xs().text_color(rgb(MUTED)).child(
                    "Bumps also raise the Android version code and iOS build number (stores reject a build that reuses them). With Unity open the Editor saves them; otherwise ProjectSettings.asset is edited.",
                ));
            }
        }

        // ------------------------------------------------------------ release
        col = col.child(desk.heading("Create release", "Create release"));
        let mut targets = div().flex().flex_wrap().gap_1().items_center().child(div().text_xs().text_color(rgb(MUTED)).child("Build targets:"));
        for t in BuildTarget::ALL {
            let key = t.id().to_string();
            let on = ui.targets.contains(&key);
            targets = targets.child(button(SharedString::from(format!("rel-t-{key}")), format!("{} {}", if on { "☑" } else { "☐" }, t.label()), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                if !this.release_ui.targets.remove(&key) {
                    this.release_ui.targets.insert(key.clone());
                }
                cx.notify();
            })));
        }
        col = col
            .child(div().flex().gap_1().child(div().w(px(260.)).child(ui.ver_input.clone())).child(button("rel-draft", "Draft notes", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.release_draft_notes(cx);
                cx.notify();
            }))))
            .child(targets)
            .child(div().h(px(120.)).child(ui.notes_input.clone()))
            .child(div().flex().gap_1().child(primary("rel-plan", "Plan release", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                this.release_make_plan(cx);
                cx.notify();
            }))));
        if let Some(p) = &ui.plan {
            let mut card = div().flex().flex_col().gap_1().p_2().rounded_md().bg(rgb(PANEL2)).child(div().flex().gap_1().items_center().child(chip(p.verdict.label(), verdict_color(p.verdict))).child(div().text_xs().text_color(rgb(TEXT)).child(format!("{} → tag {} on {}", p.version, p.tag, p.branch))));
            for s in p.steps() {
                card = card.child(div().text_xs().text_color(rgb(MUTED)).child(format!("• {s}")));
            }
            for e in &p.errors {
                card = card.child(div().text_xs().text_color(rgb(ERR)).child(format!("✗ {e}")));
            }
            for b in &p.blocking {
                card = card.child(div().text_xs().text_color(rgb(ERR)).child(format!("blocks: {b}")));
            }
            for w in p.warnings.iter().take(8) {
                card = card.child(div().text_xs().text_color(rgb(WARN)).child(format!("warning: {w}")));
            }
            if p.can_create() {
                let needs_override = !p.blocking.is_empty();
                if needs_override {
                    card = card.child(button("rel-override", if ui.override_nogo { "☑ Release anyway — I accept the failing checks" } else { "☐ Release anyway — I accept the failing checks" }, if ui.override_nogo { WARN } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                        this.release_ui.override_nogo = !this.release_ui.override_nogo;
                        cx.notify();
                    })));
                }
                if !needs_override || ui.override_nogo {
                    card = if ui.confirm_create {
                        card.child(div().flex().gap_1().child(primary("rel-confirm", format!("Confirm: create {} (local)", p.tag), OK).on_click(cx.listener(|this, _, _, cx| {
                            this.release_create();
                            cx.notify();
                        }))).child(button("rel-cancel", "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                            this.release_ui.confirm_create = false;
                            cx.notify();
                        }))))
                    } else {
                        card.child(primary("rel-create", "Create release branch + tag…", OK).on_click(cx.listener(|this, _, _, cx| {
                            this.release_ui.confirm_create = true;
                            cx.notify();
                        })))
                    };
                }
            }
            col = col.child(card);
        }
        if let Some(p) = &ui.created {
            col = col.child(
                div()
                    .flex()
                    .gap_1()
                    .items_center()
                    .child(chip(format!("{} created", p.tag), OK))
                    .child(button("rel-build", if ui.building { "Building…" } else { "Build release targets" }, ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        if !this.release_ui.building {
                            this.release_build(cx);
                        }
                        cx.notify();
                    })))
                    .child(button("rel-ship", "Publish from the Ship tab", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.tab = Tab::Ship;
                        cx.notify();
                    }))),
            );
        }

        // ------------------------------------------------------------ tags + hotfix
        col = col.child(desk.heading("History", format!("RELEASES ({})", ui.tags.len())));
        if ui.tags.is_empty() {
            col = col.child(div().text_xs().text_color(rgb(MUTED)).child("No release tags yet (v1.2.3)."));
        }
        let mut tags = div().flex().flex_wrap().gap_1();
        for (ix, t) in ui.tags.iter().take(20).enumerate() {
            let tag = t.tag.clone();
            let on = ui.hotfix_tag.as_deref() == Some(t.tag.as_str());
            tags = tags.child(button(SharedString::from(format!("rel-tag{ix}")), format!("{} ({})", t.tag, age_label(now, t.at_ms)), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.release_pick_hotfix_tag(tag.clone());
                cx.notify();
            })));
        }
        col = col.child(tags);
        if let Some(tag) = &ui.hotfix_tag {
            col = col.child(desk.heading("Hotfix", format!("HOTFIX FROM {tag}"))).child(div().text_xs().text_color(rgb(MUTED)).child("Pick the fixes to cherry-pick onto a new hotfix branch (made in a temporary worktree — your checkout is not touched)."));
            if ui.candidates.is_empty() {
                col = col.child(div().text_xs().text_color(rgb(MUTED)).child("No commits after this tag."));
            }
            for (ix, c) in ui.candidates.iter().take(60).enumerate() {
                let sha = c.sha.clone();
                let on = ui.picks.contains(&c.sha);
                col = col.child(
                    div()
                        .id(SharedString::from(format!("rel-pick{ix}")))
                        .flex()
                        .gap_1()
                        .items_center()
                        .cursor_pointer()
                        .child(div().text_xs().text_color(rgb(if on { ACCENT } else { MUTED })).child(if on { "☑" } else { "☐" }))
                        .child(div().text_xs().text_color(rgb(MUTED)).child(c.sha[..c.sha.len().min(8)].to_owned()))
                        .child(div().flex_1().text_xs().text_color(rgb(TEXT)).child(c.subject.clone()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.release_ui.picks.remove(&sha) {
                                this.release_ui.picks.insert(sha.clone());
                            }
                            this.release_ui.hotfix_plan = None;
                            cx.notify();
                        })),
                );
            }
            col = col.child(button("rel-hf-plan", "Plan hotfix", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                this.release_plan_hotfix();
                cx.notify();
            })));
            if let Some(h) = &ui.hotfix_plan {
                let mut card = div().flex().flex_col().gap_1().p_2().rounded_md().bg(rgb(PANEL2));
                for s in h.steps() {
                    card = card.child(div().text_xs().text_color(rgb(MUTED)).child(format!("• {s}")));
                }
                for e in &h.errors {
                    card = card.child(div().text_xs().text_color(rgb(ERR)).child(format!("✗ {e}")));
                }
                if h.errors.is_empty() {
                    card = if ui.confirm_hotfix {
                        card.child(div().flex().gap_1().child(primary("rel-hf-confirm", format!("Confirm: create {}", h.branch), OK).on_click(cx.listener(|this, _, _, cx| {
                            this.release_create_hotfix();
                            cx.notify();
                        }))).child(button("rel-hf-cancel", "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                            this.release_ui.confirm_hotfix = false;
                            cx.notify();
                        }))))
                    } else {
                        card.child(primary("rel-hf-create", "Create hotfix branch…", OK).on_click(cx.listener(|this, _, _, cx| {
                            this.release_ui.confirm_hotfix = true;
                            cx.notify();
                        })))
                    };
                }
                col = col.child(card);
            }
        }
        col.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_checklist_tab_maps_to_a_studio_tab() {
        let c = studio_core::release::evaluate(&Default::default(), &Default::default());
        for it in &c.items {
            if it.tab != "Agents" {
                assert!(tab_named(&it.tab).is_some(), "{} → {}", it.id, it.tab);
            }
        }
        assert_eq!(status_color(CheckStatus::Fail), ERR);
        assert_eq!(verdict_color(Verdict::Go), OK);
    }
}
