//! Game CI tab: generate GitHub Actions workflows (GameCI) that test and build the user's game on
//! every push, preview them, commit them on the current branch after confirmation, check which
//! repository secrets exist (names only) and show the latest runs.
//!
//! Secret values never pass through the studio: "Set in terminal…" opens a terminal window that
//! runs `gh secret set NAME --repo owner/name`, so the value is typed into gh's own prompt.

use super::StudioApp;
use crate::widgets::{button, chip, primary, theme::*, TextInput};
use gpui::{div, prelude::*, px, rgb, Context, Entity, SharedString};
use std::collections::BTreeSet;
use std::path::PathBuf;
use studio_core::build_targets::BuildTarget;
use studio_core::events::Level;
use studio_core::game_ci::{self, Badge, ButlerPin, GameCiSettings, Generated, HostOs, JobInfo, LicenseKind, ProjectFacts, RunInfo, TestMode};

type RunsResult = Result<(Vec<RunInfo>, Vec<JobInfo>), String>;

pub(super) struct GameCiUi {
    loaded_for: Option<PathBuf>,
    settings: GameCiSettings,
    facts: Option<ProjectFacts>,
    branches: Entity<TextInput>,
    project_path: Entity<TextInput>,
    license_server: Entity<TextInput>,
    preview: Option<Generated>,
    preview_file: usize,
    error: Option<String>,
    confirm_write: bool,
    secrets: Option<Result<BTreeSet<String>, String>>,
    runs: Option<RunsResult>,
    busy: &'static str,
}

impl GameCiUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        Self {
            loaded_for: None,
            settings: GameCiSettings::default(),
            facts: None,
            branches: cx.new(|cx| TextInput::new(cx, "Branches that run CI on push (comma-separated, e.g. main, release/*)", false)),
            project_path: cx.new(|cx| TextInput::new(cx, "Unity project folder inside the repo (empty = repository root)", false)),
            license_server: cx.new(|cx| TextInput::new(cx, "License server URL (https://…)", false)),
            preview: None,
            preview_file: 0,
            error: None,
            confirm_write: false,
            secrets: None,
            runs: None,
            busy: "",
        }
    }
}

fn badge_color(b: Badge) -> u32 {
    match b {
        Badge::Passed => OK,
        Badge::Failed => ERR,
        Badge::Running | Badge::Queued => ACCENT,
        Badge::Cancelled | Badge::Skipped | Badge::Unknown => MUTED,
    }
}

fn toggle(on: bool, label: &str) -> String {
    format!("{} {label}", if on { "☑" } else { "☐" })
}

impl StudioApp {
    fn game_ci_load(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        if self.game_ci.loaded_for.as_ref() == Some(&s.paths.root) {
            return;
        }
        let mut st = s.game_ci_settings();
        if st.targets.is_empty() {
            st.targets = vec![s.last_build_target().id().to_owned()];
        }
        self.game_ci.loaded_for = Some(s.paths.root.clone());
        self.game_ci.facts = Some(s.game_ci_facts());
        let branches = st.branches.join(", ");
        let project = st.project_path.clone();
        let server = st.license_server.clone();
        self.game_ci.settings = st;
        self.game_ci.branches.update(cx, |t, _| t.text = branches);
        self.game_ci.project_path.update(cx, |t, _| t.text = project);
        self.game_ci.license_server.update(cx, |t, _| t.text = server);
        self.game_ci.preview = None;
        self.game_ci.secrets = None;
        self.game_ci.runs = None;
    }

    fn game_ci_form(&self, cx: &Context<Self>) -> GameCiSettings {
        let mut st = self.game_ci.settings.clone();
        st.branches = self.game_ci.branches.read(cx).text.split(',').map(|b| b.trim().to_owned()).filter(|b| !b.is_empty()).collect();
        st.project_path = self.game_ci.project_path.read(cx).text.trim().trim_matches('/').to_owned();
        st.license_server = self.game_ci.license_server.read(cx).text.trim().to_owned();
        st
    }

    fn game_ci_butler() -> Option<ButlerPin> {
        toolchain_manager::butler_archive_sha256("linux-amd64").map(|sha| ButlerPin { version: toolchain_manager::BUTLER_VERSION.to_owned(), sha256: sha.to_owned() })
    }

