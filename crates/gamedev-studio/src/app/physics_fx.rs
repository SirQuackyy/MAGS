//! Physics FX tab: ragdolls (scripted Ragdoll wizard on a Humanoid character), cloth & hair
//! (Unity Cloth presets with a pinned-to-free max-distance gradient and bone colliders), and
//! destruction (fracture a model with Blender via a 3D Modeling task, then build the
//! intact + fractured prefab pair). Agents use `ragdoll_build`, `cloth_setup`, `fracture_mesh`
//! and `destructible_build`.

mod geometry;

use super::{workspace::draft_owner::{Owner, ProjectAction}, StudioApp};
use crate::widgets::{button, primary, theme::*, TextInput};
use anyhow::{bail, Context as _, Result};
use gpui::{div, prelude::*, px, rgb, Context, Entity, SharedString};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::{collections::HashMap, path::{Path, PathBuf}};
use std::time::Duration;
use studio_core::{engine::Studio, events::Level};
use studio_core::physics_fx::{self, ClothPreset, DestructibleOptions, FractureMethod, RagdollOptions, DENSITIES};
use studio_core::unity::{CallOptions, UnityBridge};

pub struct PhysicsFxUi {
    owner: Owner<Studio>,
    pub ragdoll_target: Entity<TextInput>,
    pub ragdoll_mass: f32,
    pub extremities: bool,
    pub cloth_target: Entity<TextInput>,
    pub cloth_preset: ClothPreset,
    pub cloth_max: f32,
    pub model: Entity<TextInput>,
    pub fractured: Entity<TextInput>,
    pub chunks: u32,
    pub method: FractureMethod,
    pub material: usize,
    pending: HashMap<PathBuf, &'static str>,
    status: Option<(bool, String)>,
    destruction_preview: Option<DestructionPreview>,
    selected_chunk: usize,
    geometry: Option<geometry::Comparison>,
    geometry_angle: usize,
}

#[derive(Clone, PartialEq)]
struct DestructionPreview {
    intact: String,
    fractured: String,
    material: &'static str,
    chunks: Vec<physics_fx::ChunkInfo>,
    args: Value,
}

impl DestructionPreview {
    fn load(root: &Path, intact: &str, fractured: &str, material: &'static str) -> Result<Self> {
        let intact = physics_asset(root, intact)?;
        let fractured = physics_asset(root, fractured)?;
        if fractured == intact || !fractured.to_ascii_lowercase().ends_with(".fbx") {
            bail!("Choose a separate fractured FBX.");
        }
        let (chunks, chunk_hash) = read_sidecar(root, &fractured)?;
        let inputs = json!({
            "intact": reviewed_file(root, &intact, 64 << 20, false)?.map(|(_, hash)| hash),
            "fractured": reviewed_file(root, &fractured, 64 << 20, false)?.map(|(_, hash)| hash),
            "intactMeta": reviewed_file(root, &format!("{intact}.meta"), 1 << 20, true)?.map(|(_, hash)| hash),
            "fracturedMeta": reviewed_file(root, &format!("{fractured}.meta"), 1 << 20, true)?.map(|(_, hash)| hash),
            "chunks": chunk_hash,
        });
        let options = DestructibleOptions { material: material.into(), ..Default::default() };
        let mut args = options.bridge_args(&physics_fx::asset_stem(&intact), &intact, &fractured, &chunks)?;
        if chunks.is_empty() {
            // Unity can sum the actual imported chunk masses when metadata is absent.
            if let Some(fields) = args.as_object_mut() {
                fields.remove("intactMass");
            }
        }
        args["reviewedInputs"] = inputs;
        Ok(Self { intact, fractured, material, chunks, args })
    }
    fn matches_draft(&self, ui: &PhysicsFxUi, cx: &Context<StudioApp>) -> bool {
        self.intact == ui.model.read(cx).text.trim().replace('\\', "/")
            && self.fractured == ui.fractured.read(cx).text.trim().replace('\\', "/")
            && self.material == DENSITIES[ui.material].0
    }

}

