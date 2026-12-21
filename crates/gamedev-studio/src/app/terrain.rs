//! Terrain tab: generate a terrain (noise + erosion + roads + biomes + scatter) with a live
//! hill-shaded preview, tune it with sliders, pick CC0 ground textures for each layer, set
//! scatter prefabs, check instance counts, and build it in Unity (`terrain_build`) on click.
//! Specs live in `Design/terrain/<name>.toml`.

use super::lighting::{cell_value, fraction, hex_u32, to_render_image};
use super::{editor::PreviewScope, workspace::draft_owner::Owner, StudioApp};
use crate::widgets::{button, chip, primary, section, theme::*, TextInput};
use anyhow::{bail, Context as _, Result};
use gpui::{div, img, prelude::*, px, rgb, Context, Div, Entity, ObjectFit, RenderImage, SharedString};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use studio_core::editor_session::EditorSession;
use studio_core::engine::Studio;
use studio_core::events::{Level, StudioEvent};
use studio_core::terrain::{self, noise::NoiseKind, preview, IslandSpec, NoteLevel, PerfNote, PlateauSpec, ScatterKind, TerrainSpec, TerrainStats};
use studio_core::unity::{CallOptions, UnityBridge};
use studio_media::library::{self, AssetType, LibraryHit, Source};

mod texture_preview;
use texture_preview::TexturePreview;

const CELLS: usize = 20;
/// Interactive previews are generated at most at this resolution (the build uses the spec's).
const PREVIEW_RES: usize = 257;
const SIZES: [(&str, f32, usize); 4] = [("Small 250 m", 250.0, 257), ("Medium 500 m", 500.0, 513), ("Large 1 km", 1000.0, 513), ("Huge 2 km", 2000.0, 1025)];

pub struct TerrainView {
    images: Option<[Arc<RenderImage>; 2]>,
    pub stats: TerrainStats,
    pub notes: Vec<PerfNote>,
    pub counts: Vec<(String, ScatterKind, u64, bool)>,
    pub preview_res: usize,
}

#[derive(Default)]
enum TexturePicker {
    #[default]
    Idle,
    Searching { layer: usize, request: u64 },
    Results { layer: usize, request: u64, hits: Result<Vec<LibraryHit>, String> },
    Importing { layer: usize, request: u64 },
}

impl TexturePicker {
    fn finish_search(&mut self, request: u64, hits: Result<Vec<LibraryHit>, String>) {
        if let Self::Searching { layer, request: current } = *self {
            if current == request {
                *self = Self::Results { layer, request, hits };
            }
        }
    }

    fn begin_import(&mut self, request: u64, index: usize) -> Option<LibraryHit> {
        let Self::Results { layer, request: current, hits: Ok(hits) } = self else { return None };
        if *current != request {
            return None;
        }
        let hit = hits.get(index)?.clone();
        *self = Self::Importing { layer: *layer, request };
        Some(hit)
    }

    fn finish_import(&mut self, request: u64) -> Option<usize> {
        let Self::Importing { layer, request: current } = *self else { return None };
        if current != request {
            return None;
        }
        *self = Self::Idle;
        Some(layer)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ActiveTerrainScene {
    epoch: String,
    path: String,
    handle: String,
}

impl ActiveTerrainScene {
    fn parse(destination: &Value) -> Result<Self> {
        let read = |value: &Value| value.as_str().filter(|s| !s.is_empty()).map(str::to_owned);
        let scene = &destination["activeScene"];
        Ok(Self {
            epoch: read(&destination["editorEpoch"]).context("Unity did not identify the terrain build session")?,
            path: read(&scene["path"]).context("Unity did not identify a saved active scene")?,
            handle: read(&scene["handle"]).context("Unity did not identify the active scene handle")?,
        })
    }

    fn verify(&self, destination: &Value) -> Result<()> {
        if &Self::parse(destination)? != self {
            bail!("The active Unity scene or Editor session changed. Review the active scene and build again.");
        }
        Ok(())
    }
}

#[derive(Default)]
enum ActiveSceneReview {
    #[default]
    Idle,
    Checking(Arc<()>),
    Ready(ActiveTerrainScene),
    Failed(String),
}

pub struct TerrainUi {
    pub spec: TerrainSpec,
    pub view: Option<Result<TerrainView, String>>,
    view_owner: Owner<Studio>,
    preview_with_overlays: bool,
    pub busy: bool,
    pub gen: u64,
    pub scatter_sel: usize,
    pub asset_input: Entity<TextInput>,
    name_input: Entity<TextInput>,
    textures: TexturePicker,
    texture_request: u64,
    texture_preview: Option<TexturePreview>,
    pub dedicated_scene: bool,
    active_scene_review: ActiveSceneReview,
    pub status: Option<(bool, String)>,
    pending_builds: HashSet<PathBuf>,
}

impl TerrainUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        Self {
            spec: TerrainSpec::default(),
            view: None,
            view_owner: Owner::default(),
            preview_with_overlays: true,
            busy: false,
            gen: 0,
            scatter_sel: 0,
            asset_input: cx.new(|cx| TextInput::new(cx, "Assets/… prefab (trees/props) or grass texture (details)", false)),
            name_input: cx.new(|cx| TextInput::new(cx, "Name for a new terrain", false)),
            textures: TexturePicker::default(),
            texture_request: 0,
            texture_preview: None,
            dedicated_scene: true,
            active_scene_review: ActiveSceneReview::Idle,
            status: None,
            pending_builds: HashSet::new(),
        }
    }
}

/// One slider: label, getter, setter, range, step.
type Getter = fn(&TerrainSpec) -> f32;
type Setter = fn(&mut TerrainSpec, f32);

pub const SLIDERS: &[(&str, Getter, Setter, f32, f32, f32)] = &[
    ("Height (m)", |s| s.size[1], |s, v| s.size[1] = v, 5.0, 600.0, 5.0),
    ("Relief", |s| s.noise.amplitude, |s, v| s.noise.amplitude = v, 0.05, 1.0, 0.05),
    ("Feature size", |s| s.noise.frequency, |s, v| s.noise.frequency = v, 0.5, 12.0, 0.25),
    ("Detail (octaves)", |s| s.noise.octaves as f32, |s, v| s.noise.octaves = v.round().clamp(1.0, 10.0) as u32, 1.0, 9.0, 1.0),
    ("Swirl (warp)", |s| s.noise.warp, |s, v| s.noise.warp = v, 0.0, 1.0, 0.05),
    ("Peak sharpness", |s| s.noise.exponent, |s, v| s.noise.exponent = v, 0.5, 3.0, 0.1),
    ("Water level", |s| s.water_level, |s, v| s.water_level = v, 0.0, 0.4, 0.01),
    ("Rain erosion", |s| s.erosion.hydraulic_droplets as f32, |s, v| s.erosion.hydraulic_droplets = v.round().max(0.0) as u32, 0.0, 150_000.0, 5000.0),
    ("Slope erosion", |s| s.erosion.thermal_iterations as f32, |s, v| s.erosion.thermal_iterations = v.round().max(0.0) as u32, 0.0, 60.0, 2.0),
];