    /// Save the form and rebuild the preview (nothing is written to the repo).
    fn game_ci_refresh(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let st = self.game_ci_form(cx);
        self.game_ci.confirm_write = false;
        match st.save(&s.paths.root).and_then(|_| s.game_ci_generate(&st, Self::game_ci_butler())) {
            Ok(g) => {
                self.game_ci.preview_file = self.game_ci.preview_file.min(g.files.len().saturating_sub(1));
                self.game_ci.preview = Some(g);
                self.game_ci.error = None;
                self.game_ci.settings = st;
            }
            Err(e) => {
                self.game_ci.preview = None;
                self.game_ci.error = Some(format!("{e:#}"));
                self.game_ci.settings = st;
            }
        }
        cx.notify();
    }

    fn game_ci_write(&mut self, cx: &mut Context<Self>) {
        let (Some(s), Some(g)) = (self.backend.studio(), self.game_ci.preview.clone()) else { return };
        self.game_ci.confirm_write = false;
        match s.game_ci_write(&g) {
            Ok((files, _)) if files.is_empty() => self.backend.log(Level::Info, "game-ci", "workflow files are already up to date"),
            Ok(_) => {}
            Err(e) => self.game_ci.error = Some(format!("{e:#}")),
        }
        cx.notify();
    }

