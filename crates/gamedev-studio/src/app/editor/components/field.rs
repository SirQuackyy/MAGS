use super::*;

pub(super) struct Draft {
    pub(super) command: Value,
    pub(super) ticket: Option<Arc<()>>,
    pub(super) input: Entity<TextInput>,
    window: gpui::AnyWindowHandle,
    focus: bool,
    pub(super) error: Option<String>,
    #[cfg(debug_assertions)]
    pub(super) enum_hit: Option<std::rc::Rc<std::cell::Cell<Option<gpui::Point<gpui::Pixels>>>>>,
    #[cfg(debug_assertions)]
    pub(super) color_hits: Option<color::Paint>,
    #[cfg(debug_assertions)]
    pub(super) rotation_hits: Option<rotation::Paint>,
    option_scroll: Option<gpui::ScrollHandle>,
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
fn nonzero_significand(s: &str) -> bool {
    s.split(['e', 'E'])
        .next()
        .unwrap_or_default()
        .bytes()
        .any(|b| matches!(b, b'1'..=b'9'))
}

// Preserve integer precision even beyond the exact range of a JSON double.
// Unity independently checks the serialized type and the full input range.
fn script_number(kind: &str, text: &str) -> Result<String> {
    let text = text.trim();
    ensure!(
        !text.is_empty() && text.len() <= 64,
        "Enter a number of at most 64 characters."
    );
    let invalid = || anyhow::anyhow!("Enter a whole number in the {kind} range.");
    Ok(match kind {
        "Int8" => text.parse::<i8>().map_err(|_| invalid())?.to_string(),
        "UInt8" => text.parse::<u8>().map_err(|_| invalid())?.to_string(),
        "Int16" => text.parse::<i16>().map_err(|_| invalid())?.to_string(),
        "UInt16" => text.parse::<u16>().map_err(|_| invalid())?.to_string(),
        "UInt32" => text.parse::<u32>().map_err(|_| invalid())?.to_string(),
        "Int64" => text.parse::<i64>().map_err(|_| invalid())?.to_string(),
        "UInt64" => text.parse::<u64>().map_err(|_| invalid())?.to_string(),
        "Double" => {
            let n = text
                .parse::<f64>()
                .map_err(|_| anyhow::anyhow!("Enter a double precision number."))?;
            ensure!(
                n.is_finite() && (n != 0. || !nonzero_significand(text)),
                "Enter a finite, representable double."
            );
            text.to_owned()
        }
        _ => anyhow::bail!("Use Unity for this property type."),
    })
}

pub(super) fn number_edit(p: &Value) -> Option<&str> {
    let kind = p["numberEdit"].as_str()?;
    let path = p["path"].as_str()?;
    let value = p["value"].as_str()?;
    if p["kind"] != "summary"
        || p["editable"] != false
        || p["depth"] != 0
        || p["browseChildren"] == true
        || !p["displayValues"].is_null()
        || !p["coordinateEdit"].is_null()
        || path.is_empty()
        || path.contains('.')
        || script_number(kind, value).ok()? != value
    {
        return None;
    }
    Some(kind)
}

fn prepare_field_edit(request: &mut Value, text: &str) -> Result<()> {
    let kind = request["kind"].as_str().unwrap_or_default();
    let value = parse(kind, text)?;
    if kind == "hash128" {
        ensure!(
            request["value"].as_str().is_some_and(valid_hash),
            "The current hash is unavailable. Refresh Inspector."
        );
        request["previousHash"] = request["value"].clone();
    } else if kind == "Double" {
        let n = value.as_str().unwrap_or_default().parse::<f64>()?;
        request["numberBits"] = json!(format!("{:016x}", n.to_bits()));
    }
    if request.get("elementEdit").is_some() {
        request["op"] = json!(element::OP);
        request.as_object_mut().unwrap().remove("label");
    } else {
        request["op"] = json!("set");
    }
    request["value"] = value;
    Ok(())
}

pub(super) fn valid_hash(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

pub(super) fn parse(kind: &str, text: &str) -> Result<Value> {
    let real = |s: &str| -> Result<Value> {
        let n = s
            .trim()
            .parse::<f32>()
            .map_err(|_| anyhow::anyhow!("Enter a number."))?;
        ensure!(n.is_finite(), "Enter a finite number.");
        ensure!(
            n != 0.0 || !nonzero_significand(s),
            "Number is too small for a Unity float."
        );
        Ok(json!(n))
    };
    let whole = |text: &str| -> Result<Value> {
        Ok(json!(text.trim().parse::<i32>().map_err(
            |_| anyhow::anyhow!("Enter a whole number in the 32-bit range.")
        )?))
    };
    Ok(match kind {
        "int" => whole(text)?,
        "Int8" | "UInt8" | "Int16" | "UInt16" | "UInt32" | "Int64" | "UInt64" | "Double" => {
            Value::String(script_number(kind, text)?)
        }
        "Vector2Int" | "Vector3Int" | "Rect" | "RectInt" | "Bounds" | "BoundsInt" => {
            let count = match kind {
                "Vector2Int" => 2,
                "Vector3Int" => 3,
                "Rect" | "RectInt" => 4,
                _ => 6,
            };
            let integer = kind.ends_with("Int");
            let values = text
                .split(',')
                .map(|s| if integer { whole(s) } else { real(s) })
                .collect::<Result<Vec<_>>>()?;
            ensure!(
                values.len() == count,
                "Enter {count} numbers separated by commas."
            );
            if count >= 4 {
                let (start, size) = values.split_at(count / 2);
                for (start, size) in start.iter().zip(size) {
                    if integer {
                        let (at, n) = (start.as_i64().unwrap(), size.as_i64().unwrap());
                        ensure!(
                            n >= 0 && i32::try_from(at + n).is_ok(),
                            "Use non-negative sizes with ends in the 32-bit range."
                        );
                    } else {
                        let (at, n) = (
                            start.as_f64().unwrap() as f32,
                            size.as_f64().unwrap() as f32,
                        );
                        let extent = if count == 6 { n * 0.5 } else { n };
                        ensure!(
                            n >= 0.
                                && (at + extent).is_finite()
                                && (count != 6 || ((at - extent).is_finite() && extent * 2. == n)),
                            "Use non-negative sizes with finite, representable extents."
                        );
                    }
                }
            }
            Value::Array(values)
        }
        "float" => real(text)?,
        "hash128" => {
            ensure!(valid_hash(text), "Enter exactly 32 hexadecimal characters.");
            json!(text.to_ascii_lowercase())
        }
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
    pub(in crate::app::editor) fn active_inspector_window(&self, cx: &gpui::App) -> Option<gpui::AnyWindowHandle> {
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
        let fields = command["op"] == "findField";
        let choice = choices::current(&command);
        let initial = if let Some(name) = choice {
            name.to_owned()
        } else if fields {
            c.data["detail"]["fieldFind"]["request"]["query"].as_str().unwrap_or_default().to_owned()
        } else if attached {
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
                if choice.is_some() {
                    "Exact option name"
                } else if jump {
                    "Item index"
                } else if fields {
                    "Field label or serialized path"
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
        let preview_input = command["elementEdit"].is_object()
            || matches!(command["kind"].as_str(), Some("color" | rotation::KIND));
        if preview_input || choice.is_some() || matches!(command["kind"].as_str(), Some(layers::KIND | flags::KIND | render_mask::KIND)) {
            // Clear a previous parse error only when the same live draft
            // actually changes. A focus notification must not hide a refusal.
            let mut preview_text = preview_input.then(|| input.read(cx).text.clone());
            cx.observe(&input, move |s, field, cx| {
                if let Some(previous) = &mut preview_text {
                    let next = &field.read(cx).text;
                    if previous != next {
                        previous.clone_from(next);
                        let panel = &mut s.editor.components;
                        if panel.field.as_ref().is_some_and(|d| d.input == field && panel.accepts(&d.ticket)) {
                            if let Some(d) = &mut panel.field {
                                d.error = None;
                            }
                        }
                    }
                }
                cx.notify();
            }).detach();
        }
        cx.subscribe(&input, |s, field, ev: &InputEvent, cx| match ev {
            InputEvent::Cancel => s.finish_component_field(&field, false, cx),
            InputEvent::Submit(_) => s.finish_component_field(&field, true, cx),
            InputEvent::Nav(n) => s.stage_component_choice(&field, choices::Pick::Move(*n), cx),
            _ => {}
        })
        .detach();
        let option_scroll = choices::listed(&command).map(|(current, _)| {
            let scroll = gpui::ScrollHandle::default();
            scroll.scroll_to_item(current);
            scroll
        });
        c.field = Some(Draft {
            #[cfg(debug_assertions)]
            rotation_hits: (command["kind"] == rotation::KIND && self.editor.lab.is_some()
                && self.editor.state["rotationFixture"] == true
                && std::env::var("MAGS_ROTATION_VIEW").as_deref() == Ok("1")
                && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("inspector-enum"))
                .then(Default::default),
            #[cfg(debug_assertions)]
            color_hits: (command["kind"] == "color" && self.editor.lab.is_some()
                && self.editor.state["colorFixture"] == true
                && std::env::var("MAGS_COLOR_VIEW").as_deref() == Ok("1")
                && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("inspector-enum"))
                .then(Default::default),
            #[cfg(debug_assertions)]
            enum_hit: ((choice.is_some()
                || (command["kind"] == layers::KIND && command["path"] == "m_IncludeLayers"
                    && self.editor.state["physicsEditFixture"] == true
                    && std::env::var("MAGS_PHYSICS_EDIT").as_deref() == Ok("1"))
                || (command["kind"] == render_mask::KIND
                    && self.editor.state["renderEditFixture"] == true
                    && std::env::var("MAGS_RENDERING_EDIT").as_deref() == Ok("1"))
                || (command["kind"] == flags::KIND
                    && std::env::var("MAGS_SCRIPT_FLAGS").as_deref() == Ok("1"))
                || (command["kind"] == layers::KIND
                    && std::env::var("MAGS_LAYER_MASK").as_deref() == Ok("1")))
                && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("inspector-enum"))
                .then(Default::default),
            command,
            option_scroll,
            ticket: c.token.clone(),
            input,
            window,
            focus: true,
            error: None,
        });
        cx.notify();
    }

    pub(super) fn stage_component_layer(
        &mut self,
        field: &Entity<TextInput>,
        action: layers::Pick,
        cx: &mut Context<Self>,
    ) {
        let c = &self.editor.components;
        let Some(d) = &c.field else { return };
        if &d.input != field
            || !matches!(d.command["kind"].as_str(), Some(layers::KIND | flags::KIND | render_mask::KIND))
            || self.active_inspector_window(cx) != Some(d.window)
            || !c.accepts(&d.ticket)
            || self.editor.state["playing"] != false
            || field.read(cx).composition_pending()
        {
            return;
        }
        let raw = &field.read(cx).text;
        let staged = if d.command["kind"] == render_mask::KIND {
            render_mask::mapping(&d.command["renderingReview"]).and_then(|table| table.stage(raw, action))
        } else if d.command["kind"] == flags::KIND {
            flags::mapping(&d.command["flagEdit"]).and_then(|table| table.stage(raw, action))
        } else {
            layers::stage(raw, action)
        };
        let Some(text) = staged else { return };
        field.update(cx, |input, cx| {
            input.edit_selected_text(text);
            cx.notify();
        });
        if let Some(draft) = &mut self.editor.components.field {
            draft.focus = true;
            draft.error = None;
        }
        cx.notify();
    }

    fn stage_component_choice(
        &mut self,
        field: &Entity<TextInput>,
        action: choices::Pick,
        cx: &mut Context<Self>,
    ) {
        let c = &self.editor.components;
        let Some(d) = &c.field else { return };
        if &d.input != field || self.active_inspector_window(cx) != Some(d.window)
            || !c.accepts(&d.ticket) || self.editor.state["playing"] != false
            || field.read(cx).composition_pending()
        {
            return;
        }
        let Some(name) = choices::pick(&d.command, &field.read(cx).text, action) else {
            return;
        };
        if let Some(scroll) = &d.option_scroll {
            if let Some(index) = d.command["options"].as_array()
                .and_then(|items| items.iter().position(|v| v == name))
            {
                scroll.scroll_to_item(index);
            }
        }
        field.update(cx, |input, cx| {
            input.edit_selected_text(name.to_owned());
            cx.notify();
        });
        if let Some(draft) = &mut self.editor.components.field {
            draft.focus = true;
            draft.error = None;
        }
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
                if request.get("elementEdit").is_some() {
                    ensure!(c.accepts(&d.ticket), "Collection changed. Cancel and reopen this item.");
                } else {
                    ensure!(
                        c.accepts(&d.ticket),
                        "The selection changed. Cancel and reopen this field."
                    );
                }
                ensure!(
                    !self.editor.busy && !c.pending && self.editor.connected,
                    "Wait for Unity to reconnect."
                );
                if request["kind"] == render_mask::KIND {
                    request = render_mask::finish(&c.data, &request, &text)?;
                } else if request["kind"] == layers::KIND {
                    request = layers::finish(&c.data, &request, &text)?;
                } else if request["kind"] == flags::KIND {
                    request = flags::finish(&c.data, &request, &text)?;
                } else if request["kind"] == rotation::KIND {
                    request = rotation::finish(&c.data, &request, &text)?;
                } else if request["kind"] == "color" {
                    request = color::finish(&c.data, &request, &text)?;
                } else if request["kind"] == "enum" {
                    request = choices::finish(&c.data, &request, &text)?;
                } else if request["op"] == "jumpToChild" {
                    request = c.jump_to_child(&text)?;
                } else if request["op"] == "findField" {
                    request = c.field_query(&text, 0)?;
                } else if request["op"] == "findAttached" {
                    request = c.search_attached(text.trim())?;
                } else if request["op"] == "search" {
                    ensure!(
                        text.trim().encode_utf16().count() <= 96,
                        "Search with up to 96 characters."
                    );
                    request = json!({"op":"catalog","page":0,"query":text.trim()});
                } else {
                    prepare_field_edit(&mut request, &text)?;
                    if request["op"] == element::OP {
                        ensure!(element::valid(&c.data, &request),
                            "Enter a different value or reopen this collection.");
                    }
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
        let fields = draft.command["op"] == "findField";
        let title = if fields {
            "Find a field in this component"
        } else if attached {
            match draft.command["filter"].as_str() {
                Some("disabled") => "Find disabled components",
                Some("missing") => "Find missing scripts",
                Some("scripts") => "Find attached scripts",
                _ => "Find on this object",
            }
        } else if search {
            "Add Component"
        } else {
            draft.command["label"].as_str().unwrap_or("Edit property")
        };
        let hint = if jump {
            "Open the page containing this index. The first item is 0."
        } else if fields {
            "Find a visible label or path. Clear to show the whole page."
        } else if attached && self.editor.components.data["slotSummary"]["scripts"].is_u64() {
            "Search by name, type, script assembly or #slot."
        } else if attached {
            "Search by name, type or #slot. Clear the text to keep only the filter."
        } else if search && self.editor.components.catalog["assemblySearch"] == true {
            "Search by name, category, assembly or Type, Assembly."
        } else if search {
            "Search by name or category. Leave blank to browse all."
        } else {
            match draft.command["kind"].as_str() {
                Some("Int8") => "Signed byte  ·  −128 to 127",
                Some("UInt8") => "Byte  ·  0 to 255",
                Some("Int16") => "Signed short  ·  −32,768 to 32,767",
                Some("UInt16") => "Unsigned short  ·  0 to 65,535",
                Some("UInt32") => "Unsigned integer  ·  0 to 4,294,967,295",
                Some("Int64") => "Signed 64-bit integer  ·  Enter all digits",
                Some("UInt64") => "Unsigned 64-bit integer  ·  Enter all digits",
                Some("Double") => "Double precision  ·  Decimal or scientific notation",
                Some("Vector2Int") => "Whole numbers  ·  X, Y",
                Some("Vector3Int") => "Whole numbers  ·  X, Y, Z",
                Some("Rect") => "Origin X, Y, Width, Height",
                Some("RectInt") => "Whole numbers  ·  X, Y, Width, Height",
                Some("Bounds") => "Center X, Y, Z, Size X, Y, Z",
                Some("BoundsInt") => "Integers  ·  Position X, Y, Z, Size X, Y, Z",
                Some("vector2") => "X, Y",
                Some("vector3") => "X, Y, Z",
                Some("vector4") => "X, Y, Z, W",
                Some(rotation::KIND) => "Absolute · X 90, Y -45 or Z 180 · Or unit X, Y, Z, W",
                Some("color") => "R, G, B, A floats · #RRGGBB · #RRGGBBAA",
                Some(render_mask::KIND) => "Rendering layers · Only named slots change",
                Some(flags::KIND) => "Toggle named flags or enter bit numbers · Enter applies",
                Some(layers::KIND) if draft.command.get("physicsOverride").is_some() =>
                    "Changes only this override. Physics settings still apply.",
                Some(layers::KIND) => "Choose layers or type numbers like 0, 5, 31. Enter applies.",
                Some("enum") => "Pick a value or use ↑ ↓  ·  Enter applies  ·  Esc cancels",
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
            .when_some(rotation::comparison(draft, cx), |d, preview| d.child(preview))
            .when_some(color::comparison(draft, cx), |d, preview| d.child(preview))
            .when_some(choice_list(draft, cx), |d, list| d.child(list))
            .when_some(layers::picker(draft, cx), |d, list| d.child(list))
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
                            } else if search || attached || fields {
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

fn choice_list(draft: &Draft, cx: &mut Context<StudioApp>) -> Option<gpui::Stateful<gpui::Div>> {
    let (current, options) = choices::listed(&draft.command)?;
    let mut list = div()
        .id("component-enum-options")
        .flex()
        .flex_col()
        .max_h(px(168.))
        .overflow_y_scroll()
        .track_scroll(draft.option_scroll.as_ref()?);
    for (index, name) in options.iter().enumerate() {
        let name = name.as_str()?;
        let field = draft.input.clone();
        let selected = field.read(cx).text.trim() == name;
        let option = shell::row()
                .id(("component-enum-option", index))
                .flex_none()
                .h(px(27.))
                .px_2()
                .rounded_sm()
                .cursor_pointer()
                .hover(|d| d.bg(rgb(0x385789)))
                .when(selected, |d| d.bg(rgb(0x304d79)))
                .tooltip(crate::app::perf::tip(name.to_owned()))
                .child(div().flex_1().min_w_0().truncate().child(name.to_owned()))
                .when(index == current, |d| d.child(shell::label("Current")))
                .on_click(cx.listener(move |s, _, _, cx| {
                    s.stage_component_choice(&field, choices::Pick::Row(index), cx)
                }));
        #[cfg(debug_assertions)]
        let option = if let Some(hit) = draft.enum_hit.clone().filter(|_| name == "Last") {
            option.relative().child(
                gpui::canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let at = bounds.center();
                        if window.content_mask().bounds.contains(&at) {
                            hit.set(Some(at));
                        }
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
        } else {
            option
        };
        list = list.child(option);
    }
    Some(list)
}

#[test]
fn script_numbers_keep_full_integer_precision_and_reject_invalid_values_before_dispatch() {
    for (kind, good, bad) in [
        ("Int8", "-128", "-129"),
        ("UInt8", "255", "256"),
        ("Int16", "-32768", "-32769"),
        ("UInt16", "65535", "65536"),
        ("UInt32", "4294967295", "4294967296"),
        ("Int64", "-9223372036854775808", "-9223372036854775809"),
        ("UInt64", "18446744073709551615", "18446744073709551616"),
        ("Double", "1.0000000000000002", "1e-500"),
    ] {
        let mut draft = json!({"op":"edit","kind":kind,"value":good});
        for text in [bad, "", "NaN", "Inf", "1,234", "0x00", "1e400"] {
            let original = draft.clone();
            assert!(
                prepare_field_edit(&mut draft, text).is_err(),
                "{kind} {text}"
            );
            assert_eq!(draft, original);
        }
        prepare_field_edit(&mut draft, good).unwrap();
        assert_eq!(draft["op"], "set");
        assert_eq!(draft["value"], good);
        if kind == "Double" {
            assert_eq!(draft["numberBits"], "3ff0000000000001");
        } else {
            assert!(draft.get("numberBits").is_none());
        }
    }
    let mut draft = json!({"op":"edit","kind":"Double"});
    prepare_field_edit(&mut draft, "-0").unwrap();
    assert_eq!(draft["numberBits"], "8000000000000000");
    assert_eq!(parse("UInt32", " 00042 ").unwrap(), "42");
    assert!(parse("UInt64", "-1").is_err());
    assert!(parse("Int64", "5.0").is_err());
}

#[test]
fn coordinate_inputs_round_trip_integer_limits_and_reject_unrepresentable_sizes() {
    for (kind, value) in [
        ("Vector2Int", json!([i32::MIN, i32::MAX])),
        ("Vector3Int", json!([-3, 0, 2])),
        ("Rect", json!([-0.25, 0.5, 0.75, 1.0])),
        ("RectInt", json!([-2, 1, 5, 6])),
        ("Bounds", json!([-0.25, 2.0, 3.0, 4.0, 0.0, 8.0])),
        ("BoundsInt", json!([-4, 2, 3, 0, 1, 2])),
    ] {
        assert_eq!(parse(kind, &text_for(&value)).unwrap(), value, "{kind}");
    }
    for (kind, input) in [
        ("Vector2Int", "1.0,2"),
        ("Vector2Int", "2147483648,2"),
        ("Vector3Int", "1,2"),
        ("Rect", "0,1,2,-1"),
        ("Rect", "3e38,0,3e38,1"),
        ("RectInt", "2147483647,0,1,2"),
        ("Bounds", "0,0,0,1e-48,2,3"),
        ("Bounds", "0,0,0,1e-45,2,3"),
        ("Bounds", "0,0,0,1e-1000,2,3"),
        ("BoundsInt", "0,0,1,1,1,2147483647"),
        ("BoundsInt", "0,0,1,1,1,1,1"),
        ("Quaternion", "0,0,0,1"),
    ] {
        assert!(parse(kind, input).is_err(), "{kind} {input}");
    }
}

#[test]
fn hash_fields_accept_exact_hex_and_keep_the_reviewed_value() {
    let canonical = "0123456789abcdef0123456789abcdef";
    assert_eq!(parse("hash128", &canonical.to_uppercase()).unwrap(), json!(canonical));
    assert!(parse("hash128", "00000000000000000000000000000000").is_ok());
    for input in [
        "0123456789abcdef0123456789abcde",
        "0123456789abcdef0123456789abcdeg",
        " 0123456789abcdef0123456789abcdef",
        "０123456789abcdef0123456789abcdef",
    ] {
        assert!(parse("hash128", input).is_err());
    }
    let mut draft = json!({"op":"edit","kind":"hash128","value":canonical});
    prepare_field_edit(&mut draft, "00000000000000000000000000000000").unwrap();
    assert_eq!(draft["previousHash"], canonical);
    assert_eq!(draft["op"], "set");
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