fn opts(secs: u64) -> CallOptions {
    CallOptions { timeout: Duration::from_secs(secs), role: "studio".into(), allow_batch: false }
}

/// Spec used for the interactive preview (capped resolution).
pub fn preview_spec(spec: &TerrainSpec) -> TerrainSpec {
    let mut s = spec.clone();
    s.resolution = s.resolution.min(PREVIEW_RES);
    s
}

fn render_view(spec: TerrainSpec) -> Result<(TerrainView, [image::RgbaImage; 2]), String> {
    let s = preview_spec(&spec);
    let out = terrain::generate(&s).map_err(|e| format!("{e:#}"))?;
    let render = |overlays| {
        let p = preview::render(&out, &preview::PreviewOptions {
            max_px: 460, show_scatter: overlays, show_roads: overlays, ..Default::default()
        });
        image::RgbaImage::from_raw(p.width as u32, p.height as u32, p.rgba)
            .ok_or("preview buffer size mismatch")
    };
    let images = [render(false)?, render(true)?];
    let counts = out.scatter.iter().map(|x| (x.name.clone(), x.kind, x.count, x.capped)).collect();
    // the caller turns the RGBA into a RenderImage on the UI thread
    Ok((TerrainView { images: None, stats: out.stats, notes: out.notes, counts, preview_res: s.resolution }, images))
}

fn search_cache() -> Option<PathBuf> {
    studio_core::config::studio_data_dir().map(|d| d.join("cache").join("asset-library"))
}

/// CC0 / local ground textures for a query (blocking: run off the UI thread).
pub fn search_textures(cfg: &studio_core::config::AssetLibraryConfig, query: &str) -> Result<Vec<LibraryHit>> {
    let http = library::http::Http::new(cfg.max_download_mb << 20);
    let cache = search_cache();
    let mut hits = vec![];
    let mut errors = vec![];
    if cfg.online {
        match library::polyhaven::listing(&http, cache.as_deref(), AssetType::Texture) {
            Ok(list) => hits.extend(library::polyhaven::search(&list, query, AssetType::Texture, 5)),
            Err(e) => errors.push(format!("Poly Haven: {e:#}")),
        }
        match http.get_json(&library::ambientcg::search_url(query, AssetType::Texture, 5)) {
            Ok(v) => hits.extend(library::ambientcg::parse_search(&v, query, AssetType::Texture, 5)),
            Err(e) => errors.push(format!("ambientCG: {e:#}")),
        }
    }
    let folders = cfg.search_folders(&library::local::default_folders());
    let idx = library::local::load_or_build(cache.as_ref().map(|c| c.join("local-index.json")).as_deref(), &folders);
    hits.extend(library::local::search(&idx, query, AssetType::Texture, 4));
    if hits.is_empty() && !errors.is_empty() {
        bail!("{}", errors.join("; "));
    }
    hits.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
    hits.truncate(10);
    Ok(hits)
}

fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

/// Download a texture set into `Assets/_Project/Terrain/Textures/<id>/` (user click), credit it,
/// and return `(albedo, normal)` project paths.
pub fn fetch_texture(cfg: &studio_core::config::AssetLibraryConfig, root: &Path, hit: &LibraryHit) -> Result<(String, Option<String>)> {
    let folder = library::sanitize_component(&hit.id).context("invalid asset id")?;
    let dest = root.join("Assets/_Project/Terrain/Textures").join(&folder);
    let http = library::http::Http::new(cfg.max_download_mb << 20);
    let req = library::FetchRequest { id: hit.id.clone(), asset_type: AssetType::Texture, resolution: cfg.default_resolution.clone(), format: None, maps: vec!["Diffuse".into(), "nor_gl".into()] };
    let res = match hit.source {
        Source::Polyhaven => library::polyhaven::fetch(&http, &req, &dest)?,
        Source::Ambientcg => library::ambientcg::fetch(&http, &req, &dest)?,
        Source::Local => library::local::fetch(&cfg.search_folders(&library::local::default_folders()), &req.id, &dest, cfg.max_download_mb << 20)?,
    };
    let normal = res.files.iter().find(|f| {
        let n = f.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        n.contains("nor_gl") || n.contains("normalgl") || (n.contains("normal") && !n.contains("dx"))
    });
    let main = rel(root, &res.main);
    append_credit(root, &res.credit, &main)?;
    Ok((main, normal.map(|n| rel(root, n))))
}

fn append_credit(root: &Path, c: &library::Credit, staged: &str) -> Result<()> {
    use std::io::Write;
    let path = root.join("Docs").join("CREDITS.md");
    std::fs::create_dir_all(path.parent().unwrap())?;
    let fresh = !path.exists();
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&path)?;
    if fresh {
        f.write_all(b"# Credits\n\nThird-party assets used in this project. Lines are appended automatically by MAGS's asset library; keep entries for assets you ship.\n\n")?;
    }
    let clean = |s: &str| s.chars().map(|c| if c.is_control() || matches!(c, '|' | '`' | '*' | '[' | ']') { ' ' } else { c }).collect::<String>();
    let authors = if c.authors.is_empty() { "unknown author".to_string() } else { c.authors.iter().map(|a| clean(a)).collect::<Vec<_>>().join(", ") };
    writeln!(f, "- {} — {:?} `{}` <{}> by {} — {} — terrain layer texture, stored as {}", clean(&c.name), c.source, clean(&c.source_id), clean(&c.url), authors, clean(&c.license), clean(staged))?;
    Ok(())
}

fn build_scene_path(stem: &str) -> String {
    format!("Assets/_Project/Scenes/Terrain/{stem}.unity")
}

fn build_asset_folder(stem: &str) -> String {
    format!("Assets/_Project/Terrain/{stem}")
}

/// Check both Unity destinations before writing a terrain export. Include orphaned metas.
fn require_new_destination(root: &Path, stem: &str, scene: Option<&str>) -> Result<()> {
    for path in std::iter::once(build_asset_folder(stem)).chain(scene.map(str::to_owned)) {
        for entry in [&path, &format!("{path}.meta")] {
            match std::fs::symlink_metadata(root.join(entry)) {
                Ok(_) => bail!("{entry} already exists. Apply a new terrain name to build a separate copy."),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => return Err(err).with_context(|| format!("checking {entry}")),
            }
        }
    }
    Ok(())
}

async fn attach_terrain_editor(root: &Path) -> Result<EditorSession> {
    let session = EditorSession::attach(root).await.context("Connect the matching Unity Editor before building terrain")?;
    if !session.supports("terrain_new_destination") || !session.supports("terrain_build_new") {
        bail!("Update AgentBridge in this project to build safely from MAGS. You can still preview or save the terrain spec.");
    }
    Ok(session)
}

async fn check_destination(bridge: &UnityBridge, stem: &str, scene: Option<&str>) -> Result<Value> {
    require_new_destination(&bridge.project, stem, scene)?;
    bridge.call_live("terrain_new_destination", json!({
        "name": stem,
        "assetDir": build_asset_folder(stem),
        "scenePath": scene,
    }), &opts(5)).await?.into_result()
}

