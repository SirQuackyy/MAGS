//! Settings → Runners: add remote machines reached over your own OpenSSH, probe them, check and
//! trust host keys explicitly, choose where builds / tests / agent roles run, per-task "Run on",
//! and cancel remote operations in flight.

use super::StudioApp;
use crate::widgets::{button, chip, dot, primary, section, theme::*, TextInput};
use gpui::{div, prelude::*, rgb, Context, Entity, SharedString};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use studio_core::build_targets::BuildTarget;
use studio_core::dag::TaskStatus;
use studio_core::engine::runners::{self, HostKeyCheck};
use studio_core::events::Level;
use studio_core::remote::{Runner, TestPlatform};
use studio_core::roles::{Role, ALL_ROLES};

#[derive(Debug, Clone, Default)]
pub struct RunnerStatus {
    pub busy: Option<&'static str>,
    pub message: Option<(bool, String)>,
    pub host_key: Option<HostKeyCheck>,
}

pub struct RunnersUi {
    name: Entity<TextInput>,
    target: Entity<TextInput>,
    port: Entity<TextInput>,
    workdir: Entity<TextInput>,
    status: Arc<Mutex<HashMap<String, RunnerStatus>>>,
    /// Probe results waiting to be merged into the machine config (done on the UI thread).
    probed: Arc<Mutex<Vec<Runner>>>,
    error: Option<String>,
}

fn input(cx: &mut Context<StudioApp>, placeholder: &str) -> Entity<TextInput> {
    cx.new(|cx| TextInput::new(cx, placeholder, false))
}

impl RunnersUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        Self {
            name: input(cx, "Name (e.g. buildbox)"),
            target: input(cx, "ssh destination: user@host or ~/.ssh/config alias"),
            port: input(cx, "Port (empty = 22 / ssh config)"),
            workdir: input(cx, "Folder on the runner (absolute, e.g. /home/me/studio-runner)"),
            status: Default::default(),
            probed: Default::default(),
            error: None,
        }
    }
}

/// Roles whose agents may run on a runner (own worktree, no Tier-2 asset submissions).
pub fn remote_capable_roles() -> Vec<Role> {
    ALL_ROLES.iter().copied().filter(|r| r.needs_worktree() && !r.produces_assets()).collect()
}

impl StudioApp {
    fn set_runner_status(&self, name: &str, f: impl FnOnce(&mut RunnerStatus)) {
        let mut g = self.runners_ui.status.lock().unwrap();
        f(g.entry(name.to_owned()).or_default());
    }

    fn save_runners(&mut self, runners: studio_core::remote::RunnersConfig) {
        let mut c = self.backend.config();
        c.runners = runners;
        match c.validate() {
            Ok(()) => {
                self.backend.save_config(c.clone());
                self.settings.draft.runners = c.runners;
                self.runners_ui.error = None;
            }
            Err(e) => self.runners_ui.error = Some(format!("{e:#}")),
        }
    }

    fn add_runner(&mut self, cx: &mut Context<Self>) {
        let read = |e: &Entity<TextInput>, cx: &mut Context<Self>| e.read(cx).text.trim().to_owned();
        let port = read(&self.runners_ui.port, cx);
        let port = if port.is_empty() {
            None
        } else {
            match port.parse::<u16>() {
                Ok(p) => Some(p),
                Err(_) => {
                    self.runners_ui.error = Some(format!("port `{port}` is not a number"));
                    return;
                }
            }
        };
        let r = Runner { name: read(&self.runners_ui.name, cx), target: read(&self.runners_ui.target, cx), port, workdir: read(&self.runners_ui.workdir, cx).replace('\\', "/"), enabled: false, ..Default::default() };
        if let Err(e) = r.validate() {
            self.runners_ui.error = Some(format!("{e:#}"));
            return;
        }
        let mut rc = self.backend.config().runners;
        if rc.get(&r.name).is_some() {
            self.runners_ui.error = Some(format!("a runner named `{}` already exists", r.name));
            return;
        }
        self.backend.log(Level::Info, "runners", format!("added runner `{}` ({}) — disabled until you probe and enable it", r.name, r.target));
        rc.runners.push(r);
        self.save_runners(rc);
        for e in [&self.runners_ui.name, &self.runners_ui.target, &self.runners_ui.port, &self.runners_ui.workdir] {
            e.update(cx, |t, _| t.text.clear());
        }
    }

