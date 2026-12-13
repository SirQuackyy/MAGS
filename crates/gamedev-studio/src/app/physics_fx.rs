//! Physics FX tab: ragdolls (scripted Ragdoll wizard on a Humanoid character), cloth & hair
//! (Unity Cloth presets with a pinned-to-free max-distance gradient and bone colliders), and
//! destruction (fracture a model with Blender via a 3D Modeling task, then build the
//! intact + fractured prefab pair). Agents use `ragdoll_build`, `cloth_setup`, `fracture_mesh`
//! and `destructible_build`.

use super::StudioApp;
use crate::widgets::{button, primary, theme::*, TextInput};
use anyhow::{bail, Result};
use gpui::{div, prelude::*, px, rgb, Context, Entity, SharedString};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Duration;
use studio_core::events::{Level, StudioEvent};
use studio_core::physics_fx::{self, ClothPreset, DestructibleOptions, FractureMethod, RagdollOptions, DENSITIES};
use studio_core::unity::{CallOptions, UnityBridge};

pub struct PhysicsFxUi {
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
    pub busy: Option<String>,
    pub status: Option<(bool, String)>,
    pub last: Option<Value>,
}

impl PhysicsFxUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        Self {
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
            busy: None,
            status: None,
            last: None,
        }
    }
}

fn opts(secs: u64) -> CallOptions {
    CallOptions { timeout: Duration::from_secs(secs), role: "studio".into(), allow_batch: false }
}

/// Bars (0..1) of the cloth max-distance curve from the anchor to the free edge — the preview
/// under the cloth presets.
pub fn cloth_curve(preset: ClothPreset, max_distance: f32, bars: usize) -> Vec<f32> {
    let mut p = physics_fx::cloth_plan(preset);
    p.max_distance = max_distance.max(1e-4);
    (0..bars).map(|i| p.coefficient((i as f32 + 0.5) / bars as f32) / p.max_distance).collect()
}

async fn bridge_call(root: PathBuf, editor: Option<PathBuf>, command: &'static str, args: Value) -> Result<Value> {
    let bridge = UnityBridge::new(&root, editor);
    if !bridge.is_online() {
        bail!("Unity is not connected — open the project in the Editor first");
    }
    bridge.call(command, args, &opts(180)).await?.into_result()
}

fn read_sidecar(root: &std::path::Path, fractured: &str) -> Vec<physics_fx::ChunkInfo> {
    let stem = fractured.rsplit('/').next().and_then(|f| f.rsplit_once('.').map(|(s, _)| s.to_string())).unwrap_or_default();
    let beside = root.join(fractured).with_file_name(format!("{stem}.chunks.json"));
    // fracture_mesh writes _Staging/<idea>/models/<Name>_Fractured.chunks.json
    let staged = || -> Option<Vec<u8>> {
        for idea in std::fs::read_dir(root.join("_Staging")).ok()?.flatten() {
            if let Ok(raw) = std::fs::read(idea.path().join("models").join(format!("{stem}.chunks.json"))) {
                return Some(raw);
            }
        }
        None
    };
    let raw = std::fs::read(&beside).ok().or_else(staged);
    raw.and_then(|r| serde_json::from_slice::<Value>(&r).ok()).and_then(|v| serde_json::from_value(v["chunks"].clone()).ok()).unwrap_or_default()
}

impl StudioApp {
    fn physfx_root(&self) -> Option<PathBuf> {
        self.backend.studio().map(|s| s.paths.root.clone())
    }

