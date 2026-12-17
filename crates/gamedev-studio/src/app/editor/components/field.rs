use super::*;

pub(super) struct Draft {
    pub(super) command: Value,
    pub(super) ticket: Option<Arc<()>>,
    pub(super) input: Entity<TextInput>,
    window: gpui::AnyWindowHandle,
    focus: bool,
    error: Option<String>,
}

// A detached Inspector owns its own focus tree. Never accept the main
// window or another floating panel as a substitute while it is detached.
fn field_owner<H: Copy + Eq>(
    main: Option<H>,
    inspector: Option<H>,
    active: Option<H>,
) -> Option<H> {
    inspector.or(main).filter(|window| Some(*window) == active)
}

fn retire_draft<D, H: Eq>(draft: &mut Option<D>, closed: H, owner: impl FnOnce(&D) -> H) -> bool {
    if draft.as_ref().map(owner) != Some(closed) {
        return false;
    }
    *draft = None;
    true
}

impl Components {
    pub(in crate::app::editor) fn retire_window(&mut self, window: gpui::AnyWindowHandle) {
        self.retire_picker(window);
        if retire_draft(&mut self.field, window, |d| d.window) {
            // Previously painted Apply/Cancel listeners may still be queued.
            self.renew();
        }
    }
}

fn text_for(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(v) => v
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join(", "),
        _ => value.to_string(),
    }
}
fn parse(kind: &str, text: &str) -> Result<Value> {
    let real = |s: &str| -> Result<Value> {
        let n = s
            .trim()
            .parse::<f32>()
            .map_err(|_| anyhow::anyhow!("Enter a number."))?;
        ensure!(n.is_finite(), "Enter a finite number.");
        Ok(json!(n))
    };
    Ok(match kind {
        "int" => json!(text
            .trim()
            .parse::<i32>()
            .map_err(|_| anyhow::anyhow!("Enter a whole number in the 32-bit range."))?),
        "float" => real(text)?,
        "string" => {
            ensure!(
                text.encode_utf16().count() <= 256 && !text.contains(['\r', '\n', '\0']),
                "Enter a single line up to 256 characters."
            );
            json!(text)
        }
        "vector2" | "vector3" | "vector4" | "color" => {
            let count = match kind {
                "vector2" => 2,
                "vector3" => 3,
                _ => 4,
            };
            let values = text.split(',').map(real).collect::<Result<Vec<_>>>()?;
            ensure!(
                values.len() == count,
                "Enter {count} numbers separated by commas."
            );
            Value::Array(values)
        }
        _ => anyhow::bail!("Use Unity for this property type."),
    })
}

impl StudioApp {
    pub(super) fn active_inspector_window(&self, cx: &gpui::App) -> Option<gpui::AnyWindowHandle> {
        let e = &self.editor;
        let detached = e.windows.panes[Group::Inspector as usize]
            .as_ref()
            .filter(|p| p.mode == e.mode)
            .map(|p| p.handle);
        field_owner(e.windows.main, detached, cx.active_window())
    }

