//! Settings → Plugins: discover project/machine plugins, enable them per project, review and
//! allow the exact commands a plugin runs (per machine, tied to its content hash), and add
//! plugins from a local folder or zip (no remote fetch).

use super::StudioApp;
use crate::widgets::{button, chip, primary, section, theme::*};
use gpui::{div, prelude::*, rgb, Context, PathPromptOptions, SharedString};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use studio_core::events::Level;
use studio_core::plugins::{self as pl, Discovery, Plugin, Scope};

#[derive(Default)]
pub struct PluginsUi {
    cache: Option<(Instant, PathBuf, Discovery, BTreeSet<String>)>,
    /// Plugin whose commands are shown for review before "Allow".
    confirm: Option<String>,
}

impl StudioApp {
    fn plugin_state(&mut self, root: &PathBuf) -> (Discovery, BTreeSet<String>) {
        let stale = match &self.plugins_ui.cache {
            Some((t, r, _, _)) => r != root || t.elapsed() > Duration::from_secs(3),
            None => true,
        };
        if stale {
            let d = pl::discover(root);
            let enabled = pl::project_settings(root).enabled;
            self.plugins_ui.cache = Some((Instant::now(), root.clone(), d, enabled));
        }
        let (_, _, d, e) = self.plugins_ui.cache.as_ref().unwrap();
        (d.clone(), e.clone())
    }

