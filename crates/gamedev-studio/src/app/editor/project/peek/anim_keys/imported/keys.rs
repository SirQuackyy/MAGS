use super::*;
use crate::app::editor::project::peek::anim_keys::Report as KeyReport;

const COMMAND: &str = "animation_source_clip_keys";

#[derive(Default)]
pub(super) struct State {
    request: Option<Arc<()>>,
    result: Option<Result<Arc<KeyReport>, String>>,
    cursor: usize,
}

impl State {
    pub(super) fn active_key(&self) -> Option<(&Arc<KeyReport>, usize)> {
        let report = self.result.as_ref()?.as_ref().ok()?;
        (self.cursor < report.keys.len()).then_some((report, self.cursor))
    }
}

struct Query {
    identity: Request,
    hashes: Fingerprints,
    dependency: String,
    local_id: String,
}

impl Query {
    fn check(&self, value: Value) -> Result<KeyReport> {
        ensure!(
            value["localId"] == self.local_id,
            "Unity returned a different clip or import revision. Reopen the Unity clip list."
        );
        self.identity
            .check(value, &self.hashes, Some(&self.dependency))
    }
}

fn available(editor: &Editor) -> bool {
    super::available(editor) && editor.state["animationSourceClipKeys"] == true
}

impl Peek {
    pub(super) fn imported_clip_key_body(
        &self,
        editor: &Editor,
        cx: &mut Context<StudioApp>,
    ) -> Option<Div> {
        self.imported_clips.selection?;
        let state = &self.imported_clips.keys;
        let body = col().flex_none().px_1().py_1().bg(rgb(0x16191e)).text_xs();
        if !available(editor) {
            return Some(body.child(label("Update AgentBridge to inspect imported keys.")));
        }
        let keys = match &state.result {
            None => return Some(body.child(label("Reading Unity key timing…"))),
            Some(Err(error)) => {
                return Some(
                    body.child(label(error.clone()))
                        .child(label("Select the clip to retry.")),
                );
            }
            Some(Ok(keys)) => keys,
        };
        let body = body.child(label(format!(
            "Unity keys · {} times · {} curves",
            keys.keys.len(),
            keys.curves,
        )));
        let Some(key) = keys.keys.get(state.cursor) else {
            return Some(body.child(label("No curve keys")));
        };
        let generation = Arc::downgrade(state.request.as_ref()?);
        let token = Arc::downgrade(&self.request);
        let navigation = |id, text, index: Option<usize>, cx: &mut Context<StudioApp>| {
            let control = div().id(id).flex_none().px_1().h(px(22.)).child(text);
            let Some(index) = index else {
                return control.text_color(rgb(0x8994a3));
            };
            let token = token.clone();
            let generation = generation.clone();
            control
                .tab_index(0)
                .cursor_pointer()
                .hover(|d| d.bg(rgb(0x27416b)))
                .focus(|d| d.bg(rgb(0x27416b)))
                .on_click(cx.listener(move |app, _, window, cx| {
                    if !window.is_window_active() || !app.editor_unobstructed() {
                        return;
                    }
                    let valid = available(&app.editor)
                        && app.editor.project.peek.as_ref().is_some_and(|peek| {
                            peek.current(&token)
                                && matches!(&peek.imported_clips.result, Some(Ok(report)) if report.current(&app.editor))
                                && peek.imported_clips.keys.request.as_ref().is_some_and(|id| {
                                    generation.ptr_eq(&Arc::downgrade(id))
                                })
                        });
                    if let Some(peek) = app.editor.project.peek.as_mut().filter(|_| valid) {
                        if peek.imported_clips.keys.cursor != index {
                            peek.animation_keys.pose.change_key();
                            peek.imported_clips.keys.cursor = index;
                            cx.notify();
                        }
                    }
                }))
        };
        Some(
            body.child(label(format!(
                "{:.6} s · frame {:.2} · {} keys",
                key.time,
                key.time * keys.frame_rate,
                key.count,
            )))
            .child(
                row()
                    .items_center()
                    .gap_1()
                    .child(navigation(
                        "previous-imported-key",
                        "Previous",
                        state.cursor.checked_sub(1),
                        cx,
                    ))
                    .child(label(format!("{} / {}", state.cursor + 1, keys.keys.len())))
                    .child(navigation(
                        "next-imported-key",
                        "Next",
                        (state.cursor + 1 < keys.keys.len()).then_some(state.cursor + 1),
                        cx,
                    )),
            )
            .children(
                self.animation_pose(editor, keys, state.cursor, cx)
                    .map(|pose| {
                        col()
                            .id("project-imported-pose")
                            .max_h(px(122.))
                            .overflow_y_scroll()
                            .child(pose)
                    }),
            ),
        )
    }
}

