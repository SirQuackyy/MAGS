//! A reviewed move is owned by the attached Editor. A timeout only refreshes
//! the catalog. Never fall back to std::fs::rename, batch Unity or a retry.
use super::*;
use crate::widgets::{InputEvent, TextInput};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
#[cfg(debug_assertions)]
mod offline;
mod drag;
pub(super) use drag::AssetDrag;

pub(super) fn supported(p: &Path) -> bool {
    matches!(
        p.extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "prefab"
            | "mat"
            | "anim"
            | "controller"
            | "png"
            | "jpg"
            | "jpeg"
            | "tga"
            | "wav"
            | "ogg"
            | "mp3"
            | "fbx"
            | "glb"
    )
}

fn destination(from: &Path, raw: &str) -> Result<PathBuf> {
    let raw = raw.trim();
    let name = raw.strip_prefix("Assets/").unwrap_or(raw);
    ensure!(
        !name.is_empty()
            && name.len() < 760
            && !name
                .chars()
                .any(|c| c.is_control() || "\\:*?\"<>|".contains(c))
            && name.split('/').all(|p| !p.is_empty()
                && !p.starts_with('.')
                && !p.ends_with('.')
                && p == p.trim()),
        "Choose a path under Assets with an existing folder."
    );
    let dest = Path::new("Assets").join(name);
    ensure!(
        settings::allowed(&dest)
            && !dest
                .to_string_lossy()
                .eq_ignore_ascii_case(&from.to_string_lossy()),
        "Choose a different name or folder."
    );
    ensure!(
        supported(from) && from.extension() == dest.extension(),
        "Keep the original file extension."
    );
    Ok(dest)
}
fn wire(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}
fn source_hash(root: &Path, path: &Path) -> Result<String> {
    let file = std::fs::File::open(outputs::project_path(root, path)?)?;
    let mut buf = Vec::new();
    file.take(16 * 1024 * 1024 + 1).read_to_end(&mut buf)?;
    ensure!(
        buf.len() <= 16 * 1024 * 1024,
        "Use Unity for files larger than 16 MB."
    );
    ensure!(
        studio_core::gitops::inspection::lfs_pointer(&buf).is_none(),
        "Restore the Git LFS object first."
    );
    Ok(Sha256::digest(&buf)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}
fn metadata_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".meta");
    name.into()
}

// Older receipt-v2 bridges omit the returned importer. Always check the
// actual retained metadata against the original plan, even on those bridges.
fn verify_moved_asset(
    root: &Path,
    from: &Path,
    dest: &Path,
    id: &str,
    epoch: &str,
    importer: &str,
    done: &Value,
) -> Result<()> {
    ensure!(
        done["path"] == wire(dest) && done["guid"] == id && done["epoch"] == epoch,
        "Unverified move result."
    );
    for item in [from.to_owned(), metadata_path(from)] {
        ensure!(
            matches!(root.join(item).symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound),
            "Original asset or metadata still present. Inspect Unity."
        );
    }
    ensure!(
        settings::identity(root, dest).as_deref() == Some(id)
            && done["sha256"] == source_hash(root, dest)?
            && done.get("importer").is_none_or(|v| v == importer)
            && source_hash(root, &metadata_path(dest))? == importer,
        "The moved asset or importer changed. Verify in Unity."
    );
    Ok(())
}

async fn session(root: &Path, epoch: &str) -> Result<EditorSession> {
    let s = EditorSession::attach(root).await?;
    ensure!(
        s.epoch.as_deref() == Some(epoch),
        "Unity changed. Refresh Project."
    );
    Ok(s)
}
pub(super) async fn locate(
    root: PathBuf,
    epoch: String,
    ids: Vec<String>,
) -> Result<BTreeMap<String, PathBuf>> {
    let s = session(&root, &epoch).await?;
    let reply = s
        .request(
            "editor_objects",
            json!({"action":"assetLocate","guids":ids}),
        )
        .await?;
    ensure!(reply["epoch"] == epoch, "Unity changed");
    Ok(serde_json::from_value(reply["paths"].clone())?)
}

