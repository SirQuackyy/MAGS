//! Architecture tab: the project's guardrails (`.gamedev-agent/architecture.toml`) — presets,
//! "Suggest from current code", a layer diagram (allowed links, plus what the code actually does,
//! with violations in red), a per-layer editor, rule actions in plain language, naming & limits,
//! and the violation list. Agents read the same rules (instructions + `architecture_check`); only
//! you change them here.

use super::perf::tip;
use super::StudioApp;
use crate::widgets::{button, chip, primary, theme::*, TextInput};
use gpui::{div, prelude::*, px, rgb, Context, Entity, SharedString};
use std::sync::Arc;
use studio_core::code_health::guardrails::check::{self, ArchReport, EdgeStatus};
use studio_core::code_health::guardrails::{self, Action, ArchitectureConfig, Layer};
use studio_core::events::Level;

const PAGE: usize = 50;

/// How layer A may reach layer B.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Link {
    None,
    Uses,
    EventsOnly,
}

impl Link {
    pub fn of(layer: &Layer, other: &str) -> Self {
        if layer.may_use.iter().any(|m| m == other) {
            Link::Uses
        } else if layer.events_only.iter().any(|m| m == other) {
            Link::EventsOnly
        } else {
            Link::None
        }
    }

    /// Click cycles: not allowed → may use → events only → not allowed.
    pub fn next(self) -> Self {
        match self {
            Link::None => Link::Uses,
            Link::Uses => Link::EventsOnly,
            Link::EventsOnly => Link::None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Link::None => "not allowed",
            Link::Uses => "may use",
            Link::EventsOnly => "events only",
        }
    }
}

/// Set how `layer` may reach `other`.
pub fn set_link(layer: &mut Layer, other: &str, link: Link) {
    layer.may_use.retain(|m| m != other);
    layer.events_only.retain(|m| m != other);
    match link {
        Link::Uses => layer.may_use.push(other.to_owned()),
        Link::EventsOnly => layer.events_only.push(other.to_owned()),
        Link::None => {}
    }
}

/// "a, b ,, c" → ["a", "b", "c"]
pub fn parse_list(s: &str) -> Vec<String> {
    s.split([',', '\n']).map(str::trim).filter(|x| !x.is_empty()).map(str::to_owned).collect()
}

fn link_color(s: EdgeStatus) -> u32 {
    match s {
        EdgeStatus::Allowed => OK,
        EdgeStatus::EventsOnly => ACCENT,
        EdgeStatus::Violation => ERR,
    }
}

fn action_color(a: Action) -> u32 {
    match a {
        Action::Block => ERR,
        Action::Warn => WARN,
        Action::Off => MUTED,
    }
}

pub(super) struct ArchUi {
    loaded: bool,
    /// Rules on disk (None = no rules file).
    saved: Option<ArchitectureConfig>,
    /// What you are editing.
    draft: Option<ArchitectureConfig>,
    report: Option<Arc<ArchReport>>,
    running: bool,
    error: Option<String>,
    notes: Vec<String>,
    selected: Option<String>,
    rule_filter: Option<String>,
    layer_filter: Option<String>,
    shown: usize,
    paths: Entity<TextInput>,
    description: Entity<TextInput>,
    forbidden: Entity<TextInput>,
    release: Entity<TextInput>,
    new_layer: Entity<TextInput>,
    ns_root: Entity<TextInput>,
    ns_prefix: Entity<TextInput>,
    asm_prefix: Entity<TextInput>,
    max_file: Entity<TextInput>,
    max_class: Entity<TextInput>,
    events: Entity<TextInput>,
}

fn input(cx: &mut Context<StudioApp>, placeholder: &str) -> Entity<TextInput> {
    cx.new(|cx| TextInput::new(cx, placeholder, false))
}

fn set_text(e: &Entity<TextInput>, text: String, cx: &mut Context<StudioApp>) {
    e.update(cx, |t, _| t.text = text);
}

fn read(e: &Entity<TextInput>, cx: &mut Context<StudioApp>) -> String {
    e.read(cx).text.trim().to_owned()
}

