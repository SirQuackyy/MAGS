//! 2D animation suite: sprite frame animations, spritesheets and 2D rigs.
//!
//! A character's animation set lives in `Design/anim2d/<Name>.toml`: the base sprite, actions
//! (walk / run / idle / attack / jump …: frame count, fps, loop, per-frame holds), the pivot rule,
//! palette lock and spritesheet packing options, plus an optional cut-out rig.
//!
//! * **Frames** — generated per action with the OpenAI image *edits* endpoint (the base sprite as
//!   the reference) as one horizontal strip, then split, scaled to the base sprite's height,
//!   aligned on a common pivot and palette-locked ([`process_frames`]). Frames are written to
//!   `Design/anim2d/<Name>/<action>/<action>_NN.png` (the raw strip to `…/_raw/`).
//! * **Spritesheet** — every action's frames packed into one grid sheet + a JSON document with
//!   Unity rects, per-frame pivots and the animations ([`pack_sheet`]); the bridge's
//!   `spritesheet_import` slices it and creates one AnimationClip per action (+ Animator states).
//! * **Rig** — `mode = "cutout"` builds a prefab of bone transforms with one SpriteRenderer per
//!   part (bridge `rig2d_setup`). Mesh-deform skinning (SpriteSkin bones + weights) has no public
//!   authoring API in com.unity.2d.animation (its weight generator is internal), so
//!   `mode = "skeletal"` returns the PSD Importer + Skinning Editor checklist instead.

use crate::engine::Studio;
use crate::events::Level;
use crate::unity::{CallOptions, UnityBridge};
use anyhow::{bail, Context, Result};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;
use studio_media::anim2d::{self as media, GridPack, PivotMode};

pub const SPECS_DIR: &str = "Design/anim2d";
pub const MAX_FRAMES: u32 = 24;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Action {
    pub name: String,
    pub frames: u32,
    pub fps: f32,
    #[serde(rename = "loop")]
    pub looping: bool,
    /// What happens in the action (goes into the generation prompt).
    pub description: String,
    /// Per-frame hold counts (1 = one frame at `fps`); shorter lists repeat their last value.
    pub holds: Vec<u32>,
}

impl Default for Action {
    fn default() -> Self {
        Self { name: String::new(), frames: 6, fps: 12.0, looping: true, description: String::new(), holds: vec![] }
    }
}

