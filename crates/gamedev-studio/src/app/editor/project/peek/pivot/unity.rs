//! A review is scoped to the exact Project selection, bytes and Editor epoch.
use super::*;
use anyhow::Context as _;
use studio_core::{editor_session::EditorSession, review::forge};

struct Reviewed {
    epoch: String,
    asset_revision: u64,
    old: Pivot,
    proposed: Pivot,
    metadata: String,
    token: Option<String>,
    applied: bool,
}

#[derive(Default)]
pub(in crate::app::editor::project::peek) struct UnityPivot {
    current: Option<Reviewed>,
    pending: Option<Arc<()>>,
    error: Option<String>,
}

impl UnityPivot {
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    fn reviewed(&self, editor: &Editor, target: Pivot) -> Option<&Reviewed> {
        self.current.as_ref().filter(|r| {
            editor.connected
                && editor.state["epoch"] == r.epoch
                && editor.state["assetRevision"] == r.asset_revision
                && r.proposed == target
        })
    }
}

#[derive(Clone)]
struct Request {
    root: PathBuf,
    path: PathBuf,
    guid: String,
    sha: String,
    epoch: String,
    selection: Weak<()>,
    key: Weak<()>,
    target: Pivot,
    image: [u32; 2],
}

fn pivot(raw: &Value) -> Option<Pivot> {
    let xy = raw.as_array()?;
    if xy.len() != 2 {
        return None;
    }
    let [x, y] = [xy[0].as_f64()?, xy[1].as_f64()?];
    ((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y)).then_some(Pivot(x as f32, y as f32))
}

fn hex(value: &Value, size: usize) -> Option<String> {
    value
        .as_str()
        .filter(|s| s.len() == size && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_owned)
}

impl Request {
    async fn run(self, approval: Option<(String, String)>) -> Result<Reviewed> {
        let file = self
            .path
            .to_str()
            .context("Project paths must be valid UTF-8")?
            .replace('\\', "/");
        let meta_path = PathBuf::from(format!("{file}.meta"));
        let same_image = || {
            forge::read_source(&self.root, &self.path)
                .is_ok_and(|bytes| forge::digest(&bytes) == self.sha)
        };
        ensure!(
            same_image(),
            "The selected image changed. Reopen the preview."
        );
        let metadata = forge::digest(&forge::read_source(&self.root, &meta_path)?);
        if let Some((_, expected)) = &approval {
            ensure!(
                &metadata == expected,
                "The importer changed. Review the pivot again."
            );
        }
        let peer = EditorSession::attach(&self.root).await?;
        ensure!(
            peer.epoch.as_deref() == Some(&self.epoch),
            "Unity reconnected. Review the pivot again."
        );
        ensure!(
            self.selection.strong_count() != 0 && self.key.strong_count() != 0,
            "Project selection changed."
        );
        let editing = approval.is_some();
        let args = json!({"action":"assetPivot", "stage":if editing {"apply"} else {"review"},
            "path":file,"guid":self.guid,"sha256":self.sha,"metadata":metadata,
            "pivot":[self.target.0,self.target.1],"token":approval.map(|(token,_)|token)});
        let v = peer.request("editor_objects", args).await?;
        let asset_revision = v["assetRevision"]
            .as_u64()
            .context("Unity did not report the importer revision.")?;
        let old = pivot(&v["pivot"]).context("Unity did not report the sprite pivot.")?;
        let updated_meta = hex(&v["metadata"], 64).context("Unity did not verify the importer.")?;
        ensure!(
            v["path"] == file
                && v["guid"] == self.guid
                && v["epoch"] == self.epoch
                && v["sha256"] == self.sha
                && v["width"] == self.image[0]
                && v["height"] == self.image[1]
                && same_image()
                && forge::digest(&forge::read_source(&self.root, &meta_path)?) == updated_meta,
            "The sprite receipt did not match the selected image."
        );
        let token = if editing {
            ensure!(
                v["applied"] == true
                    && (old.0 - self.target.0).abs() <= 0.00001
                    && (old.1 - self.target.1).abs() <= 0.00001,
                "Pivot unconfirmed. Inspect the sprite in Unity."
            );
            None
        } else {
            ensure!(
                pivot(&v["proposed"]) == Some(self.target) && metadata == updated_meta,
                "Unity reviewed a different pivot."
            );
            let token = hex(&v["token"], 32);
            ensure!(
                token.is_some()
                    || ((old.0 - self.target.0).abs() <= 0.00001
                        && (old.1 - self.target.1).abs() <= 0.00001),
                "Unity did not issue a pivot review."
            );
            token
        };
        Ok(Reviewed {
            epoch: self.epoch,
            asset_revision,
            old,
            proposed: self.target,
            metadata: updated_meta,
            token,
            applied: editing,
        })
    }
}

impl Peek {
    pub(super) fn imported_pivot(&self, editor: &Editor, target: Pivot) -> Option<Pivot> {
        self.unity_pivot.reviewed(editor, target).map(|r| r.old)
    }