impl PhysicsFxUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        Self {
            owner: Owner::default(),
            ragdoll_target: cx.new(|cx| TextInput::new(cx, "Character in the open scene (Humanoid), e.g. Enemies/Grunt", false)),
            ragdoll_mass: 70.0,
            extremities: false,
            cloth_target: cx.new(|cx| TextInput::new(cx, "Object with the skinned cape / flag / skirt / hair mesh", false)),
            cloth_preset: ClothPreset::Cape,
            cloth_max: physics_fx::cloth_plan(ClothPreset::Cape).max_distance,
            model: cx.new(|cx| TextInput::new(cx, "Intact model, e.g. Assets/_Project/Art/Props/Crate.fbx", false)),
            fractured: cx.new(|cx| TextInput::new(cx, "Fractured FBX once accepted, e.g. Assets/_Project/Art/Props/Crate_Fractured.fbx", false)),
            chunks: 16,
            method: FractureMethod::Auto,
            material: 0,
            pending: HashMap::new(),
            status: None,
            destruction_preview: None,
            selected_chunk: 0,
            geometry: None,
            geometry_angle: 0,
        }
    }
}

fn opts(secs: u64) -> CallOptions {
    CallOptions { timeout: Duration::from_secs(secs), role: "studio".into(), allow_batch: false }
}

/// Swing distance in meters from the pinned edge to the free edge.
pub fn cloth_curve(preset: ClothPreset, max_distance: f32, bars: usize) -> Vec<f32> {
    let mut p = physics_fx::cloth_plan(preset);
    p.max_distance = max_distance;
    let intervals = bars.saturating_sub(1).max(1) as f32;
    (0..bars).map(|i| p.coefficient(i as f32 / intervals)).collect()
}

async fn bridge_call(root: PathBuf, editor: Option<PathBuf>, command: &'static str, args: Value) -> Result<Value> {
    let bridge = UnityBridge::new(&root, editor);
    if !bridge.is_online() {
        bail!("Unity is not connected — open the project in the Editor first");
    }
    bridge.call(command, args, &opts(180)).await?.into_result()
}

fn physics_asset(root: &Path, input: &str) -> Result<String> {
    let path = input.trim().replace('\\', "/");
    let valid = path.strip_prefix("Assets/").is_some_and(|rest| {
        rest.split('/').all(|part| !matches!(part, "" | "." | "..") && !part.contains(':'))
    });
    if !valid {
        bail!("Choose an existing asset under Assets/.");
    }
    let assets = root.join("Assets").canonicalize().context("Open the Unity project first")?;
    let file = root.join(&path).canonicalize().with_context(|| format!("Asset is missing: {path}"))?;
    if !file.is_file() || !file.starts_with(&assets) {
        bail!("Choose a file inside this project's Assets folder.");
    }
    Ok(path)
}

// Review through ordinary project files. Keep the byte limits aligned with the
// attached Editor check so large or linked files do not get partial review.
fn reviewed_file(root: &Path, rel: &str, limit: u64, optional: bool) -> Result<Option<(Vec<u8>, String)>> {
    let (path, _) = studio_core::guard::resolve_in_root(root, rel)?;
    let mut cursor = studio_core::guard::dunce_canonical(root);
    for part in Path::new(rel).components() {
        cursor.push(part);
        match cursor.symlink_metadata() {
            Ok(info) if info.file_type().is_symlink() => bail!("Linked review input: {rel}"),
            Ok(_) => {}
            Err(e) if optional && e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).with_context(|| format!("Open review input {rel}")),
        }
    }
    if !path.is_file() || studio_core::guard::dunce_canonical(&path) != path {
        bail!("Choose a regular local review input: {rel}");
    }
    let mut body = Vec::new();
    std::fs::File::open(&path)?.take(limit + 1).read_to_end(&mut body)?;
    if body.len() as u64 > limit {
        bail!("Review input exceeds {} MiB: {rel}", limit >> 20);
    }
    if body.starts_with(b"version https://git-lfs.github.com/spec/v1") {
        bail!("Download the Git LFS asset before reviewing: {rel}");
    }
    let hash = Sha256::digest(&body).iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(Some((body, hash)))
}

