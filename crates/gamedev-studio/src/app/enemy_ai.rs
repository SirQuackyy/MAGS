//! Enemy AI tab: behaviour trees for the `ai-behaviour` starter kit.
//!
//! * Trees live in `Design/ai/<enemy>.toml` (new ones from templates). The tab validates them
//!   (`studio_core::ai_tree::validate`), draws them with the shared graph view, and edits them:
//!   select a node → set arguments, add children, remove, reorder; declare blackboard keys. Edits
//!   are written back as flat TOML on Save (hand comments are not kept — "Open in editor" for
//!   free-form editing).
//! * "Build in Unity" compiles the tree and writes its BehaviourTreeAsset (`ai_tree_build`).
//! * Live debugger: in Play Mode, "Find enemies" lists running EnemyBrains; Watch polls
//!   `ai_debug` every 250 ms while the user watches an agent in this project and colours nodes by their last result
//!   (running / success / failure), shows the running path and the live blackboard.

use super::graph_view::graph_view;
use super::narrative::finding_row;
use super::workspace::draft_owner::{Owner, ProjectAction};
use super::StudioApp;
use crate::widgets::{button, chip, primary, theme::*, TextInput};
use gpui::{div, prelude::*, px, rgb, Context, Entity, SharedString};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};
use studio_core::ai_tree::bridge::{AgentInfo, Snapshot};
use studio_core::ai_tree::catalog::{self, LeafKind};
use studio_core::ai_tree::validate::{self, TreeReport};
use studio_core::ai_tree::{self, NodeType, TreeDef, TreeFile};
use studio_core::engine::Studio;
use studio_core::events::Level;
use tokio::task::JoinHandle;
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
    owner: Owner<Studio>,
    loaded: bool,
    selection_epoch: u64,
    source: Option<String>,
    source_hash: String,
    show_templates: bool,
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
    building: BTreeSet<PathBuf>,
    // live debugger
    agents: Vec<AgentInfo>,
    playing: bool,
    watching: Option<(Weak<Studio>, String)>,
    watch_epoch: u64,
    discovery_epoch: u64,
    watch_tail: Option<JoinHandle<()>>,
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
            owner: Owner::default(),
            loaded: false,
            selection_epoch: 0,
            source: None,
            source_hash: String::new(),
            show_templates: false,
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
            building: BTreeSet::new(),
            agents: vec![],
            playing: false,
            watching: None,
            watch_epoch: 0,
            discovery_epoch: 0,
            watch_tail: None,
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
    pub(super) fn ai_track_project(&mut self, active: Option<&Arc<Studio>>, cx: &mut Context<Self>) {
        if self.enemy_ai_ui.owner.owns(active) {
            return;
        }
        self.ai_stop_watch();
        let old = &mut self.enemy_ai_ui;
        let mut fresh = EnemyAiUi::new(cx);
        fresh.owner.bind(active);
        fresh.ticking = old.ticking;
        fresh.watch_tail = old.watch_tail.take();
        fresh.building = std::mem::take(&mut old.building);
        self.enemy_ai_ui = fresh;
    }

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
        ui.selection_epoch = ui.selection_epoch.wrapping_add(1);
        ui.selected = Some(rel.to_owned());
        ui.status = None;
        ui.source = None;
        ui.source_hash.clear();
        ui.node = None;
        ui.dirty = false;
        match ai_tree::load(&s.paths.root, rel) {
            Ok((t, source)) => {
                ui.source_hash = ai_tree::source_hash(&source);
                ui.source = Some(source);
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
        let Some(studio) = self.backend.studio() else { return };
        let ui = &mut self.enemy_ai_ui;
        if !ui.owner.owns(Some(&studio)) {
            return;
        }
        let (Some(rel), Some(tree), Some(before)) = (ui.selected.as_deref(), ui.tree.as_ref(), ui.source.as_deref()) else { return };
        match ai_tree::save_selected(&studio.paths.root, rel, before, tree) {
            Ok(saved) => {
                ui.source_hash = ai_tree::source_hash(&saved);
                ui.source = Some(saved);
                ui.dirty = false;
                ui.status = Some((format!("Saved {rel}"), OK));
            }
            Err(error) => ui.status = Some((format!("{error:#}"), ERR)),
        }
    }

    fn ai_build(&mut self, cx: &mut Context<Self>) {
        let Some(studio) = self.backend.studio() else { return };
        let project = ProjectAction::capture(self, &studio);
        let ui = &mut self.enemy_ai_ui;
        if !ui.owner.owns(Some(&studio)) {
            return;
        }
        if ui.dirty {
            ui.status = Some(("Save the draft before building in Unity.".into(), WARN));
            return;
        }
        let (Some(rel), Some(source)) = (ui.selected.clone(), ui.source.clone()) else { return };
        let root = studio.paths.root.clone();
        if !ui.building.insert(root.clone()) {
            return;
        }
        let selection = ui.selection_epoch;
        ui.status = Some(("Building saved tree in Unity…".into(), MUTED));
        let for_build = rel.clone();
        let handle = self.backend.rt.spawn(async move { studio.ai_tree_build_selected(&for_build, &source).await });
        cx.spawn(async move |this, cx| {
            let result = handle.await.unwrap_or_else(|error| Err(anyhow::anyhow!("{error}")));
            let _ = this.update(cx, |app, cx| {
                let current_project = project.resolve(app).is_some();
                let ui = &mut app.enemy_ai_ui;
                ui.building.remove(&root);
                if current_project && ui.selection_epoch == selection {
                    match result {
                        Ok(value) => {
                            let path = value["path"].as_str().unwrap_or_default();
                            ui.status = Some((format!("Built {path}. Assign it to the enemy’s EnemyBrain in Unity."), OK));
                            app.backend.log(Level::Info, "enemy-ai", format!("{rel} → {path}"));
                        }
                        Err(error) => ui.status = Some((format!("Build failed: {error:#}"), ERR)),
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn ai_find_agents(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let project = ProjectAction::capture(self, &s);
        let ui = &mut self.enemy_ai_ui;
        ui.debug_error = None;
        ui.discovery_epoch = ui.discovery_epoch.wrapping_add(1);
        let discovery = ui.discovery_epoch;
        let handle = self.backend.rt.spawn(async move { s.ai_debug_list().await });
        cx.spawn(async move |this, cx| {
            let r = handle.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
            let _ = this.update(cx, |app, cx| {
                if project.resolve(app).is_none() || app.enemy_ai_ui.discovery_epoch != discovery {
                    return;
                }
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

    // Stop is queued after any in-flight poll so an old watch cannot revive after Stop.
    fn ai_stop_watch(&mut self) {
        let ui = &mut self.enemy_ai_ui;
        ui.watch_epoch = ui.watch_epoch.wrapping_add(1);
        ui.cursor = 0;
        ui.last = None;
        ui.last_poll = None;
        ui.in_flight = false;
        ui.debug_error = None;
        if let Some((studio, agent)) = ui.watching.take() {
            if let Some(studio) = studio.upgrade() {
                let previous = ui.watch_tail.take();
                ui.watch_tail = Some(self.backend.rt.spawn(async move {
                    if let Some(previous) = previous {
                        let _ = previous.await;
                    }
                    let _ = studio.ai_debug_stop(&agent).await;
                }));
            }
        }
    }

    fn ai_watch(&mut self, agent: Option<String>, cx: &mut Context<Self>) {
        self.ai_stop_watch();
        let (Some(studio), Some(agent)) = (self.backend.studio(), agent) else { return };
        let ui = &mut self.enemy_ai_ui;
        if !ui.owner.owns(Some(&studio)) {
            return;
        }
        let source = ui.agents.iter().find(|running| running.id == agent)
            .filter(|running| !running.source_hash.is_empty())
            .and_then(|running| ui.files.iter().find(|file| file.path == running.source_path))
            .map(|file| file.path.clone());
        ui.watching = Some((Arc::downgrade(&studio), agent));
        if let Some(path) = source.filter(|path| !ui.dirty && ui.selected.as_ref() != Some(path)) {
            self.ai_open(&path);
        }
        self.ai_ensure_ticker(cx);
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
                    if app.enemy_ai_ui.watching.is_none() {
                        app.ai_stop_watch();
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
        let Some((studio, agent)) = ui.watching.as_ref() else { return };
        let Some(studio) = studio.upgrade() else {
            self.ai_stop_watch();
            return;
        };
        let project = ProjectAction::capture(self, &studio);
        if project.resolve(self).is_none() {
            self.ai_stop_watch();
            return;
        }
        let (since, epoch, agent) = (ui.cursor, ui.watch_epoch, agent.clone());
        let ui = &mut self.enemy_ai_ui;
        ui.in_flight = true;
        ui.last_poll = Some(Instant::now());
        let previous = ui.watch_tail.take();
        let (reply, receipt) = tokio::sync::oneshot::channel();
        ui.watch_tail = Some(self.backend.rt.spawn(async move {
            if let Some(previous) = previous {
                let _ = previous.await;
            }
            let _ = reply.send(studio.ai_debug_watch(&agent, since).await);
        }));
        cx.spawn(async move |this, cx| {
            let r = receipt.await.unwrap_or_else(|error| Err(anyhow::anyhow!("{error}")));
            let _ = this.update(cx, |app, cx| {
                if project.resolve(app).is_none() || app.enemy_ai_ui.watch_epoch != epoch {
                    return;
                }
                let ui = &mut app.enemy_ai_ui;
                ui.in_flight = false;
                match r {
                    Ok(w) => {
                        ui.playing = w.playing;
                        if w.cursor < ui.cursor || !w.playing || w.error.is_some() {
                            ui.last = None;
                        }
                        ui.cursor = w.cursor;
                        if let Some(last) = w.snapshots.into_iter().last() {
                            ui.last = Some(last);
                        }
                        ui.debug_error = w.error.or_else(|| (!w.playing).then(|| "Play Mode ended".to_owned()));
                    }
                    Err(e) => {
                        ui.last = None;
                        ui.debug_error = Some(format!("{e:#}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn enemy_ai_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.backend.studio();
        self.ai_track_project(active.as_ref(), cx);
        if !self.enemy_ai_ui.loaded {
            self.enemy_ai_ui.loaded = true;
            self.ai_reload_list();
        }
        let root = div().flex().flex_col().gap_1();
        let Some(studio) = self.backend.studio() else {
            return root.child(div().text_xs().text_color(rgb(MUTED)).child("Open a project to edit behaviour trees."));
        };
        let project = ProjectAction::capture(self, &studio);
        let mut root = root;

        // ------------------------------------------------------------ files + templates
        let mut files = div().flex().flex_wrap().gap_1().items_center().child(button("ai-reload", "Refresh files", MUTED).on_click(cx.listener(|this, _, _, cx| {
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
        let files_empty = self.enemy_ai_ui.files.is_empty();
        let show_templates = files_empty || self.enemy_ai_ui.show_templates;
        if !files_empty {
            files = files.child(button("ai-create", if show_templates { "Close templates" } else { "Create tree" }, ACCENT)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.enemy_ai_ui.show_templates = !this.enemy_ai_ui.show_templates;
                    cx.notify();
                })));
        }
        root = root.child(files);
        let mut tpl = div().flex().flex_wrap().gap_1().items_center().child(div().w_full().child(self.enemy_ai_ui.new_name.clone()));
        for (id, title, _) in ai_tree::TEMPLATES {
            let project = project.clone();
            tpl = tpl.child(button(sid(&[&"ai-tpl", id]), format!("+ {title}"), OK).on_click(cx.listener(move |this, _, _, cx| {
                let Some(s) = project.resolve(this) else { return };
                if this.enemy_ai_ui.dirty {
                    this.enemy_ai_ui.status = Some(("Save or discard edits before creating another tree.".into(), WARN));
                    cx.notify();
                    return;
                }
                let name = this.enemy_ai_ui.new_name.read(cx).text.trim().to_owned();
                let name = if name.is_empty() { id.to_string() } else { name };
                match ai_tree::create_from_template(&s.paths.root, id, &name) {
                    Ok(rel) => {
                        this.enemy_ai_ui.new_name.update(cx, |t, _| t.text.clear());
                        this.enemy_ai_ui.files = ai_tree::list(&s.paths.root);
                        this.ai_open(&rel);
                        this.enemy_ai_ui.show_templates = false;
                        this.enemy_ai_ui.status = Some((format!("created {rel}"), OK));
                    }
                    Err(e) => this.enemy_ai_ui.status = Some((format!("{e:#}"), ERR)),
                }
                cx.notify();
            })));
        }
        root = root.when(show_templates, |root| root.child(tpl));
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
        let building = self.enemy_ai_ui.building.contains(&studio.paths.root);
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
                .when(!dirty, |d| d.child(button("ai-reload-source", "Reload selected file", MUTED)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(path) = this.enemy_ai_ui.selected.clone() {
                            this.ai_open(&path);
                        }
                        cx.notify();
                    }))))
                .when_some(abs, |d, p| d.child(button("ai-open", "Open in editor", MUTED).on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&p)))))
                .child(
                    primary("ai-build", if building { "Building…" } else { "Build in Unity" }, if report.errors() == 0 && !dirty && !building { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                        let errs = this.enemy_ai_ui.report.as_ref().map(|r| r.errors()).unwrap_or(1);
                        if errs > 0 {
                            this.enemy_ai_ui.status = Some(("fix the errors first — Build refuses trees with errors".into(), ERR));
                        } else {
                            this.ai_build(cx);
                        }
                        cx.notify();
                    })),
                ),
        );

        // ------------------------------------------------------------ graph
        let matching_snapshot = self.enemy_ai_ui.last.as_ref()
            .filter(|snap| !dirty && snap.matches_source(&rel, &self.enemy_ai_ui.source_hash));
        let live: Option<BTreeMap<String, ai_tree::Status>> = matching_snapshot.map(Snapshot::status_map);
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
        let live_bb = matching_snapshot.map(|s| &s.blackboard);
        let mut bb = div().flex().flex_col().gap_0p5();
        for (k, t) in &keys {
            let reserved = catalog::reserved(k).is_some();
            let used = report.keys_used.contains_key(k);
            let val = live_bb.and_then(|board| board.get(k)).map(ToString::to_string).unwrap_or_default();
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
                    .child(div().flex_1().min_w_0().child(self.enemy_ai_ui.key.clone()))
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
                    .child(div().flex_1().min_w_0().child(ui.arg.clone()))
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
                    .child(div().flex_1().min_w_0().child(ui.leaf_name.clone()))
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
            let watching = ui.watching.as_ref().is_some_and(|(_, id)| id == &a.id);
            let id = a.id.clone();
            row = row.child(button(sid(&[&"ai-ag", &i]), format!("{} · {}", a.name, if a.tree.is_empty() { "no tree" } else { a.tree.as_str() }), if watching { WARN } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                let next = if this.enemy_ai_ui.watching.as_ref().is_some_and(|(_, active)| active == &id) { None } else { Some(id.clone()) };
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
        if let (Some((_, agent)), Some(snap)) = (&ui.watching, &ui.last) {
            let matches = !ui.dirty && ui.selected.as_deref()
                .is_some_and(|path| snap.matches_source(path, &ui.source_hash));
            let path: Vec<String> = snap.path.iter().map(|id| {
                if matches {
                    if let Some(node) = tree.node(id) {
                        return node.label();
                    }
                }
                id.clone()
            }).collect();
            if !matches {
                col = col.child(div().text_xs().text_color(rgb(MUTED))
                    .child("The watched enemy does not match this saved tree. Showing runtime node IDs."));
            }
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
