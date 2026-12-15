//! Folder browsing and read-only previews. Decode the visible page off the
//! render thread and drop the old GPUI images when the page or project changes.
use super::shell::{label, row};
use super::*;
use gpui::{Div, ObjectFit};
use std::io::Read;
use std::path::Path;

pub(super) enum Tile {
    Image(Arc<RenderImage>),
    Pointer(u64),
    File,
    Unavailable,
}

fn load(root: &Path, rel: &Path) -> Result<Tile> {
    ensure!(
        rel.starts_with("Assets"),
        "Outside the project asset folder"
    );
    let path = outputs::project_path(root, rel)?;
    let f = std::fs::File::open(path)?;
    let size = f.metadata()?.len();
    let ext = rel
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let picture = matches!(
        ext.as_str(),
        "png" | "jpeg" | "jpg" | "webp" | "bmp" | "gif"
    );
    const MAX: u64 = 8 * 1024 * 1024;
    if size > MAX || (!picture && size > 4096) {
        return Ok(Tile::File);
    }
    let mut input = Vec::new();
    f.take(size + 1).read_to_end(&mut input)?;
    ensure!(input.len() as u64 == size, "Asset changed");
    if input.len() <= 4096 {
        if let Some((_, bytes)) = studio_core::gitops::inspection::lfs_pointer(&input) {
            return Ok(Tile::Pointer(bytes));
        }
    }
    if !picture {
        return Ok(Tile::File);
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(input)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(48 * 1024 * 1024);
    reader.limits(limits);
    let image = match reader.decode() {
        Ok(v) => v,
        Err(_) => return Ok(Tile::File),
    };
    let mut rgba = image.thumbnail(160, 84).into_rgba8();
    for pixel in rgba.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Ok(Tile::Image(Arc::new(RenderImage::new(vec![
        image::Frame::new(rgba),
    ]))))
}

#[derive(Default)]
pub(super) struct Browser {
    folder: Option<PathBuf>,
    page: Vec<usize>,
    task: Option<Arc<()>>,
    tiles: std::collections::HashMap<usize, Tile>,
    refreshing: Option<Arc<()>>,
    children: Vec<PathBuf>,
    first_child: usize,
}
impl Browser {
    #[cfg(debug_assertions)]
    pub(super) fn depth(&self) -> usize {
        self.folder.as_ref().map_or(0, |v| v.components().count())
    }
    pub(super) fn includes(&self, path: &Path, query: &str) -> bool {
        self.folder.as_deref().is_none_or(|folder| {
            if query.is_empty() {
                path.parent() == Some(folder)
            } else {
                path.starts_with(folder)
            }
        })
    }
    fn folders(&self, files: &[PathBuf]) -> Vec<PathBuf> {
        let Some(folder) = self.folder.as_deref() else {
            return Vec::new();
        };
        let mut out = std::collections::BTreeSet::new();
        for file in files {
            let Ok(sub) = file.strip_prefix(folder) else {
                continue;
            };
            let mut iter = sub.components();
            if let (Some(first), Some(_)) = (iter.next(), iter.next()) {
                out.insert(folder.join(first));
            }
        }
        out.into_iter().collect()
    }
    pub(super) fn clear(&mut self, cx: &mut Context<StudioApp>) {
        self.task = None;
        self.page.clear();
        let old = std::mem::take(&mut self.tiles);
        if !old.is_empty() {
            cx.defer(move |cx| {
                for tile in old.into_values() {
                    if let Tile::Image(image) = tile {
                        cx.drop_image(image, None);
                    }
                }
            });
        }
    }
    pub(super) fn page(
        &mut self,
        root: &Path,
        files: &[PathBuf],
        visible: &[usize],
        cx: &mut Context<StudioApp>,
    ) {
        if self.page == visible {
            return;
        }
        self.clear(cx);
        self.page = visible.to_vec();
        let root = root.to_path_buf();
        let jobs: Vec<_> = visible.iter().map(|&i| (i, files[i].clone())).collect();
        let request = Arc::new(());
        let token = Arc::downgrade(&request);
        self.task = Some(request);
        cx.spawn(async move |app, cx| {
            for batch in jobs.chunks(8) {
                let root = root.clone();
                let still_active = token.clone();
                let items = batch.to_vec();
                let tiles = cx
                    .background_executor()
                    .spawn(async move {
                        items
                            .into_iter()
                            .take_while(|_| still_active.strong_count() > 0)
                            .map(|(i, rel)| (i, load(&root, &rel).unwrap_or(Tile::Unavailable)))
                            .collect::<Vec<_>>()
                    })
                    .await;
                if token.strong_count() == 0 {
                    break;
                }
                if app
                    .update(cx, |s, cx| {
                        let b = &mut s.editor.project;
                        if b.task
                            .as_ref()
                            .is_some_and(|t| token.ptr_eq(&Arc::downgrade(t)))
                        {
                            b.tiles.extend(tiles);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }
    pub(super) fn picture(&self, index: usize, kind: String) -> Div {
        let frame = div()
            .flex()
            .items_center()
            .justify_center()
            .h(px(38.))
            .w(px(104.));
        match self.tiles.get(&index) {
            Some(Tile::Image(image)) => frame.child(
                img(image.clone())
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            ),
            Some(Tile::Pointer(bytes)) => frame
                .flex_col()
                .text_color(rgb(0xf6c378))
                .child("LFS pointer")
                .child(label(format!("{:.1} MiB", *bytes as f64 / 1048576.))),
            Some(Tile::Unavailable) => frame.text_color(rgb(WARN)).child("Unavailable"),
            _ => frame.text_color(rgb(0xb4caff)).child(if kind.is_empty() {
                "FILE".into()
            } else {
                kind
            }),
        }
    }
    pub(super) fn toolbar(&self, query: &str, cx: &mut Context<StudioApp>) -> Div {
        let mut nav = row()
            .id("asset-folders")
            .overflow_x_scroll()
            .gap_1()
            .flex_none()
            .px_2()
            .h(px(25.));
        let mut choices = vec![("All files".to_owned(), None)];
        let base = PathBuf::from("Assets");
        let folder = self.folder.as_ref().unwrap_or(&base);
        let mut path = PathBuf::new();
        for part in folder.components() {
            path.push(part);
            choices.push((
                part.as_os_str().to_string_lossy().into_owned(),
                Some(path.clone()),
            ));
        }
        if query.is_empty() {
            for child in self.children.iter().skip(self.first_child).take(20) {
                choices.push((
                    format!(
                        "▸ {}",
                        child.file_name().unwrap_or_default().to_string_lossy()
                    ),
                    Some(child.clone()),
                ));
            }
        }
        for (index, (name, location)) in choices.into_iter().enumerate() {
            let active = location == self.folder;
            nav = nav.child(
                div()
                    .id(("project-folder", index))
                    .flex_none()
                    .px_2()
                    .rounded_sm()
                    .cursor_pointer()
                    .when(active, |d| d.bg(rgb(0x284e9c)))
                    .hover(|d| d.bg(rgb(0x374767)))
                    .child(name)
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.editor.project.folder = location.clone();
                        s.editor.project.first_child = 0;
                        s.editor.project.children = s.editor.project.folders(&s.editor.files);
                        s.editor.search.clear();
                        w.focus(&s.pane_focus(w), cx);
                        cx.notify()
                    })),
            );
        }
        let mut bar = row().flex_none().child(nav.flex_1().min_w_0());
        if self.children.len() > 20 && query.is_empty() {
            let start = self.first_child;
            let end = (start + 20).min(self.children.len());
            for (name, offset, active) in [
                ("‹", start.saturating_sub(20), start > 0),
                ("›", end, end < self.children.len()),
            ] {
                bar = bar.child(
                    div()
                        .id(("project-folder-page", usize::from(name == "›")))
                        .px_2()
                        .when(!active, |d| d.opacity(0.4))
                        .child(name)
                        .when(active, |d| {
                            d.cursor_pointer()
                                .hover(|d| d.bg(rgb(0x374767)))
                                .on_click(cx.listener(move |s, _, _, cx| {
                                    if offset < s.editor.project.children.len() {
                                        s.editor.project.first_child = offset;
                                        cx.notify();
                                    }
                                }))
                        }),
                );
            }
            bar = bar.child(label(format!(
                "{}–{} / {}",
                start + 1,
                end,
                self.children.len()
            )));
        }
        bar.child(
            div()
                .id("project-refresh")
                .flex_none()
                .px_2()
                .rounded_sm()
                .cursor_pointer()
                .hover(|d| d.bg(rgb(0x374767)))
                .child(if self.refreshing.is_some() {
                    "Scanning…"
                } else {
                    "Refresh"
                })
                .on_click(cx.listener(|s, _, _, cx| s.editor.refresh_project(cx))),
        )
    }
}

impl Editor {
    pub(super) fn refresh_project(&mut self, cx: &mut Context<StudioApp>) {
        let Some(link) = self.link.as_ref() else {
            return;
        };
        if self.project.refreshing.is_some() {
            return;
        }
        let root = link.root.clone();
        let check = root.clone();
        let request = Arc::new(());
        let token = Arc::downgrade(&request);
        self.project.refreshing = Some(request);
        cx.notify();
        cx.spawn(async move |app, cx| {
            let (files, limited) = cx
                .background_executor()
                .spawn(async move { outputs::project_files(&root) })
                .await;
            let _ = app.update(cx, |s, cx| {
                let e = &mut s.editor;
                if e.link.as_ref().is_none_or(|l| l.root != check)
                    || !e
                        .project
                        .refreshing
                        .as_ref()
                        .is_some_and(|t| token.ptr_eq(&Arc::downgrade(t)))
                {
                    return;
                }
                e.project.refreshing = None;
                e.project.clear(cx);
                if e.project
                    .folder
                    .as_ref()
                    .is_some_and(|f| !files.iter().any(|p| p.starts_with(f)))
                {
                    e.project.folder = None;
                }
                e.project.first_child = 0;
                e.project.children = e.project.folders(&files);
                e.files = files;
                e.files_limited = limited;
                if e.lower == Panel::Project {
                    e.search.refresh_assets();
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
    fn folder_boundaries_are_component_based_and_search_can_descend() {
        let files: Vec<PathBuf> = [
            "Assets/Art/tree.png",
            "Assets/Art/Birch/b.png",
            "Assets/Artist/a.png",
            "Assets/Art/Birch/b2.png",
        ]
        .map(PathBuf::from)
        .into();
        let b = Browser {
            folder: Some("Assets/Art".into()),
            ..Default::default()
        };
        assert_eq!(b.folders(&files), [PathBuf::from("Assets/Art/Birch")]);
        assert!(b.includes(&files[0], ""));
        assert!(!b.includes(&files[1], ""));
        assert!(b.includes(&files[1], "birch"));
        assert!(!b.includes(&files[2], "artist"));
    }
    #[test]
    fn pointer_precedes_picture_and_paths_cannot_leave_assets() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        std::fs::create_dir(root.join("Assets")).unwrap();
        let p = Path::new("Assets/test.png");
        let text = format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 1234567\n",
            "a".repeat(64)
        );
        std::fs::write(root.join(p), &text).unwrap();
        assert!(matches!(load(root, p).unwrap(), Tile::Pointer(1234567)));
        assert_eq!(std::fs::read_to_string(root.join(p)).unwrap(), text);
        std::fs::write(root.join(p), "invalid").unwrap();
        assert!(matches!(load(root, p).unwrap(), Tile::File));
        image::RgbaImage::new(320, 180).save(root.join(p)).unwrap();
        assert!(matches!(load(root, p).unwrap(), Tile::Image(_)));
        assert!(load(root, Path::new("Assets/../design.png")).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join(p), root.join("Assets/linked.png")).unwrap();
            assert!(load(root, Path::new("Assets/linked.png")).is_err());
        }
    }
}