impl Action {
    pub fn hold(&self, i: usize) -> u32 {
        self.holds.get(i).or(self.holds.last()).copied().unwrap_or(1).clamp(1, 16)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum GenMode {
    /// One image per action: a strip of N frames (cheapest, best consistency).
    #[default]
    Strip,
    /// One image per frame (pose described per frame; more calls).
    PerFrame,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PackSpec {
    pub padding: u32,
    pub extrude: u32,
    pub power_of_two: bool,
    /// 0 = near-square grid.
    pub columns: u32,
}

impl Default for PackSpec {
    fn default() -> Self {
        Self { padding: 2, extrude: 0, power_of_two: false, columns: 0 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum RigMode {
    #[default]
    Cutout,
    Skeletal,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct RigPart {
    pub name: String,
    /// `Assets/…png` (single sprite) or `Assets/…png#SpriteName`.
    pub sprite: String,
    /// Parent part name ("" = root).
    pub parent: String,
    /// The joint inside this part's sprite, normalised 0..1 with a bottom-left origin.
    pub joint: [f32; 2],
    /// This part's joint relative to the parent's joint, in pixels.
    pub position: [f32; 2],
    pub order: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct RigSpec {
    pub mode: RigMode,
    /// For `skeletal`: the layered PSD (`Assets/…psd`).
    pub psd: String,
    #[serde(rename = "part")]
    pub parts: Vec<RigPart>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Anim2dSpec {
    pub name: String,
    /// Base sprite (worktree path, PNG) — the reference for generated frames.
    pub base: String,
    /// Nearest-neighbour scaling, hard alpha, palette lock on by default.
    pub pixel_art: bool,
    pub palette_lock: bool,
    pub palette_max: u32,
    pub pivot: PivotMode,
    pub pixels_per_unit: f32,
    /// Opaque height of every frame in pixels (default: the base sprite's).
    pub frame_height: Option<u32>,
    pub mode: GenMode,
    /// Where the human "Import into project" writes the sheet (`Assets/…`).
    pub import_dir: String,
    #[serde(rename = "action")]
    pub actions: Vec<Action>,
    pub pack: PackSpec,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rig: Option<RigSpec>,
}

impl Default for Anim2dSpec {
    fn default() -> Self {
        Self {
            name: String::new(),
            base: String::new(),
            pixel_art: true,
            palette_lock: true,
            palette_max: 32,
            pivot: PivotMode::BottomCenter,
            pixels_per_unit: 32.0,
            frame_height: None,
            mode: GenMode::Strip,
            import_dir: String::new(),
            actions: vec![],
            pack: PackSpec::default(),
            rig: None,
        }
    }
}

/// Standard actions with sensible frame counts and descriptions.
pub const ACTION_PRESETS: &[(&str, u32, f32, bool, &str)] = &[
    ("idle", 4, 6.0, true, "standing idle, gentle breathing loop, feet planted"),
    ("walk", 8, 12.0, true, "walk cycle seen from the side: contact, down, passing, up for each leg"),
    ("run", 8, 14.0, true, "run cycle seen from the side, both feet off the ground in the passing poses"),
    ("jump", 6, 12.0, false, "jump: crouch anticipation, take-off, rising, apex, falling, landing"),
    ("attack", 6, 14.0, false, "melee attack: wind-up, strike with a clear smear pose, follow-through, recovery"),
    ("hurt", 3, 10.0, false, "hit reaction: recoil backwards, wince, recover"),
    ("death", 6, 10.0, false, "defeat: stagger, fall, lie on the ground"),
];

pub fn action_preset(name: &str) -> Option<Action> {
    ACTION_PRESETS.iter().find(|p| p.0 == name).map(|(n, f, fps, l, d)| Action { name: (*n).into(), frames: *f, fps: *fps, looping: *l, description: (*d).into(), holds: vec![] })
}

pub fn valid_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 48 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') && n.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
}

fn valid_action(n: &str) -> bool {
    !n.is_empty() && n.len() <= 32 && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') && n.chars().next().is_some_and(|c| c.is_ascii_lowercase())
}

pub fn spec_rel(name: &str) -> String {
    format!("{SPECS_DIR}/{name}.toml")
}

pub fn frames_dir_rel(name: &str, action: &str) -> String {
    format!("{SPECS_DIR}/{name}/{action}")
}

pub fn frame_rel(name: &str, action: &str, i: usize) -> String {
    format!("{SPECS_DIR}/{name}/{action}/{action}_{:02}.png", i + 1)
}

pub fn raw_rel(name: &str, action: &str, ext_index: usize) -> String {
    if ext_index == 0 {
        format!("{SPECS_DIR}/{name}/_raw/{action}.png")
    } else {
        format!("{SPECS_DIR}/{name}/_raw/{action}_{:02}.png", ext_index)
    }
}

pub fn default_import_dir(name: &str) -> String {
    format!("Assets/_Project/Art/Sprites/{name}")
}

pub fn new_spec(name: &str, base: &str, actions: &[&str]) -> Anim2dSpec {
    Anim2dSpec {
        name: name.into(),
        base: base.into(),
        import_dir: default_import_dir(name),
        actions: actions.iter().filter_map(|a| action_preset(a)).collect(),
        ..Default::default()
    }
}

pub fn parse(text: &str) -> Result<Anim2dSpec> {
    toml::from_str(text).map_err(|e| anyhow::anyhow!("anim2d spec: {e}"))
}

pub fn to_toml(s: &Anim2dSpec) -> Result<String> {
    Ok(format!("# 2D animation set (studio 2D animation tab; tools sprite_frames_generate / spritesheet_pack / spritesheet_import / rig2d_setup)\n{}", toml::to_string_pretty(s)?))
}

pub fn validate(s: &Anim2dSpec) -> Vec<String> {
    let mut p = vec![];
    if !valid_name(&s.name) {
        p.push(format!("name `{}` must start with a letter and use letters, digits, _ or - (≤ 48)", s.name));
    }
    if s.base.is_empty() {
        p.push("base: the base sprite (PNG) is required — frames are generated from it".into());
    } else if !s.base.to_ascii_lowercase().ends_with(".png") {
        p.push(format!("base `{}` must be a .png", s.base));
    }
    if !(1..=256).contains(&s.palette_max) {
        p.push("palette_max must be 1..256".into());
    }
    if !(s.pixels_per_unit > 0.0 && s.pixels_per_unit <= 4096.0) {
        p.push("pixels_per_unit must be in (0, 4096]".into());
    }
    if let Some(h) = s.frame_height {
        if !(4..=2048).contains(&h) {
            p.push("frame_height must be 4..2048 px".into());
        }
    }
    if !s.import_dir.is_empty() && !s.import_dir.starts_with("Assets/") {
        p.push(format!("import_dir must be under Assets/, got `{}`", s.import_dir));
    }
    if s.actions.is_empty() {
        p.push("add at least one [[action]] (e.g. walk, idle, attack)".into());
    }
    let mut seen = std::collections::BTreeSet::new();
    for a in &s.actions {
        if !valid_action(&a.name) {
            p.push(format!("action `{}`: lower_snake_case names only", a.name));
        }
        if !seen.insert(a.name.as_str()) {
            p.push(format!("duplicate action `{}`", a.name));
        }
        if !(1..=MAX_FRAMES).contains(&a.frames) {
            p.push(format!("action `{}`: frames must be 1..{MAX_FRAMES}", a.name));
        }
        if !(a.fps > 0.0 && a.fps <= 60.0) {
            p.push(format!("action `{}`: fps must be in (0, 60]", a.name));
        }
        if a.holds.iter().any(|h| !(1..=16).contains(h)) {
            p.push(format!("action `{}`: holds must be 1..16", a.name));
        }
        if a.holds.len() > a.frames as usize {
            p.push(format!("action `{}`: {} holds for {} frames", a.name, a.holds.len(), a.frames));
        }
    }
    if let Some(r) = &s.rig {
        p.extend(validate_rig(r));
    }
    p
}

pub fn validate_rig(r: &RigSpec) -> Vec<String> {
    let mut p = vec![];
    match r.mode {
        RigMode::Skeletal => {
            let low = r.psd.to_ascii_lowercase();
            if !r.psd.is_empty() && !(r.psd.starts_with("Assets/") && (low.ends_with(".psd") || low.ends_with(".psb"))) {
                p.push(format!("rig.psd must be an Assets/…psd or .psb, got `{}`", r.psd));
            }
        }
        RigMode::Cutout => {
            if r.parts.is_empty() {
                p.push("rig: a cut-out rig needs [[rig.part]] entries (start from the humanoid template)".into());
            }
            let names: Vec<&str> = r.parts.iter().map(|x| x.name.as_str()).collect();
            let roots = r.parts.iter().filter(|x| x.parent.is_empty()).count();
            if !r.parts.is_empty() && roots != 1 {
                p.push(format!("rig: exactly one root part (empty parent) is needed, found {roots}"));
            }
            for (i, part) in r.parts.iter().enumerate() {
                if part.name.is_empty() || names.iter().filter(|n| **n == part.name).count() > 1 {
                    p.push(format!("rig part #{}: names must be unique and non-empty", i + 1));
                }
                if !part.parent.is_empty() && !names.contains(&part.parent.as_str()) {
                    p.push(format!("rig part `{}`: parent `{}` is not a part", part.name, part.parent));
                }
                if part.sprite.is_empty() {
                    p.push(format!("rig part `{}`: sprite is missing", part.name));
                } else if !part.sprite.starts_with("Assets/") {
                    p.push(format!("rig part `{}`: sprite must be an imported Assets/… path", part.name));
                }
                if part.joint.iter().any(|v| !(0.0..=1.0).contains(v)) {
                    p.push(format!("rig part `{}`: joint must be within 0..1", part.name));
                }
            }
            // cycles
            for part in &r.parts {
                let mut cur = part.parent.as_str();
                let mut steps = 0;
                while !cur.is_empty() && steps <= r.parts.len() {
                    cur = r.parts.iter().find(|x| x.name == cur).map(|x| x.parent.as_str()).unwrap_or("");
                    steps += 1;
                }
                if steps > r.parts.len() {
                    p.push(format!("rig part `{}`: parent chain loops", part.name));
                    break;
                }
            }
        }
    }
    p
}

/// Starter cut-out humanoid (side view): joints and offsets in pixels for a ~64 px tall
/// character — fill in the sprites, then adjust.
pub fn humanoid_template() -> RigSpec {
    let part = |name: &str, parent: &str, joint: [f32; 2], position: [f32; 2], order: i32| RigPart { name: name.into(), sprite: String::new(), parent: parent.into(), joint, position, order };
    RigSpec {
        mode: RigMode::Cutout,
        psd: String::new(),
        parts: vec![
            part("Torso", "", [0.5, 0.1], [0.0, 0.0], 5),
            part("Head", "Torso", [0.5, 0.1], [0.0, 22.0], 6),
            part("ArmBack", "Torso", [0.5, 0.9], [0.0, 20.0], 2),
            part("ForearmBack", "ArmBack", [0.5, 0.9], [0.0, -10.0], 1),
            part("LegBack", "Torso", [0.5, 0.9], [-2.0, 0.0], 3),
            part("ShinBack", "LegBack", [0.5, 0.9], [0.0, -11.0], 3),
            part("LegFront", "Torso", [0.5, 0.9], [2.0, 0.0], 7),
            part("ShinFront", "LegFront", [0.5, 0.9], [0.0, -11.0], 7),
            part("ArmFront", "Torso", [0.5, 0.9], [0.0, 20.0], 8),
            part("ForearmFront", "ArmFront", [0.5, 0.9], [0.0, -10.0], 9),
        ],
    }
}

/// PSD Importer + Skinning Editor steps for mesh-deform rigs (no public authoring API).
pub fn skeletal_checklist(psd: &str, has_animation_pkg: bool, has_psd_pkg: bool) -> Vec<String> {
    let mut c = vec![];
    if !has_animation_pkg {
        c.push("Add com.unity.2d.animation (Package Manager or unity_package_add) — SpriteSkin and the Skinning Editor live there.".into());
    }
    if !has_psd_pkg {
        c.push("Add com.unity.2d.psdimporter for layered .psd/.psb characters.".into());
    }
    let file = if psd.is_empty() { "your layered .psb/.psd".to_string() } else { format!("`{psd}`") };
    c.extend([
        format!("Select {file} → Inspector: Texture Type Sprite (2D and UI), Sprite Mode Multiple, Import Mode Individual Sprites (Mosaic), Character Rig ✓, Use Layer Grouping ✓, Main Skeleton empty → Apply."),
        "Open the Sprite Editor → Skinning Editor.".into(),
        "Create Bone: click-drag from the hips upwards (spine → head), then arms and legs as child chains. Name bones like Hips, Spine, Head, UpperArm_L … (names drive animation reuse).".into(),
        "Auto Geometry → Generate For All Visible (outline detail ~10, alpha tolerance 10, subdivide ~20).".into(),
        "Auto Weights → Generate (Associate bones ✓); fix spill with Weight Brush where limbs overlap.".into(),
        "Apply, drag the PSD into the scene: every layer has a SpriteSkin; animate the bone transforms in an AnimationClip.".into(),
        "Save the result as a prefab next to the PSD; reuse the skeleton for other characters via Main Skeleton.".into(),
    ]);
    c
}

// ------------------------------------------------------------------ files

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpecEntry {
    pub name: String,
    pub path: String,
    #[serde(skip)]
    pub spec: Option<Anim2dSpec>,
    pub problems: Vec<String>,
    /// action → frames on disk.
    pub frames: Vec<(String, usize)>,
}

pub fn frames_on_disk(root: &Path, name: &str, action: &str) -> Vec<PathBuf> {
    let dir = root.join(frames_dir_rel(name, action));
    let mut v: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("png")) && p.file_stem().and_then(|s| s.to_str()).is_some_and(|s| s.starts_with(&format!("{action}_"))))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

pub fn list(root: &Path) -> Vec<SpecEntry> {
    let dir = root.join(SPECS_DIR);
    let mut out = vec![];
    let Ok(rd) = std::fs::read_dir(&dir) else { return out };
    let mut files: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|x| x == "toml")).collect();
    files.sort();
    for p in files {
        let name = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let rel = format!("{SPECS_DIR}/{name}.toml");
        match std::fs::read_to_string(&p).map_err(anyhow::Error::from).and_then(|t| parse(&t)) {
            Ok(spec) => {
                let frames = spec.actions.iter().map(|a| (a.name.clone(), frames_on_disk(root, &spec.name, &a.name).len())).collect();
                out.push(SpecEntry { name, path: rel, problems: validate(&spec), frames, spec: Some(spec) });
            }
            Err(e) => out.push(SpecEntry { name, path: rel, spec: None, problems: vec![format!("{e:#}")], frames: vec![] }),
        }
    }
    out
}

pub fn find(root: &Path, name: &str) -> Result<SpecEntry> {
    list(root).into_iter().find(|e| e.name == name).with_context(|| format!("no {} — create it with sprite_frames_generate {{action: new}} or the 2D animation tab", spec_rel(name)))
}

pub fn save(root: &Path, s: &Anim2dSpec) -> Result<String> {
    // a rig template may be saved before its sprites are filled in
    let problems: Vec<String> = validate(s).into_iter().filter(|p| !p.contains("sprite is missing")).collect();
    if !problems.is_empty() {
        bail!("not saved — {} problem(s):\n- {}", problems.len(), problems.join("\n- "));
    }
    let rel = spec_rel(&s.name);
    let p = root.join(&rel);
    std::fs::create_dir_all(p.parent().unwrap())?;
    std::fs::write(&p, to_toml(s)?)?;
    Ok(rel)
}

// ------------------------------------------------------------------ generation plan

/// Image size for a strip of `n` frames (multiples of 16, within the API's 3:1 / 3840 px limits).
pub fn strip_size(n: u32) -> String {
    let w = (n.max(1) * 384).clamp(1536, 3072);
    let w = w - w % 16;
    format!("{w}x1024")
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GenCall {
    pub action: String,
    /// `None` for strip mode; the frame index for per-frame mode.
    pub frame: Option<u32>,
    pub frames: u32,
    pub size: String,
    pub prompt_subject: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GenPlan {
    pub calls: Vec<GenCall>,
    /// Paid image generations this run makes (one per call).
    pub images: usize,
    pub mode: GenMode,
    pub note: String,
}

fn subject_for(spec: &Anim2dSpec, a: &Action, frame: Option<u32>) -> String {
    let desc = if a.description.trim().is_empty() { a.name.replace('_', " ") } else { a.description.trim().to_owned() };
    let style = if spec.pixel_art { " Crisp pixel art: hard edges, no anti-aliasing, no blur, the same pixel density as the reference." } else { "" };
    match frame {
        None => format!(
            "A horizontal sprite-sheet strip of exactly {n} animation frames of the SAME character as in the reference image, performing: {desc}. Frames go left to right in {n} equal-width cells, one pose per cell, evenly spaced with empty space between them, the character the same size and facing the same direction in every cell, feet on the same baseline, identical colours, outline and proportions to the reference. Side view. No ground shadow, no text, no frame numbers, no borders.{style}",
            n = a.frames
        ),
        Some(i) => format!(
            "The SAME character as in the reference image, frame {} of {} of: {desc}. One full-body pose centred in the image, the same size, facing direction, colours, outline and proportions as the reference. Side view. No ground shadow, no text, no border.{style}",
            i + 1,
            a.frames
        ),
    }
}

/// Calls needed to (re)generate `actions` (all actions when empty).
pub fn gen_plan(spec: &Anim2dSpec, actions: &[String]) -> Result<GenPlan> {
    let picked: Vec<&Action> = spec.actions.iter().filter(|a| actions.is_empty() || actions.contains(&a.name)).collect();
    if picked.is_empty() {
        bail!("no matching actions (have: {})", spec.actions.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", "));
    }
    let mut calls = vec![];
    for a in picked {
        match spec.mode {
            GenMode::Strip => calls.push(GenCall { action: a.name.clone(), frame: None, frames: a.frames, size: strip_size(a.frames), prompt_subject: subject_for(spec, a, None) }),
            GenMode::PerFrame => {
                for i in 0..a.frames {
                    calls.push(GenCall { action: a.name.clone(), frame: Some(i), frames: a.frames, size: "1024x1024".into(), prompt_subject: subject_for(spec, a, Some(i)) });
                }
            }
        }
    }
    let images = calls.len();
    Ok(GenPlan {
        calls,
        images,
        mode: spec.mode,
        note: format!("{images} paid OpenAI image generation(s) (edits endpoint with the base sprite as reference; billed per image by your OpenAI account). Raw results are kept in {SPECS_DIR}/{}/_raw/ so frames can be re-processed for free.", spec.name),
    })
}

// ------------------------------------------------------------------ processing

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessReport {
    pub action: String,
    pub frames: Vec<String>,
    pub cell: [u32; 2],
    pub pivot: [f32; 2],
    pub palette: usize,
    pub keyed_background: bool,
    #[serde(skip)]
    pub snapshot_ready: bool,
}

/// Base sprite's opaque height (target frame height when the spec sets none).
pub fn base_height(base: &RgbaImage) -> Result<u32> {
    Ok(media::opaque_bounds(base, 8).context("the base sprite has no opaque pixels")?.3)
}

/// Raw images (one strip, or one image per frame) → aligned, palette-locked frames on disk.
pub fn process_frames(root: &Path, spec: &Anim2dSpec, action: &Action, raw: &[RgbaImage], base: &RgbaImage, snapshot: Option<&Path>) -> Result<ProcessReport> {
    let mut keyed = false;
    let mut cells: Vec<RgbaImage> = if raw.len() == 1 && action.frames > 1 {
        let mut strip = raw[0].clone();
        keyed |= media::key_out_background(&mut strip, 14);
        media::split_strip(&strip, action.frames)?
    } else {
        raw.iter()
            .map(|r| {
                let mut f = r.clone();
                keyed |= media::key_out_background(&mut f, 14);
                f
            })
            .collect()
    };
    if cells.len() != action.frames as usize {
        bail!("{} image(s) for {} frames", cells.len(), action.frames);
    }
    let target = spec.frame_height.unwrap_or(base_height(base)?);
    for (i, c) in cells.iter_mut().enumerate() {
        *c = media::scale_to_height(c, target, spec.pixel_art, 8).with_context(|| format!("frame {} of {}", i + 1, action.name))?;
    }
    let aligned = media::align(&cells, spec.pivot, 8, 1)?;
    let palette = if spec.palette_lock { media::extract_palette(base, spec.palette_max as usize) } else { vec![] };
    let dir = root.join(frames_dir_rel(&spec.name, &action.name));
    std::fs::create_dir_all(&dir)?;
    let processed = tempfile::Builder::new().prefix(".processed-").tempdir_in(&dir)?;
    let mut frames = Vec::with_capacity(aligned.frames.len());
    let mut snapshot_ready = snapshot.is_some();
    for (i, frame) in aligned.frames.iter().enumerate() {
        let out = if palette.is_empty() { frame.clone() } else { media::palette_lock(frame, &palette)? };
        let relative = frame_rel(&spec.name, &action.name, i);
        let file = Path::new(&relative).file_name().context("Missing processed frame name")?;
        let private = processed.path().join(file);
        studio_media::sprite_ops::save_png(&out, &private)?;
        if let Some(snapshot) = snapshot.filter(|_| snapshot_ready) {
            if let Err(error) = std::fs::copy(&private, snapshot.join(file)) {
                tracing::warn!(%error, "Could not retain the processed frame for preview");
                snapshot_ready = false;
            }
        }
        frames.push(relative);
    }
    let outputs: Vec<_> = frames.iter().map(|frame| root.join(frame)).collect();
    let previous = frames_on_disk(root, &spec.name, &action.name);
    for file in &outputs {
        let name = file.file_name().context("Missing processed frame name")?;
        std::fs::rename(processed.path().join(name), file)?;
    }
    for obsolete in previous.into_iter().filter(|file| !outputs.contains(file)) {
        let _ = std::fs::remove_file(obsolete);
    }
    Ok(ProcessReport {
        action: action.name.clone(),
        frames,
        cell: [aligned.cell.0, aligned.cell.1],
        pivot: aligned.pivot,
        palette: palette.len(),
        keyed_background: keyed,
        snapshot_ready,
    })
}

/// Re-run alignment + palette lock from the kept raw images (free).
pub fn reprocess(root: &Path, spec: &Anim2dSpec, action: &str, snapshot: Option<&Path>) -> Result<ProcessReport> {
    let a = spec.actions.iter().find(|x| x.name == action).with_context(|| format!("no action `{action}`"))?;
    let base = studio_media::sprite_ops::load(&root.join(&spec.base))?;
    let strip = root.join(raw_rel(&spec.name, action, 0));
    let raw: Vec<RgbaImage> = if strip.is_file() {
        vec![studio_media::sprite_ops::load(&strip)?]
    } else {
        (1..=a.frames as usize).map(|i| studio_media::sprite_ops::load(&root.join(raw_rel(&spec.name, action, i)))).collect::<Result<_>>().with_context(|| format!("no raw images for `{action}` — generate it first"))?
    };
    process_frames(root, spec, a, &raw, &base, snapshot)
}

/// Generate one action with the API (blocking), keep the raw image(s) + provenance, then process.
pub fn generate_action(root: &Path, spec: &Anim2dSpec, action: &str, key: &str, model: &str, quality: &str, style: Option<&studio_media::imagegen::StyleHints>, snapshot: Option<&Path>) -> Result<ProcessReport> {
    use studio_media::{imageedit, imagegen};
    let plan = gen_plan(spec, &[action.to_owned()])?;
    let a = spec.actions.iter().find(|x| x.name == action).unwrap();
    let base_path = root.join(&spec.base);
    let base_png = std::fs::read(&base_path).with_context(|| format!("read the base sprite {}", spec.base))?;
    let base = image::load_from_memory(&base_png)?.to_rgba8();
    let mut raws = vec![];
    for (i, call) in plan.calls.iter().enumerate() {
        let prompt = imagegen::build_prompt(imagegen::Purpose::Sprite, &call.prompt_subject, style, true, false);
        let req = imageedit::EditRequest { model: model.into(), prompt: prompt.clone(), references: vec![base_png.clone()], size: call.size.clone(), count: 1, quality: quality.into(), transparent: true };
        let g = imageedit::edit(&req, key)?;
        let rel = if call.frame.is_none() { raw_rel(&spec.name, action, 0) } else { raw_rel(&spec.name, action, i + 1) };
        let abs = root.join(&rel);
        std::fs::create_dir_all(abs.parent().unwrap())?;
        std::fs::write(&abs, &g.png[0])?;
        let prov = json!({
            "generator": "openai-images-edits", "endpoint": imageedit::ENDPOINT, "model": g.model.clone().unwrap_or_else(|| model.into()),
            "prompt": prompt, "reference": spec.base, "size": call.size, "quality": quality, "action": action, "frame": call.frame,
            "date": crate::db::now_ms(),
            "license": "AI-generated with the OpenAI Images API under the account holder's OpenAI terms; no third-party asset license",
        });
        std::fs::write(abs.with_extension("provenance.json"), serde_json::to_vec_pretty(&prov)?)?;
        raws.push(image::load_from_memory(&g.png[0])?.to_rgba8());
    }
    process_frames(root, spec, a, &raws, &base, snapshot)
}

// ------------------------------------------------------------------ spritesheet

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetFrame {
    pub name: String,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub unity_rect: [u32; 4],
    /// Unity sprite pivot (0..1, bottom-left origin).
    pub pivot: [f32; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetAnimation {
    pub name: String,
    pub fps: f32,
    #[serde(rename = "loop")]
    pub looping: bool,
    /// Frame names in play order (holds expanded).
    pub frames: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetDoc {
    pub version: u32,
    pub name: String,
    pub image: String,
    pub width: u32,
    pub height: u32,
    pub pixels_per_unit: f32,
    pub filter_mode: String,
    pub frames: Vec<SheetFrame>,
    pub animations: Vec<SheetAnimation>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackReport {
    pub sheet: String,
    pub json: String,
    pub width: u32,
    pub height: u32,
    pub frames: usize,
    pub animations: usize,
}

/// (action, frame names, mean pivot in px, frame cell size) gathered before packing.
type ActionFrames<'a> = (&'a Action, Vec<String>, (f32, f32), (u32, u32));

/// Pack every action's frames into `<out_dir>/<Name>_sheet.png` + `<Name>_sheet.json`.
pub fn pack_sheet(root: &Path, spec: &Anim2dSpec, out_dir_rel: &str) -> Result<(PackReport, SheetDoc)> {
    pack_sheet_to(root, spec, root, out_dir_rel)
}

/// Pack from the role checkout into a private output root without copying the
/// source frames. The report paths stay relative to the output root.
pub fn pack_sheet_to(root: &Path, spec: &Anim2dSpec, output_root: &Path, out_dir_rel: &str) -> Result<(PackReport, SheetDoc)> {
    let mut named = vec![];
    let mut per_action: Vec<ActionFrames> = vec![];
    for a in &spec.actions {
        let files = frames_on_disk(root, &spec.name, &a.name);
        if files.is_empty() {
            continue;
        }
        let mut names = vec![];
        let mut anchors = vec![];
        let mut size = (0, 0);
        for f in &files {
            let img = studio_media::sprite_ops::load(f)?;
            let n = f.file_stem().unwrap().to_string_lossy().into_owned();
            if let Some(an) = media::anchor(&img, spec.pivot, 8) {
                anchors.push(an);
            }
            size = (size.0.max(img.width()), size.1.max(img.height()));
            names.push(n.clone());
            named.push((n, img));
        }
        let k = anchors.len().max(1) as f32;
        let mean = (anchors.iter().map(|a| a.0).sum::<f32>() / k, anchors.iter().map(|a| a.1).sum::<f32>() / k);
        per_action.push((a, names, mean, size));
    }
    if named.is_empty() {
        bail!("no frames on disk for {} — generate (or add) frames first", spec.name);
    }
    let opts = GridPack { padding: spec.pack.padding, extrude: spec.pack.extrude, power_of_two: spec.pack.power_of_two, columns: spec.pack.columns, max_size: 8192 };
    let (sheet, rects) = media::pack_grid(&named, &opts)?;
    let cell_w = rects[0].w;
    let cell_h = rects[0].h;
    let mut frames = vec![];
    let mut animations = vec![];
    for (a, names, anchor, size) in &per_action {
        // frames are bottom-centred in the shared cell by the packer: shift the action's anchor
        let ox = (cell_w - size.0) / 2;
        let oy = cell_h - size.1;
        let pivot = [((ox as f32 + anchor.0) / cell_w as f32 * 1000.0).round() / 1000.0, ((1.0 - (oy as f32 + anchor.1) / cell_h as f32) * 1000.0).round() / 1000.0];
        for n in names {
            let r = rects.iter().find(|r| &r.name == n).unwrap();
            frames.push(SheetFrame { name: n.clone(), x: r.x, y: r.y, w: r.w, h: r.h, unity_rect: r.unity_rect, pivot });
        }
        let mut order = vec![];
        for (i, n) in names.iter().enumerate() {
            for _ in 0..a.hold(i) {
                order.push(n.clone());
            }
        }
        animations.push(SheetAnimation { name: a.name.clone(), fps: a.fps, looping: a.looping, frames: order });
    }
    let image_name = format!("{}_sheet.png", spec.name);
    let doc = SheetDoc {
        version: 1,
        name: spec.name.clone(),
        image: image_name.clone(),
        width: sheet.width(),
        height: sheet.height(),
        pixels_per_unit: spec.pixels_per_unit,
        filter_mode: if spec.pixel_art { "point".into() } else { "bilinear".into() },
        frames,
        animations,
    };
    let out_dir = output_root.join(out_dir_rel);
    std::fs::create_dir_all(&out_dir)?;
    let png_rel = format!("{}/{image_name}", out_dir_rel.trim_end_matches('/'));
    let json_rel = format!("{}/{}_sheet.json", out_dir_rel.trim_end_matches('/'), spec.name);
    studio_media::sprite_ops::save_png(&sheet, &output_root.join(&png_rel))?;
    std::fs::write(output_root.join(&json_rel), serde_json::to_vec_pretty(&doc)?)?;
    Ok((PackReport { sheet: png_rel, json: json_rel, width: doc.width, height: doc.height, frames: doc.frames.len(), animations: doc.animations.len() }, doc))
}

/// Bridge plan for `spritesheet_import` (sheet must be an imported `Assets/…png`).
pub fn import_plan(doc: &SheetDoc, sheet_asset: &str, clips_folder: &str, controller: Option<&str>) -> Result<Value> {
    if !sheet_asset.starts_with("Assets/") || !sheet_asset.to_ascii_lowercase().ends_with(".png") {
        bail!("the sheet must be an imported Assets/…png (accept it in review or use the app's Import)");
    }
    if !clips_folder.starts_with("Assets/") {
        bail!("clipsFolder must be under Assets/");
    }
    if let Some(c) = controller {
        if !c.starts_with("Assets/") || !c.ends_with(".controller") {
            bail!("controller must be an Assets/…controller path");
        }
    }
    Ok(json!({
        "sheet": sheet_asset,
        "rects": doc.frames.iter().map(|f| json!({"name": f.name, "x": f.x, "y": f.y, "w": f.w, "h": f.h, "pivot": f.pivot})).collect::<Vec<_>>(),
        "pixelsPerUnit": doc.pixels_per_unit,
        "filterMode": doc.filter_mode,
        "animations": doc.animations,
        "clipsFolder": clips_folder.trim_end_matches('/'),
        "controllerPath": controller,
        "name": doc.name,
    }))
}

/// Bridge plan for `rig2d_setup` (cut-out mode).
pub fn rig_plan(spec: &Anim2dSpec, rig: &RigSpec, prefab: &str) -> Result<Value> {
    let problems = validate_rig(rig);
    if !problems.is_empty() {
        bail!("rig problems:\n- {}", problems.join("\n- "));
    }
    if rig.mode != RigMode::Cutout {
        bail!("only cut-out rigs are built automatically; skeletal rigs follow the checklist");
    }
    if !prefab.starts_with("Assets/") || !prefab.ends_with(".prefab") {
        bail!("prefab must be an Assets/…prefab path");
    }
    let ppu = spec.pixels_per_unit;
    Ok(json!({
        "name": spec.name,
        "prefab": prefab,
        "pixelsPerUnit": ppu,
        "parts": rig.parts.iter().map(|p| json!({
            "name": p.name, "sprite": p.sprite, "parent": p.parent, "joint": p.joint,
            "position": [p.position[0] / ppu, p.position[1] / ppu], "order": p.order,
        })).collect::<Vec<_>>(),
    }))
}

/// Packages present in `Packages/manifest.json`.
pub fn has_package(root: &Path, id: &str) -> bool {
    std::fs::read_to_string(root.join("Packages/manifest.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).is_some_and(|v| v["dependencies"].get(id).is_some())
}

// ------------------------------------------------------------------ studio

fn bridge_for(s: &Studio) -> UnityBridge {
    let cfg = s.config();
    let mut b = UnityBridge::new(&s.paths.root, cfg.unity.editor_path.clone());
    b.eval_cli = cfg.unity.eval_cli.clone();
    b
}

fn studio_opts(secs: u64) -> CallOptions {
    CallOptions { timeout: Duration::from_secs(secs), role: "studio".into(), allow_batch: false }
}

impl Studio {
    pub fn anim2d_specs(&self) -> Vec<SpecEntry> {
        list(&self.paths.root)
    }

    /// Slice an imported sheet and create its clips (+ Animator states) in the open Editor.
    pub async fn anim2d_import(&self, plan: Value) -> Result<Value> {
        let b = bridge_for(self);
        if !b.is_online() {
            bail!("open the project in Unity first — sheets are imported in the Editor");
        }
        let r = b.call("spritesheet_import", plan, &studio_opts(180)).await?.into_result()?;
        self.log(Level::Info, "anim2d", format!("imported {} ({} clip(s))", r["sheet"], r["clips"].as_array().map(|c| c.len()).unwrap_or(0)));
        Ok(r)
    }

    /// Review or install clips from a Forge receipt through the attached Editor.
    pub async fn anim2d_reviewed_install(
        &self,
        origin: crate::review::forge::Origin,
        receipt: crate::review::ImportReceipt,
        controller: bool,
        expected: Option<String>,
    ) -> Result<Value> {
        let b = bridge_for(self);
        if !b.is_online() {
            bail!("Open this project in Unity to review the sprite sheet importer");
        }
        let root = self.paths.root.clone();
        let mut input = tokio::task::spawn_blocking(move || {
            crate::review::forge::reviewed_sheet_inputs(&root, &origin, &receipt, controller)
        }).await??;
        let applying = expected.is_some();
        if let Some(token) = expected {
            input["op"] = json!("apply");
            input["expected"] = json!(token);
        } else {
            input["op"] = json!("review");
        }
        let result = b.call("sprite_sheet_install_reviewed", input, &studio_opts(90)).await?.into_result()?;
        if applying {
            self.log(Level::Info, "anim2d", format!("Installed approved sprite sheet {}", result["sheet"]));
        }
        Ok(result)
    }

    pub async fn anim2d_role_sheet_install(
        &self,
        id: i64,
        revision: i64,
        controller: bool,
        expected: Option<String>,
    ) -> Result<Value> {
        const COMMAND: &str = "sprite_sheet_install_role_reviewed";
        let session = crate::editor_session::EditorSession::attach(&self.paths.root).await?;
        anyhow::ensure!(session.supports(COMMAND), "Update AgentBridge in Unity to install workflow sheets");
        let root = self.paths.root.clone();
        let db = self.db.clone();
        let mut input = tokio::task::spawn_blocking(move || {
            crate::review::forge::reviewed_role_sheet_inputs(&root, &db, id, revision, controller)
        }).await??;
        if let Some(token) = expected {
            input["op"] = json!("apply");
            input["expected"] = json!(token);
        } else {
            input["op"] = json!("review");
        }
        session.request(COMMAND, input).await
    }

    pub async fn anim2d_rig(&self, plan: Value) -> Result<Value> {
        let b = bridge_for(self);
        if !b.is_online() {
            bail!("open the project in Unity first — rigs are built in the Editor");
        }
        let r = b.call("rig2d_setup", plan, &studio_opts(120)).await?.into_result()?;
        self.log(Level::Info, "anim2d", format!("rig prefab {}", r["prefab"]));
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn block(cw: u32, ch: u32, x: u32, y: u32, w: u32, h: u32) -> RgbaImage {
        let mut img = RgbaImage::new(cw, ch);
        for yy in y..y + h {
            for xx in x..x + w {
                img.put_pixel(xx, yy, Rgba([30, 120, 200, 255]));
            }
        }
        img
    }

    #[test]
    fn spec_round_trip_and_validation() {
        let s = new_spec("Hero", "_Staging/i1/sprites/Hero.png", &["idle", "walk", "attack"]);
        assert!(validate(&s).is_empty(), "{:?}", validate(&s));
        let t = to_toml(&s).unwrap();
        assert!(t.contains("[[action]]") && t.contains("loop = true"));
        assert_eq!(parse(&t).unwrap(), s);
        let mut bad = s.clone();
        bad.name = "9lives".into();
        bad.actions[0].frames = 0;
        bad.actions[1].name = "Walk".into();
        bad.actions.push(bad.actions[2].clone());
        bad.import_dir = "Art/".into();
        bad.actions[2].holds = vec![0];
        let p = validate(&bad);
        for needle in ["must start with a letter", "frames must be 1..24", "lower_snake_case", "duplicate action", "import_dir", "holds must be"] {
            assert!(p.iter().any(|x| x.contains(needle)), "{needle}: {p:?}");
        }
        let a = Action { holds: vec![2, 1, 3], ..action_preset("walk").unwrap() };
        assert_eq!((a.hold(0), a.hold(2), a.hold(7)), (2, 3, 3), "last hold repeats");
        assert_eq!(Action::default().hold(4), 1);
    }

    #[test]
    fn plans_count_paid_images_and_sizes_fit_the_api() {
        let mut s = new_spec("Hero", "_Staging/i1/sprites/Hero.png", &["idle", "walk"]);
        let p = gen_plan(&s, &[]).unwrap();
        assert_eq!(p.images, 2);
        assert!(p.calls[1].prompt_subject.contains("exactly 8 animation frames") && p.calls[1].prompt_subject.contains("pixel art"));
        for n in 1..=MAX_FRAMES {
            studio_media::imagegen::validate_size(&strip_size(n)).unwrap();
        }
        assert_eq!(strip_size(8), "3072x1024");
        s.mode = GenMode::PerFrame;
        let p = gen_plan(&s, &["walk".into()]).unwrap();
        assert_eq!(p.images, 8);
        assert_eq!(p.calls[3].frame, Some(3));
        assert!(p.calls[3].prompt_subject.contains("frame 4 of 8"));
        assert!(gen_plan(&s, &["fly".into()]).is_err());
    }

    #[test]
    fn processing_strip_to_aligned_palette_locked_frames() {
        let root = tempfile::tempdir().unwrap();
        let spec = Anim2dSpec { actions: vec![Action { name: "walk".into(), frames: 4, ..Default::default() }], ..new_spec("Fox", "base.png", &[]) };
        // base sprite: 10 px tall body
        let base = block(16, 16, 3, 3, 6, 10);
        // a 4-frame strip on an opaque white background, each body 20 px tall at varying x/y
        let mut strip = RgbaImage::from_pixel(160, 40, Rgba([255, 255, 255, 255]));
        for (i, (x, y)) in [(5u32, 10u32), (12, 15), (8, 5), (20, 18)].iter().enumerate() {
            for yy in *y..*y + 20 {
                for xx in (i as u32 * 40 + x)..(i as u32 * 40 + x + 12) {
                    strip.put_pixel(xx, yy, Rgba([33, 118, 201, 255]));
                }
            }
        }
        let r = process_frames(root.path(), &spec, &spec.actions[0], &[strip], &base, None).unwrap();
        assert_eq!(r.frames.len(), 4);
        assert!(r.keyed_background);
        let mut bottoms = vec![];
        for f in &r.frames {
            let img = studio_media::sprite_ops::load(&root.path().join(f)).unwrap();
            let (_, by, _, bh) = media::opaque_bounds(&img, 8).unwrap();
            assert_eq!(bh, 10, "scaled to the base sprite height");
            bottoms.push(by + bh);
            let c = img.pixels().find(|p| p[3] > 0).unwrap();
            assert_eq!([c[0], c[1], c[2]], [30, 120, 200], "palette-locked to the base");
        }
        assert!(bottoms.windows(2).all(|w| w[0] == w[1]), "same baseline: {bottoms:?}");
        assert_eq!(frames_on_disk(root.path(), "Fox", "walk").len(), 4);
        // pack: one sheet, per-frame pivots at the feet
        let (rep, doc) = pack_sheet(root.path(), &spec, "out").unwrap();
        assert_eq!((rep.frames, rep.animations), (4, 1));
        assert!(root.path().join(&rep.sheet).is_file() && root.path().join(&rep.json).is_file());
        let f0 = &doc.frames[0];
        assert!((f0.pivot[0] - 0.5).abs() < 0.08 && f0.pivot[1] < 0.2, "{:?}", f0.pivot);
        assert_eq!(doc.animations[0].frames, vec!["walk_01", "walk_02", "walk_03", "walk_04"]);
        assert_eq!(doc.filter_mode, "point");
        let back: SheetDoc = serde_json::from_slice(&std::fs::read(root.path().join(&rep.json)).unwrap()).unwrap();
        assert_eq!(back, doc);
        // import plan
        let plan = import_plan(&doc, "Assets/_Project/Art/Sprites/Fox/Fox_sheet.png", "Assets/_Project/Art/Animations/Fox", Some("Assets/_Project/Art/Animations/Fox/Fox.controller")).unwrap();
        assert_eq!(plan["rects"].as_array().unwrap().len(), 4);
        assert_eq!(plan["animations"][0]["loop"], true);
        assert!(import_plan(&doc, "_Staging/x.png", "Assets/A", None).is_err());
        assert!(import_plan(&doc, "Assets/a.png", "Assets/A", Some("A.controller")).is_err());
    }

    #[test]
    fn holds_expand_in_the_sheet_animation() {
        let root = tempfile::tempdir().unwrap();
        let spec = Anim2dSpec { actions: vec![Action { name: "idle".into(), frames: 2, holds: vec![3, 1], looping: false, ..Default::default() }], ..new_spec("Cat", "b.png", &[]) };
        for i in 0..2 {
            studio_media::sprite_ops::save_png(&block(8, 8, 2, 2, 4, 6), &root.path().join(frame_rel("Cat", "idle", i))).unwrap();
        }
        let (_, doc) = pack_sheet(root.path(), &spec, "o").unwrap();
        assert_eq!(doc.animations[0].frames, vec!["idle_01", "idle_01", "idle_01", "idle_02"]);
        assert!(!doc.animations[0].looping);
        assert!(pack_sheet(root.path(), &new_spec("Nobody", "b.png", &["walk"]), "o").is_err());
    }

    #[test]
    fn rigs_validate_and_plan() {
        let mut spec = new_spec("Hero", "b.png", &["idle"]);
        let mut rig = humanoid_template();
        assert!(validate_rig(&rig).iter().all(|p| p.contains("sprite is missing")), "{:?}", validate_rig(&rig));
        for p in rig.parts.iter_mut() {
            p.sprite = format!("Assets/_Project/Art/Hero/{}.png", p.name);
        }
        assert!(validate_rig(&rig).is_empty());
        spec.rig = Some(rig.clone());
        let plan = rig_plan(&spec, &rig, "Assets/_Project/Art/Hero/Hero_Rig.prefab").unwrap();
        assert_eq!(plan["parts"].as_array().unwrap().len(), 10);
        assert_eq!(plan["parts"][1]["position"][1], serde_json::json!(22.0 / 32.0));
        assert!(rig_plan(&spec, &rig, "Hero.prefab").is_err());
        let mut loop_rig = rig.clone();
        loop_rig.parts[0].parent = "Head".into();
        let p = validate_rig(&loop_rig);
        assert!(p.iter().any(|x| x.contains("exactly one root")) && p.iter().any(|x| x.contains("loops")), "{p:?}");
        let mut orphan = rig.clone();
        orphan.parts[2].parent = "Tail".into();
        assert!(validate_rig(&orphan).iter().any(|x| x.contains("`Tail` is not a part")));
        let sk = RigSpec { mode: RigMode::Skeletal, psd: "Assets/Hero.psb".into(), parts: vec![] };
        assert!(validate_rig(&sk).is_empty());
        assert!(rig_plan(&spec, &sk, "Assets/a.prefab").is_err());
        let c = skeletal_checklist("Assets/Hero.psb", false, true);
        assert!(c[0].contains("com.unity.2d.animation") && c.iter().any(|x| x.contains("Auto Weights")) && !c.iter().any(|x| x.contains("psdimporter")));
    }

    #[test]
    fn listing_and_saving() {
        let root = tempfile::tempdir().unwrap();
        let s = new_spec("Hero", "_Staging/i/sprites/Hero.png", &["walk"]);
        assert_eq!(save(root.path(), &s).unwrap(), "Design/anim2d/Hero.toml");
        std::fs::write(root.path().join("Design/anim2d/Broken.toml"), "name = 3").unwrap();
        let l = list(root.path());
        assert_eq!(l.len(), 2);
        assert!(l[0].spec.is_none() && !l[0].problems.is_empty());
        assert_eq!(l[1].frames, vec![("walk".to_string(), 0)]);
        assert!(find(root.path(), "Hero").is_ok() && find(root.path(), "Nope").is_err());
        assert!(save(root.path(), &Anim2dSpec { name: "Bad".into(), ..Default::default() }).is_err());
        std::fs::create_dir_all(root.path().join("Packages")).unwrap();
        std::fs::write(root.path().join("Packages/manifest.json"), r#"{"dependencies":{"com.unity.2d.animation":"10.1.1"}}"#).unwrap();
        assert!(has_package(root.path(), "com.unity.2d.animation") && !has_package(root.path(), "com.unity.2d.psdimporter"));
    }
}
