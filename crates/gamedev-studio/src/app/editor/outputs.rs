//! Browser for generated and existing outputs. Recorded task submissions and
//! review decisions go through the existing gate.
use super::shell::{col, label, row, strip};
use super::*;
use anyhow::Context as _;
use gpui::{Div, MouseDownEvent, MouseMoveEvent, ObjectFit, RenderImage, ScrollEvent};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Component, Path};
use studio_core::blueprint::AssetKind;
#[cfg(debug_assertions)]
mod audio_levels;
#[cfg(debug_assertions)]
mod audio_keys;
#[cfg(debug_assertions)]
mod model_uv_input;
#[cfg(debug_assertions)]
mod clip_grid_input;
mod channels;
mod comparison;
#[cfg(debug_assertions)]
mod order_input;
mod file_report;
mod importer_check;
mod index;
mod probe;
mod presentation;
mod repeat;
mod seams;
mod sprite_submission;
mod sheet_install;
mod atlas;
pub(super) mod shader;
mod texels;
mod texture_impact;
#[cfg(debug_assertions)]
mod repeat_input;
mod receipts;
mod versions;
mod vfx_playback;
pub(super) use versions::embedded_glb;
use studio_core::review::{ImportReceipt, Recovery};
#[cfg(target_os = "macos")]
mod movie;
mod motion;
pub(in crate::app) use motion::MotionNotes;
pub(in crate::app::editor) use motion::RecordedMotionReturn;
const BLUE: u32 = 0x305ece;
const LINE: u32 = 0x121519;
const NARRATIVE_VOICE: &str = "Narrative voice take";

struct DialogueTake {
    speaker: Option<String>,
    line_id: String,
    text: String,
    text_match: studio_core::narrative::voice::preview::Match,
}

impl DialogueTake {
    fn panel(&self) -> Div {
        use studio_core::narrative::voice::preview::Match;
        let match_label = match self.text_match {
            Match::CurrentText => "Recording matched this line at scan",
            Match::EarlierText => "Recording was made for different text",
            Match::Unverified => "Recording text match unverified",
        };
        col().gap_1().p_2().rounded_md().bg(rgb(PANEL))
            .child(label(format!(
                "{} · {}",
                self.speaker.as_deref().unwrap_or("Speaker unspecified"),
                self.line_id
            )))
            .child(div().text_sm().child(self.text.clone()))
            .child(label(format!("{match_label} · Clip time below")))
    }
}

fn adjacent_output(index: usize, count: usize, next: bool) -> usize {
    (index + if next { 1 } else { count - 1 }) % count
}

#[derive(Clone)]
struct Item {
    root: PathBuf,
    rel: PathBuf,
    source: &'static str,
    review: Option<Box<ReviewItem>>,
    expected_sha: Option<String>,
}
impl Item {
    fn file(&self) -> Result<PathBuf> {
        ensure!(
            self.rel
                .components()
                .all(|c| matches!(c, Component::Normal(_))),
            "Invalid relative path"
        );
        let root = self.root.canonicalize()?;
        let mut path = root.clone();
        for c in self.rel.components() {
            path.push(c);
            ensure!(
                !path.symlink_metadata()?.is_symlink(),
                "Linked files require a direct selection"
            )
        }
        ensure!(
            path.is_file() && path.canonicalize()?.starts_with(root),
            "Unavailable output"
        );
        Ok(path)
    }
    fn unity_thumbnail(&self) -> bool {
        self.source == "Project"
            && self.review.is_none()
            && self.rel.starts_with("Assets")
            && matches!(
                self.extension().as_str(),
                "mat" | "prefab" | "anim" | "controller" | "asset"
            )
    }
    fn name(&self) -> String {
        self.rel
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }
    fn parent_submission(&self) -> Option<Self> {
        let r = self.review.as_ref()?;
        let primary = match r.status {
            ReviewStatus::Imported => r.destination.as_ref()?,
            ReviewStatus::Superseded => return None,
            _ => &r.path,
        };
        if self.rel == Path::new(primary) || self.root != r.worktree {
            return None;
        }
        Some(Self {
            root: r.worktree.clone(),
            rel: primary.clone().into(),
            source: "Review",
            review: self.review.clone(),
            expected_sha: None,
        })
    }
    fn decision_target(&self) -> Option<&ReviewItem> {
        self.review.as_deref().filter(|r| {
            r.status == ReviewStatus::Pending
                && self.rel == Path::new(&r.path)
                && self.root == r.worktree
                && self.source == "Review"
        })
    }
    fn attachment(&self, file: &studio_core::review::IncludedFile) -> Self {
        Self {
            root: self.root.clone(),
            rel: self.rel.with_file_name(&file.name),
            source: "Included file",
            review: self.review.clone(),
            expected_sha: None,
        }
    }
    fn same_submission(&self, next: &Item) -> bool {
        self.review.as_deref().zip(next.review.as_deref()).is_some_and(|(a,b)| {
            self.root==next.root && self.root==a.worktree && a.worktree==b.worktree
                && a.status==ReviewStatus::Pending && b.status==ReviewStatus::Pending
                && a.id==b.id && a.revision==b.revision && a.idea_id==b.idea_id
                && a.role==b.role && a.asset_id==b.asset_id && a.path==b.path && a.sha256==b.sha256
        })
    }
    fn id(&self) -> Option<i64> {
        self.review.as_ref().map(|r| r.id)
    }
    fn same(&self, b: &Self) -> bool {
        self.root == b.root && self.rel == b.rel && self.id() == b.id()
            && self.expected_sha == b.expected_sha
    }
    // Refresh follows the selected submission across a correction. A newer
    // same-named file from a different task is a separate approval.
    fn refreshed<'a>(&self, files: &'a [Self]) -> Option<&'a Self> {
        if let Some(exact) = files.iter().find(|it| it.same(self)) {
            return Some(exact);
        }
        let prior = self.review.as_deref()?;
        if !matches!(prior.status, ReviewStatus::Pending | ReviewStatus::SentBack) {
            return None;
        }
        files.iter().find(|it| {
            it.decision_target().is_some_and(|r| {
                r.role == prior.role
                    && r.worktree == prior.worktree
                    && r.idea_id == prior.idea_id
                    && r.path == prior.path
                    && (r.id == prior.id || r.revision > prior.revision)
            })
        })
    }
    fn recorded_comparison(&self) -> Option<(&'static str, &'static str)> {
        use studio_core::tool_preview::Kind;
        self.expected_sha.as_ref()?;
        [
            (Kind::TextureTileable, "Texture seam repair", "Source left · Repair right · 2 × 2 repeats"),
            (Kind::TextureUpscale, "Texture upscale", "Source left · Upscale right"),
            (Kind::LevelSketch, "Level sketch", "Source left · Interpreted tiles right"),
        ]
        .into_iter()
        .find(|(kind, _, _)| self.source == kind.source())
        .map(|(_, title, caption)| (title, caption))
    }
    fn preview_title(&self) -> String {
        let name = self.name();
        let Some(r) = self.review.as_deref() else {
            return name;
        };
        let asset = r.asset_id.as_deref().filter(|s| !s.is_empty());
        let title = format!("#{}  ·  {}  ·  r{}", r.id, name, r.revision);
        match asset {
            Some(id) => format!("{title}  ·  {id}"),
            None => title,
        }
    }
    fn extension(&self) -> String {
        self.rel
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase()
    }
    fn category(&self) -> &'static str {
        category(&self.rel)
    }
}
pub(super) fn category(path:&Path)->&'static str {
    let extension=path.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    match extension.as_str() {
            "png" | "jpg" | "jpeg" | "bmp" | "gif" | "tga" | "webp" | "tif" | "tiff" => "Image",
            "glb" | "gltf" | "fbx" => "3D",
            "wav" | "ogg" | "mp3" | "flac" => "Audio",
            "json" | "md" | "cs" | "shader" | "hlsl" | "uxml" | "uss" | "txt" | "csv" | "xml"
            | "log" => "Text",
            "mov" | "mp4" | "webm" => "Video",
            _ => "Unity",
    }
}
// A pending submission owns one queue row. Its included files stay reachable
// from the Inspector. Never fold equal filenames belonging to other worktrees.
fn group_pending(files: &mut Vec<Item>, reviews: &[ReviewItem], root: &Path) {
    let mut owned = std::collections::HashSet::new();
    for r in reviews.iter().filter(|r| r.status == ReviewStatus::Pending) {
        if r.worktree.canonicalize().ok().as_deref() != Some(root) {
            continue;
        }
        let primary = PathBuf::from(&r.path);
        if let Ok(set) = studio_core::review::included_files(r) {
            for file in set {
                owned.insert(primary.with_file_name(file.name));
            }
        }
        owned.insert(primary);
    }
    files.retain(|it| it.source != "Staging" || !owned.contains(&it.rel));
}

fn catalog(root: &Path) -> (Vec<Item>, bool) {
    scan_folders(
        root,
        &[
            ("_Staging", "Staging"),
            (".gamedev-studio/previews", "Tool preview"),
            ("Design", "Design"),
            ("Library/AgentBridge/shots", "Camera"),
            ("Assets", "Project"),
        ],
    )
}

pub(in crate::app) fn project_path(root: &Path, rel: &Path) -> Result<PathBuf> {
    Item {
        root: root.to_owned(),
        rel: rel.to_owned(),
        source: "Project",
        review: None,
        expected_sha: None,
    }
    .file()
}

pub(in crate::app) fn project_files(
    root: &Path,
    active: impl Fn() -> bool,
) -> Option<(Vec<PathBuf>, bool)> {
    let result = index::scan(root, &[("Assets", "Project")], index::PROJECT, active)?;
    let paths = result.paths.into_iter().map(|(_, path)| path).collect();
    Some((paths, result.partial))
}

