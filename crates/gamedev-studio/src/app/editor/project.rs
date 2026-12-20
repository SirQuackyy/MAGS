//! Folder browsing and read-only previews. Decode the visible page off the
//! render thread and drop the old GPUI images when the page or project changes.
use super::shell::{col, label, row};
mod clip;
#[cfg(debug_assertions)]
mod input;
mod organize;
mod peek;
pub(super) use peek::stamp as file_stamp;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct RecordedAnimationKey {
    pub(super) name: String,
    pub(super) model_sha: String,
    pub(super) time: f32,
    pub(super) duration: f32,
}
mod selection;
pub(super) mod settings;
mod thumbnail;
pub(super) mod variants;
use peek::Peek;
use settings::{Scale, Settings};
use std::cell::RefCell;
use std::collections::HashMap;

fn byte_label(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.)
    } else {
        format!("{:.1} MB", bytes as f64 / 1048576.)
    }
}
const KINDS: [&str; 7] = [
    "All types",
    "Image",
    "3D",
    "Audio",
    "Video",
    "Text",
    "Unity",
];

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
    let media = matches!(ext.as_str(), "glb" | "wav") && size <= 2 * 1024 * 1024;
    if size > MAX || (!picture && !media && size > 4096) {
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
    if media {
        return Ok(thumbnail::media(&ext, &input)
            .map(to_tile)
            .unwrap_or(Tile::File));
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
    Ok(to_tile(image.thumbnail(208, 128).into_rgba8()))
}
fn to_tile(mut rgba: image::RgbaImage) -> Tile {
    for pixel in rgba.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Tile::Image(Arc::new(RenderImage::new(vec![image::Frame::new(rgba)])))
}

#[derive(Default)]
pub(super) struct Browser {
    #[cfg(debug_assertions)]
    pub(super) start_sample: bool,
    #[cfg(debug_assertions)]
    drop_hit: std::rc::Rc<std::cell::Cell<Option<gpui::Point<gpui::Pixels>>>>,
    folder: Option<PathBuf>,
    page: Vec<usize>,
    task: Option<Arc<()>>,
    tiles: std::collections::HashMap<usize, Tile>,
    refreshing: Option<Arc<()>>,
    children: Vec<PathBuf>,
    first_child: usize,
    settings: Settings,
    form: Option<organize::MoveForm>,
    moving: Option<Arc<()>>,
    reveal: Option<PathBuf>,
    last_revision: Option<(String, u64)>,
    managed: bool,
    favorites_only: bool,
    kind: usize,
    filters_open: bool,
    peek: Option<Peek>,
    group: Option<selection::Group>,
    matches: RefCell<Option<(String, Vec<usize>)>>,
}
impl Browser {
    #[cfg(debug_assertions)]
    pub(super) fn depth(&self) -> usize {
        self.folder.as_ref().map_or(0, |v| v.components().count())
    }
    pub(super) fn model(&self, rel: &Path, sha: &str) -> Option<&Entity<AssetPreview>> {
        self.peek.as_ref().filter(|p| p.path == rel)?.model(sha)
    }
    pub(super) fn clip_frame(&mut self, rel: &Path, sha: &str) -> Option<usize> {
        let clip = self.peek.as_mut().filter(|p| p.path == rel)?.clip()?;
        let frame = clip.position_for(sha)?;
        clip.pause();
        Some(frame)
    }
    pub(super) fn restore_frame(&mut self, rel: &Path, sha: &str, frame: usize) {
        if let Some(clip) = self
            .peek
            .as_mut()
            .filter(|p| p.path == rel)
            .and_then(Peek::clip)
        {
            clip.restore(sha, frame);
        }
    }
    pub(super) fn has_transport(&self) -> bool {
        self.peek.as_ref().is_some_and(Peek::has_transport)
    }
    pub(super) fn play(&mut self, cx: &mut Context<StudioApp>) {
        if let Some(p) = &mut self.peek {
            p.toggle(cx);
        }
    }
    fn end_scrub(&mut self) {
        if let Some(clip) = self.peek.as_mut().and_then(Peek::clip) {
            clip.end_scrub();
        }
    }
    pub(super) fn animate(&mut self, cx: &mut Context<StudioApp>) {
        if let Some(clip) = self.peek.as_mut().and_then(Peek::clip) {
            if clip.advance(Instant::now()) {
                cx.notify();
            }
        }
    }
    pub(super) fn shown_asset(&self) -> Option<(&Path, &str)> {
        let shown = self.peek.as_ref()?;
        Some((&shown.path, shown.guid.as_deref()?))
    }
    pub(super) fn draft_asset(&self, root: &Path, epoch: &str, revision: u64) -> Option<(&Path,&str)> {
        if self.multiple() || self.moving.is_some() || self.refreshing.is_some() || self.form.is_some()
            || !self.last_revision.as_ref().is_some_and(|(e,r)| e == epoch && *r == revision) {
            return None;
        }
        let shown = self.peek.as_ref()?;
        let guid = shown.guid.as_deref()?;
        if guid.len()!=32 || !guid.bytes().all(|c|c.is_ascii_hexdigit())
            || shown.stamp.as_ref()? != &peek::stamp(root, &shown.path)?
            || settings::identity(root, &shown.path).as_deref() != Some(guid) {return None}
        Some((&shown.path,guid))
    }
    pub(super) fn tool_selection(&self) -> Option<(&Path, std::sync::Weak<()>)> {
        if self.multiple() || self.moving.is_some() || self.refreshing.is_some() || self.form.is_some() {
            return None;
        }
        let selected = self.peek.as_ref()?;
        selected.stamp.as_ref()?;
        settings::allowed(&selected.path).then(|| (selected.path.as_path(), Arc::downgrade(&selected.request)))
    }

    pub(super) fn current_tool_selection(&self, root: &Path, request: &std::sync::Weak<()>) -> Option<&Path> {
        let (path, current) = self.tool_selection()?;
        (request.ptr_eq(&current) && self.peek.as_ref()?.stamp.as_ref()? == &peek::stamp(root, path)?)
            .then_some(path)
    }

    pub(super) fn selected(&self) -> Option<&Path> {
        self.peek.as_ref().map(|p| p.path.as_path())
    }
    pub(super) fn close_preview(&mut self, cx: &mut Context<StudioApp>) {
        self.form = None;
        self.keep_primary();
        if let Some(old) = self.peek.take() {
            old.retire(cx);
            cx.notify();
        }
    }
    pub(super) fn suspend(&mut self, cx: &mut Context<StudioApp>) {
        if self.task.is_some() {
            self.clear(cx);
            if let Some(p) = &mut self.peek {
                p.suspend(cx);
            }
        }
    }
    pub(super) fn configure(&mut self, root: &Path) {
        self.managed = root.join("ProjectSettings/ProjectVersion.txt").is_file();
        self.settings = Settings::path(root)
            .and_then(|p| Settings::read(&p))
            .unwrap_or_default();
    }
    pub(super) fn matches(&self, files: &[PathBuf], query: &str) -> Vec<usize> {
        let mut cache = self.matches.borrow_mut();
        if let Some((key, indices)) = &*cache {
            if key == query {
                return indices.clone();
            }
        }
        let result = files
            .iter()
            .enumerate()
            .filter_map(|(i, path)| {
                (self.includes(path, query) && lower::matches(query, &path.to_string_lossy()))
                    .then_some(i)
            })
            .collect::<Vec<_>>();
        *cache = Some((query.to_owned(), result.clone()));
        result
    }
    pub(super) fn includes(&self, path: &Path, query: &str) -> bool {
        if self.kind != 0 && outputs::category(path) != KINDS[self.kind] {
            return false;
        }
        if self.favorites_only {
            return self.settings.pinned(path);
        }

        self.folder.as_deref().is_none_or(|folder| {
            if query.is_empty() {
                path.parent() == Some(folder)
            } else {
                path.starts_with(folder)
            }
        })
    }
    fn folders(&self, files: &[PathBuf]) -> Vec<PathBuf> {
        let folder = self.folder.as_deref().unwrap_or_else(|| Path::new("Assets"));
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
            let mut stamps = HashMap::new();
            let mut first_pass = true;
            while token.strong_count() > 0 {
                let work = jobs.clone();
                let folder = root.clone();
                let valid = token.clone();
                let (changed, current) = cx
                    .background_executor()
                    .spawn(async move {
                        let mut changed = Vec::new();
                        for (i, path) in work {
                            if valid.strong_count() == 0 {
                                break;
                            }
                            let next = peek::stamp(&folder, &path);
                            if stamps.get(&i) != Some(&next) {
                                changed.push((i, path));
                            }
                            stamps.insert(i, next);
                        }
                        (changed, stamps)
                    })
                    .await;
                let initial = first_pass;
                first_pass = false;
                stamps = current;
                for batch in changed.chunks(6) {
                    if token.strong_count() == 0 {
                        return;
                    }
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
                        return;
                    }
                    if app
                        .update(cx, |s, cx| {
                            let e = &mut s.editor;
                            let b = &mut e.project;
                            if !b
                                .task
                                .as_ref()
                                .is_some_and(|t| token.ptr_eq(&Arc::downgrade(t)))
                            {
                                return;
                            }
                            let mut reload = None;
                            for (i, tile) in tiles {
                                if b.selected() == Some(e.files[i].as_path())
                                    && (!initial
                                        || b.peek.as_ref().is_some_and(|p| {
                                            p.loaded() && stamps.get(&i) != Some(&p.stamp)
                                        }))
                                {
                                    reload = Some(e.files[i].clone());
                                }
                                if let Some(Tile::Image(old)) = b.tiles.insert(i, tile) {
                                    cx.defer(move |cx| cx.drop_image(old, None));
                                }
                            }
                            if let Some(path) = reload {
                                e.inspect_asset(path, cx);
                            }
                            cx.notify();
                        })
                        .is_err()
                    {
                        return;
                    }
                }
                cx.background_executor()
                    .timer(Duration::from_millis(1500))
                    .await;
            }
        })
        .detach();
    }
    fn picture(&self, index: usize, kind: String, category: &str, selected: bool) -> Div {
        let frame = div()
            .flex()
            .items_center()
            .justify_center()
            .flex_1()
            .w_full()
            .min_h_0()
            .overflow_hidden()
            .bg(rgb(0x1a1d22));
        if selected && matches!(self.tiles.get(&index), Some(Tile::File)) {
            if let Some(im) = self.peek.as_ref().and_then(Peek::picture) {
                return frame.child(img(im).size_full().object_fit(ObjectFit::Contain));
            }
        }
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
                .child(label(byte_label(*bytes))),
            Some(Tile::Unavailable) => frame.text_color(rgb(WARN)).child("Unavailable"),
            _ => {
                let (icon, color) = match category {
                    "Audio" => ("♫", 0x61d0b4),
                    "3D" => ("◇", 0x9abaff),
                    "Text" => ("‹/›", 0xb6a4fe),
                    "Video" => ("▷", 0xf1b976),
                    "Image" => ("▧", 0x88b8ff),
                    _ => ("◈", 0xa8b9d3),
                };
                frame
                    .gap_1()
                    .text_color(rgb(color))
                    .child(div().text_lg().child(icon))
                    .child(div().text_xs().truncate().child(if kind.is_empty() {
                        "FILE".into()
                    } else {
                        kind
                    }))
            }
        }
    }
    pub(super) fn unavailable_favorites(
        &self,
        files: &[PathBuf],
        cx: &mut Context<StudioApp>,
    ) -> Option<Div> {
        if !self.favorites_only || self.refreshing.is_some() {
            return None;
        }
        let mut missing = self
            .settings
            .unity
            .iter()
            .filter(|(id, p)| {
                self.settings.verified.get(*p) != Some(*id) || files.binary_search(p).is_err()
            })
            .map(|(id, p)| (Some(id.clone()), p.clone()))
            .chain(
                self.settings
                    .favorites
                    .iter()
                    .filter(|p| files.binary_search(p).is_err())
                    .map(|p| (None, p.clone())),
            );
        let (id, path) = missing.next()?;
        let name = path.to_string_lossy().into_owned();
        let hint = if id.is_some() {
            format!("{name} · Could not confirm this Unity ID. Refresh after import or reconnect Unity. Unpin removes only the bookmark.")
        } else {
            format!("{name} · Saved by path. Restore the file or unpin this bookmark.")
        };
        let rest = missing.count();
        let prefix = if rest == 0 {
            "Unavailable".to_owned()
        } else {
            format!("{} unavailable", rest + 1)
        };
        Some(
            row()
                .h(px(25.))
                .flex_none()
                .px_2()
                .child(
                    div()
                        .id("missing-bookmark")
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_color(rgb(WARN))
                        .tooltip(crate::app::perf::tip(hint))
                        .child(format!("{prefix}   ·   {name}")),
                )
                .child(
                    div()
                        .id("retry-bookmark")
                        .flex_none()
                        .cursor_pointer()
                        .rounded_sm()
                        .px_1()
                        .hover(|d| d.bg(rgb(0x374767)))
                        .child("Recheck")
                        .on_click(cx.listener(|s, _, _, cx| s.editor.refresh_project(cx))),
                )
                .child(
                    div()
                        .id("forget-bookmark")
                        .flex_none()
                        .cursor_pointer()
                        .rounded_sm()
                        .px_1()
                        .hover(|d| d.bg(rgb(0x374767)))
                        .child("Unpin")
                        .on_click(cx.listener(move |s, _, _, cx| {
                            let e = &mut s.editor;
                            if e.project.favorites_only
                                && e.project.refreshing.is_none()
                                && (e.files.binary_search(&path).is_err()
                                    || id.as_ref().is_some_and(|g| {
                                        e.project.settings.verified.get(&path) != Some(g)
                                    }))
                                && e.project.settings.forget(&path, id.as_deref())
                            {
                                e.save_project_settings();
                                cx.notify();
                            }
                        })),
                ),
        )
    }
    pub(super) fn empty_label(&self) -> &'static str {
        if self.favorites_only && self.settings.count() == 0 {
            "Select an asset and click ☆ to save a favorite."
        } else if self.favorites_only {
            "No matching favorites. Check the filter or refresh moved files."
        } else if self.kind != 0 {
            "No matches in this type. Choose All types."
        } else if !self.children.is_empty() {
            "Select a subfolder above to see its assets."
        } else {
            "No project assets listed."
        }
    }
    pub(super) fn grid(
        &self,
        files: &[PathBuf],
        shown: &[usize],
        first: usize,
        cursor: Option<usize>,
        scroll: &gpui::ScrollHandle,
        editor: &Editor,
        w: &Window,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let can_move = editor.asset_epoch().is_some() && editor.project_move_available();
        let mut grid = div()
            .id("assets")
            .flex()
            .flex_wrap()
            .content_start()
            .items_start()
            .track_scroll(scroll)
            .min_h_0()
            .min_w_0()
            .flex_1()
            .h_full()
            .overflow_y_scroll()
            .p_1()
            .gap(px(5.));
        let (width, height) = self.settings.scale.size();
        let select_all = shortcuts::label(Command::SelectAllAssets);
        for (j, &i) in shown.iter().enumerate() {
            let path = files[i].clone();
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let kind = path
                .extension()
                .unwrap_or_default()
                .to_string_lossy()
                .to_uppercase();
            let selected = self.selected() == Some(path.as_path());
            let pinned = self.settings.pinned(&path);
            let member = self.group.as_ref().is_some_and(|g| g.contains(&path));
            let active = selected || (self.peek.is_none() && cursor == Some(first + j));
            let category = outputs::category(&path);
            let modifier = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl" };
            let tip = format!("{}   ·   Shift-click for range   ·   {modifier}-click to toggle   ·   {select_all}", path.display());
            let tile = col()
                    .id(("open-output", i))
                    .cursor_pointer()
                    .when(!selected, |d| d.tooltip(crate::app::perf::tip(tip)))
                    .flex_none()
                    .rounded_md()
                    .w(px(width))
                    .max_w_full()
                    .h(px(height))
                    .border_1()
                    .border_color(rgb(if active { 0x86baff } else if member { 0x5186ce } else { 0x30343c }))
                    .bg(rgb(if active { 0x254c98 } else if member { 0x213a59 } else { 0x292d34 }))
                    .hover(|d| d.border_color(rgb(0x709bea)))
                    .child(self.picture(i, kind, category, selected))
                    .child(
                        row()
                            .w_full()
                            .px_1()
                            .h(px(20.))
                            .flex_none()
                            .justify_center()
                            .when(member, |d| d.child(div().text_xs().text_color(rgb(0xb7d8ff)).child("✓")))
                            .when(pinned, |d| {
                                d.child(div().text_color(rgb(0xf4c669)).child("★"))
                            })
                            .child(div().truncate().text_xs().child(name)),
                    )
                    .on_click(cx.listener(move |s, ev: &gpui::ClickEvent, w, cx| {
                        s.choose_project_tile(&path, first + j, ev, w, cx);
                    }));
            let tile = if selected {
                tile.when_some(organize::AssetDrag::source(editor, w), |d, drag| drag.tile(d))
            } else { tile };
            #[cfg(debug_assertions)]
            let tile = if files[i] == Path::new("Assets/PierWalk.cs") {
                StudioApp::home_lab_target("home-asset", tile, cx)
            } else { tile };
            grid = grid.child(tile);
        }
        row()
            .flex_1()
            .min_h_0()
            .items_stretch()
            .overflow_hidden()
            .gap_0()
            .child(grid)
            .when_some(self.peek.as_ref(), |d, p| {
                if let Some(form) = self.form.as_ref() {
                    d.child(form.render(p.picture(), cx))
                } else {
                    d.child(p.render(self.settings.pinned(&p.path), can_move, editor, cx))
                }
            })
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
        if query.is_empty() && !self.favorites_only {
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
            let active = !self.favorites_only && location == self.folder;
            #[cfg(debug_assertions)]
            let measure = location.as_deref() == Some(Path::new("Assets/Props"))
                && std::env::var_os("MAGS_MOVE_DROP").is_some();
            let folder_tile = div()
                    .id(("project-folder", index))
                    .flex_none()
                    .px_2()
                    .rounded_sm()
                    .cursor_pointer()
                    .when(active, |d| d.bg(rgb(0x284e9c)))
                    .hover(|d| d.bg(rgb(0x374767)))
                    .child(name)
                    .when_some(location.clone(), |d, folder| organize::AssetDrag::folder(d, folder, cx))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.editor.project.favorites_only = false;
                        s.editor.project.folder = location.clone();
                        s.editor.project.matches.get_mut().take();
                        s.editor.project.close_preview(cx);
                        s.editor.project.first_child = 0;
                        s.editor.project.children = s.editor.project.folders(&s.editor.files);
                        s.editor.search.clear();
                        w.focus(&s.pane_focus(w), cx);
                        cx.notify()
                    }));
            #[cfg(debug_assertions)]
            let folder_tile = folder_tile.when(measure, |d| {
                let hit = self.drop_hit.clone();
                d.relative().child(gpui::canvas(|_, _, _| {}, move |b, _, _, _| {
                    hit.set(Some(b.center()));
                }).absolute().left_0().top_0().size_full())
            });
            nav = nav.child(folder_tile);
        }
        let mut bar = self.selection_badge(row().flex_none().child(nav.flex_1().min_w_0()), cx);
        if self.children.len() > 20 && query.is_empty() && !self.favorites_only {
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
        let pinned = self.favorites_only;
        let favorite_count = self.settings.count();
        let mut bar = bar
            .child(
                div()
                    .id("asset-favorites")
                    .flex_none()
                    .px_1()
                    .rounded_sm()
                    .tooltip(crate::app::perf::tip("Favorites across this project"))
                    .when(pinned, |d| d.bg(rgb(0x284e9c)))
                    .text_color(rgb(if favorite_count > 0 {
                        0xf4c669
                    } else {
                        0xafbdd3
                    }))
                    .hover(|d| d.bg(rgb(0x364565)))
                    .cursor_pointer()
                    .child(format!("★ {favorite_count}"))
                    .on_click(cx.listener(|s, _, _, cx| {
                        let e = &mut s.editor;
                        e.project.favorites_only = !e.project.favorites_only;
                        e.project_filter_changed(cx);
                    })),
            )
            .child(
                div()
                    .id("asset-type")
                    .flex_none()
                    .px_1()
                    .rounded_sm()
                    .when(self.kind != 0 || self.filters_open, |d| d.bg(rgb(0x284e9c)))
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(0x364565)))
                    .child(format!(
                        "{} {}",
                        KINDS[self.kind],
                        if self.filters_open { "▴" } else { "▾" }
                    ))
                    .on_click(cx.listener(|s, _, _, cx| {
                        s.editor.project.filters_open = !s.editor.project.filters_open;
                        cx.notify();
                    })),
            );
        for (index, scale) in [Scale::Small, Scale::Medium, Scale::Large]
            .into_iter()
            .enumerate()
        {
            bar = bar.child(
                div()
                    .id(("asset-size", index))
                    .flex_none()
                    .px_1()
                    .rounded_sm()
                    .tooltip(crate::app::perf::tip(
                        ["Small thumbnails", "Medium thumbnails", "Large thumbnails"][index],
                    ))
                    .when(self.settings.scale == scale, |d| d.bg(rgb(0x344b73)))
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(0x364565)))
                    .child(["S", "M", "L"][index])
                    .on_click(cx.listener(move |s, _, _, cx| {
                        s.editor.project.settings.scale = scale;
                        s.editor.save_project_settings();
                        s.editor.search.reveal_asset();
                        cx.notify();
                    })),
            );
        }
        let bar = bar.child(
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
        );
        let mut menu = col().flex_none().child(bar);
        if self.filters_open {
            let mut filters = row()
                .id("asset-kinds")
                .overflow_x_scroll()
                .px_2()
                .h(px(24.))
                .flex_none();
            for (index, name) in KINDS.iter().enumerate() {
                filters = filters.child(
                    div()
                        .id(("asset-filter", index))
                        .flex_none()
                        .px_2()
                        .rounded_sm()
                        .when(self.kind == index, |d| d.bg(rgb(0x284e9c)))
                        .hover(|d| d.bg(rgb(0x374767)))
                        .cursor_pointer()
                        .child(*name)
                        .on_click(cx.listener(move |s, _, _, cx| {
                            s.editor.project.kind = index;
                            s.editor.project.filters_open = false;
                            s.editor.project_filter_changed(cx);
                        })),
                );
            }
            menu = menu.child(filters);
        }
        menu
    }
}

