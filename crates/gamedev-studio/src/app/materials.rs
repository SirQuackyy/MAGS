//! Materials tab: make PBR materials and browse the project's material library.
//!
//! * **Generator** — pick / drop an albedo image or generate a seamless one with AI (OpenAI
//!   Images, `OPENAI_API_KEY`); height / normal / roughness / AO / metallic are derived locally
//!   (studio-media `pbr`) and previewed live with a lit sphere. "Save to project" writes the set
//!   into `Assets/_Project/Materials/Generated/<Name>/` (+ `T_<Name>.material.json`); "Create in
//!   Unity" makes the URP Lit / Standard material through the bridge; "Apply to selection" puts it
//!   on the selected renderers (Undo-able).
//! * **Library** — project materials (bridge `material_list`, thumbnails), generated sets and
//!   their tags, search, duplicate detection.
//!
//! The same operations are MCP tools for the agents (`material_generate`,
//! `material_from_textures`, `material_library`).

use super::StudioApp;
use crate::widgets::{button, chip, primary, theme::*, TextInput};
use gpui::{div, img, prelude::*, px, rgb, Context, Div, Entity, PathPromptOptions, SharedString};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Duration;
use studio_core::events::Level;
use studio_core::materials::{self, MaterialEntry, MaterialSource, MaterialSpec};
use studio_core::unity::{CallOptions, UnityBridge};
use studio_media::pbr::{self, BuiltSet, MaterialType, PbrParams, MATERIAL_TYPES};

mod preview;
mod studio;
const CELLS: usize = 20;

pub struct MaterialsUi {
    pub name: Entity<TextInput>,
    pub prompt: Entity<TextInput>,
    pub search: Entity<TextInput>,
    pub params: PbrParams,
    pub tiling: f32,
    pub albedo: Option<PathBuf>,
    pub preview: Option<BuiltSet>,
    render_n: u32,
    draft: preview::Draft,
    pub busy: Option<String>,
    pub status: Option<(String, u32)>,
    pub saved: Option<(String, MaterialSpec)>,
    pub library: Vec<MaterialEntry>,
    pub duplicates: Vec<Vec<String>>,
    pub tag: Option<String>,
    pub source: Option<MaterialSource>,
    lib_loaded: bool,
}

impl MaterialsUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        Self {
            name: cx.new(|cx| TextInput::new(cx, "Material name (e.g. MossyCobble)", false)),
            prompt: cx.new(|cx| TextInput::new(cx, "Describe the surface for AI (e.g. mossy cobblestone path, wet)", false)),
            search: cx.new(|cx| TextInput::new(cx, "Search materials (name, tag, shader…)", false)),
            params: PbrParams::for_material(MaterialType::Stone),
            tiling: 1.0,
            albedo: None,
            preview: None,
            render_n: 0,
            draft: Default::default(),
            busy: None,
            status: None,
            saved: None,
            library: vec![],
            duplicates: vec![],
            tag: None,
            source: None,
            lib_loaded: false,
        }
    }
}

/// One adjustable parameter of the derivation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Knob {
    NormalStrength,
    Roughness,
    RoughnessRange,
    Metallic,
    AoStrength,
    HeightBlur,
    Tiling,
}

pub const KNOBS: &[(Knob, &str, f32, f32, f32, &str)] = &[
    (Knob::NormalStrength, "Bumpiness", 0.0, 10.0, 0.5, "How strong the surface relief looks (normal-map strength)"),
    (Knob::Roughness, "Roughness", 0.0, 1.0, 0.05, "0 = mirror-like, 1 = completely matte"),
    (Knob::RoughnessRange, "Roughness variation", 0.0, 0.5, 0.05, "How much darker crevices are rougher than bright tops"),
    (Knob::Metallic, "Metallic", 0.0, 1.0, 0.1, "0 = non-metal (stone, wood), 1 = bare metal"),
    (Knob::AoStrength, "Crevice shading", 0.0, 3.0, 0.25, "Ambient occlusion in pits and gaps"),
    (Knob::HeightBlur, "Smooth relief", 0.0, 8.0, 1.0, "Blur before deriving relief — hides albedo noise"),
    (Knob::Tiling, "Tiling", 1.0, 8.0, 1.0, "How many times the texture repeats on the material"),
];

