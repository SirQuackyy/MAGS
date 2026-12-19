//! Explicit Materials rendering in the attached Unity Editor.
use super::*;
use crate::app::editor::outputs::shader::Status;
use studio_core::{editor_session::EditorSession, tool_preview::Asset};

#[derive(Default)]
pub(super) struct Draft {
    submitted: Option<String>,
    error: Option<String>,
    result: Option<Render>,
    baseline: Option<Render>,
}

#[derive(Clone)]
struct Render {
    asset: Asset,
    status: Option<Status>,
    peer: Peer,
    args: Value,
}

impl Render {
    fn source(&self) -> &str {
        material_or_shader(&self.args)
    }

    fn against(&self, candidate: &Self) -> bool {
        self.peer == candidate.peer
            && self.asset.relative != candidate.asset.relative
            && rig(&self.args).is_some_and(|a| rig(&candidate.args).as_ref() == Some(&a))
    }
}

fn material_or_shader(args: &Value) -> &str {
    args["material"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| args["shader"].as_str())
        .unwrap_or_default()
}

fn rig(args: &Value) -> Option<Value> {
    let mesh = args["mesh"]
        .as_str()
        .unwrap_or("sphere")
        .to_ascii_lowercase();
    if !matches!(mesh.as_str(), "sphere" | "cube" | "quad") {
        return None;
    }
    let light = match &args["lightAngle"] {
        Value::Null => json!([50.0, -30.0]),
        Value::Number(yaw) => json!([50.0, yaw.as_f64()?]),
        Value::Array(pair) if pair.len() == 2 => json!([pair[0].as_f64()?, pair[1].as_f64()?]),
        _ => return None,
    };
    Some(json!({
        "mesh": mesh,
        "background": args["background"].as_str().unwrap_or("#2B2D31").to_ascii_uppercase(),
        "light": light,
        "rotation": args["rotation"].as_f64().unwrap_or(0.0),
        "size": args["size"].as_i64().unwrap_or(512).clamp(64, 2048),
    }))
}

impl Draft {
    pub(super) fn observe(&mut self, payload: Option<&str>) {
        if self.submitted.is_some() && self.submitted.as_deref() != payload {
            self.submitted = None;
            self.result = None;
            self.error = None;
        }
    }
}

fn peer<'a>(app: &'a StudioApp, root: &PathBuf) -> Option<&'a Peer> {
    let e = &app.editor;
    if !app.editor_visible()
        || !app.editor_unobstructed()
        || unavailable(app).is_some()
        || !e.connected
        || e.state["playing"] != false
        || e.link.as_ref().is_none_or(|link| &link.root != root)
    {
        return None;
    }
    e.peer.as_ref().filter(|p| {
        &p.project == root && p.shader_preview && p.epoch.as_ref().is_some_and(|e| !e.is_empty())
    })
}

