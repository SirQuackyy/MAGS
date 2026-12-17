//! Hand off only a freshly matched, stage-zero Git LFS pointer. This path
//! does not start a cache check, transfer, checkout or network operation.
use super::*;
use studio_core::gitops::inspection::RepositoryStatus;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Handoff {
    #[default]
    Idle,
    Checking,
    Changed,
    Unlisted,
    Busy,
}

impl Browser {
    #[cfg(debug_assertions)]
    pub(in crate::app::editor) fn pointer_state(&self) -> Option<String> {
        self.peek.as_ref().map(|p| format!("{:?}", p.handoff))
    }
    pub(in crate::app::editor) fn has_pointer(&self) -> bool {
        matches!(
            self.peek.as_ref().and_then(|p| p.preview.as_ref()),
            Some(Preview::Pointer(_))
        )
    }
}

fn lookup(
    root: &Path,
    path: &Path,
    seen: &Stamp,
    pointer: &Pointer,
) -> std::result::Result<(RepositoryStatus, usize), Handoff> {
    if !path.starts_with("Assets")
        || Path::new(&pointer.path) != path
        || stamp(root, path).as_ref() != Some(seen)
        || seen.bytes > 4096
    {
        return Err(Handoff::Changed);
    }
    let status = inspection::inspect_workspace(root).ok_or(Handoff::Unlisted)?;
    let index = repository::pointer_index(&status, pointer).ok_or(Handoff::Unlisted)?;
    let file = outputs::project_path(root, path).map_err(|_| Handoff::Changed)?;
    let mut data = Vec::new();
    std::fs::File::open(file)
        .and_then(|f| f.take(4097).read_to_end(&mut data))
        .map_err(|_| Handoff::Changed)?;
    if data.len() as u64 != seen.bytes
        || inspection::lfs_pointer(&data) != Some((pointer.sha256.as_str(), pointer.bytes))
        || stamp(root, path).as_ref() != Some(seen)
    {
        return Err(Handoff::Changed);
    }
    Ok((status, index))
}

