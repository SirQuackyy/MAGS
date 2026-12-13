//! Animator tab: Animator Controller specs in `Design/animation/*.toml` — the state graph of
//! each layer (Entry, Any State, states, blend trees, Exit; transitions labelled with their
//! conditions), the parameter list, a state/transition inspector, findings (unreachable
//! states, bad conditions …), "Build in Unity", "Set up rig" (Animation Rigging) and
//! "Import controller" (an existing `.controller` → spec).

use super::graph_view::graph_view;
use super::StudioApp;
use crate::widgets::{button, chip, primary, section, theme::*, TextInput};
use gpui::{div, prelude::*, px, rgb, Context, Entity, SharedString};
use serde_json::Value;
use studio_core::animator::{self, AnimatorSpec, SpecEntry};
use studio_core::events::Level;
use studio_core::narrative::graph::Severity;

#[derive(Default)]
pub struct AnimatorUi {
    list: Vec<SpecEntry>,
    selected: Option<String>,
    layer: usize,
    node: Option<String>,
    editor: Option<Entity<TextInput>>,
    editor_for: Option<String>,
    show_editor: bool,
    import: Option<Entity<TextInput>>,
    loaded_ms: i64,
    busy: Option<&'static str>,
    last: Option<Value>,
}

fn sev_color(s: Severity) -> u32 {
    match s {
        Severity::Error => ERR,
        Severity::Warning => WARN,
        Severity::Info => MUTED,
    }
}

impl StudioApp {
    fn refresh_animator(&mut self, force: bool) {
        let now = studio_core::db::now_ms();
        if !force && now - self.animator_ui.loaded_ms < 3000 {
            return;
        }
        self.animator_ui.loaded_ms = now;
        if let Some(s) = self.backend.studio() {
            self.animator_ui.list = s.animator_specs();
            if self.animator_ui.selected.is_none() {
                self.animator_ui.selected = self.animator_ui.list.first().map(|e| e.name.clone());
            }
        }
    }

    fn animator_editor(&mut self, entry: &SpecEntry, cx: &mut Context<Self>) -> Entity<TextInput> {
        if self.animator_ui.editor_for.as_deref() != Some(entry.path.as_str()) || self.animator_ui.editor.is_none() {
            let text = self.backend.studio().and_then(|s| std::fs::read_to_string(s.paths.root.join(&entry.path)).ok()).unwrap_or_default();
            self.animator_ui.editor = Some(cx.new(|cx| {
                let mut t = TextInput::new(cx, "TOML animator spec (Shift+Enter for a new line)", true);
                t.text = text;
                t
            }));
            self.animator_ui.editor_for = Some(entry.path.clone());
        }
        self.animator_ui.editor.clone().expect("editor")
    }

    fn import_input(&mut self, cx: &mut Context<Self>) -> Entity<TextInput> {
        if self.animator_ui.import.is_none() {
            self.animator_ui.import = Some(cx.new(|cx| TextInput::new(cx, "Assets/…/Hero.controller", false)));
        }
        self.animator_ui.import.clone().expect("import")
    }

    fn new_animator(&mut self) {
        let Some(s) = self.backend.studio() else { return };
        let root = s.paths.root.clone();
        let name = (1..1000).map(|i| if i == 1 { "Hero".to_owned() } else { format!("Character{i}") }).find(|n| !root.join(animator::spec_rel(n)).exists()).unwrap_or_else(|| "Character".into());
        let path = root.join(animator::spec_rel(&name));
        let r = path.parent().map(std::fs::create_dir_all).transpose().and_then(|_| std::fs::write(&path, animator::TEMPLATE.replace("NAME", &name)));
        match r {
            Ok(()) => {
                self.backend.log(Level::Info, "animator", format!("created {} — point the clip paths at your character's clips", animator::spec_rel(&name)));
                self.animator_ui.selected = Some(name);
                self.animator_ui.editor_for = None;
                self.animator_ui.layer = 0;
                self.animator_ui.node = None;
            }
            Err(e) => self.backend.log(Level::Error, "animator", format!("{e:#}")),
        }
        self.refresh_animator(true);
    }