// A Project card can be replaced while a pointer is down. Use a new GPUI
// element ID for every form and review transition, and reject old callbacks
// even if the new selection has the same source path and proposed name.
#[derive(Clone, Copy, PartialEq, Eq)]
struct MoveControls(usize);

impl MoveControls {
    fn fresh() -> Self {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
        Self(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }

    fn accepts(self, current: Self, painted_review: bool, reviewed: bool, committing: bool) -> bool {
        self == current && !committing && painted_review == reviewed
    }
}

// Pin the attachment when the form opens. Recapturing the active Studio
// only at confirmation would accept a replacement at the same path.
#[derive(Clone)]
struct MoveOrigin {
    root: PathBuf,
    lab: Option<PathBuf>,
    owner: Option<std::sync::Weak<studio_core::engine::Studio>>,
    connection: async_channel::WeakSender<(Operation, Instant)>,
}

impl MoveOrigin {
    fn current(&self, studio: Option<Arc<studio_core::engine::Studio>>) -> bool {
        self.connection.upgrade().is_some_and(|s| !s.is_closed())
            && scene_dispatch::same_project(
                &self.root, self.lab.as_deref(), self.owner.as_ref(),
                studio.as_ref().map(|s| (s.paths.root.as_path(), s)),
            )
    }

    fn matches(&self, link: &Connection) -> bool {
        self.root == link.root && self.connection.upgrade().is_some_and(|s| s.same_channel(&link.send))
    }
}

pub(super) struct MoveForm {
    #[cfg(debug_assertions)]
    offline_hit: offline::Hit,
    origin: MoveOrigin,
    controls: MoveControls,
    window: gpui::AnyWindowHandle,
    source: PathBuf,
    epoch: String,
    guid: String,
    field: Entity<TextInput>,
    stamp: peek::Stamp,
    review: Option<Value>,
    notice: String,
    checking: bool,
    committing: bool,
}
impl MoveForm {
    // Return submits the field without changing focus. After the successful
    // reply the review replaces that field. Only hand its own focus back to
    // the pane, and never activate a window or steal focus from another control.
    fn restore_review_focus(&self, cx: &mut Context<StudioApp>) {
        let owner = cx.weak_entity();
        let window = self.window;
        let field = self.field.clone();
        let source = self.source.clone();
        let epoch = self.epoch.clone();
        let controls = self.controls;
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, w, cx| {
                let Some(owner) = owner.upgrade() else { return };
                let app = owner.read(cx);
                let e = &app.editor;
                if app.tab != Tab::Home
                    || !app.editor_unobstructed()
                    || !app.project_owns_window(w)
                    || !e.project_focused()
                    || e.project.multiple()
                    || e.project.selected() != Some(source.as_path())
                    || e.asset_epoch().as_ref() != Some(&epoch)
                    || !field.read(cx).focus_handle().is_focused(w)
                    || !e.project.form.as_ref().is_some_and(|form| {
                        form.window == window && form.field == field && form.source == source
                            && controls.accepts(form.controls, true, form.review.is_some(), form.committing)
                    })
                {
                    return;
                }
                let focus = app.pane_focus(w);
                w.focus(&focus, cx);
            });
        });
    }

    pub(super) fn render(
        &self,
        image: Option<Arc<RenderImage>>,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let source = wire(&self.source);
        let mut panel = col()
            .w(gpui::relative(0.57))
            .min_w(px(218.))
            .max_w(px(430.))
            .flex_none()
            .h_full()
            .px_2()
            .py_1()
            .gap_1()
            .bg(rgb(0x191e26))
            .overflow_hidden()
            .text_xs()
            .child(
                row()
                    .flex_none()
                    .justify_between()
                    .child(
                        div()
                            .text_color(rgb(0x9bc1ff))
                            .child(if self.review.is_some() {
                                "Review move"
                            } else {
                                "Move or rename"
                            }),
                    )
                    .child(
                        div()
                            .id("move-from")
                            .text_color(rgb(0xbfc7d1))
                            .min_w_0()
                            .truncate()
                            .ml_2()
                            .tooltip(crate::app::perf::tip(source.clone()))
                            .child(source),
                    ),
            );
        if let Some(reply) = &self.review {
            let path = reply["plan"]["destination"]
                .as_str()
                .unwrap_or("")
                .to_owned();
            panel = panel.child(
                div()
                    .id("move-destination")
                    .flex_none()
                    .px_1()
                    .py_1()
                    .bg(rgb(0x232f43))
                    .rounded_sm()
                    .truncate()
                    .tooltip(crate::app::perf::tip(path.clone()))
                    .child(format!("→ {path}")),
            );
        } else {
            panel = panel.child(self.field.clone());
        }
        let controls = self.controls;
        let ready = self.review.is_some();
        let pending = self.checking || self.committing;
        let note = if self.committing {
            "Moving in Unity…"
        } else if self.checking {
            "Checking in Unity…"
        } else if !self.notice.is_empty() {
            &self.notice
        } else if ready {
            "Unity keeps the asset GUID and references."
        } else {
            "Use an existing folder under Assets."
        };
        let details = col()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(
                div()
                    .id("move-message")
                    .truncate()
                    .text_color(rgb(if self.notice.is_empty() {
                        0xbbc8d9
                    } else {
                        WARN
                    }))
                    .tooltip(crate::app::perf::tip(note.to_owned()))
                    .child(note.to_owned()),
            )
            .child(div().text_color(rgb(0x8c9daf)).truncate().child(format!(
                "Unity GUID   {}…{}",
                &self.guid[..8],
                &self.guid[26..]
            )));
        panel
            .child(
                row()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .gap_2()
                    .when_some(image, |d, im| {
                        d.child(
                            img(im)
                                .size(px(46.))
                                .rounded_sm()
                                .object_fit(ObjectFit::Contain),
                        )
                    })
                    .child(details),
            )
            .child(
                row()
                    .flex_none()
                    .gap_2()
                    .justify_end()
                    .when(!self.committing, |d| {
                        d.child(
                            div()
                                .id(("move-cancel", controls.0))
                                .cursor_pointer()
                                .px_2()
                                .py_1()
                                .rounded_sm()
                                .hover(|d| d.bg(rgb(0x384255)))
                                .child("Cancel")
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    if !s.owns_move_controls(controls, ready, w) { return; }
                                    s.editor.project.form = None;
                                    w.focus(&s.pane_focus(w), cx);
                                    cx.notify();
                                })),
                        )
                    })
                    .when(!pending && ready, |d| {
                        d.child(
                            div()
                                .id(("move-edit", controls.0))
                                .cursor_pointer()
                                .px_2()
                                .py_1()
                                .child("Edit")
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    if !s.owns_move_controls(controls, ready, w) { return; }
                                    if let Some(f) = s.editor.project.form.as_mut() {
                                        f.controls = MoveControls::fresh();
                                        f.review = None;
                                        w.focus(&f.field.read(cx).focus_handle(), cx);
                                    }
                                    cx.notify();
                                })),
                        )
                    })
                    .when(!pending, |d| {
                        let next = div()
                                .id(("move-next", controls.0))
                                .cursor_pointer()
                                .px_2()
                                .py_1()
                                .rounded_sm()
                                .bg(rgb(0x2958c5))
                                .hover(|d| d.bg(rgb(0x366bea)))
                                .child(if ready { "Move in Unity" } else { "Review" })
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    if !s.owns_move_controls(controls, ready, w) { return; }
                                    w.focus(&s.pane_focus(w), cx);
                                    s.editor.panel = Panel::Project;
                                    s.review_asset_move(ready, cx);
                                }));
                        #[cfg(debug_assertions)]
                        let next = self.measure_offline_move(next);
                        d.child(next)
                    }),
            )
    }
}