pub fn knob_get(p: &PbrParams, tiling: f32, k: Knob) -> f32 {
    match k {
        Knob::NormalStrength => p.normal_strength,
        Knob::Roughness => p.roughness,
        Knob::RoughnessRange => p.roughness_range,
        Knob::Metallic => p.metallic,
        Knob::AoStrength => p.ao_strength,
        Knob::HeightBlur => p.height_blur as f32,
        Knob::Tiling => tiling,
    }
}

/// Set a knob (clamped to its range, snapped to its step).
pub fn knob_set(p: &mut PbrParams, tiling: &mut f32, k: Knob, v: f32) {
    let (_, _, lo, hi, step, _) = KNOBS.iter().copied().find(|x| x.0 == k).expect("every knob is listed");
    let v = ((v.clamp(lo, hi) - lo) / step).round() * step + lo;
    let v = v.clamp(lo, hi);
    match k {
        Knob::NormalStrength => p.normal_strength = v,
        Knob::Roughness => p.roughness = v,
        Knob::RoughnessRange => p.roughness_range = v,
        Knob::Metallic => p.metallic = v,
        Knob::AoStrength => p.ao_strength = v,
        Knob::HeightBlur => p.height_blur = v as u32,
        Knob::Tiling => *tiling = v,
    }
}

/// Value at the centre of slider cell `i` of `cells`.
pub fn cell_value(lo: f32, hi: f32, i: usize, cells: usize) -> f32 {
    lo + (hi - lo) * (i as f32 + 0.5) / cells as f32
}

/// The spec for a set saved into the project (maps relative to the project root).
pub fn project_spec(root: &Path, name: &str, prompt: Option<&str>, p: &PbrParams, built: &BuiltSet, tiling: f32, origin: &str) -> MaterialSpec {
    let rel = |f: &Path| f.strip_prefix(root).unwrap_or(f).to_string_lossy().replace('\\', "/");
    let dir = materials::project_material_dir(name);
    MaterialSpec {
        version: 1,
        name: name.into(),
        preset: Some(p.material.name().into()),
        prompt: prompt.map(str::to_owned),
        params: serde_json::to_value(p).unwrap_or_default(),
        maps: built.files.iter().map(|(s, f)| (s.clone(), rel(f))).collect(),
        tiling: [tiling, tiling],
        origin: origin.into(),
        created: studio_core::db::now_ms().to_string(),
        material_path: Some(format!("{dir}/{}.mat", materials::material_asset_name(name))),
    }
}

/// A file stem safe for asset names (letters, digits, `_`), PascalCase-ish.
pub fn clean_name(s: &str) -> Option<String> {
    let out: String = s.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).map(|w| {
        let mut c = w.chars();
        c.next().map(|f| f.to_ascii_uppercase().to_string() + c.as_str()).unwrap_or_default()
    }).collect();
    (!out.is_empty()).then(|| out.chars().take(48).collect())
}

fn ok_image(p: &Path) -> bool {
    matches!(studio_media::library::ext_lower(p).as_str(), "png" | "jpg" | "jpeg" | "webp" | "tga" | "bmp")
}

