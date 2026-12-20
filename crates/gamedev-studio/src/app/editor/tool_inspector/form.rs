//! Local, session-bound drafts. The role-scoped tool and its own approval
//! flow remain the only authority for execution.
mod access;
mod access_panel;
mod access_settings;
pub(super) use access_settings::back_to_form;
mod combat;
mod localization;
mod project_file;
mod required;
mod rig;
mod shader;
mod shader_check;
mod sound;

use super::{
    contracts::{self, FORMS},
    *,
};
use crate::widgets::{
    button,
    theme::{ACCENT, MUTED, OK, WARN},
    TextInput,
};
use gpui::{Context, Entity, Subscription};
use std::sync::{Arc, Weak};
use studio_core::engine::Studio;

#[derive(Clone)]
struct Scope {
    tool: &'static str,
    tab: Tab,
    owner: Option<Weak<Studio>>,
    root: Option<PathBuf>,
}
impl Scope {
    fn capture(app: &StudioApp, tool: &'static str) -> Self {
        Self {
            tool,
            tab: app.tab,
            owner: app.backend.studio().as_ref().map(Arc::downgrade),
            root: app.output_root(),
        }
    }
    fn current(&self, app: &StudioApp) -> bool {
        app.tab == self.tab
            && app.editor.tool_detail == Some((self.tab, self.tool))
            && self.same_project(app)
    }

    fn same_project(&self, app: &StudioApp) -> bool {
        self.root == app.output_root()
            && match (&self.owner, app.backend.studio()) {
                (Some(old), Some(now)) => old.ptr_eq(&Arc::downgrade(&now)),
                (None, None) => true,
                _ => false,
            }
    }
}

struct Entry {
    name: &'static str,
    required: bool,
    input: Entity<TextInput>,
}

pub(in crate::app::editor) struct Form {
    scope: Scope,
    key: Arc<()>,
    fields: Vec<Entry>,
    observers: Vec<Subscription>,
    show_options: bool,
    access_role: Option<studio_core::Role>,
    access_visit: Option<Arc<access::Visit>>,
    access_controls: Arc<()>,
    shown: Option<String>,
    combat: Option<Result<combat::Report, String>>,
    rig: Option<Result<rig::Report, &'static str>>,
    localization: Option<Result<localization::Preview, &'static str>>,
    sound: Option<sound::Preview>,
    shader: shader::Draft,
    shader_check: Option<shader_check::Preview>,
    preview_key: Arc<()>,
    note: &'static str,
}

fn choices(spec: &Value) -> Vec<String> {
    if contracts::kind(spec) == "boolean" {
        return vec!["true".into(), "false".into()];
    }
    spec["enum"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| v.to_string())
        })
        .collect()
}

fn hint(spec: &Value) -> String {
    let mut label = match contracts::kind(spec) {
        "object" => "JSON object".into(),
        "array" => format!("Array of {} values", contracts::kind(&spec["items"])),
        "JSON" => "JSON value".into(),
        other => other.to_owned(),
    };
    for (key, lead) in [
        ("minimum", "min"),
        ("maximum", "max"),
        ("minItems", "min items"),
        ("maxItems", "max items"),
    ] {
        if let Some(bound) = spec.get(key) {
            label.push_str(&format!(" · {lead} {bound}"))
        }
    }
    label
}

// A successful insertion must leave its Undo target visible in this window.
fn unavailable(app: &StudioApp) -> Option<&'static str> {
    if app.editor.detached(Group::Inspector) {
        Some("Dock Inspector to edit the request here.")
    } else if app.tab == Tab::Review && !app.editor.review_with_scene() {
        Some("Select With Scene to show the request beside Review.")
    } else if app.tab == Tab::Home && (app.editor.maximized || app.editor.mode == Mode::Playtest) {
        Some("Return to the Studio layout to edit this request.")
    } else {
        None
    }
}

