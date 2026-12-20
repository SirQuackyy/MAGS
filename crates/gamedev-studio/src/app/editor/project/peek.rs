//! Selection in Project is read-only. Decoders that reopen a path get a
//! private copy. Neither a thumbnail nor a local preview is a review receipt.
use super::super::shell::col;
use super::clip::Clip;
use super::*;
use crate::app::levelgen::{is_saved_level, route_button, LevelMap, SAVED_LEVEL_PREVIEW_LIMIT};
use crate::preview::AssetPreview;
use sha2::{Digest, Sha256};
use std::io::Write;
use std::sync::Weak;
use studio_core::blueprint::AssetKind;
use studio_core::gitops::inspection::{self, Pointer};
mod pointer;
mod pivot;
mod motion;
mod anim_keys;
#[cfg(debug_assertions)]
mod shader_replay;

#[derive(PartialEq, Eq, Clone, Debug)]
pub(in crate::app::editor) struct Stamp {
    bytes: u64,
    modified: SystemTime,
    #[cfg(unix)]
    change: (u64, i64, i64),
}
pub(in crate::app::editor) fn stamp(root: &Path, rel: &Path) -> Option<Stamp> {
    let path = outputs::project_path(root, rel).ok()?;
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    Some(Stamp {
        bytes: meta.len(),
        modified: meta.modified().ok()?,
        #[cfg(unix)]
        change: (meta.ino(), meta.ctime(), meta.ctime_nsec()),
    })
}

enum Preview {
    Photo(Arc<RenderImage>, u32, u32, Option<String>),
    Unity(Arc<RenderImage>, String),
    Clip(Clip),
    Excerpt(String),
    Level { map: Arc<LevelMap>, seed: u64, show_route: bool },
    Media(Arc<tempfile::NamedTempFile>, AssetKind, String),
    Pointer(Pointer),
    Note(String),
}
fn read(root: &Path, rel: &Path, active: impl Fn() -> bool) -> Result<Preview> {
    ensure!(rel.starts_with("Assets"), "Outside Assets");
    let path = outputs::project_path(root, rel)?;
    let mut f = std::fs::File::open(path)?;
    let size = f.metadata()?.len();
    if size <= 4096 {
        use std::io::Seek;
        let mut head = Vec::new();
        (&mut f).take(4097).read_to_end(&mut head)?;
        ensure!(head.len() as u64 == size, "Asset changed");
        if let Some((sha256, bytes)) = inspection::lfs_pointer(&head) {
            let Some(relative) = rel.to_str() else {
                return Ok(Preview::Note(
                    "Git LFS pointer · Check this path directly in Git.".into(),
                ));
            };
            #[cfg(windows)]
            let relative = relative.replace('\\', "/");
            return Ok(Preview::Pointer(Pointer {
                path: relative.to_owned(),
                sha256: sha256.to_owned(),
                bytes,
            }));
        }
        f.rewind()?;
    }
    let ext = rel
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let kind = outputs::category(rel);
    if (ext == "gif" || (cfg!(target_os = "macos") && matches!(ext.as_str(), "mov" | "mp4")))
        && size <= 32 * 1024 * 1024
    {
        return Ok(Preview::Clip(Clip::load(root, rel, active)?));
    }
    if is_saved_level(rel) {
        if size > SAVED_LEVEL_PREVIEW_LIMIT {
            return Ok(Preview::Note("Saved level exceeds the 1 MiB preview limit.".into()));
        }
        let mut data = Vec::new();
        f.take(size + 1).read_to_end(&mut data)?;
        ensure!(data.len() as u64 == size && active(), "Asset changed");
        return Ok(match LevelMap::saved(&data) {
            Ok((map, seed)) => Preview::Level { map: Arc::new(map), seed, show_route: false },
            Err(_) => Preview::Note("Saved level could not be read. Check the layout format, grid size and heights.".into()),
        });
    }
    match kind {
        "Image" if size <= 32 * 1024 * 1024 => {
            let mut data = Vec::new();
            f.take(size + 1).read_to_end(&mut data)?;
            ensure!(data.len() as u64 == size && active(), "Asset changed");
            let sha = (ext == "png").then(|| studio_core::review::forge::digest(&data));
            let mut reader =
                image::ImageReader::new(std::io::Cursor::new(data)).with_guessed_format()?;
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(8192);
            limits.max_image_height = Some(8192);
            limits.max_alloc = Some(96 * 1024 * 1024);
            reader.limits(limits);
            let src = reader.decode()?;
            let mut thumb = src.thumbnail(768, 512).into_rgba8();
            for p in thumb.pixels_mut() {
                p.0.swap(0, 2);
            }
            Ok(Preview::Photo(
                Arc::new(RenderImage::new(vec![image::Frame::new(thumb)])),
                src.width(),
                src.height(),
                sha,
            ))
        }
        "Text" => {
            let mut bytes = Vec::new();
            f.take(8192).read_to_end(&mut bytes)?;
            let text = String::from_utf8_lossy(&bytes);
            Ok(Preview::Excerpt(
                text.lines()
                    .take(40)
                    .map(|l| l.chars().take(160).collect::<String>())
                    .collect::<Vec<_>>()
                    .join("\n"),
            ))
        }
        "Audio" | "3D" if (kind == "Audio" || ext == "glb") && size <= 32 * 1024 * 1024 => {
            let mut tmp = tempfile::Builder::new()
                .prefix("mags-project-")
                .suffix(&format!(".{ext}"))
                .tempfile()?;
            let mut buf = [0; 65536];
            let mut count = 0;
            let mut sha = Sha256::new();
            loop {
                ensure!(active(), "Selection changed");
                let n = f.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                count += n as u64;
                ensure!(count <= size, "Asset changed");
                sha.update(&buf[..n]);
                tmp.write_all(&buf[..n])?;
            }
            tmp.flush()?;
            ensure!(count == size, "Asset changed");
            let k = if ext == "glb" {
                outputs::embedded_glb(tmp.path())?;
                AssetKind::Model
            } else {
                AssetKind::Audio
            };
            Ok(Preview::Media(
                Arc::new(tmp),
                k,
                sha.finalize().iter().map(|b| format!("{b:02x}")).collect(),
            ))
        }
        _ => Ok(Preview::Note(
            match kind {
                "Video" if size > 32 * 1024 * 1024 => "Over 32 MiB. Open Review for details.",
                "Video" => "Dock playback unavailable for this format on this platform.",
                "Unity" if ext == "anim" => "Unity animation clip · Select Read Unity keys to inspect timing.",
                "Unity" => "Open Review for Unity asset details.",
                "3D" if ext != "glb" => "Open Review to inspect the model with its linked files.",
                _ => "Above the dock preview limit. Open Review for details.",
            }
            .into(),
        )),
    }
}