    fn import_plugin(&mut self, root: PathBuf, scope: Scope, zip: bool, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: zip,
            directories: !zip,
            multiple: false,
            prompt: Some(if zip { "Select the plugin .zip".into() } else { "Select the plugin folder (with plugin.toml)".into() }),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(src) = paths.into_iter().next() {
                    let _ = this.update(cx, |app, cx| {
                        let dest = match scope {
                            Scope::Project => Some(pl::project_dir(&root)),
                            Scope::Machine => pl::machine_dir(),
                        };
                        match dest.map(|d| pl::import(&src, &d)) {
                            Some(Ok(dir)) => {
                                let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                                app.backend.log(Level::Info, "plugins", format!("added {name} to {} — enable it below", dir.display()));
                            }
                            Some(Err(e)) => app.backend.log(Level::Error, "plugins", format!("{e:#}")),
                            None => app.backend.log(Level::Error, "plugins", "no studio data folder on this machine"),
                        }
                        app.plugins_ui.cache = None;
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    pub(super) fn plugins_section(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(root) = self.backend.studio().map(|s| s.paths.root.clone()) else {
            return div().child(section("PLUGINS")).child(div().text_xs().text_color(rgb(MUTED)).child("Open a project to manage its plugins.")).into_any_element();
        };
        let (disc, enabled) = self.plugin_state(&root);
        let consent = self.backend.config().plugin_consent;
        let confirm = self.plugins_ui.confirm.clone();
        let mut list = div().flex().flex_col().gap_2();
        if disc.plugins.is_empty() {
            list = list.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "No plugins yet. Put one in {}/<name>/plugin.toml (shared with the project) or this machine's {} — see docs/plugins.md.",
                pl::PROJECT_DIR,
                pl::machine_dir().map(|d| d.display().to_string()).unwrap_or_default()
            )));
        }
        for p in disc.plugins.clone() {
            list = list.child(self.plugin_card(&root, &p, enabled.contains(p.name()), &consent, confirm.as_deref() == Some(p.name()), cx));
        }
        for name in enabled.iter().filter(|n| !disc.plugins.iter().any(|p| p.name() == n.as_str())) {
            list = list.child(div().text_xs().text_color(rgb(WARN)).child(format!("`{name}` is enabled in project.toml but not installed on this machine")));
        }
        for e in &disc.errors {
            list = list.child(div().text_xs().text_color(rgb(ERR)).child(format!("{}: {}", e.dir.display(), e.message)));
        }
        let (r1, r2, r3, r4) = (root.clone(), root.clone(), root.clone(), root.clone());
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section("PLUGINS (custom roles · tools · merge gates · skills)"))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(button("pl-add-pf", "+ Folder → this project", ACCENT).on_click(cx.listener(move |this, _, _, cx| this.import_plugin(r1.clone(), Scope::Project, false, cx))))
                    .child(button("pl-add-pz", "+ Zip → this project", ACCENT).on_click(cx.listener(move |this, _, _, cx| this.import_plugin(r2.clone(), Scope::Project, true, cx))))
                    .child(button("pl-add-mf", "+ Folder → this machine", MUTED).on_click(cx.listener(move |this, _, _, cx| this.import_plugin(r3.clone(), Scope::Machine, false, cx))))
                    .child(button("pl-add-mz", "+ Zip → this machine", MUTED).on_click(cx.listener(move |this, _, _, cx| this.import_plugin(r4.clone(), Scope::Machine, true, cx)))),
            )
            .child(list)
            .into_any_element()
    }

    fn plugin_card(&mut self, root: &std::path::Path, p: &Plugin, on: bool, consent: &std::collections::BTreeMap<String, String>, confirming: bool, cx: &mut Context<Self>) -> gpui::AnyElement {
        let name = p.name().to_owned();
        let (state, color) = if !p.needs_consent() {
            ("runs no code", MUTED)
        } else if p.consented(consent) {
            ("allowed on this machine", OK)
        } else if consent.contains_key(&name) {
            ("changed since you allowed it — review again", WARN)
        } else {
            ("runs commands — needs your OK", WARN)
        };
        let m = &p.manifest;
        let mut lines: Vec<String> = vec![];
        for r in &m.roles {
            lines.push(format!("role {} — {} (base {}{})", p.persona_id(r), r.title, r.base, if r.worktree { "" } else { ", read-only" }));
        }
        for t in &m.tools {
            lines.push(format!("tool {} → {}", t.name, if t.roles.is_empty() { "its roles".into() } else { t.roles.join(", ") }));
        }
        for g in &m.gates {
            lines.push(format!("gate {} in {}", g.name, if g.roles.is_empty() { "every role worktree".into() } else { g.roles.join(", ") }));
        }
        for s in &m.skills {
            lines.push(format!("skill {}", s.path));
        }
        let mut card = div()
            .p_2()
            .rounded_md()
            .bg(rgb(PANEL2))
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().text_color(rgb(TEXT)).child(format!("{} {}", name, m.version)))
                    .child(chip(match p.scope {
                        Scope::Project => "project",
                        Scope::Machine => "this machine",
                    }, MUTED))
                    .child(chip(state, color))
                    .child(div().flex_1())
                    .child({
                        let (r, n) = (root.to_path_buf(), name.clone());
                        button(SharedString::from(format!("pl-en-{name}")), if on { "● Enabled for this project" } else { "○ Enable for this project" }, if on { ACCENT } else { MUTED })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                match pl::set_enabled(&r, &n, !on) {
                                    Ok(()) => this.backend.log(Level::Info, "plugins", format!("{n} {} (applies to new agent threads)", if on { "disabled" } else { "enabled" })),
                                    Err(e) => this.backend.log(Level::Error, "plugins", format!("{e:#}")),
                                }
                                this.plugins_ui.cache = None;
                                cx.notify();
                            }))
                    }),
            )
            .when(!m.description.is_empty(), |c| c.child(div().text_xs().text_color(rgb(MUTED)).child(m.description.clone())))
            .children(lines.into_iter().map(|l| div().text_xs().font_family(MONO).text_color(rgb(TEXT)).child(l)))
            .child(div().text_xs().text_color(rgb(MUTED)).truncate().child(p.dir.display().to_string()));
        if p.needs_consent() {
            if confirming {
                let mut review = div().p_2().rounded_md().border_1().border_color(rgb(WARN)).flex().flex_col().gap_1().child(div().text_xs().text_color(rgb(WARN)).child(
                    "These commands run as you (outside the Codex sandbox) when agents call the tools or the merge queue runs the gates:",
                ));
                for c in p.commands() {
                    review = review.child(div().text_xs().font_family(MONO).text_color(rgb(TEXT)).child(c));
                }
                let (n, h) = (name.clone(), p.hash.clone());
                review = review.child(
                    div()
                        .flex()
                        .gap_1()
                        .child(primary(SharedString::from(format!("pl-allow-{name}")), "Allow on this machine", OK).on_click(cx.listener(move |this, _, _, cx| {
                            let mut c = this.backend.config();
                            c.plugin_consent.insert(n.clone(), h.clone());
                            this.backend.save_config(c.clone());
                            this.settings.draft.plugin_consent = c.plugin_consent;
                            this.plugins_ui.confirm = None;
                            this.backend.log(Level::Info, "plugins", format!("allowed {n} (content {}…) on this machine", &h[..12]));
                            cx.notify();
                        })))
                        .child(button(SharedString::from(format!("pl-cancel-{name}")), "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                            this.plugins_ui.confirm = None;
                            cx.notify();
                        }))),
                );
                card = card.child(review);
            } else if p.consented(consent) {
                let n = name.clone();
                card = card.child(button(SharedString::from(format!("pl-revoke-{name}")), "Revoke on this machine", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                    let mut c = this.backend.config();
                    c.plugin_consent.remove(&n);
                    this.backend.save_config(c.clone());
                    this.settings.draft.plugin_consent = c.plugin_consent;
                    cx.notify();
                })));
            } else {
                let n = name.clone();
                card = card.child(primary(SharedString::from(format!("pl-review-{name}")), "Review commands & allow…", WARN).on_click(cx.listener(move |this, _, _, cx| {
                    this.plugins_ui.confirm = Some(n.clone());
                    cx.notify();
                })));
            }
        }
        card.into_any_element()
    }
}

/// Plugin gate results on the feature card (+ "re-run" after a failure).
pub(super) fn gate_results(results: &[pl::GateResult], failed: bool, cx: &mut Context<StudioApp>) -> gpui::AnyElement {
    let mut d = div().flex().flex_col().gap_1();
    for r in results {
        d = d.child(
            div()
                .flex()
                .flex_col()
                .child(div().text_xs().text_color(rgb(if r.ok { OK } else { ERR })).child(format!(
                    "{} plugin gate {}/{} in {} ({} ms)",
                    if r.ok { "✓" } else { "✖" },
                    r.plugin,
                    r.gate,
                    r.role,
                    r.duration_ms
                )))
                .when(!r.ok && !r.output.is_empty(), |e| e.child(div().text_xs().font_family(MONO).text_color(rgb(MUTED)).child(r.output.clone()))),
        );
    }
    if failed {
        d = d.child(button("rerun-merge", "↻ Re-run merge queue (after fixing)", ACCENT).on_click(cx.listener(|this, _, _, cx| {
            if let (Some(s), Some(idea)) = (this.backend.studio(), this.model.selected_idea.clone()) {
                this.backend.spawn("merge-queue", async move {
                    s.rerun_merge_queue(idea);
                    Ok(())
                });
            }
            cx.notify();
        })));
    }
    d.into_any_element()
}
