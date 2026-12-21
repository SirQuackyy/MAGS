use super::*;
use anyhow::Context as _;
use serde::Deserialize;

pub(super) mod imported;
mod pose;

const COMMAND: &str = "animation_clip_read";
const BYTE_LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Default)]
pub(super) struct State {
    pending: bool,
    report: Option<Arc<Report>>,
    selected: Option<usize>,
    error: Option<String>,
    pose: pose::State,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    epoch: String,
    asset_revision: u64,
    path: String,
    guid: String,
    local_id: String,
    dependency: Option<String>,
    sha256: String,
    metadata_sha256: String,
    duration: f64,
    frame_rate: f64,
    curves: u32,
    keys: Vec<Key>,
}

#[derive(Deserialize)]
struct Key {
    time: f64,
    count: u32,
}

struct Request {
    path: String,
    guid: String,
    epoch: String,
    asset_revision: u64,
}

impl Request {
    fn check(
        &self,
        value: Value,
        hashes: &Fingerprints,
        dependency: Option<&str>,
    ) -> Result<Report> {
        let report: Report =
            serde_json::from_value(value).context("Incomplete Unity clip response.")?;
        ensure!(
            report.epoch == self.epoch
                && report.asset_revision == self.asset_revision
                && report.dependency.as_deref() == dependency
                && report.path == self.path
                && report.guid == self.guid
                && report.local_id.parse::<i64>().is_ok_and(|id| id != 0)
                && report.sha256 == hashes.clip
                && report.metadata_sha256 == hashes.meta,
            "Unity or the saved clip changed. Refresh Project and read the keys again."
        );
        ensure!(
            (0.0..=86400.0).contains(&report.duration)
                && report.frame_rate > 0.0
                && report.frame_rate <= 1000.0
                && report.curves <= 512
                && report.keys.len() <= 512
                && report.keys.iter().all(|key| {
                    (0.0..=report.duration + 0.0001).contains(&key.time)
                        && (1..=report.curves).contains(&key.count)
                })
                && report
                    .keys
                    .windows(2)
                    .all(|keys| keys[0].time < keys[1].time)
                && report.keys.iter().map(|key| key.count).sum::<u32>() <= 32768,
            "Invalid Unity key timing response."
        );
        Ok(report)
    }
}

#[derive(PartialEq)]
struct Fingerprints {
    clip: String,
    meta: String,
}

fn fingerprints(root: &Path, source: &Path) -> Result<Fingerprints> {
    let digest = |relative: &Path| -> Result<String> {
        let mut bytes = Vec::new();
        std::fs::File::open(outputs::project_path(root, relative)?)?
            .take(BYTE_LIMIT + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= BYTE_LIMIT,
            "Inspect clips larger than 16 MiB in Unity."
        );
        ensure!(
            inspection::lfs_pointer(&bytes).is_none(),
            "Restore the Git LFS file before reading the clip."
        );
        Ok(studio_core::review::forge::digest(&bytes))
    };
    let mut meta = source.as_os_str().to_owned();
    meta.push(".meta");
    Ok(Fingerprints {
        clip: digest(source)?,
        meta: digest(Path::new(&meta))?,
    })
}

fn capability(editor: &Editor) -> bool {
    editor.connected && editor.state["animationClipKeys"] == true
}

impl Report {
    fn current(&self, editor: &Editor) -> bool {
        let supported = if self.dependency.is_some() {
            editor.connected && editor.state["animationSourceClipKeys"] == true
        } else {
            capability(editor)
        };
        supported
            && editor.state["playing"] == false
            && editor.state["epoch"] == self.epoch
            && editor.state["assetRevision"] == self.asset_revision
    }
}