pub(super) struct Peek {
    pub(super) path: PathBuf,
    pub(super) request: Arc<()>,
    level_route_focus: Option<gpui::FocusHandle>,
    preview: Option<Preview>,
    shader: Option<outputs::shader::Status>,
    show_shader: bool,
    pivot: Option<pivot::Pivot>,
    unity_pivot: pivot::UnityPivot,
    handoff: pointer::Handoff,
    viewer: Option<Entity<AssetPreview>>,
    motion: motion::State,
    animation_keys: anim_keys::State,
    imported_clips: anim_keys::imported::State,
    // Only the selected Project asset owns these drafts. Never keep a
    // renderer, decoded sheet or scratch directory alive for a note.
    motion_notes: outputs::MotionNotes,
    pub(super) stamp: Option<Stamp>,
    pub(super) guid: Option<String>,
}

impl Peek {
    pub(super) fn can_rename(&self) -> bool {
        self.guid.is_some() && self.stamp.is_some() && organize::supported(&self.path)
            && !matches!(self.preview, None | Some(Preview::Pointer(_)))
    }
    pub(super) fn retire(self, cx: &mut Context<StudioApp>) {
        if let Some(viewer) = self.viewer {
            viewer.update(cx, |v, cx| v.clear(cx));
        }
        match self.preview {
            Some(Preview::Photo(image, ..) | Preview::Unity(image, _)) => {
                cx.defer(move |cx| cx.drop_image(image, None))
            }
            Some(Preview::Clip(clip)) => clip.retire(cx),
            _ => (),
        }
    }
    pub(super) fn picture(&self) -> Option<Arc<RenderImage>> {
        match &self.preview {
            Some(Preview::Unity(im, _) | Preview::Photo(im, ..)) => Some(im.clone()),
            _ => None,
        }
    }
    pub(super) fn loaded(&self) -> bool {
        self.preview.is_some()
    }
    // The dock already checked for linked resources and hashed a private
    // snapshot. The catalog must not synchronously reopen the selected file.
    pub(super) fn audit_source(&self) -> std::result::Result<(&str, Weak<()>), &'static str> {
        if !self
            .path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("glb"))
        {
            return Err("Select a static GLB in Project to audit it locally.");
        }
        let Some(preview) = &self.preview else {
            return Err("Reading the selected GLB in Project…");
        };
        let Some(stamp) = &self.stamp else {
            return Err("This GLB changed or moved. Refresh Project and select it again.");
        };
        match preview {
            Preview::Pointer(_) => {
                Err("Restore this GLB from Git LFS in Workspace, then select it again.")
            }
            _ if stamp.bytes > studio_core::review::forge::LIMIT => {
                Err("Select a GLB of up to 32 MiB.")
            }
            Preview::Media(_, AssetKind::Model, sha) => Ok((sha, Arc::downgrade(&self.request))),
            _ => Err("Preview unavailable. Select a self-contained GLB with embedded resources."),
        }
    }
    pub(super) fn model(&self, sha: &str) -> Option<&Entity<AssetPreview>> {
        match &self.preview {
            Some(Preview::Media(_, AssetKind::Model, digest)) if digest == sha => {
                self.viewer.as_ref()
            }
            _ => None,
        }
    }
    pub(super) fn audio(&self) -> Option<&Entity<AssetPreview>> {
        if matches!(self.preview, Some(Preview::Media(_, AssetKind::Audio, _))) {
            self.viewer.as_ref()
        } else {
            None
        }
    }
    pub(super) fn has_transport(&self) -> bool {
        self.audio().is_some() || matches!(&self.preview,Some(Preview::Clip(c)) if c.playable())
    }
    pub(super) fn clip(&mut self) -> Option<&mut Clip> {
        match &mut self.preview {
            Some(Preview::Clip(clip)) => Some(clip),
            _ => None,
        }
    }
    pub(super) fn toggle(&mut self, cx: &mut Context<StudioApp>) {
        if let Some(v) = self.audio() {
            v.update(cx, |player, cx| player.toggle_playback(cx));
        } else if let Some(clip) = self.clip() {
            clip.toggle(Instant::now());
            cx.notify();
        }
    }
    pub(super) fn suspend(&mut self, cx: &mut Context<StudioApp>) {
        if let Some(clip) = self.clip() {
            clip.pause();
        }
        if let Some(viewer) = &self.viewer {
            viewer.update(cx, |v, cx| v.suspend(cx));
        }
    }
    pub(super) fn current(&self, token: &Weak<()>) -> bool {
        token.ptr_eq(&Arc::downgrade(&self.request))
    }
    fn shader_tool(&self, editor: &Editor, check_source: bool, cx: &mut Context<StudioApp>) -> Option<gpui::Stateful<Div>> {
        let suffix = self.path.extension()?.to_str()?;
        if !["mat", "shader"].iter().any(|kind| suffix.eq_ignore_ascii_case(kind))
            || self.preview.is_none()
            || matches!(self.preview, Some(Preview::Pointer(_)))
        {
            return None;
        }
        if check_source && !suffix.eq_ignore_ascii_case("shader") {
            return None;
        }
        let (id, title, target, tip) = if check_source {
            ("project-open-shader-check", "Open Shader Check ↗", "shader_check", "Inspect shader source and platform budgets in Materials")
        } else {
            ("project-open-shader-preview", "Open Shader Preview ↗", "shader_preview", "Open Materials with this Project selection available as input")
        };
        self.tool_link(editor, id, title, tip, cx, move |app, _, _, _, cx| {
            app.editor_command(Command::Locate(Tab::Materials, target), cx);
        })
    }

    fn upscale_tool(&self, editor: &Editor, cx: &mut Context<StudioApp>) -> Option<gpui::Stateful<Div>> {
        if !matches!(self.preview, Some(Preview::Photo(..)))
            || !self.path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
        {
            return None;
        }
        self.tool_link(
            editor,
            "project-open-texture-upscale",
            "Add to Texture Upscale ↗",
            "Add this PNG to Materials and compare a private preview before staging",
            cx,
            |app, root, source, window, cx| {
                app.open_upscale_input(root, source, window, cx);
            },
        )
    }

    fn store_key_art_tool(&self, editor: &Editor, cx: &mut Context<StudioApp>) -> Option<gpui::Stateful<Div>> {
        let extension = self.path.extension()?.to_str()?;
        if !matches!(self.preview, Some(Preview::Photo(..)))
            || !["png", "jpg", "jpeg"].iter().any(|kind| extension.eq_ignore_ascii_case(kind))
        {
            return None;
        }
        self.tool_link(editor, "project-open-store-key-art", "Use as Store key art ↗",
            "Open Store kit with this image. Preview the crops before exporting.", cx,
            |app, root, source, window, cx| app.open_store_kit_key_art(root, source, window, cx))
    }

    fn tool_link(
        &self,
        editor: &Editor,
        id: &'static str,
        title: &'static str,
        tip: &'static str,
        cx: &mut Context<StudioApp>,
        activate: impl Fn(&mut StudioApp, &Path, &Path, &mut Window, &mut Context<StudioApp>) + 'static,
    ) -> Option<gpui::Stateful<Div>> {
        let (path, request) = editor.project.tool_selection()?;
        if path != self.path || !self.current(&request) {
            return None;
        }
        let root = editor.link.as_ref()?.root.clone();
        let path = self.path.clone();
        let button = div()
            .id(id)
            .px_1()
            .h(px(22.))
            .flex_none()
            .text_xs()
            .truncate()
            .cursor_pointer()
            .text_color(rgb(0x9bc1ff))
            .hover(|d| d.bg(rgb(0x27416b)))
            .tab_index(0)
            .focus(|d| d.bg(rgb(0x27416b)))
            .child(title)
            .tooltip(crate::app::perf::tip(tip))
            .on_click(cx.listener(move |app, _, w, cx| {
                if w.is_window_active()
                    && app.editor_visible()
                    && app.editor_unobstructed()
                    && app.editor.link.as_ref().is_some_and(|link| link.root == root)
                    && app.editor.project.current_tool_selection(&root, &request) == Some(path.as_path())
                {
                    activate(app, &root, &path, w, cx);
                }
            }));
        Some(routes::measure_tool(id, true, button, cx))
    }

    fn toggle_level_route(app: &mut StudioApp, request: &Weak<()>, w: &Window, cx: &mut Context<StudioApp>) {
        if !app.editor_unobstructed() || !w.is_window_active() || cx.active_window() != Some(w.window_handle()) {
            return;
        }
        if let Some(Preview::Level { show_route, .. }) = app.editor.project.peek.as_mut()
            .filter(|peek| peek.current(request)).and_then(|peek| peek.preview.as_mut())
        {
            *show_route = !*show_route;
            cx.notify();
        }
    }

    pub(super) fn render(&self, pinned: bool, can_move: bool, editor: &Editor, cx: &mut Context<StudioApp>) -> Div {
        let filename = self
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let tip = self.path.to_string_lossy().into_owned();
        let path = self.path.clone();
        let pin = path.clone();
        let is_pointer = matches!(self.preview, Some(Preview::Pointer(_)));
        let mut note = self
            .stamp
            .as_ref()
            .map(|s| super::byte_label(s.bytes))
            .unwrap_or_default();
        let mut body = col().flex_1().justify_center().bg(rgb(0x16191e)).p_1();
        match &self.preview {
            Some(Preview::Unity(im, caption)) => {
                note = caption
                    .trim_start_matches("Unity thumbnail   ·   ")
                    .replace("Universal Render Pipeline/", "URP / ");
                body = body.child(img(im.clone()).size_full().object_fit(ObjectFit::Contain));
            }
            Some(Preview::Photo(im, width, height, _)) => {
                if let Some(pivot) = self.pivot {
                    note = "Draft · click image".into();
                    body = body.child(self.pivot_body(im.clone(), [*width,*height], pivot, editor, cx));
                } else {
                    note = format!("{width} × {height}   ·   {note}");
                    body = body.child(img(im.clone()).size_full().object_fit(ObjectFit::Contain));
                }
            }
            Some(Preview::Clip(clip)) => {
                note = clip.caption();
                body = clip.render(body, &self.request, cx);
            }
            Some(Preview::Level { map, seed, show_route }) => {
                let (width, height) = map.dimensions();
                note = format!("Saved level · {width} × {height} · seed {seed}");
                let details = if let Some((steps, focus)) = map.route_steps().zip(self.level_route_focus.as_ref()) {
                    let request = Arc::downgrade(&self.request);
                    row().flex_wrap().gap_1()
                        .child(route_button("project-level-route", *show_route, focus,
                            move |app, w, cx| Self::toggle_level_route(app, &request, w, cx), cx))
                        .child(label(format!("Spawn → goal · {steps} steps")))
                } else {
                    row().child(label("No reachable spawn-to-goal route."))
                };
                body = body.justify_start().child(div().id("project-level-map").flex_1().min_h_0()
                    .overflow_y_scroll().text_xs().child(details).child(map.clone().view(*show_route, 110.)));
            }
            Some(Preview::Excerpt(text)) => {
                note = format!("Excerpt   ·   {note}");
                body = body.child(
                    div()
                        .id("project-excerpt")
                        .overflow_y_scroll()
                        .size_full()
                        .text_xs()
                        .child(text.clone()),
                );
            }
            Some(Preview::Media(_, kind, _)) => {
                if *kind == AssetKind::Model {
                    note = "Drag to orbit   ·   Scroll to zoom".into();
                }
                if let Some(v) = &self.viewer {
                    body = body.child(v.clone());
                }
            }
            Some(Preview::Pointer(target)) => {
                let folder = target
                    .path
                    .rsplit_once('/')
                    .map_or("", |(folder, _)| folder);
                note = format!("{}   ·   {folder}", super::byte_label(target.bytes));
                body = self.pointer_body(body, target, cx);
            }
            Some(Preview::Note(t)) => body = body.child(label(t.clone()).px_1().text_xs()),
            None => body = body.items_center().child(label("Loading preview…")),
        }
        if let Some(keys) = self.animation_key_body(editor, cx) {
            body = col().flex_1().min_h_0().overflow_hidden().bg(rgb(0x16191e)).p_1().child(keys);
        }
        if let Some(clips) = self.imported_clip_body(editor, cx) {
            body = col()
                .flex_1()
                .min_h_0()
                .child(
                    col()
                        .id("project-imported-animation-preview")
                        .size_full()
                        .overflow_y_scroll()
                        .gap_1()
                        .child(clips)
                        .child(body.min_h(px(106.))),
                );
        }
        let shader = self.shader.as_ref().filter(|report| report.current(editor.connected, &editor.state));
        let preview = if let Some(report) = shader.filter(|_| self.show_shader) {
            let preview = body.size_full().min_w_0().min_h_0().overflow_hidden();
            let messages = div().id("project-shader-messages").size_full().overflow_y_scroll()
                .p_1().child(report.panel(false));
            #[cfg(debug_assertions)]
            let preview = shader_replay::measured("project-shader-preview", preview, cx);
            #[cfg(debug_assertions)]
            let messages = shader_replay::measured("project-shader-messages", messages, cx);
            row().flex_1().min_h_0().min_w_0().items_stretch()
                .child(div().flex_1().min_h_0().min_w_0().overflow_hidden().child(preview.size_full()))
                .child(div().w(gpui::relative(0.65)).h_full().flex_none().min_w_0().overflow_hidden()
                    .border_l_1().border_color(rgb(0x30343c)).child(messages.size_full()))
        } else {
            body.min_h_0()
        };
        col()
            .w(gpui::relative(0.42))
            .min_w(px(170.))
            .max_w(px(372.))
            .flex_none()
            .h_full()
            .border_l_1()
            .border_color(rgb(0x101216))
            .child(
                row()
                    .flex_none()
                    .h(px(25.))
                    .px_1()
                    .child(
                        div()
                            .id("asset-pin")
                            .cursor_pointer()
                            .px_1()
                            .tooltip(crate::app::perf::tip(if pinned {
                                "Remove from favorites"
                            } else {
                                "Add to favorites"
                            }))
                            .text_color(rgb(if pinned { 0xf4c669 } else { 0xb6c3d7 }))
                            .hover(|d| d.bg(rgb(0x3a4961)))
                            .child(if pinned { "★" } else { "☆" })
                            .on_click(cx.listener(move |s, _, _, cx| s.editor.pin_asset(&pin, cx))),
                    )
                    .child(
                        div()
                            .id("asset-title")
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .tooltip(crate::app::perf::tip(tip))
                            .child(filename),
                    )
                    .when(
                        can_move && self.can_rename(),
                        |d| {
                            d.child(
                                div()
                                    .id("move-asset")
                                    .px_1()
                                    .flex_none()
                                    .text_xs()
                                    .cursor_pointer()
                                    .rounded_sm()
                                    .hover(|d| d.bg(rgb(0x374767)))
                                    .text_color(rgb(0x9bc1ff))
                                    .tooltip(crate::app::perf::tip(format!("Move or rename through Unity · {}", super::super::shortcuts::key(super::super::shortcuts::Command::Rename))))
                                    .child("Move…")
                                    .on_click(cx.listener(|s, _, w, cx| s.start_asset_move(w, cx))),
                            )
                        },
                    )
                    .child(
                        div()
                            .id("asset-close")
                            .cursor_pointer()
                            .px_1()
                            .hover(|d| d.bg(rgb(0x3a4961)))
                            .child("×")
                            .on_click(
                                cx.listener(|s, _, _, cx| s.editor.project.close_preview(cx)),
                            ),
                    ),
            )
            .when_some(shader, |d, report| {
                let (title, tint) = report.summary();
                let token = Arc::downgrade(&self.request);
                let status = div().id("project-shader-status").flex_none().cursor_pointer()
                    .px_1().h(px(22.)).text_xs().text_color(rgb(tint))
                    .hover(|d| d.bg(rgb(0x27416b)))
                    .child(if self.show_shader { format!("{title} ▾") } else { format!("{title} ›") })
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if !s.editor_unobstructed() || !w.is_window_active() {
                            return;
                        }
                        if let Some(p) = s.editor.project.peek.as_mut().filter(|p| p.current(&token)) {
                            p.show_shader = !p.show_shader;
                            cx.notify();
                        }
                    }));
                #[cfg(debug_assertions)]
                let status = shader_replay::measured("project-shader-status", status, cx);
                d.child(status)
            })
            .children(self.shader_tool(editor, false, cx))
            .children(self.shader_tool(editor, true, cx))
            .children(self.upscale_tool(editor, cx))
            .children(self.store_key_art_tool(editor, cx))
            .children(self.motion_tool(editor, cx))
            .children(self.animation_key_tool(editor, cx))
            .children(self.imported_clip_tool(editor, cx))
            .children(self.motion.status().map(|status| label(status).px_1().text_xs()))
            .child(preview)
            .child(
                row()
                    .flex_none()
                    .px_1()
                    .h(px(24.))
                    .child(label(note).flex_1().min_w_0().truncate().text_xs())
                    .when(self.pivot.is_none() && matches!(self.preview, Some(Preview::Photo(..))), |d| {
                        d.child(self.pivot_start(cx))
                    })
                    .when(self.pivot.is_none() && !is_pointer && variants::supported(&self.path), |d| {
                        let src = self.path.clone();
                        d.child(
                            div()
                                .id("forge-variants")
                                .px_1()
                                .cursor_pointer()
                                .text_color(rgb(0x9bc1ff))
                                .child("Variants")
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if s.editor.project.selected() == Some(&src) {
                                        s.open_variants(src.clone(), cx);
                                    }
                                })),
                        )
                    })
                    .when(!is_pointer, |d| {
                        d.child(
                            div()
                                .id("asset-review")
                                .cursor_pointer()
                                .px_1()
                                .rounded_sm()
                                .bg(rgb(0x294b87))
                                .hover(|d| d.bg(rgb(0x345fc1)))
                                .child("Review ↗")
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if s.editor.project.selected() == Some(&path) {
                                        s.editor.search.to_review = true;
                                        s.show_outputs(Some(path.clone()), cx);
                                    }
                                })),
                        )
                    }),
            )
    }
    #[cfg(debug_assertions)]
    pub(super) fn sample(&self, cx: &gpui::App) -> (&'static str, f32, f32) {
        if let Some(v) = &self.viewer {
            return v.read(cx).review_sample();
        }
        match &self.preview {
            Some(Preview::Unity(_, _)) => ("unity", 0., 0.),
            Some(Preview::Photo(_, w, h, _)) => ("image", *w as f32, *h as f32),
            Some(Preview::Clip(clip)) => clip.sample(),
            Some(Preview::Level { map, .. }) => {
                let (w, h) = map.dimensions();
                ("level", w as f32, h as f32)
            }
            Some(Preview::Excerpt(_)) => ("text", 0., 0.),
            Some(Preview::Pointer(_)) => ("lfs", 0., 0.),
            Some(Preview::Note(_)) => ("note", 0., 0.),
            _ => ("loading", 0., 0.),
        }
    }
}