    fn game_ci_check_secrets(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        self.game_ci.busy = "secrets";
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { s.game_ci_secrets().map_err(|e| format!("{e:#}")) }).await;
            let _ = this.update(cx, |app, cx| {
                app.game_ci.secrets = Some(r);
                app.game_ci.busy = "";
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn game_ci_refresh_runs(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        self.game_ci.busy = "runs";
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { s.game_ci_runs().map_err(|e| format!("{e:#}")) }).await;
            let _ = this.update(cx, |app, cx| {
                app.game_ci.runs = Some(r);
                app.game_ci.busy = "";
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Open a terminal running `gh secret set NAME --repo …` (the user types the value there).
    fn game_ci_set_secret(&mut self, name: &str) {
        let Some(repo) = self.backend.studio().and_then(|s| s.game_ci_repo()) else {
            self.backend.log(Level::Warn, "game-ci", "set the GitHub repo (owner/name) in Ship → GitHub first");
            return;
        };
        let launched = game_ci::secret_set_command(&repo, name).and_then(|cmd| game_ci::terminal_launch(HostOs::current(), &cmd)).and_then(|(prog, args)| {
            std::process::Command::new(&prog).args(&args).spawn().map(|_| ()).map_err(|e| anyhow::anyhow!("could not open a terminal ({prog}): {e}"))
        });
        match launched {
            Ok(()) => self.backend.log(Level::Info, "game-ci", format!("opened a terminal for `gh secret set {name}` — type the value at gh's prompt, then click Check secrets")),
            Err(e) => self.backend.log(Level::Warn, "game-ci", format!("{e:#} — run `gh secret set {name} --repo {repo}` yourself")),
        }
    }

    pub(super) fn game_ci_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let desk = self.nav.sections.clone();
        self.game_ci_load(cx);
        let Some(studio) = self.backend.studio() else {
            return div().text_xs().text_color(rgb(MUTED)).child("Open a Unity project first (Setup tab).").into_any_element();
        };
        let repo = studio.game_ci_repo();
        let itch_ready = studio.ship_settings().publish.itch.configured();
        let ui = &self.game_ci;
        let st = &ui.settings;
        let facts = ui.facts.clone().unwrap_or_default();

        let mut col = div().flex().flex_col().gap_2();
        col = col.child(div().text_xs().text_color(rgb(MUTED)).child(
            "Continuous integration for your game on GitHub Actions (GameCI): every push runs your EditMode + PlayMode tests and builds each target; tags (v1.2.3) can publish a GitHub Release and push to itch.io. The studio only writes the workflow files — your Unity login and keys go into GitHub secrets you set yourself.",
        ));
        // ---------------------------------------------------------------- project facts
        col = col.child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .items_center()
                .child(chip(match &repo { Some(r) => format!("repo {r}"), None => "no GitHub repo set (Ship → GitHub)".into() }, if repo.is_some() { OK } else { WARN }))
                .child(chip(facts.editor_version.clone().map(|v| format!("Unity {v}")).unwrap_or_else(|| "Unity version unknown".into()), if facts.editor_version.is_some() { OK } else { WARN }))
                .child(chip(if facts.lfs { "Git LFS: yes" } else { "Git LFS: no" }, MUTED))
                .child(chip(if facts.il2cpp { "IL2CPP (desktop)" } else { "Mono" }, MUTED))
                .child(chip(if facts.has_tests { "tests found" } else { "no test assemblies yet" }, if facts.has_tests { OK } else { WARN })),
        );

        // ---------------------------------------------------------------- 1. settings
        let mut targets = div().flex().flex_wrap().gap_1();
        for t in BuildTarget::ALL {
            let on = st.targets.iter().any(|x| BuildTarget::parse(x) == Some(t));
            targets = targets.child(button(SharedString::from(format!("gci-t-{}", t.id())), toggle(on, t.label()), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                let ts = &mut this.game_ci.settings.targets;
                if let Some(i) = ts.iter().position(|x| BuildTarget::parse(x) == Some(t)) {
                    ts.remove(i);
                } else {
                    ts.push(t.id().to_owned());
                }
                this.game_ci_refresh(cx);
            })));
        }
        let mut licenses = div().flex().flex_wrap().gap_1();
        for (i, k) in [LicenseKind::Personal, LicenseKind::Pro, LicenseKind::Server].into_iter().enumerate() {
            let on = st.license == k;
            licenses = licenses.child(button(SharedString::from(format!("gci-l{i}")), if on { format!("● {}", k.label()) } else { format!("○ {}", k.label()) }, if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.game_ci.settings.license = k;
                this.game_ci_refresh(cx);
            })));
        }
        let mut modes = div().flex().gap_1();
        for (i, (m, label)) in [(TestMode::All, "EditMode + PlayMode"), (TestMode::EditMode, "EditMode only"), (TestMode::PlayMode, "PlayMode only")].into_iter().enumerate() {
            let on = st.test_mode == m;
            modes = modes.child(button(SharedString::from(format!("gci-m{i}")), label, if on && st.tests { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.game_ci.settings.test_mode = m;
                this.game_ci_refresh(cx);
            })));
        }
        let tri = |v: Option<bool>| match v {
            None => "auto",
            Some(true) => "on",
            Some(false) => "off",
        };
        let next = |v: Option<bool>| match v {
            None => Some(true),
            Some(true) => Some(false),
            Some(false) => None,
        };
        let has_android = st.targets.iter().any(|x| BuildTarget::parse(x) == Some(BuildTarget::Android));
        let mut opts = div().flex().flex_wrap().gap_1();
        opts = opts
            .child(button("gci-tests", toggle(st.tests, "Run tests first"), if st.tests { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                this.game_ci.settings.tests = !this.game_ci.settings.tests;
                this.game_ci_refresh(cx);
            })))
            .child(button("gci-checks", toggle(st.checks, "Test results as a GitHub check"), if st.checks { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                this.game_ci.settings.checks = !this.game_ci.settings.checks;
                this.game_ci_refresh(cx);
            })))
            .child(button("gci-il2cpp", format!("IL2CPP runners: {}", tri(st.il2cpp)), MUTED).on_click(cx.listener(move |this, _, _, cx| {
                this.game_ci.settings.il2cpp = next(this.game_ci.settings.il2cpp);
                this.game_ci_refresh(cx);
            })))
            .child(button("gci-lfs", format!("Git LFS: {}", tri(st.lfs)), MUTED).on_click(cx.listener(move |this, _, _, cx| {
                this.game_ci.settings.lfs = next(this.game_ci.settings.lfs);
                this.game_ci_refresh(cx);
            })))
            .child(button("gci-rel", toggle(st.release, "Release on tags (GitHub Release)"), if st.release { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                this.game_ci.settings.release = !this.game_ci.settings.release;
                this.game_ci_refresh(cx);
            })))
            .child(button("gci-itch", toggle(st.itch, if itch_ready { "Push tags to itch.io" } else { "Push tags to itch.io (set itch user/game in Ship first)" }), if st.itch { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                this.game_ci.settings.itch = !this.game_ci.settings.itch;
                this.game_ci_refresh(cx);
            })))
            .when(has_android, |d| {
                d.child(button("gci-sign", toggle(st.android_signing, "Sign Android builds"), if st.android_signing { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                    this.game_ci.settings.android_signing = !this.game_ci.settings.android_signing;
                    this.game_ci_refresh(cx);
                })))
            });
        col = col
            .child(desk.heading("Configuration", "1 · WHAT CI DOES"))
            .child(div().text_xs().text_color(rgb(MUTED)).child("Build targets (one CI job each):"))
            .child(targets)
            .child(div().text_xs().text_color(rgb(MUTED)).child("Unity license used by CI:"))
            .child(licenses)
            .when(st.license == LicenseKind::Server, |d| d.child(ui.license_server.clone()))
            .child(div().flex().gap_1().items_center().child(div().text_xs().text_color(rgb(MUTED)).child("Tests:")).child(modes))
            .child(opts)
            .child(div().flex().gap_1().child(div().flex_1().child(ui.branches.clone())).child(div().w(px(320.)).child(ui.project_path.clone())))
            .child(div().flex().gap_1().child(primary("gci-gen", "Update preview", ACCENT).on_click(cx.listener(|this, _, _, cx| this.game_ci_refresh(cx)))));
        if let Some(e) = &ui.error {
            col = col.child(div().text_xs().text_color(rgb(ERR)).child(format!("⚠ {e}")));
        }

        // ---------------------------------------------------------------- 2. preview
        col = col.child(desk.heading("Preview", "Preview"));
        match &ui.preview {
            None => col = col.child(div().text_xs().text_color(rgb(MUTED)).child("Pick at least one target, then Update preview.")),
            Some(g) => {
                let changed = game_ci::changed_files(&studio.paths.root, g);
                let mut tabs = div().flex().gap_1().items_center();
                for (i, f) in g.files.iter().enumerate() {
                    let on = i == ui.preview_file;
                    let mark = if changed.contains(&f.path) { " •" } else { " ✓" };
                    tabs = tabs.child(button(SharedString::from(format!("gci-f{i}")), format!("{}{mark}", f.path), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                        this.game_ci.preview_file = i;
                        cx.notify();
                    })));
                }
                col = col.child(tabs).child(div().text_xs().text_color(rgb(MUTED)).child("• = new or different from the file in your repo, ✓ = already up to date"));
                for w in &g.warnings {
                    col = col.child(div().text_xs().text_color(rgb(WARN)).child(format!("⚠ {w}")));
                }
                if let Some(f) = g.files.get(ui.preview_file) {
                    col = col.child(
                        div()
                            .id("gci-yaml")
                            .max_h(px(420.))
                            .overflow_y_scroll()
                            .p_2()
                            .rounded_md()
                            .bg(rgb(PANEL2))
                            .font_family(MONO)
                            .text_xs()
                            .text_color(rgb(TEXT))
                            .children(f.content.lines().map(|l| div().child(if l.is_empty() { " ".to_owned() } else { l.to_owned() }))),
                    );
                }
                if changed.is_empty() {
                    col = col.child(div().text_xs().text_color(rgb(OK)).child("Your repository already has these exact workflow files."));
                } else if !ui.confirm_write {
                    col = col.child(primary("gci-write", format!("Write & commit {} file(s)…", changed.len()), OK).on_click(cx.listener(|this, _, _, cx| {
                        this.game_ci.confirm_write = true;
                        cx.notify();
                    })));
                } else {
                    col = col
                        .child(div().text_xs().text_color(rgb(WARN)).child(format!(
                            "Writes {} and commits only these file(s) on your current branch. Nothing is pushed — push when you're ready and GitHub starts the workflow.",
                            changed.join(", ")
                        )))
                        .child(div().flex().gap_1().child(primary("gci-write-ok", "Write & commit", OK).on_click(cx.listener(|this, _, _, cx| this.game_ci_write(cx)))).child(button("gci-write-no", "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                            this.game_ci.confirm_write = false;
                            cx.notify();
                        }))));
                }
            }
        }

        // ---------------------------------------------------------------- 3. secrets
        let reqs = game_ci::secrets_for(st, &st.build_targets());
        col = col.child(desk.heading("Secrets", "3 · GITHUB SECRETS")).child(div().text_xs().text_color(rgb(MUTED)).child(
            "CI reads these from your repository's Actions secrets. Set secret… opens a terminal running `gh secret set` — you type or paste the value at gh's prompt; the studio never sees it. GitHub withholds secrets from pull requests opened from forks, so their Unity jobs are skipped.",
        ));
        let known = match &ui.secrets {
            Some(Ok(names)) => Some(names.clone()),
            _ => None,
        };
        if reqs.is_empty() {
            col = col.child(div().text_xs().text_color(rgb(OK)).child("No secrets needed for this setup."));
        }
        for r in &reqs {
            let name = r.name;
            let status = match &known {
                Some(k) if k.contains(name) => chip("set ✓", OK),
                Some(_) => chip("missing", ERR),
                None => chip("not checked", MUTED),
            };
            let mut row = div()
                .flex()
                .flex_col()
                .p_1()
                .rounded_md()
                .bg(rgb(PANEL2))
                .child(div().flex().gap_1().items_center().child(chip(name, ACCENT)).child(status).child(div().flex_1().text_xs().text_color(rgb(TEXT)).child(r.why.clone())).child(
                    button(SharedString::from(format!("gci-set-{name}")), "Set secret…", if repo.is_some() { OK } else { MUTED }).on_click(cx.listener(move |this, _, _, _| this.game_ci_set_secret(name))),
                ))
                .child(div().text_xs().text_color(rgb(MUTED)).child(r.how.clone()));
            if r.from_file && name == "UNITY_LICENSE" {
                if let Some(rp) = &repo {
                    if let Ok(hint) = game_ci::secret_from_file_hint(rp, name, HostOs::current()) {
                        let h2 = hint.clone();
                        row = row.child(
                            div()
                                .flex()
                                .gap_1()
                                .items_center()
                                .child(div().flex_1().font_family(MONO).text_xs().text_color(rgb(MUTED)).truncate().child(format!("or from the file: {hint}")))
                                .child(button(SharedString::from(format!("gci-cp-{name}")), "Copy", MUTED).on_click(cx.listener(move |_, _, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(h2.clone()))))),
                        );
                    }
                }
            }
            col = col.child(row);
        }
        col = col.child(div().flex().gap_1().items_center().child(button("gci-sec-check", if ui.busy == "secrets" { "Checking…" } else { "Check secrets (gh secret list)" }, ACCENT).on_click(cx.listener(|this, _, _, cx| this.game_ci_check_secrets(cx)))));
        if let Some(Err(e)) = &ui.secrets {
            col = col.child(div().text_xs().text_color(rgb(WARN)).child(format!("⚠ {e}")));
        }

        // ---------------------------------------------------------------- 4. runs
        col = col.child(desk.heading("Run history", "Run history")).child(div().flex().gap_1().child(button("gci-runs", if ui.busy == "runs" { "Loading…" } else { "Refresh runs (gh run list)" }, ACCENT).on_click(cx.listener(|this, _, _, cx| this.game_ci_refresh_runs(cx)))));
        match &ui.runs {
            None => col = col.child(div().text_xs().text_color(rgb(MUTED)).child("Read-only: shows the last runs of game-ci.yml with a badge per job (needs `gh auth login`).")),
            Some(Err(e)) => col = col.child(div().text_xs().text_color(rgb(WARN)).child(format!("⚠ {e}"))),
            Some(Ok((runs, jobs))) if runs.is_empty() => {
                let _ = jobs;
                col = col.child(div().text_xs().text_color(rgb(MUTED)).child("No runs yet — commit the workflow, push the branch, and refresh."));
            }
            Some(Ok((runs, jobs))) => {
                for (i, r) in runs.iter().enumerate() {
                    let b = Badge::of(&r.status, &r.conclusion);
                    let url = r.url.clone();
                    col = col.child(
                        div()
                            .id(SharedString::from(format!("gci-run{i}")))
                            .flex()
                            .gap_1()
                            .items_center()
                            .cursor_pointer()
                            .child(chip(b.label(), badge_color(b)))
                            .child(div().flex_1().truncate().text_xs().text_color(rgb(TEXT)).child(format!("{} · {} · {}", r.display_title, r.head_branch, r.event)))
                            .child(div().text_xs().text_color(rgb(MUTED)).child(r.created_at.replace('T', " ").trim_end_matches('Z').to_owned()))
                            .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))),
                    );
                    if i == 0 && !jobs.is_empty() {
                        let mut jrow = div().flex().flex_wrap().gap_1().pl_4();
                        for j in jobs {
                            let jb = Badge::of(&j.status, &j.conclusion);
                            jrow = jrow.child(chip(format!("{} — {}", j.name, jb.label()), badge_color(jb)));
                        }
                        col = col.child(jrow);
                    }
                }
            }
        }
        col = col.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
            "Pinned actions: {}. Steam uploads stay in Ship → Publish (steamcmd needs your Steam Guard login).",
            game_ci::PINS.iter().map(|p| format!("{}@{}", p.repo, p.tag)).collect::<Vec<_>>().join(", ")
        )));
        col.into_any_element()
    }
}