    fn physfx_run(&mut self, label: &str, command: &'static str, args: Value, cx: &mut Context<Self>) {
        let Some(root) = self.physfx_root() else { return };
        let editor = self.backend.config().unity.editor_path.clone();
        self.physfx.busy = Some(format!("{label}…"));
        let label = label.to_string();
        self.env_bg(bridge_call(root, editor, command, args), cx, move |app, r, _| {
            app.physfx.busy = None;
            match r {
                Ok(v) => {
                    let msg = match command {
                        "ragdoll_build" => format!("ragdoll: {} bodies{}", v["bodies"].as_array().map(|a| a.len()).unwrap_or(0), if v["skipped"].as_array().is_some_and(|s| !s.is_empty()) { format!(" (missing bones: {})", v["skipped"]) } else { String::new() }),
                        "cloth_setup" => format!("cloth on {}: {} vertices ({} pinned), {} collider(s)", v["renderer"].as_str().unwrap_or("?"), v["vertices"], v["pinned"], v["colliders"].as_array().map(|a| a.len()).unwrap_or(0)),
                        _ => format!("built {} + {} ({} chunks)", v["intact"].as_str().unwrap_or("?"), v["fractured"].as_str().unwrap_or("?"), v["chunks"]),
                    };
                    app.backend.log(Level::Info, "physics-fx", msg.clone());
                    let _ = app.backend.tx.try_send(StudioEvent::Toast { title: "Physics FX".into(), body: msg.clone() });
                    app.physfx.status = Some((true, msg));
                    app.physfx.last = Some(v);
                }
                Err(e) => app.physfx.status = Some((false, format!("{label}: {e:#}"))),
            }
        });
    }

    fn physfx_ragdoll(&mut self, cx: &mut Context<Self>) {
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
        self.physfx_run("building the ragdoll", "ragdoll_build", args, cx);
    }

    fn physfx_cloth(&mut self, cx: &mut Context<Self>) {
        let target = self.physfx.cloth_target.read(cx).text.trim().to_string();
        if target.is_empty() {
            self.physfx.status = Some((false, "type the object with the skinned cloth mesh".into()));
            return;
        }
        let mut plan = physics_fx::cloth_plan(self.physfx.cloth_preset);
        plan.max_distance = self.physfx.cloth_max;
        let mut args = plan.bridge_args(&target, None);
        args["save"] = json!(true);
        self.physfx_run("setting up cloth", "cloth_setup", args, cx);
    }

    fn physfx_fracture(&mut self, cx: &mut Context<Self>) {
        let model = self.physfx.model.read(cx).text.trim().replace('\\', "/");
        if !model.starts_with("Assets/") || model.contains("..") {
            self.physfx.status = Some((false, "use an Assets/… model path".into()));
            return;
        }
        let Some(s) = self.backend.studio() else { return };
        let material = DENSITIES[self.physfx.material.min(DENSITIES.len() - 1)].0;
        let (prompt, bp) = physics_fx::fracture_task(&model, self.physfx.chunks, self.physfx.method, 1, material);
        self.backend.spawn("physics-fx", async move { s.start_quick_task(bp, &prompt, Some("physics-fx:fracture".into())).map(|_| ()) });
        self.physfx.status = Some((true, format!("asked the 3D Modeling agent to fracture {model} into {} chunks — the FBX shows up in the asset review", self.physfx.chunks)));
    }

    fn physfx_destructible(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.physfx_root() else { return };
        let intact = self.physfx.model.read(cx).text.trim().replace('\\', "/");
        let fractured = self.physfx.fractured.read(cx).text.trim().replace('\\', "/");
        if !intact.starts_with("Assets/") || !fractured.starts_with("Assets/") || intact.contains("..") || fractured.contains("..") {
            self.physfx.status = Some((false, "both the intact model and the accepted fractured FBX must be Assets/… paths".into()));
            return;
        }
        let o = DestructibleOptions { material: DENSITIES[self.physfx.material.min(DENSITIES.len() - 1)].0.into(), ..Default::default() };
        let chunks = read_sidecar(&root, &fractured);
        match o.bridge_args(&physics_fx::asset_stem(&intact), &intact, &fractured, &chunks) {
            Ok(args) => self.physfx_run("building the destructible prefabs", "destructible_build", args, cx),
            Err(e) => self.physfx.status = Some((false, format!("{e:#}"))),
        }
    }

    pub(super) fn physics_fx_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        let wide = self.nav.window_width >= 1200.;
        let ui = &self.physfx;
        let toggle = |id: SharedString, label: String, on: bool| button(id, label, if on { ACCENT } else { MUTED });