impl ArchUi {
    pub(super) fn new(cx: &mut Context<StudioApp>) -> Self {
        Self {
            loaded: false,
            saved: None,
            draft: None,
            report: None,
            running: false,
            error: None,
            notes: vec![],
            selected: None,
            rule_filter: None,
            layer_filter: None,
            shown: PAGE,
            paths: input(cx, "Folders, comma-separated (Assets/_Project/Scripts/Gameplay/, Assets/**/Editor/)"),
            description: input(cx, "What lives in this layer"),
            forbidden: input(cx, "Forbidden calls, e.g. FindObjectOfType, GameObject.Find, SendMessage"),
            release: input(cx, "Editor/dev-build-only calls, e.g. Debug.Log*"),
            new_layer: input(cx, "New layer name"),
            ns_root: input(cx, "Namespace root folder, e.g. Assets/_Project/Scripts"),
            ns_prefix: input(cx, "Namespace prefix, e.g. Game"),
            asm_prefix: input(cx, "Assembly name prefix, e.g. Game. (empty = no rule)"),
            max_file: input(cx, "Max lines per file (0 = no limit)"),
            max_class: input(cx, "Max lines per class (0 = no limit)"),
            events: input(cx, "Event type names, e.g. *Event, *EventChannel, I*Listener"),
        }
    }

    fn dirty(&self) -> bool {
        self.draft != self.saved
    }
}

impl StudioApp {
    fn arch_load(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        self.arch.loaded = true;
        match ArchitectureConfig::load(&s.paths.root) {
            Ok(c) => {
                self.arch.saved = c.clone();
                self.arch.draft = c;
                self.arch.error = None;
            }
            Err(e) => self.arch.error = Some(format!("{e:#} — fix the file or pick a preset to start over")),
        }
        self.arch_fill_naming(cx);
    }

    fn arch_fill_naming(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.arch.draft.clone() else { return };
        set_text(&self.arch.ns_root, c.naming.namespace_root.clone(), cx);
        set_text(&self.arch.ns_prefix, c.naming.namespace_prefix.clone(), cx);
        set_text(&self.arch.asm_prefix, c.naming.asmdef_prefix.clone(), cx);
        set_text(&self.arch.max_file, c.limits.max_file_lines.to_string(), cx);
        set_text(&self.arch.max_class, c.limits.max_class_lines.to_string(), cx);
        set_text(&self.arch.events, c.events.type_patterns.join(", "), cx);
    }

    fn arch_select(&mut self, name: Option<String>, cx: &mut Context<Self>) {
        self.arch.selected = name.clone();
        let layer = name.and_then(|n| self.arch.draft.as_ref().and_then(|c| c.layer(&n).cloned()));
        if let Some(l) = layer {
            set_text(&self.arch.paths, l.paths.join(", "), cx);
            set_text(&self.arch.description, l.description.clone(), cx);
            set_text(&self.arch.forbidden, l.forbidden_apis.join(", "), cx);
            set_text(&self.arch.release, l.release_forbidden_apis.join(", "), cx);
        }
        cx.notify();
    }

    fn arch_edit(&mut self, f: impl FnOnce(&mut ArchitectureConfig), cx: &mut Context<Self>) {
        if let Some(c) = self.arch.draft.as_mut() {
            f(c);
        }
        cx.notify();
    }

    /// Text fields of the selected layer → draft.
    fn arch_apply_layer(&mut self, cx: &mut Context<Self>) {
        let Some(name) = self.arch.selected.clone() else { return };
        let (paths, desc, forb, rel) = (parse_list(&read(&self.arch.paths, cx)), read(&self.arch.description, cx), parse_list(&read(&self.arch.forbidden, cx)), parse_list(&read(&self.arch.release, cx)));
        self.arch_edit(
            |c| {
                if let Some(l) = c.layers.iter_mut().find(|l| l.name == name) {
                    l.paths = paths;
                    l.description = desc;
                    l.forbidden_apis = forb;
                    l.release_forbidden_apis = rel;
                }
            },
            cx,
        );
    }

