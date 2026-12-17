//! Local, session-bound drafts. The role-scoped tool and its own approval
//! flow remain the only authority for execution.
use super::{
    contracts::{self, FORMS},
    *,
};
use crate::widgets::{
    button,
    theme::{ACCENT, MUTED, OK, WARN},
    TextInput,
};
use gpui::{Context, Entity};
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
            && self.root == app.output_root()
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
    shown: Option<String>,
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

impl Form {
    fn new(scope: Scope, spec: &'static Schema, cx: &mut Context<StudioApp>) -> Self {
        let mut fields = vec![];
        let key = Arc::new(());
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
                        matches!(contracts::kind(schema), "array" | "object" | "JSON"),
                    )
                });
                let observed = Arc::downgrade(&key);
                cx.observe(&input, move |app, _, cx| {
                    if let Some(form) = app
                        .editor
                        .tool_form
                        .as_mut()
                        .filter(|f| observed.ptr_eq(&Arc::downgrade(&f.key)))
                    {
                        if form.shown.is_some() && form.payload(cx).ok() != form.shown {
                            form.shown = None;
                            form.note = ""
                        }
                        cx.notify();
                    }
                })
                .detach();
                fields.push(Entry {
                    name,
                    required,
                    input,
                });
            }
        }
        Self {
            scope,
            key,
            fields,
            shown: None,
            note: "",
        }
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
        contracts::encode(&FORMS[self.scope.tool], args)
    }

    fn current<'a>(app: &'a StudioApp, key: &Weak<()>) -> Option<&'a Self> {
        app.editor
            .tool_form
            .as_ref()
            .filter(|form| key.ptr_eq(&Arc::downgrade(&form.key)) && form.scope.current(app))
    }

    fn field(&self, i: usize, entry: &Entry, cx: &mut Context<StudioApp>) -> Div {
        let prop = &FORMS[self.scope.tool]["properties"][entry.name];
        let choices = choices(prop);
        let mut item = col().flex_none().min_w_0().gap_1().child(
            row()
                .gap_1()
                .flex_wrap()
                .child(div().font_weight(FontWeight::SEMIBOLD).child(entry.name))
                .child(label(if entry.required {
                    "Required"
                } else {
                    "Optional"
                })),
        );
        if let Some(desc) = prop["description"].as_str().filter(|s| !s.is_empty()) {
            item = item.child(label(desc.to_owned()));
        }
        if choices.is_empty() {
            item = item.child(entry.input.clone());
        } else {
            let mut options = row().gap_1().flex_wrap();
            for (j, value) in choices.into_iter().enumerate() {
                let key = Arc::downgrade(&self.key);
                let selected = value == entry.input.read(cx).text;
                let title = if selected {
                    format!("✓ {value}")
                } else {
                    value.clone()
                };
                options = options.child(
                    button(
                        (SharedString::from(format!("tool-choice-{i}")), j),
                        title,
                        if selected { ACCENT } else { MUTED },
                    )
                    .on_click(cx.listener(move |app, _, w, cx| {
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

    fn view(&self, app: &StudioApp, cx: &mut Context<StudioApp>) -> Div {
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
            .child(label(
                "Only filled fields are included. Leave credentials out.",
            ));
        for (i, field) in self.fields.iter().enumerate() {
            panel = panel.child(self.field(i, field, cx))
        }
        if FORMS[self.scope.tool]["properties"]
            .get("pageToken")
            .is_some()
        {
            panel = panel.child(label("Pagination stays in the signed-in tool."));
        }
        let payload = match self.payload(cx) {
            Ok(data) => data,
            Err(why) => {
                return panel
                    .child(label(format!("Preview unavailable · {why}")).text_color(rgb(WARN)))
            }
        };
        let key = Arc::downgrade(&self.key);
        if self.shown.as_ref() != Some(&payload) {
            return panel.child(button("tool-form-show", "Preview inputs", ACCENT).on_click(
                cx.listener(move |app, _, w, cx| {
                    if Self::current(app, &key)
                        .is_some_and(|f| f.payload(cx).as_ref() == Ok(&payload))
                    {
                        if let Some(form) = app.editor.tool_form.as_mut() {
                            form.shown = Some(payload.clone());
                            form.note = "";
                        }
                        w.focus(&app.pane_focus(w), cx);
                        cx.notify();
                    }
                }),
            ));
        }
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
        } else if prompt.composition_pending() {
            Some("Finish typing in the request.")
        } else if expected.trim().is_empty() {
            Some("Start a request before adding these inputs.")
        } else {
            None
        };
        if blocked.is_none() {
            let key = Arc::downgrade(&self.key);
            actions = actions.child(button("tool-form-pin", "Add to draft", ACCENT).on_click(
                cx.listener(move |app, _, w, cx| {
                    let Some(form) = Self::current(app, &key) else {
                        return;
                    };
                    if form.shown.as_ref() != Some(&payload)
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
                        w.focus(&app.prompt.read(cx).focus_handle(), cx);
                    }
                    cx.notify();
                }),
            ));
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
                    .child(div().whitespace_nowrap().child(payload_for_display(self))),
            )
            .child(actions)
            .when_some(blocked, |p, s| p.child(label(s)))
            .when(!self.note.is_empty(), |p| p.child(label(self.note)))
    }
}

fn payload_for_display(form: &Form) -> String {
    form.shown.clone().unwrap_or_default()
}

pub(super) fn panel(app: &StudioApp, spec: &'static Schema, cx: &mut Context<StudioApp>) -> Div {
    if let Some(form) = app
        .editor
        .tool_form
        .as_ref()
        .filter(|f| f.scope.tool == spec.id && f.scope.current(app))
    {
        return form.view(app, cx);
    }
    let scope = Scope::capture(app, spec.id);
    col()
        .flex_none()
        .gap_1()
        .child(
            button("tool-inputs-create", "Prepare inputs", ACCENT).on_click(cx.listener(
                move |app, _, w, cx| {
                    if scope.current(app) && schema(scope.tab, scope.tool).is_some() {
                        app.editor.tool_form = Some(Form::new(scope.clone(), spec, cx));
                        w.focus(&app.pane_focus(w), cx);
                        cx.notify();
                    }
                },
            )),
        )
        .child(label(
            "Validate locally. Running a tool still requires its normal permissions.",
        ))
}
