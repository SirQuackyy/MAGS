//! Explicit Materials rendering in the attached Unity Editor.
use super::*;
use crate::app::editor::outputs::shader::Status;
use studio_core::{
    editor_session::{EditorSession, ShaderCapture},
    tool_preview::Asset,
};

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
    scene_mesh: Option<Value>,
    scene_name: Option<String>,
}

impl Render {
    fn from_capture(
        capture: ShaderCapture,
        peer: &Peer,
        args: Value,
        target: Option<&SceneTarget>,
    ) -> Self {
        let status = capture
            .diagnostics
            .as_ref()
            .and_then(|report| Status::read(report, peer.epoch.as_deref()?));
        Self {
            asset: capture.asset,
            status,
            peer: peer.clone(),
            args,
            scene_mesh: capture.scene_mesh,
            scene_name: target.map(|target| format!("Assigned material · {}", target.name)),
        }
    }

    fn review_item(&self) -> (Asset, String, Option<Status>) {
        (
            self.asset.clone(),
            self.source().to_owned(),
            self.status.clone(),
        )
    }

    fn source(&self) -> &str {
        if self.args["useCurrent"] == true {
            self.scene_name.as_deref().unwrap_or("Assigned material")
        } else {
            material_or_shader(&self.args)
        }
    }

    fn against(&self, candidate: &Self) -> bool {
        self.peer == candidate.peer
            && self.asset.relative != candidate.asset.relative
            && same_scene_mesh(self.scene_mesh.as_ref(), candidate.scene_mesh.as_ref())
            && rig(&self.args).is_some_and(|a| rig(&candidate.args).as_ref() == Some(&a))
    }
}

fn same_scene_mesh(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => ["id", "scene", "fingerprint"]
            .iter()
            .all(|key| a[*key].is_string() && a[*key] == b[*key]),
        _ => false,
    }
}

#[derive(Clone, PartialEq)]
struct SceneTarget {
    request: Value,
    name: String,
}

#[derive(Clone, Copy)]
enum CaptureMode {
    Candidate,
    Assigned,
    Compare,
}

impl CaptureMode {
    fn requests(
        self,
        mut args: Value,
        target: Option<&SceneTarget>,
    ) -> Option<(Value, Option<Value>)> {
        let Some(target) = target else {
            return matches!(self, Self::Candidate).then_some((args, None));
        };
        args["sceneMesh"] = target.request.clone();
        args["useCurrent"] = json!(matches!(self, Self::Assigned | Self::Compare));
        let candidate = matches!(self, Self::Compare).then(|| {
            let mut candidate = args.clone();
            candidate["useCurrent"] = json!(false);
            candidate
        });
        Some((args, candidate))
    }
}

fn scene_target(state: &Value) -> Option<SceneTarget> {
    let selection = &state["selection"];
    let id = selection["id"]
        .as_str()?
        .strip_prefix("GlobalObjectId_V1-")?;
    if !selection["hierarchyIssue"].is_null()
        || state["selectionGroup"].is_object()
        || id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
    {
        return None;
    }
    let scene = crate::app::editor::draft_context::scene_path(selection["scene"].as_str()?)?;
    let revision = state["revision"].as_u64().filter(|n| *n > 0)?;
    Some(SceneTarget {
        request: json!({"id": selection["id"], "scene": scene, "revision": revision}),
        name: selection["name"]
            .as_str()?
            .chars()
            .filter(|c| !c.is_control())
            .take(96)
            .collect(),
    })
}

fn material_or_shader(args: &Value) -> &str {
    args["material"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| args["shader"].as_str())
        .unwrap_or_default()
}