    fn arch_apply_naming(&mut self, cx: &mut Context<Self>) {
        let (root, prefix, asm, events) = (read(&self.arch.ns_root, cx), read(&self.arch.ns_prefix, cx), read(&self.arch.asm_prefix, cx), parse_list(&read(&self.arch.events, cx)));
        let (mf, mc) = (read(&self.arch.max_file, cx), read(&self.arch.max_class, cx));
        let (Ok(mf), Ok(mc)) = (mf.parse::<usize>(), mc.parse::<usize>()) else {
            self.arch.error = Some("limits must be whole numbers (0 = no limit)".into());
            cx.notify();
            return;
        };
        self.arch.error = None;
        self.arch_edit(
            |c| {
                c.naming.namespace_root = root.trim_end_matches('/').to_owned();
                c.naming.namespace_prefix = prefix;
                c.naming.asmdef_prefix = asm;
                c.limits.max_file_lines = mf;
                c.limits.max_class_lines = mc;
                if !events.is_empty() {
                    c.events.type_patterns = events;
                }
            },
            cx,
        );
    }

    fn arch_add_layer(&mut self, cx: &mut Context<Self>) {
        let name: String = read(&self.arch.new_layer, cx).chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        if name.is_empty() {
            return;
        }
        if self.arch.draft.as_ref().is_some_and(|c| c.layer(&name).is_some()) {
            self.arch.error = Some(format!("a layer named {name} already exists"));
            cx.notify();
            return;
        }
        let path = format!("Assets/_Project/Scripts/{name}/");
        self.arch_edit(|c| c.layers.push(Layer { name: name.clone(), paths: vec![path], ..Default::default() }), cx);
        set_text(&self.arch.new_layer, String::new(), cx);
        self.arch_select(Some(name), cx);
    }

    fn arch_remove_layer(&mut self, name: String, cx: &mut Context<Self>) {
        self.arch_edit(
            |c| {
                c.layers.retain(|l| l.name != name);
                for l in &mut c.layers {
                    l.may_use.retain(|m| m != &name);
                    l.events_only.retain(|m| m != &name);
                }
            },
            cx,
        );
        self.arch.selected = None;
    }

    fn arch_save(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let Some(c) = self.arch.draft.clone() else { return };
        match c.save(&s.paths.root) {
            Ok(()) => {
                self.arch.saved = Some(c);
                self.arch.error = None;
                self.backend.log(Level::Info, "architecture", format!("saved {} — commit it so collaborators and the merge gate share the rules", guardrails::FILE));
                self.arch_check(cx);
            }
            Err(e) => self.arch.error = Some(format!("not saved: {e:#}")),
        }
        cx.notify();
    }

