//! Settings → Models (model + reasoning effort per agent route, for this machine or as a
//! project override in `.gamedev-agent/project.toml`) and A/B runs on Quick Edits: the same
//! prompt with two models in two worktrees, compared side by side, keep one.

use super::StudioApp;
use crate::widgets::{button, chip, fmt_tokens, primary, section, theme::*, TextInput};
use gpui::{div, prelude::*, px, rgb, Context, Entity, SharedString};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use studio_core::codex::protocol::ModelInfo;
use studio_core::events::Level;
use studio_core::models::{self as m, AbGroup, AbPick, AbSide, AbState, ModelChoice, ProjectModels, Route};

/// Offered when the catalog does not list a model's efforts (custom model names, signed out).
const GENERIC_EFFORTS: [&str; 5] = ["minimal", "low", "medium", "high", "xhigh"];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Machine,
    Project,
}

pub struct AbSetup {
    pub idea: String,
    pub prompt: String,
    pub a: ModelChoice,
    pub b: ModelChoice,
}

pub struct ModelsUi {
    pub scope: Scope,
    /// Draft of the open project's `[models]`.
    pub project: ProjectModels,
    project_for: Option<PathBuf>,
    pub custom: Entity<TextInput>,
    pub custom_models: Vec<String>,
    pub ab: Option<AbSetup>,
    pub confirm_keep: Option<(String, AbPick)>,
    cache: HashMap<String, (Instant, [AbSide; 2])>,
}

impl ModelsUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        Self {
            scope: Scope::Machine,
            project: ProjectModels::default(),
            project_for: None,
            custom: cx.new(|cx| TextInput::new(cx, "Model name not in the list (e.g. from your provider) — then Add", false)),
            custom_models: vec![],
            ab: None,
            confirm_keep: None,
            cache: HashMap::new(),
        }
    }

    fn options(&self, catalog: &[ModelInfo]) -> Vec<String> {
        let mut v: Vec<String> = catalog.iter().filter(|i| !i.hidden).map(|i| i.model.clone()).collect();
        for c in &self.custom_models {
            if !v.contains(c) {
                v.push(c.clone());
            }
        }
        v
    }
}

/// `None` → first option → … → last option → `None`.
fn cycle(opts: &[String], cur: Option<&str>) -> Option<String> {
    match cur.and_then(|c| opts.iter().position(|o| o == c)) {
        None if cur.is_some() => opts.first().cloned(), // a value not in the list (legacy/custom)
        None => opts.first().cloned(),
        Some(i) if i + 1 < opts.len() => Some(opts[i + 1].clone()),
        Some(_) => None,
    }
}

fn efforts(catalog: &[ModelInfo], model: Option<&str>) -> Vec<String> {
    let v = m::efforts_for(catalog, model);
    if v.is_empty() { GENERIC_EFFORTS.iter().map(|s| s.to_string()).collect() } else { v }
}

fn secs(ms: i64) -> String {
    let s = ms / 1000;
    if s >= 60 { format!("{}m {:02}s", s / 60, s % 60) } else { format!("{s}s") }
}

fn state_color(s: &AbState) -> u32 {
    match s {
        AbState::Running => ACCENT,
        AbState::Ready => WARN,
        AbState::Failed => ERR,
        AbState::Discarded => MUTED,
        AbState::Kept => OK,
    }
}

impl StudioApp {
    fn catalog(&self) -> Vec<ModelInfo> {
        self.backend.codex.lock().unwrap().models.clone()
    }

    /// Load the open project's `[models]` once per project.
    fn ensure_project_models(&mut self) {
        let root = self.backend.studio().map(|s| s.paths.root.clone());
        if root != self.models_ui.project_for {
            self.models_ui.project = root.as_deref().map(|r| ProjectModels::load(r).unwrap_or_default()).unwrap_or_default();
            self.models_ui.project_for = root;
        }
    }