fn read_sidecar(root: &Path, fractured: &str) -> Result<(Vec<physics_fx::ChunkInfo>, Option<String>)> {
    let path = Path::new(fractured).with_extension("chunks.json");
    let path = path.to_str().context("Use a UTF-8 asset path")?.replace('\\', "/");
    let Some((raw, hash)) = reviewed_file(root, &path, 1 << 20, true)? else {
        return Ok((vec![], None));
    };
    let body: Value = serde_json::from_slice(&raw).context("Read fracture metadata")?;
    let chunks: Vec<physics_fx::ChunkInfo> =
        serde_json::from_value(body["chunks"].clone()).context("Invalid fracture chunk list")?;
    let mut names = std::collections::HashSet::new();
    if chunks.len() > 128 || chunks.iter().any(|chunk| {
        !chunk.volume.is_finite() || chunk.volume < 0.0 || chunk.name.trim().is_empty()
            || !names.insert(&chunk.name) || chunk.center.iter().any(|axis| !axis.is_finite())
    }) {
        bail!("Fracture metadata needs at most 128 uniquely named chunks with finite geometry.");
    }
    Ok((chunks, Some(hash)))
}

impl StudioApp {
    fn physfx_run(
        &mut self,
        project: ProjectAction,
        label: &'static str,
        command: &'static str,
        args: Value,
        cx: &mut Context<Self>,
    ) {
        let Some(studio) = project.resolve(self) else { return };
        let root = studio.paths.root.clone();
        let editor = self.backend.config().unity.editor_path.clone();
        self.physfx_start(project, label, async move {
            let v = bridge_call(root, editor, command, args).await?;
            Ok(match command {
                "ragdoll_build" => format!("Ragdoll built with {} bodies. Missing bones: {}", v["bodies"].as_array().map_or(0, Vec::len), v["skipped"]),
                "cloth_setup" => format!("Cloth set up on {} with {} vertices, {} pinned", v["renderer"].as_str().unwrap_or("mesh"), v["vertices"], v["pinned"]),
                _ => format!("Built {} and {} with {} chunks", v["intact"].as_str().unwrap_or("intact prefab"), v["fractured"].as_str().unwrap_or("fractured prefab"), v["chunks"]),
            })
        }, cx);
    }

    fn physfx_start(
        &mut self,
        project: ProjectAction,
        label: &'static str,
        action: impl std::future::Future<Output = Result<String>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(studio) = project.resolve(self) else { return };
        let root = studio.paths.root.clone();
        if self.physfx.pending.contains_key(&root) {
            return;
        }
        self.physfx.pending.insert(root.clone(), label);
        self.physfx.status = None;
        self.env_bg(action, cx, move |app, result, _| {
            app.physfx.pending.remove(&root);
            let (ok, message) = match result {
                Ok(message) => (true, message),
                Err(error) => (false, format!("{error:#}")),
            };
            if project.resolve(app).is_some() && app.physfx.owner.owns(Some(&studio)) {
                app.backend.log(if ok { Level::Info } else { Level::Warn }, "physics-fx", message.clone());
                app.physfx.status = Some((ok, message));
            }
        });
        cx.notify();
    }

    fn physfx_ragdoll(&mut self, project: ProjectAction, cx: &mut Context<Self>) {
        let Some(studio) = project.resolve(self) else { return };
        if self.physfx.pending.contains_key(&studio.paths.root) { return; }
        let target = self.physfx.ragdoll_target.read(cx).text.trim().to_string();
        if target.is_empty() {
            self.physfx.status = Some((false, "type the character to ragdoll".into()));
            return;
        }
        let plan = match physics_fx::ragdoll_plan(&RagdollOptions { total_mass: self.physfx.ragdoll_mass, extremities: self.physfx.extremities, continuous_collision: true }) {
            Ok(p) => p,
            Err(e) => {
                self.physfx.status = Some((false, format!("{e:#}")));
                return;
            }
        };
        let mut args = plan.bridge_args(&target, None);
        args["save"] = json!(true);
        self.physfx_run(project, "Building ragdoll…", "ragdoll_build", args, cx);
    }

