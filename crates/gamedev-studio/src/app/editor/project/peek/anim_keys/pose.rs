use super::*;
use gpui::{Bounds, PathBuilder, Pixels, canvas, point};

mod notes;

const COMMAND: &str = "animation_pose_read";
const IMPORTED_COMMAND: &str = "animation_source_clip_pose";

#[derive(Default)]
pub(super) struct State {
    pending: Option<Arc<()>>,
    result: Option<Arc<Pose>>,
    error: Option<String>,
    side: bool,
    joint: Option<(String, String)>,
    note: Option<notes::Draft>,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Rig {
    rig: String,
    revision: u64,
    scene: String,
}

impl Rig {
    fn selected(editor: &Editor) -> Option<Self> {
        let selection = &editor.state["selection"];
        let rig = selection["id"].as_str()?;
        let scene = selection["scene"].as_str()?;
        (editor.connected
            && editor.state["animationPose"] == 1
            && editor.state["playing"] == false
            && selection["dirty"] == false
            && selection["prefab"] == false
            && rig.starts_with("GlobalObjectId_V1-")
            && scene.starts_with("Assets/")
            && scene.ends_with(".unity"))
        .then_some(Self {
            rig: rig.to_owned(),
            revision: editor.state["revision"].as_u64()?,
            scene: scene.to_owned(),
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pose {
    #[serde(flatten)]
    target: Rig,
    rig_name: String,
    scene_sha256: String,
    scene_metadata_sha256: String,
    key: usize,
    time: f64,
    nodes: Vec<Node>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Node {
    path: String,
    parent: i16,
    animated: bool,
    position: [f32; 3],
    local_position: [f32; 3],
}

impl State {
    pub(super) fn change_key(&mut self) {
        let side = self.side;
        let joint = self.joint.take();
        *self = Self {
            side,
            joint,
            ..Self::default()
        };
    }

    fn joint_index(&self, pose: &Pose) -> usize {
        self.joint
            .as_ref()
            .filter(|(rig, _)| *rig == pose.target.rig)
            .and_then(|(_, path)| pose.nodes.iter().position(|node| node.path == *path))
            .or_else(|| pose.nodes.iter().position(|node| node.animated))
            .unwrap_or(0)
    }
}

struct Request {
    report: Arc<Report>,
    rig: Rig,
    index: usize,
}

impl Request {
    fn check(&self, value: Value, scene: &Fingerprints) -> Result<Pose> {
        let clip = &self.report;
        for (field, expected) in [
            ("epoch", clip.epoch.as_str()),
            ("path", clip.path.as_str()),
            ("guid", clip.guid.as_str()),
            ("localId", clip.local_id.as_str()),
            ("sha256", clip.sha256.as_str()),
            ("metadataSha256", clip.metadata_sha256.as_str()),
        ] {
            ensure!(
                value[field] == expected,
                "Unity returned a different clip or session."
            );
        }
        ensure!(
            value["assetRevision"] == clip.asset_revision
                && value["dependency"]
                    == clip.dependency.as_deref().map_or(Value::Null, Value::from),
            "The Unity clip revision changed."
        );
        let pose: Pose =
            serde_json::from_value(value).context("Incomplete Unity pose response.")?;
        ensure!(
            pose.target == self.rig
                && pose.scene_sha256 == scene.clip
                && pose.scene_metadata_sha256 == scene.meta
                && pose.key == self.index
                && (pose.time - clip.keys[self.index].time).abs() <= 0.000001,
            "Unity returned a different rig, scene or pose time."
        );
        let mut paths = std::collections::HashSet::new();
        ensure!(
            (1..=256).contains(&pose.nodes.len())
                && pose.rig_name.len() <= 512
                && pose.nodes.iter().enumerate().all(|(index, node)| {
                    node.path.len() <= 2048
                        && paths.insert(node.path.as_str())
                        && node
                            .position
                            .iter()
                            .chain(&node.local_position)
                            .all(|axis| axis.abs() <= 1_000_000.)
                        && if index == 0 {
                            node.parent == -1 && node.path.is_empty()
                        } else {
                            node.parent >= 0
                                && (node.parent as usize) < index
                                && node.path.rsplit_once('/').map_or("", |(path, _)| path)
                                    == pose.nodes[node.parent as usize].path
                        }
                })
                && pose.nodes.iter().any(|node| node.animated),
            "Invalid Unity pose hierarchy."
        );
        Ok(pose)
    }
}

fn supported(editor: &Editor, report: &Report) -> bool {
    editor.state["animationPose"] == 1
        && (report.dependency.is_none() || editor.state["animationSourceClipPose"] == true)
}

impl Peek {
    fn is_active_pose_key(&self, report: &Arc<Report>, index: usize) -> bool {
        if report.dependency.is_some() {
            self.imported_clips
                .active_key()
                .is_some_and(|(active, cursor)| Arc::ptr_eq(active, report) && cursor == index)
        } else {
            self.animation_keys.selected == Some(index)
                && self
                    .animation_keys
                    .report
                    .as_ref()
                    .is_some_and(|active| Arc::ptr_eq(active, report))
        }
    }

    pub(super) fn animation_pose(
        &self,
        editor: &Editor,
        report: &Arc<Report>,
        index: usize,
        cx: &mut Context<StudioApp>,
    ) -> Option<Div> {
        if !supported(editor, report) || !self.is_active_pose_key(report, index) {
            return None;
        }
        let state = &self.animation_keys.pose;
        let rig = Rig::selected(editor);
        let matching = state
            .result
            .as_ref()
            .filter(|pose| Some(&pose.target) == rig.as_ref());
        let message = if state.pending.is_some() {
            Some("Sampling the selected rig in Unity…")
        } else if rig.is_none() {
            Some("Select a rig in a saved scene to preview its pose.")
        } else if let Some(error) = state.error.as_deref() {
            Some(error)
        } else if state.result.is_some() && matching.is_none() {
            Some("The rig selection changed. Sample the pose again.")
        } else {
            None
        };
        let token = Arc::downgrade(&self.request);
        let active_report = Arc::downgrade(report);
        Some(
            col()
                .flex_none()
                .gap_1()
                .children(message.map(|message| label(message.to_owned())))
                .children(
                    self.tool_link(
                        editor,
                        "project-sample-animation-pose",
                        if matching.is_some() {
                            "Resample rig pose"
                        } else {
                            "Sample rig pose"
                        },
                        "Sample this key on a transform copy of the selected rig",
                        cx,
                        move |app, root, source, _, cx| {
                            app.sample_project_pose(root, source, index, &active_report, cx);
                        },
                    )
                    .filter(|_| state.pending.is_none() && rig.is_some()),
                )
                .children(matching.map(|pose| {
                    let side = state.side;
                    let joint = state.joint_index(pose);
                    col()
                        .flex_none()
                        .child(label(format!(
                            "Rig pose · {} · {} joints",
                            pose.rig_name,
                            pose.nodes.len()
                        )))
                        .child(label(format!(
                            "Transform preview · Scene SHA {}…",
                            &pose.scene_sha256[..12]
                        )))
                        .child(pose_canvas(pose.clone(), side, joint))
                        .child(self.animation_pose_joint(pose, joint, cx))
                        .child(
                            div()
                                .id("project-pose-angle")
                                .text_xs()
                                .px_1()
                                .tab_index(0)
                                .cursor_pointer()
                                .hover(|d| d.bg(rgb(0x27416b)))
                                .child(if side {
                                    "Side · Switch to front"
                                } else {
                                    "Front · Switch to side"
                                })
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    if !window.is_window_active() || !app.editor_unobstructed() {
                                        return;
                                    }
                                    if let Some(peek) = app
                                        .editor
                                        .project
                                        .peek
                                        .as_mut()
                                        .filter(|peek| peek.current(&token))
                                    {
                                        peek.animation_keys.pose.side = !side;
                                        cx.notify();
                                    }
                                })),
                        )
                        .children(
                            state
                                .note
                                .as_ref()
                                .filter(|_| state.pending.is_none())
                                .map(|draft| draft.render(self, editor, pose, cx)),
                        )
                })),
        )
    }
    fn animation_pose_joint(
        &self,
        pose: &Arc<Pose>,
        index: usize,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let node = &pose.nodes[index];
        let [x, y, z] = node.local_position;
        let next = (index + 1) % pose.nodes.len();
        let previous = (index + pose.nodes.len() - 1) % pose.nodes.len();
        let button = |id, text, index: usize, cx: &mut Context<StudioApp>| {
            let token = Arc::downgrade(&self.request);
            let shown_pose = Arc::downgrade(pose);
            div()
                .id(id)
                .flex_none()
                .px_1()
                .tab_index(0)
                .cursor_pointer()
                .hover(|d| d.bg(rgb(0x27416b)))
                .focus(|d| d.bg(rgb(0x27416b)))
                .child(text)
                .on_click(cx.listener(move |app, _, window, cx| {
                    if !window.is_window_active() || !app.editor_unobstructed() {
                        return;
                    }
                    let current_rig = Rig::selected(&app.editor);
                    let Some(peek) = app
                        .editor
                        .project
                        .peek
                        .as_mut()
                        .filter(|peek| peek.current(&token))
                    else {
                        return;
                    };
                    let state = &mut peek.animation_keys.pose;
                    if let Some(pose) = state.result.as_ref().filter(|pose| {
                        shown_pose.ptr_eq(&Arc::downgrade(pose))
                            && Some(&pose.target) == current_rig.as_ref()
                    }) {
                        state.joint =
                            Some((pose.target.rig.clone(), pose.nodes[index].path.clone()));
                        cx.notify();
                    }
                }))
        };
        col()
            .flex_none()
            .child(label(format!(
                "{} · {} / {}{}",
                if node.path.is_empty() {
                    &pose.rig_name
                } else {
                    &node.path
                },
                index + 1,
                pose.nodes.len(),
                if node.animated { " · Animated" } else { "" }
            )))
            .child(label(format!(
                "Local position · X {x:.3}  Y {y:.3}  Z {z:.3}"
            )))
            .when(pose.nodes.len() > 1, |panel| {
                panel.child(
                    row()
                        .gap_1()
                        .child(button(
                            "previous-pose-joint",
                            "Previous joint",
                            previous,
                            cx,
                        ))
                        .child(button("next-pose-joint", "Next joint", next, cx)),
                )
            })
    }
}

fn pose_canvas(pose: Arc<Pose>, side: bool, selected: usize) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, (), window, _| {
            let horizontal = if side { 2 } else { 0 };
            let positions: Vec<_> = pose
                .nodes
                .iter()
                .map(|node| [node.position[horizontal], node.position[1]])
                .collect();
            let (min, max) = positions.iter().fold(
                ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]),
                |(min, max), &[x, y]| {
                    (
                        [min[0].min(x), min[1].min(y)],
                        [max[0].max(x), max[1].max(y)],
                    )
                },
            );
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height);
            let scale = ((width - 18.).max(0.) / (max[0] - min[0]).max(0.05))
                .min((height - 18.).max(0.) / (max[1] - min[1]).max(0.05));
            let points: Vec<_> = positions
                .into_iter()
                .map(|[x, y]| {
                    bounds.origin
                        + point(
                            px(width / 2. + (x - (max[0] + min[0]) / 2.) * scale),
                            px(height / 2. - (y - (max[1] + min[1]) / 2.) * scale),
                        )
                })
                .collect();
            for (index, node) in pose.nodes.iter().enumerate() {
                if node.parent >= 0 {
                    let mut line = PathBuilder::stroke(px(1.5));
                    line.move_to(points[node.parent as usize]);
                    line.line_to(points[index]);
                    if let Ok(path) = line.build() {
                        window.paint_path(path, rgb(0x6b9eeb));
                    }
                }
            }
            let draw_order = (0..pose.nodes.len())
                .filter(|&i| i != selected)
                .chain([selected]);
            for index in draw_order {
                let node = &pose.nodes[index];
                let joint = points[index];
                let mut mark = PathBuilder::stroke(px(if node.animated { 4. } else { 2. }));
                mark.move_to(joint - point(px(2.), px(0.)));
                mark.line_to(joint + point(px(2.), px(0.)));
                if let Ok(path) = mark.build() {
                    window.paint_path(
                        path,
                        rgb(if index == selected {
                            0xffd478
                        } else if node.animated {
                            0x87b3fe
                        } else {
                            0xb7c9e6
                        }),
                    );
                }
            }
        },
    )
    .w_full()
    .h(px(64.))
    .bg(rgb(0x131a26))
}

