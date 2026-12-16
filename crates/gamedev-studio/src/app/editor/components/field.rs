use super::*;

pub(super) struct Draft {
    command: Value,
    pub(super) ticket: Option<Arc<()>>,
    pub(super) input: Entity<TextInput>,
    window: gpui::AnyWindowHandle,
    focus: bool,
    error: Option<String>,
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
    pub(super) fn edit_component_field(&mut self, command: Value, cx: &mut Context<Self>) {
        let Some(window) = cx.active_window() else {
            return;
        };
        let c = &mut self.editor.components;
        let search = command["op"] == "search";
        let initial = if search {
            c.catalog["query"].as_str().unwrap_or_default().to_owned()
        } else {
            text_for(&command["value"])
        };
        let input = cx.new(|cx| {
            let mut f = TextInput::new(
                cx,
                if search {
                    "Search installed components"
                } else {
                    "Property value"
                },
                false,
            );
            f.edit_selected_text(initial);
            f
        });
        cx.subscribe(&input, |s, field, ev: &InputEvent, cx| {
            if !s
                .editor
                .components
                .field
                .as_ref()
                .is_some_and(|d| d.input == field)
            {
                return;
            }
            match ev {
                InputEvent::Cancel => s.finish_component_field(false, cx),
                InputEvent::Submit(_) => s.finish_component_field(true, cx),
                _ => {}
            }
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

    fn finish_component_field(&mut self, apply: bool, cx: &mut Context<Self>) {
        let c = &mut self.editor.components;
        let Some(d) = c.field.as_ref() else { return };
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
                if request["op"] == "search" {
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
        let focus = self.focus.clone();
        cx.defer(move |cx| {
            let _ = d.window.update(cx, |_, w, cx| w.focus(&focus, cx));
        });
        cx.notify();
    }

    pub(in crate::app::editor) fn component_overlay(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let draft = self.editor.components.field.as_mut()?;
        if draft.window != w.window_handle() {
            return None;
        }
        if std::mem::take(&mut draft.focus) {
            w.focus(&draft.input.read(cx).focus_handle(), cx);
        }
        let search = draft.command["op"] == "search";
        let title = if search {
            "Add Component"
        } else {
            draft.command["label"].as_str().unwrap_or("Edit property")
        };
        let hint = if search {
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
        let panel = div()
            .flex()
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
                    .child(
                        button("component-field-cancel", "Cancel", MUTED).on_click(
                            cx.listener(|s, _, _, cx| s.finish_component_field(false, cx)),
                        ),
                    )
                    .child(
                        button(
                            "component-field-apply",
                            if search { "Search" } else { "Apply" },
                            ACCENT,
                        )
                        .on_click(cx.listener(|s, _, _, cx| s.finish_component_field(true, cx))),
                    ),
            );
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .pt(px(70.))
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