    fn physfx_cloth(&mut self, project: ProjectAction, cx: &mut Context<Self>) {
        let Some(studio) = project.resolve(self) else { return };
        if self.physfx.pending.contains_key(&studio.paths.root) { return; }
        let target = self.physfx.cloth_target.read(cx).text.trim().to_string();
        if target.is_empty() {
            self.physfx.status = Some((false, "type the object with the skinned cloth mesh".into()));
            return;
        }
        let mut plan = physics_fx::cloth_plan(self.physfx.cloth_preset);
        plan.max_distance = self.physfx.cloth_max;
        let mut args = plan.bridge_args(&target, None);
        args["save"] = json!(true);
        self.physfx_run(project, "Setting up cloth…", "cloth_setup", args, cx);
    }

    fn physfx_fracture(&mut self, project: ProjectAction, cx: &mut Context<Self>) {
        let Some(studio) = project.resolve(self) else { return };
        if self.physfx.pending.contains_key(&studio.paths.root) { return; }
        let model = match physics_asset(&studio.paths.root, &self.physfx.model.read(cx).text) {
            Ok(path) => path,
            Err(e) => {
                self.physfx.status = Some((false, format!("{e:#}")));
                cx.notify();
                return;
            }
        };
        let material = DENSITIES[self.physfx.material].0;
        let (prompt, bp) = physics_fx::fracture_task(&model, self.physfx.chunks, self.physfx.method, 1, material);
        self.physfx_start(project, "Starting fracture task…", async move {
            let id = studio.start_quick_task(bp, &prompt, Some("physics-fx:fracture".into()))?;
            Ok(format!("Fracture task {id} started for {model}. Review the generated FBX in Asset Review."))
        }, cx);
    }

    fn physfx_preview_destruction(&mut self, project: ProjectAction, cx: &mut Context<Self>) {
        let Some(studio) = project.resolve(self) else { return };
        let root = studio.paths.root.clone();
        if self.physfx.pending.contains_key(&root) { return; }
        let intact = self.physfx.model.read(cx).text.clone();
        let fractured = self.physfx.fractured.read(cx).text.clone();
        let material = DENSITIES[self.physfx.material].0;
        self.physfx.status = None;
        self.physfx.destruction_preview = None;
        self.physfx.selected_chunk = 0;
        self.physfx.geometry = None;
        self.physfx.geometry_angle = 0;
        self.physfx.pending.insert(root.clone(), "Reading prefab plan…");
        let work_root = root.clone();
        self.env_bg(async move {
            tokio::task::spawn_blocking(move || {
                DestructionPreview::load(&work_root, &intact, &fractured, material)
            }).await?
        }, cx, move |app, result, _| {
            app.physfx.pending.remove(&root);
            if project.resolve(app).is_none() || !app.physfx.owner.owns(Some(&studio)) {
                return;
            }
            match result {
                Ok(preview) => app.physfx.destruction_preview = Some(preview),
                Err(error) => app.physfx.status = Some((false, format!("{error:#}"))),
            }
        });
    }

    fn physfx_compare_geometry(&mut self, project: ProjectAction, cx: &mut Context<Self>) {
        let Some(studio) = project.resolve(self) else { return };
        let root = studio.paths.root.clone();
        if self.physfx.pending.contains_key(&root) {
            return;
        }
        let Some(plan) = self.physfx.destruction_preview.as_ref()
            .filter(|plan| plan.matches_draft(&self.physfx, cx)).cloned() else { return };
        let work_root = root.clone();
        let expected = plan.clone();
        self.physfx.status = None;
        self.physfx.geometry = None;
        self.physfx.geometry_angle = 0;
        self.physfx.pending.insert(root.clone(), "Rendering model comparison…");
        self.env_bg(async move {
            tokio::task::spawn_blocking(move || geometry::Comparison::load(&work_root, &plan)).await?
        }, cx, move |app, result, cx| {
            app.physfx.pending.remove(&root);
            if project.resolve(app).is_none() || !app.physfx.owner.owns(Some(&studio)) {
                return;
            }
            if !app.physfx.destruction_preview.as_ref()
                .is_some_and(|current| current == &expected && current.matches_draft(&app.physfx, cx))
            {
                return;
            }
            match result {
                Ok(comparison) => app.physfx.geometry = Some(comparison),
                Err(error) => app.physfx.status = Some((false, format!("{error:#}"))),
            }
        });
    }