    /// The route's own value in the scope being edited (machine rows show a legacy per-agent model too).
    fn own_choice(&self, route: Route) -> (ModelChoice, bool) {
        let key = route.key();
        match self.models_ui.scope {
            Scope::Project => (self.models_ui.project.routes.get(&key).cloned().unwrap_or_default(), false),
            Scope::Machine => {
                let mut c = self.settings.draft.codex.routes.get(&key).cloned().unwrap_or_default();
                let mut legacy = false;
                if c.model.is_none() {
                    if let Route::Role(r) = route {
                        if let Some(lm) = self.settings.draft.codex.role_models.get(&r) {
                            c.model = Some(lm.clone());
                            legacy = true;
                        }
                    }
                }
                (c, legacy)
            }
        }
    }

    fn set_own(&mut self, key: &str, f: impl FnOnce(&mut ModelChoice)) {
        match self.models_ui.scope {
            Scope::Project => {
                let e = self.models_ui.project.routes.entry(key.to_owned()).or_default();
                f(e);
                if e.is_empty() {
                    self.models_ui.project.routes.remove(key);
                }
            }
            Scope::Machine => {
                let routes = &mut self.settings.draft.codex.routes;
                let e = routes.entry(key.to_owned()).or_default();
                f(e);
                if e.is_empty() {
                    routes.remove(key);
                }
                // the route table supersedes the old per-agent model for this role
                if let Some(r) = Route::from_key(key).and_then(|r| if let Route::Role(r) = r { Some(r) } else { None }) {
                    self.settings.draft.codex.role_models.remove(&r);
                }
            }
        }
    }