impl StudioApp {
    pub(super) fn read_imported_key_timing(&mut self, cx: &mut Context<Self>) {
        let Some(scope) = outputs::OutputScope::capture(self).filter(|_| available(&self.editor))
        else {
            return;
        };
        let Some(root) = self.editor.link.as_ref().map(|link| link.root.clone()) else {
            return;
        };
        let Some(peek) = self.editor.project.peek.as_ref() else {
            return;
        };
        let state = &peek.imported_clips;
        if state.keys.request.is_some() && !matches!(state.keys.result, Some(Err(_))) {
            return;
        }
        let Some(Ok(report)) = &state.result else {
            return;
        };
        let Some(clip) = state
            .selection
            .and_then(|i| report.clips.get(i))
            .filter(|_| report.current(&self.editor))
        else {
            return;
        };
        let query = Query {
            identity: Request {
                path: report.path.clone(),
                guid: report.guid.clone(),
                epoch: report.epoch.clone(),
                asset_revision: report.asset_revision,
            },
            hashes: Fingerprints {
                clip: report.sha256.clone(),
                meta: report.metadata_sha256.clone(),
            },
            dependency: report.dependency.clone(),
            local_id: clip.local_id.clone(),
        };
        let source = peek.path.clone();
        let token = Arc::downgrade(&peek.request);
        let request = Arc::new(());
        let generation = Arc::downgrade(&request);
        let Some(peek) = self.editor.project.peek.as_mut() else {
            return;
        };
        peek.imported_clips.keys = State {
            request: Some(request),
            ..State::default()
        };
        let (read_root, read_source, read_generation) =
            (root.clone(), source.clone(), generation.clone());
        let task = self.backend.rt.spawn(async move {
            let editor = EditorSession::attach(&read_root).await?;
            ensure!(
                editor.epoch.as_deref() == Some(query.identity.epoch.as_str())
                    && editor.supports(COMMAND)
                    && !editor.validate()?.is_playing,
                "Reconnect to a supported Unity Editor in Edit Mode."
            );
            ensure!(
                fingerprints(&read_root, &read_source)? == query.hashes,
                "Model files changed. Reopen the Unity clip list."
            );
            ensure!(
                read_generation.strong_count() != 0,
                "Clip selection changed."
            );
            let value = editor
                .request(
                    COMMAND,
                    json!({
                        "path": query.identity.path,
                        "guid": query.identity.guid,
                        "assetRevision": query.identity.asset_revision,
                        "sha256": query.hashes.clip,
                        "metadataSha256": query.hashes.meta,
                        "dependency": query.dependency,
                        "localId": query.local_id,
                    }),
                )
                .await?;
            ensure!(
                !editor.validate()?.is_playing
                    && fingerprints(&read_root, &read_source)? == query.hashes,
                "Model files changed during inspection. Reopen the Unity clip list."
            );
            query.check(value)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await.context("Unity key lookup was interrupted.").and_then(|r| r);
            let _ = this.update(cx, |app, cx| {
                let current = scope.current(app)
                    && available(&app.editor)
                    && app.editor.link.as_ref().is_some_and(|link| link.root == root)
                    && app.editor.project.current_tool_selection(&root, &token) == Some(source.as_path())
                    && app.editor.project.peek.as_ref().is_some_and(|peek| {
                        matches!(&peek.imported_clips.result, Some(Ok(report)) if report.current(&app.editor))
                    });
                let Some(peek) = app.editor.project.peek.as_mut().filter(|peek| {
                    peek.current(&token)
                        && peek.imported_clips.keys.request.as_ref().is_some_and(|id| {
                            generation.ptr_eq(&Arc::downgrade(id))
                        })
                }) else {
                    return;
                };
                peek.imported_clips.keys.result = Some(if current {
                    result.map(Arc::new).map_err(|error| error.to_string())
                } else {
                    Err("Unity or Project changed. Reopen the Unity clip list.".into())
                });
                cx.notify();
            });
        }).detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imported_key_receipt_requires_the_selected_clip_and_import_revision() {
        let query = Query {
            identity: Request {
                path: "Assets/Model.glb".into(),
                guid: "model".into(),
                epoch: "unity".into(),
                asset_revision: 15,
            },
            hashes: Fingerprints {
                clip: "a".repeat(64),
                meta: "b".repeat(64),
            },
            dependency: "c".repeat(32),
            local_id: "-82".into(),
        };
        let receipt = json!({
            "path": query.identity.path, "guid": query.identity.guid, "epoch": query.identity.epoch,
            "assetRevision": query.identity.asset_revision, "dependency": query.dependency,
            "localId": query.local_id, "sha256": query.hashes.clip, "metadataSha256": query.hashes.meta,
            "duration": 1.0, "frameRate": 60.0, "curves": 1, "keys": [{"time": 0.5, "count": 1}],
        });
        assert_eq!(query.check(receipt.clone()).unwrap().keys[0].time, 0.5);
        for (field, wrong) in [
            ("dependency", json!("d".repeat(32))),
            ("localId", json!("-83")),
        ] {
            let mut wrong_receipt = receipt.clone();
            wrong_receipt[field] = wrong;
            assert!(query.check(wrong_receipt).is_err(), "{field}");
        }
    }
}