fn scan_folders(root: &Path, folders: &[(&str, &'static str)]) -> (Vec<Item>, bool) {
    let result = index::scan(root, folders, index::REVIEW, || true)
        .expect("a synchronous Review scan cannot be cancelled");
    let items = result.paths.into_iter().map(|(source, rel)| Item {
        root: root.to_owned(),
        rel,
        source,
        review: None,
        expected_sha: None,
    }).collect();
    (items, result.partial)
}

#[derive(Clone, Copy)]
enum PixelSource {
    Image,
    Animation,
    UnityThumbnail,
    #[cfg(target_os = "macos")]
    MovieSample,
}

#[derive(Clone)]
struct Photo {
    edges: Option<[seams::Edge; 2]>,
    source: PixelSource,
    image: Arc<RenderImage>,
    width: u32,
    height: u32,
    name: String,
    alpha: bool,
}
const RECORDED_MEDIA_UNAVAILABLE: &str = "Recorded media preview unavailable · check the media and included files";

struct LevelPreview {
    map: Arc<crate::app::levelgen::LevelMap>,
    seed: u64,
    show_route: bool,
}

struct Loaded {
    archive: Option<tempfile::TempDir>,
    recorded_media: Option<versions::Media>,
    comparison: Option<comparison::Comparison>,
    shader_reference: Option<Photo>,
    exact_audio: Option<Arc<studio_media::player::audition::Clip>>,
    path: PathBuf,
    sha: String,
    bytes: u64,
    photo: Option<Photo>,
    sequence: Vec<(Photo, Duration)>,
    times: Vec<f64>,
    included: Vec<studio_core::review::IncludedFile>,
    text: Option<String>,
    json_report: Option<result_report::Document>,
    level: Option<LevelPreview>,
    caption: Option<String>,
    shader: Option<shader::Status>,
}
fn inspect(item: &Item) -> Result<Loaded> {
    inspect_active(item, || true)
}

#[derive(Clone)]
struct ShaderPair {
    baseline: Item,
    baseline_name: String,
    baseline_status: Option<shader::Status>,
    candidate: Item,
    candidate_name: String,
    candidate_status: Option<shader::Status>,
}

impl ShaderPair {
    fn load(&self, candidate: &mut Loaded, active: impl Fn() -> bool) -> Result<()> {
        let baseline = decode_output(&self.baseline, active)
            .context("Shader baseline changed or expired · render it again in Materials")?;
        let mut a = baseline.photo.context("Shader baseline could not be decoded")?;
        let b = candidate.photo.as_mut().context("Candidate could not be decoded")?;
        ensure!(
            (a.width, a.height) == (b.width, b.height),
            "Shader preview dimensions differ · render both with the same settings"
        );
        a.name = self.baseline_name.clone();
        b.name = self.candidate_name.clone();
        candidate.shader_reference = Some(a);
        Ok(())
    }
}
fn inspect_active(item: &Item, active: impl Fn() -> bool) -> Result<Loaded> {
    let mut data = decode_output(item, &active)?;
    data.comparison = comparison::Comparison::load(item, &data, &active)?;
    match versions::Media::closed_review(item, &data, &active) {
        Ok(media) => data.recorded_media = media,
        Err(_) => {
            ensure!(active(), "Selection changed");
            data.caption = Some(RECORDED_MEDIA_UNAVAILABLE.into());
        }
    }
    Ok(data)
}
fn decode_output(item: &Item, active: impl Fn() -> bool) -> Result<Loaded> {
    decode_bounded(item, active, file_report::LIMIT_MIB)
}

/// Decoded media only. The Project dock never owns submission state or a receipt.
pub(super) struct Sample {
    pub(super) image: Arc<RenderImage>,
    pub(super) delay: Duration,
    pub(super) seconds: f64,
}
pub(super) fn project_samples(
    root: &Path,
    rel: &Path,
    active: impl Fn() -> bool,
) -> Result<(Vec<Sample>, bool, String)> {
    let item = Item {
        root: root.to_owned(),
        rel: rel.to_owned(),
        source: "Project",
        review: None,
        expected_sha: None,
    };
    ensure!(
        rel.starts_with("Assets") && matches!(item.extension().as_str(), "gif" | "mp4" | "mov"),
        "Expected a local animation"
    );
    let loaded = decode_bounded(&item, active, 32)?;
    ensure!(!loaded.sequence.is_empty(), "No readable frames");
    let truncated = loaded.times.is_empty() && loaded.caption.is_some();
    let mut elapsed = Duration::ZERO;
    let mut samples = Vec::with_capacity(loaded.sequence.len());
    for (i, (photo, delay)) in loaded.sequence.into_iter().enumerate() {
        samples.push(Sample {
            image: photo.image,
            delay,
            seconds: loaded.times.get(i).copied().unwrap_or(elapsed.as_secs_f64()),
        });
        elapsed += delay;
    }
    Ok((samples, truncated, loaded.sha))
}

fn decode_bounded(item: &Item, active: impl Fn() -> bool, limit_mib: u64) -> Result<Loaded> {
    #[allow(unused_mut, unused_variables)]
    let file_report::Snapshot { path, mut file, bytes, input, sha } =
        file_report::read(item, &active, limit_mib, true)?;
    let picture = item.category() == "Image";
    let mut included = vec![];
    if let Some(r) = &item.review {
        if let Some(parent) = item.parent_submission() {
            let files = studio_core::review::included_files(r)?;
            ensure!(
                files
                    .iter()
                    .any(|f| parent.rel.with_file_name(&f.name) == item.rel
                        && f.sha256 == sha
                        && f.bytes == bytes),
                "Included file changed · request a new review"
            );
        } else {
            ensure!(r.sha256 == sha, "Submission changed · request a new review");
            if r.status == ReviewStatus::Pending {
                included = studio_core::review::verify_included_files(r)?;
                // The parent can be accepted without opening each sidecar.
                // Never offer import when a companion is only a pointer.
                for sidecar in included.iter().filter(|f| f.bytes <= 4096) {
                    ensure!(active(), "Selection changed");
                    let f = std::fs::File::open(item.attachment(sidecar).file()?)?;
                    let mut contents = Vec::new();
                    f.take(4097).read_to_end(&mut contents)?;
                    ensure!(
                        contents.len() as u64 == sidecar.bytes
                            && Sha256::digest(&contents)
                                .iter()
                                .map(|b| format!("{b:02x}"))
                                .collect::<String>()
                                == sidecar.sha256,
                        "Included file changed · request a new review"
                    );
                    ensure!(
                        studio_core::gitops::inspection::lfs_pointer(&contents).is_none(),
                        "Git LFS pointer only · restore {} and request a new submission",
                        sidecar.name
                    );
                }
            } else {
                // Use the original manifest for decided reviews, even if the
                // worktree now contains other files with similar names.
                included = studio_core::review::included_files(r)?;
            }
        }
    }
    let mut result = Loaded {
        archive: None,
        recorded_media: None,
        comparison: None,
        shader_reference: None,
        exact_audio: None,
        path,
        sha,
        bytes,
        photo: None,
        sequence: Vec::new(),
        times: Vec::new(),
        included,
        text: None,
        json_report: None,
        level: None,
        caption: None,
        shader: None,
    };
    #[cfg(target_os = "macos")]
    if matches!(item.extension().as_str(), "mp4" | "mov") {
        movie::extract(item, &mut result, &mut file, active)?;
        return Ok(result);
    }
    if item.expected_sha.is_some() && item.category() == "Audio" {
        result.exact_audio = Some(Arc::new(studio_media::player::audition::Clip::read_bytes(
            &result.path, input, active,
        )?));
    } else if picture && item.extension() == "gif" {
        use image::{AnimationDecoder, ImageDecoder};
        let mut decoder = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(input))?;
        let (width, height) = decoder.dimensions();
        let frame_bytes = u64::from(width) * u64::from(height) * 4;
        let budget = 64 * 1024 * 1024;
        ensure!(
            frame_bytes > 0 && frame_bytes <= budget,
            "GIF exceeds the 64 MiB frame budget"
        );
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(budget);
        decoder.set_limits(limits)?;
        let max_frames = (budget / frame_bytes).min(180) as usize;
        for frame in decoder.into_frames().take(max_frames + 1) {
            ensure!(active(), "Selection changed");
            if result.sequence.len() >= max_frames {
                result.caption = Some(format!("Preview limited to the first {max_frames} frames"));
                break;
            }
            let frame = frame?;
            let delay = Duration::from(frame.delay())
                .clamp(Duration::from_millis(16), Duration::from_secs(60));
            let mut rgba = frame.into_buffer();
            let mut alpha = false;
            for pixel in rgba.pixels_mut() {
                pixel.0.swap(0, 2);
                alpha |= pixel.0[3] < 255;
            }
            result.sequence.push((
                Photo {
                    edges: None,
                    source: PixelSource::Animation,
                    image: Arc::new(RenderImage::new(vec![image::Frame::new(rgba)])),
                    width,
                    height,
                    name: format!("{}   #{}", item.name(), result.sequence.len() + 1),
                    alpha,
                },
                delay,
            ));
        }
        result.photo = Some(
            result
                .sequence
                .first()
                .ok_or_else(|| anyhow::anyhow!("Empty GIF"))?
                .0
                .clone(),
        );
    } else if picture {
        let decode = || -> Result<Photo> {
            let fmt = image::ImageFormat::from_path(&result.path)?;
            let mut reader = image::ImageReader::with_format(std::io::Cursor::new(input), fmt);
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(16384);
            limits.max_image_height = Some(16384);
            limits.max_alloc = Some(160 * 1024 * 1024);
            reader.limits(limits);
            let decoded = reader.decode()?;
            let (width, height) = (decoded.width(), decoded.height());
            let mut rgba = if width > 4096 || height > 4096 {
                decoded.thumbnail(4096, 4096).into_rgba8()
            } else {
                decoded.into_rgba8()
            };
            let mut alpha = false;
            for pixel in rgba.pixels_mut() {
                pixel.0.swap(0, 2);
                alpha |= pixel.0[3] < 255
            }
            Ok(Photo {
                edges: seams::measure(rgba.as_raw(), rgba.width() as usize, rgba.height() as usize),
                source: PixelSource::Image,
                image: Arc::new(RenderImage::new(vec![image::Frame::new(rgba)])),
                width,
                height,
                name: item.name(),
                alpha,
            })
        };
        match decode() {
            Ok(p) => result.photo = Some(p),
            Err(_) => {
                result.caption = Some("Image could not be decoded within preview limits.".into())
            }
        }
    } else if crate::app::levelgen::is_saved_level(&item.rel) {
        use crate::app::levelgen::{LevelMap, SAVED_LEVEL_PREVIEW_LIMIT};
        if bytes > SAVED_LEVEL_PREVIEW_LIMIT {
            result.text = Some("Saved level exceeds the 1 MiB preview limit.".into());
        } else {
            match LevelMap::saved(&input) {
                Ok((map, seed)) => result.level = Some(LevelPreview {
                    map: Arc::new(map),
                    seed,
                    show_route: false,
                }),
                Err(_) => result.text = Some(
                    "Saved level could not be read. Check the layout format, grid size and heights."
                        .into(),
                ),
            }
        }
    } else if item.extension() == "json" {
        match result_report::Document::local(&input, bytes) {
            Ok(report) => result.json_report = Some(report),
            Err(reason) => result.text = Some(format!("Read-only JSON report unavailable\n{reason}")),
        }
    } else if item.category() == "Text" {
        let text = String::from_utf8_lossy(&input);
        result.text = Some(
            text.lines()
                .take(300)
                .map(|s| s.chars().take(500).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n"),
        );
        if bytes > 65536
            || text.lines().count() > 300
            || text.lines().any(|s| s.chars().count() > 500)
        {
            result.caption =
                Some("Excerpt · first 300 lines, 500 characters each, up to 64 KiB".into())
        }
    }
    Ok(result)
}

#[derive(Default)]
pub(super) struct Browser {
    pub(super) root: Option<PathBuf>,
    pub(super) previous: Option<Tab>,
    presentation: presentation::Presentation,
    files: Vec<Item>,
    chosen: Option<Item>,
    exact_on_scan: bool,
    loading: bool,
    limited: bool,
    loaded: Option<Loaded>,
    level_route_focus: Option<gpui::FocusHandle>,
    report: file_report::State,
    importer_check: importer_check::State,
    error: Option<String>,
    pending: Option<Arc<()>>,
    receipts: std::collections::HashMap<i64, ImportReceipt>,
    latest_import: Option<i64>,
    decision_notice: Option<String>,
    media_current: bool,
    scan: bool,
    tool_set: bool,
    saved_vfx_times: Vec<f64>,
    vfx_loading: bool,
    vfx_playback: Option<vfx_playback::Playback>,
    atlas: atlas::State,
    motion: motion::State,
    local_motion_files: Option<tempfile::TempDir>,
    sprite_task: Option<studio_core::engine::recorded_sprite::SpriteTask>,
    sheet_install: sheet_install::State,
    reference: Option<Photo>,
    shader_pair: Option<ShaderPair>,
    shader_capture_status: Option<shader::Status>,
    dialogue_take: Option<DialogueTake>,
    repeat: repeat::Repeat,
    channels: channels::Channels,
    crisp: bool,
    #[cfg(debug_assertions)]
    cell_counts: std::rc::Rc<std::cell::Cell<[usize; 2]>>,
    zoom: f32,
    offset: (f32, f32),
    split: f32,
    drag: Option<(f32, f32, bool)>,
    origin: std::rc::Rc<std::cell::Cell<(f32, f32)>>,
    probe: Option<(f32, f32)>,
    picked: Option<probe::Pick>,
    show_details: bool,
    background: usize,
    filter: usize,
    request: Option<Arc<()>>,
    task: Option<Arc<()>>,
    viewer: Option<Entity<AssetPreview>>,
    decision_visit: Arc<()>,
    browser_visit: Arc<()>,
    #[cfg(debug_assertions)]
    order_hits: order_input::Hits,
    pub(super) confirm: bool,
    frame: usize,
    advance_at: Option<Instant>,
    linked_clip: bool,
    feedback: Option<Entity<TextInput>>,
}
impl Browser {
    pub(super) fn text_focused(&self, window: &Window, cx: &gpui::App) -> bool {
        self.feedback.as_ref().is_some_and(|input| {
            input.read(cx).focus_handle().is_focused(window)
        }) || self.motion.notes.focus_in_note(window, cx)
    }

    pub(super) fn inspecting_forge(&self) -> bool {
        self.tool_set && self.previous == Some(Tab::Forge)
    }

    #[cfg(debug_assertions)]
    pub(super) fn linked_frame(&self) -> Option<usize> {
        self.linked_clip.then_some(self.frame)
    }
    pub(super) fn return_view(&self, project: &mut project::Browser, cx: &mut Context<StudioApp>) {
        let (Some(item), Some(data)) = (&self.chosen, &self.loaded) else { return };
        if item.source != "Project" || item.review.is_some() || Some(&item.root) != self.root.as_ref() {
            return;
        }
        if self.linked_clip {
            project.restore_frame(&item.rel, &data.sha, self.frame);
        } else if let (Some(dock), Some(view)) = (
            project.model(&item.rel, &data.sha),
            self.viewer.as_ref().and_then(|v| v.read(cx).model_view()),
        ) {
            dock.update(cx, |p, cx| p.restore_orbit(&view, cx));
        }
    }
    #[cfg(debug_assertions)]
    pub(super) fn model_wireframe(&self, cx: &gpui::App) -> bool {
        self.viewer.as_ref().is_some_and(|v| v.read(cx).wireframe())
    }
    #[cfg(debug_assertions)]
    pub(super) fn model_sample(&self, cx: &gpui::App) -> (f32, f32) {
        match self.viewer.as_ref().map(|v| v.read(cx).review_sample()) {
            Some(("mesh", yaw, zoom)) => (yaw, zoom),
            _ => (0., 0.),
        }
    }
    #[cfg(debug_assertions)]
    pub(super) fn has_unity_thumbnail(&self) -> bool {
        self.loaded.as_ref().is_some_and(|l| {
            l.photo.is_some()
                && l.caption
                    .as_ref()
                    .is_some_and(|c| c.starts_with("Unity thumbnail"))
        })
    }
    #[cfg(debug_assertions)]
    pub(super) fn lab_audio_source(&self, cx: &gpui::App) -> (Option<String>, &'static str, f32, f32, usize) {
        let name = self.chosen.as_ref().filter(|it| it.source == "Music stems").map(|it| it.name());
        let (kind, duration, state) = self.viewer.as_ref().map(|v| v.read(cx).review_sample()).unwrap_or(("none",0.,0.));
        (name, kind, duration, state, self.files.len())
    }
    #[cfg(debug_assertions)]
    pub(super) fn selected_project_file(&self) -> Option<String> {
        self.chosen
            .as_ref()
            .filter(|it| it.source == "Project")
            .map(|it| it.name())
    }
    fn choose(&mut self, item: Item, cx: &mut Context<StudioApp>) {
        if self.chosen.as_ref().and_then(Item::id) != item.id() {
            self.feedback = None;
        }
        if item.id().is_some() && self.feedback.is_none() {
            self.feedback = Some(cx.new(|cx| TextInput::new(cx, "Describe a revision…", true)));
        }
        self.chosen = Some(item);
    }

    fn reset(&mut self) {
        self.picked = None;
        self.probe = None;
        self.zoom = 1.;
        self.offset = (0., 0.);
        self.split = 0.5;
        self.drag = None;
    }
    fn release(&mut self, cx: &mut Context<StudioApp>) {
        self.channels.clear(cx);
        self.level_route_focus = None;
        self.atlas = Default::default();
        self.sheet_install = Default::default();
        self.report = Default::default();
        self.importer_check.clear(cx);
        self.picked = None;
        self.probe = None;
        if let Some(viewer) = self.viewer.take() {
            viewer.update(cx, |p, cx| p.clear(cx))
        }
        if let Some(mut output) = self.loaded.take() {
            if let Some(baseline) = output.shader_reference.take() {
                cx.drop_image(baseline.image, None);
            }
            if let Some(current) = output.comparison.take().and_then(|v| v.current) {
                cx.drop_image(current.image, None);
            }
            if output.sequence.is_empty() {
                if let Some(p) = output.photo.take() {
                    output.sequence.push((p, Duration::ZERO))
                }
            }
            for (p, _) in output.sequence {
                if !self
                    .reference
                    .as_ref()
                    .is_some_and(|r| Arc::ptr_eq(&r.image, &p.image))
                {
                    cx.drop_image(p.image, None)
                }
            }
        }
        self.advance_at = None;
        self.vfx_loading = false;
        self.vfx_playback = None;
        self.motion.reset();
        self.media_current = false;
        self.linked_clip = false;
        self.frame = 0;
        self.request = None;
        self.error = None;
        self.loading = false;
        self.confirm = false;
        self.decision_visit = Arc::new(());
        #[cfg(debug_assertions)]
        { self.order_hits = Default::default(); }
    }
    fn leave_tool_set(&mut self, cx: &mut Context<StudioApp>) {
        if self.tool_set {
            let previous = self.previous;
            self.close(cx);
            self.previous = previous;
        }
    }

    fn saved_vfx_sample(&self, item: &Item) -> Option<(usize, f64)> {
        if self.saved_vfx_times.is_empty() {
            return None;
        }
        let index = self.files.iter().position(|file| file.same(item))?;
        index.checked_sub(1).and_then(|i| self.saved_vfx_times.get(i)).map(|time| (index, *time))
    }

    fn recorded_animation_frames(&self) -> bool {
        self.tool_set && self.chosen.as_ref().is_some_and(|item| {
            item.source == studio_core::tool_preview::Kind::AnimationFrames.source()
                && item.expected_sha.is_some()
        })
    }

    fn adjacent_recorded_frame(&self, next: bool) -> Option<Item> {
        let current = self.chosen.as_ref()?;
        let frames: Vec<_> = self.files.iter().filter(|item| self.filtered(item)).collect();
        let index = frames.iter().position(|item| item.same(current))?;
        (frames.len() > 1).then(|| frames[adjacent_output(index, frames.len(), next)].clone())
    }

    pub(super) fn close(&mut self, cx: &mut Context<StudioApp>) {
        self.release(cx);
        if let Some(p) = self.reference.take() {
            cx.drop_image(p.image, None)
        }
        *self = Default::default();
    }

    pub(super) fn return_tab(&self) -> Tab {
        self.previous.filter(|&tab| tab != Tab::Review).unwrap_or(Tab::Home)
    }

    fn tool_set_origin(&self, current: Tab) -> Tab {
        if current == Tab::Review { self.return_tab() } else { current }
    }

    pub(super) fn playback(&mut self, cmd: Command) {
        if self.pending.is_some() || self.confirm || self.loading {
            return;
        }
        if !self.media_current && self.atlas.command(cmd, Instant::now()) {
            return;
        }
        let n = self.loaded.as_ref().map_or(0, |l| l.sequence.len());
        if n < 2 {
            return;
        }
        match cmd {
            Command::PreviewPlayback => {
                if let Some(playback) = self.vfx_playback.as_mut() {
                    let now = Instant::now();
                    if playback.player.playing() {
                        playback.player.pause(now);
                    } else {
                        playback.player.start(now);
                    }
                    return;
                }
                self.advance_at = if self.advance_at.is_some() {
                    None
                } else {
                    Some(Instant::now())
                }
            }
            Command::Branch(next) => {
                self.seek_sample((self.frame + if next { 1 } else { n - 1 }) % n)
            }
            _ => {}
        }
    }
    fn seek_sample(&mut self, index: usize) {
        if self
            .loaded
            .as_ref()
            .is_some_and(|l| index < l.sequence.len())
        {
            self.advance_at = None;
            self.frame = index;
            if let Some(playback) = self.vfx_playback.as_mut() {
                playback.player.seek(playback.timeline.start(index + 1));
            }
            self.advance(0);
        }
    }
    fn advance(&mut self, delta: usize) {
        let Some(l) = &mut self.loaded else { return };
        if l.sequence.is_empty() {
            return;
        }
        self.frame = (self.frame + delta) % l.sequence.len();
        let (p, delay) = &l.sequence[self.frame];
        l.photo = Some(p.clone());
        if self.advance_at.is_some() {
            self.advance_at = Some(Instant::now() + *delay);
        }
    }
    pub(super) fn animate(
        &mut self,
        motion_window: Option<gpui::AnyWindowHandle>,
        cx: &mut Context<StudioApp>,
    ) {
        let now = Instant::now();
        let motion_changed = self.animate_motion(motion_window, now);
        let pose_changed = !self.media_current && self.atlas.advance(now);
        let mut sequence_changed = false;
        if let Some(playback) = self.vfx_playback.as_ref() {
            if let Some((sample, _)) = playback.player.tick(&playback.timeline, now) {
                if self.frame != sample - 1 {
                    self.frame = sample - 1;
                    self.advance(0);
                    sequence_changed = true;
                }
            }
        } else if self.advance_at.is_some_and(|t| now >= t) {
            self.advance(1);
            sequence_changed = true;
        }
        if pose_changed || sequence_changed || motion_changed {
            cx.notify();
        }
    }
    fn sequence_playing(&self) -> bool {
        self.advance_at.is_some() || self.vfx_playback.as_ref().is_some_and(|vfx| vfx.player.playing())
    }

    fn filtered(&self, item: &Item) -> bool {
        match self.filter {
            1 => item
                .review
                .as_ref()
                .is_some_and(|r| r.status == ReviewStatus::Pending),
            2 => item.category() == "Image",
            3 => item.category() == "3D",
            4 => item.category() == "Audio",
            5 => item.category() == "Video",
            _ => true,
        }
    }
}
#[derive(Clone)]
pub(in crate::app) struct OutputScope {
    root: PathBuf,
    studio: Option<std::sync::Weak<studio_core::engine::Studio>>,
    visit: std::sync::Weak<()>,
}

impl LevelPreview {
    fn view(
        &self,
        focus: Option<&gpui::FocusHandle>,
        scope: &Option<OutputScope>,
        height: f32,
        cx: &Context<StudioApp>,
    ) -> impl IntoElement {
        let (width, cells_high) = self.map.dimensions();
        let mut controls = row().flex_wrap().gap_2();
        if let Some(steps) = self.map.route_steps() {
            controls = controls.child(label(format!("Spawn → goal · {steps} steps")));
            if let (Some(focus), Some(scope)) = (focus, scope.clone()) {
                let snapshot = Arc::downgrade(&self.map);
                controls = controls.child(crate::app::levelgen::route_button(
                    "output-level-route", self.show_route, focus,
                    move |app, window, cx| {
                        if !scope.reviewing(app)
                            || !app.editor_visible()
                            || !app.editor_unobstructed()
                            || !window.is_window_active()
                            || cx.active_window() != Some(window.window_handle())
                        {
                            return;
                        }
                        let panel = &mut app.editor.outputs;
                        if panel.scan || panel.loading || panel.confirm || panel.pending.is_some() {
                            return;
                        }
                        if let Some(level) = panel.loaded.as_mut()
                            .and_then(|loaded| loaded.level.as_mut())
                            .filter(|level| snapshot.ptr_eq(&Arc::downgrade(&level.map)))
                        {
                            level.show_route = !level.show_route;
                            cx.notify();
                        }
                    }, cx,
                ));
            }
        } else {
            controls = controls.child(label("No reachable spawn-to-goal route."));
        }
        div()
            .id("output-level-map")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_2()
            .child(label(format!("Saved level · {width} × {cells_high} · seed {}", self.seed)))
            .child(controls)
            .child(self.map.clone().view(self.show_route, (height - 66.).max(110.)))
    }
}

impl OutputScope {
    pub(in crate::app) fn capture(app: &StudioApp) -> Option<Self> {
        Some(Self {
            root: app.output_root()?,
            studio: app.backend.studio().as_ref().map(Arc::downgrade),
            visit: Arc::downgrade(&app.editor.outputs.browser_visit),
        })
    }

    pub(in crate::app) fn current(&self, app: &StudioApp) -> bool {
        app.output_root().as_ref() == Some(&self.root)
            && self.visit.ptr_eq(&Arc::downgrade(&app.editor.outputs.browser_visit))
            && match (&self.studio, app.backend.studio()) {
                (Some(expected), Some(current)) => expected.ptr_eq(&Arc::downgrade(&current)),
                (None, None) => true,
                _ => false,
            }
    }

    fn reviewing(&self, app: &StudioApp) -> bool {
        app.tab == Tab::Review && self.current(app)
    }

    fn click<F>(
        scope: &Option<Self>,
        cx: &Context<StudioApp>,
        apply: F,
    ) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static + use<F>
    where
        F: Fn(&mut StudioApp, &mut Window, &mut Context<StudioApp>) + 'static,
    {
        let scope = scope.clone();
        let app = cx.weak_entity();
        move |_, window, cx| {
            let _ = app.update(cx, |app, cx| {
                if scope.as_ref().is_some_and(|scope| scope.reviewing(app)) {
                    apply(app, window, cx);
                }
            });
        }
    }

    // These controls can activate from the keyboard as well as pointer input.
    // Expire them whenever the displayed file changes, even within one set.
    fn inspect<F>(
        scope: &Option<Self>,
        browser: &Browser,
        cx: &Context<StudioApp>,
        apply: F,
    ) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static + use<F>
    where
        F: Fn(&mut StudioApp, &mut Window, &mut Context<StudioApp>) + 'static,
    {
        let visit = Arc::downgrade(&browser.decision_visit);
        let scope = scope.clone();
        let app = cx.weak_entity();
        move |event, window, cx| {
            let _ = app.update(cx, |app, cx| {
                let outputs = &app.editor.outputs;
                if scope.as_ref().is_some_and(|scope| scope.reviewing(app))
                    && !outputs.confirm
                    && outputs.pending.is_none()
                    && visit.ptr_eq(&Arc::downgrade(&outputs.decision_visit))
                    && (!matches!(event, gpui::ClickEvent::Keyboard(_))
                        || window.is_window_active() && app.editor_unobstructed())
                {
                    apply(app, window, cx);
                }
            });
        }
    }
}

#[cfg(debug_assertions)]
impl StudioApp {
    pub(in crate::app) fn lab_loaded_output(&self, name: &str, source: &str) -> bool {
        let b = &self.editor.outputs;
        self.tab == Tab::Review && b.loaded.is_some() && b.chosen.as_ref().is_some_and(|item| {
            item.rel == Path::new(name) && item.source == source && item.review.is_none()
        })
    }

    pub(in crate::app) fn lab_rejected_capture(&self) -> bool {
        self.tab == Tab::Review && self.editor.outputs.loaded.is_none()
            && self.editor.outputs.error.as_ref().is_some_and(|text| text.starts_with("Recorded capture file changed"))
    }

    #[cfg(debug_assertions)]
    pub(in crate::app) fn lab_shader_pair(&self, baseline: &Path) -> Option<(PathBuf, String)> {
        let b = &self.editor.outputs;
        let pair = b.shader_pair.as_ref()?;
        if std::env::var("MAGS_CHECK_SHADER_STATUS").as_deref() == Ok("1")
            && [&pair.baseline_status, &pair.candidate_status]
                .into_iter()
                .any(|status| !status.as_ref().is_some_and(shader::Status::lab_clean_urp_metal))
        {
            return None;
        }
        let loaded = b.loaded.as_ref()?;
        let candidate = loaded.photo.as_ref()?;
        let before = loaded.shader_reference.as_ref()?;
        (self.tab == Tab::Review && self.editor.still.is_some() && self.editor.review_with_scene()
            && pair.baseline.rel == baseline && b.reference_photo(candidate).is_some()
            && before.image.as_bytes(0)? != candidate.image.as_bytes(0)?)
            .then(|| (pair.candidate.rel.clone(), loaded.sha.clone()))
    }

    #[cfg(debug_assertions)]
    pub(in crate::app) fn lab_shader_showing(&self, split: f32) -> bool {
        let b = &self.editor.outputs;
        self.tab == Tab::Review
            && self.editor.review_with_scene()
            && b.loaded.as_ref().is_some_and(|l| l.shader_reference.is_some())
            && b.split == split
    }

    #[cfg(debug_assertions)]
    pub(in crate::app) fn lab_shader_rejected_baseline(&self) -> bool {
        self.tab == Tab::Review && self.editor.outputs.loaded.is_none()
            && self.editor.outputs.error.as_ref().is_some_and(|e| e.starts_with("Shader baseline changed"))
    }

    pub(in crate::app) fn lab_tool_set(
        &self,
        paths: &[PathBuf],
        selection: usize,
        source: &str,
    ) -> Option<(std::sync::Weak<()>, String)> {
        let b = &self.editor.outputs;
        let root = b.root.as_ref()?;
        let loaded = b.loaded.as_ref()?;
        if self.tab != Tab::Review
            || !b.tool_set
            || b.files.len() != paths.len()
            || !b.files.iter().zip(paths).all(|(item, path)|
                item.root == *root && root.join(&item.rel) == *path
                    && item.source == source && item.review.is_none())
            || !b.chosen.as_ref().is_some_and(|item| b.files.get(selection).is_some_and(|v| item.same(v)))
            || loaded.photo.is_none()
            || (self.editor.cached.is_none() && self.editor.still.is_none())
            || !self.editor.review_with_scene()
        {
            return None;
        }
        Some((Arc::downgrade(&b.decision_visit), loaded.sha.clone()))
    }

    pub(in crate::app) fn lab_project_output_catalog(&self) -> bool {
        let b = &self.editor.outputs;
        self.tab == Tab::Review && !b.tool_set && !b.scan && !b.loading
            && self.editor.review_with_scene()
            && b.files.iter().any(|item| {
                item.source == "Camera" && item.rel == Path::new("Library/AgentBridge/shots/saved.png")
            })
            && b.files.iter().all(|item| item.source != "Material maps")
    }

    pub(in crate::app) fn lab_output_browser_empty(&self) -> bool {
        let b = &self.editor.outputs;
        b.root.is_none() && b.files.is_empty() && b.chosen.is_none() && b.loaded.is_none()
            && b.viewer.is_none() && b.request.is_none() && b.task.is_none()
    }
}

impl StudioApp {
    pub(in crate::app) fn output_root(&self) -> Option<PathBuf> {
        self.editor
            .lab
            .clone()
            .or_else(|| self.backend.studio().map(|s| s.paths.root.clone()))
    }
    fn scan_outputs(&mut self, prefer: Option<PathBuf>, cx: &mut Context<Self>) {
        self.editor.outputs.leave_tool_set(cx);
        let Some(scope) = OutputScope::capture(self) else {
            return;
        };
        let root = scope.root.clone();
        let studio = self
            .backend
            .studio()
            .filter(|s| self.editor.lab.is_none() && s.paths.root == root);
        #[cfg(debug_assertions)]
        let sample = self.editor.lab.is_some() && std::env::var_os("MAGS_REVIEW_FIXTURE").is_some();
        let b = &mut self.editor.outputs;
        b.scan = true;
        b.root = Some(root.clone());
        let token = Arc::new(());
        b.task = Some(token.clone());
        cx.spawn(async move |this, cx| {
            let (mut files, limit, review, receipts) = cx
                .background_executor()
                .spawn(async move {
                    let path = root.canonicalize().unwrap_or(root);
                    let (mut files, limit) = catalog(&path);
                    let mut review = studio.as_ref()
                        .and_then(|s| s.db.review_items(None).ok())
                        .unwrap_or_default()
                        .into_iter()
                        .rev()
                        .filter(|r| r.status != ReviewStatus::Superseded)
                        .collect::<Vec<_>>();
                    #[allow(unused_mut)]
                    let mut receipts = receipts::read(studio.as_ref().map(|s| &s.db), &review);
                    #[cfg(debug_assertions)]
                    if sample && review.is_empty() {
                        if texture_impact::input::enabled() {
                            match texture_impact::input::fixture(&path) {
                                Ok(row) => review.push(row),
                                Err(_) => eprintln!("MAGS_TEXTURE_BLOCKED fixture"),
                            }
                        } else if std::env::var_os("MAGS_CHECK_FILE_REPORT").is_some() {
                            match file_report::input::fixture(&path) {
                                Ok(rows) => review = rows,
                                Err(_) => eprintln!("MAGS_REPORT_BLOCKED fixture"),
                            }
                        } else if std::env::var_os("MAGS_CHECK_RECEIPT").is_some() {
                            match receipts::fixture(&path) {
                                Ok((rows, saved)) => {
                                    review = rows;
                                    receipts = saved;
                                }
                                Err(_) => eprintln!("MAGS_REVIEW receipt fixture unavailable"),
                            }
                        } else {
                            match review_fixture(&path) {
                                Ok(row) => review.push(row),
                                Err(_) => eprintln!("MAGS_REVIEW fixture unavailable"),
                            }
                        }
                    }
                    review.sort_by_key(|r| r.status != ReviewStatus::Pending);
                    group_pending(&mut files, &review, &path);
                    (files, limit, review, receipts)
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                if !scope.reviewing(s) {
                    return;
                }
                let b = &mut s.editor.outputs;
                if !b.task.as_ref().is_some_and(|t| Arc::ptr_eq(t, &token)) {
                    return;
                }
                let mut list: Vec<_> = review
                    .into_iter()
                    .map(|r| {
                        let rel = if r.status == ReviewStatus::Imported {
                            r.destination.clone().unwrap_or_else(|| r.path.clone())
                        } else {
                            r.path.clone()
                        };
                        Item {
                            root: r.worktree.clone(),
                            rel: rel.into(),
                            source: "Review",
                            review: Some(Box::new(r)),
                            expected_sha: None,
                        }
                    })
                    .collect();
                list.append(&mut files);
                b.files = list;
                b.receipts = receipts;
                b.scan = false;
                b.limited = limit;
                let from_project = prefer.is_some();
                let exact = std::mem::take(&mut b.exact_on_scan);
                let select = if let Some(p) = prefer {
                    // A Project card names an exact file. A same-path review from
                    // a role worktree must never replace the file the user chose.
                    let chosen = b
                        .files
                        .iter()
                        .find(|it| it.source == "Project" && it.rel == p)
                        .cloned();
                    chosen.or_else(|| {
                        let root = b.root.clone()?;
                        if !p.starts_with("Assets") {
                            return None;
                        }
                        let item = Item {
                            root,
                            rel: p,
                            source: "Project",
                            review: None,
                            expected_sha: None,
                        };
                        b.files.insert(0, item.clone());
                        Some(item)
                    })
                } else if exact {
                    b.chosen.as_ref()
                        .and_then(|old| b.files.iter().find(|item| item.id() == old.id()))
                        .cloned()
                } else {
                    b.chosen
                        .as_ref()
                        .and_then(|old| old.refreshed(&b.files))
                        .or_else(|| b.files.iter().find(|it| b.filtered(it)))
                        .cloned()
                };
                if let Some(it) = select {
                    s.open_output(it, from_project, cx)
                } else {
                    b.release(cx);
                    b.chosen = None;
                    if exact {
                        b.error = Some("This revision is unavailable or superseded. Open the current submission from its task.".into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn refresh_outputs(&mut self, cx: &mut Context<Self>) {
        if let Some(checkouts) = self.backend.studio()
            .and_then(|studio| studio.db.review_revision_checkouts().ok())
        {
            self.revising_checkouts = checkouts;
        }
        let browser = &self.editor.outputs;
        if !browser.tool_set {
            self.scan_outputs(None, cx);
            return;
        }

        let chosen = browser.chosen.as_ref()
            .and_then(|selected| browser.files.iter().find(|item| item.same(selected)))
            .or_else(|| browser.files.iter().find(|item| browser.filtered(item)))
            .cloned();
        if let Some(item) = chosen {
            self.select_output(item, cx);
            cx.notify();
        }
    }

    fn select_output(&mut self, it: Item, cx: &mut Context<Self>) {
        self.open_output(it, false, cx);
    }
    fn open_output(&mut self, it: Item, from_project: bool, cx: &mut Context<Self>) {
        let Some(scope) = OutputScope::capture(self) else {
            return;
        };
        let b = &mut self.editor.outputs;
        // Carry only a presentation preference, never a decision or loaded
        // bytes. Even a change to a retained importer invalidates the order.
        let previous_plan = b.chosen.as_ref().filter(|previous|previous.same_submission(&it))
            .and_then(|_|b.loaded.as_ref()?.comparison.as_ref())
            .filter(|c|c.impact_first).map(|c|c.plan.clone());
        let receipt = it.id().and_then(|id| b.receipts.get(&id)).cloned();
        let shader_pair = b.shader_pair.as_ref().filter(|p| p.candidate.same(&it)).cloned();
        let follow_archive = b.loaded.as_ref().is_some_and(|loaded| loaded.archive.is_some())
            && b.chosen.as_ref().is_some_and(|before| before.id() == it.id() && before.rel != it.rel);
        b.release(cx);
        b.reset();
        if b.reference.is_none() {
            b.repeat = repeat::Repeat::Single;
            b.crisp = false;
        }
        b.loading = true;
        b.choose(it.clone(), cx);
        let token = Arc::new(());
        let current = Arc::downgrade(&token);
        b.request = Some(token);
        let project_root = scope.root.clone();
        let review_db = scope.studio.as_ref().and_then(std::sync::Weak::upgrade)
            .map(|studio| studio.db.clone());
        cx.spawn(async move |this, cx| {
            let input = it.clone();
            let worker = current.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let mut selection = receipts::inspect_selection(
                        &input, receipt.as_ref(), follow_archive, || worker.strong_count() > 0,
                    )?;
                    if let (Some(pair), file_report::Selection::Loaded(data)) = (&shader_pair, &mut selection) {
                        pair.load(data, || worker.strong_count() > 0)?;
                    }
                    if let (Some(db), Some(review), file_report::Selection::Loaded(data)) =
                        (review_db.as_ref(), input.decision_target(), &mut selection)
                    {
                        if let Some(comparison) = data.comparison.as_mut() {
                            comparison.unity = importer_check::saved(db, review, &comparison.plan);
                        }
                    }
                    let atlas = input.review.as_deref()
                        .filter(|review| input.source == "Review" && input.parent_submission().is_none()
                            && review.auto_report.get("recordedSpriteAtlas").is_some())
                        .map(|review| match &selection {
                            file_report::Selection::Loaded(data) if data.sha == review.sha256 =>
                                studio_core::tool_preview::review_atlas(&project_root, review).ok().flatten(),
                            _ => None,
                        });
                    Ok::<_, anyhow::Error>((selection, atlas))
                })
                .await;
            let _ = this.update(cx, |s, cx| {
                if !scope.reviewing(s) {
                    return;
                }
                let b = &mut s.editor.outputs;
                if !b
                    .request
                    .as_ref()
                    .is_some_and(|t| current.ptr_eq(&Arc::downgrade(t)))
                {
                    return;
                }
                b.loading = false;
                match result {
                    Ok((file_report::Selection::Oversized(bytes), _)) => {
                        b.report.oversized = Some(bytes);
                        b.error = Some(format!("Over {} MiB · file contents unchecked", file_report::LIMIT_MIB));
                    }
                    Ok((file_report::Selection::Loaded(mut data), atlas)) => {
                        if let Some(atlas) = atlas {
                            b.atlas = atlas::State::new(atlas);
                        }
                        if let Some(comparison)=data.comparison.as_mut() {
                            comparison.impact_first=previous_plan.as_ref()==Some(&comparison.plan);
                        }
                        let review = it
                            .review
                            .as_ref()
                            .filter(|_| it.parent_submission().is_none());
                        let kind = review.map(|r| r.kind).or(match it.category() {
                            "3D" => Some(AssetKind::Model),
                            "Audio" => Some(AssetKind::Audio),
                            _ => None,
                        });
                        // A reviewed model must never reopen a mutable staging folder
                        // after the snapshot worker rejected a linked file.
                        let preview = data.comparison.as_ref().and_then(|c| c.media.proposed())
                            .or_else(|| data.recorded_media.as_ref().and_then(versions::Media::proposed));
                        let blocked = data.comparison.is_some() && preview.is_none()
                            && matches!(it.extension().as_str(), "glb" | "gltf");
                        if let Some(kind) =
                            kind.filter(|k| {
                                let verified_source = it.review.as_ref().is_none_or(|r| {
                                    r.status == ReviewStatus::Pending || data.recorded_media.is_some()
                                });
                                verified_source && !blocked && data.photo.is_none() && it.can_render(*k)
                            })
                        {
                            let viewer = cx.new(|_| AssetPreview::in_review());
                            let previews = review.filter(|r| r.status == ReviewStatus::Pending)
                                .map(|r| r.previews.clone()).unwrap_or_default();
                            let report = review.map(|r| r.auto_report.clone()).unwrap_or_default();
                            let path = preview.unwrap_or(&data.path).to_owned();
                            let model = if from_project && it.source == "Project" && it.review.is_none()
                                && kind == AssetKind::Model && Some(&it.root) == b.root.as_ref()
                            {
                                s.editor.project.model(&it.rel, &data.sha)
                                    .and_then(|v| v.read(cx).model_view())
                            } else {
                                None
                            };
                            viewer.update(cx, |p, cx| {
                                if let Some(view) = model {
                                    p.open_model(path, view, cx);
                                } else if let Some(clip) = &data.exact_audio {
                                    p.open_verified_audio(path, clip.clone(), cx);
                                } else {
                                    let audio_reference = data.comparison.as_ref()
                                        .and_then(|c| c.media.pair.as_ref())
                                        .filter(|pair| kind == AssetKind::Audio && pair.kind == kind)
                                        .map(|pair| pair.path(true).to_owned());
                                    p.load_with_reference(path, kind, previews, report, audio_reference, preview.is_some(), cx);
                                }
                            });
                            if kind == AssetKind::Model {
                                cx.subscribe(&viewer, |app, source, _: &crate::preview::ModelViewChanged, cx| {
                                    if app.editor.outputs.viewer.as_ref() == Some(&source) {
                                        if let Some(change) = app.editor.outputs.loaded.as_mut()
                                            .and_then(|loaded| loaded.comparison.as_mut())
                                        {
                                            change.media.observe_geometry(source.read(cx));
                                        }
                                        cx.notify();
                                    }
                                }).detach();
                            }
                            b.viewer = Some(viewer);
                        }
                        // Keep the sampled position only when both decoders read the
                        // same bytes of the selected Project file. Never start playback.
                        let position = if from_project && it.source == "Project"
                            && it.review.is_none() && !data.sequence.is_empty()
                            && Some(&it.root) == b.root.as_ref()
                        {
                            s.editor.project.clip_frame(&it.rel, &data.sha)
                        } else {
                            None
                        };
                        b.level_route_focus = data.level.as_ref()
                            .map(|_| cx.focus_handle().tab_index(0).tab_stop(true));
                        b.loaded = Some(data);
                        motion::hydrate_notes(b, cx);
                        if let Some(index) = position {
                            b.seek_sample(index);
                            b.linked_clip = true;
                        }
                        // The user explicitly opened this asset from Project. Never ask
                        // the Editor about a staged file or a list's default selection.
                        if from_project && it.unity_thumbnail() && s.tab == Tab::Review {
                            s.fetch_thumbnail(cx);
                        }
                    }
                    Err(e) => {
                        b.error = Some(if e.downcast_ref::<std::io::Error>().is_some() {
                            "File unavailable · refresh the list".into()
                        } else {
                            e.to_string()
                        })
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn show_outputs(&mut self, prefer: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.tab != Tab::Review {
            self.editor.outputs.previous = Some(self.tab);
        }
        self.tab = Tab::Review;
        self.editor.release();
        self.editor.maximized = false;
        self.editor.outputs.filter = 0;
        self.scan_outputs(prefer, cx);
        cx.notify();
    }
    fn pick_outputs(&mut self, cx: &mut Context<Self>) {
        let Some(scope) = OutputScope::capture(self) else {
            return;
        };
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Preview files".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update(cx, |s, cx| {
                    if !scope.reviewing(s) {
                        return;
                    }
                    let b = &mut s.editor.outputs;
                    b.task = None;
                    b.scan = false;
                    b.filter = 0;
                    let mut first = None;
                    for p in paths.into_iter().take(128).rev() {
                        let (Some(root), Some(name)) = (p.parent(), p.file_name()) else {
                            continue;
                        };
                        let it = Item {
                            root: root.to_owned(),
                            rel: name.into(),
                            review: None,
                            expected_sha: None,
                            source: "Local file",
                        };
                        if !b.files.iter().any(|other| it.same(other)) {
                            b.files.insert(0, it.clone())
                        }
                        first = Some(it);
                    }
                    if let Some(it) = first {
                        s.select_output(it, cx)
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

fn tool(id: &'static str, title: impl Into<SharedString>, active: bool) -> gpui::Stateful<Div> {
    row()
        .id(id)
        .h(px(25.))
        .px_2()
        .rounded_md()
        .cursor_pointer()
        .bg(rgb(if active { BLUE } else { 0x343944 }))
        .hover(|d| d.bg(rgb(0x405887)))
        .child(title.into())
}

fn inspect_control(control: gpui::Stateful<Div>, enabled: bool) -> gpui::Stateful<Div> {
    control.when(enabled, |control| {
        control.tab_index(0).focus(|d| {
            d.bg(rgb(0x405887))
                .border_1()
                .border_color(rgb(0x95bbff))
        })
    })
}
fn transport(playing: bool, cx: &mut Context<StudioApp>) -> Div {
    let mut buttons = row().flex_none();
    for (id, title, command) in [
        ("previous-animation", "‹", Command::Branch(false)),
        ("play-animation", if playing { "Pause" } else { "Play" }, Command::PreviewPlayback),
        ("next-animation", "›", Command::Branch(true)),
    ] {
        let toggle = command == Command::PreviewPlayback;
        let button = tool(id, title, toggle && playing)
            .when(toggle, |d| d.w(px(54.)).justify_center())
            .on_click(cx.listener(move |s, _, _, cx| {
                s.editor.outputs.playback(command);
                cx.notify()
            }));
        buttons = buttons.child(routes::measure_tool(id, true, button, cx));
    }
    buttons
}

fn sample_strip(n: usize, frame: usize, cx: &mut Context<StudioApp>) -> Div {
    div().flex().min_w_0().children((0..n).map(|i| {
        div()
            .id(("movie-position", i))
            .flex_1()
            .h_full()
            .cursor_pointer()
            .border_r_1()
            .border_color(rgb(LINE))
            .bg(rgb(if i == frame {
                0x9ebfff
            } else if i < frame {
                BLUE
            } else {
                0x394556
            }))
            .hover(|e| e.bg(rgb(0x729df7)))
            .on_click(cx.listener(move |s, _, _, cx| {
                s.editor.outputs.seek_sample(i);
                cx.notify()
            }))
    }))
}

// Each side of a wipe owns its backdrop, including the clipped left side.
fn checkerboard() -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            let mut y = 0;
            while (y as f32) * 18. < f32::from(bounds.size.height) {
                let mut x = y % 2;
                while (x as f32) * 18. < f32::from(bounds.size.width) {
                    window.paint_quad(gpui::fill(
                        Bounds::new(
                            bounds.origin + point(px(x as f32 * 18.), px(y as f32 * 18.)),
                            gpui::size(px(18.), px(18.)),
                        ),
                        rgb(0x878b95),
                    ));
                    x += 2;
                }
                y += 1;
            }
        },
    )
    .absolute()
    .size_full()
}

fn photographic(
    b: &Browser, p: &Photo, w: f32, h: f32,
    mut view: Option<texels::View>, scope: &Option<OutputScope>, cx: &mut Context<StudioApp>,
) -> Div {
    let submission = b.loaded.as_ref().and_then(|l| l.comparison.as_ref());
    let compare = b.reference_photo(p);
    let repeat = b.repeat_for(p);
    let split = b.split * w;
    let tag = |s: String| {
        div()
            .absolute()
            .top(px(12.))
            .px_2()
            .py_1()
            .bg(rgb(0x20242e))
            .rounded_md()
            .max_w(px(w * 0.44))
            .truncate()
            .child(s)
    };
    let origin = b.origin.clone();
    let probing = b.probe.is_some();
    let mut stage = div()
        .id("output-canvas")
        .relative()
        .w(px(w))
        .h(px(h))
        .flex_none()
        .overflow_hidden()
        .bg(rgb([0x14171e, 0xe9ebef, 0x656a76][b.background]))
        .cursor_grab()
        .child(
            canvas(
                |_, _, _| {},
                move |bounds: Bounds<Pixels>, _, window, _| {
                    let point = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                    if origin.replace(point) != point && probing {
                        window.refresh();
                    }
                },
            )
            .absolute()
            .size_full(),
        );
    stage = repeat::measure("repeat-canvas", stage, cx);
    let motion_region = motion::Region::new(b, p, (w, h));
    let motion_enabled = motion_region.is_some();
    if motion_region.is_some() {
        stage = routes::measure_tool("motion-sheet-canvas", true, stage, cx);
    }
    let motion_visit = Arc::downgrade(&b.decision_visit);
    let motion_scope = scope.clone();
    if b.background == 2 {
        stage = stage.child(checkerboard());
    }
    let pair = b.pick_sources();
    let mut display = |image: &Photo, side: usize| match &mut view {
        Some(view) => view.display(side, b),
        None => repeat::Grid::display(b, image, (w, h), repeat, b.channels.image(pair, image, side)),
    };
    stage = stage.child(display(p, 1));
    let atlas_region = atlas::Region::for_photo(b, p, (w, h), repeat, compare.is_some());
    if let Some(region) = atlas_region.as_ref() {
        stage = stage.child(region.overlay(&b.atlas));
    }
    if let Some(r) = compare.filter(|_| b.split > 0. && b.split < 1.) {
        stage = stage
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .h_full()
                    .w(px(split))
                    .overflow_hidden()
                    .bg(rgb([0x14171e, 0xe9ebef, 0x656a76][b.background]))
                    .when(b.background == 2, |layer| layer.child(checkerboard()))
                    .child(display(r, 0)),
            )
            .child(
                div()
                    .absolute()
                    .left(px(split - 1.))
                    .top_0()
                    .w(px(2.))
                    .h_full()
                    .bg(rgb(0xcad8ff)),
            )
            .child(
                div()
                    .absolute()
                    .left(px(split - 15.))
                    .top(px(h / 2. - 15.))
                    .w(px(30.))
                    .h(px(30.))
                    .bg(rgb(BLUE))
                    .rounded_full()
                    .cursor_ew_resize()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child("◀ ▶"),
            )
            .child(
                tag(if submission.is_some() {
                    "Current".to_owned()
                } else {
                    format!("A   {}", r.name)
                })
                .left(px(12.)),
            )
            .child(
                tag(if submission.is_some() {
                    "Proposed".to_owned()
                } else {
                    format!("B   {}", p.name)
                })
                .right(px(12.)),
            );
    }
    if let Some(r) = compare.filter(|_| b.split >= 1.) {
        stage = stage.child(
            div()
                .absolute()
                .left_0()
                .top_0()
                .size_full()
                .bg(rgb([0x14171e, 0xe9ebef, 0x656a76][b.background]))
                .when(b.background == 2, |layer| layer.child(checkerboard()))
                .child(display(r, 0)),
        );
    }
    let comparing = compare.is_some() && b.split > 0. && b.split < 1.;
    let still = b.pick_sources();
    div().w(px(w)).h(px(h)).flex_none().child(
        stage
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |s, ev: &MouseDownEvent, _, cx| {
                    let b = &mut s.editor.outputs;
                    b.atlas.press = (ev.click_count == 1 && ev.modifiers == gpui::Modifiers::default())
                        .then_some(ev.position);
                    b.motion.press = b.atlas.press.filter(|_| motion_enabled);
                    if let Some(images) = still.filter(|_| ev.modifiers == gpui::Modifiers::shift()) {
                        let point = (f32::from(ev.position.x), f32::from(ev.position.y));
                        b.pick_pixel(images, (w, h), point);
                        cx.stop_propagation();
                    } else if ev.click_count == 2 {
                        b.reset()
                    } else {
                        let x = f32::from(ev.position.x);
                        b.drag = Some((
                            x,
                            f32::from(ev.position.y),
                            comparing && (x - b.origin.get().0 - split).abs() < 22.,
                        ));
                    }
                    cx.notify()
                }),
            )
            .on_hover(cx.listener(|s, over: &bool, _, cx| {
                if !*over && s.editor.outputs.probe.take().is_some() {
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(move |s, ev: &MouseMoveEvent, _, cx| {
                let b = &mut s.editor.outputs;
                b.motion.press = b.motion.press.filter(|p| {
                    ev.pressed_button == Some(MouseButton::Left)
                        && (f32::from(p.x - ev.position.x).abs()
                            + f32::from(p.y - ev.position.y).abs()) < 3.
                });
                if ev.pressed_button != Some(MouseButton::Left) {
                    b.drag = None;
                    if b.picked.is_some() {
                        return;
                    }
                    let before = b.pixel((w, h));
                    b.probe = Some((f32::from(ev.position.x), f32::from(ev.position.y)));
                    let after = b.pixel((w, h));
                    if before != after {
                        #[cfg(debug_assertions)]
                        if s.editor.lab.is_some() && std::env::var_os("MAGS_CHECK_COMPARE").is_some() {
                            if let Some(sample) = after {
                                println!("MAGS_PIXEL {}", sample.label());
                            }
                        }
                        cx.notify();
                    }
                    return;
                }
                let Some((x, y, wipe)) = b.drag else { return };
                b.probe = None;
                let (u, v) = (f32::from(ev.position.x), f32::from(ev.position.y));
                if wipe {
                    b.split = (b.split + (u - x) / w).clamp(0.02, 0.98)
                } else {
                    b.offset.0 = (b.offset.0 + u - x).clamp(-w * b.zoom, w * b.zoom);
                    b.offset.1 = (b.offset.1 + v - y).clamp(-h * b.zoom, h * b.zoom)
                }
                b.drag = Some((u, v, wipe));
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |s, ev: &gpui::MouseUpEvent, window, cx| {
                    let may_select = motion_region.is_some() && window.is_window_active()
                        && s.editor_unobstructed()
                        && motion_scope.as_ref().is_some_and(|scope| scope.reviewing(s));
                    let b = &mut s.editor.outputs;
                    b.drag = None;
                    let motion_pressed = b.motion.press.take().is_some();
                    let press = b.atlas.press.take().filter(|p|
                        (f32::from(p.x - ev.position.x).abs() + f32::from(p.y - ev.position.y).abs()) < 3.
                    );
                    let Some(press) = press else { return; };
                    let (x, y) = b.origin.get();
                    let point = (f32::from(press.x) - x, f32::from(press.y) - y);
                    if let Some(region) = atlas_region.as_ref() {
                        region.select(&mut b.atlas, point);
                        cx.notify();
                    } else if motion_pressed && may_select && !b.confirm && b.pending.is_none()
                        && ev.modifiers == gpui::Modifiers::default()
                        && motion_visit.ptr_eq(&Arc::downgrade(&b.decision_visit))
                    {
                        if let Some(cell) = motion_region.as_ref().and_then(|region| region.sample(point)) {
                            b.motion.seek(Some(cell));
                            cx.notify();
                        }
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|s, _, _, _| {
                    s.editor.outputs.drag = None;
                    s.editor.outputs.atlas.press = None;
                    s.editor.outputs.motion.press = None;
                }),
            )
            .on_scroll(cx.listener(|s, ev: &ScrollEvent, _, cx| {
                let b = &mut s.editor.outputs;
                let limit = if b.crisp && b.pick_sources().is_some() { texels::MAX_ZOOM } else { 12_f32 };
                b.zoom = (b.zoom * (1. + f32::from(ev.delta.pixel_delta(px(20.)).y) * 0.004))
                    .clamp(0.2_f32.min(b.zoom), limit.max(b.zoom));
                cx.stop_propagation();
                cx.notify()
            })),
    )
}

/// A mouse-up on a previous selection, even on the same project path and
/// numeric id, must never turn into a decision about the replacement.
struct OutputDecision {
    owner: crate::app::decisions::Owner,
    selection: std::sync::Weak<()>,
    item: ReviewItem,
    plan: Option<studio_core::review::ImportPlan>,
    confirm: bool,
}

impl OutputDecision {
    fn capture(s: &StudioApp) -> Option<Arc<Self>> {
        let b = &s.editor.outputs;
        if s.editor.lab.is_some() || s.tab != Tab::Review || b.pending.is_some() || b.media_current {
            return None;
        }
        Some(Arc::new(Self {
            owner: crate::app::decisions::Owner::capture(s)?,
            selection: Arc::downgrade(&b.decision_visit),
            item: b.chosen.as_ref()?.decision_target()?.clone(),
            plan: b.loaded.as_ref().and_then(|l|l.comparison.as_ref()).map(|c|c.plan.clone()),
            confirm: b.confirm,
        }))
    }

    fn listener(
        painted: &Option<Arc<Self>>,
        action: usize,
    ) -> impl Fn(&mut StudioApp, &gpui::ClickEvent, &mut Window, &mut Context<StudioApp>) + 'static + use<> {
        let painted = painted.clone();
        move |s, _, w, cx| {
            if let Some(ticket) = &painted {
                if w.is_window_active() && cx.active_window()==Some(w.window_handle()) && w.pending_input().is_none() {
                    s.decide_output(action, ticket, cx);
                }
            }
        }
    }
}

impl StudioApp {
    pub(in crate::app) fn retire_output_browser(&mut self, cx: &mut Context<Self>) {
        self.editor.outputs.close(cx);
    }
    fn decide_output(&mut self, action: usize, ticket:&OutputDecision, cx: &mut Context<Self>) {
        let Some(studio) = ticket.owner.resolve(self) else { return };
        let b = &mut self.editor.outputs;
        let Some(it) = b.chosen.as_ref().and_then(Item::decision_target) else {
            return;
        };
        if it.status != ReviewStatus::Pending || b.pending.is_some() || b.media_current {
            return;
        }
        if ticket.confirm != b.confirm || !ticket.selection.ptr_eq(&Arc::downgrade(&b.decision_visit))
            || ticket.plan.as_ref()!=b.loaded.as_ref().and_then(|l|l.comparison.as_ref()).map(|c|&c.plan)
            || !crate::app::decisions::same_row(it,&ticket.item) || self.editor.lab.is_some()
            || b.root.as_ref()!=Some(&studio.paths.root) {return}
        let id = it.id;
        if !crate::app::decisions::current_pending(&studio,it) {
            b.error = Some("Review changed · refresh before deciding".into());
            cx.notify();
            return;
        }
        let feedback = b
            .feedback
            .as_ref()
            .map(|p| p.read(cx).text.trim().to_string())
            .unwrap_or_default();
        let plan = b
            .loaded
            .as_ref()
            .filter(|d| d.sha == it.sha256)
            .and_then(|d| d.comparison.as_ref())
            .map(|v| v.plan.clone());
        let recovery = match plan.as_ref().and_then(|p| p.recovery.as_ref()) {
            Some(Recovery::Confirm(r)) if action == 3 => Some(r.clone()),
            Some(_) => return,
            None => None,
        };
        let decision = match action {
            3 if recovery.is_some() => ReviewDecision::Accept,
            0 if plan.is_some() && b.error.is_none() => {
                if !b.confirm {
                    b.confirm = true;
                    b.decision_visit = Arc::new(());
                    cx.notify();
                    return;
                }
                ReviewDecision::Accept
            }
            1 if !feedback.is_empty() => ReviewDecision::SendBack { feedback },
            2 if !feedback.is_empty() => ReviewDecision::Reject { reason: feedback },
            _ => return,
        };
        let token = Arc::new(());
        b.pending = Some(token.clone());
        b.decision_visit = Arc::new(());
        b.decision_notice = None;
        let root = studio.paths.root.clone();
        let owner = Arc::downgrade(&studio);
        let reviewed = ticket.item.clone();
        let done = self.backend.rt.spawn(async move {
            ensure!(crate::app::decisions::current_pending(&studio,&reviewed), "Review changed before dispatch");
            if let Some(receipt) = recovery {
                studio.restore_import_receipt(id, receipt).await
            } else if decision == ReviewDecision::Accept {
                studio
                    .accept_reviewed_output(id, plan.context("Missing destination comparison")?)
                    .await
            } else {
                studio.review_decision(id, decision).await
            }
        });
        cx.spawn(async move |this, cx| {
            let failure = match done.await {
                Ok(Ok(())) => None,
                Ok(Err(e)) => Some(receipts::message(&e)),
                Err(_) => Some(receipts::UNKNOWN.to_owned()),
            };
            let _ = this.update(cx, |s, cx| {
                let Some(studio) = s.backend.studio() else {return};
                if !owner.ptr_eq(&Arc::downgrade(&studio)) || !s.workspace_ui.owns_draft(&studio)
                    || s.output_root().as_ref() != Some(&root) {
                    return;
                }
                let b = &mut s.editor.outputs;
                if !b.pending.as_ref().is_some_and(|p| Arc::ptr_eq(p, &token)) {
                    return;
                }
                b.pending = None;
                let same = b.chosen.as_ref().and_then(Item::id) == Some(id);
                if same {
                    b.confirm = false;
                }
                if let Some(reason) = failure {
                    b.decision_notice = Some(format!("#{id}  ·  {reason}"));
                    if same {
                        b.error = Some(reason);
                    }
                } else {
                    if matches!(action, 0 | 3) {
                        b.latest_import = Some(id);
                    }
                    // Preserve a user's newer selection while Git was running.
                    if same {
                        b.chosen = None;
                        b.feedback = None;
                        b.release(cx);
                    }
                    s.review = studio
                        .db
                        .review_items(None)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|r| r.status != ReviewStatus::Superseded)
                        .rev()
                        .collect();
                    if s.tab == Tab::Review {
                        s.scan_outputs(None, cx)
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn output_page(&mut self, width: f32, height: f32, cx: &mut Context<Self>) -> Div {
        #[cfg(debug_assertions)]
        if self.editor.lab.is_some() && std::env::var_os("MAGS_CHECK_FILE_REPORT").is_some() {
            // A transient loading message is not evidence for the finished frame.
            self.editor.lab_targets.borrow_mut().clear();
        }
        if self.editor.outputs.root != self.output_root() {
            let previous = self.editor.outputs.previous;
            self.editor.outputs.close(cx);
            self.editor.outputs.previous = previous;
            self.scan_outputs(None, cx)
        }
        let decision = OutputDecision::capture(self);
        let scope = OutputScope::capture(self);
        let importer = self.editor.outputs.chosen.as_ref()
            .and_then(|item| self.review_import_check(item, cx));
        let sprite_owner = self.editor.outputs.sprite_task.as_ref()
            .and_then(|_| crate::app::decisions::Owner::capture(self));
        let unobstructed = self.editor_unobstructed();
        let show_motion_ruler = self.editor.enabled;
        let unity_key_action = motion::unity_key_action(self, &self.editor.outputs, &scope, cx);
        let blender_available = self.review_blender().is_some();
        let b = &mut self.editor.outputs;
        let inspect_enabled = unobstructed && b.pending.is_none() && !b.confirm;
        let left = if width < 970. { 166. } else { 216. };
        let right = if width < 970. { 210. } else { 267. };
        // In a side dock the file list and metadata share one slot. Use
        // the real canvas origin for the wipe after moving or resizing it.
        let compact = width < 790.;
        let show_details = compact && (b.show_details || b.confirm);
        let w = (width
            - if compact {
                if show_details {
                    right + 1.
                } else {
                    left + 1.
                }
            } else {
                left + right + 2.
            })
        .max(128.);
        let photo = b.loaded.as_ref().and_then(|l| l.photo.as_ref());
        // Give a tall, narrow image dock a second toolbar row. Keep the
        // canvas and its probe footer usable in the short lower dock.
        let split_toolbar = photo.is_some() && (220.0..510.0).contains(&w) && height >= 385.;
        let channel_controls = photo.is_some_and(|p| channels::available(b, p));
        let toolbar_height = if split_toolbar { 68. } else { 36. };
        let toolbar_height = toolbar_height + if channel_controls { 28. } else { 0. };
        let (motion_controls, motion_crop, motion_height) = photo
            .and_then(|photo| motion::view(b, photo, &scope, show_motion_ruler, cx))
            .map_or((None, None, 0.), |(controls, crop, height)| (Some(controls), crop, height));
        let showing_motion_crop = motion_crop.is_some();
        let h = (height - 37. - 31. - 44. - toolbar_height - motion_height - 33.).max(40.);
        let entry = b.chosen.as_ref();
        let filtered = b
            .files
            .iter()
            .filter(|it| b.filtered(it))
            .collect::<Vec<_>>();
        let parent = entry.and_then(Item::parent_submission);
        let selected = parent
            .as_ref()
            .or(entry)
            .and_then(|it| filtered.iter().position(|r| r.same(it)));
        let count = filtered.len();
        let sheets = motion::sheets(b);
        use studio_core::tool_preview::Kind;
        let matrix = entry
            .filter(|item| [Kind::UiResolutionMatrix, Kind::UiScreenPreview].iter().any(|kind| item.source == kind.source()))
            .map(|_| studio_media::uxml::default_matrix());
        let notice = b.decision_notice.clone().map(|message| {
            col()
                .flex_none()
                .p_2()
                .bg(rgb(0x3c3024))
                .text_color(rgb(WARN))
                .child(message)
                .child(tool("dismiss-review-note", "Dismiss", false).on_click(
                    cx.listener(|s, _, _, cx| {
                        s.editor.outputs.decision_notice = None;
                        cx.notify();
                    }),
                ))
        });
        let (list_notice, detail_notice) = if show_details {
            (None, notice)
        } else {
            (notice, None)
        };
        let list = col()
            .w(px(left))
            .flex_none()
            .child(
                strip()
                    .px_2()
                    .child(if sheets.is_some() {
                        "Motion sheets"
                    } else if matrix.is_some() {
                        "UI wireframes"
                    } else {
                        "Outputs"
                    })
                    .child(div().flex_1())
                    .child(label(if b.scan {
                        "Scanning…".into()
                    } else {
                        format!("{count}{}", if b.limited { "+" } else { "" })
                    })),
            )
            .when(sheets.is_none() && matrix.is_none(), |list| list.child(
                row().p_2().flex_wrap().children(
                    ["All", "Pending", "Images", "3D", "Audio", "Video"]
                        .iter()
                        .enumerate()
                        .map(|(i, t)| {
                            row()
                                .id(("filter-output", i))
                                .px_2()
                                .h(px(24.))
                                .rounded_md()
                                .cursor_pointer()
                                .when(b.filter == i, |d| d.bg(rgb(BLUE)))
                                .hover(|d| d.bg(rgb(0x384d70)))
                                .child(*t)
                                .on_click(OutputScope::click(&scope, cx, move |s, _, cx| {
                                    let b = &mut s.editor.outputs;
                                    b.filter = i;
                                    if let Some(it) =
                                        b.files.iter().find(|it| b.filtered(it)).cloned()
                                    {
                                        s.select_output(it, cx)
                                    } else {
                                        b.chosen = None;
                                        b.release(cx)
                                    }
                                    cx.notify()
                                }))
                        }),
                ),
            ))
            .child(
                div()
                    .id("output-list")
                    .min_h_0()
                    .flex_1()
                    .overflow_y_scroll()
                    .children(filtered.iter().enumerate().map(|(i, it)| {
                        let item = (*it).clone();
                        let kind = it.display_kind();
                        let sample = b.saved_vfx_sample(it);
                        let sheet = sheets.and_then(|layouts| layouts.get(i));
                        let resolution = matrix.as_ref().and_then(|rows| rows.get(i));
                        let name = if let Some(resolution) = resolution {
                            resolution.name.clone()
                        } else {
                            sheet.map_or_else(|| it.name(), |layout| motion::title(i, layout))
                        };
                        let icon = match kind {
                            "Audio" => "♫",
                            "Image" => "▧",
                            "3D" => "◇",
                            "Text" => "≡",
                            "Video" => "▷",
                            _ => "▤",
                        };
                        let row = row()
                            .id(("output", i))
                            .when_some(sheet, |row, layout| {
                                row.tab_index(0)
                                    .focus(|d| d.bg(rgb(0x304c75)))
                                    .tooltip(crate::app::perf::tip(format!(
                                        "{name} · {}\n{} · {}", motion::summary(layout), it.source, it.name()
                                    )))
                            })
                            .h(px(54.))
                            .px_2()
                            .gap_2()
                            .cursor_pointer()
                            .border_b_1()
                            .border_color(rgb(LINE))
                            .when(selected == Some(i), |d| d.bg(rgb(0x254783)))
                            .hover(|d| d.bg(rgb(0x374767)))
                            .child(div().text_lg().text_color(rgb(0x9dbdff)).child(icon))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        row()
                                            .gap_1()
                                            .child(div().min_w_0().flex_1().truncate().child(name))
                                            .when_some(it.id(), |d, id| {
                                                d.child(div().flex_none().text_xs().text_color(rgb(0xb4d1ff)).child(format!("#{id}")))
                                            }),
                                    )
                                    .child(div().truncate().text_xs().text_color(rgb(0xb7c1d3)).child(
                                        if let Some(r) = &it.review {
                                            let count = r
                                                .auto_report
                                                .get(studio_core::review::IMPORT_FILES)
                                                .and_then(|v| v.as_array())
                                                .map_or(1, |v| v.len() + 1);
                                            if count > 1 && r.status == ReviewStatus::Pending {
                                                format!(
                                                    "r{}  ·  {} files  ·  Pending",
                                                    r.revision, count
                                                )
                                            } else {
                                                format!("r{}  ·  {:?}", r.revision, r.status)
                                            }
                                        } else if let Some(layout) = sheet {
                                            motion::summary(layout)
                                        } else if let Some(resolution) = resolution {
                                            format!("{} × {}", resolution.width, resolution.height)
                                        } else if let Some((index, seconds)) = sample {
                                            format!("Sample {index} · {seconds:.3} s")
                                        } else {
                                            format!("{}  ·  {kind}", it.source)
                                        },
                                    )),
                            )
                            .on_click(OutputScope::click(&scope, cx, move |s, w, cx| {
                                w.focus(&s.focus, cx);
                                s.select_output(item.clone(), cx);
                                cx.notify()
                            }));
                        let row = routes::measure_tool("saved-vfx-sample", sample.is_some_and(|(index, _)| index == 2), row, cx);
                        let row = routes::measure_tool(
                            "saved-upscale-comparison",
                            i == 1 && it.source == studio_core::tool_preview::Kind::TextureUpscale.source(),
                            row,
                            cx,
                        );
                        let row = routes::measure_tool("saved-ui-matrix-4k", i == 1 && resolution.is_some(), row, cx);
                        let row = routes::measure_tool("saved-ui-matrix-ultrawide", i == 2 && resolution.is_some(), row, cx);
                        let row = routes::measure_tool("saved-ui-matrix-tall", i == 3 && resolution.is_some(), row, cx);
                        let golden = it.source == studio_core::tool_preview::Kind::GoldenCompare.source();
                        let row = routes::measure_tool("saved-golden-actual", i == 1 && golden, row, cx);
                        let row = routes::measure_tool("saved-golden-difference", i == 2 && golden, row, cx);
                        routes::measure_tool(
                            "saved-motion-sheet",
                            i == 1 && it.source == studio_core::tool_preview::Kind::MotionContactSheets.source(),
                            row,
                            cx,
                        )
                    })),
            )
            .when_some(b.latest_receipt(), |d, (it, receipt)| {
                let item = it.clone();
                d.child(receipts::shortcut(it, receipt).on_click(OutputScope::click(&scope, cx, move |s, w, cx| {
                    w.focus(&s.focus, cx);
                    s.editor.outputs.filter = 0;
                    s.editor.outputs.show_details = true;
                    s.select_output(item.clone(), cx);
                    cx.notify();
                })))
            })
            .when(matrix.is_some(), |d| d.child(
                div().px_2().pb_2().text_xs().text_color(rgb(0xb7c1d3))
                    .child("Red · overlap    Magenta · text overflow")
                    .child(div().child("Orange · off-screen    Yellow · safe area")),
            ))
            .children(list_notice)
            .child(
                row()
                    .p_2()
                    .flex_wrap()
                    .child(
                        tool("browse-outputs", "Open files…", false)
                            .on_click(OutputScope::click(&scope, cx, |s, _, cx| s.pick_outputs(cx))),
                    )
                    .child(
                        routes::measure_tool(
                            "refresh-output",
                            true,
                            tool("rescan", "Refresh", false)
                                .on_click(OutputScope::click(&scope, cx, |s, _, cx| s.refresh_outputs(cx))),
                            cx,
                        ),
                    )
                    .when(b.tool_set, |d| d.child(
                        routes::measure_tool(
                            "project-outputs",
                            true,
                            tool("project-outputs", "Project outputs", false)
                                .on_click(OutputScope::click(&scope, cx, |s, _, cx| s.scan_outputs(None, cx))),
                            cx,
                        ),
                    )),
            );
        let title = entry
            .map(Item::name)
            .unwrap_or_else(|| "Asset preview".into());
        let mut controls = row().h(px(36.)).px_2().flex_none();
        let mut extra_controls = None;
        let shader_pair = b.loaded.as_ref().is_some_and(|l| l.shader_reference.is_some());
        let mut detail = col().w(px(right)).flex_none().child(
            strip()
                .px_2()
                .child("Inspector")
                .child(div().flex_1())
                .child(label(entry.map(Item::display_kind).unwrap_or("Output"))),
        ).children(detail_notice)
            .when_some(entry.and_then(|item| b.saved_vfx_sample(item)), |panel, (index, seconds)| {
                panel.child(div().px_2().child(label(format!(
                    "Sample {index} of {} · {seconds:.3} s", b.saved_vfx_times.len()
                ))))
            });
        let mut info = div().tab_group().flex_none().p_3().flex().flex_col().gap_3();
        if let Some(install) = entry.and_then(|item| {
            Self::role_sheet_install_controls(b, self.editor.connected, item, &scope, cx)
        }) {
            info = info.child(install);
        }
        if let Some(atlas) = b.atlas.inspector(&scope, photo, cx) {
            info = info.child(atlas);
        }
        let mut decision_controls = None;
        if let Some(item) = entry {
            if let Some(parent) = item.parent_submission() {
                let saved = parent.review.as_ref().is_some_and(|r| r.status == ReviewStatus::Imported);
                let back=tool("return-submission", if saved { "‹  Back to import" } else { "‹  Back to submission" }, true);
                #[cfg(debug_assertions)]
                let back=b.order_hits.mark(back,0);
                info = info
                    .child(section("INCLUDED FILE"))
                    .child(label(if saved {
                        "Read-only · From the imported set."
                    } else {
                        "Read-only · Review the complete set on the submission."
                    }))
                    .child(inspect_control(back, inspect_enabled).on_click(OutputScope::inspect(&scope, b, cx, move |s, _, cx| {
                        s.select_output(parent.clone(),cx)
                    })));
                if let Some(owner) = item.parent_submission() {
                    if let Some(files) = owner
                        .review
                        .as_deref()
                        .and_then(|r| studio_core::review::included_files(r).ok())
                    {
                        let indices = b.loaded.as_ref().and_then(|l|l.comparison.as_ref())
                            .and_then(|c|c.sibling_order(&files)).unwrap_or_else(|| (0..files.len()).collect());
                        for idx in indices {
                            let next = owner.attachment(&files[idx]);
                            let current = next.same(item);
                            info = info.child(
                                inspect_control(row()
                                    .id(("set-sibling", idx))
                                    .rounded_md()
                                    .p_2()
                                    .cursor_pointer()
                                    .bg(rgb(if current { BLUE } else { 0x303640 }))
                                    .hover(|d| d.bg(rgb(0x405887)))
                                    .child(div().truncate().child(next.name())), inspect_enabled && !current)
                                    .on_click(OutputScope::inspect(&scope, b, cx, move |s, _, cx| {
                                        if !current {
                                            s.select_output(next.clone(), cx)
                                        }
                                    })),
                            );
                        }
                    }
                }
            }
            let shown = b.loaded.as_ref().and_then(|l|l.comparison.as_ref())
                .filter(|c|b.media_current && c.media.pair.is_some()).map(|c|c.selected());
            let before = shown.and_then(|c|c.current.as_ref());
            info = info
                .child(div().font_weight(gpui::FontWeight::SEMIBOLD).child(title.clone()))
                .child(label(shown.map(|c|c.destination.clone()).unwrap_or_else(||item.rel.to_string_lossy().to_string())));
            if item.source == "Project" && scope.is_some() {
                let item = item.clone();
                info = info.child(tool("show-output-location", "Show file location", false)
                    .on_click(OutputScope::inspect(&scope, b, cx, move |s, _, cx| {
                        match item.file() {
                            Ok(path) => crate::app::palette::reveal(&path, &s.backend),
                            Err(error) => {
                                s.editor.outputs.error = Some(format!("{error:#}"));
                                cx.notify();
                            }
                        }
                    })));
            }
            let waiting = item.decision_target().is_some_and(|r| self.revising_checkouts.contains(&r.worktree));
            if waiting {
                info = info.child(div().text_color(rgb(WARN)).child(crate::app::decisions::REVISION_WAITING));
            }
            if let Some(feedback) = item
                .review
                .as_deref()
                .and_then(|review| review.feedback.as_deref())
                .filter(|note| !note.trim().is_empty())
            {
                info = info.child(section("REVIEW FEEDBACK")).child(feedback.to_owned());
            }
            let comparison = b.loaded.as_ref().and_then(|l| l.comparison.as_ref());
            info = info.children(comparison.and_then(|change| change.source_model_summary()));
            info = info.children(importer);
            if let Some(l) = &b.loaded {
                info = info
                    .child(
                        row()
                            .child(label("File size"))
                            .child(div().flex_1())
                            .child(comparison::impact::size(u128::from(before.map_or(l.bytes, |v| v.bytes)))),
                    )
                    .child(
                        row()
                            .child(label("SHA-256"))
                            .child(div().flex_1())
                            .child(before.map_or(l.sha.as_str(),|v|v.sha256.as_str()).chars().take(12).collect::<String>()),
                    );
                if let Some(p) = photo {
                    info = info
                        .child(
                            row()
                                .child(label(if item.category() == "Video" {
                                    "Sample size"
                                } else if item.category() == "Unity" {
                                    "Thumbnail size"
                                } else {
                                    "Dimensions"
                                }))
                                .child(div().flex_1())
                                .child(format!("{} × {}", p.width, p.height)),
                        )
                        .child(
                            row()
                                .child(label(if l.times.is_empty() {
                                    "Transparency"
                                } else {
                                    "Preview"
                                }))
                                .child(div().flex_1())
                                .child(if !l.times.is_empty() {
                                    "Silent · sampled"
                                } else if p.alpha {
                                    "Visible"
                                } else {
                                    "Opaque"
                                }),
                        );
                    if p.width.max(p.height) > 4096 {
                        info = info.child(label("Preview reduced to 4096 px"))
                    }
                    if l.sequence.len() > 1 {
                        let n = l.sequence.len();
                        let playing = b.sequence_playing();
                        info = info
                            .child(section(if b.vfx_playback.is_some() {
                                "VFX SAMPLES"
                            } else if l.times.is_empty() {
                                "ANIMATION"
                            } else {
                                "VIDEO SAMPLES"
                            }))
                            .child(label(if let Some(t) = l.times.get(b.frame) {
                                format!("{t:.2} s     ·     Sample {} / {n}", b.frame + 1)
                            } else {
                                format!("Frame {} / {n}", b.frame + 1)
                            }))
                            .when(!compact && !l.times.is_empty(), |d| {
                                d.child(sample_strip(n, b.frame, cx).w_full().h(px(24.)))
                            })
                            .when(!compact, |d| d.child(transport(playing, cx)));
                        if l.times.len() >= 3 {
                            info = info.child(row().w_full().children(
                                [0, n / 2, n - 1].into_iter().map(|i| {
                                    col()
                                        .id(("movie-keyframe", i))
                                        .flex_1()
                                        .min_w_0()
                                        .cursor_pointer()
                                        .border_1()
                                        .border_color(rgb(if i == b.frame { BLUE } else { LINE }))
                                        .hover(|d| d.border_color(rgb(0x729df7)))
                                        .child(
                                            img(l.sequence[i].0.image.clone())
                                                .w_full()
                                                .h(px(46.))
                                                .object_fit(ObjectFit::Contain),
                                        )
                                        .child(label(format!("{:.1} s", l.times[i])))
                                        .on_click(cx.listener(move |s, _, _, cx| {
                                            s.editor.outputs.seek_sample(i);
                                            cx.notify()
                                        }))
                                }),
                            ));
                        }
                    }
                }
                if l.archive.is_some() {
                    info = info.child(label("Preview from the recorded import commit"));
                }
                if let Some(c) = &l.caption {
                    info = info.child(label(c.clone()))
                }
                if let Some(status) = l.shader.as_ref().filter(|r| r.current(self.editor.connected, &self.editor.state)) {
                    info = info.child(status.panel(true));
                }
                if let Some(pair) = b.shader_pair.as_ref().filter(|pair| pair.candidate.same(item)) {
                    for (heading, status) in [
                        ("Baseline at capture", &pair.baseline_status),
                        ("Candidate at capture", &pair.candidate_status),
                    ] {
                        info = info.child(label(heading));
                        if let Some(status) = status {
                            info = info.child(status.panel(true));
                        } else {
                            info = info.child(label("Cached shader diagnostics unavailable"));
                        }
                    }
                } else if b.tool_set && item.source == "Unity shader render" {
                    info = info.child(label("Shader at capture"));
                    if let Some(status) = &b.shader_capture_status {
                        info = info.child(status.panel(true));
                    } else {
                        info = info.child(label("Cached shader diagnostics unavailable"));
                    }
                }
            }
            if let Some(report) = comparison.and_then(|c| c.texture) {
                info = info.child(report.panel(b, (w,h), cx));
            }
            if item.parent_submission().is_some() {
                if let Some(change) = comparison {
                    info = info.child(change.details());
                }
                if item.review.as_ref().is_some_and(|r| r.status == ReviewStatus::Imported) {
                    if b.loaded.is_some() {
                        info = info.child(div().text_color(rgb(OK)).child("File matches the imported set"));
                    }
                } else {
                    info = info.child(label("Decisions apply to the full set."));
                }
            } else if let Some(r) = &item.review {
                if let Some(receipt) = b.receipts.get(&r.id) {
                    info = info.child(receipts::details(receipt, b.loaded.as_ref(), cx));
                }
                if let Some(l) = b.loaded.as_ref().filter(|l| !l.included.is_empty()) {
                    let matched = comparison.and_then(|c| c.companions(&l.included));
                    if matched.is_some() && l.included.len() > 1 {
                        let active = comparison.is_some_and(|c| c.impact_first);
                        let mut order = row().gap_1().flex_none().h(px(29.))
                            .child(label(format!("{} included", l.included.len())).flex_1().truncate());
                        for (id, title, impact) in [("manifest-order", "File order", false), ("impact-order", "Impact first", true)] {
                            let visit = Arc::downgrade(&b.decision_visit);
                            let button = tool(id, title, active == impact);
                            #[cfg(debug_assertions)]
                            let button = b.order_hits.mark(button, usize::from(impact));
                            order = order.child(button.on_click(cx.listener(move |s, _, _, cx| {
                                    let b = &mut s.editor.outputs;
                                    if !visit.ptr_eq(&Arc::downgrade(&b.decision_visit)) || b.pending.is_some() || b.confirm {
                                        return;
                                    }
                                    if let Some(c) = b.loaded.as_mut().and_then(|l| l.comparison.as_mut()) {
                                        c.impact_first = impact;
                                        cx.notify();
                                    }
                                })));
                        }
                        info = info.child(order);
                    } else {
                        info = info.child(section(if r.status == ReviewStatus::Imported { "IMPORTED WITH THIS FILE" } else { "INCLUDED IN IMPORT" }));
                    }
                    let (changes, order) = matched.unwrap_or_else(|| (&[], (0..l.included.len()).collect()));
                    for i in order {
                        let file = &l.included[i];
                        let compared = changes.get(i);
                        let link = comparison.and_then(|c| c.media.link_label(&file.name));
                        let action = compared.map_or("Inspect", |v| v.action());
                        let change = compared.map(comparison::impact::difference).unwrap_or_default();
                        let attachment = item.attachment(file);
                        let entry = col().id(("included-file", i));
                        #[cfg(debug_assertions)]
                        let entry = b.order_hits.mark(entry, i + 2);
                        info = info.child(
                            inspect_control(entry.p_2()
                                .rounded_md()
                                .bg(rgb(0x303640))
                                .cursor_pointer()
                                .hover(|d| d.bg(rgb(0x405887)))
                                .child(
                                    div()
                                        .truncate()
                                        .child(format!("›  {action} · {}", file.name)),
                                )
                                .child(label(format!(
                                    "{}{change} · {}",
                                    comparison::impact::size(u128::from(file.bytes)),
                                    file.sha256.chars().take(12).collect::<String>()
                                )))
                                .when_some(link, |row, link| row.child(label(link))), inspect_enabled)
                                .on_click(OutputScope::inspect(&scope, b, cx, move |s, _, cx| {
                                    s.select_output(attachment.clone(), cx)
                                })),
                        );
                    }
                }
                if let Some(change) = comparison {
                    info = info.child(change.details());
                }
                info = info
                    .child(section("SUBMISSION"))
                    .child(format!("#{}  ·  {}  ·  r{}", r.id, r.role.display_name(), r.revision))
                    .child(format!("{:?}", r.status))
                    .child(
                        div()
                            .text_color(rgb(if r.auto_pass { OK } else { WARN }))
                            .child(if r.auto_pass {
                                "Checks passed"
                            } else {
                                "Checks need review"
                            }),
                    )
                    .child(r.notes.clone());
                if let Some(dest) = r
                    .destination
                    .as_ref()
                    .filter(|_| r.status == ReviewStatus::Imported)
                {
                    info = info.child(label("Imported to")).child(dest.clone())
                }
                if self.editor.lab.is_some() {
                    info = info.child(label("Disposable review fixture · Decisions disabled"));
                } else if waiting {
                    // The preview and waiting message are above. Decisions stay hidden.
                } else if b.media_current {
                    info = info.child(label("Switch to Proposed to make a review decision."));
                } else if let Some(state) = comparison.and_then(|c| c.plan.recovery.as_ref()) {
                    info = info.child(section("INTERRUPTED IMPORT"));
                    info = match state {
                        Recovery::Inspect => info.child(div().text_color(rgb(WARN))
                            .child("Check the role branch and its mags-review-import record before deciding. Files have been preserved.")),
                        Recovery::Confirm(saved) => info
                            .child(format!("Verified commit {}", saved.commit.chars().take(10).collect::<String>()))
                            .child(label("Restore the review record and clear matching staged copies. The Git commit stays unchanged."))
                            .when(b.pending.is_none(), |d| d.child(
                                tool("restore-receipt", "Restore receipt", true)
                                    .on_click(cx.listener(OutputDecision::listener(&decision, 3)))
                            )),
                    };
                } else if r.status == ReviewStatus::Pending && (b.scan || b.loading) {
                    info = info.child(label("Checking import files…"));
                } else if let Some(feedback) = b.feedback.as_ref().filter(|_| r.status == ReviewStatus::Pending) {
                    let has_note = !feedback.read(cx).text.trim().is_empty();
                    let mut footer = col()
                        .flex_none()
                        .border_t_1()
                        .border_color(rgb(LINE))
                        .p_2()
                        .gap_1()
                        .child(section("REVIEW NOTE"))
                        .child(feedback.clone());
                    if b.pending.is_some() {
                        footer = footer.child(label("Waiting for decision receipt…"))
                    } else {
                        footer = footer
                            .child(
                                row()
                                    .flex_wrap()
                                    .child(tool("reject-output", "Reject", false).on_click(
                                        cx.listener(OutputDecision::listener(&decision, 2)),
                                    ))
                                    .child(tool("return-output", "Send back", false).on_click(
                                        cx.listener(OutputDecision::listener(&decision, 1)),
                                    )),
                            )
                            .when(!has_note, |d| {
                                d.child(label("Add a note to reject or send back."))
                            });
                        if b.loaded.as_ref().is_some_and(|l| l.comparison.is_some())
                            && b.error.is_none()
                        {
                            footer = footer
                                .child(div().text_color(rgb(OK)).child("✓  Import files verified"))
                                .child(
                                    tool(
                                        "accept-output",
                                        if b.confirm {
                                            "Confirm import"
                                        } else {
                                            "Accept & import…"
                                        },
                                        true,
                                    )
                                    .on_click(cx.listener(OutputDecision::listener(&decision, 0))),
                                )
                                .when(b.confirm, |d| {
                                    d.child(label(
                                        format!("Import #{} at revision {} and commit the verified set on the role branch.", r.id, r.revision),
                                    ))
                                    .child(
                                        tool("cancel-output", "Cancel", false).on_click(
                                            cx.listener(|s, _, _, cx| {
                                                s.editor.outputs.confirm = false;
                                                s.editor.outputs.decision_visit = Arc::new(());
                                                cx.notify()
                                            }),
                                        ),
                                    )
                                });
                        }
                    }
                    decision_controls = Some(footer);
                }
            } else {
                info = info
                    .child(section("SOURCE"))
                    .child(item.source);
                decision_controls = b.sprite_submission_controls(item, &scope, sprite_owner, cx);
                if decision_controls.is_none() {
                    info = info.child(label("Read-only preview. Only a submitted asset can be accepted or sent back."));
                }
            }
        }
        if let Some(err) = &b.error {
            info = info.child(div().text_color(rgb(WARN)).child(err.clone()))
        }
        // The Inspector scrolls as one column. Shrinking the individual rows
        // made companion files invisible on shorter windows.
        detail = detail.child(
            div()
                .id("output-info")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .child(info),
        ).children(decision_controls);
        let thumbnail = photo.is_none()
            && b.loaded.is_some()
            && !b.loading
            && self.editor.connected
            && self.editor.state["playing"] == false
            && self.editor.state["assetThumbnails"] == true
            && entry.is_some_and(Item::unity_thumbnail);

        let body = if let Some(crop) = motion_crop {
            crop.into_any_element()
        } else if let Some(p) = photo {
            let view = texels::View::prepare(b, p, (w, h));
            if shader_pair {
                let mut modes = row().gap_1().pr_2().flex_none();
                for (id, name, hint, ratio) in [
                    ("shader-a", "A", "Show the baseline render", 1.),
                    ("shader-wipe", "Wipe", "Compare the baseline and candidate with a divider", 0.5),
                    ("shader-b", "B", "Show the candidate render", 0.),
                ] {
                    let selected = if ratio == 0.5 { b.split > 0. && b.split < 1. } else { b.split == ratio };
                    modes = modes.child(routes::measure_tool(id, true,
                        tool(id, name, selected)
                            .tooltip(crate::app::perf::tip(hint))
                            .on_click(OutputScope::click(&scope, cx, move |app, _, cx| {
                                app.editor.outputs.split = ratio;
                                cx.notify();
                            })),
                        cx,
                    ));
                }
                controls = controls.child(modes);
            }
            controls = controls
                .child(repeat::measure(
                    "repeat-fit",
                    tool("fit-output", "Fit", false).on_click(cx.listener(|s, _, _, cx| {
                        s.editor.outputs.reset();
                        cx.notify()
                    })),
                    cx,
                ))
                .child(texels::controls(b, p, (w, h), view.is_some(), cx));
            let image = matches!(p.source, PixelSource::Image);
            let tiled = image && b.repeat_for(p) != repeat::Repeat::Single;
            let mut actions = row()
                .when(split_toolbar, |d| d.flex_none())
                .when(!split_toolbar, |d| d.flex_1())
                .when(image, |bar| {
                    let reviewing = b.loaded.as_ref().is_some_and(|l| l.comparison.is_some());
                    bar.child(repeat::controls(b, p, if reviewing && w < 780. { 0. } else { w }, cx))
                })
                .when(tiled && !split_toolbar, |bar| bar.child(seams::controls(b, p, (w, h), cx)))
                .when(!split_toolbar, |d| d.child(div().flex_1()))
                .child(
                    tool("backdrop", ["Dark", "Light", "Grid"][b.background], false).on_click(
                        cx.listener(|s, _, _, cx| {
                            let b = &mut s.editor.outputs;
                            b.background = (b.background + 1) % 3;
                            cx.notify()
                        }),
                    ),
                );
            if let Some(change) = b.loaded.as_ref().and_then(|l| l.comparison.as_ref()) {
                if change.current.is_some() {
                    for (id, name, ratio) in [
                        ("show-current", "Current", 1.),
                        ("show-split", "Wipe", 0.5),
                        ("show-proposed", "Proposed", 0.),
                    ] {
                        let selected = if ratio == 0.5 {
                            b.split > 0. && b.split < 1.
                        } else {
                            b.split == ratio
                        };
                        actions = actions.child(inspect_control(tool(id, name, selected), inspect_enabled)
                            .on_click(OutputScope::inspect(&scope, b, cx,
                            move |s, _, cx| {
                                s.editor.outputs.split = ratio;
                                cx.notify()
                            },
                        )));
                    }
                } else {
                    actions = actions.child(label(if change.selected().current.is_none() {
                        "New file · Proposed"
                    } else {
                        "Proposed · See file comparison"
                    }));
                }
            } else if !shader_pair {
                actions = actions.child(repeat::measure(
                    "repeat-pin",
                    tool(
                        "compare-output",
                        if b.reference.is_some() {
                            "Clear A"
                        } else {
                            "Pin as A"
                        },
                        b.reference.is_some(),
                    )
                    .on_click(cx.listener(|s, _, _, cx| {
                        let b = &mut s.editor.outputs;
                        let current = b.loaded.as_ref().and_then(|l| l.photo.as_ref());
                        b.picked = None;
                        b.channels.clear(cx);
                        if let Some(old) = b.reference.take() {
                            if !current.is_some_and(|p| Arc::ptr_eq(&p.image, &old.image))
                                && !b.loaded.as_ref().is_some_and(|l| {
                                    l.sequence
                                        .iter()
                                        .any(|(p, _)| Arc::ptr_eq(&p.image, &old.image))
                                })
                            {
                                cx.drop_image(old.image, None)
                            }
                        } else {
                            b.reference = current.cloned()
                        }
                        cx.notify();
                    })),
                    cx,
                ));
            }
            if split_toolbar {
                extra_controls = Some(row().h(px(32.)).px_2().child(
                    actions.when(tiled, |bar| bar.child(seams::controls(b, p, (w, h), cx))),
                ));
            } else {
                controls = controls.child(actions);
            }
            photographic(b, p, w, h, view, &scope, cx).into_any_element()
        } else if let Some(viewer) = &b.viewer {
            let model = entry.is_some_and(|it| it.category() == "3D");
            let hint = viewer.read(cx).model_hint();
            let pair = b.loaded.as_ref().and_then(|l|l.comparison.as_ref()).and_then(|c|c.media.pair.as_ref());
            if pair.is_some() {
                let switch = |current: bool| {
                    let visit = Arc::downgrade(&b.decision_visit);
                    let before = b.media_current;
                    move |s: &mut StudioApp, _: &gpui::ClickEvent, _: &mut Window, cx: &mut Context<StudioApp>| {
                        let outputs = &s.editor.outputs;
                        if visit.ptr_eq(&Arc::downgrade(&outputs.decision_visit)) && before == outputs.media_current {
                            s.compare_media(current, cx);
                        }
                    }
                };
                controls = controls.gap_1()
                    .child(tool("media-current","Current",b.media_current).on_click(cx.listener(switch(true))))
                    .child(tool("media-proposed","Proposed",!b.media_current).on_click(cx.listener(switch(false))))
                    .when(model && pair.is_some_and(|v| v.linked_only), |d| {
                        d.child(label("Linked files changed").text_color(rgb(0x96bbff)))
                    })
                    .when(w>390. && !pair.is_some_and(|v| v.linked_only),|d|d.child(label(if model { hint } else { "Switching stops playback · Keeps the cue" })));
            } else {
            controls = controls.child(label(if model {
                hint
            } else if entry.is_some_and(|it| it.category() == "Audio") {
                "Waveform   ·   Preview at a comfortable volume"
            } else {
                "Reference renders   ·   Verify in Unity"
            }));
            }
            div()
                .id("media-scroll")
                .flex_1()
                .min_h_0()
                .overflow_scroll()
                .p_3()
                .child(
                    div()
                        .mx_auto()
                        .w(px(if model { viewer.read(cx).model_review_width(w, h) } else { (w - 26.).max(340.) }))
                        .when_some(
                            b.dialogue_take.as_ref().filter(|_| entry.is_some_and(|item| {
                                item.source == NARRATIVE_VOICE && item.category() == "Audio"
                            })),
                            |panel, take| panel.child(take.panel().mb_2()),
                        )
                        .child(viewer.clone()),
                )
                .into_any_element()
        } else if let Some(level) = b.loaded.as_ref().and_then(|l| l.level.as_ref()) {
            level.view(b.level_route_focus.as_ref().filter(|_| inspect_enabled), &scope, h, cx)
                .into_any_element()
        } else if let Some(report) = b.loaded.as_ref().and_then(|l| l.json_report.as_ref()) {
            div()
                .id("output-fields-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_2()
                .bg(rgb(LINE))
                .child(report.view(&self.nav.workflow_controls, |app, request, cx| {
                    let root = app.output_root();
                    if app.tab != Tab::Review || !app.editor_visible() || !app.editor_unobstructed() {
                        return;
                    }
                    if app.editor.lab.is_none() && !app.backend.studio().is_some_and(|studio| {
                        app.workspace_ui.owns_draft(&studio)
                            && app.backend.engines.active().is_some_and(|active| Arc::ptr_eq(&studio, &active))
                    }) { return; }
                    let panel = &mut app.editor.outputs;
                    if root.is_none() || panel.root != root || panel.scan || panel.loading
                        || panel.confirm || panel.pending.is_some() || panel.chosen.is_none() {
                        return;
                    }
                    // The document is owned by the decoded, exact SHA snapshot.
                    // Reloading even the same filename expires every old click.
                    if panel.loaded.as_mut().and_then(|l|l.json_report.as_mut())
                        .is_some_and(|report| report.apply(request)) {
                        cx.notify();
                    }
                }, cx))
                .into_any_element()
        } else if let Some(text) = b.loaded.as_ref().and_then(|l| l.text.as_ref()) {
            div()
                .id("text-scroll")
                .flex_1()
                .min_h_0()
                .overflow_scroll()
                .p_3()
                .bg(rgb(LINE))
                .font_family("Menlo")
                .child(text.clone())
                .into_any_element()
        } else if let Some(item) = entry.filter(|_| !thumbnail && b.show_file_report()) {
            b.file_report(
                item,
                w,
                self.editor.lab.is_none() && !cfg!(test),
                blender_available,
                cx,
            )
                .into_any_element()
        } else {
            let error = b.error.as_deref().filter(|_| !thumbnail && !b.loading && !b.scan);
            let msg = if thumbnail {
                "Use the attached Editor to preview this imported asset."
            } else if b.loading || b.scan {
                "Loading output…"
            } else if let Some(error) = error {
                error
            } else if entry.is_some() {
                "No native preview for this format. Open it in its authoring tool."
            } else {
                "Choose a file or open local outputs to inspect."
            };
            col()
                .flex_1()
                .items_center()
                .justify_center()
                .p_4()
                .child(repeat::measure(
                    "output-message",
                    label(msg.to_owned())
                        .id("output-message")
                        .when(error.is_some(), |message| {
                            message.max_w_full().text_center().text_color(rgb(WARN))
                        }),
                    cx,
                ))
                .gap_3()
                .when(thumbnail, |d| {
                    d.child(
                        tool("unity-thumbnail", "Load Unity thumbnail", true)
                            .on_click(cx.listener(|s, _, _, cx| s.fetch_thumbnail(cx))),
                    )
                })
                .into_any_element()
        };
        let comparison_heading = entry.and_then(Item::recorded_comparison);
        let heading_title = if b.vfx_playback.is_some() {
            "VFX playback".to_owned()
        } else if let Some((index, sheet)) = selected.zip(sheets).and_then(|(i, layouts)| {
            layouts.get(i).map(|layout| (i, layout))
        }) {
            motion::title(index, sheet)
        } else if let Some((name, _)) = comparison_heading {
            name.to_owned()
        } else {
            entry.map(Item::preview_title).unwrap_or(title)
        };
        let mut heading = row().tab_group().px_3().h(px(44.)).flex_none().child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .flex_1()
                .child(div().truncate().font_weight(gpui::FontWeight::SEMIBOLD).child(heading_title))
                .when_some(comparison_heading, |header, (_, caption)| {
                    header.child(label(caption).truncate())
                }),
        );
        if let Some(sha) = motion::model_revision(b).filter(|_| !b.loading && b.error.is_none()) {
            if let Some(short) = sha.get(..10) {
                heading = heading.child(
                    label(format!("GLB {short}"))
                        .id("motion-model-revision")
                        .flex_none()
                        .mx_2()
                        .tooltip(crate::app::perf::tip(format!("Rendered GLB SHA-256 {sha}"))),
                );
            }
        }
        heading = heading.children(unity_key_action);
        if let Some(owner) = parent {
            heading = heading.child(repeat::measure(
                "source-output",
                inspect_control(tool("source-output", format!("‹  {}", owner.name()), true), inspect_enabled)
                    .on_click(OutputScope::inspect(&scope, b, cx, move |s, _, cx| s.select_output(owner.clone(), cx))),
                cx,
            ));
        } else if let Some(i) = selected.filter(|_| count > 1) {
            for (id, txt, next) in [("prev-out", "‹", false), ("next-out", "›", true)] {
                let it = filtered[adjacent_output(i, count, next)].clone();
                if next {
                    heading = heading.child(label(format!("{} / {count}", i + 1)))
                }
                let title = match (next, b.recorded_animation_frames()) {
                    (true, true) => "Next processed frame",
                    (false, true) => "Previous processed frame",
                    (true, false) => "Next output",
                    (false, false) => "Previous output",
                };
                let hint = if b.recorded_animation_frames() {
                    format!("{title} · {}", shortcuts::key(Command::Branch(next)))
                } else {
                    title.to_owned()
                };
                let button = inspect_control(tool(id, txt, false), inspect_enabled)
                    .tooltip(crate::app::perf::tip(hint))
                    .on_click(OutputScope::inspect(&scope, b, cx,
                    move |s, _, cx| {
                        s.select_output(it.clone(), cx);
                        cx.notify()
                    },
                ));
                heading = heading.child(repeat::measure(id, button, cx));
            }
        }
        if b.saved_vfx_sheet() {
            if let Some(playback) = b.vfx_playback.as_ref() {
                let rate = playback.player.rate();
                let next_rate = match rate {
                    0.5 => 1.0,
                    1.0 => 2.0,
                    _ => 0.5,
                };
                let contact = b.files[0].clone();
                heading = heading
                    .child(routes::measure_tool("vfx-sample-rate", true,
                        tool("vfx-sample-rate", format!("{rate}×"), false)
                            .tooltip(crate::app::perf::tip(format!("Playback speed · switch to {next_rate}×")))
                            .on_click(OutputScope::click(&scope, cx, move |app, _, cx| {
                                if let Some(vfx) = app.editor.outputs.vfx_playback.as_mut() {
                                    vfx.player.set_rate(next_rate, Instant::now());
                                    cx.notify();
                                }
                            })),
                        cx))
                    .child(routes::measure_tool("vfx-sample-sheet", true,
                        tool("vfx-sample-sheet", "Sheet", false)
                            .on_click(OutputScope::click(&scope, cx, move |app, _, cx| app.select_output(contact.clone(), cx))),
                        cx));
            } else if b.vfx_loading {
                heading = heading.child(label("Checking samples…"));
            } else {
                heading = heading.child(routes::measure_tool("play-vfx-samples", true,
                    tool("play-vfx-samples", "Play samples", true)
                        .on_click(OutputScope::click(&scope, cx, |app, _, cx| app.play_saved_vfx(cx))),
                    cx));
            }
        }
        if compact && !b.confirm {
            heading = heading.child(
                inspect_control(tool(
                    "asset-details",
                    if b.show_details {
                        "Files"
                    } else if entry.is_some_and(|i| i.review.is_some()) {
                        "Review"
                    } else {
                        "Details"
                    },
                    b.show_details,
                ), inspect_enabled)
                .on_click(OutputScope::inspect(&scope, b, cx, |s, _, cx| {
                    let b = &mut s.editor.outputs;
                    b.show_details = !b.show_details;
                    b.drag = None;
                    cx.notify();
                })),
            );
        }
        let hint = if photo.is_some_and(|p| b.repeat_for(p) != repeat::Repeat::Single) {
            "Edge Δ  ·  Click to magnify  ·  * Scaled preview  ·  Drag to pan"
        } else if photo.is_some() {
            if let Some(change) = b.loaded.as_ref().and_then(|v| v.comparison.as_ref()) {
                if change.current.is_some() {
                    "Current and proposed · Drag the divider · Scroll to zoom both"
                } else {
                    "Proposed file · Inspect the complete set before import"
                }
            } else if b.reference.is_some() {
                "A pinned   ·   Select another image to compare   ·   Drag the divider"
            } else {
                "Hover for RGBA   ·   Scroll to zoom   ·   Drag to pan   ·   Double-click to fit"
            }
        } else {
            "Preview only   ·   No project changes"
        };
        let mut footer = row().h(px(33.)).flex_none();
        if showing_motion_crop {
            let hint = if b.motion.comparing() {
                "Recorded poses · Scrub and annotate the right pose"
            } else {
                "Recorded sample · Cropped from the verified sheet"
            };
            footer = footer.px_2().child(label(hint).truncate());
        } else if motion_controls.is_some() && photo.is_some_and(|p| motion::Region::new(b, p, (w, h)).is_some()) {
            footer = footer.px_2().child(label("Click a pose to inspect · Scroll to zoom").truncate());
        } else if let Some(pick) = &b.picked {
            footer = footer.px_1().child(pick.controls(cx));
        } else if let Some(l) = b.loaded.as_ref().filter(|l| compact && l.sequence.len() > 1) {
            // The compact Inspector shares a slot with Files. Transport must
            // remain reachable from the canvas whichever side tab is open.
            let n = l.sequence.len();
            let position = format!("{} / {n}", b.frame + 1);
            let timestamp = l.times.get(b.frame);
            let text = match timestamp {
                Some(t) if w >= 320. && b.vfx_playback.is_some() => format!("{t:.3} s   {position}"),
                Some(t) if w >= 320. => format!("Silent · {t:.2} s   {position}"),
                Some(_) if b.vfx_playback.is_some() => position,
                Some(_) => format!("Silent · {position}"),
                None => format!("GIF · {position}"),
            };
            footer = footer.px_1().child(transport(b.sequence_playing(), cx));
            if let Some(sample) = b.pixel((w, h)) {
                // Keep playback accessible even in a narrow dock.
                footer = footer.child(sample.swatch())
                    .child(label(sample.compact()).text_xs().min_w_0().truncate());
            } else {
                footer = footer.when(w >= 320. && n <= 32, |d| {
                    d.child(sample_strip(n, b.frame, cx).flex_1().h(px(16.)))
                }).child(label(text).min_w_0().truncate());
            }
        } else if let Some(sample) = b.pixel((w, h)) {
            footer = footer.px_3().gap_2()
                .child(sample.swatch())
                .child(label(sample.label()).min_w_0().truncate())
                .when(w >= 370. && photo.is_some_and(|p| matches!(p.source, PixelSource::Image)), |d| {
                    d.child(div().flex_1()).child(label("Shift-click to pin").flex_none())
                });
        } else if photo.is_some_and(|p| matches!(p.source, PixelSource::Image)) {
            let pin = if w < 210. { "Shift-click to pin" } else { "Shift-click to pin RGBA" };
            footer = footer.px_2().child(label(pin).flex_none())
                .child(label(format!(" · {hint}")).min_w_0().truncate());
        } else {
            footer = footer.px_3().child(label(hint).truncate());
        }
        // Keep every image control reachable via the existing horizontal
        // scroller when the Review dock cannot fit its toolbar in one row.
        let controls_width = if photo.is_some_and(|p| matches!(p.source, PixelSource::Image)) {
            if b.loaded.as_ref().is_some_and(|l| l.comparison.is_some()) {
                648.
            } else {
                530.
            }
        } else {
            292.
        };
        let controls_width = controls_width + photo.map_or(0., |p| {
            if b.repeat_for(p) == repeat::Repeat::Single { 0. }
            else if b.reference_photo(p).is_some() { 394. } else { 182. }
        });
        let center = col()
            .flex_1()
            .child(heading)
            // Keep sample buttons in place when the image toolbar disappears.
            .children(motion_controls)
            .when(!showing_motion_crop, |center| center.child(
                div()
                    .id("asset-controls")
                    .h(px(36.))
                    .flex_none()
                    .overflow_x_scroll()
                    .child(controls.min_w(px(if split_toolbar { 292. } else { controls_width }))),
            ))
            .when_some(extra_controls, |center, actions| {
                center.child(div().id("asset-image-actions").h(px(32.)).flex_none().overflow_x_scroll().child(actions))
            })
            .when(channel_controls && !showing_motion_crop, |center| {
                center.child(div().h(px(28.)).flex_none().child(channels::controls(b, &scope, cx)))
            })
            .child(body)
            .child(footer);
        row()
            .flex_1()
            .min_h_0()
            .items_stretch()
            .gap(px(1.))
            .when(!show_details, |d| d.child(list))
            .child(center)
            .when(!compact || show_details, |d| d.child(detail))
    }
}
// Local, read-only teaching fixture. It uses an in-memory review database and never
// opens the Studio backend, dispatches an agent or offers a decision.
#[cfg(debug_assertions)]
fn review_fixture(path: &Path) -> Result<ReviewItem> {
    use studio_core::{db::Db, review::sha256_file};
    ensure!(
        path.join(".mags-disposable").is_file() && !path.join("ProjectSettings").exists(),
        "Invalid review lab"
    );
    let rel = "_Staging/pier/models/Lantern.glb";
    let db = Db::open_in_memory()?;
    let sha = sha256_file(&path.join(rel))?;
    let report = if path.join(".mags-linked-model").is_file() {
        json!({"path":rel,"audit":{"budget":{"maxTris":3000},"triangles":384}})
    } else {
        json!({})
    };
    let id = db.insert_review_item(
        "pier",
        Some("lamp"),
        AssetKind::Model,
        Role::Modeling3d,
        path,
        rel,
        &report,
        false,
        "Read-only sample. Inspect the included files before import.",
        &[],
        &sha,
    )?;
    db.review_item(id)?
        .ok_or_else(|| anyhow::anyhow!("Missing sample record"))
}

#[cfg(debug_assertions)]
impl StudioApp {
    pub(super) fn check_outputs(&mut self, cx: &mut Context<Self>) {
        if std::env::var_os("MAGS_CHECK_DEPENDENCY_ORDER").is_some() {
            self.check_dependency_order(cx);
            return;
        }
        if std::env::var_os("MAGS_CHECK_CLIP_GRID").is_some() {
            self.check_clip_grid(cx);
            return;
        }
        if std::env::var_os("MAGS_CHECK_MODEL_UV").is_some() {
            self.check_model_uv(cx);
            return;
        }
        if std::env::var("MAGS_CHECK_AUDIO_LEVELS").as_deref() == Ok("1") {
            self.check_audio_levels(cx);
            return;
        }
        use gpui::{AppContext, Keystroke, MouseUpEvent, PlatformInput};
        self._tasks.push(cx.spawn(async move|this,cx|{
            let video = std::env::var_os("MAGS_CHECK_MOVIE").is_some();
            let staged = std::env::var_os("MAGS_REVIEW_FIXTURE").is_some();
            let comparison=staged && std::env::var_os("MAGS_CHECK_COMPARE").is_some();
            let receipt = staged && std::env::var_os("MAGS_CHECK_RECEIPT").is_some();
            let variants = staged && std::env::var_os("MAGS_CHECK_VARIANTS").is_some();
            let audio_keys = variants && std::env::var_os("MAGS_CHECK_AUDIO_KEYS").is_some();
            let linked = variants && !audio_keys && std::env::var("MAGS_CHECK_LINKED_MODEL").as_deref() == Ok("1");
            let steps:&[(&str,f32,f32,f32)] = if linked { &[
                ("open",0.,0.,0.),("orbit",485.,341.,84.),("zoom",485.,341.,0.),
                ("current",255.,130.,0.),("proposed",337.,130.,0.),("linked-return",0.,0.,0.),("finish",0.,0.,0.)
            ] } else if audio_keys { &[
                ("open",0.,0.,0.),("first-left",0.,0.,0.),("first-right",0.,0.,0.),("sound",993.,365.,0.),
                ("play-key",0.,0.,0.),("pause-key",0.,0.,0.),("hold",0.,0.,0.),("resume-key",0.,0.,0.),
                ("swap-left",0.,0.,0.),("swap-right",0.,0.,0.),("return",0.,0.,0.),("outside",0.,0.,0.),("finish",0.,0.,0.)
            ] } else if variants { &[
                ("open",0.,0.,0.),("orbit",485.,341.,84.),("zoom",485.,341.,0.),("current",255.,130.,0.),
                ("proposed",337.,130.,0.),("sound",993.,365.,0.),("oldwave",255.,130.,0.),
                ("newwave",337.,130.,0.),("return",0.,0.,0.),("finish",0.,0.,0.)
            ] } else if receipt { &[
                ("open",0.,0.,0.),("receipt",74.,690.,0.),("included",998.,581.,0.),
                ("back",1000.,207.,0.),("pending",74.,119.,0.),
                ("return",0.,0.,0.),("finish",0.,0.,0.)
            ] } else if comparison { &[
                ("folders",322.,537.,0.),("project",404.,537.,0.),("all",262.,537.,0.),
                ("refresh",826.,537.,0.),("open",0.,0.,0.),("attach",977.,312.,0.),
                ("current",750.,130.,0.),("proposed",858.,130.,0.),("wipe",805.,130.,0.),
                ("divider",565.,428.,-115.),("sound",995.,302.,0.),("image",995.,259.,0.),
                ("back",1003.,216.,0.),("pointer",72.,355.,0.),("return",0.,0.,0.),("finish",0.,0.,0.)
            ] } else if staged { &[
                ("open",0.,0.,0.),("attach",977.,322.,0.),("sound",995.,298.,0.),("image",995.,251.,0.),("back",1003.,210.,0.),
                ("return",0.,0.,0.),("finish",0.,0.,0.)
            ] } else if video { &[
                ("open",0.,0.,0.),("movie",65.,470.,0.),("seek",1090.,375.,0.),
                ("play",972.,423.,0.),("pause",972.,423.,0.),("next",1006.,423.,0.),("end",1128.,477.,0.),
                ("left",0.,0.,0.),("right",0.,0.,0.),("space",0.,0.,0.),("space",0.,0.,0.),
                ("return",0.,0.,0.),("finish",0.,0.,0.)
            ] } else { &[
                ("open",0f32,0f32,0f32),("pin",875.,130.,0.),("second",65.,255.,0.),("divider",565.,420.,-104.),
                ("compare",0.,0.,0.),("actual",279.,130.,0.),("pan",417.,437.,-42.),("fit",237.,130.,0.),
                ("model",65.,306.,0.),("orbit",440.,312.,112.),("audio",65.,360.,0.),("text",65.,414.,0.),
                ("return",0.,0.,0.),("finish",0.,0.,0.)
            ] };
            let mut owner = None;
            for &(step,x,y,dx) in steps {
                cx.background_executor().timer(Duration::from_millis(1500)).await;
                if variants && step == "open" {
                    owner = audio_keys::Guard::observe(&this, cx).await;
                    if owner.is_none() {
                        eprintln!("MAGS_{}_GUARD step=open reason=unavailable-owner", if audio_keys {"AUDIO"} else {"VARIANT"});
                        cx.update(|app|app.quit());return;
                    }
                }
                if let Some(g) = owner.as_mut() {
                    if let Err(e) = g.before(&this, cx, step, audio_keys) {
                        eprintln!("MAGS_{}_GUARD step={step} reason={e}", if audio_keys {"AUDIO"} else {"VARIANT"});
                        cx.update(|app|app.quit());return;
                    }
                }
                let handle=this.update(cx,|s,app|{
                    let b=&s.editor.outputs;
                    if variants {
                        let (kind,value,setting) = b.viewer.as_ref().map(|v|v.read(app).review_sample()).unwrap_or(("none",0.,0.));
                        if audio_keys {
                            let time=b.viewer.as_ref().map_or(0.,|v|v.read(app).review_playhead());
                            println!("MAGS_PLAYHEAD before={step} position={time:.4}");
                        }
                        let size = b.viewer.as_ref().and_then(|v|v.read(app).review_size()).unwrap_or_default();
                        println!("MAGS_SIZE before={step} x={:.4} y={:.4} z={:.4}", size[0],size[1],size[2]);
                        println!("MAGS_VARIANT before={step} pair={} current={} kind={kind} value={value:.2} setting={setting:.2} offline={}", b.loaded.as_ref().and_then(|l|l.comparison.as_ref()).is_some_and(|c|c.media.pair.is_some()), b.media_current,s.editor.lab.is_some());
                        if linked {
                            if let Some(change) = b.loaded.as_ref().and_then(|l| l.comparison.as_ref()) {
                                println!("MAGS_MODEL_IMPACT {step} {:?} {:?} {:?}", change.media.link_label("Lantern.bin"), change.media.geometry_label(), change.budget_label());
                            }
                        }
                    }
                    if video {
                        let times=b.loaded.as_ref().map(|l|l.times.as_slice()).unwrap_or_default();
                        println!("MAGS_MOVIE before={step} samples={} frame={} time={:?} playing={} blocked={}",times.len(),b.frame,times.get(b.frame),b.advance_at.is_some(),b.error.is_some());
                    }
                    if receipt {
                        let saved = b.chosen.as_ref().and_then(Item::id).and_then(|id|b.receipts.get(&id));
                        println!("MAGS_RECEIPT before={step} receipts={} selected={} matches={} pending={} offline={}", b.receipts.len(),
                            saved.map_or(0, |v|v.id), saved.is_some_and(|v|b.loaded.as_ref().is_some_and(|l|l.sha==v.sha256)),
                            b.chosen.as_ref().and_then(Item::decision_target).is_some(),s.editor.lab.is_some());
                    }
                    if comparison {
                        let e=&s.editor;
                        println!("MAGS_ASSETS before={step} files={} visible={} folder={} lfs={} offline={}",e.files.len(),e.lower_matches().len(),e.project.depth(),b.error.as_ref().is_some_and(|e|e.starts_with("Git LFS pointer only")),!e.connected);
                    }
                    if staged {
                        if let Some(comparison)=b.loaded.as_ref().and_then(|l|l.comparison.as_ref()) {
                            println!("MAGS_COMPARISON before={step} action={} wipe={} count={} can_decide={}",comparison.selected().action(),comparison.current.is_some(),comparison.plan.files.len(),s.editor.lab.is_none() && b.chosen.as_ref().and_then(Item::decision_target).is_some());
                        }
                    }
                    println!("MAGS_OUTPUT before={step} tab={:?} list={} selected={:?} ready={} A={} split={:.2} zoom={:.2} pan={:.1} review={:?}",s.tab,b.files.len(),b.chosen.as_ref().map(Item::name),b.loaded.is_some(),b.reference.is_some(),b.split,b.zoom,b.offset.0,b.chosen.as_ref().and_then(Item::id));
                    s.editor.windows.main.unwrap()
                }).unwrap();
                if step=="finish" {drop(owner);cx.update(|app|app.quit());return}
                if linked && matches!(step, "proposed" | "linked-return") {
                    // Capture the already verified side, then recheck the window before input.
                    cx.background_executor().timer(Duration::from_millis(2200)).await;
                    if !owner.as_mut().is_some_and(|g| g.before(&this, cx, step, false).is_ok()) {
                        eprintln!("MAGS_VARIANT_GUARD step={step} reason=changed-during-capture");
                        cx.update(|app|app.quit());return;
                    }
                }
                cx.update_window(handle,|_,w,cx|{
                    if audio_keys && matches!(step,"first-left"|"first-right"|"play-key"|"pause-key"|"resume-key"|"swap-left"|"swap-right"|"outside") {
                        let key=if step.ends_with("left"){"left"}else if step.ends_with("right"){"right"}else{"space"};
                        let consumed = w.dispatch_keystroke(Keystroke::parse(key).unwrap(),cx);
                        if matches!(step, "play-key" | "pause-key" | "resume-key") {
                            audio_keys::immediate(&this, cx, step, consumed);
                        }
                    } else if step=="hold" {
                        // Observe the same paused decoder on the next sample.
                    } else if step=="zoom" {
                        w.dispatch_event(PlatformInput::Scroll(ScrollEvent{
                            position:point(px(x),px(y)),
                            delta:gpui::ScrollDelta::Pixels(point(px(0.),px(75.))),
                            ..Default::default()
                        }),cx);
                    }else if matches!(step,"left"|"right"|"space"){
                        w.dispatch_keystroke(Keystroke::parse(step).unwrap(),cx);
                    }else if matches!(step,"open"|"return"|"linked-return"){
                        w.dispatch_keystroke(Keystroke::parse(if step=="open"{"ctrl-shift-i"}else{"ctrl-1"}).unwrap(),cx);
                    }else if step!="compare" {
                        let at=|d|point(px(x+d),px(y));
                        let mov=|d,button|PlatformInput::MouseMove(MouseMoveEvent{position:at(d),pressed_button:button,modifiers:Default::default()});
                        w.dispatch_event(mov(0.,None),cx);
                        w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent{button:MouseButton::Left,position:at(0.),click_count:1,first_mouse:false,modifiers:Default::default()}),cx);
                        if dx!=0.{w.dispatch_event(mov(dx,Some(MouseButton::Left)),cx);}
                        w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent{button:MouseButton::Left,position:at(dx),click_count:1,modifiers:Default::default()}),cx);
                    }
                    if comparison && matches!(step, "current" | "proposed" | "wipe") {
                        let x = if step == "wipe" { 680. } else { 445. };
                        w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent {
                            position: point(px(x), px(428.)), pressed_button: None, modifiers: Default::default(),
                        }),cx);
                    }
                }).unwrap();
            }
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn comparison_labels_belong_to_managed_results() {
        use studio_core::tool_preview::Kind;

        let mut item = Item {
            root: PathBuf::new(),
            rel: "01-source-and-repair.png".into(),
            source: Kind::TextureTileable.source(),
            review: None,
            expected_sha: None,
        };
        assert_eq!(item.recorded_comparison(), None);
        item.expected_sha = Some("verified digest".into());
        assert_eq!(
            item.recorded_comparison(),
            Some(("Texture seam repair", "Source left · Repair right · 2 × 2 repeats"))
        );
        item.source = Kind::TextureUpscale.source();
        assert_eq!(item.recorded_comparison(), Some(("Texture upscale", "Source left · Upscale right")));
        item.source = Kind::LevelSketch.source();
        assert_eq!(item.recorded_comparison(), Some(("Level sketch", "Source left · Interpreted tiles right")));
        item.source = Kind::ImageGenerate.source();
        assert_eq!(item.recorded_comparison(), None);
    }

    #[test]
    fn linked_and_unsubmitted_files_cannot_become_review_items() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("Assets")).unwrap();
        std::fs::write(root.join("Assets/chime.wav"), b"fixture").unwrap();
        std::fs::write(root.join("Assets/chime.wav.meta"), b"metadata").unwrap();
        std::fs::write(root.join("private"), b"hidden").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("private"), root.join("Assets/shortcut")).unwrap();
        let (mut outputs, truncated) = catalog(&root);
        assert!(!truncated);
        assert_eq!(outputs.len(), 1);
        let mut candidate = outputs.pop().unwrap();
        assert_eq!(candidate.id(), None);
        assert_eq!(candidate.category(), "Audio");
        assert_eq!(inspect(&candidate).unwrap().bytes, 7);
        for path in [
            "../private",
            "Assets/../private",
            "Assets/shortcut",
            "/private",
        ] {
            candidate.rel = PathBuf::from(path);
            assert!(inspect(&candidate).is_err());
        }
    }
    #[test]
    fn refresh_follows_the_selected_correction_across_same_named_outputs() {
        let item = |id, revision, tree: &str| {
            let root = PathBuf::from(tree);
            let path = "_Staging/north/models/fog.glb";
            let row = ReviewItem {
                id,
                revision,
                worktree: root.clone(),
                path: path.into(),
                asset_id: Some("fog".into()),
                idea_id: "north".into(),
                role: Role::Modeling3d,
                kind: AssetKind::Model,
                status: ReviewStatus::Pending,
                auto_report: Value::Null,
                auto_pass: true,
                notes: String::new(),
                feedback: None,
                previews: vec![],
                sha256: String::new(),
                destination: None,
                created_ms: 0,
            };
            Item {
                root,
                rel: path.into(),
                source: "Review",
                review: Some(Box::new(row)),
                expected_sha: None,
            }
        };
        let prior = item(10, 1, "left");
        let other = item(12, 2, "right");
        let corrected = item(11, 2, "left");
        assert_ne!(other.preview_title(), corrected.preview_title());
        assert!(corrected.preview_title().contains("#11"));
        assert!(prior.refreshed(std::slice::from_ref(&other)).is_none());
        let files = [other, corrected];
        assert_eq!(prior.refreshed(&files).and_then(Item::id), Some(11));
        let attachment = prior.attachment(&studio_core::review::IncludedFile {
            name: "fog_roughness.png".into(),
            sha256: "digest".into(),
            bytes: 10,
        });
        assert_eq!(attachment.refreshed(&files).and_then(Item::id), Some(11));
        assert!(attachment.decision_target().is_none());
        assert!(prior.same_submission(&attachment));
        assert!(attachment.same_submission(&prior));
        assert!(!attachment.same_submission(&files[1]));
        for change in 0..5 {
            let mut stale=attachment.clone();
            let r=stale.review.as_mut().unwrap();
            match change {
                0=>r.revision+=1,
                1=>r.sha256.push('a'),
                2=>r.idea_id.push('x'),
                3=>r.worktree.push("other"),
                _=>r.status=ReviewStatus::Imported,
            }
            assert!(!prior.same_submission(&stale));
        }
    }

    #[test]
    fn changed_submission_cannot_show_an_old_approval_hash() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        let rel = "_Staging/north/models/fog.glb";
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"first revision").unwrap();
        let review = ReviewItem {
            id: 7,
            idea_id: "north".into(),
            asset_id: None,
            kind: AssetKind::Model,
            role: Role::Modeling3d,
            worktree: root.clone(),
            path: rel.into(),
            status: ReviewStatus::Pending,
            auto_report: Value::Null,
            auto_pass: true,
            notes: String::new(),
            feedback: None,
            previews: vec![],
            sha256: studio_core::review::sha256_file(&path).unwrap(),
            destination: None,
            revision: 1,
            created_ms: 0,
        };
        let item = Item {
            root,
            rel: PathBuf::from(rel),
            source: "Review",
            review: Some(Box::new(review)),
            expected_sha: None,
        };
        assert!(inspect(&item).is_ok());
        std::fs::write(path, b"later revision").unwrap();
        assert!(inspect(&item).is_err());
    }
}

async fn unity_photo(
    root: PathBuf, epoch: String, path: String, digest: String, name: String,
    expected_guid: Option<String>, active: impl Fn() -> bool,
) -> Result<(Option<Photo>, String, Option<shader::Status>)> {
    let session = EditorSession::attach(&root).await?;
    ensure!(session.epoch.as_deref() == Some(&epoch), "Session changed");
    let mut pending = None;
    for _ in 0..8 {
        ensure!(active(), "Preview closed");
        let r = session
            .request(
                "editor_objects",
                json!({"action":"thumbnail","path":path,"sha256":digest}),
            )
            .await?;
        ensure!(r["sha256"] == digest && expected_guid.as_ref().is_none_or(|id|r["guid"] == id.as_str()), "Asset changed");
        let report = shader::Status::read(&r["shaderStatus"], &epoch);
        if r["pending"] == true {
            pending = report;
            tokio::time::sleep(Duration::from_millis(300)).await;
            continue;
        }
        let file = r["image"].as_str().unwrap_or("");
        ensure!(
            file.starts_with("editor-")
                && file.ends_with(".png")
                && file
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.'),
            "Invalid thumbnail"
        );
        let thumb = Item {
            root,
            rel: PathBuf::from("Library/AgentBridge/thumbs").join(file),
            source: "Unity thumbnail",
            review: None,
            expected_sha: None,
        };
        let Some(mut photo) = inspect(&thumb)?.photo else {
            anyhow::bail!("Unreadable thumbnail")
        };
        photo.name = name;
        photo.source = PixelSource::UnityThumbnail;
        let caption = if let Some(shader) = r["shader"].as_str() {
            format!("Unity thumbnail   ·   {shader}")
        } else if r["renderers"].is_number() {
            format!(
                "Unity thumbnail   ·   {} renderers   ·   {} colliders",
                r["renderers"], r["colliders"]
            )
        } else {
            format!(
                "Unity thumbnail   ·   {}",
                r["type"].as_str().unwrap_or("Asset")
            )
        };
        return anyhow::Ok((Some(photo), caption, report));
    }
    if let Some(report) = pending.filter(|_| active()) {
        return Ok((None, "Unity thumbnail unavailable".into(), Some(report)));
    }
    anyhow::bail!("No preview available")
}

pub(super) async fn dock_thumbnail(
    root: PathBuf, epoch: String, rel: PathBuf, guid: String, active: impl Fn() -> bool,
) -> Result<(Option<Arc<RenderImage>>, String, Option<shader::Status>)> {
    let path = project_path(&root, &rel)?;
    let file = std::fs::File::open(path)?;
    let mut buf = Vec::new();
    file.take(16 * 1024 * 1024 + 1).read_to_end(&mut buf)?;
    ensure!(active() && buf.len() <= 16 * 1024 * 1024, "Preview unavailable");
    ensure!(studio_core::gitops::inspection::lfs_pointer(&buf).is_none(), "Unresolved LFS pointer");
    let digest = Sha256::digest(&buf).iter().map(|b| format!("{b:02x}")).collect();
    let path = rel.to_string_lossy().replace('\\', "/");
    let (photo, caption, report) = unity_photo(root, epoch, path, digest, String::new(), Some(guid), active).await?;
    Ok((photo.map(|p| p.image), caption, report))
}

// The browser owns the only strong token. Closing or replacing the selection
// cancels further thumbnail polls even while GPUI waits for a reply.
fn begin_thumbnail(b: &mut Browser) -> std::sync::Weak<()> {
    let token = Arc::new(());
    let weak = Arc::downgrade(&token);
    b.request = Some(token);
    b.loading = true;
    weak
}

fn thumbnail_epoch<'a>(editor: &'a Editor, project: &Path) -> Option<&'a str> {
    let link = editor.link.as_ref()?;
    if !editor.connected
        || link.send.is_closed()
        || editor.state["playing"] != false
        || editor.state["assetThumbnails"] != true
        || link.root != project
        || editor.outputs.root.as_deref() != Some(project)
    {
        return None;
    }
    editor.state["epoch"].as_str().filter(|s| !s.is_empty())
}

impl StudioApp {
    fn fetch_thumbnail(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.output_root() else { return };
        let e = &mut self.editor;
        if self.tab != Tab::Review || e.busy || e.outputs.loading {
            return;
        }
        let Some(epoch) = thumbnail_epoch(e, &root).map(str::to_owned) else { return };
        let Some(session) = e.link.as_ref().map(|l| l.send.downgrade()) else { return };
        let b = &mut e.outputs;
        let (Some(item), Some(data)) = (&b.chosen, &b.loaded) else { return };
        if !item.unity_thumbnail() || data.photo.is_some() {
            return;
        }
        let selected = item.clone();
        let digest = data.sha.clone();
        let ticket = begin_thumbnail(b);
        let worker = ticket.clone();
        let project = root.clone();
        let expected = epoch.clone();
        let input = selected.clone();
        let sha = digest.clone();
        let connection = session.clone();
        let task = self.backend.rt.spawn(async move {
            let active = move || worker.strong_count() > 0 && connection.upgrade().is_some();
            ensure!(active(), "Preview closed");
            // Catalog paths may have the Windows extended-path prefix.
            ensure!(input.root == project || input.root.canonicalize()? == project.canonicalize()?,
                "Thumbnail belongs to a different project");
            let path = input.rel.to_string_lossy().replace('\\', "/");
            unity_photo(project, expected, path, sha, input.name(), None, active).await
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |s, cx| {
                let e = &s.editor;
                if !e.outputs.request.as_ref().is_some_and(|t| ticket.ptr_eq(&Arc::downgrade(t))) {
                    return;
                }
                let current = s.tab == Tab::Review
                    && s.output_root().as_ref() == Some(&root)
                    && session.upgrade().is_some_and(|sender| {
                        e.link.as_ref().is_some_and(|l| sender.same_channel(&l.send))
                    })
                    && thumbnail_epoch(e, &root) == Some(epoch.as_str())
                    && e.outputs.chosen.as_ref().is_some_and(|item| item.unity_thumbnail() && item.same(&selected));
                let b = &mut s.editor.outputs;
                b.request = None;
                b.loading = false;
                if let Some(data) = b.loaded.as_mut().filter(|d| current && d.sha == digest && d.photo.is_none()) {
                    match result {
                        Ok(Ok((photo, caption, report))) => {
                            data.photo = photo;
                            data.caption = Some(caption);
                            data.shader = report;
                        }
                        _ => {
                            data.caption =
                                Some("Unity preview unavailable · refresh or open in Unity".into())
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[test]
fn thumbnail_waiters_do_not_extend_a_closed_or_replaced_selection() {
    let mut b = Browser::default();
    let waiter = begin_thumbnail(&mut b);
    let worker = waiter.clone();
    assert_eq!(worker.strong_count(), 1);
    let fresh = begin_thumbnail(&mut b);
    assert_eq!(worker.strong_count(), 0);
    assert!(!waiter.ptr_eq(&fresh));
    b.request = None;
    assert_eq!(fresh.strong_count(), 0);
}

#[test]
fn thumbnail_epoch_requires_the_attached_project_and_edit_mode() {
    let root = Path::new("lab");
    let mut e = Editor::default();
    let (send, receiver) = async_channel::bounded(1);
    e.link = Some(Connection {
        root: root.into(),
        send,
        updates: async_channel::bounded(1).1,
        frames: async_channel::bounded(1).1,
        game: async_channel::bounded(1).1,
    });
    e.outputs.root = Some(root.into());
    e.connected = true;
    e.state = json!({"epoch":"first", "playing":false, "assetThumbnails":true});
    let shown = thumbnail_epoch(&e, root).unwrap().to_owned();
    assert!(thumbnail_epoch(&e, Path::new("other")).is_none());
    e.state["epoch"] = json!("reopened");
    assert_ne!(thumbnail_epoch(&e, root), Some(shown.as_str()));
    e.state["playing"] = json!(true);
    assert!(thumbnail_epoch(&e, root).is_none());
    e.state["playing"] = json!(false);
    e.connected = false;
    assert!(thumbnail_epoch(&e, root).is_none());
    e.connected = true;
    drop(receiver);
    assert!(thumbnail_epoch(&e, root).is_none());
}

#[cfg(debug_assertions)]
impl StudioApp {
    pub(super) fn check_thumbnail(&mut self, cx: &mut Context<Self>) {
        use gpui::{AppContext, MouseUpEvent, PlatformInput};
        self._tasks.push(cx.spawn(async move|this,cx|{
            for tick in 0..30{
                cx.background_executor().timer(Duration::from_millis(400)).await;
                let (handle,click,ready)=this.update(cx,|s,cx|{
                    if tick==2{s.show_outputs(Some("Assets/Lantern.prefab".into()),cx)}
                    let b=&s.editor.outputs;
                    let p=b.loaded.as_ref().and_then(|l|l.photo.as_ref());
                    let click=tick==7 && p.is_none() && !b.loading && s.editor.connected && b.chosen.as_ref().is_some_and(|it|it.rel==Path::new("Assets/Lantern.prefab"));
                    println!("MAGS_THUMB tick={tick} selected={:?} clicked={click} ready={} details={:?}",b.chosen.as_ref().map(Item::name),p.is_some(),b.loaded.as_ref().and_then(|d|d.caption.as_ref()));
                    (s.editor.windows.main.unwrap(),click,p.is_some())
                }).unwrap();
                if click{
                    cx.update_window(handle,|_,w,cx|{
                        let position=point(px(560.),px(441.));
                        w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent{position,pressed_button:None,modifiers:Default::default()}),cx);
                        w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent{button:MouseButton::Left,position,click_count:1,first_mouse:false,modifiers:Default::default()}),cx);
                        w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent{button:MouseButton::Left,position,click_count:1,modifiers:Default::default()}),cx);
                    }).unwrap();
                }
                if tick>19 && ready {break}
            }
            cx.update(|app|app.quit());
        }));
    }
}

fn golden_view_items(
    root: &Path,
    run_id: &str,
    view: &studio_core::golden::ViewResult,
) -> Vec<Item> {
    let mut run_components = Path::new(run_id).components();
    if !matches!(run_components.next(), Some(Component::Normal(id)) if id == run_id)
        || run_components.next().is_some()
    {
        return Vec::new();
    }
    let run = Path::new(studio_core::golden::RUNS_DIR).join(run_id);
    [
        ("baseline", &view.baseline, "Golden baseline", view.baseline_sha.clone()),
        ("capture", &view.capture, "Golden capture", view.capture_sha.clone()),
        ("diff", &view.heatmap, "Golden difference", view.heatmap_sha.clone()),
    ]
    .into_iter()
    .filter_map(|(folder, record, source, expected_sha)| {
        let path = Path::new(record.as_ref()?);
        let mut components = path.components();
        if !matches!(components.next(), Some(Component::Normal(name)) if name == folder)
            || !matches!(components.next(), Some(Component::Normal(_)))
            || components.next().is_some()
            || path.extension().and_then(|ext| ext.to_str()) != Some("png")
        {
            return None;
        }
        Some(Item {
            root: root.to_owned(),
            rel: run.join(path),
            source,
            review: None,
            expected_sha,
        })
    })
    .collect()
}

#[test]
fn golden_review_keeps_view_roles_and_rejects_unscoped_paths() {
    let mut view: studio_core::golden::ViewResult = serde_json::from_value(serde_json::json!({
        "key": "cam", "scene": "Scene", "view": "Game", "width": 1280, "height": 720,
        "baselineRel": "Tests/Golden/cam.png", "status": "fail",
        "baseline": "baseline/cam.png", "capture": "capture/cam.png", "heatmap": "diff/cam.png",
        "captureSha": "a".repeat(64), "baselineSha": "b".repeat(64), "heatmapSha": "c".repeat(64)
    })).unwrap();
    let root = Path::new("fixture");
    let items = golden_view_items(root, "run-1", &view);
    assert_eq!(items.iter().map(|item| item.source).collect::<Vec<_>>(),
        ["Golden baseline", "Golden capture", "Golden difference"]);
    assert_eq!(items[0].expected_sha, view.baseline_sha);
    assert_eq!(items[1].expected_sha, view.capture_sha);
    assert_eq!(items[2].expected_sha, view.heatmap_sha);
    assert_eq!(items[1].rel, Path::new(".gamedev-studio/golden/run-1/capture/cam.png"));
    assert!(items.iter().all(|item| item.decision_target().is_none()));
    assert!(golden_view_items(root, "../run-1", &view).is_empty());
    view.heatmap = Some("diff/../capture/cam.png".into());
    view.baseline = Some("capture/cam.png".into());
    let items = golden_view_items(root, "run-1", &view);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].source, "Golden capture");
}

// Open a tool's actual results as one read-only set. A review id, when
// present, is resolved against the current project's database, never inferred
// from a filename or from the last submission shown by another workspace.
impl StudioApp {
    pub(in crate::app) fn tool_result_click(
        &self,
        files: Vec<PathBuf>,
        source: &'static str,
    ) -> impl Fn(&mut Self, &gpui::ClickEvent, &mut Window, &mut Context<Self>) + use<> {
        let scope = OutputScope::capture(self);
        move |app, _, _, cx| {
            if scope.as_ref().is_some_and(|scope| scope.current(app)) {
                app.inspect_tool_files_at(files.clone(), None, source, cx);
            }
        }
    }

    pub(in crate::app) fn inspect_tool_files_at(
        &mut self,
        files: Vec<PathBuf>,
        selected: Option<usize>,
        source: &'static str,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.output_root() else {
            return;
        };
        if !self.editor_visible() {
            return;
        }
        let mut focus = None;
        let mut list = Vec::new();
        for (index, path) in files.into_iter().take(512).enumerate() {
            let rel = if path.is_absolute() {
                let Ok(rel) = path.strip_prefix(&root) else {
                    continue;
                };
                rel.to_owned()
            } else {
                path
            };
            if rel.as_os_str().is_empty()
                || !rel.components().all(|c| matches!(c, Component::Normal(_)))
            {
                continue;
            }
            if selected == Some(index) || (selected.is_none() && list.is_empty()) {
                focus = Some(list.len());
            }
            list.push(Item {
                root: root.clone(),
                rel,
                source,
                review: None,
                expected_sha: None,
            });
        }
        let Some(first) = focus.and_then(|i| list.get(i)).cloned() else {
            self.editor.message = "Use Preview → Open files for an external output".into();
            cx.notify();
            return;
        };
        if self.editor.lab.is_some() {
            println!(
                "MAGS_TOOL_OUTPUT count={} selected={} kind={}",
                list.len(),
                focus.unwrap_or_default(),
                first.category()
            );
        }
        self.open_tool_set(root, list, first, cx);
    }

    pub(in crate::app) fn inspect_saved_capture(
        &mut self,
        assets: Vec<studio_core::tool_preview::Asset>,
        source: &'static str,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.output_root().filter(|_| self.editor_visible()) else { return };
        let list: Vec<_> = assets.into_iter().map(|asset| Item {
            root: root.clone(),
            rel: asset.relative,
            source,
            review: None,
            expected_sha: Some(asset.sha256),
        }).collect();
        if let Some(first) = list.first().cloned() {
            self.open_tool_set(root, list, first, cx);
        }
    }

    pub(in crate::app) fn inspect_dialogue_take(
        &mut self,
        line: &studio_core::narrative::lines::DialogueLine,
        take: &studio_core::narrative::voice::preview::Take,
        cx: &mut Context<Self>,
    ) {
        let Some(line_id) = line.id.clone() else { return };
        let Some(root) = self.output_root().filter(|_| self.editor_visible()) else { return };
        let list: Vec<_> = std::iter::once(&take.clip)
            .chain(take.provenance.as_ref())
            .map(|file| Item {
                root: root.clone(),
                rel: file.path.clone(),
                source: NARRATIVE_VOICE,
                review: None,
                expected_sha: Some(file.sha256.clone()),
            })
            .collect();
        if let Some(first) = list.first().cloned() {
            self.open_tool_set(root, list, first, cx);
            self.editor.outputs.dialogue_take = Some(DialogueTake {
                speaker: line.speaker.clone(),
                line_id,
                text: line.text.clone(),
                text_match: take.status,
            });
        }
    }

    pub(in crate::app) fn dismiss_saved_capture(
        &mut self,
        assets: &[studio_core::tool_preview::Asset],
        cx: &mut Context<Self>,
    ) {
        let browser = &mut self.editor.outputs;
        if !browser.tool_set || !browser.chosen.as_ref().is_some_and(|item| {
            assets.iter().any(|asset| {
                item.rel == asset.relative && item.expected_sha.as_ref() == Some(&asset.sha256)
            })
        }) {
            return;
        }
        if self.tab == Tab::Review {
            self.tab = browser.return_tab();
        }
        browser.close(cx);
    }

    pub(in crate::app) fn inspect_golden_view(
        &mut self,
        run_id: &str,
        view: &studio_core::golden::ViewResult,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.output_root().filter(|_| self.editor_visible()) else {
            return;
        };
        if !self.backend.studio().is_some_and(|studio| {
            studio.paths.root == root && studio.golden_run(run_id).is_some_and(|run| {
                run.views.iter().any(|current| current == view)
            })
        }) {
            self.editor.message = "Golden run changed · reopen Golden tests to refresh its captures".into();
            cx.notify();
            return;
        }
        let list = golden_view_items(&root, run_id, view);
        if let Some(first) = list.iter().find(|item| item.source == "Golden capture").cloned() {
            self.open_tool_set(root, list, first, cx);
        } else {
            self.editor.message = "This view has no valid recorded capture".into();
            cx.notify();
        }
    }

    pub(in crate::app::editor) fn inspect_shader_render(
        &mut self,
        asset: studio_core::tool_preview::Asset,
        status: Option<shader::Status>,
        cx: &mut Context<Self>,
    ) {
        if !self.editor_visible() || self.output_root().is_none() {
            return;
        }
        self.inspect_saved_capture(vec![asset], "Unity shader render", cx);
        self.editor.outputs.shader_capture_status = status;
    }

    pub(in crate::app::editor) fn inspect_shader_pair(
        &mut self,
        baseline: (studio_core::tool_preview::Asset, String, Option<shader::Status>),
        candidate: (studio_core::tool_preview::Asset, String, Option<shader::Status>),
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.output_root().filter(|_| self.editor_visible()) else { return };
        let item = |asset: studio_core::tool_preview::Asset, source| Item {
            root: root.clone(),
            rel: asset.relative,
            source,
            review: None,
            expected_sha: Some(asset.sha256),
        };
        let pair = ShaderPair {
            baseline: item(baseline.0, "Unity shader baseline"),
            baseline_name: baseline.1,
            baseline_status: baseline.2,
            candidate: item(candidate.0, "Unity shader comparison"),
            candidate_name: candidate.1,
            candidate_status: candidate.2,
        };
        // Set the comparison after open_tool_set clears the previous visit,
        // then load both receipts through the same Refresh entry point.
        let first = pair.candidate.clone();
        self.open_tool_set_with_shader_pair(root, vec![first.clone()], first, Some(pair), cx);
    }

    pub(in crate::app) fn set_saved_vfx_times(&mut self, times: Option<Vec<f64>>, cx: &mut Context<Self>) {
        if self.editor.outputs.tool_set {
            self.editor.outputs.saved_vfx_times = times.unwrap_or_default();
            cx.notify();
        }
    }

    #[cfg(debug_assertions)]
    pub(in crate::app) fn lab_saved_vfx_sample(&self) -> Option<(usize, f64)> {
        let browser = &self.editor.outputs;
        if browser.loading || browser.loaded.is_none() {
            return None;
        }
        browser.saved_vfx_sample(browser.chosen.as_ref()?)
    }

    #[cfg(debug_assertions)]
    pub(in crate::app) fn lab_motion_start(&self) -> Option<[u32; 4]> {
        let browser = &self.editor.outputs;
        let chosen = browser.chosen.as_ref()?;
        browser.loaded.as_ref()?.photo.as_ref()?;
        let index = browser.files.iter().position(|item| item.same(chosen))?;
        browser.motion.start_cell(browser.motion.layouts.get(index)?)
    }

    #[cfg(debug_assertions)]
    pub(in crate::app) fn lab_motion_cell(&self) -> Option<[u32; 4]> {
        let browser = &self.editor.outputs;
        let chosen = browser.chosen.as_ref()?;
        browser.loaded.as_ref()?.photo.as_ref()?;
        let index = browser.files.iter().position(|item| item.same(chosen))?;
        let (angle, sample) = browser.motion.selection?;
        browser.motion.layouts.get(index)?.cell(angle, sample)
    }

    pub(in crate::app) fn set_saved_motion_layouts(
        &mut self,
        layouts: Vec<studio_core::tool_preview::MotionLayout>,
        notes: MotionNotes,
        cx: &mut Context<Self>,
    ) {
        if self.editor.outputs.tool_set {
            self.editor.outputs.motion.layouts = layouts;
            self.editor.outputs.motion.notes = notes;
            motion::hydrate_notes(&self.editor.outputs, cx);
            cx.notify();
        }
    }

    pub(in crate::app::editor) fn inspect_project_motion(
        &mut self,
        files: tempfile::TempDir,
        sheets: Vec<(studio_core::tool_preview::Asset, studio_core::tool_preview::MotionLayout)>,
        notes: MotionNotes,
        request: std::sync::Weak<()>,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.output_root() else { return };
        let (list, layouts): (Vec<_>, Vec<_>) = sheets.into_iter().map(|(asset, layout)| {
            (Item {
                root: files.path().to_owned(),
                rel: asset.relative,
                source: "Project motion snapshot",
                review: None,
                expected_sha: Some(asset.sha256),
            }, layout)
        }).unzip();
        let Some(first) = list.first().cloned() else { return };
        self.open_tool_set(root, list, first, cx);
        self.editor.outputs.local_motion_files = Some(files);
        self.editor.outputs.motion.project_request = Some(request);
        self.set_saved_motion_layouts(layouts, notes, cx);
    }

    pub(in crate::app) fn set_output_atlas(
        &mut self,
        layout: Option<studio_core::tool_preview::AtlasLayout>,
        cx: &mut Context<Self>,
    ) {
        if self.editor.outputs.tool_set {
            self.editor.outputs.atlas = atlas::State::new(layout);
            cx.notify();
        }
    }

    fn open_tool_set(&mut self, root: PathBuf, list: Vec<Item>, first: Item, cx: &mut Context<Self>) {
        self.open_tool_set_with_shader_pair(root, list, first, None, cx);
    }

    fn open_tool_set_with_shader_pair(
        &mut self, root: PathBuf, list: Vec<Item>, first: Item, shader_pair: Option<ShaderPair>,
        cx: &mut Context<Self>,
    ) {
        self.editor.release();
        let b = &mut self.editor.outputs;
        let origin = b.tool_set_origin(self.tab);
        b.close(cx);
        b.previous = Some(origin);
        b.root = Some(root);
        b.tool_set = true;
        b.shader_pair = shader_pair;
        b.files = list;
        self.tab = Tab::Review;
        self.select_output(first, cx);
        cx.notify();
    }

    pub(in crate::app) fn inspect_submission(&mut self, r: ReviewItem, cx: &mut Context<Self>) {
        if !self.editor_visible() {
            self.go_tab(Tab::Review);
            cx.notify();
            return;
        }
        let rel = if r.status == ReviewStatus::Imported {
            r.destination.clone().unwrap_or_else(|| r.path.clone())
        } else {
            r.path.clone()
        };
        let it = Item {
            root: r.worktree.clone(),
            rel: rel.into(),
            source: "Review",
            review: Some(Box::new(r)),
            expected_sha: None,
        };
        let with_scene = self.editor.outputs.tool_set.then(|| self.editor.review_with_scene());
        let browser = &mut self.editor.outputs;
        browser.leave_tool_set(cx);
        if let Some(with_scene) = with_scene {
            browser.present(with_scene);
        }
        browser.release(cx);
        browser.choose(it, cx);
        browser.exact_on_scan = true;
        self.show_outputs(None, cx);
    }
}

#[test]
fn replacing_review_content_keeps_the_originating_studio_tab() {
    let b = Browser { previous: Some(Tab::Ship), ..Default::default() };
    assert_eq!(b.tool_set_origin(Tab::Review), Tab::Ship);
    assert_eq!(b.tool_set_origin(Tab::Forge), Tab::Forge);
    let b = Browser { previous: Some(Tab::Review), ..Default::default() };
    assert_eq!(b.tool_set_origin(Tab::Review), Tab::Home);
}

#[test]
fn inspect_animation_steps_without_touching_source() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("spark.gif");
    {
        let mut gif = image::codecs::gif::GifEncoder::new(std::fs::File::create(&path).unwrap());
        for c in [0, 64, 255] {
            gif.encode_frame(image::Frame::from_parts(
                image::RgbaImage::from_pixel(2, 2, image::Rgba([c, 0, 0, 255])),
                0,
                0,
                image::Delay::from_numer_denom_ms(40, 1),
            ))
            .unwrap();
        }
    }
    let bytes = std::fs::read(&path).unwrap();
    let item = Item {
        root: d.path().to_owned(),
        rel: "spark.gif".into(),
        source: "Tool output",
        review: None,
        expected_sha: None,
    };
    let data = inspect(&item).unwrap();
    assert_eq!(data.sequence.len(), 3);
    assert_eq!(data.sequence[1].1, Duration::from_millis(40));
    let mut b = Browser {
        loaded: Some(data),
        ..Default::default()
    };
    b.reset();
    b.reference = b.loaded.as_ref().unwrap().photo.clone();
    b.probe = Some((1., 1.));
    let area = (8., 8.);
    assert_eq!(b.pixel(area).unwrap().compact(), "A frame #000000 A255");
    b.advance(2);
    assert_eq!(b.frame, 2);
    assert_eq!(b.pixel(area).unwrap().compact(), "A frame #000000 A255");
    b.probe = Some((6., 1.));
    assert_eq!(b.pixel(area).unwrap().compact(), "B frame #FF0000 A255");
    b.advance(1);
    assert_eq!(b.frame, 0);
    assert_eq!(b.pixel(area).unwrap().compact(), "B frame #000000 A255");
    b.origin.set((5., 0.));
    assert_eq!(b.pixel(area).unwrap().compact(), "A frame #000000 A255");
    assert_eq!(bytes, std::fs::read(path).unwrap());
}

#[cfg(target_os = "macos")]
#[test]
fn movie_refuses_playlists_and_stale_requests() {
    let env = tempfile::tempdir().unwrap();
    let item = Item {
        root: env.path().to_owned(),
        rel: "movie.mp4".into(),
        source: "Tool output",
        review: None,
        expected_sha: None,
    };
    let content = b"#EXTM3U\nexternal.dat\n";
    std::fs::write(item.root.join(&item.rel), content).unwrap();
    assert_eq!(item.category(), "Video");
    assert!(inspect_active(&item, || false)
        .err()
        .unwrap()
        .to_string()
        .contains("Selection changed"));
    assert!(inspect(&item)
        .err()
        .unwrap()
        .to_string()
        .contains("Unsupported movie container"));
    assert_eq!(std::fs::read(item.file().unwrap()).unwrap(), content);
}

#[test]
fn included_files_have_read_only_inspection_and_exact_return() {
    use studio_core::{db::Db, review::sha256_file};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let db = Db::open_in_memory().unwrap();
    let rel = "_Staging/pier/models/lamp.glb";
    let primary = root.join(rel);
    let child = primary.with_file_name("lamp_info.txt");
    std::fs::create_dir_all(primary.parent().unwrap()).unwrap();
    std::fs::write(&primary, b"geometry").unwrap();
    std::fs::write(&child, b"original").unwrap();
    let id = db
        .insert_review_item(
            "pier",
            Some("lamp"),
            AssetKind::Model,
            Role::Modeling3d,
            &root,
            rel,
            &json!({}),
            true,
            "",
            &[],
            &sha256_file(&primary).unwrap(),
        )
        .unwrap();
    let item = Item {
        root,
        rel: rel.into(),
        source: "Review",
        review: db.review_item(id).unwrap().map(Box::new),
        expected_sha: None,
    };
    let data = inspect(&item).unwrap();
    assert_eq!(data.included.len(), 1);
    let (mut catalog_files, _) = catalog(&item.root);
    assert_eq!(catalog_files.len(), 2);
    let mut other = item.review.as_deref().unwrap().clone();
    let elsewhere = tempfile::tempdir().unwrap();
    other.worktree = elsewhere.path().to_owned();
    group_pending(&mut catalog_files, &[other], &item.root);
    assert_eq!(catalog_files.len(), 2);
    group_pending(
        &mut catalog_files,
        std::slice::from_ref(item.review.as_deref().unwrap()),
        &item.root,
    );
    assert!(catalog_files.is_empty());
    let second = item.attachment(&data.included[0]);
    assert_eq!(inspect(&second).unwrap().text.as_deref(), Some("original"));
    assert!(second.decision_target().is_none());
    let parent = second.parent_submission().unwrap();
    assert!(item.same(&parent));
    assert_eq!(parent.decision_target().unwrap().id, id);
    std::fs::write(&child, b"modified").unwrap();
    assert!(inspect(&second).is_err());
    assert!(inspect(&parent).is_err());

    let mut imported = parent.clone();
    let owner = imported.review.as_mut().unwrap();
    owner.status = ReviewStatus::Imported;
    owner.destination = Some("Assets/Imported/Lamp.glb".into());
    imported.rel = PathBuf::from(owner.destination.as_ref().unwrap());
    let dest = imported.root.join(&imported.rel);
    std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
    std::fs::copy(parent.file().unwrap(), &dest).unwrap();
    let installed = imported.attachment(&data.included[0]);
    std::fs::write(installed.root.join(&installed.rel),b"original").unwrap();
    let imported_report = inspect(&imported).unwrap();
    assert_eq!(imported_report.included, data.included);
    assert!(imported_report.recorded_media.is_none());
    assert!(imported_report.caption.as_deref().unwrap().starts_with("Recorded media preview unavailable"));
    assert_eq!(inspect(&installed).unwrap().text.as_deref(), Some("original"));
    assert!(installed.parent_submission().unwrap().same(&imported));
    assert!(installed.decision_target().is_none() && imported.decision_target().is_none());
    std::fs::write(installed.root.join(&installed.rel),b"modified").unwrap();
    assert!(inspect(&installed).is_err());
}

#[test]
fn project_list_preserves_directories_and_hides_metadata() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("Assets");
    std::fs::create_dir_all(dir.join("Pier")).unwrap();
    for name in [
        "Pier/Lantern.png",
        "Lantern.png",
        "Lantern.png.meta",
        ".hidden",
    ] {
        std::fs::write(dir.join(name), b"test").unwrap();
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(&dir, dir.join("link")).unwrap();
    let path = root.path().canonicalize().unwrap();
    assert_eq!(
        project_files(&path, || true).unwrap(),
        (
            vec![
                PathBuf::from("Assets/Lantern.png"),
                PathBuf::from("Assets/Pier/Lantern.png")
            ],
            false
        )
    );
}

#[test]
fn thumbnails_are_limited_to_imported_project_assets() {
    let mut item = Item {
        root: "lab".into(),
        rel: "Assets/Props/Light.prefab".into(),
        source: "Project",
        review: None,
        expected_sha: None,
    };
    assert!(item.unity_thumbnail());
    item.source = "Review";
    assert!(!item.unity_thumbnail());
    item.source = "Project";
    item.rel = "_Staging/Light.prefab".into();
    assert!(!item.unity_thumbnail());
    item.rel = "Assets/Props/Light.png".into();
    assert!(!item.unity_thumbnail());
}