    /// Settings → MODELS PER AGENT.
    pub(super) fn models_section(&mut self, cx: &mut Context<Self>) -> gpui::Div {
        self.ensure_project_models();
        let catalog = self.catalog();
        let opts = self.models_ui.options(&catalog);
        let scope = self.models_ui.scope;
        let has_project = self.models_ui.project_for.is_some();
        let draft = self.settings.draft.clone();
        let project = self.models_ui.project.clone();
        let mut rows = vec![];
        if scope == Scope::Project {
            let d = project.default.clone();
            let (o1, o2) = (opts.clone(), opts.clone());
            let eff = efforts(&catalog, d.model.as_deref());
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().w(px(150.)).text_xs().text_color(rgb(TEXT)).child("All agents (project default)"))
                    .child(button("pm-def-model", d.model.clone().unwrap_or_else(|| "inherit".into()), ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                        let cur = this.models_ui.project.default.model.clone();
                        this.models_ui.project.default.model = cycle(&o1, cur.as_deref());
                        cx.notify();
                    })))
                    .child(button("pm-def-eff", d.effort.clone().unwrap_or_else(|| "inherit".into()), ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                        let cur = this.models_ui.project.default.effort.clone();
                        this.models_ui.project.default.effort = cycle(&eff, cur.as_deref());
                        cx.notify();
                    })))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} choices in the list", o2.len()))),
            );
        }
        for route in Route::all() {
            let key = route.key();
            let (own, legacy) = self.own_choice(route);
            let (eff, msrc, esrc) = m::resolve_explained(&draft, &project, route, None);
            let effort_opts = efforts(&catalog, own.model.as_deref().or(eff.model.as_deref()));
            let (o, k1, k2) = (opts.clone(), key.clone(), key.clone());
            let cur_model = own.model.clone();
            let cur_effort = own.effort.clone();
            let model_label = match (&own.model, legacy) {
                (Some(m), true) => format!("{m} (per-agent)"),
                (Some(m), false) => m.clone(),
                (None, _) => "inherit".into(),
            };
            rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().w(px(150.)).text_xs().text_color(rgb(TEXT)).child(route.label()))
                    .child(button(SharedString::from(format!("rm-{key}")), model_label, if own.model.is_some() { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                        let next = cycle(&o, cur_model.as_deref());
                        this.set_own(&k1, |c| c.model = next);
                        cx.notify();
                    })))
                    .child(button(SharedString::from(format!("re-{key}")), own.effort.clone().unwrap_or_else(|| "inherit".into()), if own.effort.is_some() { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                        let next = cycle(&effort_opts, cur_effort.as_deref());
                        this.set_own(&k2, |c| c.effort = next);
                        cx.notify();
                    })))
                    .child(div().flex_1().min_w_0().truncate().text_xs().text_color(rgb(MUTED)).child(format!(
                        "→ {}  (model: {}; effort: {})",
                        eff.label(),
                        msrc.label(),
                        esrc.label()
                    ))),
            );
        }
        let scope_btn = |id: &'static str, label: &'static str, s: Scope| {
            button(id, label, if scope == s { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.models_ui.scope = s;
                cx.notify();
            }))
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section("MODELS PER AGENT (click to cycle: inherit → each model)"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(scope_btn("pm-scope-m", "This machine", Scope::Machine))
                    .when(has_project, |d| d.child(scope_btn("pm-scope-p", "This project (project.toml)", Scope::Project)))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(match scope {
                        Scope::Machine => "Saved with “Save settings”. Quick Edit falls back to Unity Systems, Ideation chat to Ideation & Generalist.",
                        Scope::Project => "Project values beat this machine's and are committed with the project.",
                    })),
            )
            .children(rows)
            .when(opts.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("No model list yet — sign in (Setup tab) or add a model name below.")))
            .child(
                div().flex().items_center().gap_1().child(div().flex_1().child(self.models_ui.custom.clone())).child(button("pm-add", "Add", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                    let t = this.models_ui.custom.update(cx, |t, _| t.take());
                    let t = t.trim().to_owned();
                    if !t.is_empty() && !this.models_ui.custom_models.contains(&t) {
                        this.models_ui.custom_models.push(t);
                    }
                    cx.notify();
                }))),
            )
            .when(scope == Scope::Project && has_project, |d| {
                d.child(
                    div()
                        .flex()
                        .gap_1()
                        .child(primary("pm-save", "Save project override", OK).on_click(cx.listener(|this, _, _, cx| {
                            if let Some(root) = this.models_ui.project_for.clone() {
                                match this.models_ui.project.save(&root) {
                                    Ok(()) => this.backend.log(Level::Info, "models", "saved [models] to .gamedev-agent/project.toml (new agent sessions use it)"),
                                    Err(e) => this.backend.log(Level::Error, "models", format!("{e:#}")),
                                }
                            }
                            cx.notify();
                        })))
                        .child(button("pm-clear", "Clear project override", WARN).on_click(cx.listener(|this, _, _, cx| {
                            this.models_ui.project = ProjectModels::default();
                            cx.notify();
                        }))),
                )
            })
    }

    // -------------------------------------------------------------------- A/B

    fn ab_sides(&mut self, g: &AbGroup) -> Option<[AbSide; 2]> {
        if let Some((t, sides)) = self.models_ui.cache.get(&g.id) {
            if t.elapsed() < Duration::from_secs(3) {
                return Some(sides.clone());
            }
        }
        let s = self.backend.studio()?;
        let sides = [s.ab_side(g, AbPick::A), s.ab_side(g, AbPick::B)];
        self.models_ui.cache.insert(g.id.clone(), (Instant::now(), sides.clone()));
        Some(sides)
    }

    fn ab_column(&self, g: &AbGroup, side: &AbSide, cx: &mut Context<Self>) -> gpui::Div {
        let letter = side.pick.letter().to_uppercase();
        let (gid, idea, pick) = (g.id.clone(), side.idea.clone(), side.pick);
        let confirming = self.models_ui.confirm_keep.as_ref().is_some_and(|(id, p)| *id == g.id && *p == pick);
        let decided = g.kept.is_some();
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .rounded_md()
            .bg(rgb(BG))
            .border_1()
            .border_color(rgb(if side.state == AbState::Kept { OK } else { BORDER }))
            .child(div().flex().items_center().gap_1().child(chip(format!("{letter} · {}", side.choice.label()), ACCENT)).child(chip(side.state.label(), state_color(&side.state))))
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "{} · {} · {}",
                side.tokens.map(|n| format!("{} tokens", fmt_tokens(n))).unwrap_or_else(|| "Tokens unreported".into()),
                side.elapsed_ms.map(secs).unwrap_or_else(|| "—".into()),
                side.idea
            )))
            .when_some(side.diff.clone(), |d, diff| d.child(super::diff_view(&diff)))
            .when_some(side.summary.clone(), |d, s| d.child(div().text_xs().text_color(rgb(TEXT)).child(s.chars().take(600).collect::<String>())))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .when(side.diff.is_some(), |d| {
                        let i = idea.clone();
                        d.child(button(SharedString::from(format!("ab-rv-{gid}-{letter}")), format!("🔍 Review {letter}"), ACCENT).on_click(cx.listener(move |this, _, _, cx| this.open_diff_review(i.clone(), cx))))
                    })
                    .when(!decided && side.state == AbState::Ready && !confirming, |d| {
                        let gid = gid.clone();
                        d.child(primary(SharedString::from(format!("ab-keep-{gid}-{letter}")), format!("✔ Keep {letter}"), OK).on_click(cx.listener(move |this, _, _, cx| {
                            this.models_ui.confirm_keep = Some((gid.clone(), pick));
                            cx.notify();
                        })))
                    })
                    .when(confirming, |d| {
                        let gid = gid.clone();
                        let (yes_id, no_id) = (format!("ab-yes-{gid}"), format!("ab-no-{gid}"));
                        let other = if pick == AbPick::A { "B" } else { "A" };
                        d.child(div().text_xs().text_color(rgb(WARN)).child(format!("Merge {letter} into your project and discard {other} (its worktree and branches)?")))
                            .child(primary(SharedString::from(yes_id), format!("Yes, keep {letter}"), OK).on_click(cx.listener(move |this, _, _, cx| {
                                this.models_ui.confirm_keep = None;
                                if let Some(s) = this.backend.studio() {
                                    match s.ab_keep(&gid, pick) {
                                        Ok(msg) => this.backend.log(Level::Info, "a/b", msg),
                                        Err(e) => this.backend.log(Level::Error, "a/b", format!("{e:#}")),
                                    }
                                    this.models_ui.cache.remove(&gid);
                                    this.refresh_lists();
                                }
                                cx.notify();
                            })))
                            .child(button(SharedString::from(no_id), "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                                this.models_ui.confirm_keep = None;
                                cx.notify();
                            })))
                    }),
            )
    }

    fn ab_compare(&mut self, g: &AbGroup, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let sides = self.ab_sides(g)?;
        let (a, b) = (self.ab_column(g, &sides[0], cx), self.ab_column(g, &sides[1], cx));
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(section(format!("A/B · {}", g.prompt.chars().take(80).collect::<String>())))
                .child(div().flex().gap_2().child(a).child(b)),
        )
    }

    /// Quick Edit card: A/B compare (arm or source), "Run A/B", and fork lineage.
    pub(super) fn ab_panel(&mut self, idea: &str, cx: &mut Context<Self>) -> gpui::Div {
        let Some(s) = self.backend.studio() else { return div() };
        let mut out = div().flex().flex_col().gap_1();
        if let Some(fi) = studio_core::timeline::fork_info(&s.db, idea) {
            out = out.child(div().text_xs().text_color(rgb(ACCENT)).child(format!(
                "⑂ Fork of {} after turn {} — files {}, conversation {}.",
                fi.source_idea,
                fi.turn_number,
                if fi.exact_files { "exactly as at that turn" } else { "from its latest commit (no turn snapshot)" },
                if fi.thread_forked { "forked (thread/fork)" } else { "re-seeded from a transcript summary" }
            )));
        }
        let mut groups: Vec<AbGroup> = s.ab_group_of(idea).into_iter().collect();
        groups.extend(s.ab_groups_from(idea).into_iter().take(3));
        for g in &groups {
            if let Some(c) = self.ab_compare(g, cx) {
                out = out.child(c);
            }
        }
        let v = self.model.ideas.get(idea);
        let can_start = groups.iter().all(|g| g.a.idea != idea && g.b.idea != idea) && !v.is_some_and(|v| v.discarded);
        if !can_start {
            return out;
        }
        let setup_open = self.models_ui.ab.as_ref().is_some_and(|a| a.idea == idea);
        if !setup_open {
            let prompt = s.db.idea(idea).ok().flatten().map(|r| r.prompt).unwrap_or_default();
            let i = idea.to_owned();
            return out.child(div().flex().child(button("ab-open", "⚖ Run A/B with two models…", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                let cfg = this.settings.draft.clone();
                let project = this.backend.studio().map(|s| ProjectModels::load(&s.paths.root).unwrap_or_default()).unwrap_or_default();
                let a = m::resolve(&cfg, &project, Route::QuickEdit, None);
                let opts = this.models_ui.options(&this.catalog());
                let b = ModelChoice { model: cycle(&opts, a.model.as_deref()).or_else(|| opts.first().cloned()), effort: a.effort.clone(), provider: a.provider.clone() };
                this.models_ui.ab = Some(AbSetup { idea: i.clone(), prompt: prompt.clone(), a, b });
                cx.notify();
            }))));
        }
        let catalog = self.catalog();
        let opts = self.models_ui.options(&catalog);
        let setup = self.models_ui.ab.as_ref().unwrap();
        let row = |letter: &'static str, c: &ModelChoice, is_a: bool, cx: &mut Context<Self>| {
            let (o, cur_m, cur_e) = (opts.clone(), c.model.clone(), c.effort.clone());
            let eff = efforts(&catalog, c.model.as_deref());
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(chip(letter, ACCENT))
                .child(button(SharedString::from(format!("ab-m-{letter}")), c.model.clone().unwrap_or_else(|| "default model".into()), ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(ab) = this.models_ui.ab.as_mut() {
                        let t = if is_a { &mut ab.a } else { &mut ab.b };
                        t.model = cycle(&o, cur_m.as_deref());
                        t.effort = None; // efforts differ per model
                    }
                    cx.notify();
                })))
                .child(button(SharedString::from(format!("ab-e-{letter}")), c.effort.clone().unwrap_or_else(|| "default effort".into()), ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(ab) = this.models_ui.ab.as_mut() {
                        let t = if is_a { &mut ab.a } else { &mut ab.b };
                        t.effort = cycle(&eff, cur_e.as_deref());
                    }
                    cx.notify();
                })))
        };
        let (a, b) = (setup.a.clone(), setup.b.clone());
        let same = m::validate_arms(&a, &b).is_err();
        let ra = row("A", &a, true, cx);
        let rb = row("B", &b, false, cx);
        out.child(section("A/B RUN"))
            .child(div().text_xs().text_color(rgb(MUTED)).child("The same request runs twice — one Quick Edit per model, each in its own worktree and branch. Neither is merged automatically; compare, then keep one."))
            .child(ra)
            .child(rb)
            .when(same, |d| d.child(div().text_xs().text_color(rgb(WARN)).child("A and B are identical — change a model or an effort.")))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .when(!same, |d| {
                        d.child(primary("ab-start", "▶ Start A/B", OK).on_click(cx.listener(|this, _, _, cx| {
                            let (Some(s), Some(ab)) = (this.backend.studio(), this.models_ui.ab.take()) else { return };
                            // on the tokio runtime: each arm spawns its scheduler
                            this.backend.spawn("a/b", async move { s.start_ab(&ab.prompt, Some(&ab.idea), ab.a, ab.b).map(|_| ()) });
                            cx.notify();
                        })))
                    })
                    .child(button("ab-cancel", "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.models_ui.ab = None;
                        cx.notify();
                    }))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cycling_goes_through_inherit() {
        let o: Vec<String> = vec!["a".into(), "b".into()];
        assert_eq!(cycle(&o, None).as_deref(), Some("a"));
        assert_eq!(cycle(&o, Some("a")).as_deref(), Some("b"));
        assert_eq!(cycle(&o, Some("b")), None);
        assert_eq!(cycle(&o, Some("legacy-model")).as_deref(), Some("a"));
        assert_eq!(cycle(&[], None), None);
        assert_eq!(efforts(&[], Some("x")).len(), GENERIC_EFFORTS.len());
        assert_eq!(secs(75_000), "1m 15s");
    }
}