impl Peek {
    pub(super) fn pointer_body(
        &self,
        body: Div,
        pointer: &Pointer,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let token = Arc::downgrade(&self.request);
        let body = body.px_2().gap_1().text_xs().child(
            row().child("Git LFS").child(
                label(format!("SHA-256  {}…", &pointer.sha256[..10]))
                    .min_w_0()
                    .truncate(),
            ),
        );
        let hint = match self.handoff {
            Handoff::Idle => "Local cache unchecked",
            Handoff::Checking => return body.child(label("Matching the Git index…")),
            Handoff::Changed => "File changed. Refresh Project.",
            Handoff::Unlisted => "No exact match in the scanned Git index.",
            Handoff::Busy => "Workspace is busy. Try again.",
        };
        let button = div()
            .id("project-open-pointer")
            .rounded_sm()
            .py_1()
            .px_2()
            .cursor_pointer()
            .bg(rgb(0x2858c9))
            .hover(|d| d.bg(rgb(0x3b6ed8)))
            .tooltip(crate::app::perf::tip(format!(
                "{}  ·  {}  ·  No download",
                pointer.path,
                shortcuts::key(Command::OpenAsset)
            )))
            .child("Open in Workspace ↗")
            .on_click(cx.listener(move |s, _, w, cx| {
                if s.editor
                    .project
                    .peek
                    .as_ref()
                    .is_none_or(|p| !p.current(&token))
                {
                    return;
                }
                w.focus(&s.pane_focus(w), cx);
                s.open_project_pointer(cx);
            }));
        #[cfg(debug_assertions)]
        let button = if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("project-lfs") {
            let app = cx.entity().downgrade();
            button.relative().child(
                gpui::canvas(
                    |_, _, _| {},
                    move |bounds, _, _, cx| {
                        if let Some(entity) = app.upgrade() {
                            entity
                                .read(cx)
                                .editor
                                .lab_targets
                                .borrow_mut()
                                .insert("project-open-pointer", bounds);
                        }
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
        } else {
            button
        };
        body.child(label(hint).when(self.handoff != Handoff::Idle, |d| {
            d.text_color(rgb(0xffbe75))
        }))
        .child(button)
    }
}

impl StudioApp {
    pub(in crate::app::editor) fn open_project_pointer(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.output_root() else {
            return;
        };
        let tab = self.tab;
        let e = &mut self.editor;
        let visit = Arc::downgrade(&e.dock.asset_visit);
        if (tab != Tab::Home && (!e.tool_row_focused(tab) || !e.project_focused()))
            || e.drag.is_some()
            || e.link.as_ref().is_none_or(|link| link.root != root)
        {
            return;
        }
        let Some(peek) = &mut e.project.peek else {
            return;
        };
        let (Some(Preview::Pointer(pointer)), Some(seen)) = (&peek.preview, &peek.stamp) else {
            return;
        };
        if peek.handoff == Handoff::Checking {
            return;
        }
        if e.repo_pending || !e.repo_browser.begin_pointer_handoff() {
            peek.handoff = Handoff::Busy;
            cx.notify();
            return;
        }
        let (path, seen, target) = (peek.path.clone(), seen.clone(), pointer.clone());
        let selected = Arc::downgrade(&peek.request);
        let workspace = e.keys.clone();
        let panel = e.panel;
        peek.handoff = Handoff::Checking;
        e.repo_pending = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let here = root.clone();
            let wanted = target.clone();
            let found = cx
                .background_executor()
                .spawn(async move { lookup(&here, &path, &seen, &wanted) })
                .await;
            let _ = this.update(cx, |s, cx| {
                if !Arc::ptr_eq(&s.editor.keys, &workspace) {
                    return;
                }
                s.editor.repo_pending = false;
                cx.notify();
                if s.output_root().as_ref() != Some(&root) {
                    return;
                }
                let visible = s.tab == tab && (tab == Tab::Home || (s.editor_unobstructed()
                    && s.editor.tool_row_focused(tab)
                    && visit.ptr_eq(&Arc::downgrade(&s.editor.dock.asset_visit))));
                let e = &mut s.editor;
                let Some(peek) = e.project.peek.as_mut().filter(|p| p.current(&selected)) else {
                    return;
                };
                peek.handoff = Handoff::Idle;
                if !visible
                    || e.panel != panel
                    || e.drag.is_some()
                    || s.palette_open
                    || !e.repo_browser.ready_for_pointer()
                {
                    return;
                }
                let (status, index) = match found {
                    Err(failure) => {
                        peek.handoff = failure;
                        return;
                    }
                    Ok(value) => value,
                };
                e.repo_browser.point_to(target, index);
                e.repo_checked = Some(Instant::now());
                e.repo_browsed = true;
                e.branch = if status.detached {
                    "Detached HEAD".into()
                } else {
                    status.branch.clone().unwrap_or_else(|| "No branch".into())
                };
                e.repo = Some(status);
                s.workspace_ui.open_repository();
                s.editor_command(Command::Page(Tab::Workspace), cx);
            });
        })
        .detach();
    }
}

#[test]
fn handoff_rejects_a_preview_of_an_old_or_different_working_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let file = Path::new("Assets/Zeta/Lantern.glb");
    std::fs::create_dir_all(root.join(file.parent().unwrap())).unwrap();
    let entry = root.join(file);
    std::fs::write(
        &entry,
        format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 42\n",
            "a".repeat(64)
        ),
    )
    .unwrap();
    let seen = stamp(&root, file).unwrap();
    let Preview::Pointer(pointer) = read(&root, file, || true).unwrap() else {
        panic!("Expected a pointer");
    };
    assert_eq!(lookup(&root, file, &seen, &pointer), Err(Handoff::Unlisted));
    let different = Pointer {
        path: "Assets/Alpha/Lantern.glb".into(),
        ..pointer.clone()
    };
    assert_eq!(
        lookup(&root, file, &seen, &different),
        Err(Handoff::Changed)
    );
    std::fs::write(&entry, b"artist updated the asset").unwrap();
    assert_eq!(lookup(&root, file, &seen, &pointer), Err(Handoff::Changed));
    std::fs::remove_file(&entry).unwrap();
    assert_eq!(lookup(&root, file, &seen, &pointer), Err(Handoff::Changed));
}