    pub(super) fn edit_component_field(&mut self, command: Value, cx: &mut Context<Self>) {
        let Some(window) = self.active_inspector_window(cx) else {
            return;
        };
        let c = &mut self.editor.components;
        let jump = command["op"] == "jumpToChild";
        let search = command["op"] == "search";
        let attached = command["op"] == "findAttached";
        let initial = if attached {
            c.data["browse"]["query"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        } else if search {
            c.catalog["query"].as_str().unwrap_or_default().to_owned()
        } else {
            text_for(&command["value"])
        };
        let input = cx.new(|cx| {
            let mut f = TextInput::new(
                cx,
                if jump {
                    "Item index"
                } else if attached {
                    "Name, type or #slot"
                } else if search {
                    "Search installed components"
                } else {
                    "Property value"
                },
                false,
            );
            f.edit_selected_text(initial);
            f
        });
        cx.subscribe(&input, |s, field, ev: &InputEvent, cx| match ev {
            InputEvent::Cancel => s.finish_component_field(&field, false, cx),
            InputEvent::Submit(_) => s.finish_component_field(&field, true, cx),
            _ => {}
        })
        .detach();
        c.field = Some(Draft {
            command,
            ticket: c.token.clone(),
            input,
            window,
            focus: true,
            error: None,
        });
        cx.notify();
    }

    fn finish_component_field(
        &mut self,
        field: &Entity<TextInput>,
        apply: bool,
        cx: &mut Context<Self>,
    ) {
        let active = self.active_inspector_window(cx);
        let c = &mut self.editor.components;
        let Some(d) = c.field.as_ref() else { return };
        // A queued event from a previous draft must never submit its replacement.
        if &d.input != field || active != Some(d.window) {
            return;
        }
        let mut request = d.command.clone();
        if apply {
            let input = d.input.read(cx);
            if input.composition_pending() {
                return;
            }
            let text = input.text.clone();
            let prepared = (|| -> Result<()> {
                ensure!(
                    c.accepts(&d.ticket),
                    "The selection changed. Cancel and reopen this field."
                );
                ensure!(
                    !self.editor.busy && !c.pending && self.editor.connected,
                    "Wait for Unity to reconnect."
                );
                if request["op"] == "jumpToChild" {
                    request = c.jump_to_child(&text)?;
                } else if request["op"] == "findAttached" {
                    request = c.browse_attached("all", text.trim(), 0)?;
                } else if request["op"] == "search" {
                    ensure!(
                        text.trim().encode_utf16().count() <= 96,
                        "Search with up to 96 characters."
                    );
                    request = json!({"op":"catalog","page":0,"query":text.trim()});
                } else {
                    request["op"] = json!("set");
                    request["value"] = parse(request["kind"].as_str().unwrap_or_default(), &text)?;
                }
                Ok(())
            })();
            if let Err(error) = prepared {
                if let Some(d) = c.field.as_mut() {
                    d.error = Some(error.to_string());
                    d.focus = true;
                }
                cx.notify();
                return;
            }
        }
        let Some(d) = c.field.take() else { return };
        if apply {
            self.component_action(&d.ticket, request, cx);
        }
        let owner = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = d.window.update(cx, |_, w, cx| {
                let Some(owner) = owner.upgrade() else { return };
                let app = owner.read(cx);
                if w.is_window_active()
                    && app.active_inspector_window(cx) == Some(d.window)
                    && app.editor_visible()
                    && app.editor_unobstructed()
                    && !app.editor.components.field_open()
                    && (d.input.read(cx).focus_handle().is_focused(w) || w.focused(cx).is_none())
                {
                    let focus = if !apply && d.command["op"] == "search" {
                        app.editor.components.picker_return(cx)
                    } else {
                        None
                    }
                    .unwrap_or_else(|| app.pane_focus(w));
                    w.focus(&focus, cx);
                }
            });
        });
        cx.notify();
    }

    pub(in crate::app::editor) fn component_overlay(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        self.land_picker(w, cx);
        let draft = self.editor.components.field.as_mut()?;
        if draft.window != w.window_handle() {
            return None;
        }
        if std::mem::take(&mut draft.focus) {
            w.focus(&draft.input.read(cx).focus_handle(), cx);
        }
        let jump = draft.command["op"] == "jumpToChild";
        let search = draft.command["op"] == "search";
        let attached = draft.command["op"] == "findAttached";
        let title = if attached {
            "Find on this object"
        } else if search {
            "Add Component"
        } else {
            draft.command["label"].as_str().unwrap_or("Edit property")
        };
        let hint = if jump {
            "Open the page containing this index. The first item is 0."
        } else if attached {
            "Search attached components by name, type or #slot. Leave blank for all."
        } else if search {
            "Search by name or category. Leave blank to browse all."
        } else {
            match draft.command["kind"].as_str() {
                Some("vector2") => "X, Y",
                Some("vector3") => "X, Y, Z",
                Some("vector4") => "X, Y, Z, W",
                Some("color") => "Red, Green, Blue, Alpha",
                _ => "Enter applies the edit · Esc cancels",
            }
        };
        let cancel = draft.input.clone();
        let apply = draft.input.clone();
        let panel = div()
            .flex()
            .flex_none()
            .flex_col()
            .w(px(386.))
            .max_w_full()
            .gap_2()
            .p_3()
            .rounded_lg()
            .bg(rgb(0x202731))
            .border_1()
            .border_color(rgb(0x435672))
            .child(title.to_owned())
            .child(shell::label(hint))
            .child(draft.input.clone())
            .when_some(draft.error.clone(), |d, err| {
                d.child(div().text_xs().text_color(rgb(WARN)).child(err))
            })
            .child(
                shell::row()
                    .child(div().flex_1())
                    .child(button("component-field-cancel", "Cancel", MUTED).on_click(
                        cx.listener(move |s, _, _, cx| {
                            s.finish_component_field(&cancel, false, cx)
                        }),
                    ))
                    .child(
                        button(
                            "component-field-apply",
                            if jump {
                                "Go to"
                            } else if search || attached {
                                "Search"
                            } else {
                                "Apply"
                            },
                            ACCENT,
                        )
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.finish_component_field(&apply, true, cx)
                        })),
                    ),
            );
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .id("component-field-scroll")
                .overflow_y_scroll()
                .pt(px(if w.viewport_size().height < px(320.) {
                    6.
                } else {
                    70.
                }))
                .px_2()
                .flex()
                .justify_center()
                .items_start()
                .child(panel),
        )
    }
}

#[test]
fn property_values_use_typed_checked_inputs() {
    assert_eq!(parse("int", "-32").unwrap(), json!(-32));
    assert_eq!(
        parse("vector3", "1, 0, -2").unwrap(),
        json!([1.0, 0.0, -2.0])
    );
    assert_eq!(parse("string", "  exact  ").unwrap(), json!("  exact  "));
    for (kind, v) in [
        ("int", "1.5"),
        ("float", "NaN"),
        ("float", "1e90"),
        ("color", "2,,3,4"),
        ("vector2", "1,2,3"),
        ("object", "1"),
        ("string", "one\ntwo"),
    ] {
        assert!(parse(kind, v).is_err());
    }
}

#[test]
fn inspector_field_focus_belongs_only_to_the_active_inspector_window() {
    let main = Some(1);
    let floating = Some(2);
    assert_eq!(field_owner(main, None, main), main);
    assert_eq!(field_owner(main, floating, floating), floating);
    for elsewhere in [None, main, Some(3)] {
        assert_eq!(field_owner(main, floating, elsewhere), None);
    }
    assert_eq!(field_owner(main, None, floating), None);
}

#[test]
fn inspector_field_close_ignores_other_panes_and_late_release() {
    let mut field = Some((2, "unsubmitted"));
    assert!(!retire_draft(&mut field, 3, |d| d.0));
    assert_eq!(field, Some((2, "unsubmitted")));
    assert!(retire_draft(&mut field, 2, |d| d.0));
    assert!(field.is_none());
    field = Some((4, "new draft"));
    assert!(!retire_draft(&mut field, 2, |d| d.0));
    assert_eq!(field, Some((4, "new draft")));
}