    fn probe_runner(&mut self, name: String) {
        let rc = self.backend.config().runners;
        let Some(r) = rc.get(&name).cloned() else { return };
        self.set_runner_status(&name, |s| {
            s.busy = Some("probing…");
            s.message = None;
        });
        let (status, probed) = (self.runners_ui.status.clone(), self.runners_ui.probed.clone());
        self.backend.rt.spawn(async move {
            let res = runners::probe(&rc, &r).await;
            let mut g = status.lock().unwrap();
            let st = g.entry(name.clone()).or_default();
            st.busy = None;
            match res {
                Ok(p) => {
                    st.message = Some((true, format!("probed: {}", p.summary())));
                    probed.lock().unwrap().push(p);
                }
                Err(e) => st.message = Some((false, format!("{e:#}"))),
            }
        });
    }

    fn check_host_key(&mut self, name: String) {
        let rc = self.backend.config().runners;
        let Some(r) = rc.get(&name).cloned() else { return };
        self.set_runner_status(&name, |s| s.busy = Some("checking host key…"));
        let status = self.runners_ui.status.clone();
        self.backend.rt.spawn(async move {
            let res = runners::host_key_check(&rc, &r).await;
            let mut g = status.lock().unwrap();
            let st = g.entry(name).or_default();
            st.busy = None;
            match res {
                Ok(c) if c.already_known => {
                    st.message = Some((true, format!("{} is already in {} — nothing to trust", c.hostname, c.known_hosts.display())));
                    st.host_key = None;
                }
                Ok(c) => st.host_key = Some(c),
                Err(e) => st.message = Some((false, format!("{e:#}"))),
            }
        });
    }

    fn run_remote(&mut self, name: String, what: &'static str) {
        let Some(s) = self.backend.studio() else {
            self.backend.log(Level::Warn, "runners", "open a project first");
            return;
        };
        let idea = self.model.selected_idea.clone().filter(|i| self.model.ideas.get(i).is_some_and(|v| v.merge.is_none()));
        let status = self.runners_ui.status.clone();
        self.set_runner_status(&name, |st| {
            st.busy = Some(if what == "build" { "building…" } else { "running tests…" });
            st.message = None;
        });
        self.backend.rt.spawn(async move {
            let msg = if what == "build" {
                s.remote_build(name.clone(), idea, BuildTarget::host(), true).await.map(|p| format!("build copied back to {}", p.display()))
            } else {
                s.remote_tests(name.clone(), idea, TestPlatform::EditMode).await.map(|c| format!("EditMode tests: {} passed, {} failed, {} skipped", c.passed, c.failed, c.skipped))
            };
            let mut g = status.lock().unwrap();
            let st = g.entry(name).or_default();
            st.busy = None;
            st.message = Some(match msg {
                Ok(m) => (true, m),
                Err(e) => (false, format!("{e:#}")),
            });
        });
    }