        // ---- ragdoll
        let masses = physics_fx::ragdoll_plan(&RagdollOptions { total_mass: ui.ragdoll_mass, extremities: ui.extremities, continuous_collision: true }).map(|p| p.masses()).unwrap_or_default();
        let ragdoll = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().flex().items_center().gap_2().child(div().flex_1().child(ui.ragdoll_target.clone())).child(primary("pf-rag", "🦴 Build ragdoll", OK).on_click(cx.listener(|this, _, _, cx| this.physfx_ragdoll(cx)))))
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
        let mut curve = div().flex().items_end().gap(px(2.)).h(px(40.));
        for v in cloth_curve(ui.cloth_preset, ui.cloth_max, 24) {
            curve = curve.child(div().w(px(8.)).h(px((v * 38.0).max(1.0))).rounded_xs().bg(rgb(if v <= 0.0 { MUTED } else { ACCENT })));
        }
        let anchor_text = match physics_fx::cloth_plan(ui.cloth_preset).anchor {
            physics_fx::ClothAnchor::Top => "pinned at the top → swings most at the bottom edge",
            physics_fx::ClothAnchor::MinX => "pinned at the pole edge → swings most at the far edge",
        };
        let cloth = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().flex().items_center().gap_2().child(div().flex_1().child(ui.cloth_target.clone())).child(primary("pf-cloth", "🧣 Set up cloth", OK).on_click(cx.listener(|this, _, _, cx| this.physfx_cloth(cx)))))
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
                    .child(div().text_xs().text_color(rgb(MUTED)).child(anchor_text)),
            )
            .child(curve);

        // ---- destruction
        let mut methods = div().flex().gap_1();
        for (m, label) in [(FractureMethod::Auto, "Auto"), (FractureMethod::CellFracture, "Cell Fracture"), (FractureMethod::Bisect, "Voronoi bisect")] {
            methods = methods.child(toggle(SharedString::from(format!("pf-fm-{m:?}")), label.into(), ui.method == m).on_click(cx.listener(move |this, _, _, _| this.physfx.method = m)));
        }
        let mut mats = div().flex().flex_wrap().gap_1();
        for (i, (name, dens)) in DENSITIES.iter().enumerate() {
            mats = mats.child(toggle(SharedString::from(format!("pf-mat-{i}")), format!("{name} ({dens:.0} kg/m³)"), ui.material == i).on_click(cx.listener(move |this, _, _, _| this.physfx.material = i)));
        }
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
                    .child(methods),
            )
            .child(mats)
            .child(div().flex().gap_1().child(primary("pf-frac", "🔨 Fracture with Blender (3D agent)", ACCENT).on_click(cx.listener(|this, _, _, cx| this.physfx_fracture(cx)))))
            .child(ui.fractured.clone())
            .child(div().flex().gap_1().child(primary("pf-dest", "💥 Build destructible prefabs", OK).on_click(cx.listener(|this, _, _, cx| this.physfx_destructible(cx)))))
            .child(div().text_xs().text_color(rgb(MUTED)).child("Needs the physics-fx starter kit (Setup → Starter kits). Chunk masses come from each chunk's volume × the material's density."));

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Ragdolls, cloth and destructible props for the scene open in Unity. Each button changes the scene or prefab as one Undo step and saves it.",
            ))
            .when_some(ui.busy.clone(), |d, b| d.child(div().text_xs().text_color(rgb(ACCENT)).child(b)))
            .when_some(ui.status.clone(), |d, (ok, s)| d.child(div().text_xs().text_color(rgb(if ok { OK } else { ERR })).child(s)))
            .child(crate::app::desk::pair(wide,
                sections.panel("Ragdoll")
                .child(ragdoll),
                sections.panel("Cloth and hair")
                .child(cloth)))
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
            assert!((c[19] - 1.0).abs() < 0.15, "{p:?} near the max at the free edge: {}", c[19]);
            assert!(c.windows(2).all(|w| w[1] >= w[0]));
        }
    }

    #[test]
    fn sidecar_is_found_next_to_the_fbx_or_in_staging() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("_Staging/i/models")).unwrap();
        std::fs::write(d.path().join("_Staging/i/models/Crate_Fractured.chunks.json"), r#"{"chunks":[{"name":"Chunk_000","volume":0.002}]}"#).unwrap();
        let c = read_sidecar(d.path(), "Assets/Props/Crate_Fractured.fbx");
        assert_eq!(c.len(), 1);
        assert!(read_sidecar(d.path(), "Assets/Props/None.fbx").is_empty());
    }
}