impl Editor {
    pub(super) fn project_focused(&self) -> bool {
        !self.legacy
            && self.panel == Panel::Project
            && self.lower == Panel::Project
            && !self.capture
            && (self.mode != Mode::Playtest || self.journal.browsing || self.maximized)
    }
    fn project_filter_changed(&mut self, cx: &mut Context<StudioApp>) {
        self.project.matches.get_mut().take();
        self.search.refresh_assets();
        self.project.close_preview(cx);
        cx.notify();
    }
    fn save_project_settings(&mut self) {
        if !self
            .link
            .as_ref()
            .and_then(|link| Settings::path(&link.root))
            .is_some_and(|path| self.project.settings.save(&path).is_ok())
        {
            self.message = "Project preferences changed for this session only".into();
        }
    }
    fn pin_asset(&mut self, path: &Path, cx: &mut Context<StudioApp>) {
        if self.project.selected() != Some(path) {
            return;
        }
        let id = self.project.peek.as_ref().and_then(|p| p.guid.as_deref());
        if self.project.managed && id.is_none() && !self.project.settings.pinned(path) {
            self.message = "Wait for Unity to import this asset before pinning it".into();
            cx.notify();
            return;
        }
        if !self.project.settings.pin(path, id) {
            self.message =
                "Unable to save this favorite · check the path or remove a bookmark".into();
        } else {
            self.save_project_settings();
            if self.project.favorites_only {
                self.project_filter_changed(cx);
            }
        }
        cx.notify();
    }
    pub(super) fn refresh_project(&mut self, cx: &mut Context<StudioApp>) {
        let Some(link) = self.link.as_ref() else {
            return;
        };
        if self.project.refreshing.is_some() {
            return;
        }
        let root = link.root.clone();
        let check = root.clone();
        let epoch = self.asset_epoch();
        let snapshot = self.project.settings.unity.clone();
        let offline = !self.connected && epoch.is_none();
        let request = Arc::new(());
        let token = Arc::downgrade(&request);
        self.project.refreshing = Some(request);
        cx.notify();
        cx.spawn(async move |app, cx| {
            let worker = token.clone();
            let mut locations = None;
            if !snapshot.is_empty() {
                if let Some(epoch) = epoch {
                    let base = root.clone();
                    let ids = snapshot.keys().cloned().collect::<Vec<_>>();
                    if let Ok(task) = app.update(cx, |s, _| {
                        s.backend.rt.spawn(organize::locate(base, epoch, ids))
                    }) {
                        locations = task.await.ok().and_then(Result::ok);
                    }
                }
            }
            let old = snapshot.clone();
            let Some((files, limited, resolved)) = cx
                .background_executor()
                .spawn(async move {
                    let (files, partial) =
                        outputs::project_files(&root, || worker.strong_count() != 0)?;
                    let resolved = settings::resolve(
                        &old,
                        locations.as_ref(),
                        &files,
                        offline && !partial,
                        || worker.strong_count() != 0,
                        |path| settings::identity(&root, path),
                    )?;
                    Some((files, partial, resolved))
                })
                .await
            else {
                return;
            };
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
                e.project.matches.get_mut().take();
                let old_id = e
                    .project
                    .selected()
                    .and_then(|p| e.project.settings.verified.get(p))
                    .cloned();
                if e.project.settings.reconcile(&snapshot, resolved) {
                    e.save_project_settings();
                }
                let follow = old_id
                    .as_ref()
                    .and_then(|g| e.project.settings.unity.get(g))
                    .filter(|p| e.project.settings.verified.get(*p) == old_id.as_ref())
                    .cloned();
                let selected = e.project.reveal.take().or_else(|| {
                    if old_id.is_some() {
                        follow
                    } else {
                        e.project.selected().map(Path::to_owned)
                    }
                });
                e.project.close_preview(cx);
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
                    #[cfg(debug_assertions)]
                    let selected = if std::mem::take(&mut e.project.start_sample)
                        && !e.connected
                        && !e.legacy
                        && s.tab == Tab::Home
                        && selected.is_none()
                    {
                        e.show_cached(cx);
                        e.panel = Panel::Project;
                        e.files
                            .iter()
                            .find(|p| {
                                p.extension()
                                    .is_some_and(|ext| ext.eq_ignore_ascii_case("glb"))
                            })
                            .cloned()
                    } else {
                        selected
                    };
                    if let Some(path) = selected {
                        if let Some(pos) =
                            e.lower_matches().iter().position(|&i| e.files[i] == path)
                        {
                            e.search.select_asset(pos);
                            e.inspect_asset(path, cx);
                        } else {
                            e.message = "Selected file is no longer in this view".into();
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
    fn pointer_sizes_remain_readable_on_small_project_tiles() {
        assert_eq!(byte_label(17), "17 B");
        assert_eq!(byte_label(1023), "1023 B");
        assert_eq!(byte_label(1536), "1.5 KB");
        assert_eq!(byte_label(1024 * 1024), "1.0 MB");
    }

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

#[test]
fn large_project_scan_keeps_review_independent_and_handles_nested_matches() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap();
    let folder = root.join("Assets/Art/Lanterns");
    std::fs::create_dir_all(&folder).unwrap();
    for i in 0..1202 {
        std::fs::write(folder.join(format!("{i:04}.txt")), b"x").unwrap();
    }
    std::fs::write(folder.join("late.PNG"), b"x").unwrap();
    let (files, partial) = outputs::project_files(&root, || true).unwrap();
    assert_eq!(files.len(), 1203);
    assert!(!partial);
    let b = Browser {
        folder: Some("Assets/Art".into()),
        kind: 1,
        ..Default::default()
    };
    assert!(b.matches(&files, "").is_empty());
    assert_eq!(b.matches(&files, "lanterns png"), vec![1202]);
    assert_eq!(b.matches(&files, "late"), vec![1202]);
}