impl Editor {
    pub(in crate::app::editor) fn asset_epoch(&self) -> Option<String> {
        (self.connected
            && self.state["assetMoves"] == true
            && self.state["assetReceipt"] == 2
            && self.state["playing"] == false)
            .then(|| self.state["epoch"].as_str().map(str::to_owned))
            .flatten()
    }
    // Consume Escape while a move is in flight, but do not imply that an
    // already submitted operation was cancelled or discard its receipt.
    pub(in crate::app::editor) fn dismiss_project_move(&mut self, window: gpui::AnyWindowHandle) -> bool {
        let Some(form) = self.project.form.as_ref() else { return false };
        if form.window == window && !form.committing && !self.project.multiple()
            && self.project.selected() == Some(form.source.as_path())
        {
            self.project.form = None;
        }
        true
    }

    pub(in crate::app::editor) fn can_rename_asset(&self) -> bool {
        self.project_focused() && self.project_move_available() && self.asset_epoch().is_some()
            && self.project.form.is_none() && self.project.peek.as_ref().is_some_and(|p|p.can_rename())
    }
    pub(in crate::app::editor) fn project_move_available(&self) -> bool {
        self.dock.asset_row.is_none()
            && !self.project.multiple()
            && self.project.moving.is_none()
            && self.project.refreshing.is_none()
            && self.drag.is_none()
            && !self.busy
    }
    pub(in crate::app::editor) fn observe_project_assets(&mut self, cx: &mut Context<StudioApp>) {
        let Some(rev) = self.state["assetRevision"].as_u64() else {
            return;
        };
        if self.project.refreshing.is_some()
            || self.project.moving.is_some()
            || self.project.form.is_some()
            || self.busy
            || self.drag.is_some()
        {
            return;
        }
        let Some(epoch) = self.asset_epoch() else {
            return;
        };
        let stamp = (epoch, rev);
        if self.project.last_revision.as_ref() != Some(&stamp) {
            let refresh =
                self.project.last_revision.is_some() || !self.project.settings.unity.is_empty();
            self.project.last_revision = Some(stamp);
            if refresh {
                self.refresh_project(cx);
            }
        }
    }
}

