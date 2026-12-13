//! Enemy AI tab: behaviour trees for the `ai-behaviour` starter kit.
//!
//! * Trees live in `Design/ai/<enemy>.toml` (new ones from templates). The tab validates them
//!   (`studio_core::ai_tree::validate`), draws them with the shared graph view, and edits them:
//!   select a node → set arguments, add children, remove, reorder; declare blackboard keys. Edits
//!   are written back as flat TOML on Save (hand comments are not kept — "Open in editor" for
//!   free-form editing).
//! * "Build in Unity" compiles the tree and writes its BehaviourTreeAsset (`ai_tree_build`).
//! * Live debugger: in Play Mode, "Find enemies" lists running EnemyBrains; Watch polls
//!   `ai_debug` every 250 ms while this tab is open and colours nodes by their last result
//!   (running / success / failure), shows the running path and the live blackboard.

use super::graph_view::graph_view;
use super::narrative::finding_row;
use super::{StudioApp, Tab};
use crate::widgets::{button, chip, primary, theme::*, TextInput};
use gpui::{div, prelude::*, px, rgb, Context, Entity, SharedString};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use studio_core::ai_tree::bridge::{AgentInfo, Snapshot};
use studio_core::ai_tree::catalog::{self, LeafKind};
use studio_core::ai_tree::validate::{self, TreeReport};
use studio_core::ai_tree::{self, NodeType, TreeDef, TreeFile};
use studio_core::events::Level;
use studio_core::narrative::graph::Severity;

const ADD_TYPES: [NodeType; 10] = [
    NodeType::Selector,
    NodeType::Sequence,
    NodeType::Parallel,
    NodeType::Utility,
    NodeType::Inverter,
    NodeType::Succeeder,
    NodeType::Repeater,
    NodeType::Cooldown,
    NodeType::Condition,
    NodeType::Action,
];

pub struct EnemyAiUi {
    loaded: bool,
    files: Vec<TreeFile>,
    selected: Option<String>,
    tree: Option<TreeDef>,
    report: Option<TreeReport>,
    error: Option<String>,
    dirty: bool,
    node: Option<String>,
    add_type: NodeType,
    new_name: Entity<TextInput>,
    leaf_name: Entity<TextInput>,
    arg: Entity<TextInput>,
    key: Entity<TextInput>,
    status: Option<(String, u32)>,
    building: bool,
    // live debugger
    agents: Vec<AgentInfo>,
    playing: bool,
    watching: Option<String>,
    cursor: u64,
    last: Option<Snapshot>,
    in_flight: bool,
    ticking: bool,
    last_poll: Option<Instant>,
    debug_error: Option<String>,
}

impl EnemyAiUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        Self {
            loaded: false,
            files: vec![],
            selected: None,
            tree: None,
            report: None,
            error: None,
            dirty: false,
            node: None,
            add_type: NodeType::Action,
            new_name: cx.new(|cx| TextInput::new(cx, "New enemy name (e.g. Cave Grunt)", false)),
            leaf_name: cx.new(|cx| TextInput::new(cx, "Leaf name or label (e.g. Chase) — click one below", false)),
            arg: cx.new(|cx| TextInput::new(cx, "argument=value (e.g. range=2.5; empty value removes)", false)),
            key: cx.new(|cx| TextInput::new(cx, "key=type (e.g. alerted=bool; empty type removes)", false)),
            status: None,
            building: false,
            agents: vec![],
            playing: false,
            watching: None,
            cursor: 0,
            last: None,
            in_flight: false,
            ticking: false,
            last_poll: None,
            debug_error: None,
        }
    }
}

fn sid(parts: &[&dyn std::fmt::Display]) -> SharedString {
    SharedString::from(parts.iter().map(|p| p.to_string()).collect::<Vec<_>>().join("-"))
}

impl StudioApp {
    fn ai_reload_list(&mut self) {
        let Some(s) = self.backend.studio() else { return };
        self.enemy_ai_ui.files = ai_tree::list(&s.paths.root);
        if self.enemy_ai_ui.selected.is_none() {
            if let Some(f) = self.enemy_ai_ui.files.first().map(|f| f.path.clone()) {
                self.ai_open(&f);
            }
        }
    }