    fn physfx_destructible(&mut self, project: ProjectAction, cx: &mut Context<Self>) {
        let Some(studio) = project.resolve(self) else { return };
        if self.physfx.pending.contains_key(&studio.paths.root) { return; }
        let Some(preview) = self.physfx.destruction_preview.take() else { return };
        self.physfx.geometry = None;
        if !preview.matches_draft(&self.physfx, cx) {
            self.physfx.status = Some((false, "Inputs changed. Preview the prefab plan before building.".into()));
            return;
        }
        let root = studio.paths.root.clone();
        let work_root = root.clone();
        let editor = self.backend.config().unity.editor_path.clone();
        self.physfx_start(project, "Verifying and building prefabs…", async move {
            let args = tokio::task::spawn_blocking(move || {
                let current = DestructionPreview::load(
                    &work_root, &preview.intact, &preview.fractured, preview.material,
                )?;
                if current != preview {
                    bail!("Reviewed files changed. Preview the prefab plan again.");
                }
                Ok(current.args)
            }).await??;
            let v = bridge_call(root, editor, "destructible_build_reviewed", args).await?;
            Ok(format!(
                "Built {} and {} with {} chunks",
                v["intact"].as_str().unwrap_or("intact prefab"),
                v["fractured"].as_str().unwrap_or("fractured prefab"), v["chunks"],
            ))
        }, cx);
    }

    pub(super) fn physics_fx_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        let wide_legacy = !crate::app::editor::enabled() && self.nav.window_width >= 1200.;
        let active = self.backend.studio();
        if !self.physfx.owner.owns(active.as_ref()) {
            let pending = std::mem::take(&mut self.physfx.pending);
            self.physfx = PhysicsFxUi::new(cx);
            self.physfx.owner.bind(active.as_ref());
            self.physfx.pending = pending;
        }
        let ui = &self.physfx;
        let busy = active.as_ref().and_then(|studio| ui.pending.get(&studio.paths.root).copied());
        let target = active.as_ref().filter(|_| busy.is_none()).map(|studio| ProjectAction::capture(self, studio));
        let run_button = |id: &'static str, title: &'static str, color: u32, run: fn(&mut Self, ProjectAction, &mut Context<Self>)| {
            match target.clone() {
                Some(project) => primary(id, title, color).on_click(cx.listener(move |app, _, _, cx| {
                    run(app, project.clone(), cx);
                    cx.notify();
                })),
                None => div().id(id).px_3().py_2().rounded_md().bg(rgb(PANEL2)).text_xs().text_color(rgb(MUTED)).child(title),
            }
        };
        let build_ragdoll = run_button("pf-rag", "Build ragdoll", OK, Self::physfx_ragdoll);
        let setup_cloth = run_button("pf-cloth", "Set up cloth", OK, Self::physfx_cloth);
        let fracture = run_button("pf-frac", "Start Blender fracture", ACCENT, Self::physfx_fracture);
        let plan = run_button("pf-dest-plan", "Preview prefab plan", ACCENT, Self::physfx_preview_destruction);
        let compare = run_button("pf-geometry", "Compare models", ACCENT, Self::physfx_compare_geometry);
        let destructible = run_button("pf-dest", "Build destructible prefabs", OK, Self::physfx_destructible);
        let toggle = |id: SharedString, label: String, on: bool| button(id, label, if on { ACCENT } else { MUTED });