impl Form {
    #[cfg(debug_assertions)]
    pub(in crate::app::editor) fn lab_input(&self) -> Option<Entity<TextInput>> {
        self.fields.first().map(|field| field.input.clone())
    }
    #[cfg(debug_assertions)]
    pub(in crate::app::editor) fn tray(&self, cx: &Context<StudioApp>) -> Value {
        json!({"valid":self.payload(cx).is_ok(),"preview":self.shown.as_deref()==Some(r#"{"name":"LanternDash"}"#),"rows":self.fields.len()})
    }
    #[cfg(debug_assertions)]
    pub(in crate::app::editor) fn catalog_preview(&self, cx: &Context<StudioApp>) -> Value {
        json!({"payload":self.payload(cx).ok(),"shown":self.shown,"options":self.show_options})
    }
    fn new(scope: Scope, spec: &'static Schema, cx: &mut Context<StudioApp>) -> Self {
        let mut fields = vec![];
        for (required, names) in [(true, spec.required), (false, spec.optional)] {
            for name in names.split_ascii_whitespace().filter(|n| *n != "-") {
                // Pagination credentials belong only in the provider session.
                if name == "pageToken" {
                    continue;
                }
                let schema = &FORMS[spec.id]["properties"][name];
                let input = cx.new(|cx| {
                    TextInput::new(
                        cx,
                        &hint(schema),
                        name == "toml"
                            || matches!(contracts::kind(schema), "array" | "object" | "JSON"),
                    )
                });
                fields.push(Entry {
                    name,
                    required,
                    input,
                });
            }
        }
        let show_options = spec.required == "-"
            && required::groups(spec.id, |_| None).is_empty()
            && !fields.iter().any(|field| required::selector(spec.id, field.name));
        Self::bind(scope, fields, show_options, cx)
    }

    fn bind(scope: Scope, fields: Vec<Entry>, show_options: bool, cx: &mut Context<StudioApp>) -> Self {
        let key = Arc::new(());
        let observers = fields
            .iter()
            .map(|entry| {
                let observed = Arc::downgrade(&key);
                cx.observe(&entry.input, move |app, _, cx| {
                    if let Some(form) = app
                        .editor
                        .tool_form
                        .as_mut()
                        .filter(|f| observed.ptr_eq(&Arc::downgrade(&f.key)))
                    {
                        let payload = form.payload(cx).ok();
                        form.shader.observe(payload.as_deref());
                        if form.shader_check.as_ref().is_some_and(|p| Some(&p.payload) != payload.as_ref()) {
                            form.shader_check = None;
                        }
                        if form.shown.is_some() && payload != form.shown {
                            form.shown = None;
                            form.combat = None;
                            form.rig = None;
                            form.localization = None;
                            form.sound = None;
                            form.note = ""
                        }
                        cx.notify();
                    }
                })
            })
            .collect();
        Self {
            scope,
            key,
            fields,
            observers,
            show_options,
            access_role: None,
            access_visit: None,
            access_controls: Arc::new(()),
            shown: None,
            combat: None,
            rig: None,
            localization: None,
            sound: None,
            shader: shader::Draft::default(),
            shader_check: None,
            preview_key: Arc::new(()),
            note: "",
        }
    }

    pub(in crate::app::editor) fn reconnect(self, cx: &mut Context<StudioApp>) -> Self {
        // Keep the input entities and their edit history. The previous form,
        // including its asynchronous work and access visit, loses its key.
        drop(self.observers);
        Self::bind(self.scope, self.fields, self.show_options, cx)
    }

    fn read(&self, entry: &Entry, cx: &Context<StudioApp>) -> Result<Option<Value>, String> {
        let field = entry.input.read(cx);
        if field.composition_pending() {
            return Err("Finish typing".into());
        }
        contracts::parse(
            &FORMS[self.scope.tool]["properties"][entry.name],
            &field.text,
            entry.required,
        )
    }
    fn payload(&self, cx: &Context<StudioApp>) -> Result<String, String> {
        let mut args = serde_json::Map::new();
        for entry in &self.fields {
            if let Some(v) = self
                .read(entry, cx)
                .map_err(|why| format!("{} · {why}", entry.name))?
            {
                args.insert(entry.name.into(), v);
            }
        }
        required::check(self.scope.tool, &args)?;
        contracts::encode(&FORMS[self.scope.tool], args)
    }

    fn current<'a>(app: &'a StudioApp, key: &Weak<()>) -> Option<&'a Self> {
        app.editor
            .tool_form
            .as_ref()
            .filter(|form| key.ptr_eq(&Arc::downgrade(&form.key)) && form.scope.current(app))
    }

    fn field(&self, app: &StudioApp, i: usize, entry: &Entry, group: Option<&[&str]>, cx: &mut Context<StudioApp>) -> Div {
        let prop = &FORMS[self.scope.tool]["properties"][entry.name];
        let choices = choices(prop);
        let field_label = match (self.scope.tool, entry.name) {
            ("ai_tree_check", "catalog") | ("blender_queue_lock", "listTools") => "Mode",
            ("dressing_plan", "probe") => "Area source",
            ("golden_compare", "run") => "Saved capture run",
            _ => entry.name,
        };
        let mut item = col().flex_none().min_w_0().gap_1().child(
            row()
                .gap_1()
                .flex_wrap()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(field_label))
                .child(label(match group {
                    Some([_]) => "Required for this action".to_owned(),
                    Some(fields) => format!("Use {}", fields.join(" or ")),
                    None if entry.required => "Required".to_owned(),
                    None => "Optional".to_owned(),
                })),
        );
        if let Some(desc) = prop["description"].as_str().filter(|s| !s.is_empty()) {
            item = item.child(label(desc.to_owned()));
        }
        if choices.is_empty() {
            item = item.child(entry.input.clone());
            #[cfg(debug_assertions)]
            if self.scope.tool == "ai_tree_check" && entry.name == "path"
                && favorite_check::catalog::conditional()
            {
                item = item.relative().child(gpui::canvas(|_, _, _| {}, {
                    let app = cx.weak_entity();
                    move |bounds, _, _, cx| {
                        if let Some(app) = app.upgrade() {
                            app.read(cx).editor.lab_targets.borrow_mut().insert("catalog-path", bounds);
                        }
                    }
                }).absolute().top_0().left_0().size_full());
            }
            if self.scope.tool != "shader_preview" || entry.name != "material" {
                item = item.children(self.project_file(app, i, entry, cx));
            }
        } else {
            let mut options = row().gap_1().flex_wrap();
            for (j, value) in choices.into_iter().enumerate() {
                let key = Arc::downgrade(&self.key);
                let selected = value == entry.input.read(cx).text;
                let choice_label = match (self.scope.tool, entry.name, value.as_str()) {
                    ("ai_tree_check", "catalog", "true") => "Browse catalog",
                    ("ai_tree_check", "catalog", "false") => "Check a tree",
                    ("blender_queue_lock", "listTools", "true") => "Browse tools",
                    ("blender_queue_lock", "listTools", "false") => "Use a tool",
                    ("dressing_plan", "probe", "true") => "Reuse saved probe",
                    ("dressing_plan", "probe", "false") => "Specify an area",
                    ("animation_contact_sheet_renderer", "rootMotion", "true") => "Show root movement",
                    ("animation_contact_sheet_renderer", "rootMotion", "false") => "Stay in place",
                    ("animation_contact_sheet_renderer", "showSkeleton", "true") => "Show bones",
                    ("animation_contact_sheet_renderer", "showSkeleton", "false") => "Hide bones",
                    _ => value.as_str(),
                };
                let title = if selected {
                    format!("✓ {choice_label}")
                } else {
                    choice_label.to_owned()
                };
                let choice = button(
                    (SharedString::from(format!("tool-choice-{i}")), j),
                    title,
                    if selected { ACCENT } else { MUTED },
                );
                #[cfg(debug_assertions)]
                let choice = match (self.scope.tool, entry.name, value.as_str()) {
                    ("ai_tree_check", "catalog", "true" | "false")
                        if favorite_check::catalog::conditional() =>
                    {
                        let mark = if value == "true" { "catalog-true" } else { "catalog-false" };
                        routes::measure_tool(mark, true, choice, cx)
                    }
                    ("ability_design", "action", "template") => favorite_check::access::target("access-template", choice, cx),
                    ("ability_design", "action", "save") => favorite_check::access::target("access-save", choice, cx),
                    ("sfx_generate", "preset", "coin") => favorite_check::sound::target("fx-coin", choice, cx),
                    ("sfx_generate", "preset", "laser") => favorite_check::sound::target("fx-laser", choice, cx),
                    _ => choice,
                };
                options = options.child(
                    choice.on_click(cx.listener(move |app, _, w, cx| {
                        let Some(current) = Self::current(app, &key) else {
                            return;
                        };
                        let field = &current.fields[i].input;
                        field.update(cx, |f, cx| {
                            if !f.composition_pending() {
                                let old = f.take();
                                if old != value {
                                    f.text = value.clone()
                                }
                                cx.notify();
                            }
                        });
                        w.focus(&app.pane_focus(w), cx);
                    })),
                );
            }
            item = item.child(options);
        }
        if let Err(error) = self.read(entry, cx) {
            if !entry.input.read(cx).text.trim().is_empty() {
                item = item.child(label(error).text_color(rgb(WARN)));
            }
        }
        item
    }