impl Form {
    pub(super) fn shader_control(
        &self,
        app: &StudioApp,
        payload: &Result<String, String>,
        cx: &mut Context<StudioApp>,
    ) -> Option<Div> {
        if self.scope.tool != "shader_preview" {
            return None;
        }
        let editor = self.scope.root.as_ref().and_then(|root| peer(app, root));
        let mut controls = col().gap_1().flex_none().children(
            self.fields
                .iter()
                .enumerate()
                .find(|(_, field)| field.name == "material")
                .and_then(|(i, field)| self.project_file(app, i, field, cx)),
        );
        let explanation = match (app.editor.shader_pending, editor, payload) {
            (true, _, _) => Some("Unity is rendering a shader preview…"),
            (false, None, _) => Some("Connect a supported Unity Editor in Edit Mode to render."),
            (false, _, Err(_)) => Some("Enter a material or shader to render."),
            (false, Some(_), Ok(_)) => None,
        };
        if let Some(explanation) = explanation {
            controls = controls.child(label(explanation));
        } else if let (Some(editor), Ok(expected)) = (editor, payload) {
            let key = Arc::downgrade(&self.key);
            let expected = expected.clone();
            let shown = editor.clone();
            controls = controls.child(
                routes::measure_tool(
                    "form-shader-render",
                    true,
                    button("tool-shader-render", "Render in Unity", ACCENT),
                    cx,
                )
                .on_click(cx.listener(move |app, _, w, cx| {
                    if w.is_window_active()
                        && app.editor.windows.main == Some(w.window_handle())
                        && w.pending_input().is_none()
                        && Self::render_shader(app, &key, &shown, &expected, cx)
                    {
                        w.focus(&app.pane_focus(w), cx);
                    }
                })),
            );
        }
        if let Some(error) = &self.shader.error {
            controls = controls.child(label(error.clone()).text_color(rgb(WARN)));
        }
        if let Some(baseline) = &self.shader.baseline {
            controls =
                controls.child(label(format!("Baseline · {}", baseline.source())).truncate());
        }
        if let (Some(render), Some(expected)) = (&self.shader.result, self.shader.submitted.clone())
        {
            let key = Arc::downgrade(&self.key);
            let shown = render.clone();
            let review_key = key.clone();
            let review_payload = expected.clone();
            controls = controls.child(
                button("tool-shader-review", "Inspect last render", MUTED).on_click(cx.listener(
                    move |app, _, w, cx| {
                        if current_render(app, w, &review_key, &review_payload, &shown, cx)
                            .is_some()
                        {
                            app.inspect_shader_render(shown.asset.clone(), shown.status.clone(), cx);
                        }
                    },
                )),
            );
            if let Some(baseline) = self.shader.baseline.as_ref().filter(|a| a.against(render)) {
                let baseline = baseline.clone();
                let render = render.clone();
                let key = key.clone();
                let expected = expected.clone();
                controls = controls.child(
                    routes::measure_tool(
                        "form-shader-compare",
                        true,
                        button("tool-shader-compare", "Compare with baseline", ACCENT),
                        cx,
                    )
                    .on_click(cx.listener(move |app, _, w, cx| {
                        if current_render(app, w, &key, &expected, &render, cx)
                            .and_then(|form| form.shader.baseline.as_ref())
                            .is_some_and(|a| {
                                a.asset.relative == baseline.asset.relative && a.against(&render)
                            })
                        {
                            app.inspect_shader_pair(
                                (baseline.asset.clone(), baseline.source().to_owned(), baseline.status.clone()),
                                (render.asset.clone(), render.source().to_owned(), render.status.clone()),
                                cx,
                            );
                        }
                    })),
                );
            } else if self
                .shader
                .baseline
                .as_ref()
                .is_some_and(|a| a.asset.relative != render.asset.relative)
            {
                controls = controls.child(label("Match the baseline’s Editor, mesh, lighting, background, rotation and size to compare."));
            }
            if rig(&render.args).is_some() {
                let render = render.clone();
                controls = controls.child(
                    routes::measure_tool(
                        "form-shader-baseline",
                        true,
                        button("tool-shader-baseline", "Use as baseline", MUTED),
                        cx,
                    )
                    .on_click(cx.listener(move |app, _, w, cx| {
                        if current_render(app, w, &key, &expected, &render, cx).is_some() {
                            if let Some(form) = &mut app.editor.tool_form {
                                form.shader.baseline = Some(render.clone());
                                cx.notify();
                            }
                        }
                    })),
                );
            }
        }
        Some(controls)
    }