impl Editor {
    pub(in crate::app::editor) fn inspect_asset(
        &mut self,
        path: PathBuf,
        cx: &mut Context<StudioApp>,
    ) {
        let Some(root) = self.link.as_ref().map(|l| l.root.clone()) else {
            return;
        };
        self.project.close_preview(cx);
        let thumb = if self.connected
            && self.state["assetThumbnails"] == true
            && self.state["playing"] == false
            && path
                .extension()
                .and_then(|v| v.to_str())
                .is_some_and(|v| matches!(v, "mat" | "prefab" | "anim" | "asset" | "controller"))
        {
            self.state["epoch"]
                .as_str()
                .map(|epoch| (root.clone(), epoch.to_owned(), path.clone()))
        } else {
            None
        };
        let request = Arc::new(());
        let token = Arc::downgrade(&request);
        self.project.peek = Some(Peek {
            path: path.clone(),
            request,
            level_route_focus: None,
            preview: None,
            shader: None,
            show_shader: false,
            pivot: None,
            unity_pivot: Default::default(),
            handoff: Default::default(),
            viewer: None,
            motion: Default::default(),
            animation_keys: Default::default(),
            imported_clips: Default::default(),
            motion_notes: Default::default(),
            stamp: None,
            guid: None,
        });
        cx.notify();
        cx.spawn(async move |app, cx| {
            let stop = token.clone();
            let (preview, stamp_value, guid) = cx
                .background_executor()
                .spawn(async move {
                    let before = stamp(&root, &path);
                    let preview = read(&root, &path, || stop.strong_count() != 0);
                    let after = stamp(&root, &path);
                    if before != after || after.is_none() {
                        return (
                            Preview::Note(
                                "File moved or changed. Refresh Project to locate it.".into(),
                            ),
                            None,
                            None,
                        );
                    }
                    let guid = settings::identity(&root, &path);
                    (
                        preview.unwrap_or_else(|_| {
                            Preview::Note(
                                "Dock preview unavailable. Open Review for details.".into(),
                            )
                        }),
                        after,
                        guid,
                    )
                })
                .await;
            let thumb = thumb.zip(guid.clone()).filter(|_| {
                token.strong_count() != 0
                    && stamp_value.is_some()
                    && !matches!(preview, Preview::Pointer(_))
            });
            let _ = app.update(cx, |s, cx| {
                let Some(p) = s.editor.project.peek.as_mut().filter(|p| p.current(&token)) else {
                    return;
                };
                if let Preview::Media(file, kind, _) = &preview {
                    let viewer = cx.new(|_| AssetPreview::project_preview());
                    viewer.update(cx, |v, cx| {
                        v.load(file.path().to_owned(), *kind, vec![], Value::Null, cx)
                    });
                    p.viewer = Some(viewer);
                }
                if matches!(preview, Preview::Level { .. }) {
                    p.level_route_focus = Some(cx.focus_handle().tab_index(0).tab_stop(true));
                }
                p.preview = Some(preview);
                p.stamp = stamp_value;
                p.guid = guid;
                cx.notify();
            });
            if let Some(((root, epoch, path), id)) = thumb {
                let valid = token.clone();
                let check_epoch = epoch.clone();
                let Ok(task) = app.update(cx, |s, _| {
                    s.backend
                        .rt
                        .spawn(outputs::dock_thumbnail(root, epoch, path, id, move || {
                            valid.strong_count() != 0
                        }))
                }) else {
                    return;
                };
                if let Ok(Ok((image, caption, report))) = task.await {
                    let _ = app.update(cx, |s, cx| {
                        if !s.editor.connected || s.editor.state["epoch"] != check_epoch {
                            return;
                        }
                        if let Some(p) =
                            s.editor.project.peek.as_mut().filter(|p| p.current(&token))
                        {
                            p.preview = Some(match image {
                                Some(image) => Preview::Unity(image, caption),
                                None => Preview::Note(caption),
                            });
                            p.shader = report;
                            cx.notify();
                        }
                    });
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_saved_level_recomputes_route_from_the_grid() {
        use studio_core::levelgen::{generate, GenParams, LevelKind};
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("Assets")).unwrap();
        let relative = Path::new("Assets/Harbor.level.json");
        let file = root.path().join(relative);
        let mut layout = generate(&GenParams::new(LevelKind::Bsp, 48, 32, 1)).unwrap();
        let steps = layout.validation.path_length;
        layout.validation.path_length = Some(1);
        std::fs::write(&file, serde_json::to_vec(&layout).unwrap()).unwrap();
        let Preview::Level { map, seed, show_route } = read(root.path(), relative, || true).unwrap() else {
            panic!("expected a saved level map");
        };
        assert_eq!(map.route_steps(), steps);
        assert_eq!(map.dimensions(), (48, 32));
        assert_eq!(seed, layout.used_seed);
        assert!(!show_route);
        layout.width = usize::MAX;
        std::fs::write(&file, serde_json::to_vec(&layout).unwrap()).unwrap();
        assert!(matches!(read(root.path(), relative, || true).unwrap(), Preview::Note(_)));
    }

    fn model_peek() -> Peek {
        Peek {
            path: PathBuf::from("Assets/Lantern.glb"),
            request: Arc::new(()),
            level_route_focus: None,
            preview: None,
            shader: None,
            show_shader: false,
            pivot: None,
            unity_pivot: Default::default(),
            handoff: Default::default(),
            viewer: None,
            motion: Default::default(),
            animation_keys: Default::default(),
            imported_clips: Default::default(),
            motion_notes: Default::default(),
            stamp: None,
            guid: None,
        }
    }

    #[test]
    fn audit_explains_unavailable_glbs_without_opening_a_source() {
        let mut peek = model_peek();
        assert!(peek.audit_source().unwrap_err().contains("Reading"));
        peek.path.set_extension("fbx");
        assert!(peek.audit_source().unwrap_err().contains("static GLB"));
        peek.path.set_extension("GLB");
        peek.preview = Some(Preview::Note(String::new()));
        assert!(peek.audit_source().unwrap_err().contains("Refresh Project"));

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir(root.join("Assets")).unwrap();
        let file = root.join(&peek.path);
        let pointer = format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 3000\n",
            "a".repeat(64)
        );
        std::fs::write(&file, &pointer).unwrap();
        peek.preview = Some(read(root, &peek.path, || true).unwrap());
        peek.stamp = stamp(root, &peek.path);
        assert!(peek.audit_source().unwrap_err().contains("Git LFS"));
        peek.preview = Some(Preview::Note(String::new()));
        assert!(peek.audit_source().unwrap_err().contains("self-contained"));
        peek.stamp.as_mut().unwrap().bytes = studio_core::review::forge::LIMIT + 1;
        assert!(peek.audit_source().unwrap_err().contains("32 MiB"));
        assert_eq!(std::fs::read_to_string(file).unwrap(), pointer);
    }

    #[test]
    fn audit_handoff_pins_the_selected_project_read_and_digest() {
        use studio_core::review::forge;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir(root.join("Assets")).unwrap();
        let mut peek = model_peek();
        let file = root.join(&peek.path);
        let doc = br#"{"asset":{"version":"2.0"}} "#;
        let mut asset = b"glTF\x02\0\0\0".to_vec();
        asset.extend(((20 + doc.len()) as u32).to_le_bytes());
        asset.extend((doc.len() as u32).to_le_bytes());
        asset.extend(b"JSON");
        asset.extend(doc);
        std::fs::write(&file, &asset).unwrap();
        peek.preview = Some(read(root, &peek.path, || true).unwrap());
        peek.stamp = stamp(root, &peek.path);
        let (sha, token) = peek.audit_source().unwrap();
        assert!(peek.current(&token));
        assert!(!model_peek().current(&token));
        assert_eq!(sha, forge::digest(&asset));
        std::fs::write(&file, b"changed").unwrap();
        assert_eq!(peek.audit_source().unwrap().0, sha);
        assert_ne!(forge::digest(&std::fs::read(&file).unwrap()), sha);
    }

    #[test]
    fn tool_input_rechecks_the_selected_file_and_its_project() {
        let first = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let file = Path::new("Assets/Lantern.glb");
        for (root, bytes) in [(first.path(), "one"), (other.path(), "other project")] {
            std::fs::create_dir(root.join("Assets")).unwrap();
            std::fs::write(root.join(file), bytes).unwrap();
        }

        let mut browser = super::super::Browser::default();
        let mut selected = model_peek();
        selected.stamp = stamp(first.path(), file);
        browser.peek = Some(selected);
        let (_, ticket) = browser.tool_selection().unwrap();
        assert_eq!(browser.current_tool_selection(first.path(), &ticket), Some(file));
        assert!(browser.current_tool_selection(other.path(), &ticket).is_none());

        std::fs::write(first.path().join(file), b"replaced").unwrap();
        assert!(browser.current_tool_selection(first.path(), &ticket).is_none());

        let mut current = model_peek();
        current.stamp = stamp(first.path(), file);
        browser.peek = Some(current);
        let (_, new_ticket) = browser.tool_selection().unwrap();
        assert_ne!(ticket.as_ptr(), new_ticket.as_ptr());
        assert!(browser.current_tool_selection(first.path(), &ticket).is_none());
        assert_eq!(browser.current_tool_selection(first.path(), &new_ticket), Some(file));
    }

    #[test]
    fn missing_or_replaced_files_do_not_reuse_a_preview() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("Assets")).unwrap();
        let path = Path::new("Assets/reference.png");
        assert!(stamp(root, path).is_none());
        image::RgbaImage::new(16, 9).save(root.join(path)).unwrap();
        let first = stamp(root, path);
        assert!(matches!(
            read(root, path, || true).unwrap(),
            Preview::Photo(_, 16, 9, _)
        ));
        assert!(read(root, path, || false).is_err());
        image::RgbaImage::new(8, 4).save(root.join(path)).unwrap();
        assert_ne!(first, stamp(root, path));
        assert!(matches!(
            read(root, path, || true).unwrap(),
            Preview::Photo(_, 8, 4, _)
        ));
        std::fs::remove_file(root.join(path)).unwrap();
        assert!(read(root, path, || true).is_err());
        assert!(stamp(root, path).is_none());
        assert!(read(root, Path::new("Assets/../elsewhere"), || true).is_err());
    }
    #[test]
    fn lfs_and_external_resources_never_reach_the_dock_decoder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("Assets")).unwrap();
        let path = Path::new("Assets/test.glb");
        std::fs::write(
            root.join(path),
            format!(
                "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 8765\n",
                "0".repeat(64)
            ),
        )
        .unwrap();
        assert!(
            matches!(read(root,path,||true).unwrap(),Preview::Pointer(p) if p.bytes==8765 && p.path=="Assets/test.glb")
        );
        let json = br#"{"buffers":[{"uri":"../unrelated.bin"}]}"#;
        let mut glb = b"glTF\x02\0\0\0\0\0\0\0".to_vec();
        glb.extend((json.len() as u32).to_le_bytes());
        glb.extend(b"JSON");
        glb.extend(json);
        std::fs::write(root.join(path), glb).unwrap();
        assert!(read(root, path, || true).is_err());
    }
}