    fn arch_check(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let Some(cfg) = self.arch.draft.clone() else { return };
        if self.arch.running {
            return;
        }
        self.arch.running = true;
        let root = s.paths.root.clone();
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { check::analyze(&root, &cfg, &check::CheckOptions::default()) }).await;
            let _ = this.update(cx, |app, cx| {
                app.arch.running = false;
                match r {
                    Ok(rep) => {
                        app.backend.log(Level::Info, "architecture", format!("{} blocking, {} warning(s) in {} scripts ({} ms)", rep.count(Action::Block), rep.count(Action::Warn), rep.files, rep.ms));
                        app.arch.shown = PAGE;
                        app.arch.report = Some(Arc::new(rep));
                    }
                    Err(e) => app.arch.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn arch_suggest(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let root = s.paths.root.clone();
        self.arch.running = true;
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { guardrails::suggest::suggest(&root) }).await;
            let _ = this.update(cx, |app, cx| {
                app.arch.running = false;
                match r {
                    Ok(sg) => {
                        app.arch.draft = Some(sg.config);
                        app.arch.notes = sg.notes;
                        app.arch.selected = None;
                        app.arch_fill_naming(cx);
                        app.arch.report = None;
                        app.arch_check(cx);
                    }
                    Err(e) => app.arch.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn arch_preset(&mut self, id: &str, cx: &mut Context<Self>) {
        self.arch.draft = guardrails::preset(id);
        self.arch.notes = vec!["Preset loaded — not saved yet. Review the layers, then Save rules.".to_owned()];
        self.arch.selected = None;
        self.arch_fill_naming(cx);
        self.arch_check(cx);
    }

    pub(super) fn architecture_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        if self.backend.studio().is_none() {
            return div().text_xs().text_color(rgb(MUTED)).child("Open a Unity project to set up its architecture rules.").into_any_element();
        }
        if !self.arch.loaded {
            self.arch_load(cx);
        }
        let root = self.backend.studio().map(|s| s.paths.root.clone()).unwrap_or_default();
        let mut col = div().flex().flex_col().gap_1();
        col = col.child(div().text_xs().text_color(rgb(MUTED)).child(
            "Guardrails for how your code is organised. Each layer is a set of folders; you decide which layers it may use (or only through events). Agents see these rules in their instructions and with architecture_check, and the merge gate rejects new violations of \"block\" rules. Only you can change them — the file is read from your project, never from an agent's branch.",
        ));
        if let Some(e) = &self.arch.error {
            col = col.child(div().text_xs().text_color(rgb(ERR)).child(e.clone()));
        }
        let Some(cfg) = self.arch.draft.clone() else {
            return col.child(self.arch_empty(cx)).into_any_element();
        };
        col = col.child(self.arch_toolbar(&cfg, cx));
        for n in &self.arch.notes {
            col = col.child(div().text_xs().text_color(rgb(WARN)).child(format!("• {n}")));
        }
        for p in cfg.problems() {
            col = col.child(div().text_xs().text_color(rgb(ERR)).child(format!("⚠ {p}")));
        }
        col = col.child(self.nav.sections.heading("Layers", "LAYERS — click one to edit (top depends on bottom)"));
        col = col.child(self.arch_diagram(&cfg, cx));
        if let Some(sel) = self.arch.selected.clone().and_then(|n| cfg.layer(&n).cloned()) {
            col = col.child(self.arch_inspector(&cfg, &sel, cx));
        }
        col = col.child(
            div()
                .flex()
                .gap_1()
                .items_center()
                .child(div().w(px(220.)).child(self.arch.new_layer.clone()))
                .child(button("ar-add", "+ Add layer", ACCENT).on_click(cx.listener(|this, _, _, cx| this.arch_add_layer(cx)))),
        );
        col = col.child(self.nav.sections.heading("Rules", "RULES — what happens when one is broken"));
        col = col.child(self.arch_rules(&cfg, cx));
        col = col.child(self.nav.sections.heading("Naming", "NAMING, EVENTS & LIMITS"));
        col = col.child(self.arch_naming(cx));
        col = col.child(self.arch_violations(&root, cx));
        col.into_any_element()
    }

    fn arch_empty(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut c = div().flex().flex_col().gap_2().p_2().rounded_md().bg(rgb(PANEL2));
        c = c.child(div().text_sm().text_color(rgb(TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).child("No architecture rules yet"));
        c = c.child(div().text_xs().text_color(rgb(MUTED)).child("Start from a preset or let the studio read your code and suggest layers. Nothing is saved until you click Save rules."));
        let mut row = div().flex().flex_wrap().gap_2();
        for (id, title, desc) in guardrails::PRESETS {
            let id = *id;
            row = row.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .w(px(260.))
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .child(div().text_xs().text_color(rgb(TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).child(*title))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(*desc))
                    .child(button(SharedString::from(format!("ar-p-{id}")), "Use this preset", ACCENT).on_click(cx.listener(move |this, _, _, cx| this.arch_preset(id, cx)))),
            );
        }
        c = c.child(row);
        c = c.child(primary("ar-suggest0", if self.arch.running { "Reading your code…" } else { "Suggest from current code" }, ACCENT).on_click(cx.listener(|this, _, _, cx| this.arch_suggest(cx))));
        c.into_any_element()
    }

    fn arch_toolbar(&mut self, cfg: &ArchitectureConfig, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut row = div().flex().flex_wrap().gap_1().items_center();
        row = row.child(div().text_xs().text_color(rgb(MUTED)).child("Mode:"));
        for (m, label, help) in [("enforce", "Enforce", "\"block\" rules stop the merge"), ("warn", "Warn only", "report everything, never block"), ("off", "Off", "no checks, no agent instructions")] {
            let on = cfg.mode == m;
            row = row.child(
                button(SharedString::from(format!("ar-mode-{m}")), label, if on { ACCENT } else { MUTED })
                    .tooltip(tip(help))
                    .on_click(cx.listener(move |this, _, _, cx| this.arch_edit(|c| c.mode = m.to_owned(), cx))),
            );
        }
        row = row.child(div().w(px(12.)));
        row = row.child(primary("ar-check", if self.arch.running { "Checking…" } else { "Check now" }, ACCENT).on_click(cx.listener(|this, _, _, cx| this.arch_check(cx))));
        row = row.child(button("ar-suggest", "Suggest from current code", MUTED).tooltip(tip("Replace the draft with layers inferred from your folders/assemblies and the dependencies your code already has")).on_click(cx.listener(|this, _, _, cx| this.arch_suggest(cx))));
        for (id, title, _) in guardrails::PRESETS {
            let id = *id;
            row = row.child(button(SharedString::from(format!("ar-lp-{id}")), format!("Load “{title}”"), MUTED).on_click(cx.listener(move |this, _, _, cx| this.arch_preset(id, cx))));
        }
        let dirty = self.arch.dirty();
        row = row.child(div().flex_1());
        if dirty {
            row = row
                .child(div().text_xs().text_color(rgb(WARN)).child("unsaved changes"))
                .child(button("ar-discard", "Discard", MUTED).on_click(cx.listener(|this, _, _, cx| {
                    this.arch.draft = this.arch.saved.clone();
                    this.arch.notes.clear();
                    this.arch_fill_naming(cx);
                    cx.notify();
                })));
        }
        row = row.child(primary("ar-save", "Save rules", if dirty { OK } else { MUTED }).on_click(cx.listener(|this, _, _, cx| this.arch_save(cx))));
        row.into_any_element()
    }

    fn arch_diagram(&mut self, cfg: &ArchitectureConfig, cx: &mut Context<Self>) -> gpui::AnyElement {
        let rep = self.arch.report.clone();
        let mut col = div().flex().flex_col().gap_1();
        let mut layers: Vec<&Layer> = cfg.ordered_layers();
        layers.reverse(); // top = depends on the ones below
        for l in layers {
            let name = l.name.clone();
            let sel = self.arch.selected.as_deref() == Some(l.name.as_str());
            let stats = rep.as_ref().and_then(|r| r.layers.iter().find(|s| s.name == l.name).cloned());
            let mut rules = div().flex().flex_wrap().gap_1().items_center();
            let uses = if l.may_use.iter().any(|m| m == "*") { "any layer".to_owned() } else if l.may_use.is_empty() { "nothing".to_owned() } else { l.may_use.join(", ") };
            rules = rules.child(div().text_xs().text_color(rgb(MUTED)).child(format!("may use {uses}")));
            if !l.events_only.is_empty() {
                rules = rules.child(chip(format!("events of {}", l.events_only.join(", ")), ACCENT));
            }
            if !l.allow_singletons {
                rules = rules.child(chip("no singletons", MUTED));
            }
            if !l.runtime {
                rules = rules.child(chip("editor-only", MUTED));
            }
            if !l.forbidden_apis.is_empty() {
                rules = rules.child(chip(format!("{} forbidden call(s)", l.forbidden_apis.len()), MUTED));
            }
            let mut observed = div().flex().flex_wrap().gap_1();
            if let Some(r) = &rep {
                for e in r.edges.iter().filter(|e| e.from == l.name) {
                    let label = match e.status {
                        EdgeStatus::Allowed => format!("→ {} · {}", e.to, e.refs),
                        EdgeStatus::EventsOnly => format!("→ {} (events) · {}", e.to, e.refs),
                        EdgeStatus::Violation => format!("→ {} ✗ {} not allowed", e.to, e.violations),
                    };
                    observed = observed.child(chip(label, link_color(e.status)));
                }
            }
            col = col.child(
                div()
                    .id(SharedString::from(format!("ar-l-{}", l.name)))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(if sel { ACCENT } else { BORDER }))
                    .bg(rgb(PANEL2))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let n = if this.arch.selected.as_deref() == Some(name.as_str()) { None } else { Some(name.clone()) };
                        this.arch_select(n, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .items_center()
                            .child(div().text_sm().text_color(rgb(TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).child(l.name.clone()))
                            .child(div().text_xs().text_color(rgb(MUTED)).child(l.paths.join("  ")))
                            .child(div().flex_1())
                            .when_some(stats, |d, s| d.child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} scripts · {} types", s.files, s.types)))),
                    )
                    .when(!l.description.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child(l.description.clone())))
                    .child(rules)
                    .child(observed),
            );
        }
        if let Some(r) = &rep {
            if !r.unlayered.is_empty() {
                col = col.child(div().text_xs().text_color(rgb(WARN)).child(format!("{} script(s) are in no layer (e.g. {}) — add their folders to a layer.", r.unlayered.len(), r.unlayered.first().cloned().unwrap_or_default())));
            }
        } else {
            col = col.child(div().text_xs().text_color(rgb(MUTED)).child("Click Check now to see which layers your code actually uses."));
        }
        col.into_any_element()
    }

    fn arch_inspector(&mut self, cfg: &ArchitectureConfig, l: &Layer, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut c = div().flex().flex_col().gap_1().p_2().rounded_md().border_1().border_color(rgb(ACCENT));
        c = c.child(div().text_xs().text_color(rgb(ACCENT)).font_weight(gpui::FontWeight::SEMIBOLD).child(format!("EDIT LAYER {}", l.name)));
        c = c.child(div().text_xs().text_color(rgb(MUTED)).child("How it may reach each other layer (click to change):"));
        let mut links = div().flex().flex_wrap().gap_1();
        for other in cfg.layers.iter().filter(|o| o.name != l.name) {
            let link = Link::of(l, &other.name);
            let (me, them) = (l.name.clone(), other.name.clone());
            let color = match link {
                Link::Uses => OK,
                Link::EventsOnly => ACCENT,
                Link::None => MUTED,
            };
            links = links.child(
                button(SharedString::from(format!("ar-link-{}-{}", l.name, other.name)), format!("{}: {}", other.name, link.label()), color)
                    .tooltip(tip(match link.next() {
                        Link::Uses => "click: may use everything in this layer",
                        Link::EventsOnly => "click: only its event types (see Events)",
                        Link::None => "click: not allowed",
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let (me, them) = (me.clone(), them.clone());
                        this.arch_edit(
                            |c| {
                                if let Some(l) = c.layers.iter_mut().find(|l| l.name == me) {
                                    let next = Link::of(l, &them).next();
                                    set_link(l, &them, next);
                                }
                            },
                            cx,
                        )
                    })),
            );
        }
        let all = l.may_use.iter().any(|m| m == "*");
        let me = l.name.clone();
        links = links.child(button(SharedString::from(format!("ar-all-{}", l.name)), if all { "☑ may use any layer" } else { "☐ may use any layer" }, if all { OK } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
            let me = me.clone();
            this.arch_edit(
                |c| {
                    if let Some(l) = c.layers.iter_mut().find(|l| l.name == me) {
                        if l.may_use.iter().any(|m| m == "*") {
                            l.may_use.retain(|m| m != "*");
                        } else {
                            l.may_use.push("*".into());
                        }
                    }
                },
                cx,
            )
        })));
        c = c.child(links);
        let field = |label: &str, e: &Entity<TextInput>| div().flex().gap_1().items_center().child(div().w(px(150.)).text_xs().text_color(rgb(MUTED)).child(label.to_owned())).child(div().flex_1().child(e.clone()));
        c = c.child(field("Folders", &self.arch.paths)).child(field("Description", &self.arch.description)).child(field("Forbidden calls", &self.arch.forbidden)).child(field("Editor/dev only", &self.arch.release));
        let (me1, me2, me3) = (l.name.clone(), l.name.clone(), l.name.clone());
        c = c.child(
            div()
                .flex()
                .gap_1()
                .items_center()
                .child(button("ar-sing", if l.allow_singletons { "☑ singletons allowed" } else { "☐ singletons allowed" }, MUTED).on_click(cx.listener(move |this, _, _, cx| {
                    let me = me1.clone();
                    this.arch_edit(|c| c.layers.iter_mut().filter(|l| l.name == me).for_each(|l| l.allow_singletons = !l.allow_singletons), cx)
                })))
                .child(button("ar-rt", if l.runtime { "☑ runtime code (no UnityEditor)" } else { "☐ runtime code (no UnityEditor)" }, MUTED).on_click(cx.listener(move |this, _, _, cx| {
                    let me = me2.clone();
                    this.arch_edit(|c| c.layers.iter_mut().filter(|l| l.name == me).for_each(|l| l.runtime = !l.runtime), cx)
                })))
                .child(div().flex_1())
                .child(primary("ar-apply", "Apply fields", ACCENT).on_click(cx.listener(|this, _, _, cx| this.arch_apply_layer(cx))))
                .child(button("ar-rm", "Remove layer", ERR).on_click(cx.listener(move |this, _, _, cx| this.arch_remove_layer(me3.clone(), cx)))),
        );
        c.into_any_element()
    }

    fn arch_rules(&mut self, cfg: &ArchitectureConfig, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut col = div().flex().flex_col().gap_1();
        if cfg.mode == "warn" {
            col = col.child(div().text_xs().text_color(rgb(WARN)).child("Warn-only mode: nothing blocks right now, whatever a rule says."));
        }
        for (id, _, desc, _) in guardrails::RULES {
            let id = *id;
            let current = cfg.rule_action(id);
            let mut row = div().flex().gap_1().items_center().child(div().flex_1().text_xs().text_color(rgb(TEXT)).child(*desc));
            for a in [Action::Off, Action::Warn, Action::Block] {
                let on = current == a;
                row = row.child(button(SharedString::from(format!("ar-r-{id}-{}", a.label())), a.label(), if on { action_color(a) } else { BORDER }).on_click(cx.listener(move |this, _, _, cx| {
                    this.arch_edit(
                        |c| {
                            if guardrails::rule_info(id).map(|r| r.1) == Some(a) {
                                c.rules.remove(id);
                            } else {
                                c.rules.insert(id.to_owned(), a.label().to_owned());
                            }
                        },
                        cx,
                    )
                })));
            }
            col = col.child(row);
        }
        col.into_any_element()
    }

    fn arch_naming(&mut self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let field = |label: &str, help: &str, e: &Entity<TextInput>| div().flex().gap_1().items_center().child(div().w(px(190.)).text_xs().text_color(rgb(MUTED)).child(label.to_owned())).child(div().flex_1().child(e.clone())).child(div().w(px(260.)).text_xs().text_color(rgb(MUTED)).child(help.to_owned()));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(field("Namespace root", "folder the namespaces follow", &self.arch.ns_root))
            .child(field("Namespace prefix", "Game → Game.Gameplay.Enemies", &self.arch.ns_prefix))
            .child(field("Assembly prefix", "every .asmdef name starts with this", &self.arch.asm_prefix))
            .child(field("Event types", "what \"events only\" links may use", &self.arch.events))
            .child(field("Max lines per file", "0 = no limit", &self.arch.max_file))
            .child(field("Max lines per class", "0 = no limit", &self.arch.max_class))
            .child(div().flex().child(button("ar-naming", "Apply", ACCENT).on_click(cx.listener(|this, _, _, cx| this.arch_apply_naming(cx)))))
            .into_any_element()
    }

    fn arch_violations(&mut self, root: &std::path::Path, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(rep) = self.arch.report.clone() else { return div().into_any_element() };
        let mut col = div().flex().flex_col().gap_1();
        col = col.child(self.nav.sections.heading("Violations", format!("VIOLATIONS ({}) — {} blocking · {} warnings · {} scripts · {} ms", rep.violations.len(), rep.count(Action::Block), rep.count(Action::Warn), rep.files, rep.ms)));
        if rep.violations.is_empty() {
            return col.child(div().text_xs().text_color(rgb(OK)).child("Your code follows every rule.")).into_any_element();
        }
        let mut rules: Vec<&str> = rep.violations.iter().map(|v| v.rule.as_str()).collect();
        rules.sort();
        rules.dedup();
        let mut filters = div().flex().flex_wrap().gap_1();
        for (i, r) in std::iter::once(None).chain(rules.into_iter().map(Some)).enumerate() {
            let on = self.arch.rule_filter.as_deref() == r;
            let rv = r.map(str::to_owned);
            filters = filters.child(button(SharedString::from(format!("ar-vf{i}")), r.unwrap_or("all rules").to_owned(), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.arch.rule_filter = rv.clone();
                this.arch.shown = PAGE;
                cx.notify();
            })));
        }
        let mut layers: Vec<&str> = rep.violations.iter().map(|v| v.layer.as_str()).filter(|l| !l.is_empty()).collect();
        layers.sort();
        layers.dedup();
        for (i, l) in std::iter::once(None).chain(layers.into_iter().map(Some)).enumerate() {
            let on = self.arch.layer_filter.as_deref() == l;
            let lv = l.map(str::to_owned);
            filters = filters.child(button(SharedString::from(format!("ar-lf{i}")), l.map(|x| format!("in {x}")).unwrap_or_else(|| "any layer".into()), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.arch.layer_filter = lv.clone();
                this.arch.shown = PAGE;
                cx.notify();
            })));
        }
        col = col.child(filters);
        let visible: Vec<&check::Violation> = rep.violations.iter().filter(|v| self.arch.rule_filter.as_ref().is_none_or(|r| &v.rule == r)).filter(|v| self.arch.layer_filter.as_ref().is_none_or(|l| &v.layer == l)).collect();
        for (i, v) in visible.iter().take(self.arch.shown).enumerate() {
            let path = root.join(&v.file);
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .p_1()
                    .rounded_md()
                    .bg(rgb(PANEL2))
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .items_center()
                            .child(chip(v.action.label(), action_color(v.action)))
                            .child(chip(v.rule.clone(), MUTED))
                            .child(
                                div()
                                    .id(SharedString::from(format!("ar-v{i}")))
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .font_family(MONO)
                                    .text_color(rgb(ACCENT))
                                    .cursor_pointer()
                                    .child(format!("{}:{}", v.file, v.line))
                                    .on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&path))),
                            ),
                    )
                    .child(div().text_xs().text_color(rgb(TEXT)).child(v.message.clone()))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(v.hint.clone())),
            );
        }
        if visible.len() > self.arch.shown {
            col = col.child(button("ar-more", format!("Show {} more", (visible.len() - self.arch.shown).min(PAGE)), MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.arch.shown += PAGE;
                cx.notify();
            })));
        }
        col.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_cycle_and_lists() {
        let mut l = Layer { name: "UI".into(), may_use: vec!["Core".into()], ..Default::default() };
        assert_eq!(Link::of(&l, "Core"), Link::Uses);
        assert_eq!(Link::of(&l, "Gameplay"), Link::None);
        set_link(&mut l, "Gameplay", Link::None.next());
        assert_eq!(l.may_use, vec!["Core", "Gameplay"]);
        set_link(&mut l, "Gameplay", Link::Uses.next());
        assert_eq!((l.may_use.clone(), l.events_only.clone()), (vec!["Core".to_string()], vec!["Gameplay".to_string()]));
        set_link(&mut l, "Gameplay", Link::EventsOnly.next());
        assert!(l.events_only.is_empty() && Link::of(&l, "Gameplay") == Link::None);
        assert_eq!(parse_list(" a, b ,,c\nd "), vec!["a", "b", "c", "d"]);
    }
}
