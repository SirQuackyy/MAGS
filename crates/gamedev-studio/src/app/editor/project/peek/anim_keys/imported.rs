use super::*;
use crate::app::editor::{outputs::RecordedMotionReturn, project::RecordedAnimationKey};

mod keys;

const COMMAND: &str = "animation_source_clips";

#[derive(Default)]
pub(in super::super) struct State {
    active: Option<Arc<()>>,
    result: Option<Result<Report, String>>,
    selection: Option<usize>,
    keys: keys::State,
    recorded: Option<RecordedAnimationKey>,
    recorded_notice: Option<String>,
    return_to_sheet: Option<(outputs::OutputScope, RecordedMotionReturn)>,
}

impl State {
    pub(super) fn active_key(&self) -> Option<(&Arc<super::Report>, usize)> {
        self.keys.active_key()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    epoch: String,
    asset_revision: u64,
    path: String,
    guid: String,
    sha256: String,
    metadata_sha256: String,
    dependency: String,
    clips: Vec<Clip>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Clip {
    name: String,
    local_id: String,
    duration: f64,
    frame_rate: f64,
}

impl Report {
    fn check(value: Value, request: &Request, hashes: &Fingerprints) -> Result<Self> {
        let report: Self =
            serde_json::from_value(value).context("Incomplete Unity model clip response.")?;
        ensure!(
            report.epoch == request.epoch
                && report.asset_revision == request.asset_revision
                && report.path == request.path
                && report.guid == request.guid
                && report.sha256 == hashes.clip
                && report.metadata_sha256 == hashes.meta,
            "Unity or the model changed. Refresh Project and read the imported clips again."
        );
        let mut ids = std::collections::HashSet::new();
        ensure!(
            report.dependency.len() == 32
                && report.dependency != "00000000000000000000000000000000"
                && report
                    .dependency
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
                && report.clips.len() <= 64
                && report.clips.iter().all(|clip| {
                    !clip.name.trim().is_empty()
                        && clip.name.chars().count() <= 160
                        && !clip.name.chars().any(char::is_control)
                        && clip
                            .local_id
                            .parse::<i64>()
                            .is_ok_and(|id| id != 0 && id.to_string() == clip.local_id)
                        && ids.insert(&clip.local_id)
                        && (0.0..=86400.0).contains(&clip.duration)
                        && clip.frame_rate > 0.0
                        && clip.frame_rate <= 1000.0
                }),
            "Invalid Unity imported clip list."
        );
        Ok(report)
    }

    fn recorded_clip(&self, key: &RecordedAnimationKey) -> Result<usize> {
        ensure!(self.sha256 == key.model_sha, "The GLB changed after this sheet was rendered.");
        let mut matches = self.clips.iter().enumerate().filter(|(_, clip)| clip.name == key.name);
        let Some((index, clip)) = matches.next() else {
            anyhow::bail!("Unity has no imported clip named {}.", key.name);
        };
        ensure!(
            matches.next().is_none(),
            "Multiple Unity clips are named {}. Choose an import manually by Unity ID.",
            key.name
        );
        ensure!(
            clip.duration as f32 == key.duration,
            "The recorded and imported clips have different durations."
        );
        Ok(index)
    }

    fn current(&self, editor: &Editor) -> bool {
        available(editor)
            && editor.state["epoch"] == self.epoch
            && editor.state["assetRevision"] == self.asset_revision
    }
}

fn available(editor: &Editor) -> bool {
    editor.connected
        && editor.state["playing"] == false
        && editor.state["animationSourceClips"] == 1
}

impl Peek {
    fn supports_imported_clips(&self) -> bool {
        self.guid.is_some()
            && self.path.extension().is_some_and(|extension| {
                extension.eq_ignore_ascii_case("fbx") || extension.eq_ignore_ascii_case("glb")
            })
            && !matches!(self.preview, None | Some(Preview::Pointer(_)))
    }

    pub(in super::super) fn imported_clip_tool(
        &self,
        editor: &Editor,
        cx: &mut Context<StudioApp>,
    ) -> Option<gpui::Stateful<Div>> {
        let opened = self.imported_clips.active.is_some();
        if !opened && (!available(editor) || !self.supports_imported_clips()) {
            return None;
        }
        self.tool_link(
            editor,
            "project-unity-model-clips",
            if opened {
                "Hide Unity clips"
            } else {
                "Read Unity clips"
            },
            "Inspect the attached Editor's imported clips by their Unity asset IDs",
            cx,
            move |app, root, source, _, cx| {
                if opened {
                    if let Some(peek) = app.editor.project.peek.as_mut() {
                        peek.imported_clips = State::default();
                        peek.animation_keys.pose.change_key();
                        cx.notify();
                    }
                } else {
                    app.read_imported_clips(root, source, cx);
                }
            },
        )
    }

    pub(in super::super) fn imported_clip_body(
        &self,
        editor: &Editor,
        cx: &mut Context<StudioApp>,
    ) -> Option<Div> {
        let active = Arc::downgrade(self.imported_clips.active.as_ref()?);
        let body = col()
            .flex_none()
            .max_h(px(140.))
            .p_1()
            .bg(rgb(0x16191e))
            .text_xs()
            .child(label("Unity imported clips"));
        let back = self.imported_clips.return_to_sheet.as_ref().and_then(|_| {
            let active = active.clone();
            self.tool_link(
                editor,
                "project-return-to-recorded-pose",
                "Back to recorded pose",
                "Reopen the same Workflow sheet, angle and sample",
                cx,
                move |app, _, _, w, cx| {
                    if w.pending_input().is_some() || cx.active_window() != Some(w.window_handle()) {
                        return;
                    }
                    let current = app.editor.project.peek.as_ref().is_some_and(|peek| {
                        peek.imported_clips.active.as_ref().is_some_and(|id| {
                            active.ptr_eq(&Arc::downgrade(id))
                        }) && peek.imported_clips.return_to_sheet.as_ref().is_some_and(|(scope, back)| {
                            scope.current(app) && back.current(app)
                        })
                    });
                    if !current {
                        return;
                    }
                    let peek = app.editor.project.peek.as_mut().expect("checked current selection");
                    if let Some((_, back)) = peek.imported_clips.return_to_sheet.take() {
                        w.focus(&app.focus, cx);
                        back.reopen(app, cx);
                    }
                },
            )
        });
        let body = body.children(back);
        let report = match &self.imported_clips.result {
            None => return Some(body.child(label("Reading the attached Editor…"))),
            Some(Err(error)) => return Some(body.child(label(error.clone()))),
            Some(Ok(report)) if !report.current(editor) => {
                return Some(
                    body.child(label("Unity changed. Reopen the clip list in Edit Mode.")),
                );
            }
            Some(Ok(report)) => report,
        };
        let selected = self
            .imported_clips
            .selection
            .and_then(|i| report.clips.get(i));
        let body = body
            .child(label(format!(
                "Import revision {}",
                &report.dependency[..12]
            )))
            .children(selected.map(|clip| label(format!("Unity local ID {}", clip.local_id))));
        if report.clips.is_empty() {
            return Some(body
                .child(label("Unity reports no imported clips for this model."))
                .children(self.imported_clips.recorded_notice.as_ref().map(|text| label(text.clone()))));
        }
        let token = Arc::downgrade(&self.request);
        let rows = col()
            .id("project-imported-clips")
            .min_h_0()
            .overflow_y_scroll()
            .children(report.clips.iter().enumerate().map(|(index, clip)| {
                let token = token.clone();
                let active = active.clone();
                div()
                    .id(("project-imported-clip", index))
                    .px_1()
                    .h(px(22.))
                    .flex_none()
                    .truncate()
                    .tab_index(0)
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(0x27416b)))
                    .focus(|d| d.bg(rgb(0x27416b)))
                    .when(self.imported_clips.selection == Some(index), |d| d.bg(rgb(0x294775)))
                    .child(format!("{}  ·  {:.3} s  ·  {:.2} fps", clip.name, clip.duration, clip.frame_rate))
                    .on_click(cx.listener(move |app, _, w, cx| {
                        if !w.is_window_active() || !app.editor_unobstructed() {
                            return;
                        }
                        let valid = app.editor.project.peek.as_ref().is_some_and(|peek| {
                            peek.current(&token)
                                && peek.imported_clips.active.as_ref().is_some_and(|id| {
                                    active.ptr_eq(&Arc::downgrade(id))
                                })
                                && matches!(&peek.imported_clips.result, Some(Ok(report)) if report.current(&app.editor))
                        });
                        if let Some(peek) = app.editor.project.peek.as_mut().filter(|_| valid) {
                            if peek.imported_clips.selection != Some(index) {
                                peek.imported_clips.selection = Some(index);
                                peek.imported_clips.recorded = None;
                                peek.imported_clips.recorded_notice = None;
                                peek.imported_clips.keys = keys::State::default();
                                peek.animation_keys.pose.change_key();
                            }
                            app.read_imported_key_timing(cx);
                            cx.notify();
                        }
                    }))
            }));
        Some(
            col()
                .flex_none()
                .child(body.child(rows))
                .children(self.imported_clips.recorded_notice.as_ref().map(|text| label(text.clone())))
                .children(self.imported_clip_key_body(editor, cx)),
        )
    }
}