impl StudioApp {
    fn owns_move_controls(&self, controls: MoveControls, reviewed: bool, w: &Window) -> bool {
        let e = &self.editor;
        w.is_window_active()
            && self.tab == Tab::Home
            && e.lower == Panel::Project
            && !e.capture
            && self.editor_unobstructed()
            && self.project_owns_window(w)
            && !e.project.multiple()
            && e.project.form.as_ref().is_some_and(|f| {
                f.window == w.window_handle()
                    && controls.accepts(f.controls, reviewed, f.review.is_some(), f.committing)
                    && e.project.selected() == Some(f.source.as_path())
            })
    }

    pub(in crate::app::editor) fn start_asset_move(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.open_asset_move(None, w, cx);
    }
    fn open_asset_move(&mut self, target: Option<PathBuf>, w: &mut Window, cx: &mut Context<Self>) {
        let e = &mut self.editor;
        if !e.project_move_available() || e.project.form.is_some() {
            return;
        }
        let Some(epoch) = e.asset_epoch() else { return };
        let Some(link) = &e.link else { return };
        let origin = MoveOrigin {
            root: link.root.clone(),
            lab: e.lab.clone(),
            owner: self.backend.studio().map(|s| Arc::downgrade(&s)),
            connection: link.send.downgrade(),
        };
        if !origin.current(self.backend.studio()) { return; }
        let Some(p) = e.project.peek.as_ref() else {
            return;
        };
        let (Some(guid), Some(stamp)) = (p.guid.clone(), p.stamp.clone()) else {
            return;
        };
        let source = p.path.clone();
        if !p.can_rename() {
            return;
        }
        let field = cx.new(|cx| {
            let mut f = TextInput::new(cx, "Folder/Name.ext", false);
            let proposed = target.as_deref().unwrap_or(&source);
            f.text = wire(proposed.strip_prefix("Assets").unwrap_or(proposed));
            if let Some(stem)=source.file_stem().and_then(|v|v.to_str()) {
                f.select_file_stem(stem);
            }
            f
        });
        let handle = w.window_handle();
        cx.subscribe(&field, move |s, field, event: &InputEvent, cx| {
            if !s
                .editor
                .project
                .form
                .as_ref()
                .is_some_and(|f| f.field == field && !f.committing && f.review.is_none())
            {
                return;
            }
            match event {
                InputEvent::Cancel => {
                    s.editor.project.form = None;
                    let owner = cx.weak_entity();
                    let previous = field.read(cx).focus_handle();
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |_, w, cx| {
                            if previous.is_focused(w) {
                                if let Some(s) = owner.upgrade() {
                                    w.focus(&s.read(cx).pane_focus(w), cx);
                                }
                            }
                        });
                    });
                }
                InputEvent::Submit(_) => s.review_asset_move(false, cx),
                _ => return,
            }
            cx.notify();
        })
        .detach();
        w.focus(&field.read(cx).focus_handle(), cx);
        e.project.suspend(cx);
        e.panel = Panel::Project;
        e.project.form = Some(MoveForm {
            #[cfg(debug_assertions)]
            offline_hit: Default::default(),
            origin,
            controls: MoveControls::fresh(),
            window: handle,
            source,
            epoch,
            guid,
            field,
            stamp,
            review: None,
            notice: String::new(),
            checking: false,
            committing: false,
        });
        cx.notify();
    }
    fn review_asset_move(&mut self, apply: bool, cx: &mut Context<Self>) {
        if !self.editor_unobstructed() || self.editor.capture { return; }
        let e = &mut self.editor;
        if !e.project_move_available() || self.tab != Tab::Home || e.lower != Panel::Project {
            return;
        }
        let Some(link) = &e.link else { return };
        let root = link.root.clone();
        let Some(epoch) = e.asset_epoch() else {
            e.message = "Reconnect Unity to move assets".into();
            cx.notify();
            return;
        };
        let Some(form) = e.project.form.as_mut() else {
            return;
        };
        if form.checking || form.committing || apply != form.review.is_some() || epoch != form.epoch
            || !e.project.peek.as_ref().is_some_and(|p| p.path == form.source
                && p.guid.as_ref() == Some(&form.guid) && p.stamp.as_ref() == Some(&form.stamp))
        {
            return;
        }
        if !form.origin.matches(link) || !form.origin.current(self.backend.studio()) {
            form.notice = "Project connection changed. Cancel this review and reopen it.".into();
            cx.notify();
            return;
        }
        let text = form.field.read(cx).text.clone();
        let to = match destination(&form.source, &text) {
            Ok(p) => p,
            Err(error) => {
                form.notice = error.to_string();
                cx.notify();
                return;
            }
        };
        let id = form.guid.clone();
        let from = form.source.clone();
        let stamp = form.stamp.clone();
        let field = form.field.clone();
        let plan = form.review.clone();
        form.controls = MoveControls::fresh();
        form.checking = !apply;
        form.committing = apply;
        form.notice.clear();
        let guard = Arc::new(());
        if apply {
            e.project.moving = Some(guard.clone());
        }
        let dest = to.clone();
        let expected = epoch.clone();
        let origin = form.origin.clone();
        let worker = origin.clone();
        let backend = Arc::downgrade(&self.backend);
        let task = self.backend.rt.spawn(async move {
            let current = || backend.upgrade().is_some_and(|b| worker.current(b.studio()));
            ensure!(current(), "Project changed. Reconnect before moving.");
            let s=session(&root,&epoch).await?;
            let from=from.as_path();
            ensure!(peek::stamp(&root,from).as_ref()==Some(&stamp) && settings::identity(&root,from).as_ref()==Some(&id),"Asset changed. Refresh Project.");
            let sha = source_hash(&root,from)?;
            let importer = source_hash(&root,&metadata_path(from))?;
            let result=if let Some(mut confirmed)=plan {
                let r=&confirmed["plan"];
                ensure!(r["source"]==wire(from) && r["destination"]==wire(&dest) && r["guid"]==id
                    && r["epoch"]==epoch && r["sha256"]==sha && r["importer"]==importer,
                    "Review changed. Inspect the asset and importer in Unity.");
                confirmed["action"]=json!("assetMove");
                ensure!(current(), "Project changed. Reconnect before moving.");
                let done=s.request("editor_objects",confirmed).await?;
                ensure!(current(), "Move unconfirmed. Check the original project.");
                verify_moved_asset(&root,from,&dest,&id,&epoch,&importer,&done)?;
                done
            } else {
                ensure!(current(), "Project changed. Reconnect before reviewing.");
                let reply=s.request("editor_objects",json!({"action":"assetPlan","source":wire(from),"destination":wire(&dest),"guid":id,"sha256":sha})).await?;
                let r=&reply["plan"];
                ensure!(r["epoch"]==epoch && r["guid"]==id && r["source"]==wire(from) && r["destination"]==wire(&dest) && r["sha256"]==sha && r["importer"]==importer && reply["token"].as_str().is_some_and(|v|!v.is_empty()),"Unity returned different move details.");
                reply
            };
            Ok::<_,anyhow::Error>(result)
        });
        cx.notify();
        cx.spawn(async move |app, cx| {
            let outcome = task
                .await
                .unwrap_or_else(|_| Err(anyhow::anyhow!("Unable to reach Unity.")));
            let _ = app.update(cx, |s, cx| {
                let e = &mut s.editor;
                let same = e.asset_epoch().as_ref() == Some(&expected)
                    && e.link.as_ref().is_some_and(|l| origin.matches(l))
                    && origin.current(s.backend.studio());
                if apply {
                    if !e
                        .project
                        .moving
                        .as_ref()
                        .is_some_and(|t| Arc::ptr_eq(t, &guard))
                    {
                        return;
                    }
                    e.project.moving = None;
                    let original = e.project.form.as_ref().is_some_and(|f| f.field == field);
                    if original {
                        e.project.form = None;
                    }
                    if outcome.is_ok() && same {
                        e.message = format!("Moved to {}", wire(&to));
                        if original && e.lower == Panel::Project && s.tab == Tab::Home {
                            e.search.clear();
                            e.project.folder = to.parent().map(Path::to_owned);
                            e.project.reveal = Some(to);
                        }
                    } else {
                        // A refresh must not replace the uncertain outcome with
                        // "no longer in this view" or select a new asset that
                        // has already reused the old pathname.
                        if original {
                            e.project.close_preview(cx);
                        }
                        e.message =
                            "Move unconfirmed. Check the asset in Unity before trying again."
                                .into();
                    }
                    e.refresh_project(cx);
                } else {
                    let Some(f) = e.project.form.as_mut().filter(|f| f.field == field) else {
                        return;
                    };
                    f.checking = false;
                    f.controls = MoveControls::fresh();
                    if !same || f.field.read(cx).text != text {
                        f.notice = "Details changed. Review again.".into();
                    } else {
                        match outcome {
                            Ok(plan) => {
                                f.review = Some(plan);
                                f.restore_review_focus(cx);
                            }
                            Err(err) => f.notice = err.to_string(),
                        }
                    }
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
    fn move_form_refuses_a_new_connection_at_the_same_root() {
        let root = PathBuf::from("fixture");
        let (send, rx) = async_channel::bounded(1);
        let origin = MoveOrigin {
            root: root.clone(), lab: Some(root.clone()), owner: None,
            connection: send.downgrade(),
        };
        let mut session = Connection {
            root, send,
            updates: async_channel::bounded(1).1,
            frames: async_channel::bounded(1).1,
            game: async_channel::bounded(1).1,
        };
        assert!(origin.current(None) && origin.matches(&session));
        let original = std::mem::replace(&mut session.send, async_channel::bounded(1).0);
        assert!(!origin.matches(&session));
        drop(rx);
        assert!(!origin.current(None));
        drop(original);
        assert!(!origin.current(None));
    }

    #[test]
    fn move_controls_cannot_confirm_a_repainted_form_or_replacement_review() {
        let editing = MoveControls::fresh();
        let checking = MoveControls::fresh();
        let review = MoveControls::fresh();
        let replacement = MoveControls::fresh();
        assert!(editing.accepts(editing, false, false, false));
        assert!(review.accepts(review, true, true, false));
        assert!(!editing.accepts(checking, false, false, false));
        assert!(!editing.accepts(review, false, true, false));
        assert!(!review.accepts(review, false, true, false));
        assert!(!review.accepts(replacement, true, true, false));
        assert!(!review.accepts(review, true, true, true));
    }

    #[test]
    fn move_receipt_checks_retained_importer_and_vacated_source_even_on_an_older_bridge() {
        use std::fs;
        let lab = tempfile::tempdir().unwrap();
        let root = lab.path();
        fs::write(root.join(".mags-disposable"), b"").unwrap();
        fs::create_dir(root.join("Assets")).unwrap();
        let from = Path::new("Assets/Amber.png");
        let dest = Path::new("Assets/Glow.png");
        let guid = "0123456789abcdef0123456789abcdef";
        let metadata = format!("guid: {guid}\nopaque importer fixture A\n");
        fs::write(root.join(dest), b"disposable preview bytes").unwrap();
        fs::write(root.join(metadata_path(dest)), &metadata).unwrap();
        let digest = source_hash(root, &metadata_path(dest)).unwrap();
        let mut done = json!({"path":wire(dest),"epoch":"test","guid":guid,
            "sha256":source_hash(root, dest).unwrap()});
        let verify = |receipt: &Value| verify_moved_asset(root, from, dest, guid, "test", &digest, receipt);
        assert!(verify(&done).is_ok());
        done["importer"] = json!("different");
        assert!(verify(&done).is_err());
        done["importer"] = json!(digest);
        assert!(verify(&done).is_ok());
        fs::write(root.join(metadata_path(dest)), metadata.replace("fixture A", "fixture B")).unwrap();
        assert_eq!(settings::identity(root, dest).as_deref(), Some(guid));
        assert!(verify(&done).is_err());
        done.as_object_mut().unwrap().remove("importer");
        assert!(verify(&done).is_err());
        fs::write(root.join(metadata_path(dest)), &metadata).unwrap();
        assert!(verify(&done).is_ok());
        fs::write(root.join(metadata_path(from)), &metadata).unwrap();
        assert!(verify(&done).is_err());
    }

    #[test]
    fn move_input_requires_an_existing_asset_type_below_assets() {
        let f = Path::new("Assets/Amber.mat");
        for p in [
            "",
            "../a.mat",
            "Assets/../a.mat",
            "./a.mat",
            "Assets/Amber.mat",
            "amber.mat",
            "Assets/.cache/a.mat",
            "a.meta",
            "a.prefab",
            "/x.mat",
            "X:\\a.mat",
            "x//a.mat",
            "x /a.mat",
        ] {
            assert!(destination(f, p).is_err(), "{p}");
        }
        for p in ["Assets/Lighting/Pier Glow.mat", "Lighting/Pier Glow.mat"] {
            assert_eq!(
                destination(f, p).unwrap(),
                Path::new("Assets/Lighting/Pier Glow.mat")
            );
        }
    }
}

#[cfg(debug_assertions)]
impl StudioApp {
    // Only the marked, explicitly opted-in Pier fixture accepts this replay.
    pub(in crate::app::editor) fn check_asset_move(&mut self, cx: &mut Context<Self>) {
        use gpui::{
            AppContext, EntityInputHandler, Keystroke, MouseDownEvent, MouseMoveEvent,
            MouseUpEvent, PlatformInput,
        };
        if self.backend.studio().is_some()
            || self.editor.lab.as_ref().is_none_or(|root| {
                !root.join(".mags-disposable").is_file()
                    || !root.join("Library/allow-pier-move-check").is_file()
                    || !root.join("Assets/North Pier.unity").is_file()
            })
        {
            return;
        }
        self._tasks.push(cx.spawn(async move |this,cx|{
            let reopen=std::env::var_os("MAGS_CHECK_FAVORITES").is_some();
            let keys=std::env::var_os("MAGS_MOVE_KEYS").is_some();
            let steps:&[(&str,f32,f32)]=if reopen{
                &[("favorites",648.,537.),("select",280.,588.),("external",0.,0.),("finish",0.,0.)]
            }else if keys{
                &[("select",280.,588.),("pin",611.,563.),("start",0.,0.),("cancel",0.,0.),
                  ("again",0.,0.),("type",0.,0.),("review",0.,0.),("review-escape",0.,0.),
                  ("reselect",0.,0.),("retype",0.,0.),("recheck",0.,0.),("commit",807.,695.),
                  ("moved",0.,0.),("finish",0.,0.)]
            }else{
                &[("select",280.,588.),("pin",611.,563.),("start",802.,563.),("cancel",0.,0.),
                  ("again",802.,563.),("type",0.,0.),("review",0.,0.),("commit",807.,695.),
                  ("moved",0.,0.),("finish",0.,0.)]
            };
            for &(step,x,y) in steps {
                let delay=if step==steps[0].0 {3400} else if matches!(step,"moved"|"finish"|"pin"|"external"|"review-escape"|"commit"){2300}else{1100};
                cx.background_executor().timer(Duration::from_millis(delay)).await;
                let Ok((Some(handle),pane,field,hit,ok))=this.update(cx,|s,cx|{
                    let e=&s.editor;
                    let b=&e.project;
                    let selected=b.selected().map(wire).unwrap_or_default();
                    let preview=b.peek.as_ref().map(|p|p.sample(cx).0).unwrap_or("none");
                    let form=b.form.as_ref();
                    let ready=form.is_some_and(|f|f.review.is_some());
                    let info=json!({"step":step,"path":selected,"preview":preview,"pins":b.settings.count(),"shown":e.lower_matches().len(),"favorites":b.favorites_only,"verified":b.settings.verified.keys().map(|p|wire(p)).collect::<Vec<_>>(),"form":form.is_some(),"ready":ready,"connected":e.connected,"notice":form.map(|f|f.notice.clone()),"dirty":e.state["dirty"],"message":e.message});
                    println!("MAGS_MOVE {}",info);
                    let safe=e.asset_epoch().is_some() && e.state["dirty"]==false && (!matches!(step,"pin"|"start"|"cancel"|"again"|"type"|"review"|"review-escape"|"reselect"|"retype"|"recheck"|"commit") || selected=="Assets/Amber.mat")
                        && (step!="reselect" || form.is_none())
                        && (!matches!(step,"review-escape"|"commit") || form.is_some_and(|f| f.review.as_ref().is_some_and(|r|r["plan"]["destination"]=="Assets/Lighting/Pier Glow.mat")));
                    let hit = if step=="select" && !reopen {
                        e.asset_replay_point("Assets/Amber.mat")
                    } else {None};
                    (e.windows.main, s.focus.clone(),form.map(|f|f.field.clone()),hit,safe)
                }) else{return};
                if step=="finish" || !ok {cx.update(|app|app.quit());return;}
                let _=cx.update_window(handle,|_,w,cx|{
                    if keys && !reopen {
                        let pane_focus=pane.is_focused(w);
                        let editing=field.as_ref().is_some_and(|f|f.read(cx).focus_handle().is_focused(w));
                        println!("MAGS_MOVE_FOCUS {}",json!({"step":step,"pane":pane_focus,"editing":editing}));
                        // An unresolved keyboard check must never reach the commit button.
                        if matches!(step,"review-escape"|"reselect"|"commit") && (!pane_focus || editing) {
                            return;
                        }
                    }
                    if matches!(step,"start"|"reselect") && keys {
                        w.dispatch_keystroke(Keystroke::parse("f2").unwrap(),cx);
                    }else if step=="again" && keys {
                        w.dispatch_keystroke(Keystroke::parse("enter").unwrap(),cx);
                    }else if matches!(step,"type"|"retype") {
                        if let Some(f)=field.filter(|f|f.read(cx).focus_handle().is_focused(w)){
                            f.update(cx,|f,cx|{
                                if keys {
                                    f.replace_text_in_range(None,"Lighting/Pier Glow",w,cx);
                                } else {
                                    f.replace_text_in_range(Some(0..f.text.encode_utf16().count()),"Lighting/Pier Glow.mat",w,cx);
                                }
                            });
                        }
                    }else if matches!(step,"cancel"|"review"|"review-escape"|"recheck"){
                        w.dispatch_keystroke(Keystroke::parse(if matches!(step,"cancel"|"review-escape"){"escape"}else{"enter"}).unwrap(),cx);
                    }else if x>0.{
                        let position=hit.unwrap_or_else(||point(px(x),px(y)));
                        w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent{position,pressed_button:None,modifiers:Default::default()}),cx);
                        w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent{button:MouseButton::Left,position,click_count:1,first_mouse:false,modifiers:Default::default()}),cx);
                        w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent{button:MouseButton::Left,position,click_count:1,modifiers:Default::default()}),cx);
                    }
                });
            }
        }));
    }
}