/// Export the data and build the terrain through the bridge (explicit click only).
async fn build_in_unity(root: PathBuf, spec: TerrainSpec, active_scene: Option<ActiveTerrainScene>) -> Result<String> {
    let root = root.canonicalize()?;
    let session = attach_terrain_editor(&root).await?;
    session.reconcile_pending_writes()?;
    let bridge = UnityBridge::new(&root, None);
    let stem = spec.stem();
    let scene = active_scene.is_none().then(|| build_scene_path(&stem));
    let ready = check_destination(&bridge, &stem, scene.as_deref()).await?;
    let epoch = ready["editorEpoch"].as_str().filter(|epoch| !epoch.is_empty())
        .context("Unity did not identify the terrain build session")?;
    if let Some(expected) = active_scene {
        expected.verify(&ready)?;
    }
    let spec2 = spec.clone();
    let out = tokio::task::spawn_blocking(move || terrain::generate(&spec2)).await??;
    if let Some(e) = out.notes.iter().find(|n| n.level == NoteLevel::Error) {
        bail!("{}", e.message);
    }
    require_new_destination(&root, &stem, scene.as_deref())?;
    let mut args = terrain::build_args(&spec, &out, scene.as_deref());
    args["editorEpoch"] = json!(epoch);
    args["expectedScene"] = ready["activeScene"].clone();
    args["save"] = json!(true);

    // A timed-out request may still be reading its inputs. Give each dispatch its
    // own files and let only the explicit Save spec action write the design draft.
    let staging_parent = bridge.mailbox().join("terrain-input");
    std::fs::create_dir_all(&staging_parent)?;
    let staging = tempfile::Builder::new().prefix("build-").tempdir_in(staging_parent)?;
    let exports = terrain::export_files(&spec, &out)?;
    let stage = |path: &mut serde_json::Value| -> Result<()> {
        let original = path.as_str().context("Terrain input path is missing")?;
        let bytes = &exports.iter().find(|(export, _)| export == original)
            .context("Terrain input was not generated")?.1;
        let name = Path::new(original).file_name().context("Terrain input has no filename")?;
        let staged = staging.path().join(name);
        std::fs::write(&staged, bytes)?;
        *path = json!(rel(&root, &staged));
        Ok(())
    };
    stage(&mut args["heightsPath"])?;
    stage(&mut args["alphamap"]["path"])?;
    for detail in args["details"].as_array_mut().context("Terrain detail list is missing")? {
        stage(&mut detail["path"])?;
    }
    session.validate().context("Unity changed before the build. Reconnect and review the destination")?;
    let dispatch = bridge.call_interactive("terrain_build_new", args, &opts(900)).await;
    let r = match dispatch {
        Ok(response) => response.into_result()?,
        Err(error) => {
            let _ = staging.keep();
            return Err(error).context("Terrain build unconfirmed. Check the scene and assets in Unity, then reconnect to recover any pending receipt.");
        }
    };
    let warns = r["warnings"].as_array().map(|w| w.len()).unwrap_or(0);
    Ok(format!(
        "built {} in {}: {} trees, {} props, {} detail layers{}",
        r["root"].as_str().unwrap_or("terrain"),
        r["scene"].as_str().filter(|s| !s.is_empty()).unwrap_or("the open scene"),
        r["trees"],
        r["props"],
        r["detailLayers"],
        if warns > 0 { format!(" — {warns} warning(s), see the log: {}", r["warnings"]) } else { String::new() }
    ))
}