impl StudioApp {
    fn recorded_animation_ready(&self, root: &Path) -> bool {
        keys::available(&self.editor)
            && self.editor.link.as_ref().is_some_and(|link| link.root == root)
    }

    pub(in crate::app::editor) fn recorded_animation_candidate(
        &self,
        root: &Path,
        model_sha: &str,
        project_request: Option<&std::sync::Weak<()>>,
    ) -> Option<(std::path::PathBuf, std::sync::Weak<()>)> {
        if !self.recorded_animation_ready(root) {
            return None;
        }
        let (path, token) = self.editor.project.tool_selection()?;
        let peek = self.editor.project.peek.as_ref()?;
        if project_request.is_some_and(|request| !request.ptr_eq(&token))
            || !peek.supports_imported_clips()
            || !matches!(&peek.preview, Some(Preview::Media(_, AssetKind::Model, sha)) if sha == model_sha)
        {
            return None;
        }
        Some((path.to_owned(), token))
    }

    pub(in crate::app::editor) fn recorded_animation_source(
        &self,
        root: &Path,
        token: &std::sync::Weak<()>,
    ) -> Option<std::path::PathBuf> {
        if !self.recorded_animation_ready(root) {
            return None;
        }
        let path = self.editor.project.current_tool_selection(root, token)?;
        self.editor.project.peek.as_ref()?.supports_imported_clips().then(|| path.to_owned())
    }

