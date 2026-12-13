//! Progression tab: `Design/progression.toml` (quests, areas, gates, items, abilities) →
//! reachability / cycle / soft-lock findings, the critical path, the ability-gate order and
//! the graph.

use super::graph_view::graph_view;
use super::narrative::finding_row;
use super::StudioApp;
use crate::widgets::{button, chip, primary, theme::*};
use gpui::{div, prelude::*, rgb, Context, SharedString};
use studio_core::events::Level;
use studio_core::narrative::graph::Severity;
use studio_core::progression::{self, ProgressionReport};

#[derive(Default)]
pub struct ProgressionUi {
    report: Option<ProgressionReport>,
    exists: bool,
    error: Option<String>,
    loaded: bool,
    selected: Option<String>,
}

enum Loaded {
    Missing,
    Bad(String),
    Ok(Box<ProgressionReport>),
}

impl StudioApp {
    fn progression_reload(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let root = s.paths.root.clone();
        self.run_bg(
            "progression",
            async move {
                Ok(tokio::task::spawn_blocking(move || match progression::Model::load(&root) {
                    Ok(None) => Loaded::Missing,
                    Ok(Some(m)) => Loaded::Ok(Box::new(progression::analyze(&m))),
                    Err(e) => Loaded::Bad(format!("{e:#}")),
                })
                .await?)
            },
            cx,
            |app, l: Loaded| {
                let ui = &mut app.progression_ui;
                match l {
                    Loaded::Missing => {
                        ui.exists = false;
                        ui.error = None;
                        ui.report = None;
                    }
                    Loaded::Bad(e) => {
                        ui.exists = true;
                        ui.error = Some(e);
                        ui.report = None;
                    }
                    Loaded::Ok(r) => {
                        ui.exists = true;
                        ui.error = None;
                        ui.report = Some(*r);
                    }
                }
            },
        );
    }

    pub(super) fn progression_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let desk = self.nav.sections.clone();
        if !self.progression_ui.loaded {
            self.progression_ui.loaded = true;
            self.progression_reload(cx);
        }
        let ui = &self.progression_ui;
        let has_project = self.backend.studio().is_some();
        let selected = ui.selected.clone();
        let mut root = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "{} — areas, connections/gates, items, abilities, flags and quests. The check finds unreachable content, circular requirements and soft-locks, and lists the critical path and the ability-gate order. Agents run the same check with progression_check. See docs/narrative.md.",
                progression::MODEL_FILE
            )))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .items_center()
                    .child(button("pg-reload", "Re-check", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.progression_reload(cx);
                        cx.notify();
                    })))
                    .when(has_project && !ui.exists, |d| {
                        d.child(primary("pg-template", "Create template", OK).on_click(cx.listener(|this, _, _, cx| {
                            if let Some(s) = this.backend.studio() {
                                match progression::create_template(&s.paths.root) {
                                    Ok(_) => this.backend.log(Level::Info, "progression", format!("created {} — replace the example areas and quests with yours", progression::MODEL_FILE)),
                                    Err(e) => this.backend.log(Level::Error, "progression", format!("{e:#}")),
                                }
                                this.progression_reload(cx);
                            }
                            cx.notify();
                        })))
                    }),
            );
        if !has_project {
            return root.child(div().text_xs().text_color(rgb(MUTED)).child("Open a project first."));
        }
        if !ui.exists {
            return root.child(div().text_xs().text_color(rgb(MUTED)).child(format!("No {} yet — Create template writes a small example to start from.", progression::MODEL_FILE)));
        }
        if let Some(e) = &ui.error {
            return root.child(div().text_xs().text_color(rgb(ERR)).child(e.clone()));
        }
        let Some(r) = ui.report.clone() else {
            return root.child(div().text_xs().text_color(rgb(MUTED)).child("Checking…"));
        };
        let errors = r.findings.iter().filter(|f| f.severity == Severity::Error).count();
        let warnings = r.findings.iter().filter(|f| f.severity == Severity::Warning).count();
        root = root.child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .child(chip(r.goal.clone().map(|g| format!("goal {g}")).unwrap_or_else(|| "no goal".into()), ACCENT))
                .child(chip(if r.goal_reachable { "goal reachable" } else { "goal NOT reachable" }, if r.goal_reachable { OK } else { ERR }))
                .when(errors > 0, |d| d.child(chip(format!("{errors} error(s)"), ERR)))
                .when(warnings > 0, |d| d.child(chip(format!("{warnings} warning(s)"), WARN)))
                .when(errors == 0 && warnings == 0, |d| d.child(chip("no soft-locks found", OK))),
        );
        root = root
            .child(desk.heading("Graph", "Graph"))
            .child(graph_view("pg-graph", &r.graph, 300.0, selected.as_deref(), |app: &mut StudioApp, id| app.progression_ui.selected = Some(id), cx));
        if let Some(sel) = &selected {
            let wave = r.waves.get(sel).map(|w| format!("available in wave {w}")).unwrap_or_else(|| "never available".into());
            root = root.child(div().text_xs().text_color(rgb(ACCENT)).child(format!("{sel}: {wave}")));
            root = root.children(r.findings.iter().filter(|f| &f.subject == sel).enumerate().map(|(i, f)| finding_row(20_000 + i, f)));
        }
        root = root.child(desk.heading("Findings", SharedString::from(format!("FINDINGS ({})", r.findings.len())))).children(r.findings.iter().take(200).enumerate().map(|(i, f)| finding_row(30_000 + i, f)));
        root = root.child(desk.heading("Critical path", SharedString::from(format!("CRITICAL PATH ({} steps)", r.critical_path.len()))));
        if r.critical_path.is_empty() {
            root = root.child(div().text_xs().text_color(rgb(MUTED)).child("No path to the goal (see findings), or no goal set."));
        }
        root = root.children(r.critical_path.iter().enumerate().map(|(i, s)| div().text_xs().text_color(rgb(TEXT)).child(format!("{:>2}. [wave {}] {}", i + 1, s.wave, s.text))));
        root.child(desk.heading("Ability gates", "Ability gates")).children(r.ability_order.iter().map(|a| {
            let when = if a.wave == usize::MAX { "never".to_string() } else { format!("wave {}", a.wave) };
            div().text_xs().text_color(rgb(if a.wave == usize::MAX { ERR } else { TEXT })).child(format!(
                "{} — {when}{} → opens {}",
                a.ability,
                a.found_in.as_ref().map(|f| format!(" (in {f})")).unwrap_or_default(),
                if a.opens.is_empty() { "nothing".to_string() } else { a.opens.join(", ") }
            ))
        }))
    }
}