impl StudioApp {
    fn sample_project_pose(
        &mut self,
        root: &Path,
        source: &Path,
        index: usize,
        active_report: &std::sync::Weak<Report>,
        cx: &mut Context<Self>,
    ) {
        let (Some(scope), Some(rig), Some(report)) = (
            outputs::OutputScope::capture(self),
            Rig::selected(&self.editor),
            active_report.upgrade(),
        ) else {
            return;
        };
        if !report.current(&self.editor)
            || !supported(&self.editor, &report)
            || index >= report.keys.len()
        {
            return;
        }
        let Some(peek) = self.editor.project.peek.as_mut().filter(|peek| {
            peek.path == source
                && peek.is_active_pose_key(&report, index)
                && peek.animation_keys.pose.pending.is_none()
                && !peek
                    .animation_keys
                    .pose
                    .note
                    .as_ref()
                    .is_some_and(notes::Draft::saving)
        }) else {
            return;
        };
        let selection = Arc::downgrade(&peek.request);
        let pending = Arc::new(());
        let pending_token = Arc::downgrade(&pending);
        peek.animation_keys.pose.pending = Some(pending);
        peek.animation_keys.pose.error = None;
        let root = root.to_owned();
        let source = source.to_owned();
        let request = Request {
            report: report.clone(),
            rig,
            index,
        };
        let (read_root, read_source) = (root.clone(), source.clone());
        let read_token = pending_token.clone();
        let task = self.backend.rt.spawn(async move {
            let clip = &request.report;
            let command = if clip.dependency.is_some() {
                IMPORTED_COMMAND
            } else {
                COMMAND
            };
            let editor = EditorSession::attach(&read_root).await?;
            ensure!(
                editor.epoch.as_deref() == Some(clip.epoch.as_str())
                    && editor.supports(command)
                    && !editor.validate()?.is_playing,
                "Reconnect to the same idle Unity Editor before sampling."
            );
            let saved_clip = fingerprints(&read_root, &read_source)?;
            ensure!(
                saved_clip.clip == clip.sha256 && saved_clip.meta == clip.metadata_sha256,
                "The saved clip changed. Refresh Unity keys."
            );
            let scene = Path::new(&request.rig.scene);
            let saved_scene = fingerprints(&read_root, scene)?;
            ensure!(read_token.strong_count() != 0, "Selection changed.");
            let mut args = json!({
                "path":clip.path, "guid":clip.guid, "localId":clip.local_id, "sha256":clip.sha256,
                "metadataSha256":clip.metadata_sha256, "assetRevision":clip.asset_revision,
                "revision":request.rig.revision, "rig":request.rig.rig, "key":index
            });
            if let Some(dependency) = &clip.dependency {
                args["dependency"] = json!(dependency);
            }
            let value = editor.request(command, args).await?;
            ensure!(
                !editor.validate()?.is_playing
                    && saved_clip == fingerprints(&read_root, &read_source)?
                    && saved_scene == fingerprints(&read_root, scene)?,
                "The saved rig or clip changed during sampling."
            );
            let pose = request.check(value, &saved_scene)?;
            let identity = notes::Identity::new(clip, &pose);
            let recovered = identity.load(&read_root);
            Ok::<_, anyhow::Error>((pose, identity, recovered))
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task
                .await
                .context("Unity pose sampling was interrupted.")
                .and_then(|result| result);
            let _ = this.update(cx, |app, cx| {
                let current = scope.current(app)
                    && app.editor.project.current_tool_selection(&root, &selection)
                        == Some(source.as_path())
                    && report.current(&app.editor)
                    && supported(&app.editor, &report);
                let rig = Rig::selected(&app.editor);
                if let Some(peek) = app.editor.project.peek.as_mut().filter(|peek| {
                    peek.current(&selection)
                        && peek.is_active_pose_key(&report, index)
                        && peek
                            .animation_keys
                            .pose
                            .pending
                            .as_ref()
                            .is_some_and(|pending| pending_token.ptr_eq(&Arc::downgrade(pending)))
                }) {
                    let state = &mut peek.animation_keys.pose;
                    state.pending = None;
                    match result {
                        Ok((pose, identity, recovered))
                            if current && Some(&pose.target) == rig.as_ref() =>
                        {
                            state.result = Some(Arc::new(pose));
                            if state
                                .note
                                .as_ref()
                                .is_none_or(|draft| draft.identity != identity)
                            {
                                state.note = Some(notes::Draft::new(identity, recovered, cx));
                            }
                        }
                        _ if !current => {
                            state.error = Some("Refresh the clip and current rig.".into())
                        }
                        Ok(_) => {
                            state.error =
                                Some("The rig changed. Choose it again and resample.".into())
                        }
                        Err(error) => state.error = Some(error.to_string()),
                    };
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pose_requires_exact_clip_key_saved_scene_and_rig() {
        let mut request = Request {
            report: Arc::new(Report {
                epoch: "attached".into(),
                asset_revision: 4,
                path: "Assets/Walk.anim".into(),
                guid: "clip".into(),
                local_id: "7400000".into(),
                dependency: None,
                sha256: "a".repeat(64),
                metadata_sha256: "b".repeat(64),
                duration: 0.75,
                frame_rate: 24.,
                curves: 1,
                keys: vec![Key {
                    time: 0.375,
                    count: 1,
                }],
            }),
            rig: Rig {
                rig: "saved-rig".into(),
                revision: 11,
                scene: "Assets/Stage.unity".into(),
            },
            index: 0,
        };
        let scene = Fingerprints {
            clip: "c".repeat(64),
            meta: "d".repeat(64),
        };
        let response = json!({
            "epoch":"attached", "assetRevision":4, "revision":11, "path":"Assets/Walk.anim",
            "guid":"clip", "localId":"7400000", "sha256":request.report.sha256,
            "metadataSha256":request.report.metadata_sha256, "scene":"Assets/Stage.unity",
            "sceneSha256":scene.clip, "sceneMetadataSha256":scene.meta,
            "rig":"saved-rig", "rigName":"Beacon", "key":0, "time":0.375,
            "nodes":[{"path":"","parent":-1,"position":[0.0,0.25,0.0],"localPosition":[0.0,0.25,0.0],"animated":false},
                     {"path":"LeftFoot","parent":0,"position":[0.0,0.0,0.0],"localPosition":[0.0,0.0,0.0],"animated":true}]
        });
        let pose = request.check(response.clone(), &scene).unwrap();
        assert_eq!(pose.nodes[1].path, "LeftFoot");
        assert_eq!(pose.nodes[1].local_position, [0.0, 0.0, 0.0]);

        let mut state = State::default();
        assert_eq!(state.joint_index(&pose), 1);
        state.joint = Some((pose.target.rig.clone(), String::new()));
        state.change_key();
        assert_eq!(state.joint_index(&pose), 0);
        state.joint = Some(("another rig".into(), String::new()));
        assert_eq!(state.joint_index(&pose), 1);
        let mut invalid = response.clone();
        invalid["nodes"][1]["localPosition"] = json!([0.0, 1000001.0, 0.0]);
        assert!(request.check(invalid, &scene).is_err());

        for (field, value) in [
            ("revision", json!(12)),
            ("assetRevision", json!(5)),
            ("rig", json!("different-rig")),
            ("time", json!(0.5)),
            ("sceneSha256", json!("different-scene")),
            ("sha256", json!("different-clip")),
        ] {
            let mut altered = response.clone();
            altered[field] = value;
            assert!(request.check(altered, &scene).is_err(), "{field}");
        }
        let mut altered = response.clone();
        altered["nodes"][1]["parent"] = json!(1);
        assert!(request.check(altered, &scene).is_err());

        let report = Arc::get_mut(&mut request.report).unwrap();
        report.path = "Assets/Walk.glb".into();
        report.dependency = Some("1".repeat(32));
        let mut imported = response;
        imported["path"] = json!(report.path);
        assert!(request.check(imported.clone(), &scene).is_err());
        imported["dependency"] = json!("2".repeat(32));
        assert!(request.check(imported.clone(), &scene).is_err());
        imported["dependency"] = json!("1".repeat(32));
        assert!(request.check(imported, &scene).is_ok());
    }
}