    fn preview_control(&self, payload: &Result<String, String>, cx: &mut Context<StudioApp>) -> Div {
        let bar = row().h(px(28.)).flex_none();
        let payload = match payload {
            Err(why) => {
                return bar.child(
                    label(format!("Preview unavailable · {why}"))
                        .truncate()
                        .id("tool-preview-unavailable")
                        .tooltip(crate::app::perf::tip(why.clone()))
                        .text_color(rgb(WARN)),
                );
            }
            Ok(payload) if self.shown.as_ref() == Some(payload) => {
                return bar.child(label("Inputs previewed"));
            }
            Ok(payload) => payload.clone(),
        };
        let key = Arc::downgrade(&self.key);
        bar.child(
            routes::measure_tool(
                "form-view",
                true,
                button("tool-form-show", "Preview inputs", ACCENT),
                cx,
            )
            .on_click(cx.listener(move |app, _, w, cx| {
                if Self::current(app, &key)
                    .is_some_and(|f| f.payload(cx).as_ref() == Ok(&payload))
                {
                    if let Some(form) = app.editor.tool_form.as_mut() {
                        form.combat = combat::inspect(form.scope.tool, &payload);
                        form.rig = (form.scope.tool == "camera_rig")
                            .then(|| rig::Report::read(&payload));
                        form.localization = (form.scope.tool == "unity_localization_tables")
                            .then(|| localization::Preview::read(&payload));
                        form.preview_key = Arc::new(());
                        form.shown = Some(payload.clone());
                        form.note = "";
                        form.begin_sound(&payload, cx);
                    }
                    w.focus(&app.pane_focus(w), cx);
                    cx.notify();
                }
            })),
        )
    }