impl StudioApp {
    fn mat_bg<T: Send + 'static>(&mut self, label: &str, fut: impl std::future::Future<Output = anyhow::Result<T>> + Send + 'static, cx: &mut Context<Self>, done: impl FnOnce(&mut StudioApp, T, &mut Context<StudioApp>) + 'static) {
        let origin = self.output_root();
        let identity = self.materials.name.clone();
        self.materials.busy = Some(label.into());
        let handle = self.backend.rt.spawn(fut);
        cx.spawn(async move |this, cx| {
            let r = handle.await.unwrap_or_else(|e| Err(anyhow::anyhow!("background task failed: {e}")));
            let _ = this.update(cx, |app, cx| {
                if app.materials.name != identity || app.output_root() != origin { return; }
                app.materials.busy = None;
                match r {
                    Ok(v) => done(app, v, cx),
                    Err(e) => {
                        app.materials.status = Some((format!("{e:#}"), ERR));
                        app.backend.log(Level::Error, "materials", format!("{e:#}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn mat_name(&self, cx: &Context<Self>) -> String {
        clean_name(&self.materials.name.read(cx).text).unwrap_or_else(|| "NewMaterial".into())
    }

    /// Re-derive the maps for the current albedo + knobs into a fresh preview folder.
    fn mat_render(&mut self, cx: &mut Context<Self>) {
        if self.editor_visible() { self.render_draft(cx); return; }
        let (Some(albedo), Some(s)) = (self.materials.albedo.clone(), self.backend.studio()) else { return };
        self.materials.render_n += 1;
        let name = self.mat_name(cx);
        let dir = s.paths.studio_dir().join("previews").join("materials").join(&name).join(format!("r{}", self.materials.render_n));
        let (p, t) = (self.materials.params.clone(), self.materials.tiling);
        self.mat_bg(
            "deriving maps…",
            async move {
                tokio::task::spawn_blocking(move || {
                    let img = pbr::load_albedo(&albedo)?;
                    let img = if p.tileable && !studio_media::tile::check_image(&img)?.tileable { studio_media::tile::make_tileable(&img, studio_media::tile::TileMethod::Blend, 0.125) } else { img };
                    pbr::build_set(&dir, &name, &img, &[], &p, [t, t])
                })
                .await?
            },
            cx,
            |app, set, _| {
                app.materials.preview = Some(set);
                app.materials.status = None;
            },
        );
    }

    fn mat_pick(&mut self, cx: &mut Context<Self>) {
        let origin = self.output_root();
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Select an albedo / photo (PNG, JPG, WebP, TGA)".into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update(cx, |app, cx| {
                    if let Some(p) = paths.into_iter().find(|p| ok_image(p)) {
                        if app.output_root() != origin { return; }
                        app.materials.draft.sample = false;
                        app.materials.draft.recipe = None;
                        app.materials.draft.channel = 0;
                        app.materials.albedo = Some(p);
                        app.mat_render(cx);
                    }
                });
            }
        })
        .detach();
    }

    fn mat_generate_albedo(&mut self, cx: &mut Context<Self>) {
        use studio_media::imagegen::{self, ImageRequest, Purpose};
        let Some(s) = self.backend.studio() else { return };
        let key = match self.backend.vault.get(imagegen::KEY_ENV) {
            Ok(Some(k)) => k.expose().to_owned(),
            _ => {
                self.materials.status = Some(("Save OPENAI_API_KEY (an OpenAI API key, not the ChatGPT sign-in) in Toolchain → Secrets to generate albedos — or pick an image instead.".into(), WARN));
                cx.notify();
                return;
            }
        };
        let text = self.materials.prompt.read(cx).text.trim().to_owned();
        if text.is_empty() {
            self.materials.status = Some(("Describe the surface first (e.g. \"mossy cobblestone path\").".into(), WARN));
            cx.notify();
            return;
        }
        let root = s.paths.root.clone();
        let name = self.mat_name(cx);
        let recipe = text.clone();
        let hint = self.materials.params.material.prompt_hint();
        let out = s.paths.studio_dir().join("previews").join("materials").join(&name).join(format!("albedo_{}.png", studio_core::db::now_ms()));
        self.mat_bg(
            "generating albedo (OpenAI Images)…",
            async move {
                tokio::task::spawn_blocking(move || {
                    let hints = imagegen::load_hints(&root.join(".gamedev-agent/style-bible")).ok().flatten();
                    let prompt = imagegen::build_prompt(Purpose::Texture, &format!("{text}. {hint}"), hints.as_ref(), false, true);
                    let req = ImageRequest { model: imagegen::DEFAULT_MODEL.into(), prompt, size: "1024x1024".into(), count: 1, quality: "medium".into(), transparent: false };
                    let r = imagegen::generate(&req, &key)?;
                    let png = r.png.first().ok_or_else(|| anyhow::anyhow!("the image API returned no image"))?;
                    if let Some(d) = out.parent() {
                        std::fs::create_dir_all(d)?;
                    }
                    std::fs::write(&out, png)?;
                    Ok(out)
                })
                .await?
            },
            cx,
            move |app, path, cx| {
                app.materials.draft.sample = false;
                app.materials.draft.recipe = Some(recipe);
                app.materials.draft.channel = 0;
                app.materials.albedo = Some(path);
                app.mat_render(cx);
            },
        );
    }

    fn mat_save(&mut self, cx: &mut Context<Self>) {
        let (Some(albedo), Some(s)) = (self.materials.albedo.clone(), self.backend.studio()) else { return };
        let root = s.paths.root.clone();
        let name = self.mat_name(cx);
        let prompt = Some(self.materials.prompt.read(cx).text.trim().to_owned()).filter(|t| !t.is_empty());
        let (p, t) = (self.materials.params.clone(), self.materials.tiling);
        self.mat_bg(
            "saving to the project…",
            async move {
                tokio::task::spawn_blocking(move || {
                    let dir = root.join(materials::project_material_dir(&name));
                    let img = pbr::load_albedo(&albedo)?;
                    let img = if p.tileable && !studio_media::tile::check_image(&img)?.tileable { studio_media::tile::make_tileable(&img, studio_media::tile::TileMethod::Blend, 0.125) } else { img };
                    let built = pbr::build_set(&dir, &name, &img, &[], &p, [t, t])?;
                    let origin = if prompt.is_some() { "generated" } else { "textures" };
                    let spec = project_spec(&root, &name, prompt.as_deref(), &p, &built, t, origin);
                    let path = materials::write_spec(&dir, &spec)?;
                    Ok((path.strip_prefix(&root).unwrap_or(&path).to_string_lossy().replace('\\', "/"), spec))
                })
                .await?
            },
            cx,
            |app, (rel, spec), _| {
                app.materials.status = Some((format!("saved {} maps + {rel} — next: Create in Unity", spec.maps.len()), OK));
                app.materials.saved = Some((rel, spec));
                app.materials.lib_loaded = false;
            },
        );
    }

    fn mat_bridge(&self) -> Option<UnityBridge> {
        let s = self.backend.studio()?;
        Some(UnityBridge::new(&s.paths.root, self.backend.config().unity.editor_path.clone()))
    }

    fn mat_create_in_unity(&mut self, spec: MaterialSpec, cx: &mut Context<Self>) {
        let Some(bridge) = self.mat_bridge() else { return };
        if !bridge.is_online() {
            self.materials.status = Some(("Unity is not connected — open the project in the Editor (the Agent Bridge starts automatically), then try again.".into(), WARN));
            cx.notify();
            return;
        }
        let mat = spec.material_path.clone().unwrap_or_else(|| format!("{}/{}.mat", materials::project_material_dir(&spec.name), materials::material_asset_name(&spec.name)));
        let args = match materials::create_args(&spec, &mat) {
            Ok(a) => a,
            Err(e) => {
                self.materials.status = Some((format!("{e:#}"), ERR));
                cx.notify();
                return;
            }
        };
        self.mat_bg(
            "creating the Unity material…",
            async move {
                let opts = CallOptions { timeout: Duration::from_secs(180), role: "studio".into(), allow_batch: false };
                bridge.call("material_pbr_create", args, &opts).await?.into_result()
            },
            cx,
            move |app, r, _| {
                let warn = r["warnings"].as_array().map(|w| w.len()).unwrap_or(0);
                app.materials.status = Some((format!("created {mat} ({}){}", r["shader"].as_str().unwrap_or("?"), if warn > 0 { format!(" · {warn} warning(s) in the log") } else { String::new() }), OK));
                app.backend.log(Level::Info, "materials", format!("material_pbr_create: {r}"));
                app.materials.lib_loaded = false;
            },
        );
    }

    fn mat_apply_selection(&mut self, material: String, cx: &mut Context<Self>) {
        let Some(bridge) = self.mat_bridge() else { return };
        if !bridge.is_online() {
            self.materials.status = Some(("Unity is not connected — open the project, select objects in the Editor, then Apply.".into(), WARN));
            cx.notify();
            return;
        }
        self.mat_bg(
            "applying…",
            async move {
                let opts = CallOptions { timeout: Duration::from_secs(60), role: "studio".into(), allow_batch: false };
                bridge.call("material_apply", json!({"material": material, "selection": true}), &opts).await?.into_result()
            },
            cx,
            |app, r, _| {
                let n = r["applied"].as_array().map(|a| a.len()).unwrap_or(0);
                app.materials.status = Some((format!("applied to {n} object(s) (Ctrl+Z in Unity undoes it)"), OK));
            },
        );
    }

    fn mat_refresh_library(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        self.materials.lib_loaded = true;
        let root = s.paths.root.clone();
        let bridge = self.mat_bridge();
        self.mat_bg(
            "loading the library…",
            async move {
                let mut project = vec![];
                if let Some(b) = bridge.filter(|b| b.is_online()) {
                    let opts = CallOptions { timeout: Duration::from_secs(120), role: "studio".into(), allow_batch: false };
                    if let Ok(v) = b.call("material_list", json!({"thumbnails": true, "thumbnailLimit": 120, "limit": 2000}), &opts).await.and_then(|r| r.into_result()) {
                        project = materials::from_bridge_list(&v);
                    }
                }
                let specs = tokio::task::spawn_blocking(move || materials::scan_specs(&root)).await?;
                Ok(materials::merge(project, materials::from_specs(&specs), vec![]))
            },
            cx,
            |app, all, _| {
                app.materials.duplicates = materials::duplicates(&all);
                app.materials.library = all;
            },
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn material_knob_row(&self, k: Knob, label: &'static str, lo: f32, hi: f32, step: f32, tip: &'static str, cx: &mut Context<Self>) -> Div {
        let v = knob_get(&self.materials.params, self.materials.tiling, k);
        let frac = if hi > lo { (v - lo) / (hi - lo) } else { 0.0 };
        fn setter(k: Knob, nv: f32) -> impl Fn(&mut StudioApp, &gpui::ClickEvent, &mut gpui::Window, &mut Context<StudioApp>) + 'static {
            move |this, _, _, cx| {
                knob_set(&mut this.materials.params, &mut this.materials.tiling, k, nv);
                this.mat_render(cx);
                cx.notify();
            }
        }
        let mut bar = div().flex().gap_px().h(px(14.)).w(px(220.));
        for i in 0..CELLS {
            let lit = (i as f32 + 0.5) / CELLS as f32 <= frac + 1e-6;
            bar = bar.child(div().id(SharedString::from(format!("mk-{label}-{i}"))).flex_1().h_full().rounded_sm().bg(rgb(if lit { ACCENT } else { BORDER })).cursor_pointer().on_click(cx.listener(setter(k, cell_value(lo, hi, i, CELLS)))));
        }
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(div().w(px(150.)).text_xs().text_color(rgb(TEXT)).child(label))
            .child(button(SharedString::from(format!("mk-{label}-dec")), "−", MUTED).on_click(cx.listener(setter(k, v - step))))
            .child(bar)
            .child(button(SharedString::from(format!("mk-{label}-inc")), "+", MUTED).on_click(cx.listener(setter(k, v + step))))
            .child(div().w(px(44.)).text_xs().text_color(rgb(MUTED)).child(if step >= 1.0 { format!("{v:.0}") } else { format!("{v:.2}") }))
            .child(div().text_xs().text_color(rgb(MUTED)).child(tip))
    }

    pub(super) fn materials_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        if self.editor_visible() && self.materials.draft.root != self.output_root() {
            self.materials = MaterialsUi::new(cx);
            self.materials.draft.root = self.output_root();
        }
        let sections = self.nav.sections.clone();
        let wide = self.nav.window_width >= 1200.;
        if !self.materials.lib_loaded && self.backend.studio().is_some() {
            self.mat_refresh_library(cx);
        }
        // --- generator
        let mut presets = div().flex().flex_wrap().gap_1().child(div().w(px(150.)).text_xs().text_color(rgb(MUTED)).child("Material type"));
        for t in MATERIAL_TYPES.iter().copied() {
            let on = self.materials.params.material == t;
            presets = presets.child(button(SharedString::from(format!("mt-{}", t.name())), t.name(), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.materials.params = PbrParams::for_material(t);
                this.mat_render(cx);
                cx.notify();
            })));
        }
        let mut knobs = div().flex().flex_col().gap_1();
        for (k, label, lo, hi, step, tip) in KNOBS.iter().copied() {
            knobs = knobs.child(self.material_knob_row(k, label, lo, hi, step, tip, cx));
        }
        let attached = self.attachments.iter().find(|p| ok_image(p)).cloned();
        let source = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .items_center()
            .child(div().w(px(150.)).text_xs().text_color(rgb(MUTED)).child("Albedo source"))
            .child(button("mt-pick", "Pick image…", ACCENT).on_click(cx.listener(|this, _, _, cx| this.mat_pick(cx))))
            .when_some(attached, |d, p| {
                d.child(button("mt-att", format!("Use dropped image ({})", p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()), ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                    this.materials.albedo = Some(p.clone());
                    this.mat_render(cx);
                })))
            })
            .child(button("mt-ai", "Generate albedo with AI (1 OpenAI image)", WARN).on_click(cx.listener(|this, _, _, cx| this.mat_generate_albedo(cx))));
        let preview = match &self.materials.preview {
            None => div().text_xs().text_color(rgb(MUTED)).child("No preview yet — pick an image or generate one; the maps and a lit sphere appear here and update as you move the sliders."),
            Some(set) => {
                let mut maps = div().flex().flex_wrap().gap_1();
                for (slot, f) in &set.files {
                    let label = match slot.as_str() {
                        "baseMap" => "Base colour",
                        "normalMap" => "Normal",
                        "metallicMap" => "Metal + smoothness",
                        "occlusionMap" => "AO",
                        "heightMap" => "Height",
                        _ => "Roughness",
                    };
                    maps = maps.child(div().flex().flex_col().gap_px().child(div().rounded_sm().overflow_hidden().child(img(f.clone()).w(px(96.)).h(px(96.)))).child(div().text_xs().text_color(rgb(MUTED)).child(label)));
                }
                let files=std::iter::once(set.preview.clone()).chain(set.files.iter().map(|(_,f)|f.clone())).collect::<Vec<_>>();
                div().flex().flex_col().gap_2().child(div().flex().gap_2().child(div().rounded_md().overflow_hidden().child(img(set.preview.clone()).w(px(230.)).h(px(230.)))).child(maps))
                    .when(self.editor_visible(),|d|d.child(button("material-inspect","Inspect sphere and texture maps",ACCENT)
                        .on_click(cx.listener(move|s,_,_,cx|s.inspect_tool_files(files.clone(),cx)))))
            }
        };
        let can_save = self.materials.albedo.is_some() && self.materials.busy.is_none();
        let saved = self.materials.saved.clone();
        let actions = div()
            .flex()
            .gap_1()
            .child(primary("mt-save", "Save to project", if can_save { OK } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                if this.materials.albedo.is_some() {
                    this.mat_save(cx);
                }
            })))
            .when_some(saved.clone(), |d, (_, spec)| {
                let mat = spec.material_path.clone().unwrap_or_default();
                d.child(button("mt-create", "Create in Unity", ACCENT).on_click(cx.listener(move |this, _, _, cx| this.mat_create_in_unity(spec.clone(), cx))))
                    .child(button("mt-apply", "Apply to selection", ACCENT).on_click(cx.listener(move |this, _, _, cx| this.mat_apply_selection(mat.clone(), cx))))
            });
        let status = match (&self.materials.busy, &self.materials.status) {
            (Some(b), _) => chip(format!("⏳ {b}"), WARN),
            (None, Some((m, c))) => chip(m.clone(), *c),
            _ => chip("Maps are derived on this computer — only “Generate albedo with AI” calls a paid API.", MUTED),
        };
        // --- library
        let q = self.materials.search.read(cx).text.clone();
        let hits: Vec<MaterialEntry> = materials::search(&self.materials.library, &q, self.materials.source, self.materials.tag.as_deref()).into_iter().take(60).cloned().collect();
        let mut tags = div().flex().flex_wrap().gap_1();
        for (i, (t, n)) in materials::tag_counts(&self.materials.library).into_iter().take(14).enumerate() {
            let on = self.materials.tag.as_deref() == Some(t.as_str());
            tags = tags.child(button(("mt-tag", i as u64), format!("{t} ({n})"), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.materials.tag = if this.materials.tag.as_deref() == Some(t.as_str()) { None } else { Some(t.clone()) };
                cx.notify();
            })));
        }
        for (src, label) in [(MaterialSource::Project, "In project"), (MaterialSource::Generated, "Generated")] {
            let on = self.materials.source == Some(src);
            tags = tags.child(button(SharedString::from(format!("mt-src-{label}")), label, if on { WARN } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.materials.source = if this.materials.source == Some(src) { None } else { Some(src) };
                cx.notify();
            })));
        }
        let mut grid = div().flex().flex_wrap().gap_1();
        for (i, e) in hits.iter().enumerate() {
            let thumb: Div = match e.thumbnail.as_ref().map(PathBuf::from).filter(|p| p.is_file()) {
                Some(t) => div().rounded_sm().overflow_hidden().child(img(t).w(px(120.)).h(px(120.))),
                None => div().w(px(120.)).h(px(120.)).rounded_sm().bg(rgb(PANEL2)).flex().items_center().justify_center().child(div().text_xs().text_color(rgb(MUTED)).child(if e.source == MaterialSource::Generated { "generated set" } else { "no preview" })),
            };
            let mut card = div().flex().flex_col().gap_px().w(px(124.)).p_0p5().rounded_md().bg(rgb(PANEL)).child(thumb).child(div().text_xs().text_color(rgb(TEXT)).truncate().child(e.name.clone())).child(div().text_xs().text_color(rgb(MUTED)).truncate().child(e.tags.join(" · ")));
            if e.source == MaterialSource::Project {
                let p = e.path.clone();
                card = card.child(button(("mt-ap", i as u64), "Apply to selection", ACCENT).on_click(cx.listener(move |this, _, _, cx| this.mat_apply_selection(p.clone(), cx))));
            }
            grid = grid.child(card);
        }
        let dup_note = if self.materials.duplicates.is_empty() { None } else { Some(chip(format!("{} group(s) of duplicate materials (same shader + textures): {}", self.materials.duplicates.len(), self.materials.duplicates.iter().map(|g| g.join(" = ")).take(3).collect::<Vec<_>>().join("; ")), WARN)) };
        if self.editor_visible() {
            return self.studio_materials(grid, tags, dup_note, hits.is_empty(), cx);
        }
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_xs().text_color(rgb(MUTED)).child("Make a tileable PBR material from any image (or an AI-generated one), preview it live, save it into the project and create the Unity material. Agents can do the same with material_generate / material_from_textures."))
            .child(sections.panel("Source")
                .child(div().flex().gap_1().child(div().w(px(260.)).child(self.materials.name.clone())).child(div().flex_1().child(self.materials.prompt.clone())))
                .child(source)
                .child(presets))
            .child(crate::app::desk::pair(wide,
                sections.panel("Surface")
                .child(knobs),
                sections.panel("Preview")
                .child(preview)))
            .child(sections.panel("Apply and save")
                .child(actions)
                .child(status))
            .child(sections.panel("Material library")
                .child(div().flex().gap_1().items_center().child(div().w(px(360.)).child(self.materials.search.clone())).child(button("mt-refresh", "Refresh", MUTED).on_click(cx.listener(|this, _, _, cx| this.mat_refresh_library(cx)))).child(chip(format!("{} material(s)", self.materials.library.len()), MUTED)))
                .child(tags)
                .children(dup_note)
                .child(if hits.is_empty() { div().text_xs().text_color(rgb(MUTED)).child("Nothing here yet — open the project in Unity and press Refresh to list its materials.") } else { grid }))
            .child(sections.panel("Upscaling")
                .child(self.upscale_section(cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knobs_clamp_snap_and_cells() {
        let mut p = PbrParams::for_material(MaterialType::Stone);
        let mut t = 1.0;
        knob_set(&mut p, &mut t, Knob::Roughness, 0.73);
        assert!((p.roughness - 0.75).abs() < 1e-6, "snapped to 0.05 steps");
        knob_set(&mut p, &mut t, Knob::Roughness, 7.0);
        assert_eq!(p.roughness, 1.0, "clamped");
        knob_set(&mut p, &mut t, Knob::HeightBlur, 3.4);
        assert_eq!(p.height_blur, 3);
        knob_set(&mut p, &mut t, Knob::Tiling, 0.2);
        assert_eq!(t, 1.0);
        knob_set(&mut p, &mut t, Knob::Metallic, 0.5);
        assert!((knob_get(&p, t, Knob::Metallic) - 0.5).abs() < 1e-6);
        p.validate().unwrap();
        assert!((cell_value(0.0, 1.0, 0, 20) - 0.025).abs() < 1e-6);
        assert!((cell_value(0.0, 1.0, 19, 20) - 0.975).abs() < 1e-6);
        for (k, _, lo, hi, _, tip) in KNOBS {
            assert!(hi > lo && !tip.is_empty(), "{k:?}");
        }
    }

    #[test]
    fn names_and_project_spec() {
        assert_eq!(clean_name("mossy cobble-stone").as_deref(), Some("MossyCobbleStone"));
        assert_eq!(clean_name("  ").as_deref(), None);
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let albedo = image::RgbaImage::from_fn(16, 16, |x, y| image::Rgba([(x * 15) as u8, (y * 15) as u8, 90, 255]));
        let dir = root.join(materials::project_material_dir("Moss"));
        let p = PbrParams::for_material(MaterialType::Ground);
        let built = pbr::build_set(&dir, "Moss", &albedo, &[], &p, [2.0, 2.0]).unwrap();
        let spec = project_spec(root, "Moss", Some("moss"), &p, &built, 2.0, "generated");
        assert_eq!(spec.maps["baseMap"], "Assets/_Project/Materials/Generated/Moss/T_Moss.png");
        assert_eq!(spec.material_path.as_deref(), Some("Assets/_Project/Materials/Generated/Moss/M_Moss.mat"));
        let args = materials::create_args(&spec, spec.material_path.as_deref().unwrap()).unwrap();
        assert_eq!(args["tiling"], json!([2.0, 2.0]));
        assert_eq!(args["textures"]["normalMap"], "Assets/_Project/Materials/Generated/Moss/T_Moss_Normal.png");
    }
}