    fn ai_open(&mut self, rel: &str) {
        let Some(s) = self.backend.studio() else { return };
        let ui = &mut self.enemy_ai_ui;
        ui.selected = Some(rel.to_owned());
        ui.node = None;
        ui.dirty = false;
        match ai_tree::load(&s.paths.root, rel) {
            Ok((t, _)) => {
                ui.report = Some(validate::validate(&t));
                ui.tree = Some(t);
                ui.error = None;
            }
            Err(e) => {
                ui.tree = None;
                ui.report = None;
                ui.error = Some(format!("{e:#}"));
            }
        }
    }

    fn ai_edit(&mut self, f: impl FnOnce(&mut TreeDef) -> anyhow::Result<String>) {
        let ui = &mut self.enemy_ai_ui;
        let Some(t) = ui.tree.as_mut() else { return };
        match f(t) {
            Ok(msg) => {
                ui.dirty = true;
                ui.report = Some(validate::validate(t));
                ui.status = Some((msg, OK));
            }
            Err(e) => ui.status = Some((format!("{e:#}"), ERR)),
        }
    }

    fn ai_save(&mut self) {
        let Some(s) = self.backend.studio() else { return };
        let ui = &mut self.enemy_ai_ui;
        let (Some(rel), Some(t)) = (ui.selected.clone(), ui.tree.as_ref()) else { return };
        match ai_tree::save(&s.paths.root, &rel, t) {
            Ok(()) => {
                ui.dirty = false;
                ui.status = Some((format!("saved {rel}"), OK));
            }
            Err(e) => ui.status = Some((format!("{e:#}"), ERR)),
        }
    }