    fn view(&self, app: &StudioApp, spec: &Schema, cx: &mut Context<StudioApp>) -> Div {
        let payload = self.payload(cx);
        let key = Arc::downgrade(&self.key);
        let mut panel = col()
            .flex_none()
            .min_w_0()
            .gap_2()
            .child(
                row()
                    .flex_wrap()
                    .gap_1()
                    .child(label("Input draft").flex_1())
                    .child(self.access_button(app, cx))
                    .child(
                        button("tool-form-clear", "Clear", MUTED).on_click(cx.listener(
                            move |app, _, w, cx| {
                                if Self::current(app, &key).is_some() {
                                    app.editor.tool_form = None;
                                    w.focus(&app.pane_focus(w), cx);
                                    cx.notify();
                                }
                            },
                        )),
                    ),
            )
            .when_some(self.access_role, |panel, role| {
                panel.child(self.access_panel(role, spec, app, cx))
            })
            .child(self.preview_control(&payload, cx))
            .children(self.shader_control(app, &payload, cx))
            .child(label(
                "Only filled fields are included. Leave credentials out.",
            ));
        // Keep the original input entities, values and IDs when an action
        // changes which fields are essential. The access report must remain
        // usable even if the newly selected action is incomplete.
        let tool = self.scope.tool;
        let groups = required::groups(tool, |name| {
            self.fields
                .iter()
                .find(|field| field.name == name)
                .and_then(|field| self.read(field, cx).ok().flatten())
        });
        let mut optional = Vec::new();
        for (i, field) in self.fields.iter().enumerate() {
            let group = groups.iter().copied().find(|group| group.contains(&field.name));
            if field.required || group.is_some() || required::selector(tool, field.name) {
                panel = panel.child(self.field(app, i, field, group, cx));
            } else {
                optional.push((i, field));
            }
        }
        let options = optional.len();
        if options > 0 {
            let filled = optional.iter()
                .filter(|(_,f)| !f.input.read(cx).text.trim().is_empty()).count();
            let key = Arc::downgrade(&self.key);
            let title = if self.show_options {
                "Hide optional inputs"
            } else {
                "Show optional inputs"
            };
            panel = panel.child(
                button(
                    "tool-options",
                    format!("{title} · {filled}/{options}"),
                    MUTED,
                )
                .on_click(cx.listener(move |app, _, w, cx| {
                    if Self::current(app, &key).is_some() {
                        if let Some(form) = app.editor.tool_form.as_mut() {
                            form.show_options = !form.show_options
                        }
                        w.focus(&app.pane_focus(w), cx);
                        cx.notify();
                    }
                })),
            );
            if self.show_options {
                for (i, field) in optional {
                    panel = panel.child(self.field(app, i, field, None, cx));
                }
            }
        }
        if FORMS[self.scope.tool]["properties"]
            .get("pageToken")
            .is_some()
        {
            panel = panel.child(label("Pagination stays in the signed-in tool."));
        }
        panel = panel.children(self.shader_check_control(app, &payload, cx));
        let Ok(payload) = payload else { return panel };
        if self.shown.as_ref() != Some(&payload) {
            return panel;
        }
        let key = Arc::downgrade(&self.key);
        let copy = payload.clone();
        let lab = app.editor.lab.is_some();
        let mut actions = row().flex_wrap().gap_1();
        if !lab {
            actions = actions.child(button("tool-form-copy", "Copy JSON", MUTED).on_click(
                cx.listener(move |app, _, _, cx| {
                    if app.editor.lab.is_none()
                        && Self::current(app, &key).is_some_and(|f| {
                            f.shown.as_ref() == Some(&copy) && f.payload(cx).as_ref() == Ok(&copy)
                        })
                    {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()));
                        if let Some(form) = app.editor.tool_form.as_mut() {
                            form.note = "Inputs copied";
                        }
                        cx.notify();
                    }
                }),
            ));
        }
        let ready = app
            .backend
            .studio()
            .is_some_and(|s| app.workspace_ui.owns_draft(&s));
        let prompt = app.prompt.read(cx);
        let expected = prompt.text.clone();
        let blocked = if !ready && !lab {
            Some("Open a project to add inputs to a request.")
        } else if let Some(why) = unavailable(app) {
            Some(why)
        } else if prompt.composition_pending() {
            Some("Finish typing in the request.")
        } else if expected.trim().is_empty() {
            Some("Start a request before adding these inputs.")
        } else {
            None
        };
        if blocked.is_none() {
            let key = Arc::downgrade(&self.key);
            actions = actions.child(
                routes::measure_tool(
                    "form-add",
                    true,
                    button("tool-form-pin", "Add to draft", ACCENT),
                    cx,
                )
                .on_click(cx.listener(move |app, _, w, cx| {
                    let Some(form) = Self::current(app, &key) else {
                        return;
                    };
                    if unavailable(app).is_some()
                        || form.shown.as_ref() != Some(&payload)
                        || form.payload(cx).as_ref() != Ok(&payload)
                        || !app.backend.studio().map_or(app.editor.lab.is_some(), |s| {
                            app.workspace_ui.owns_draft(&s)
                        })
                    {
                        return;
                    }
                    let line = format!("MAGS tool · {} {payload}", form.scope.tool);
                    let inserted = app.prompt.update(cx, |p, cx| {
                        if p.text == expected && p.insert_snapshot(&line) {
                            cx.notify();
                            true
                        } else {
                            false
                        }
                    });
                    if let Some(form) = app.editor.tool_form.as_mut() {
                        form.note = if inserted {
                            "Added to draft · Review before sending"
                        } else {
                            "Draft changed or already includes these inputs"
                        };
                    }
                    if inserted {
                        app.editor.dock.context = tool_dock::ContextTab::Agent;
                        app.editor.dock.scene_focus = false;
                        app.editor.dock.expanded = false;
                        w.focus(&app.prompt.read(cx).focus_handle(), cx);
                    }
                    cx.notify();
                })),
            );
        }
        panel
            .child(label("Inputs ready · Nothing sent").text_color(rgb(OK)))
            .child(
                div()
                    .id("tool-input-json")
                    .overflow_x_scroll()
                    .min_w_0()
                    .p_2()
                    .bg(rgb(0x10141b))
                    .rounded_sm()
                    .child(
                        div()
                            .whitespace_nowrap()
                            .child(self.shown.clone().unwrap_or_default()),
                    ),
            )
            .child(actions)
            .when_some(blocked, |p, s| p.child(label(s)))
            .when(!self.note.is_empty(), |p| p.child(label(self.note)))
    }
}