impl Peek {
    fn animation_clip(&self) -> bool {
        self.guid.is_some()
            && self
                .path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("anim"))
            && !matches!(self.preview, None | Some(Preview::Pointer(_)))
    }

    pub(super) fn animation_key_tool(
        &self,
        editor: &Editor,
        cx: &mut Context<StudioApp>,
    ) -> Option<gpui::Stateful<Div>> {
        if !self.animation_clip()
            || !capability(editor)
            || editor.state["playing"] != false
            || self.animation_keys.pending
        {
            return None;
        }
        self.tool_link(
            editor,
            "project-read-animation-keys",
            if self.animation_keys.report.is_some() {
                "Refresh Unity keys"
            } else {
                "Read Unity keys"
            },
            "Read key times from the attached Editor without evaluating a rig or changing the clip",
            cx,
            |app, root, source, _, cx| app.read_project_animation(root, source, cx),
        )
    }

    pub(super) fn animation_key_body(
        &self,
        editor: &Editor,
        cx: &mut Context<StudioApp>,
    ) -> Option<Div> {
        if !self.animation_clip() {
            return None;
        }
        let status = if self.animation_keys.pending {
            Some("Reading keys in Unity…")
        } else if !editor.connected {
            Some("Attach Unity to inspect key timing.")
        } else if !capability(editor) {
            Some("Update AgentBridge to inspect key timing here.")
        } else if editor.state["playing"] != false {
            Some("Stop Play Mode to inspect key timing.")
        } else if let Some(error) = self.animation_keys.error.as_deref() {
            Some(error)
        } else if self
            .animation_keys
            .report
            .as_ref()
            .is_some_and(|report| !report.current(editor))
        {
            Some("Unity assets changed. Refresh Unity keys.")
        } else {
            None
        };
        if let Some(message) = status {
            return Some(div().flex_none().px_1().text_xs().child(message.to_owned()));
        }
        let report = self.animation_keys.report.as_ref()?;
        let selected = self
            .animation_keys
            .selected
            .and_then(|index| report.keys.get(index));
        let marker = selected.map_or_else(
            || "Select a key time to inspect it.".to_owned(),
            |key| {
                format!(
                    "{:.6} s · frame {:.2} · {} keys",
                    key.time,
                    key.time * report.frame_rate,
                    key.count
                )
            },
        );
        let token = Arc::downgrade(&self.request);
        Some(
            col().flex_1().child(
                col()
                    .id("project-animation-keys")
                    .overflow_y_scroll()
                    .flex_1()
                    .min_h_0()
                    .text_xs()
                    .child(label(format!(
                        "Unity keys · {:.3} s · {:.2} fps · {} curves",
                        report.duration, report.frame_rate, report.curves,
                    )))
                    .child(label(format!("Saved clip SHA {}…", &report.sha256[..12])))
                    .child(label(if report.keys.is_empty() {
                        "No curve keys".into()
                    } else {
                        marker
                    }))
                    .children(self.animation_key_navigation(report, cx))
                    .children(
                        self.animation_keys
                            .selected
                            .and_then(|index| self.animation_pose(editor, report, index, cx)),
                    )
                    .children(report.keys.iter().enumerate().map(|(index, key)| {
                        let token = token.clone();
                        let report = Arc::downgrade(report);
                        div()
                            .id(("project-animation-key", index))
                            .px_1()
                            .h(px(22.))
                            .flex_none()
                            .cursor_pointer()
                            .tab_index(0)
                            .hover(|d| d.bg(rgb(0x27416b)))
                            .focus(|d| d.bg(rgb(0x27416b)))
                            .when(self.animation_keys.selected == Some(index), |d| {
                                d.bg(rgb(0x294775))
                            })
                            .child(format!("{:.6} s   ·   {} keys", key.time, key.count))
                            .on_click(cx.listener(move |app, _, window, cx| {
                                if !window.is_window_active() || !app.editor_unobstructed() {
                                    return;
                                }
                                app.select_project_animation_key(&token, &report, index, cx);
                            }))
                    })),
            ),
        )
    }
    fn animation_key_navigation(
        &self,
        report: &Arc<Report>,
        cx: &mut Context<StudioApp>,
    ) -> Option<Div> {
        let current = self.animation_keys.selected?;
        let button = |id, text, index, cx: &mut Context<StudioApp>| {
            let button = div()
                .id(id)
                .flex_none()
                .px_1()
                .h(px(22.))
                .rounded_sm()
                .child(text);
            let Some(index) = index else {
                return button.text_color(rgb(0x8994a3));
            };
            let token = Arc::downgrade(&self.request);
            let report = Arc::downgrade(report);
            button
                .tab_index(0)
                .cursor_pointer()
                .hover(|d| d.bg(rgb(0x27416b)))
                .focus(|d| d.bg(rgb(0x27416b)))
                .on_click(cx.listener(move |app, _, window, cx| {
                    if window.is_window_active() && app.editor_unobstructed() {
                        app.select_project_animation_key(&token, &report, index, cx);
                    }
                }))
        };
        Some(
            row()
                .flex_none()
                .gap_1()
                .items_center()
                .child(button(
                    "previous-unity-key",
                    "Previous key",
                    current.checked_sub(1),
                    cx,
                ))
                .child(label(format!("{} / {}", current + 1, report.keys.len())))
                .child(button(
                    "next-unity-key",
                    "Next key",
                    (current + 1 < report.keys.len()).then_some(current + 1),
                    cx,
                )),
        )
    }
}

impl StudioApp {
    fn select_project_animation_key(
        &mut self,
        token: &std::sync::Weak<()>,
        report: &std::sync::Weak<Report>,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(report) = report
            .upgrade()
            .filter(|report| index < report.keys.len() && report.current(&self.editor))
        else {
            return;
        };
        let Some(peek) = self.editor.project.peek.as_mut().filter(|peek| {
            peek.current(token)
                && peek
                    .animation_keys
                    .report
                    .as_ref()
                    .is_some_and(|active| Arc::ptr_eq(active, &report))
        }) else {
            return;
        };
        if peek.animation_keys.selected != Some(index) {
            peek.animation_keys.pose.change_key();
            peek.animation_keys.selected = Some(index);
            cx.notify();
        }
    }

