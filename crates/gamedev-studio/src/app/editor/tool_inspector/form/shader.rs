//! Explicit Materials rendering in the attached Unity Editor.
use super::*;
use studio_core::{editor_session::EditorSession, tool_preview::Asset};

#[derive(Default)]
pub(super) struct Draft {
    submitted: Option<String>,
    error: Option<String>,
    result: Option<(PathBuf, String)>,
}

impl Draft {
    pub(super) fn observe(&mut self, payload: Option<&str>) {
        if self.submitted.is_some() && self.submitted.as_deref() != payload {
            *self = Self::default();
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
        let mut controls = col().gap_1().flex_none();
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
        if let (Some((relative, sha256)), Some(expected)) =
            (&self.shader.result, self.shader.submitted.clone())
        {
            let key = Arc::downgrade(&self.key);
            let (relative, sha256) = (relative.clone(), sha256.clone());
            controls = controls.child(
                button("tool-shader-review", "Inspect last render", MUTED).on_click(cx.listener(
                    move |app, _, w, cx| {
                        if w.is_window_active()
                            && app.editor.windows.main == Some(w.window_handle())
                            && app.editor_unobstructed()
                            && Self::current(app, &key).is_some_and(|form| {
                                form.payload(cx).as_ref() == Ok(&expected)
                                    && form
                                        .shader
                                        .result
                                        .as_ref()
                                        .is_some_and(|(p, s)| p == &relative && s == &sha256)
                            })
                        {
                            app.inspect_saved_capture(
                                vec![Asset {
                                    relative: relative.clone(),
                                    sha256: sha256.clone(),
                                }],
                                "Unity shader render",
                                cx,
                            );
                        }
                    },
                )),
            );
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
        let (Ok(args), Some(epoch)) = (serde_json::from_str(expected), shown.epoch.clone()) else {
            return false;
        };

        app.editor.shader_pending = true;
        if let Some(form) = &mut app.editor.tool_form {
            form.shader = Draft {
                submitted: Some(expected.to_owned()),
                ..Draft::default()
            };
        }
        let root = shown.project.clone();
        let pid = shown.pid;
        let pending = app.backend.rt.spawn(async move {
            EditorSession::render_shader_preview(&root, pid, &epoch, args).await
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
                    Ok(Ok(asset)) => {
                        form.shader.result = Some((asset.relative.clone(), asset.sha256.clone()));
                        app.inspect_saved_capture(vec![asset], "Unity shader render", cx);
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