pub(super) fn comparison(
    app: &StudioApp,
    cx: &mut Context<StudioApp>,
) -> Option<(Div, Option<gpui::ScrollHandle>)> {
    let form = app.editor.tool_form.as_ref()?;
    if (form.combat.is_some() || form.sound.is_some() || form.rig.is_some() || form.localization.is_some())
        && form.scope.current(app)
        && form.shown.is_some()
        && form.payload(cx).ok() == form.shown
    {
        let panel = form.sound_panel(cx)
            .or_else(|| form.combat_panel(cx))
            .or_else(|| form.rig_panel(cx))
            .or_else(|| form.localization_panel(cx))?;
        let scroll = form.sound.as_ref().map(|s| s.scroll.clone());
        return Some((panel, scroll));
    }
    None
}

pub(super) fn panel(app: &StudioApp, spec: &'static Schema, cx: &mut Context<StudioApp>) -> Div {
    if let Some(form) = app
        .editor
        .tool_form
        .as_ref()
        .filter(|f| f.scope.tool == spec.id && f.scope.current(app))
    {
        return form.view(app, spec, cx);
    }
    let scope = Scope::capture(app, spec.id);
    let example = scope.clone();
    col()
        .when(matches!(spec.id, "ability_design" | "camera_rig"), |panel| {
            let camera = spec.id == "camera_rig";
            panel.child(
                routes::measure_tool(
                    if camera { "rig-example" } else { "combat-example" },
                    true,
                    button("tool-example", if camera {"Compare camera presets"} else {"Explore built-in example"}, MUTED),
                    cx,
                )
                .on_click(cx.listener(move |app, _, w, cx| {
                    if !example.current(app)
                        || app
                            .editor
                            .tool_form
                            .as_ref()
                            .is_some_and(|f| f.scope.current(app))
                    {
                        return;
                    }
                    let mut form = Form::new(example.clone(), spec, cx);
                    let Some(entry) = form.fields.iter().find(|f| f.name == "action") else {
                        return;
                    };
                    entry.input.update(cx, |input, cx| {
                        input.text = if camera {"presets"} else {"template"}.into();
                        cx.notify();
                    });
                    let Ok(payload) = form.payload(cx) else {
                        return;
                    };
                    form.combat = combat::inspect(spec.id, &payload);
                    form.rig = camera.then(|| rig::Report::read(&payload));
                    form.shown = Some(payload);
                    app.editor.tool_form = Some(form);
                    w.focus(&app.pane_focus(w), cx);
                    cx.notify();
                })),
            )
        })
        .flex_none()
        .gap_1()
        .child(
            routes::measure_tool(
                "form-open",
                true,
                button("tool-inputs-create", "Prepare inputs", ACCENT),
                cx,
            )
            .on_click(cx.listener(move |app, _, w, cx| {
                if scope.current(app)
                    && schema(scope.tab, scope.tool).is_some()
                    && !app
                        .editor
                        .tool_form
                        .as_ref()
                        .is_some_and(|f| f.scope.current(app))
                {
                    let form = Form::new(scope.clone(), spec, cx);
                    let first = form.fields.first().filter(|field| {
                        choices(&FORMS[spec.id]["properties"][field.name]).is_empty()
                    });
                    if let Some(field) = first {
                        w.focus(&field.input.read(cx).focus_handle(), cx);
                    } else {
                        w.focus(&app.pane_focus(w), cx);
                    }
                    app.editor.tool_form = Some(form);
                    cx.notify();
                }
            })),
        )
        .child(label(
            "Validate locally. Running a tool still requires its normal permissions.",
        ))
}