    fn render_shader(
        app: &mut StudioApp,
        key: &Weak<()>,
        shown: &Peer,
        expected: &str,
        cx: &mut Context<StudioApp>,
    ) -> bool {
        if app.editor.shader_pending
            || peer(app, &shown.project) != Some(shown)
            || !Self::current(app, key).is_some_and(|form| {
                form.scope.root.as_ref() == Some(&shown.project)
                    && form.payload(cx).as_deref() == Ok(expected)
            })
        {
            return false;
        }
        let (Ok(args), Some(epoch)) =
            (serde_json::from_str::<Value>(expected), shown.epoch.clone())
        else {
            return false;
        };

        app.editor.shader_pending = true;
        if let Some(form) = &mut app.editor.tool_form {
            form.shader.submitted = Some(expected.to_owned());
            form.shader.result = None;
            form.shader.error = None;
        }
        let root = shown.project.clone();
        let pid = shown.pid;
        let request = args.clone();
        let pending = app.backend.rt.spawn(async move {
            EditorSession::render_shader_preview(&root, pid, &epoch, request).await
        });
        let key = key.clone();
        let shown = shown.clone();
        let expected = expected.to_owned();
        cx.spawn(async move |this, cx| {
            let result = pending.await;
            let _ = this.update(cx, |app, cx| {
                app.editor.shader_pending = false;
                cx.notify();
                if !Self::current(app, &key).is_some_and(|form| {
                    form.shader.submitted.as_ref() == Some(&expected)
                        && form.payload(cx).as_ref() == Ok(&expected)
                }) {
                    return;
                }
                let same_editor = peer(app, &shown.project) == Some(&shown);
                let Some(form) = &mut app.editor.tool_form else { return };
                if !same_editor {
                    form.shader.error = Some("Unity changed during rendering. Reconnect to try again.".into());
                    return;
                }
                match result {
                    Ok(Ok(capture)) => {
                        let status = capture.diagnostics.as_ref()
                            .and_then(|report| Status::read(report, shown.epoch.as_deref()?));
                        form.shader.result = Some(Render {
                            asset: capture.asset.clone(),
                            status: status.clone(),
                            peer: shown,
                            args,
                        });
                        app.inspect_shader_render(capture.asset, status, cx);
                    }
                    Ok(Err(error)) => {
                        tracing::warn!(error = %error, "Materials shader preview failed");
                        form.shader.error = Some(
                            "Unity could not complete this render. Check the shader inputs and Unity Console.".into(),
                        );
                    }
                    Err(_) => {
                        form.shader.error = Some("Unity render result unavailable.".into());
                    }
                }
            });
        })
        .detach();
        cx.notify();
        true
    }
}

fn current_render<'a>(
    app: &'a StudioApp,
    w: &gpui::Window,
    key: &Weak<()>,
    expected: &str,
    shown: &Render,
    cx: &Context<StudioApp>,
) -> Option<&'a Form> {
    if !w.is_window_active()
        || app.editor.windows.main != Some(w.window_handle())
        || !app.editor_unobstructed()
        || w.pending_input().is_some()
    {
        return None;
    }
    Form::current(app, key).filter(|form| {
        form.payload(cx).as_deref() == Ok(expected)
            && form.shader.result.as_ref().is_some_and(|r| {
                r.asset.relative == shown.asset.relative && r.asset.sha256 == shown.asset.sha256
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
use crate::app::editor::outputs::shader::Status;

    #[test]
    fn comparison_uses_identical_procedural_rig_and_ignores_the_material() {
        let baseline = rig(&json!({"shader":"Old"})).unwrap();
        assert_eq!(
            rig(&json!({
                "material":"Assets/New.mat", "mesh":"Sphere", "background":"#2b2d31",
                "size":512, "lightAngle":-30, "rotation":0,
            }))
            .unwrap(),
            baseline
        );
        for change in [
            json!({"mesh":"cube"}),
            json!({"rotation":23}),
            json!({"lightAngle":[22,-30]}),
            json!({"background":"#123456"}),
            json!({"size":256}),
        ] {
            assert_ne!(rig(&change), Some(baseline.clone()));
        }
        assert!(rig(&json!({"mesh":"Assets/Editable.fbx"})).is_none());
        assert_eq!(
            material_or_shader(&json!({"shader":"Old","material":"Assets/New.mat"})),
            "Assets/New.mat"
        );
    }
}