    pub(super) fn unity_pivot_controls(
        &self,
        editor: &Editor,
        target: Pivot,
        cx: &mut Context<StudioApp>,
    ) -> Option<Div> {
        if !matches!(&self.preview, Some(Preview::Photo(_, _, _, Some(_)))) || self.guid.is_none() {
            return None;
        }
        let section = col().flex_none().gap_1();
        if self.unity_pivot.busy() {
            return Some(section.child(label("Waiting for Unity…")));
        }
        if !editor.connected || editor.state["assetSpritePivot"] != true {
            return Some(section.child(
                label("Unity pivot review unavailable · Copy or open in Unity").truncate(),
            ));
        }
        let ready = self.unity_pivot.reviewed(editor, target);
        let approval = ready.and_then(|r| r.token.clone());
        let selection = Arc::downgrade(&self.request);
        let name = if approval.is_some() {
            "Apply in Unity"
        } else {
            "Review Unity pivot"
        };
        let row = row()
            .flex_none()
            .justify_between()
            .items_center()
            .gap_2()
            .when_some(ready, |d, r| {
                d.child(
                    label(if r.applied {
                        format!("Applied · Unity X {:.3}  Y {:.3}", r.old.0, r.old.1)
                    } else {
                        format!("Unity X {:.3}  Y {:.3}", r.old.0, r.old.1)
                    })
                    .truncate(),
                )
            })
            .child(
                div()
                    .id("project-unity-pivot")
                    .text_xs()
                    .px_2()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_color(rgb(0x9bc1ff))
                    .hover(|d| d.bg(rgb(0x374767)))
                    .child(name)
                    .on_click(cx.listener(move |app, _, w, cx| {
                        if w.is_window_active() && app.editor_unobstructed() {
                            app.run_project_pivot(&selection, target, approval.as_deref(), cx);
                        }
                    })),
            );
        Some(
            section
                .child(row)
                .when_some(self.unity_pivot.error.clone(), |d, msg| {
                    d.child(label(msg).text_color(rgb(0xffce75)).truncate())
                }),
        )
    }
}

impl Editor {
    pub(in crate::app::editor) fn sprite_pivot_history(
        &self,
        window: Option<gpui::AnyWindowHandle>,
    ) -> bool {
        let owner = if self.detached(Group::Assets) {
            self.windows.panes[Group::Assets as usize]
                .as_ref()
                .map(|pane| pane.handle)
        } else {
            self.windows.main
        };
        owner.is_some()
            && window == owner
            && self.project_focused()
            && !self.busy
            && self.connected
            && self.state["playing"] == false
            && self.state["assetSpritePivot"] == true
            && self.project.form.is_none()
            && self.project.peek.as_ref().is_some_and(|peek| {
                !peek.unity_pivot.busy()
                    && peek.unity_pivot.current.as_ref().is_some_and(|r| {
                        r.applied
                            && self.state["epoch"] == r.epoch
                            && peek.pivot == Some(r.proposed)
                    })
            })
    }
}

impl StudioApp {
    fn run_project_pivot(
        &mut self,
        selection: &Weak<()>,
        target: Pivot,
        approval: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let e = &self.editor;
        if !e.connected
            || !e.modern
            || e.state["assetSpritePivot"] != true
            || e.state["playing"] != false
            || e.lower != Panel::Project
            || e.capture
            || e.project.form.is_some()
            || e.busy
            || e.drag.is_some()
            || e.mesh_snap.owns_input()
        {
            return;
        }
        let Some(root) = self.output_root() else {
            return;
        };
        let Some(epoch) = e.state["epoch"].as_str().map(str::to_owned) else {
            return;
        };
        let Some(p) =
            e.project.peek.as_ref().filter(|p| {
                p.current(selection) && p.pivot == Some(target) && !p.unity_pivot.busy()
            })
        else {
            return;
        };
        let (Some(guid), Some(Preview::Photo(_, width, height, Some(sha)))) = (&p.guid, &p.preview)
        else {
            return;
        };
        let accepted = if let Some(token) = approval {
            let Some(r) = p
                .unity_pivot
                .reviewed(e, target)
                .filter(|r| r.token.as_deref() == Some(token))
            else {
                return;
            };
            Some((token.to_owned(), r.metadata.clone()))
        } else {
            None
        };
        let key = Arc::new(());
        let request = Request {
            root: root.clone(),
            path: p.path.clone(),
            guid: guid.clone(),
            sha: sha.clone(),
            epoch: epoch.clone(),
            selection: selection.clone(),
            key: Arc::downgrade(&key),
            target,
            image: [*width, *height],
        };
        let studio = self.backend.studio().as_ref().map(Arc::downgrade);
        let editing = accepted.is_some();
        let pending = &mut self.editor.project.peek.as_mut().unwrap().unity_pivot;
        pending.current = None;
        pending.error = None;
        pending.pending = Some(key);
        let work = self.backend.rt.spawn(request.clone().run(accepted));
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |s, cx| {
                let owner = s.backend.studio();
                let attached = scene_dispatch::same_project(
                    &root,
                    s.editor.lab.as_deref(),
                    studio.as_ref(),
                    owner.as_ref().map(|x| (x.paths.root.as_path(), x)),
                ) && s.editor.state["epoch"] == epoch;
                let Some(p) = s.editor.project.peek.as_mut().filter(|p| {
                    p.current(&request.selection)
                        && p.unity_pivot
                            .pending
                            .as_ref()
                            .is_some_and(|active| request.key.ptr_eq(&Arc::downgrade(active)))
                }) else {
                    return;
                };
                p.unity_pivot.pending = None;
                if !attached || p.pivot != Some(target) {
                    return;
                }
                match result {
                    Ok(Ok(review)) => {
                        p.unity_pivot.current = Some(review);
                        if editing {
                            s.editor.message =
                                "Sprite pivot applied in Unity · Undo or Redo in the editor".into();
                        }
                    }
                    Ok(Err(error)) => {
                        p.unity_pivot.error = Some(error.to_string().chars().take(110).collect())
                    }
                    Err(_) => {
                        p.unity_pivot.error =
                            Some("Pivot result unavailable. Inspect the sprite in Unity.".into())
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