    fn ai_build(&mut self, cx: &mut Context<Self>) {
        if self.enemy_ai_ui.dirty {
            self.ai_save();
        }
        let (Some(s), Some(rel)) = (self.backend.studio(), self.enemy_ai_ui.selected.clone()) else { return };
        self.enemy_ai_ui.building = true;
        self.enemy_ai_ui.status = Some(("building in Unity…".into(), MUTED));
        let r2 = rel.clone();
        let handle = self.backend.rt.spawn(async move { s.ai_tree_build(&r2, None).await });
        cx.spawn(async move |this, cx| {
            let r = handle.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
            let _ = this.update(cx, |app, cx| {
                app.enemy_ai_ui.building = false;
                match r {
                    Ok(v) => {
                        let path = v["path"].as_str().unwrap_or_default().to_owned();
                        app.enemy_ai_ui.status = Some((format!("built {path} — add an EnemyBrain (Game/AI/Enemy Brain) to the enemy and assign it"), OK));
                        app.backend.log(Level::Info, "enemy-ai", format!("{rel} → {path}"));
                    }
                    Err(e) => app.enemy_ai_ui.status = Some((format!("build failed: {e:#}"), ERR)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn ai_find_agents(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        self.enemy_ai_ui.debug_error = None;
        let handle = self.backend.rt.spawn(async move { s.ai_debug_list().await });
        cx.spawn(async move |this, cx| {
            let r = handle.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
            let _ = this.update(cx, |app, cx| {
                match r {
                    Ok((playing, agents)) => {
                        app.enemy_ai_ui.playing = playing;
                        app.enemy_ai_ui.agents = agents;
                        if !playing {
                            app.enemy_ai_ui.debug_error = Some("Unity is not in Play Mode — press Play, then Find enemies".into());
                        }
                    }
                    Err(e) => app.enemy_ai_ui.debug_error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn ai_watch(&mut self, agent: Option<String>, cx: &mut Context<Self>) {
        if let (Some(old), Some(s)) = (self.enemy_ai_ui.watching.clone(), self.backend.studio()) {
            if agent.as_deref() != Some(old.as_str()) {
                self.backend.rt.spawn(async move {
                    let _ = s.ai_debug_stop(&old).await;
                });
            }
        }
        let ui = &mut self.enemy_ai_ui;
        ui.watching = agent;
        ui.cursor = 0;
        ui.last = None;
        if ui.watching.is_some() {
            // show the tree the agent runs when it matches a source file
            if let Some(a) = ui.agents.iter().find(|a| Some(&a.id) == ui.watching.as_ref()) {
                let want = a.tree.to_ascii_lowercase();
                if let Some(f) = ui.files.iter().find(|f| ai_tree::slug(&f.name) == ai_tree::slug(&want) || f.name.eq_ignore_ascii_case(&want)).map(|f| f.path.clone()) {
                    if ui.selected.as_deref() != Some(f.as_str()) && !ui.dirty {
                        self.ai_open(&f);
                    }
                }
            }
            self.ai_ensure_ticker(cx);
        }
    }

    fn ai_ensure_ticker(&mut self, cx: &mut Context<Self>) {
        if self.enemy_ai_ui.ticking {
            return;
        }
        self.enemy_ai_ui.ticking = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            let alive = this
                .update(cx, |app, cx| {
                    if app.tab != Tab::EnemyAi || app.enemy_ai_ui.watching.is_none() {
                        app.enemy_ai_ui.ticking = false;
                        return false;
                    }
                    app.ai_poll(cx);
                    true
                })
                .unwrap_or(false);
            if !alive {
                break;
            }
        })
        .detach();
    }

    fn ai_poll(&mut self, cx: &mut Context<Self>) {
        let ui = &self.enemy_ai_ui;
        let every = if ui.debug_error.is_some() { 2000 } else { 250 };
        if ui.in_flight || ui.last_poll.is_some_and(|t| t.elapsed() < Duration::from_millis(every)) {
            return;
        }
        let (Some(s), Some(agent)) = (self.backend.studio(), ui.watching.clone()) else { return };
        let since = ui.cursor;
        self.enemy_ai_ui.in_flight = true;
        self.enemy_ai_ui.last_poll = Some(Instant::now());
        let handle = self.backend.rt.spawn(async move { s.ai_debug_watch(&agent, since).await });
        cx.spawn(async move |this, cx| {
            let r = handle.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
            let _ = this.update(cx, |app, cx| {
                let ui = &mut app.enemy_ai_ui;
                ui.in_flight = false;
                match r {
                    Ok(w) => {
                        ui.playing = w.playing;
                        ui.cursor = w.cursor;
                        if let Some(last) = w.snapshots.into_iter().last() {
                            ui.last = Some(last);
                        }
                        ui.debug_error = (!w.playing).then(|| "Play Mode ended".to_owned());
                    }
                    Err(e) => ui.debug_error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn enemy_ai_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.enemy_ai_ui.loaded {
            self.enemy_ai_ui.loaded = true;
            self.ai_reload_list();
        }
        let has_project = self.backend.studio().is_some();
        let mut root = div().flex().flex_col().gap_1().child(div().text_xs().text_color(rgb(MUTED)).child(
            "Enemy behaviour trees for the ai-behaviour starter kit (Setup → Starter kits). Trees live in Design/ai/*.toml; Build writes a BehaviourTreeAsset to assign to an EnemyBrain. In Play Mode, watch an enemy live. Agents use ai_tree_check / ai_tree_build / ai_debug. See docs/enemy-ai.md.",
        ));
        if !has_project {
            return root.child(div().text_xs().text_color(rgb(MUTED)).child("Open a project first."));
        }

        // ------------------------------------------------------------ files + templates
        let mut files = div().flex().flex_wrap().gap_1().items_center().child(button("ai-reload", "↻ Reload", MUTED).on_click(cx.listener(|this, _, _, cx| {
            this.enemy_ai_ui.selected = None;
            this.ai_reload_list();
            cx.notify();
        })));
        for (i, f) in self.enemy_ai_ui.files.iter().enumerate() {
            let sel = self.enemy_ai_ui.selected.as_deref() == Some(f.path.as_str());
            let p = f.path.clone();
            files = files.child(button(sid(&[&"ai-file", &i]), f.name.clone(), if sel { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                if this.enemy_ai_ui.dirty {
                    this.enemy_ai_ui.status = Some(("unsaved edits — Save or Discard first".into(), WARN));
                } else {
                    this.ai_open(&p);
                }
                cx.notify();
            })));
        }
        root = root.child(files);
        let mut tpl = div().flex().gap_1().items_center().child(div().w(px(260.)).child(self.enemy_ai_ui.new_name.clone()));
        for (id, title, _) in ai_tree::TEMPLATES {
            tpl = tpl.child(button(sid(&[&"ai-tpl", id]), format!("+ {title}"), OK).on_click(cx.listener(move |this, _, _, cx| {
                let Some(s) = this.backend.studio() else { return };
                let name = this.enemy_ai_ui.new_name.read(cx).text.trim().to_owned();
                let name = if name.is_empty() { id.to_string() } else { name };
                match ai_tree::create_from_template(&s.paths.root, id, &name) {
                    Ok(rel) => {
                        this.enemy_ai_ui.new_name.update(cx, |t, _| t.text.clear());
                        this.enemy_ai_ui.files = ai_tree::list(&s.paths.root);
                        this.ai_open(&rel);
                        this.enemy_ai_ui.status = Some((format!("created {rel}"), OK));
                    }
                    Err(e) => this.enemy_ai_ui.status = Some((format!("{e:#}"), ERR)),
                }
                cx.notify();
            })));
        }
        root = root.child(tpl);
        if let Some((msg, color)) = &self.enemy_ai_ui.status {
            root = root.child(div().text_xs().text_color(rgb(*color)).child(msg.clone()));
        }
        if self.enemy_ai_ui.files.is_empty() {
            return root.child(div().text_xs().text_color(rgb(MUTED)).child("No trees yet — name an enemy and pick a template above."));
        }
        if let Some(e) = &self.enemy_ai_ui.error {
            return root.child(div().text_xs().text_color(rgb(ERR)).child(e.clone()));
        }
        let (Some(tree), Some(report)) = (self.enemy_ai_ui.tree.clone(), self.enemy_ai_ui.report.clone()) else {
            return root;
        };

        // ------------------------------------------------------------ summary + actions
        let rel = self.enemy_ai_ui.selected.clone().unwrap_or_default();
        let dirty = self.enemy_ai_ui.dirty;
        let building = self.enemy_ai_ui.building;
        let abs = self.backend.studio().map(|s| s.paths.root.join(&rel));
        root = root.child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .items_center()
                .child(chip(format!("{} · {} nodes · {} ticks/s", tree.name, tree.nodes.len(), tree.tick_rate), ACCENT))
                .child(chip(if report.errors() == 0 { "no errors".to_string() } else { format!("{} error(s)", report.errors()) }, if report.errors() == 0 { OK } else { ERR }))
                .when(report.warnings() > 0, |d| d.child(chip(format!("{} warning(s)", report.warnings()), WARN)))
                .when(dirty, |d| {
                    d.child(primary("ai-save", "Save", OK).on_click(cx.listener(|this, _, _, cx| {
                        this.ai_save();
                        cx.notify();
                    })))
                    .child(button("ai-discard", "Discard edits", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(p) = this.enemy_ai_ui.selected.clone() {
                            this.ai_open(&p);
                        }
                        cx.notify();
                    })))
                })
                .when_some(abs, |d, p| d.child(button("ai-open", "Open in editor", MUTED).on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&p)))))
                .child(
                    primary("ai-build", if building { "Building…" } else { "Build in Unity" }, if report.errors() == 0 { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                        let errs = this.enemy_ai_ui.report.as_ref().map(|r| r.errors()).unwrap_or(1);
                        if errs > 0 {
                            this.enemy_ai_ui.status = Some(("fix the errors first — Build refuses trees with errors".into(), ERR));
                        } else if !this.enemy_ai_ui.building {
                            this.ai_build(cx);
                        }
                        cx.notify();
                    })),
                ),
        );

        // ------------------------------------------------------------ graph
        let live: Option<BTreeMap<String, ai_tree::Status>> = self.enemy_ai_ui.last.as_ref().map(|s| s.status_map());
        let g = ai_tree::to_graph(&tree, &report.findings, live.as_ref());
        let selected = self.enemy_ai_ui.node.clone();
        root = root
            .child(self.nav.sections.heading("Tree", "TREE"))
            .child(div().text_xs().text_color(rgb(MUTED)).child("Click a node to inspect and edit it. Borders: red error · yellow warning — while watching: yellow running · green success · red failure."))
            .child(graph_view("ai-graph", &g, 320.0, selected.as_deref(), |app: &mut StudioApp, id| app.enemy_ai_ui.node = Some(id), cx));

        // ------------------------------------------------------------ inspector
        root = root.child(self.ai_inspector(&tree, &report, cx));

        // ------------------------------------------------------------ live debugger
        root = root.child(self.ai_debugger(&tree, cx));

        // ------------------------------------------------------------ blackboard
        let keys = tree.keys();
        let live_bb = self.enemy_ai_ui.last.as_ref().map(|s| s.blackboard.clone()).unwrap_or_default();
        let mut bb = div().flex().flex_col().gap_0p5();
        for (k, t) in &keys {
            let reserved = catalog::reserved(k).is_some();
            let used = report.keys_used.contains_key(k);
            let val = live_bb.get(k).map(|v| v.to_string()).unwrap_or_default();
            bb = bb.child(
                div()
                    .flex()
                    .gap_2()
                    .child(div().w(px(150.)).text_xs().font_family(MONO).text_color(rgb(if used { TEXT } else { MUTED })).child(k.clone()))
                    .child(div().w(px(70.)).text_xs().text_color(rgb(MUTED)).child(t.label()))
                    .child(div().w(px(80.)).text_xs().text_color(rgb(MUTED)).child(if reserved { "reserved" } else { "declared" }))
                    .child(div().flex_1().text_xs().text_color(rgb(ACCENT)).truncate().child(val)),
            );
        }
        root = root
            .child(self.nav.sections.heading("Blackboard", SharedString::from(format!("BLACKBOARD ({} keys)", keys.len()))))
            .child(bb)
            .child(
                div()
                    .flex()
                    .gap_1()
                    .items_center()
                    .child(div().w(px(320.)).child(self.enemy_ai_ui.key.clone()))
                    .child(button("ai-key", "Set key", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        let raw = this.enemy_ai_ui.key.read(cx).text.clone();
                        let (k, v) = raw.split_once('=').map(|(a, b)| (a.trim().to_owned(), b.trim().to_owned())).unwrap_or((raw.trim().to_owned(), String::new()));
                        this.ai_edit(|t| t.set_key(&k, &v).map(|_| if v.is_empty() { format!("removed key {k}") } else { format!("{k} = {v}") }));
                        this.enemy_ai_ui.key.update(cx, |t, _| t.text.clear());
                        cx.notify();
                    }))),
            );

        // ------------------------------------------------------------ findings
        root = root.child(self.nav.sections.heading("Findings", SharedString::from(format!("FINDINGS ({})", report.findings.len()))));
        if report.findings.is_empty() {
            root = root.child(div().text_xs().text_color(rgb(OK)).child("Clean: every node is reachable, every key declared, every leaf known."));
        }
        root.children(report.findings.iter().take(200).enumerate().map(|(i, f)| finding_row(50_000 + i, f)))
    }

    fn ai_inspector(&self, tree: &TreeDef, report: &TreeReport, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = &self.enemy_ai_ui;
        let mut col = div().flex().flex_col().gap_1().child(self.nav.sections.heading("Inspector", "NODE"));
        let Some(id) = ui.node.clone() else {
            return col.child(div().text_xs().text_color(rgb(MUTED)).child("Select a node in the graph."));
        };
        let Some(n) = tree.node(&id).cloned() else {
            return col.child(div().text_xs().text_color(rgb(MUTED)).child("Node removed."));
        };
        let ty = n.node_type();
        col = col.child(
            div()
                .flex()
                .gap_2()
                .items_center()
                .child(chip(ty.map(|t| t.label()).unwrap_or("unknown"), ACCENT))
                .child(div().text_sm().text_color(rgb(TEXT)).child(n.label()))
                .child(div().text_xs().font_family(MONO).text_color(rgb(MUTED)).child(format!("id {}", n.id))),
        );
        if let Some(spec) = catalog::leaf(&n.name) {
            col = col.child(div().text_xs().text_color(rgb(MUTED)).child(spec.description));
            let args: Vec<String> = spec.args.iter().map(|a| match a.default { Some(d) => format!("{} (default {d})", a.name), None => format!("{} (required)", a.name) }).collect();
            if !args.is_empty() {
                col = col.child(div().text_xs().text_color(rgb(MUTED)).child(format!("arguments: {}", args.join(", "))));
            }
        }
        if !n.args.is_empty() {
            col = col.child(div().text_xs().font_family(MONO).text_color(rgb(TEXT)).child(validate::args_text(&n.args)));
        }
        for f in report.findings.iter().filter(|f| f.subject == n.id) {
            col = col.child(div().text_xs().text_color(rgb(if f.severity == Severity::Error { ERR } else { WARN })).child(format!("{} — {}", f.message, f.hint)));
        }
        if ty.is_some_and(|t| t.is_leaf()) {
            let nid = n.id.clone();
            col = col.child(
                div()
                    .flex()
                    .gap_1()
                    .items_center()
                    .child(div().w(px(320.)).child(ui.arg.clone()))
                    .child(button("ai-arg", "Set argument", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                        let raw = this.enemy_ai_ui.arg.read(cx).text.clone();
                        let (k, v) = raw.split_once('=').map(|(a, b)| (a.trim().to_owned(), b.trim().to_owned())).unwrap_or((raw.trim().to_owned(), String::new()));
                        let id = nid.clone();
                        this.ai_edit(|t| t.set_arg(&id, &k, &v).map(|_| if v.is_empty() { format!("{id}: removed {k}") } else { format!("{id}: {k} = {v}") }));
                        this.enemy_ai_ui.arg.update(cx, |t, _| t.text.clear());
                        cx.notify();
                    }))),
            );
        }
        // structure edits
        let mut row = div().flex().flex_wrap().gap_1().items_center();
        if n.id != tree.root {
            let (a, b, c) = (n.id.clone(), n.id.clone(), n.id.clone());
            row = row
                .child(button("ai-up", "▲ Move up", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                    let id = a.clone();
                    this.ai_edit(|t| t.move_node(&id, -1).map(|_| format!("moved {id} up")));
                    cx.notify();
                })))
                .child(button("ai-down", "▼ Move down", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                    let id = b.clone();
                    this.ai_edit(|t| t.move_node(&id, 1).map(|_| format!("moved {id} down")));
                    cx.notify();
                })))
                .child(button("ai-del", "✕ Remove (with its subtree)", ERR).on_click(cx.listener(move |this, _, _, cx| {
                    let id = c.clone();
                    this.ai_edit(|t| t.remove_node(&id).map(|n| format!("removed {n} node(s)")));
                    this.enemy_ai_ui.node = None;
                    cx.notify();
                })));
        }
        col = col.child(row);
        let can_add = ty.is_some_and(|t| t.is_composite() || (t.is_decorator() && n.children.is_empty()));
        if can_add {
            let mut types = div().flex().flex_wrap().gap_1().items_center().child(div().text_xs().text_color(rgb(MUTED)).child("Add child:"));
            for (i, t) in ADD_TYPES.iter().enumerate() {
                let t = *t;
                let sel = ui.add_type == t;
                types = types.child(button(sid(&[&"ai-at", &i]), t.label(), if sel { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                    this.enemy_ai_ui.add_type = t;
                    cx.notify();
                })));
            }
            col = col.child(types);
            if ui.add_type.is_leaf() {
                let want = if ui.add_type == NodeType::Action { LeafKind::Action } else { LeafKind::Condition };
                let mut leaves = div().flex().flex_wrap().gap_1();
                for (i, l) in catalog::LEAVES.iter().filter(|l| l.kind == want).enumerate() {
                    let name = l.name;
                    leaves = leaves.child(button(sid(&[&"ai-leaf", &i]), name, MUTED).on_click(cx.listener(move |this, _, _, cx| {
                        this.enemy_ai_ui.leaf_name.update(cx, |t, _| t.text = name.to_owned());
                        cx.notify();
                    })));
                }
                for (i, c) in tree.custom.iter().enumerate() {
                    let name = c.clone();
                    leaves = leaves.child(button(sid(&[&"ai-cust", &i]), format!("{c} (custom)"), MUTED).on_click(cx.listener(move |this, _, _, cx| {
                        this.enemy_ai_ui.leaf_name.update(cx, |t, _| t.text = name.clone());
                        cx.notify();
                    })));
                }
                col = col.child(leaves);
            }
            let parent = n.id.clone();
            col = col.child(
                div()
                    .flex()
                    .gap_1()
                    .items_center()
                    .child(div().w(px(320.)).child(ui.leaf_name.clone()))
                    .child(primary("ai-add", format!("+ Add {}", ui.add_type.label()), OK).on_click(cx.listener(move |this, _, _, cx| {
                        let name = this.enemy_ai_ui.leaf_name.read(cx).text.trim().to_owned();
                        let ty = this.enemy_ai_ui.add_type;
                        if ty.is_leaf() && name.is_empty() {
                            this.enemy_ai_ui.status = Some(("pick or type a leaf name first".into(), WARN));
                            cx.notify();
                            return;
                        }
                        let p = parent.clone();
                        let mut new_id = None;
                        this.ai_edit(|t| {
                            let id = t.add_child(&p, ty, &name)?;
                            new_id = Some(id.clone());
                            Ok(format!("added {id} under {p}"))
                        });
                        if let Some(id) = new_id {
                            this.enemy_ai_ui.node = Some(id);
                            this.enemy_ai_ui.leaf_name.update(cx, |t, _| t.text.clear());
                        }
                        cx.notify();
                    }))),
            );
        }
        col
    }

    fn ai_debugger(&self, tree: &TreeDef, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = &self.enemy_ai_ui;
        let mut col = div().flex().flex_col().gap_1().child(self.nav.sections.heading("Debugger", "LIVE DEBUGGER (Play Mode)"));
        let mut row = div().flex().flex_wrap().gap_1().items_center().child(button("ai-find", "Find enemies", ACCENT).on_click(cx.listener(|this, _, _, cx| {
            this.ai_find_agents(cx);
            cx.notify();
        })));
        for (i, a) in ui.agents.iter().enumerate() {
            let watching = ui.watching.as_deref() == Some(a.id.as_str());
            let id = a.id.clone();
            row = row.child(button(sid(&[&"ai-ag", &i]), format!("{} · {}", a.name, if a.tree.is_empty() { "no tree" } else { a.tree.as_str() }), if watching { WARN } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                let next = if this.enemy_ai_ui.watching.as_deref() == Some(id.as_str()) { None } else { Some(id.clone()) };
                this.ai_watch(next, cx);
                cx.notify();
            })));
        }
        if ui.watching.is_some() {
            row = row.child(button("ai-stop", "Stop watching", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.ai_watch(None, cx);
                cx.notify();
            })));
        }
        col = col.child(row);
        if let Some(e) = &ui.debug_error {
            col = col.child(div().text_xs().text_color(rgb(WARN)).child(e.clone()));
        }
        if ui.agents.is_empty() && ui.debug_error.is_none() {
            col = col.child(div().text_xs().text_color(rgb(MUTED)).child("Press Play in Unity, then Find enemies. Click an enemy to watch it; click again to stop."));
        }
        if let (Some(agent), Some(snap)) = (&ui.watching, &ui.last) {
            let path: Vec<String> = snap.path.iter().map(|id| tree.node(id).map(|n| n.label()).unwrap_or_else(|| id.clone())).collect();
            col = col
                .child(div().text_xs().text_color(rgb(TEXT)).child(format!("{agent} · frame {} · t {:.2}s", snap.frame, snap.time)))
                .child(div().text_xs().text_color(rgb(WARN)).child(if path.is_empty() { "running: — (the root finished this tick)".to_owned() } else { format!("running: {}", path.join(" → ")) }));
            let failed: Vec<&String> = snap.statuses.iter().filter(|(_, s)| s.as_str() == "failure").map(|(k, _)| k).collect();
            if !failed.is_empty() {
                col = col.child(div().text_xs().text_color(rgb(MUTED)).truncate().child(format!("failed this tick: {}", failed.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "))));
            }
        } else if ui.watching.is_some() {
            col = col.child(div().text_xs().text_color(rgb(MUTED)).child("Waiting for the first tick…"));
        }
        col
    }
}