    pub(in crate::app::editor) fn read_recorded_animation_key(
        &mut self,
        root: &Path,
        source: &Path,
        key: RecordedAnimationKey,
        return_to_sheet: Option<RecordedMotionReturn>,
        cx: &mut Context<Self>,
    ) {
        self.load_imported_clips(root, source, Some(key), return_to_sheet, cx);
    }

    fn read_imported_clips(&mut self, root: &Path, source: &Path, cx: &mut Context<Self>) {
        self.load_imported_clips(root, source, None, None, cx);
    }

    fn load_imported_clips(
        &mut self,
        root: &Path,
        source: &Path,
        recorded: Option<RecordedAnimationKey>,
        return_to_sheet: Option<RecordedMotionReturn>,
        cx: &mut Context<Self>,
    ) {
        let Some(scope) = outputs::OutputScope::capture(self) else {
            return;
        };
        if !available(&self.editor) {
            return;
        }
        let (Some(epoch), Some(asset_revision), Some(path), Some(peek)) = (
            self.editor.state["epoch"].as_str(),
            self.editor.state["assetRevision"].as_u64(),
            source.to_str(),
            self.editor.project.peek.as_mut(),
        ) else {
            return;
        };
        if !peek.supports_imported_clips()
            || peek.path != source
            || (recorded.is_none() && peek.imported_clips.active.is_some())
        {
            return;
        }
        let request = Request {
            path: path.replace('\\', "/"),
            guid: peek.guid.clone().expect("checked model identity"),
            epoch: epoch.to_owned(),
            asset_revision,
        };
        let active = Arc::new(());
        let generation = Arc::downgrade(&active);
        let token = Arc::downgrade(&peek.request);
        peek.animation_keys.pose.change_key();
        peek.imported_clips = State {
            active: Some(active),
            recorded,
            return_to_sheet: return_to_sheet.map(|back| (scope.clone(), back)),
            ..State::default()
        };

        let root = root.to_owned();
        let source = source.to_owned();
        let (read_root, read_source) = (root.clone(), source.clone());
        let read_generation = generation.clone();
        let task = self.backend.rt.spawn(async move {
            let editor = EditorSession::attach(&read_root).await?;
            ensure!(
                editor.epoch.as_deref() == Some(request.epoch.as_str())
                    && editor.supports(COMMAND)
                    && !editor.validate()?.is_playing,
                "Reconnect to a supported Unity Editor in Edit Mode."
            );
            let before = fingerprints(&read_root, &read_source)?;
            ensure!(read_generation.strong_count() > 0, "Selection changed");
            let value = editor
                .request(
                    COMMAND,
                    json!({
                        "path": request.path, "guid": request.guid,
                    }),
                )
                .await?;
            ensure!(
                !editor.validate()?.is_playing && before == fingerprints(&read_root, &read_source)?,
                "The model changed during inspection. Refresh Project."
            );
            Report::check(value, &request, &before)
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task
                .await
                .context("Unity clip lookup was interrupted.")
                .and_then(|r| r);
            let _ = this.update(cx, |app, cx| {
                let current = scope.current(app)
                    && app
                        .editor
                        .link
                        .as_ref()
                        .is_some_and(|link| link.root == root)
                    && app.editor.project.current_tool_selection(&root, &token)
                        == Some(source.as_path());
                let result = match result {
                    Ok(report) if report.current(&app.editor) => Ok(report),
                    Ok(_) => Err("Unity changed. Reopen the clip list in Edit Mode.".into()),
                    Err(error) => Err(error.to_string()),
                };
                let Some(peek) = app.editor.project.peek.as_mut().filter(|peek| {
                    peek.current(&token)
                        && peek
                            .imported_clips
                            .active
                            .as_ref()
                            .is_some_and(|id| generation.ptr_eq(&Arc::downgrade(id)))
                }) else {
                    return;
                };
                let state = &mut peek.imported_clips;
                if current {
                    if let (Ok(report), Some(key)) = (&result, &state.recorded) {
                        match report.recorded_clip(key) {
                            Ok(index) => state.selection = Some(index),
                            Err(error) => {
                                state.recorded = None;
                                state.recorded_notice = Some(error.to_string());
                            }
                        }
                    }
                    state.result = Some(result);
                    if state.selection.is_some() {
                        app.read_imported_key_timing(cx);
                    }
                } else {
                    *state = State::default();
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recorded_clip_requires_unchanged_model_and_unique_exact_import_name() {
        let clip = |name: &str, local_id: &str| Clip {
            name: name.into(), local_id: local_id.into(), duration: 6.0, frame_rate: 60.0,
        };
        let mut report = Report {
            epoch: "unity".into(), asset_revision: 4, path: "Assets/Model.glb".into(),
            guid: "asset".into(), sha256: "a".repeat(64), metadata_sha256: "b".repeat(64),
            dependency: "c".repeat(32), clips: vec![clip("Walk slow", "12"), clip("Walk/slow", "34")],
        };
        let mut key = RecordedAnimationKey {
            name: "Walk/slow".into(), model_sha: report.sha256.clone(), time: 0.75, duration: 6.0,
        };
        assert_eq!(report.recorded_clip(&key).unwrap(), 1);
        key.name = "walk/slow".into();
        assert!(report.recorded_clip(&key).is_err());
        key.name = "Walk slow".into();
        assert_eq!(report.recorded_clip(&key).unwrap(), 0);
        key.duration = 2.0;
        assert!(report.recorded_clip(&key).is_err());
        key.duration = 6.0;
        key.model_sha = "d".repeat(64);
        assert!(report.recorded_clip(&key).is_err());
        key.model_sha = report.sha256.clone();
        report.clips.push(clip("Walk slow", "56"));
        assert!(report.recorded_clip(&key).is_err());
    }

    #[test]
    fn duplicate_names_keep_separate_unity_ids_and_stale_imports_are_refused() {
        let request = Request {
            path: "Assets/Character.glb".into(),
            guid: "model-guid".into(),
            epoch: "live-editor".into(),
            asset_revision: 23,
        };
        let hashes = Fingerprints {
            clip: "a".repeat(64),
            meta: "b".repeat(64),
        };
        let value = json!({
            "epoch": request.epoch, "assetRevision": request.asset_revision,
            "path": request.path, "guid": request.guid, "sha256": hashes.clip,
            "metadataSha256": hashes.meta, "dependency": "c".repeat(32),
            "clips": [
                {"name": "Idle", "localId": "7400000", "duration": 1.0, "frameRate": 60.0},
                {"name": "Idle", "localId": "-9223372036854775808", "duration": 2.0, "frameRate": 30.0},
            ],
        });
        assert_eq!(
            Report::check(value.clone(), &request, &hashes)
                .unwrap()
                .clips
                .len(),
            2
        );
        for (field, changed) in [
            ("epoch", json!("different")),
            ("assetRevision", json!(24)),
            ("path", json!("Assets/Replaced.glb")),
            ("guid", json!("other-guid")),
            ("metadataSha256", json!("d".repeat(64))),
            ("dependency", json!("0".repeat(32))),
        ] {
            let mut changed_value = value.clone();
            changed_value[field] = changed;
            assert!(
                Report::check(changed_value, &request, &hashes).is_err(),
                "{field}"
            );
        }
        let mut duplicate = value;
        duplicate["clips"][1]["localId"] = json!("7400000");
        assert!(Report::check(duplicate, &request, &hashes).is_err());
    }
}