        // ---- ragdoll
        let masses = physics_fx::ragdoll_plan(&RagdollOptions { total_mass: ui.ragdoll_mass, extremities: ui.extremities, continuous_collision: true }).map(|p| p.masses()).unwrap_or_default();
        let ragdoll = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(ui.ragdoll_target.clone()).child(build_ragdoll)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().w(px(90.)).text_xs().text_color(rgb(TEXT)).child("Total mass"))
                    .child(button("pf-m-dec", "−10", MUTED).on_click(cx.listener(|this, _, _, _| this.physfx.ragdoll_mass = (this.physfx.ragdoll_mass - 10.0).max(10.0))))
                    .child(div().w(px(60.)).text_xs().text_color(rgb(ACCENT)).child(format!("{:.0} kg", ui.ragdoll_mass)))
                    .child(button("pf-m-inc", "+10", MUTED).on_click(cx.listener(|this, _, _, _| this.physfx.ragdoll_mass = (this.physfx.ragdoll_mass + 10.0).min(500.0))))
                    .child(toggle("pf-ext".into(), if ui.extremities { "● Hands & feet".into() } else { "○ Hands & feet".into() }, ui.extremities).on_click(cx.listener(|this, _, _, _| this.physfx.extremities = !this.physfx.extremities))),
            )
            .child(div().flex().flex_wrap().gap_1().children(masses.into_iter().map(|(b, m)| div().text_xs().text_color(rgb(MUTED)).child(format!("{b} {m:.1} kg ·")))));

        // ---- cloth
        let mut presets = div().flex().flex_wrap().gap_1();
        for p in ClothPreset::ALL {
            presets = presets.child(toggle(SharedString::from(format!("pf-cp-{p:?}")), p.title().into(), ui.cloth_preset == p).on_click(cx.listener(move |this, _, _, _| {
                this.physfx.cloth_preset = p;
                this.physfx.cloth_max = physics_fx::cloth_plan(p).max_distance;
            })));
        }
        let scale = [0.25f32, 0.5, 1.0, 2.0, 5.0].into_iter().find(|max| ui.cloth_max <= *max).unwrap_or(5.0);
        let mut curve = div().flex().items_end().gap(px(2.)).h(px(58.)).px_1().bg(rgb(BG));
        for v in cloth_curve(ui.cloth_preset, ui.cloth_max, 24) {
            curve = curve.child(div().flex_1().min_w_0().h(px((v / scale * 54.0).max(1.0))).rounded_xs().bg(rgb(if v <= 0.0 { MUTED } else { ACCENT })));
        }
        let anchor_text = match physics_fx::cloth_plan(ui.cloth_preset).anchor {
            physics_fx::ClothAnchor::Top => "pinned at the top → swings most at the bottom edge",
            physics_fx::ClothAnchor::MinX => "pinned at the pole edge → swings most at the far edge",
        };
        let cloth = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(ui.cloth_target.clone()).child(setup_cloth)
            .child(presets)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().w(px(90.)).text_xs().text_color(rgb(TEXT)).child("Swing range"))
                    .child(button("pf-c-dec", "−", MUTED).on_click(cx.listener(|this, _, _, _| this.physfx.cloth_max = (this.physfx.cloth_max - 0.05).max(0.01))))
                    .child(div().w(px(60.)).text_xs().text_color(rgb(ACCENT)).child(format!("{:.2} m", ui.cloth_max)))
                    .child(button("pf-c-inc", "+", MUTED).on_click(cx.listener(|this, _, _, _| this.physfx.cloth_max = (this.physfx.cloth_max + 0.05).min(5.0))))
            )
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!("Swing preview · 0–{scale} m")))
            .child(curve)
            .child(div().text_xs().text_color(rgb(MUTED)).child(anchor_text));

        // ---- destruction
        let mut methods = div().flex().flex_wrap().gap_1();
        for (m, label) in [(FractureMethod::Auto, "Auto"), (FractureMethod::CellFracture, "Cell Fracture"), (FractureMethod::Bisect, "Voronoi bisect")] {
            methods = methods.child(toggle(SharedString::from(format!("pf-fm-{m:?}")), label.into(), ui.method == m).on_click(cx.listener(move |this, _, _, _| this.physfx.method = m)));
        }
        let mut mats = div().flex().flex_wrap().gap_1();
        for (i, (name, dens)) in DENSITIES.iter().enumerate() {
            mats = mats.child(toggle(SharedString::from(format!("pf-mat-{i}")), format!("{name} ({dens:.0} kg/m³)"), ui.material == i).on_click(cx.listener(move |this, _, _, _| this.physfx.material = i)));
        }
        let preview = ui.destruction_preview.as_ref().filter(|preview| preview.matches_draft(ui, cx));
        let chunk_control = |cx: &mut Context<Self>, index: usize, title: &'static str, enabled| {
            let control = button(SharedString::from(format!("pf-chunk-{title}")), title, if enabled { ACCENT } else { MUTED });
            if enabled {
                control.on_click(cx.listener(move |app, _, _, cx| {
                    app.physfx.selected_chunk = index;
                    cx.notify();
                }))
            } else {
                control
            }
        };
        let chunk_detail = preview.and_then(|preview| {
            let index = ui.selected_chunk;
            let chunk = preview.chunks.get(index)?;
            let count = preview.chunks.len();
            let mass = &preview.args["chunkMasses"][index]["mass"];
            let [x, y, z] = chunk.center;
            Some(div().p_2().bg(rgb(BG)).rounded_md().flex().flex_col().gap_1()
                .child(div().flex().flex_wrap().gap_1().items_center()
                    .child(chunk_control(cx, index.saturating_sub(1), "Previous chunk", index > 0))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(format!("{} of {count}", index + 1)))
                    .child(chunk_control(cx, index + 1, "Next chunk", index + 1 < count)))
                .child(div().text_xs().text_color(rgb(TEXT)).child(chunk.name.clone()))
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                    "{mass} kg · {:.5} m³ · {} triangles", chunk.volume, chunk.triangles,
                )))
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!("Center {x:.3}, {y:.3}, {z:.3}"))))
        });
        let model_comparison = preview.and_then(|_| ui.geometry.as_ref()).map(|comparison| {
            let angle = ui.geometry_angle;
            let orbit = |cx: &mut Context<Self>, id, label, next| {
                button(id, label, ACCENT).on_click(cx.listener(move |app, _, _, cx| {
                    if app.physfx.geometry.is_some() {
                        app.physfx.geometry_angle = next;
                        cx.notify();
                    }
                }))
            };
            let tile = |title, image: std::sync::Arc<gpui::RenderImage>| {
                div().flex_1().min_w_0().flex().flex_col().gap_1()
                    .child(div().text_xs().text_color(rgb(TEXT)).child(title))
                    .child(gpui::img(image).w_full().h(px(128.)).object_fit(gpui::ObjectFit::Contain))
            };
            div().p_2().rounded_md().bg(rgb(BG)).flex().flex_col().gap_1()
                .child(div().flex().flex_wrap().items_center().gap_1()
                    .child(orbit(cx, "pf-orbit-prev", "Orbit left", (angle + geometry::ANGLES.len() - 1) % geometry::ANGLES.len()))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(format!("{}°", geometry::ANGLES[angle])))
                    .child(orbit(cx, "pf-orbit-next", "Orbit right", (angle + 1) % geometry::ANGLES.len())))
                .child(div().text_xs().text_color(rgb(MUTED)).child("Model geometry · Matched camera · Fractured wireframe"))
                .child(div().flex().gap_2()
                    .child(tile("Intact", comparison.intact[angle].clone()))
                    .child(tile("Fractured", comparison.fractured[angle].clone())))
        });
        let destruction = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(ui.model.clone())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().w(px(90.)).text_xs().text_color(rgb(TEXT)).child("Chunks"))
                    .child(button("pf-ch-dec", "−", MUTED).on_click(cx.listener(|this, _, _, _| this.physfx.chunks = this.physfx.chunks.saturating_sub(4).max(2))))
                    .child(div().w(px(40.)).text_xs().text_color(rgb(ACCENT)).child(ui.chunks.to_string()))
                    .child(button("pf-ch-inc", "+", MUTED).on_click(cx.listener(|this, _, _, _| this.physfx.chunks = (this.physfx.chunks + 4).min(128))))
            )
            .child(methods)
            .child(mats)
            .child(fracture)
            .child(ui.fractured.clone())
            .child(div().text_xs().text_color(rgb(MUTED)).child("Preview uses chunk metadata beside the accepted FBX."))
            .child(plan)
            .when_some(preview, |panel, preview| {
                let mass = if preview.chunks.is_empty() {
                    format!("No adjacent chunk metadata. Unity will use {} kg per imported chunk.", preview.args["defaultChunkMass"])
                } else {
                    format!("{} listed chunks · {} kg total", preview.chunks.len(), preview.args["intactMass"])
                };
                panel.child(div().text_xs().text_color(rgb(ACCENT)).child(mass))
                    .children(chunk_detail)
                    .child(compare)
                    .children(model_comparison)
                    .child(destructible)
            })
            .child(div().text_xs().text_color(rgb(MUTED)).child("Use the Physics FX starter kit. Keep the reviewed chunk metadata next to the accepted FBX for volume-based masses."));

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Ragdoll and cloth actions update and save the open Unity scene. The Blender task sends its output to Asset Review.",
            ))
            .when_some(busy, |d, b| d.child(div().text_xs().text_color(rgb(ACCENT)).child(b)))
            .when_some(ui.status.clone(), |d, (ok, s)| d.child(div().text_xs().text_color(rgb(if ok { OK } else { ERR })).child(s)))
            .child(crate::app::desk::pair(
                wide_legacy,
                sections.panel("Ragdoll").child(ragdoll),
                sections.panel("Cloth and hair").child(cloth),
            ))
            .child(sections.panel("Destruction")
                .child(destruction))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloth_curve_is_pinned_then_rises() {
        for p in ClothPreset::ALL {
            let c = cloth_curve(p, 0.5, 20);
            assert_eq!(c.len(), 20);
            assert_eq!(c[0], 0.0, "{p:?} pinned at the anchor");
            assert!((c[19] - 0.5).abs() < 0.001, "{p:?} near the max at the free edge: {}", c[19]);
            assert!(c.windows(2).all(|w| w[1] >= w[0]));
        }
    }

    #[test]
    fn cloth_curve_preserves_absolute_swing_distance() {
        let low = cloth_curve(ClothPreset::Cape, 0.1, 24);
        let high = cloth_curve(ClothPreset::Cape, 0.2, 24);
        assert!(high[23] > low[23]);
        assert_eq!(high[23], 0.2);
    }

    #[test]
    fn only_the_sidecar_adjacent_to_the_selected_fbx_is_used() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let file = "Assets/Props/Crate_Fractured.fbx";
        let metadata = r#"{"chunks":[{"name":"Chunk_000","volume":0.002}]}"#;
        std::fs::create_dir_all(root.join("Assets/Props")).unwrap();
        std::fs::create_dir_all(root.join("_Staging/i/models")).unwrap();
        std::fs::write(root.join(file), "").unwrap();
        std::fs::write(root.join("_Staging/i/models/Crate_Fractured.chunks.json"), metadata).unwrap();
        assert!(read_sidecar(root, file).unwrap().0.is_empty());
        let beside = root.join("Assets/Props/Crate_Fractured.chunks.json");
        std::fs::write(&beside, metadata).unwrap();
        assert_eq!(read_sidecar(root, file).unwrap().0.len(), 1);
        std::fs::write(beside, "{}").unwrap();
        assert!(read_sidecar(root, file).is_err());
        assert!(physics_asset(root, "Assets/Props/../../Outside.fbx").is_err());
        assert_eq!(physics_asset(root, file).unwrap(), file);
    }

    #[test]
    fn destruction_preview_compares_material_and_current_chunk_metadata() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        std::fs::create_dir_all(root.join("Assets/Props")).unwrap();
        let intact = "Assets/Props/Crate.fbx";
        let fractured = "Assets/Props/Crate_Fractured.fbx";
        for file in [intact, fractured] {
            std::fs::write(root.join(file), "").unwrap();
        }
        let plan = || DestructionPreview::load(root, intact, fractured, "wood").unwrap();
        let without_metadata = plan();
        assert!(without_metadata.args.get("intactMass").is_none());
        assert_eq!(without_metadata.args["defaultChunkMass"], 0.05);
        std::fs::write(
            root.join("Assets/Props/Crate_Fractured.chunks.json"),
            r#"{"chunks":[{"name":"Chunk_001","volume":0.002},{"name":"Chunk_002","volume":0.003}]}"#,
        ).unwrap();
        let wood = plan();
        let stone = DestructionPreview::load(root, intact, fractured, "stone").unwrap();
        assert!(wood != without_metadata && wood != stone);
        std::fs::write(root.join(fractured), "same path, replacement model").unwrap();
        assert!(wood != plan());
        let updated = plan();
        std::fs::write(root.join(format!("{fractured}.meta")), "changed importer").unwrap();
        assert!(updated != plan());
        assert_eq!(wood.args["chunkMasses"].as_array().unwrap().len(), 2);
        assert!(wood.args["intactMass"].as_f64().unwrap() < stone.args["intactMass"].as_f64().unwrap());
    }
}