    fn save_animator(&mut self, entry: &SpecEntry, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let Some(text) = self.animator_ui.editor.as_ref().map(|e| e.read(cx).text.clone()) else { return };
        match animator::parse(&text) {
            Ok(spec) => {
                let errs = animator::errors(&animator::validate(&spec));
                if !errs.is_empty() {
                    self.backend.log(Level::Warn, "animator", format!("{}: {} error(s) — saved anyway, fix them before building: {}", entry.path, errs.len(), errs.join("; ")));
                }
                match std::fs::write(s.paths.root.join(&entry.path), &text) {
                    Ok(()) => self.backend.log(Level::Info, "animator", format!("saved {}", entry.path)),
                    Err(e) => self.backend.log(Level::Error, "animator", format!("{e:#}")),
                }
            }
            Err(e) => self.backend.log(Level::Error, "animator", format!("{} not saved — {e:#}", entry.path)),
        }
        self.refresh_animator(true);
    }

    fn run_animator_job<T: Send + 'static>(
        &mut self,
        busy: &'static str,
        fut: impl std::future::Future<Output = anyhow::Result<T>> + Send + 'static,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut StudioApp, T) + 'static,
    ) {
        self.animator_ui.busy = Some(busy);
        self.run_bg("animator", async move { Ok(fut.await) }, cx, move |app, r: anyhow::Result<T>| {
            app.animator_ui.busy = None;
            match r {
                Ok(v) => done(app, v),
                Err(e) => app.backend.log(Level::Error, "animator", format!("{e:#}")),
            }
        });
    }

    fn import_controller(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let path = self.animator_ui.import.as_ref().map(|e| e.read(cx).text.trim().to_owned()).unwrap_or_default();
        if !path.starts_with("Assets/") || !path.ends_with(".controller") {
            self.backend.log(Level::Warn, "animator", "type the controller's Assets/….controller path first");
            return;
        }
        let stem = std::path::Path::new(&path).file_stem().map(|x| x.to_string_lossy().replace([' ', '.'], "_")).unwrap_or_else(|| "Imported".into());
        let root = s.paths.root.clone();
        self.run_animator_job(
            "importing…",
            async move {
                let mut spec = s.animator_inspect(&path, &stem).await?;
                let mut name = spec.name.clone();
                let mut i = 2;
                while root.join(animator::spec_rel(&name)).exists() {
                    name = format!("{}_{i}", spec.name);
                    i += 1;
                }
                spec.name = name;
                let rel = animator::spec_rel(&spec.name);
                let p = root.join(&rel);
                if let Some(d) = p.parent() {
                    std::fs::create_dir_all(d)?;
                }
                std::fs::write(&p, animator::to_toml(&spec)?)?;
                Ok(spec)
            },
            cx,
            |app, spec: AnimatorSpec| {
                app.backend.log(Level::Info, "animator", format!("imported as {}", animator::spec_rel(&spec.name)));
                app.animator_ui.selected = Some(spec.name);
                app.animator_ui.editor_for = None;
                app.refresh_animator(true);
            },
        );
    }

    pub(super) fn animator_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        let wide = self.nav.window_width >= 1200.;
        self.refresh_animator(false);
        let entry = self.animator_ui.selected.as_ref().and_then(|n| self.animator_ui.list.iter().find(|e| &e.name == n)).cloned();
        let editor = match (&entry, self.animator_ui.show_editor) {
            (Some(e), true) => Some(self.animator_editor(e, cx)),
            _ => None,
        };
        let import = self.import_input(cx);
        let ui = &self.animator_ui;
        let busy = ui.busy;

        let mut list = vec![];
        for (ix, e) in ui.list.iter().enumerate() {
            let sel = ui.selected.as_deref() == Some(e.name.as_str());
            let n = e.name.clone();
            let (label, color) = if e.errors > 0 {
                (format!("{} error(s)", e.errors), ERR)
            } else if e.warnings > 0 {
                (format!("{} warning(s)", e.warnings), WARN)
            } else {
                ("ready".to_owned(), OK)
            };
            list.push(
                div()
                    .id(("an-row", ix as u64))
                    .flex()
                    .gap_2()
                    .items_center()
                    .p_1()
                    .rounded_sm()
                    .bg(rgb(if sel { PANEL2 } else { PANEL }))
                    .cursor_pointer()
                    .child(div().text_sm().text_color(rgb(TEXT)).child(e.name.clone()))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(e.spec.as_ref().map(|s| format!("{} layer(s) · {} parameter(s)", s.layers.len(), s.parameters.len())).unwrap_or_default()))
                    .child(chip(label, color))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.animator_ui.selected = Some(n.clone());
                        this.animator_ui.layer = 0;
                        this.animator_ui.node = None;
                        cx.notify();
                    })),
            );
        }

        let mut detail = div().flex().flex_col().gap_1();
        if let Some(e) = entry.clone() {
            match e.spec.clone() {
                None => {
                    for p in &e.problems {
                        detail = detail.child(div().text_xs().text_color(rgb(ERR)).child(format!("• {p}")));
                    }
                }
                Some(spec) => {
                    let findings = animator::validate(&spec);
                    let layer = ui.layer.min(spec.layers.len().saturating_sub(1));
                    // layer picker
                    let mut layers = div().flex().flex_wrap().gap_1();
                    for (li, l) in spec.layers.iter().enumerate() {
                        let n_err = findings.iter().filter(|f| f.layer == Some(li) && f.severity == Severity::Error).count();
                        let label = format!(
                            "{}{}{}",
                            l.name,
                            if l.blending == Some(animator::Blending::Additive) { " (additive)" } else { "" },
                            if !l.mask_parts.is_empty() || l.mask.is_some() { " · masked" } else { "" }
                        );
                        layers = layers.child(
                            button(("an-layer", li as u64), label, if li == layer { ACCENT } else if n_err > 0 { ERR } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                                this.animator_ui.layer = li;
                                this.animator_ui.node = None;
                                cx.notify();
                            })),
                        );
                    }
                    let g = animator::layer_graph(&spec, layer, &findings);
                    let selected_node = ui.node.clone();
                    let graph = graph_view(
                        "an-graph",
                        &g,
                        300.0,
                        selected_node.as_deref(),
                        |this: &mut StudioApp, id: String| {
                            this.animator_ui.node = Some(id);
                        },
                        cx,
                    );

                    // parameters
                    let mut params = div().flex().flex_wrap().gap_1();
                    for p in &spec.parameters {
                        params = params.child(chip(format!("{} · {}{}", p.name, p.kind.name(), p.default.as_ref().map(|d| format!(" = {d}")).unwrap_or_default()), ACCENT));
                    }
                    if spec.parameters.is_empty() {
                        params = params.child(div().text_xs().text_color(rgb(MUTED)).child("no parameters"));
                    }

                    // inspector for the clicked node
                    let mut inspector = div().flex().flex_col().gap_1().p_2().rounded_md().bg(rgb(PANEL2));
                    let l = &spec.layers[layer];
                    match selected_node.as_deref().and_then(|id| id.strip_prefix("s:")) {
                        Some(state_name) => {
                            if let Some(st) = l.states.iter().find(|s| s.name == state_name) {
                                let motion = match (&st.clip, &st.blend) {
                                    (Some(c), _) => format!("clip {c}"),
                                    (None, Some(b)) => format!(
                                        "{} blend tree by {}{} — {} clip(s)",
                                        b.kind.name(),
                                        b.param,
                                        b.param_y.as_ref().map(|y| format!(" × {y}")).unwrap_or_default(),
                                        b.children.len()
                                    ),
                                    _ => "plays nothing".into(),
                                };
                                inspector = inspector
                                    .child(div().text_sm().text_color(rgb(TEXT)).child(format!("{}{}", if st.machine.is_empty() { String::new() } else { format!("{}/", st.machine) }, st.name)))
                                    .child(div().text_xs().text_color(rgb(MUTED)).child(motion));
                                if let Some(b) = &st.blend {
                                    for c in &b.children {
                                        let at = c.threshold.map(|t| format!("at {t}")).or(c.position.map(|p| format!("at [{}, {}]", p[0], p[1]))).or(c.param.clone()).unwrap_or_default();
                                        inspector = inspector.child(div().text_xs().text_color(rgb(MUTED)).child(format!("  · {} {at}", c.clip)));
                                    }
                                }
                                inspector = inspector.child(div().text_xs().text_color(rgb(TEXT)).child("Transitions"));
                                let touching: Vec<&animator::TransitionSpec> = l.transitions.iter().filter(|t| t.from == st.name || t.to == st.name || t.from == "Any").collect();
                                for t in touching {
                                    let dir = if t.from == st.name { format!("→ {}", t.to) } else { format!("← {}", t.from) };
                                    let when = if t.when.is_empty() { t.exit_time.map(|x| format!("at exit time {x}")).unwrap_or_else(|| "(no condition)".into()) } else { t.when.join(" && ") };
                                    inspector = inspector.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                                        "  {dir}  when {when}{}",
                                        t.duration.map(|d| format!(" · blend {d} s")).unwrap_or_default()
                                    )));
                                }
                            }
                        }
                        None => {
                            inspector = inspector.child(div().text_xs().text_color(rgb(MUTED)).child("Click a state in the graph to see its motion and transitions."));
                        }
                    }

                    // findings
                    let mut fl = div().flex().flex_col();
                    for f in findings.iter().filter(|f| f.severity != Severity::Info).take(40) {
                        fl = fl.child(div().text_xs().text_color(rgb(sev_color(f.severity))).child(format!("• {}", f.text())));
                    }

                    let can_build = animator::errors(&findings).is_empty();
                    let (n_build, n_rig) = (e.name.clone(), e.name.clone());
                    let rig = spec.rig.clone();
                    let plan = animator::plan(&spec).ok();
                    detail = detail
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .child(
                                    primary("an-build", if busy == Some("building…") { "Building…" } else { "▶ Build in Unity" }, if can_build { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                                        if this.animator_ui.busy.is_none() {
                                            if let Some(s) = this.backend.studio() {
                                                let n = n_build.clone();
                                                this.run_animator_job("building…", async move { s.animator_build(&n).await }, cx, |app, v: Value| {
                                                    app.animator_ui.last = Some(v);
                                                });
                                            }
                                        }
                                        cx.notify();
                                    })),
                                )
                                .when(rig.is_some(), |d| {
                                    d.child(button("an-rig", if busy == Some("rigging…") { "Rigging…" } else { "Set up rig (Animation Rigging)" }, OK).on_click(cx.listener(move |this, _, _, cx| {
                                        if this.animator_ui.busy.is_none() {
                                            if let Some(s) = this.backend.studio() {
                                                let n = n_rig.clone();
                                                this.run_animator_job("rigging…", async move { s.animator_rig(&n).await }, cx, |app, v: Value| {
                                                    app.animator_ui.last = Some(v);
                                                });
                                            }
                                        }
                                        cx.notify();
                                    })))
                                })
                                .child(button("an-edit", if ui.show_editor { "Hide TOML" } else { "Edit TOML" }, MUTED).on_click(cx.listener(|this, _, _, cx| {
                                    this.animator_ui.show_editor = !this.animator_ui.show_editor;
                                    cx.notify();
                                }))),
                        )
                        .when_some(plan.as_ref(), |d, p| {
                            d.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                                "→ {} · {} state(s) · {} transition(s) · {} clip file(s){}",
                                p.controller_path,
                                p.layers.iter().map(|l| l.states.len()).sum::<usize>(),
                                p.layers.iter().map(|l| l.transitions.len()).sum::<usize>(),
                                p.clips.len(),
                                rig.as_ref().map(|r| format!(" · rig: {} constraint(s) on {}", animator::expand_rig(r).len(), r.target)).unwrap_or_default()
                            )))
                        })
                        .child(section("LAYERS"))
                        .child(layers)
                        .child(div().flex().gap_2().child(div().flex_1().child(graph)).child(div().w(px(300.)).child(inspector)))
                        .child(section("PARAMETERS"))
                        .child(params)
                        .when(findings.iter().any(|f| f.severity != Severity::Info), |d| d.child(section("FINDINGS")).child(fl));
                }
            }
            if let Some(v) = &ui.last {
                let missing = v["missingClips"].as_array().map(|a| a.len()).unwrap_or(0);
                let msg = if v.get("rig").is_some() {
                    format!("rig {} on {} — {} object(s) created", v["rig"].as_str().unwrap_or("?"), v["animator"].as_str().unwrap_or("?"), v["created"].as_array().map(|a| a.len()).unwrap_or(0))
                } else {
                    format!(
                        "{} {} — {} state(s), {} transition(s), {} blend tree(s)",
                        if v["created"].as_bool() == Some(true) { "created" } else { "updated" },
                        v["path"].as_str().unwrap_or("?"),
                        v["states"],
                        v["transitions"],
                        v["blendTrees"]
                    )
                };
                detail = detail.child(div().text_xs().text_color(rgb(if missing > 0 { WARN } else { OK })).child(msg));
                for m in v["missingClips"].as_array().into_iter().flatten().take(12) {
                    detail = detail.child(div().text_xs().text_color(rgb(WARN)).child(format!("⚠ missing clip {} (used by {})", m["clip"].as_str().unwrap_or("?"), m["usedBy"].as_str().unwrap_or("?"))));
                }
                for w in v["warnings"].as_array().into_iter().flatten().chain(v["notes"].as_array().into_iter().flatten()) {
                    detail = detail.child(div().text_xs().text_color(rgb(WARN)).child(format!("⚠ {}", w.as_str().unwrap_or(""))));
                }
            }
            if let Some(ed) = editor {
                let ent = e.clone();
                detail = detail
                    .child(section(SharedString::from(format!("SPEC ({})", e.path))))
                    .child(div().min_h(px(200.)).child(ed))
                    .child(button("an-save", "Save spec", OK).on_click(cx.listener(move |this, _, _, cx| {
                        this.save_animator(&ent, cx);
                        cx.notify();
                    })));
            }
        }

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(sections.panel("Controller")
                .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Animator Controllers as readable specs in Design/animation/<name>.toml: parameters, layers (avatar masks by body part), blend trees, sub-state machines and transitions like \"Speed > 0.1\" or \"!Grounded\". Build in Unity creates or updates the controller (same GUID); agents use animator_spec / animator_build / rig_setup.",
            ))
                .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(button("an-new", "+ New animator", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        this.new_animator();
                        cx.notify();
                    })))
                    .child(div().w(px(260.)).child(import))
                    .child(button("an-import", if busy == Some("importing…") { "Importing…" } else { "Import controller" }, MUTED).on_click(cx.listener(|this, _, _, cx| {
                        if this.animator_ui.busy.is_none() {
                            this.import_controller(cx);
                        }
                        cx.notify();
                    })))
                    .child(button("an-refresh", "Refresh", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_animator(true);
                        this.animator_ui.editor_for = None;
                        cx.notify();
                    })))
                    .when_some(busy, |d, b| d.child(div().text_xs().text_color(rgb(WARN)).child(b))),
            ))
            .child(crate::app::desk::pair(wide,
                sections.panel("Animators")
                .child(section(SharedString::from(format!("ANIMATORS ({})", ui.list.len()))))
                .when(ui.list.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("No specs under Design/animation/ yet — click New animator for a humanoid starter, or import an existing controller.")))
                .children(list),
                sections.panel("Layers and parameters")
                .child(detail)))
    }
}