    fn read_project_animation(&mut self, root: &Path, source: &Path, cx: &mut Context<Self>) {
        let Some(scope) = outputs::OutputScope::capture(self) else {
            return;
        };
        if !capability(&self.editor) || self.editor.state["playing"] != false {
            return;
        }
        let (Some(epoch), Some(asset_revision), Some(path)) = (
            self.editor.state["epoch"].as_str(),
            self.editor.state["assetRevision"].as_u64(),
            source.to_str(),
        ) else {
            return;
        };
        let Some(peek) = self.editor.project.peek.as_mut().filter(|peek| {
            peek.animation_clip() && !peek.animation_keys.pending && peek.path == source
        }) else {
            return;
        };
        let request = Request {
            path: path.replace('\\', "/"),
            guid: peek.guid.clone().expect("checked animation clip GUID"),
            epoch: epoch.to_owned(),
            asset_revision,
        };
        let token = Arc::downgrade(&peek.request);
        peek.animation_keys = State {
            pending: true,
            ..Default::default()
        };
        let root = root.to_owned();
        let source = source.to_owned();
        let (read_root, read_source) = (root.clone(), source.clone());
        let read_token = token.clone();
        let task = self.backend.rt.spawn(async move {
            let editor = EditorSession::attach(&read_root).await?;
            ensure!(
                editor.epoch.as_deref() == Some(request.epoch.as_str())
                    && editor.supports(COMMAND)
                    && !editor.validate()?.is_playing,
                "Unity changed. Reconnect and read the clip again."
            );
            let before = fingerprints(&read_root, &read_source)?;
            ensure!(read_token.strong_count() != 0, "Selection changed");
            let value = editor
                .request(COMMAND, json!({"path":request.path,"guid":request.guid}))
                .await?;
            ensure!(
                !editor.validate()?.is_playing && before == fingerprints(&read_root, &read_source)?,
                "The clip changed during inspection. Refresh Project and read again."
            );
            request.check(value, &before, None)
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task
                .await
                .context("Unity clip inspection was interrupted.")
                .and_then(|result| result);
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
                    Ok(report) if current && report.current(&app.editor) => Ok(Arc::new(report)),
                    _ if !current => Err(
                        "Project selection changed. Refresh Project and read the keys again."
                            .into(),
                    ),
                    Ok(_) => Err("Unity assets changed. Read the keys again.".into()),
                    Err(error) => Err(error.to_string()),
                };
                if let Some(peek) = app
                    .editor
                    .project
                    .peek
                    .as_mut()
                    .filter(|peek| peek.current(&token))
                {
                    peek.animation_keys = match result {
                        Ok(report) => State {
                            report: Some(report),
                            ..Default::default()
                        },
                        Err(message) => State {
                            error: Some(message),
                            ..Default::default()
                        },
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
    fn only_exact_saved_animation_key_reports_are_accepted() {
        let request = Request {
            path: "Assets/Lantern.anim".into(),
            guid: "guide".into(),
            epoch: "session".into(),
            asset_revision: 9,
        };
        let hashes = Fingerprints {
            clip: "a".repeat(64),
            meta: "b".repeat(64),
        };
        let value = json!({
            "epoch": request.epoch, "assetRevision":9, "path":request.path,"guid":request.guid,"localId":"7400000",
            "sha256":hashes.clip,"metadataSha256":hashes.meta,"duration":1.0,"frameRate":60.0,
            "curves":2,"keys":[{"time":0.0,"count":2},{"time":0.375,"count":1},{"time":1.0,"count":2}],
        });
        assert_eq!(
            request.check(value.clone(), &hashes, None).unwrap().keys[1].time,
            0.375
        );
        for (field, wrong) in [
            ("epoch", json!("other-editor")),
            ("assetRevision", json!(10)),
            ("path", json!("Assets/Other/Lantern.anim")),
            ("localId", json!("0")),
            ("sha256", json!("c".repeat(64))),
            ("metadataSha256", json!("c".repeat(64))),
            ("frameRate", json!(-1.0)),
            (
                "keys",
                json!([{"time":1.0,"count":1},{"time":0.0,"count":1}]),
            ),
            (
                "keys",
                json!([{"time":0.0,"count":1},{"time":0.0,"count":1}]),
            ),
            ("keys", json!([{"time":1.01,"count":1}])),
            ("keys", json!([{"time":0.0,"count":3}])),
        ] {
            let mut invalid = value.clone();
            invalid[field] = wrong;
            assert!(request.check(invalid, &hashes, None).is_err(), "{field}");
        }
    }
}