    pub(super) fn runners_section(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        // merge finished probes into the config (UI thread owns config.toml)
        let probed: Vec<Runner> = std::mem::take(&mut *self.runners_ui.probed.lock().unwrap());
        if !probed.is_empty() {
            let mut rc = self.backend.config().runners;
            for p in probed {
                if let Some(r) = rc.get_mut(&p.name) {
                    let enabled = r.enabled;
                    *r = Runner { enabled, ..p };
                }
            }
            self.save_runners(rc);
        }
        let rc = self.backend.config().runners;
        let status = self.runners_ui.status.lock().unwrap().clone();
        let mut rows = vec![];
        for (i, r) in rc.runners.iter().enumerate() {
            let st = status.get(&r.name).cloned().unwrap_or_default();
            let i = i as u64;
            let (n1, n2, n3, n4, n5, n6, n7) = (r.name.clone(), r.name.clone(), r.name.clone(), r.name.clone(), r.name.clone(), r.name.clone(), r.name.clone());
            let probed = r.probed_ms.is_some();
            let mut row = div()
                .flex()
                .flex_col()
                .gap_1()
                .p_1()
                .rounded_md()
                .bg(rgb(PANEL2))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(dot(if r.enabled && probed { OK } else if r.enabled { WARN } else { MUTED }))
                        .child(div().text_xs().font_weight(gpui::FontWeight::BOLD).text_color(rgb(TEXT)).child(r.name.clone()))
                        .child(div().text_xs().font_family(MONO).text_color(rgb(MUTED)).child(format!("{}{} : {}", r.target, r.port.map(|p| format!(" -p {p}")).unwrap_or_default(), r.workdir)))
                        .child(div().flex_1())
                        .when_some(st.busy, |d, b| d.child(chip(b, ACCENT)))
                        .child(button(("rn-en", i), if r.enabled { "● enabled" } else { "○ disabled" }, if r.enabled { OK } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                            let mut rc = this.backend.config().runners;
                            if let Some(r) = rc.get_mut(&n1) {
                                r.enabled = !r.enabled;
                            }
                            this.save_runners(rc);
                            cx.notify();
                        })))
                        .child(button(("rn-probe", i), "Probe", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                            this.probe_runner(n2.clone());
                            cx.notify();
                        })))
                        .child(button(("rn-hk", i), "Check host key", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                            this.check_host_key(n3.clone());
                            cx.notify();
                        })))
                        .when(r.enabled && probed, |d| {
                            d.child(button(("rn-build", i), format!("Build {} here", BuildTarget::host().label()), ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                                this.run_remote(n4.clone(), "build");
                                cx.notify();
                            })))
                            .child(button(("rn-test", i), "Run EditMode tests here", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                                this.run_remote(n5.clone(), "tests");
                                cx.notify();
                            })))
                        })
                        .child(button(("rn-rm", i), "Remove", ERR).on_click(cx.listener(move |this, _, _, cx| {
                            let mut rc = this.backend.config().runners;
                            rc.runners.retain(|r| r.name != n6);
                            if rc.policy.builds.as_deref() == Some(n6.as_str()) {
                                rc.policy.builds = None;
                            }
                            if rc.policy.tests.as_deref() == Some(n6.as_str()) {
                                rc.policy.tests = None;
                            }
                            rc.policy.agents.retain(|_, v| v != &n6);
                            this.save_runners(rc);
                            cx.notify();
                        }))),
                )
                .child(div().pl_4().text_xs().text_color(rgb(MUTED)).child(r.summary()));
            if let Some((ok, m)) = &st.message {
                row = row.child(div().pl_4().text_xs().text_color(rgb(if *ok { OK } else { ERR })).child(m.clone()));
            }
            if let Some(hk) = &st.host_key {
                let hk2 = hk.clone();
                let mut fp = div().pl_4().flex().flex_col().gap_1().child(div().text_xs().text_color(rgb(WARN)).child(format!(
                    "{}:{} is not in {}. Compare these fingerprints with the runner (`ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub` on it) before trusting:",
                    hk.hostname,
                    hk.port,
                    hk.known_hosts.display()
                )));
                for f in &hk.fingerprints {
                    fp = fp.child(div().text_xs().font_family(MONO).text_color(rgb(TEXT)).child(f.clone()));
                }
                fp = fp.child(
                    div()
                        .flex()
                        .gap_1()
                        .child(primary(("rn-trust", i), "Fingerprints match — trust this host", WARN).on_click(cx.listener(move |this, _, _, cx| {
                            match runners::trust_host_key(&hk2) {
                                Ok(n) => {
                                    this.backend.log(Level::Info, "runners", format!("added {n} host key(s) for {} to {}", hk2.hostname, hk2.known_hosts.display()));
                                    this.set_runner_status(&hk2.runner, |s| {
                                        s.host_key = None;
                                        s.message = Some((true, "host key trusted — Probe next".into()));
                                    });
                                }
                                Err(e) => this.backend.log(Level::Error, "runners", format!("{e:#}")),
                            }
                            cx.notify();
                        })))
                        .child(button(("rn-untrust", i), "Don't trust", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                            this.set_runner_status(&n7, |s| s.host_key = None);
                            cx.notify();
                        }))),
                );
                row = row.child(fp);
            }
            rows.push(row);
        }

        // policy pickers
        let names: Vec<String> = rc.runners.iter().filter(|r| r.enabled).map(|r| r.name.clone()).collect();
        let pick_row = |id: &'static str, label: &str, current: Option<String>, set: fn(&mut studio_core::remote::RunnersConfig, Option<String>), cx: &mut Context<Self>| {
            let mut d = div().flex().flex_wrap().items_center().gap_1().child(div().w_40().text_xs().text_color(rgb(TEXT)).child(label.to_owned()));
            for (j, opt) in std::iter::once(None).chain(names.iter().cloned().map(Some)).enumerate() {
                let on = current == opt;
                let label = opt.clone().unwrap_or_else(|| "This machine".into());
                let o = opt.clone();
                d = d.child(button(SharedString::from(format!("{id}-{j}")), label, if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                    let mut rc = this.backend.config().runners;
                    set(&mut rc, o.clone());
                    this.save_runners(rc);
                    cx.notify();
                })));
            }
            d
        };
        let builds_row = pick_row("rp-b", "Builds run on", rc.policy.builds.clone(), |c, v| c.policy.builds = v, cx);
        let tests_row = pick_row("rp-t", "Remote tests run on", rc.policy.tests.clone(), |c, v| c.policy.tests = v, cx);
        let mut role_rows = vec![];
        for role in remote_capable_roles() {
            let cur = rc.policy.agents.get(&role).cloned();
            let mut d = div().flex().flex_wrap().items_center().gap_1().child(div().w_40().text_xs().text_color(rgb(TEXT)).child(format!("{} agents", role.display_name())));
            for (j, opt) in std::iter::once(None).chain(names.iter().cloned().map(Some)).enumerate() {
                let on = cur == opt;
                let o = opt.clone();
                d = d.child(button(SharedString::from(format!("rp-r-{}-{j}", role.dir())), opt.clone().unwrap_or_else(|| "This machine".into()), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                    let mut rc = this.backend.config().runners;
                    match &o {
                        Some(n) => {
                            rc.policy.agents.insert(role, n.clone());
                        }
                        None => {
                            rc.policy.agents.remove(&role);
                        }
                    }
                    this.save_runners(rc);
                    cx.notify();
                })));
            }
            role_rows.push(d);
        }

        // per-task "Run on" for the selected feature
        let mut task_rows = vec![];
        if let (Some(s), Some(idea)) = (self.backend.studio(), self.model.selected_idea.clone()) {
            let nodes = self.model.ideas.get(&idea).map(|v| v.nodes.clone()).unwrap_or_default();
            for (k, n) in nodes.into_iter().filter(|n| remote_capable_roles().contains(&n.role) && !matches!(n.status, TaskStatus::Done | TaskStatus::Cancelled)).enumerate() {
                let choice = s.task_run_on(&idea, &n.id);
                let mut d = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(div().w_64().truncate().text_xs().text_color(rgb(TEXT)).child(format!("{} — {}", n.role.display_name(), n.title)));
                for (j, opt) in [None, Some("local".to_owned())].into_iter().chain(names.iter().cloned().map(Some)).enumerate() {
                    let on = choice == opt;
                    let label = match &opt {
                        None => "Policy".to_owned(),
                        Some(l) if l == "local" => "Local".to_owned(),
                        Some(r) => r.clone(),
                    };
                    let (s2, idea2, task2, o) = (s.clone(), idea.clone(), n.id.clone(), opt.clone());
                    d = d.child(button(SharedString::from(format!("ro-{k}-{j}")), label, if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                        if let Err(e) = s2.set_task_run_on(&idea2, &task2, o.as_deref()) {
                            this.backend.log(Level::Error, "runners", format!("{e:#}"));
                        }
                        cx.notify();
                    })));
                }
                task_rows.push(d);
            }
        }

        // operations in flight
        let ops = self.backend.studio().map(|s| s.runner_ops()).unwrap_or_default();
        let op_rows: Vec<_> = ops
            .into_iter()
            .map(|o| {
                let id = o.id;
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(chip(o.runner.clone(), ACCENT))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(format!("{}{}", o.what, o.pid.map(|p| format!(" (remote pid {p})")).unwrap_or_default())))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} s", (studio_core::db::now_ms() - o.started_ms) / 1000)))
                    .child(button(("rn-cancel", id), "Cancel", ERR).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(s) = this.backend.studio() {
                            s.cancel_runner_op(id);
                        }
                        cx.notify();
                    })))
            })
            .collect();

        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section("REMOTE RUNNERS (ssh)"))
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Hand builds, Unity tests and Unity Systems / QA agent work to a stronger machine over your own ssh keys, agent and ~/.ssh/config. \
                 Host keys are always verified, nothing is forwarded, nothing listens, and a runner does nothing until you enable it. \
                 The runner needs git and the project's Unity Editor; agent work also needs codex signed in there (`codex login`) and, for the studio's Unity tools, gamedev-studio-mcp. \
                 Your local secrets are never sent. Git LFS files are not synced.",
            ))
            .children(rows)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(div().w_40().child(self.runners_ui.name.clone()))
                    .child(div().w_64().child(self.runners_ui.target.clone()))
                    .child(div().w_32().child(self.runners_ui.port.clone()))
                    .child(div().w_80().child(self.runners_ui.workdir.clone()))
                    .child(button("rn-add", "Add runner", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        this.add_runner(cx);
                        cx.notify();
                    }))),
            )
            .when_some(self.runners_ui.error.clone(), |d, e| d.child(div().text_xs().text_color(rgb(ERR)).child(e)))
            .when(!names.is_empty(), |d| d.child(builds_row).child(tests_row).children(role_rows))
            .when(!task_rows.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("Run on — tasks of the selected feature:")).children(task_rows))
            .when(!op_rows.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("Running on runners:")).children(op_rows))
    }
}