impl StudioApp {
    pub(super) fn terrain_regenerate(&mut self, cx: &mut Context<Self>) {
        self.terrain.gen += 1;
        let gen = self.terrain.gen;
        let spec = self.terrain.spec.clone();
        self.terrain.view_owner.bind(self.backend.studio().as_ref());
        // Every result is tied to the terrain draft that provided its layer.
        self.terrain.textures = TexturePicker::Idle;
        self.terrain.texture_preview = None;
        self.terrain.active_scene_review = ActiveSceneReview::Idle;
        self.terrain.busy = true;
        let task = cx.background_executor().spawn(async move { render_view(spec) });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |app, cx| {
                if app.terrain.gen != gen || !app.terrain.view_owner.owns(app.backend.studio().as_ref()) {
                    return;
                }
                app.terrain.busy = false;
                app.terrain.view = Some(r.map(|(mut v, images)| {
                    v.images = Some(images.map(to_render_image));
                    v
                }));
                cx.notify();
            });
        })
        .detach();
    }

    fn terrain_root(&self) -> Option<PathBuf> {
        self.backend.studio().map(|s| s.paths.root.clone())
    }

    fn terrain_save(&mut self, reviewed: u64) {
        if !self.terrain_draft_click(reviewed) {
            return;
        }
        let Some(root) = self.terrain_root() else {
            self.terrain.status = Some((false, "open a project first".into()));
            return;
        };
        let spec = &self.terrain.spec;
        let r = spec.validate().and_then(|_| {
            let rel = format!("{}/{}.toml", terrain::SPEC_DIR, spec.stem());
            let abs = root.join(&rel);
            std::fs::create_dir_all(abs.parent().unwrap())?;
            std::fs::write(&abs, spec.to_toml()?)?;
            Ok(rel)
        });
        self.terrain.status = Some(match r {
            Ok(rel) => (true, format!("saved {rel}")),
            Err(e) => (false, format!("{e:#}")),
        });
    }

    fn terrain_review_active_scene(&mut self, reviewed: u64, cx: &mut Context<Self>) {
        if !self.terrain_draft_click(reviewed)
            || self.terrain.dedicated_scene
            || self.terrain.busy
            || matches!(self.terrain.active_scene_review, ActiveSceneReview::Checking(_))
        {
            return;
        }
        let Some(root) = self.terrain_root() else { return };
        if self.terrain.pending_builds.contains(&root) {
            return;
        }
        let request = Arc::new(());
        self.terrain.active_scene_review = ActiveSceneReview::Checking(request.clone());
        let stem = self.terrain.spec.stem();
        self.env_bg(async move {
            let root = root.canonicalize()?;
            let session = attach_terrain_editor(&root).await?;
            let bridge = UnityBridge::new(&root, None);
            let scene = ActiveTerrainScene::parse(&check_destination(&bridge, &stem, None).await?)?;
            session.validate()?;
            Ok(scene)
        }, cx, move |app, result, _| {
            if app.terrain_draft_scope(reviewed)
                && matches!(&app.terrain.active_scene_review, ActiveSceneReview::Checking(current) if Arc::ptr_eq(current, &request))
            {
                app.terrain.active_scene_review = match result {
                    Ok(scene) => ActiveSceneReview::Ready(scene),
                    Err(error) => ActiveSceneReview::Failed(format!("{error:#}")),
                };
            }
        });
    }

    fn terrain_build(&mut self, reviewed: u64, active_scene: Option<ActiveTerrainScene>, cx: &mut Context<Self>) {
        if !self.terrain_draft_click(reviewed) || self.terrain.busy
            || self.terrain.dedicated_scene != active_scene.is_none()
            || !matches!(self.terrain.view, Some(Ok(_)))
        {
            return;
        }
        if let Some(expected) = &active_scene {
            if !matches!(&self.terrain.active_scene_review, ActiveSceneReview::Ready(current) if current == expected) {
                return;
            }
        }
        let Some(studio) = self.backend.studio() else { return };
        let root = studio.paths.root.clone();
        let mut build_owner = Owner::default();
        build_owner.bind(Some(&studio));
        if let Err(e) = self.terrain.spec.validate() {
            self.terrain.status = Some((false, format!("{e:#}")));
            return;
        }
        let spec = self.terrain.spec.clone();
        if !self.terrain.pending_builds.insert(root.clone()) {
            return;
        }
        self.terrain.status = None;
        self.terrain.active_scene_review = ActiveSceneReview::Idle;
        self.env_bg(build_in_unity(root.clone(), spec, active_scene), cx, move |app, r, _| {
            app.terrain.pending_builds.remove(&root);
            if !build_owner.owns(app.backend.studio().as_ref()) {
                return;
            }
            let same_draft = app.terrain_draft_scope(reviewed);
            match r {
                Ok(msg) => {
                    app.backend.log(Level::Info, "terrain", msg.clone());
                    if !same_draft || app.tab != super::Tab::Terrain {
                        let _ = app.backend.tx.try_send(StudioEvent::Toast { title: "Terrain built".into(), body: msg.clone() });
                    }
                    if same_draft {
                        app.terrain.status = Some((true, msg));
                    }
                }
                Err(e) => {
                    let message = format!("{e:#}");
                    app.backend.log(Level::Warn, "terrain", message.clone());
                    if same_draft {
                        app.terrain.status = Some((false, message));
                    }
                }
            }
        });
    }

    fn terrain_draft_scope(&self, reviewed: u64) -> bool {
        self.terrain.gen == reviewed && self.terrain.view_owner.owns(self.backend.studio().as_ref())
    }

    fn terrain_draft_click(&self, reviewed: u64) -> bool {
        self.tab == super::Tab::Terrain && (!self.editor_visible() || self.editor_unobstructed())
            && self.terrain_draft_scope(reviewed)
    }

    fn terrain_rename(&mut self, reviewed: u64, cx: &mut Context<Self>) {
        if !self.terrain_draft_click(reviewed) {
            return;
        }
        let name = self.terrain.name_input.read(cx).text.trim().to_string();
        if name.len() > 64 || !name.bytes().any(|b| b.is_ascii_alphanumeric())
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b' ' | b'_' | b'-'))
        {
            self.terrain.status = Some((false, "Use up to 64 letters, digits, spaces, hyphens or underscores.".into()));
            cx.notify();
        } else if self.terrain.spec.name != name {
            self.terrain.spec.name = name;
            self.terrain.status = None;
            if self.terrain.busy || !matches!(self.terrain.view, Some(Ok(_))) {
                self.terrain_regenerate(cx);
            } else {
                // Keep the current map and dock position. The name changes the
                // export path, so actions for the previous draft must still expire.
                self.terrain.gen += 1;
                self.terrain.active_scene_review = ActiveSceneReview::Idle;
                self.terrain.textures = TexturePicker::Idle;
                self.terrain.texture_preview = None;
                cx.notify();
            }
        }
    }

    fn terrain_search(&mut self, reviewed: u64, layer: usize, cx: &mut Context<Self>) {
        if !self.terrain_draft_click(reviewed)
            || matches!(self.terrain.textures, TexturePicker::Importing { .. })
        {
            return;
        }
        let Some(l) = self.terrain.spec.layers.get(layer) else { return };
        let query = l.name.to_ascii_lowercase();
        let cfg = self.backend.config().asset_library.clone();
        self.terrain.texture_request += 1;
        let request = self.terrain.texture_request;
        self.terrain.textures = TexturePicker::Searching { layer, request };
        self.terrain.texture_preview = None;
        self.env_bg(async move { tokio::task::spawn_blocking(move || search_textures(&cfg, &query)).await? }, cx, move |app, r, _| {
            if app.terrain_draft_scope(reviewed) {
                app.terrain.textures.finish_search(request, r.map_err(|e| format!("{e:#}")));
            }
        });
    }

    fn terrain_preview_texture(&mut self, reviewed: u64, search: u64, index: usize, cx: &mut Context<Self>) {
        if !self.terrain_draft_click(reviewed) || self.terrain.texture_preview.as_ref().is_some_and(|preview| preview.index == index) {
            return;
        }
        let TexturePicker::Results { request, hits: Ok(hits), .. } = &self.terrain.textures else { return };
        if *request != search {
            return;
        }
        let Some(hit) = hits.get(index).cloned() else { return };
        let cfg = self.backend.config().asset_library.clone();
        self.terrain.texture_request += 1;
        let request = self.terrain.texture_request;
        self.terrain.texture_preview = Some(TexturePreview { request, index, tiled: false, image: None });
        self.env_bg(async move {
            tokio::task::spawn_blocking(move || texture_preview::images(&cfg, &hit)).await?
        }, cx, move |app, result, _| {
            if !app.terrain_draft_scope(reviewed) {
                return;
            }
            if let Some(preview) = app.terrain.texture_preview.as_mut().filter(|preview| preview.request == request) {
                preview.image = Some(result.map(|images| images.map(to_render_image)).map_err(|_| {
                    "This texture preview could not be read. Check the source and try again.".into()
                }));
            }
        });
    }

    fn terrain_use_texture(&mut self, reviewed: u64, request: u64, index: usize, cx: &mut Context<Self>) {
        if !self.terrain_draft_click(reviewed) {
            return;
        }
        let Some(root) = self.terrain_root() else { return };
        let Some(hit) = self.terrain.textures.begin_import(request, index) else { return };
        let cfg = self.backend.config().asset_library.clone();
        self.terrain.texture_preview = None;
        self.terrain.status = None;
        self.env_bg(async move { tokio::task::spawn_blocking(move || fetch_texture(&cfg, &root, &hit)).await? }, cx, move |app, r, cx| {
            if !app.terrain_draft_scope(reviewed) {
                return;
            }
            let Some(layer) = app.terrain.textures.finish_import(request) else { return };
            match r {
                Ok((albedo, normal)) => {
                    let Some(l) = app.terrain.spec.layers.get_mut(layer) else { return };
                    l.texture = Some(albedo.clone());
                    l.normal = normal;
                    app.terrain.status = Some((true, format!("layer uses {albedo} (credited in Docs/CREDITS.md)")));
                    app.terrain_regenerate(cx);
                }
                Err(e) => app.terrain.status = Some((false, format!("{e:#}"))),
            }
        });
    }

    fn terrain_texture_card(&self, reviewed: u64, preview: &TexturePreview, source: Source, cx: &mut Context<Self>) -> Div {
        let request = preview.request;
        let caption = match source {
            Source::Local => "Local texture sample",
            Source::Polyhaven | Source::Ambientcg => "Provider thumbnail",
        };
        div().ml(px(24.)).p_2().rounded_md().bg(rgb(PANEL2)).flex().flex_col().gap_2()
            .child(div().flex().flex_wrap().items_center().gap_2()
                .child(div().text_xs().text_color(rgb(TEXT)).child(caption))
                .when(preview.image.as_ref().is_some_and(Result::is_ok), |row| {
                    row.children([("tr-peek-single", "Single", false), ("tr-peek-tiled", "2 × 2", true)].into_iter().map(|(id, label, tiled)| {
                        button(id, label, if preview.tiled == tiled { ACCENT } else { MUTED })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.terrain_draft_click(reviewed) {
                                    if let Some(active) = this.terrain.texture_preview.as_mut().filter(|active| active.request == request) {
                                        active.tiled = tiled;
                                        cx.notify();
                                    }
                                }
                            }))
                    }))
                })
                .child(button("tr-peek-close", "Close texture preview", MUTED)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.terrain_draft_click(reviewed) && this.terrain.texture_preview.as_ref().is_some_and(|active| active.request == request) {
                            this.terrain.texture_preview = None;
                            cx.notify();
                        }
                    }))))
            .child(match &preview.image {
                Some(Ok(images)) => div().child(img(images[usize::from(preview.tiled)].clone()).w(px(184.)).h(px(184.)).object_fit(ObjectFit::Contain)),
                Some(Err(message)) => div().text_xs().text_color(rgb(ERR)).child(message.clone()),
                None => div().text_xs().text_color(rgb(MUTED)).child("Loading texture preview…"),
            })
    }

    fn terrain_set_asset(&mut self, cx: &mut Context<Self>) {
        let path = self.terrain.asset_input.read(cx).text.trim().replace('\\', "/");
        let i = self.terrain.scatter_sel;
        let Some(rule) = self.terrain.spec.scatter.get_mut(i) else { return };
        if path.is_empty() {
            rule.prefab = None;
            rule.texture = None;
        } else if !path.starts_with("Assets/") || path.contains("..") {
            self.terrain.status = Some((false, "use an Assets/… path from your project".into()));
            return;
        } else if path.to_ascii_lowercase().ends_with(".prefab") || path.to_ascii_lowercase().ends_with(".fbx") {
            rule.prefab = Some(path);
            rule.texture = None;
        } else if rule.kind == ScatterKind::Detail {
            rule.texture = Some(path);
            rule.prefab = None;
        } else {
            self.terrain.status = Some((false, "trees and props need a .prefab (or model) path".into()));
            return;
        }
        self.terrain.status = None;
        self.terrain_regenerate(cx);
    }

    fn terrain_preview_controls(&self, scope: Option<&PreviewScope>, cx: &Context<Self>) -> Div {
        let generation = self.terrain.gen;
        let scope = scope.cloned();
        let selected = self.terrain.preview_with_overlays;
        div().flex().flex_wrap().items_center().gap_1().children([
            (true, "Roads and scatter"),
            (false, "Ground only"),
        ].map(|(overlays, label)| {
            let scope = scope.clone();
            button(("terrain-preview-layer", overlays as usize), label, if selected == overlays { ACCENT } else { MUTED })
                .on_click(cx.listener(move |app, _, window, cx| {
                    let current = scope.as_ref().map_or(
                        app.tab == super::Tab::Terrain && (!app.editor_visible() || app.editor_unobstructed()),
                        |scope| scope.current(app, window, cx),
                    );
                    if current && app.terrain.gen == generation && !app.terrain.busy
                        && app.terrain.view_owner.owns(app.backend.studio().as_ref())
                    {
                        app.terrain.preview_with_overlays = overlays;
                        cx.notify();
                    }
                }))
        }))
    }

    fn terrain_preview_image(&self, view: &TerrainView, height: f32) -> Div {
        let image = view.images.as_ref().map(|images| {
            images[usize::from(self.terrain.preview_with_overlays)].clone()
        });
        div().rounded_md().bg(rgb(BG)).w_full().min_w_0().h(px(height))
            .flex_none().flex().items_center().justify_center().overflow_hidden()
            .when_some(image, |d, image| {
                d.child(img(image).w(px(height)).h(px(height)).max_w_full().object_fit(ObjectFit::Contain))
            })
    }

    pub(in crate::app) fn terrain_dock_preview(&self, scope: &PreviewScope, cx: &Context<Self>) -> Div {
        let ui = &self.terrain;
        let body = div().flex().flex_col().gap_1().min_w_0().text_xs();
        let hint = "Open Terrain controls to generate a landscape preview.";
        if !ui.view_owner.owns(self.backend.studio().as_ref()) {
            return body.text_color(rgb(MUTED)).child(hint);
        }
        if ui.busy {
            return body.text_color(rgb(MUTED)).child("Generating preview…");
        }
        match &ui.view {
            Some(Ok(view)) => body
                .child(div().text_color(rgb(TEXT)).truncate().child(format!("{} · seed {}", ui.spec.name, ui.spec.seed)))
                .child(self.terrain_preview_controls(Some(scope), cx))
                .child(self.terrain_preview_image(view, 176.))
                .child(div().text_color(rgb(MUTED)).child(format!(
                    "{:.0} × {:.0} m · {:.0}% below water · preview at {}²",
                    ui.spec.size[0], ui.spec.size[2], view.stats.under_water_pct, view.preview_res
                ))),
            Some(Err(error)) => body.text_color(rgb(ERR)).child(error.clone()),
            None => body.text_color(rgb(MUTED)).child(hint),
        }
    }

    pub(super) fn terrain_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        let wide = self.nav.window_width >= 1200.;
        if !self.terrain.view_owner.owns(self.backend.studio().as_ref()) {
            let mut fresh = TerrainUi::new(cx);
            fresh.gen = self.terrain.gen;
            // An accepted build still owns its worktree until the result arrives.
            fresh.pending_builds = std::mem::take(&mut self.terrain.pending_builds);
            self.terrain = fresh;
            self.terrain_regenerate(cx);
        } else if self.terrain.view.is_none() && !self.terrain.busy {
            self.terrain_regenerate(cx);
        }
        let root = self.terrain_root();
        let ui = &self.terrain;
        let s = &ui.spec;
        let toggle = |id: SharedString, label: String, on: bool| button(id, label, if on { ACCENT } else { MUTED });

        // ---- start points
        let mut presets = div().flex().flex_wrap().gap_1().items_center().child(div().text_xs().text_color(rgb(MUTED)).child("Start from:"));
        for (id, title) in terrain::PRESETS {
            presets = presets.child(button(SharedString::from(format!("tr-p-{id}")), title, MUTED).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(p) = terrain::preset(id) {
                    this.terrain.spec = p;
                    this.terrain.scatter_sel = 0;
                    this.terrain_regenerate(cx);
                }
            })));
        }
        if let Some(r) = &root {
            for (name, path) in terrain::list_specs(r) {
                presets = presets.child(button(SharedString::from(format!("tr-f-{name}")), format!("📄 {name}"), ACCENT).on_click(cx.listener(move |this, _, _, cx| match TerrainSpec::load(&path) {
                    Ok(sp) => {
                        this.terrain.spec = sp;
                        this.terrain_regenerate(cx);
                    }
                    Err(e) => this.terrain.status = Some((false, format!("{e:#}"))),
                })));
            }
        }

        // ---- shape controls
        let mut kinds = div().flex().flex_wrap().gap_1();
        for k in NoiseKind::ALL {
            kinds = kinds.child(toggle(SharedString::from(format!("tr-k-{k:?}")), k.title().into(), s.noise.kind == k).on_click(cx.listener(move |this, _, _, cx| {
                this.terrain.spec.noise.kind = k;
                this.terrain_regenerate(cx);
            })));
        }
        kinds = kinds
            .child(toggle("tr-island".into(), if s.island.is_some() { "● Island".into() } else { "○ Island".into() }, s.island.is_some()).on_click(cx.listener(|this, _, _, cx| {
                this.terrain.spec.island = if this.terrain.spec.island.is_some() { None } else { Some(IslandSpec::default()) };
                if this.terrain.spec.island.is_some() && this.terrain.spec.water_level < 0.08 {
                    this.terrain.spec.water_level = 0.12;
                }
                this.terrain_regenerate(cx);
            })))
            .child(toggle("tr-terrace".into(), if s.plateaus.is_some() { "● Terraces".into() } else { "○ Terraces".into() }, s.plateaus.is_some()).on_click(cx.listener(|this, _, _, cx| {
                this.terrain.spec.plateaus = if this.terrain.spec.plateaus.is_some() { None } else { Some(PlateauSpec::default()) };
                this.terrain_regenerate(cx);
            })));
        let mut sizes = div().flex().flex_wrap().gap_1();
        for (i, (label, w, res)) in SIZES.iter().copied().enumerate() {
            let on = (s.size[0] - w).abs() < 0.5 && s.resolution == res;
            sizes = sizes.child(toggle(SharedString::from(format!("tr-sz-{i}")), label.into(), on).on_click(cx.listener(move |this, _, _, cx| {
                this.terrain.spec.size[0] = w;
                this.terrain.spec.size[2] = w;
                this.terrain.spec.resolution = res;
                this.terrain_regenerate(cx);
            })));
        }
        let seed_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(primary("tr-new", "New seed", OK).on_click(cx.listener(|this, _, _, cx| {
                let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(7);
                this.terrain.spec.seed = studio_core::levelgen::rng::Rng::new(this.terrain.spec.seed ^ t).next_u64() % 1_000_000;
                this.terrain_regenerate(cx);
            })))
            .child(button("tr-prev", "◀ seed", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.terrain.spec.seed = this.terrain.spec.seed.saturating_sub(1);
                this.terrain_regenerate(cx);
            })))
            .child(div().text_xs().text_color(rgb(TEXT)).child(format!("seed {}", s.seed)))
            .child(button("tr-next", "seed ▶", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.terrain.spec.seed = this.terrain.spec.seed.wrapping_add(1);
                this.terrain_regenerate(cx);
            })))
            .when(ui.busy, |d| d.child(div().text_xs().text_color(rgb(ACCENT)).child("generating…")));
        let mut sliders = div().flex().flex_col().gap_1();
        for (si, (label, get, set, lo, hi, step)) in SLIDERS.iter().copied().enumerate() {
            let v = get(s);
            let frac = fraction(v, lo, hi);
            let mut bar = div().flex().flex_1().h(px(12.)).gap(px(1.));
            for c in 0..CELLS {
                let lit = (c as f32 + 0.5) / CELLS as f32 <= frac + 1e-6;
                let target = cell_value(c, CELLS, lo, hi, step);
                bar = bar.child(div().id(SharedString::from(format!("tr-s{si}-{c}"))).flex_1().h_full().rounded_xs().bg(rgb(if lit { ACCENT } else { BORDER })).cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                    set(&mut this.terrain.spec, target);
                    this.terrain_regenerate(cx);
                })));
            }
            let shown = if step >= 1.0 { format!("{v:.0}") } else { format!("{v:.2}") };
            sliders = sliders.child(div().flex().items_center().gap_2().child(div().w(px(120.)).text_xs().text_color(rgb(TEXT)).child(label)).child(div().w(px(56.)).text_xs().text_color(rgb(ACCENT)).child(shown)).child(bar));
        }

        // ---- preview
        let body = match &ui.view {
            _ if ui.busy => div().text_xs().text_color(rgb(MUTED)).child("Generating preview…").into_any_element(),
            None => div().text_xs().text_color(rgb(MUTED)).child("No generated preview").into_any_element(),
            Some(Err(e)) => div().text_xs().text_color(rgb(ERR)).child(e.clone()).into_any_element(),
            Some(Ok(v)) => {
                let st = &v.stats;
                let mut legend = div().flex().flex_wrap().gap_1();
                for (l, (_, pct)) in s.layers.iter().zip(&st.layer_coverage) {
                    legend = legend.child(chip(format!("{} {pct:.0}%", l.name), hex_u32(&l.color)));
                }
                if ui.preview_with_overlays {
                    legend = legend.child(chip("trees", 0x1E4D22)).child(chip("props", 0xC9C2B8)).child(chip("road", 0xE8D8A8));
                }
                let mut notes = div().flex().flex_col().gap_0p5();
                for n in &v.notes {
                    let (c, icon) = match n.level {
                        NoteLevel::Error => (ERR, "✗"),
                        NoteLevel::Warn => (WARN, "⚠"),
                        NoteLevel::Info => (MUTED, "·"),
                    };
                    notes = notes.child(div().text_xs().text_color(rgb(c)).child(format!("{icon} {}", n.message)));
                }
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(self.terrain_preview_controls(None, cx))
                    .child(self.terrain_preview_image(v, 300.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .text_xs()
                            .text_color(rgb(TEXT))
                            .child(format!("{:.0} × {:.0} m, heights {:.0}–{:.0} m", s.size[0], s.size[2], st.min_m, st.max_m))
                            .child(format!("steepest {:.0}°, average slope {:.0}°", st.steepest_deg, st.mean_slope_deg))
                            .child(format!("under water {:.0}%", st.under_water_pct))
                            .children(v.counts.iter().map(|(n, k, c, capped)| div().child(format!("{n} ({k:?}): {c}{}", if *capped { " (capped)" } else { "" }))))
                            .child(div().text_color(rgb(MUTED)).child(format!("preview at {}² — the build uses {}²", v.preview_res, s.resolution))),
                    )
                    .child(legend)
                    .child(notes)
                    .into_any_element()
            }
        };

        // ---- layers
        let mut layers = div().flex().flex_col().gap_1();
        let texture_generation = ui.gen;
        for (i, l) in s.layers.iter().enumerate() {
            let tex = l.texture.clone().unwrap_or_else(|| "flat colour (no texture yet)".into());
            layers = layers.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(16.)).h(px(16.)).rounded_sm().bg(rgb(hex_u32(&l.color))))
                    .child(div().w(px(70.)).text_xs().text_color(rgb(TEXT)).child(l.name.clone()))
                    .child(div().flex_1().text_xs().text_color(rgb(if l.texture.is_some() { TEXT } else { MUTED })).truncate().child(tex))
                    .when(!matches!(ui.textures, TexturePicker::Importing { .. }), |row| row
                        .child(button(SharedString::from(format!("tr-find-{i}")), "Find CC0 texture", ACCENT)
                            .on_click(cx.listener(move |this, _, _, cx| this.terrain_search(texture_generation, i, cx))))),
            );
            match &ui.textures {
                TexturePicker::Searching { layer, .. } if *layer == i => {
                    layers = layers.child(div().text_xs().text_color(rgb(ACCENT)).child("Searching texture library…"));
                }
                TexturePicker::Importing { layer, .. } if *layer == i => {
                    layers = layers.child(div().text_xs().text_color(rgb(ACCENT)).child("Importing texture…"));
                }
                TexturePicker::Results { layer, request, hits } if *layer == i => {
                    let request = *request;
                    match hits {
                        Ok(hits) if hits.is_empty() => layers = layers.child(div().text_xs().text_color(rgb(MUTED)).child("no textures found — rename the layer (e.g. \"forest ground\") and search again")),
                        Ok(hits) => {
                            for (h, hit) in hits.iter().enumerate() {
                                layers = layers.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .pl(px(24.))
                                        .child(div().flex_1().text_xs().text_color(rgb(TEXT)).truncate().child(format!("{} — {:?} · {}", hit.name, hit.source, hit.license)))
                                        .child(button(SharedString::from(format!("tr-peek-{i}-{h}")), "Preview texture", ACCENT)
                                            .on_click(cx.listener(move |this, _, _, cx| this.terrain_preview_texture(texture_generation, request, h, cx))))
                                        .child(button(SharedString::from(format!("tr-use-{i}-{h}")), "Import and use", OK)
                                            .on_click(cx.listener(move |this, _, _, cx| this.terrain_use_texture(texture_generation, request, h, cx)))),
                                );
                                if let Some(preview) = ui.texture_preview.as_ref().filter(|preview| preview.index == h) {
                                    layers = layers.child(self.terrain_texture_card(texture_generation, preview, hit.source, cx));
                                }
                            }
                        }
                        Err(e) => layers = layers.child(div().text_xs().text_color(rgb(ERR)).child(e.clone())),
                    }
                }
                _ => {}
            }
        }

        // ---- scatter
        let mut rules = div().flex().flex_wrap().gap_1();
        for (i, r) in s.scatter.iter().enumerate() {
            let count = match &ui.view {
                Some(Ok(view)) if !ui.busy => view.counts.get(i).map(|entry| entry.2),
                _ => None,
            };
            let icon = match r.kind {
                ScatterKind::Tree => "🌲",
                ScatterKind::Prop => "🪨",
                ScatterKind::Detail => "🌾",
            };
            let label = if let Some(count) = count {
                format!("{icon} {} ({count})", r.name)
            } else {
                format!("{icon} {}", r.name)
            };
            rules = rules.child(toggle(SharedString::from(format!("tr-r-{i}")), label, ui.scatter_sel == i).on_click(cx.listener(move |this, _, _, cx| {
                this.terrain.scatter_sel = i;
                cx.notify();
            })));
        }
        let mut rule_detail = div().flex().flex_col().gap_1();
        if let Some(r) = s.scatter.get(ui.scatter_sel) {
            let adj = |id: &'static str, label: String, f: fn(&mut terrain::ScatterRule, f32), d: f32| {
                button(SharedString::from(id), label, MUTED).on_click(cx.listener(move |this, _, _, cx| {
                    let i = this.terrain.scatter_sel;
                    if let Some(r) = this.terrain.spec.scatter.get_mut(i) {
                        f(r, d);
                    }
                    this.terrain_regenerate(cx);
                }))
            };
            let mut row = div().flex().flex_wrap().items_center().gap_1();
            if r.kind != ScatterKind::Detail {
                row = row
                    .child(div().text_xs().text_color(rgb(TEXT)).child(format!("spacing {:.1} m", r.min_distance)))
                    .child(adj("tr-md-", "−".into(), |r, d| r.min_distance = (r.min_distance + d).clamp(0.5, 200.0), -1.0))
                    .child(adj("tr-md+", "+".into(), |r, d| r.min_distance = (r.min_distance + d).clamp(0.5, 200.0), 1.0));
            }
            row = row
                .child(div().text_xs().text_color(rgb(TEXT)).child(format!("density {:.0}%", r.density * 100.0)))
                .child(adj("tr-de-", "−".into(), |r, d| r.density = (r.density + d).clamp(0.0, 1.0), -0.1))
                .child(adj("tr-de+", "+".into(), |r, d| r.density = (r.density + d).clamp(0.0, 1.0), 0.1))
                .child(div().text_xs().text_color(rgb(TEXT)).child(format!("max slope {:.0}°", r.slope_max)))
                .child(adj("tr-sl-", "−".into(), |r, d| r.slope_max = (r.slope_max + d).clamp(0.0, 90.0), -5.0))
                .child(adj("tr-sl+", "+".into(), |r, d| r.slope_max = (r.slope_max + d).clamp(0.0, 90.0), 5.0));
            let asset = r.prefab.clone().or_else(|| r.texture.clone()).unwrap_or_else(|| "no prefab yet — positions only".into());
            rule_detail = rule_detail
                .child(row)
                .child(div().text_xs().text_color(rgb(if r.prefab.is_some() || r.texture.is_some() { TEXT } else { WARN })).child(format!("uses: {asset}")))
                .child(div().flex().gap_1().items_center().child(div().w(px(380.)).child(ui.asset_input.clone())).child(button("tr-set", "Set", ACCENT).on_click(cx.listener(|this, _, _, cx| this.terrain_set_asset(cx)))));
        }

        let building = root.as_ref().is_some_and(|root| ui.pending_builds.contains(root));
        let can_prepare = root.is_some() && !ui.busy && !building && matches!(&ui.view, Some(Ok(_)));
        let reviewed = ui.gen;
        let dedicated = ui.dedicated_scene;
        let stem = s.stem();
        let (destination, color, active_scene) = match (&ui.active_scene_review, dedicated) {
            (_, true) => (build_scene_path(&stem), TEXT, None),
            (ActiveSceneReview::Ready(scene), false) => (scene.path.clone(), TEXT, Some(scene.clone())),
            (ActiveSceneReview::Checking(_), false) => ("Checking the saved active Unity scene…".into(), MUTED, None),
            (ActiveSceneReview::Failed(err), false) => (err.clone(), ERR, None),
            (ActiveSceneReview::Idle, false) => ("Review the saved active Unity scene before building.".into(), MUTED, None),
        };
        let can_review = can_prepare && !dedicated && !matches!(ui.active_scene_review, ActiveSceneReview::Checking(_));
        let can_build = can_prepare && (dedicated || active_scene.is_some());
        let build_row = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .items_center()
            .child(toggle("tr-scene".into(), if dedicated { "● New scene".into() } else { "○ Active Unity scene".into() }, dedicated).on_click(cx.listener(move |this, _, _, cx| {
                if this.terrain_draft_click(reviewed) && this.terrain.dedicated_scene == dedicated {
                    this.terrain.dedicated_scene = !dedicated;
                    this.terrain.active_scene_review = ActiveSceneReview::Idle;
                    cx.notify();
                }
            })))
            .child(button("tr-save", "Save spec", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                this.terrain_save(reviewed);
                cx.notify();
            })))
            .when(can_review, |d| d.child(button("tr-review-active", "Review active scene", ACCENT).on_click(cx.listener(move |this, _, _, cx| this.terrain_review_active_scene(reviewed, cx)))))
            .when(can_build, |d| d.child(primary("tr-build", "⛰ Build in Unity", OK).on_click(cx.listener(move |this, _, _, cx| this.terrain_build(reviewed, active_scene.clone(), cx)))))
            .when(building, |d| d.child(div().text_xs().text_color(rgb(ACCENT)).child("building…")));

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Shape a landscape, check it in the preview, then build a real Unity Terrain with painted ground layers, trees, rocks and grass. Same seed, same terrain. Agents use the same generator via terrain_generate and terrain_build.",
            ))
            .child(crate::app::desk::pair(wide,
                sections.panel("Landscape")
                .child(presets)
                .child(section("SHAPE"))
                .child(kinds)
                .child(sizes)
                .child(seed_row)
                .child(sliders),
                sections.panel("Preview")
                .child(body)))
            .child(sections.panel("Ground materials")
                .child(layers))
            .child(sections.panel("Vegetation and props")
                .child(rules)
                .child(rule_detail))
            .child(sections.panel("Build in Unity")
                .child(div().flex().flex_wrap().items_center().gap_1()
                    .child(div().w(px(230.)).max_w_full().child(ui.name_input.clone()))
                    .child(button("tr-name", "Apply name", ACCENT).on_click(cx.listener(move |this, _, _, cx| this.terrain_rename(reviewed, cx)))))
                .child(div().text_xs().text_color(rgb(color)).child(destination))
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!("New assets in {}", build_asset_folder(&stem))))
                .child(build_row)
                .when_some(ui.status.clone(), |d, (ok, m)| d.child(div().text_xs().text_color(rgb(if ok { OK } else { ERR })).child(m))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_build_rejects_a_different_scene_path_handle_or_editor_epoch() {
        let reviewed = json!({
            "editorEpoch": "session",
            "activeScene": {"path": "Assets/Meadow.unity", "handle": "12"},
        });
        let scene = ActiveTerrainScene::parse(&reviewed).unwrap();
        assert!(scene.verify(&reviewed).is_ok());
        for (path, handle, epoch) in [
            ("Assets/Elsewhere.unity", "12", "session"),
            ("Assets/Meadow.unity", "13", "session"),
            ("Assets/Meadow.unity", "12", "reconnected"),
        ] {
            assert!(scene.verify(&json!({
                "editorEpoch": epoch, "activeScene": {"path": path, "handle": handle},
            })).is_err());
        }
        assert!(scene.verify(&json!({"editorEpoch": "session", "activeScene": null})).is_err());
    }

    #[test]
    fn new_build_rejects_existing_scene_and_assets_before_export() {
        let root = tempfile::tempdir().unwrap();
        let scene = build_scene_path("Meadow");
        let assets = build_asset_folder("Meadow");
        require_new_destination(root.path(), "Meadow", Some(&scene)).unwrap();
        let existing_scene = root.path().join(&scene);
        std::fs::create_dir_all(existing_scene.parent().unwrap()).unwrap();
        std::fs::write(&existing_scene, b"existing scene").unwrap();
        assert!(require_new_destination(root.path(), "Meadow", Some(&scene)).is_err());
        assert_eq!(std::fs::read(&existing_scene).unwrap(), b"existing scene");
        require_new_destination(root.path(), "Meadow", None).unwrap();
        let orphan_meta = root.path().join(format!("{assets}.meta"));
        std::fs::create_dir_all(orphan_meta.parent().unwrap()).unwrap();
        std::fs::write(&orphan_meta, b"existing GUID").unwrap();
        assert!(require_new_destination(root.path(), "Meadow", None).is_err());
        assert_eq!(std::fs::read(orphan_meta).unwrap(), b"existing GUID");
        require_new_destination(root.path(), "MeadowV2", Some(&build_scene_path("MeadowV2"))).unwrap();
        assert!(!root.path().join("Design").exists());
    }

    #[test]
    fn texture_picker_ignores_superseded_searches_and_consumes_each_pick_once() {
        let mut picker = TexturePicker::Searching { layer: 1, request: 2 };
        picker.finish_search(1, Err("old failure".into()));
        assert!(matches!(picker, TexturePicker::Searching { layer: 1, request: 2 }));
        let hit = LibraryHit {
            source: Source::Local,
            id: "grass".into(),
            name: "Grass".into(),
            asset_type: AssetType::Texture,
            tags: vec![],
            authors: vec![],
            license: "CC0".into(),
            url: "grass.png".into(),
            thumbnail: None,
            score: 1.0,
            details: json!(null),
        };
        picker.finish_search(2, Ok(vec![hit]));
        assert!(picker.begin_import(1, 0).is_none());
        assert!(picker.begin_import(2, 1).is_none());
        assert_eq!(picker.begin_import(2, 0).unwrap().id, "grass");
        assert!(picker.begin_import(2, 0).is_none());
        assert_eq!(picker.finish_import(1), None);
        assert_eq!(picker.finish_import(2), Some(1));
        assert_eq!(picker.finish_import(2), None);
        picker.finish_search(2, Ok(vec![]));
        assert!(matches!(picker, TexturePicker::Idle));
    }

    #[test]
    fn sliders_round_trip_and_preview_spec() {
        let mut s = TerrainSpec::default();
        for (label, get, set, lo, hi, step) in SLIDERS {
            set(&mut s, *hi);
            assert!((get(&s) - hi).abs() <= step.max(1.0), "{label}");
            set(&mut s, *lo);
            assert!((get(&s) - lo).abs() <= step.max(1.0), "{label}");
        }
        s.validate().unwrap();
        s.resolution = 1025;
        assert_eq!(preview_spec(&s).resolution, PREVIEW_RES);
        s.resolution = 129;
        assert_eq!(preview_spec(&s).resolution, 129);
    }

    #[test]
    fn preview_renders_off_thread_data() {
        let mut s = terrain::preset("island").unwrap();
        s.resolution = 129;
        let (v, [ground, overlays]) = render_view(s).unwrap();
        assert!(ground.width() > 0 && ground.height() > 0);
        assert_eq!(ground.dimensions(), overlays.dimensions());
        assert_eq!(v.preview_res, 129);
        assert_eq!(v.counts.len(), 3);
    }

    #[test]
    fn credits_are_appended() {
        let tmp = tempfile::tempdir().unwrap();
        let c = library::Credit { name: "Forest Ground".into(), source: Source::Ambientcg, source_id: "Ground037".into(), url: "https://ambientcg.com/a/Ground037".into(), authors: vec!["ambientCG".into()], license: "CC0".into(), license_url: None };
        append_credit(tmp.path(), &c, "Assets/_Project/Terrain/Textures/Ground037/Ground037.jpg").unwrap();
        append_credit(tmp.path(), &c, "x").unwrap();
        let text = std::fs::read_to_string(tmp.path().join("Docs/CREDITS.md")).unwrap();
        assert!(text.starts_with("# Credits"));
        assert_eq!(text.lines().filter(|l| l.starts_with("- Forest Ground")).count(), 2);
        assert!(text.contains("<https://ambientcg.com/a/Ground037> by ambientCG — CC0 — terrain layer texture"));
        assert_eq!(rel(tmp.path(), &tmp.path().join("Assets/a.png")), "Assets/a.png");
    }
}