fn rig(args: &Value) -> Option<Value> {
    let bound = args["sceneMesh"].is_object();
    let mesh = if bound {
        "scene"
    } else {
        args["mesh"].as_str().unwrap_or("sphere")
    }
    .to_ascii_lowercase();
    if !bound && !matches!(mesh.as_str(), "sphere" | "cube" | "quad") {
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
        "rotation": if bound { 0.0 } else { args["rotation"].as_f64().unwrap_or(0.0) },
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
            let action = |id: &'static str,
                          title: &'static str,
                          mode: CaptureMode,
                          target: Option<SceneTarget>,
                          cx: &mut Context<StudioApp>| {
                let key = Arc::downgrade(&self.key);
                let expected = expected.clone();
                let shown = editor.clone();
                routes::measure_tool(id, true, button(id, title, ACCENT), cx).on_click(cx.listener(
                    move |app, _, w, cx| {
                        if w.is_window_active()
                            && app.editor.windows.main == Some(w.window_handle())
                            && w.pending_input().is_none()
                            && Self::render_shader(
                                app,
                                &key,
                                &shown,
                                &expected,
                                target.as_ref(),
                                mode,
                                cx,
                            )
                        {
                            w.focus(&app.pane_focus(w), cx);
                        }
                    },
                ))
            };
            if editor.shader_scene_mesh {
                if let Some(target) = scene_target(&app.editor.state) {
                    controls = controls
                        .child(label(format!("Scene mesh · {}", target.name)).truncate())
                        .child(action(
                            "form-shader-scene-compare",
                            "Compare assigned and candidate",
                            CaptureMode::Compare,
                            Some(target.clone()),
                            cx,
                        ))
                        .child(action(
                            "form-shader-render-current",
                            "Render assigned material",
                            CaptureMode::Assigned,
                            Some(target.clone()),
                            cx,
                        ))
                        .child(action(
                            "form-shader-render-on-scene",
                            "Render candidate on Scene mesh",
                            CaptureMode::Candidate,
                            Some(target),
                            cx,
                        ))
                        .child(label("Both use a fixed preview camera and lighting."));
                } else {
                    controls = controls.child(label(
                        "Select one saved Scene mesh to compare its materials.",
                    ));
                }
            }
            controls = controls.child(action(
                "form-shader-render",
                "Render in Unity",
                CaptureMode::Candidate,
                None::<SceneTarget>,
                cx,
            ));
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
                            app.inspect_shader_render(
                                shown.asset.clone(),
                                shown.status.clone(),
                                cx,
                            );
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
                                baseline.review_item(),
                                render.review_item(),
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
                controls = controls.child(label("Match the baseline’s Editor, mesh, lighting, background, camera and size to compare."));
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
        target: Option<&SceneTarget>,
        mode: CaptureMode,
        cx: &mut Context<StudioApp>,
    ) -> bool {
        if app.editor.shader_pending
            || peer(app, &shown.project) != Some(shown)
            || target.is_some_and(|target| {
                !shown.shader_scene_mesh || scene_target(&app.editor.state).as_ref() != Some(target)
            })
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
        let Some((args, candidate_args)) = mode.requests(args, target) else {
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
        let candidate_request = candidate_args.clone();
        let pending = app.backend.rt.spawn(async move {
            let first = EditorSession::render_shader_preview(&root, pid, &epoch, request).await?;
            let second = match candidate_request {
                Some(request) => {
                    Some(EditorSession::render_shader_preview(&root, pid, &epoch, request).await?)
                }
                None => None,
            };
            Ok::<_, anyhow::Error>((first, second))
        });
        let key = key.clone();
        let shown = shown.clone();
        let expected = expected.to_owned();
        let target = target.cloned();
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
                let same_target = target.as_ref().is_none_or(|target| {
                    scene_target(&app.editor.state).as_ref() == Some(target)
                });
                let Some(form) = &mut app.editor.tool_form else { return };
                if !same_editor {
                    form.shader.error = Some("Unity changed during rendering. Reconnect to try again.".into());
                    return;
                }
                if !same_target {
                    form.shader.error = Some("Scene selection changed. Render it again to compare.".into());
                    return;
                }
                match result {
                    Ok(Ok((first, second))) => {
                        let first = Render::from_capture(first, &shown, args, target.as_ref());
                        if let Some((second, candidate_args)) = second.zip(candidate_args) {
                            let second = Render::from_capture(second, &shown, candidate_args, target.as_ref());
                            if !first.against(&second) {
                                form.shader.error = Some("The selected Scene mesh changed between captures. Compare it again.".into());
                                return;
                            }
                            let pair = (first.review_item(), second.review_item());
                            form.shader.baseline = Some(first);
                            form.shader.result = Some(second);
                            app.inspect_shader_pair(pair.0, pair.1, cx);
                        } else {
                            let item = first.review_item();
                            form.shader.result = Some(first);
                            app.inspect_shader_render(item.0, item.2, cx);
                        }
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

    #[test]
    fn scene_material_compare_requires_the_same_receipted_mesh_and_transform() {
        let assigned = json!({"id":"target","scene":"Assets/Workshop.unity","fingerprint":"same","revision":9,"source":"current"});
        let mut candidate = json!({"id":"target","scene":"Assets/Workshop.unity","fingerprint":"same","revision":10,"source":"candidate"});
        assert!(same_scene_mesh(Some(&assigned), Some(&candidate)));
        assert!(!same_scene_mesh(Some(&assigned), None));
        candidate["fingerprint"] = json!("changed");
        assert!(!same_scene_mesh(Some(&assigned), Some(&candidate)));
        let selected = json!({"sceneMesh":{"id":"target"},"mesh":"quad","rotation":42});
        assert_eq!(rig(&selected), rig(&json!({"sceneMesh":{"id":"target"}})));
        assert_ne!(rig(&selected), rig(&json!({"mesh":"sphere"})));
    }

    #[test]
    fn direct_wipe_requests_hold_the_exact_target_revision_and_rig() {
        let target = SceneTarget {
            request: json!({"id":"lantern","scene":"Assets/Workshop.unity","revision":14}),
            name: "Lantern".to_owned(),
        };
        let inputs = json!({"material":"Assets/Gold.mat","size":512,"lightAngle":[42,-27]});
        let (mut assigned, candidate) = CaptureMode::Compare
            .requests(inputs.clone(), Some(&target))
            .unwrap();
        let candidate = candidate.unwrap();
        assert_eq!(assigned["sceneMesh"], target.request);
        assert_eq!(assigned["useCurrent"], true);
        assert_eq!(candidate["useCurrent"], false);
        assigned["useCurrent"] = json!(false);
        assert_eq!(assigned, candidate);
        assert!(CaptureMode::Compare
            .requests(inputs.clone(), None)
            .is_none());
        assert_eq!(
            CaptureMode::Candidate.requests(inputs.clone(), None),
            Some((inputs, None))
        );
    }

    #[test]
    fn scene_target_rejects_temporary_grouped_and_protected_objects() {
        let mut state = json!({"revision":1,"selection":{
            "id":"GlobalObjectId_V1-2-0123456789abcdef0123456789abcdef-42-0",
            "scene":"Assets/Workshop.unity","name":"Lantern"
        }});
        assert_eq!(scene_target(&state).unwrap().name, "Lantern");
        state["selectionGroup"] = json!({"count":2});
        assert!(scene_target(&state).is_none());
        state["selectionGroup"] = Value::Null;
        state["selection"]["hierarchyIssue"] = json!("Prefab isolation");
        assert!(scene_target(&state).is_none());
        state["selection"]["hierarchyIssue"] = Value::Null;
        state["selection"]["id"] = json!("session-42");
        assert!(scene_target(&state).is_none());
    }
}
