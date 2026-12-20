//! Asset Forge: one-click, well-specified asset requests (props, characters
//! with animation sets, environment kits, UI screens, sprites, SFX packs,
//! music loops) so nobody has to remember budgets, folders or tool names.

use super::{StudioApp, Tab};
use crate::widgets::{button, primary, section, theme::*, TextInput};
use gpui::{div, prelude::*, rgb, Context, Entity, SharedString};
use std::collections::BTreeSet;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ForgeKind {
    Prop,
    ImageTo3d,
    Character,
    EnvironmentKit,
    UiScreen,
    SpriteSet,
    SfxPack,
    RetroSfx,
    MusicLoop,
    Material,
    LevelBlockout,
    Feature,
}

pub const KINDS: &[(ForgeKind, &str)] = &[
    (ForgeKind::Prop, "3D prop"),
    (ForgeKind::ImageTo3d, "Image → 3D model (Tripo)"),
    (ForgeKind::Character, "Character + animations"),
    (ForgeKind::EnvironmentKit, "Modular environment kit"),
    (ForgeKind::UiScreen, "UI screen / HUD"),
    (ForgeKind::SpriteSet, "Sprites / icons"),
    (ForgeKind::SfxPack, "SFX pack"),
    (ForgeKind::RetroSfx, "Retro / UI SFX (instant, no API key)"),
    (ForgeKind::MusicLoop, "Music loop"),
    (ForgeKind::Material, "PBR material / skybox (free CC0)"),
    (ForgeKind::LevelBlockout, "Level greybox (blockout)"),
    (ForgeKind::Feature, "Full gameplay feature"),
];

pub const CLIPS: &[&str] = &["Idle", "Walk", "Run", "Jump", "Fall", "Land", "Attack_01", "Attack_02", "Hit", "Death", "Interact"];

pub struct ForgeState {
    pub name: Entity<TextInput>,
    pub desc: Entity<TextInput>,
    pub kind: ForgeKind,
    pub clips: BTreeSet<&'static str>,
    pub hero: bool,
}

impl ForgeState {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        Self {
            name: cx.new(|cx| TextInput::new(cx, "Name (e.g. Rusty Lantern, Forest Ranger, Pause Menu)", false)),
            desc: cx.new(|cx| TextInput::new(cx, "Describe it: look, mood, gameplay use, any must-haves…", true)),
            kind: ForgeKind::Prop,
            clips: ["Idle", "Walk", "Run"].into_iter().collect(),
            hero: false,
        }
    }
}

pub(super) fn prop_budget(hero: bool) -> studio_mesh::AuditBudget {
    use studio_mesh::{AssetTier, AuditBudget};
    AuditBudget::for_tier(if hero { AssetTier::Hero } else { AssetTier::Prop })
}

/// Build a fully specified request (prompt + routing labels) for a kind.
pub fn build_prompt(kind: ForgeKind, name: &str, desc: &str, clips: &BTreeSet<&str>, hero: bool) -> (String, Vec<String>) {
    let name = if name.trim().is_empty() { "Untitled" } else { name.trim() };
    let common = "Follow the STYLE_BIBLE. Stage everything under _Staging/<idea-id>/<kind>/, run the automated checks, then call submit_for_review for every file.";
    let budget = prop_budget(hero);
    let (body, labels) = match kind {
        ForgeKind::Prop => (
            format!("Create a 3D model prop: **{name}**. {desc}\nBudget: {} ≤ {} tris, ≤ {} materials, textures ≤ {}², UVs unwrapped. Pivot bottom-center at (0,0,0), scale (1,1,1), 1 unit = 1 m, +Z forward. Export .fbx (or .glb). First try asset_library_search (free CC0 + your own packs) and adapt a match; use blender_batch (unity_fbx_export, decimate_lods) for Unity-ready FBX and LODs. Run mesh_budget_and_rig_auditor (tier {}) and style_bible_checker before submitting.",
                if hero { "Hero" } else { "Prop" }, budget.max_tris.unwrap(), budget.max_materials.unwrap(), budget.max_texture_px.unwrap(), if hero { "hero" } else { "prop" }),
            vec!["art".to_string()],
        ),
        ForgeKind::Character => {
            let list: Vec<&str> = clips.iter().copied().collect();
            (
                format!("Create a rigged 3D character model: **{name}**. {desc}\nModel: Character < 20k tris, Unity Humanoid-compatible skeleton (Hips/Spine/Chest/Neck/Head, arms, legs), T-pose bind, pivot at the feet, 1 unit = 1 m, +Z forward.\nAnimations — one .fbx clip each, 30 fps, in-place unless noted: {}. Loop clips (Idle/Walk/Run) must have matching first/last frames. Render contact sheets with animation_contact_sheet_renderer for every clip and submit each clip separately.",
                    list.join(", ")),
                vec!["art".to_string()],
            )
        }
        ForgeKind::EnvironmentKit => (
            format!("Create a modular 3D environment kit: **{name}**. {desc}\nPieces snap to a 2 m × 2 m grid (walls 2×3 m, floors 2×2 m, corners, doorway, window, stairs), Environment < 10k tris per piece, shared trim-sheet material, pivots on grid corners, simple collision meshes (UCX_ prefix). One .fbx per piece. Search asset_library_search for CC0 textures/trim sheets first; export with blender_batch unity_fbx_export and generate _LOD1/_LOD2 with decimate_lods."),
            vec!["art".to_string()],
        ),
        ForgeKind::UiScreen => (
            format!("Create a UI Toolkit screen: **{name}**. {desc}\nAuthor .uxml + .uss with flex layout only (no hardcoded pixel positions), design tokens from the existing .uss (--color-primary, --font-header), every visible string as a localization key. Verify with ui_resolution_matrix_renderer at 1080p, 4K, 21:9 and 16:10 — no overlaps or clipping — then submit both files."),
            vec!["art".to_string()],
        ),
        ForgeKind::SpriteSet => (
            format!("Create a 2D sprite / icon set: **{name}**. {desc}\nPower-of-two atlas-friendly sizes, transparent padding, 9-slice borders where it is a panel, optimized PNGs (oxipng). Use sprite_tool (pixelate / quantize_palette to the style-bible palette, outline, pack_atlas for animation frames) and check each with style_bible_checker, then submit each sprite."),
            vec!["art".to_string()],
        ),
        ForgeKind::SfxPack => (
            format!("Create a sound effects pack: **{name}**. {desc}\nShort SFX as .wav, 2–4 variations each for randomization. Master every file with audio_batch_master (kind sfx → -18 LUFS, -1 dBTP, trimmed silence) and submit the mastered files. After acceptance, wire a SoundBank ScriptableObject with unity_create_asset."),
            vec!["audio".to_string()],
        ),
        ForgeKind::RetroSfx => (
            format!("Create a retro / UI sound effects set: **{name}**. {desc}\nUse sfx_generate (presets: pickup, coin, laser, shoot, explosion, powerup, hit, hurt, jump, blip, select, click, footstep, whoosh, ui_confirm, ui_back) with 3 variations each and a fixed seed so results are reproducible; it masters the takes too. Only submit takes whose gate check passes."),
            vec!["audio".to_string()],
        ),
        ForgeKind::Material => (
            format!("Find and prepare a free CC0 PBR material or HDRI skybox: **{name}**. {desc}\nUse asset_library_search (Poly Haven, ambientCG) and asset_library_fetch at 1k–2k (license sidecar + Docs/CREDITS.md are written for you). Fetch the full map set (albedo, normal, roughness/metallic, AO) and submit each map; after acceptance the import presets set sRGB/normal/linear/cubemap correctly. Then build the material with unity_create_material."),
            vec!["art".to_string()],
        ),
        ForgeKind::LevelBlockout => (
            format!("Greybox a playable level: **{name}**. {desc}\nDesign it as an ASCII grid (legend: # wall, . floor, = platform, S spawn, P pickup, E enemy, G goal, ^ hazard) and build it with unity_blockout into Assets/_Project/Scenes/{name}.unity. If a starter kit is installed, add its player with unity_starter_scene. Playtest with unity_play_mode + unity_screenshot, iterate on the layout (sight lines, pacing, jump distances), then run unity_compile and unity_console until clean. Code and scene work only — no art."),
            vec!["code".to_string(), "level".to_string()],
        ),
        ForgeKind::MusicLoop => (
            format!("Create a seamless music loop: **{name}**. {desc}\nExport .ogg, master with audio_batch_master (kind music → -14 LUFS, loop crossfade on) and verify the loop seam, then submit."),
            vec!["audio".to_string()],
        ),
        ForgeKind::Feature => (format!("Implement a gameplay feature: **{name}**. {desc}"), vec!["feature".to_string()]),
        ForgeKind::ImageTo3d => return super::img3d::build_img3d_prompt(name, desc, &super::img3d::Img3dOptions::default()),
    };
    (format!("{body}\n\n{common}"), labels)
}

impl StudioApp {
    pub(super) fn forge_tab(&mut self, cx: &mut Context<Self>, short_pane: Option<f32>) -> impl IntoElement {
        if self.editor_visible() {
            if let Some(panel) = self.variant_panel(cx, short_pane) { return panel; }
        }
        let sections = self.nav.sections.clone();
        let wide = self.nav.window_width >= 1200.;
        let kind = self.forge.kind;
        let attachments = self.attachments.clone();
        let mut kinds = vec![];
        for (k, label) in KINDS.iter().copied() {
            kinds.push(button(SharedString::from(format!("fk-{label}")), label, if k == kind { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.forge.kind = k;
                cx.notify();
            })));
        }
        let mut clip_chips = vec![];
        if kind == ForgeKind::Character {
            for c in CLIPS.iter().copied() {
                let on = self.forge.clips.contains(c);
                clip_chips.push(button(SharedString::from(format!("clip-{c}")), format!("{}{c}", if on { "● " } else { "○ " }), if on { WARN } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                    if !this.forge.clips.remove(c) {
                        this.forge.clips.insert(c);
                    }
                    cx.notify();
                })));
            }
        }
        let hero = self.forge.hero;
        let img3d_opts = (kind == ForgeKind::ImageTo3d).then(|| self.img3d_options(cx));
        let img3d_jobs = self.img3d_jobs(cx);
        div()
            .flex()
            .flex_col()
            .gap_3()
            .when(self.editor_visible(), |d| d.child(self.variant_sources(cx)))
            .child(crate::app::desk::pair(wide,
                sections.panel("Asset brief")
                .when(self.editor_visible(), |d| d.child(button("forge-outputs", "Preview outputs and compare variants", ACCENT)
                    .on_click(cx.listener(|s,_,_,cx| s.editor_command(super::editor::shortcuts::Command::Page(Tab::Review),cx)))))
                .child(div().flex().flex_wrap().gap_1().children(kinds))
                .child(crate::app::desk::caption("Asset name"))
                .child(self.forge.name.clone())
                .child(crate::app::desk::caption("Description"))
                .child(self.forge.desc.clone())
                .when(kind == ForgeKind::Character, |d| d.child(section("ANIMATION CLIPS")).child(div().flex().flex_wrap().gap_1().children(clip_chips)))
                .when(kind == ForgeKind::Prop, |d| {
                d.child(button("hero", if hero { "● Hero asset (50k tris, 4K textures)" } else { "○ Hero asset (50k tris, 4K textures)" }, ACCENT).on_click(cx.listener(|this, _, _, cx| {
                    this.forge.hero = !this.forge.hero;
                    cx.notify();
                })))
            })
                .children(img3d_opts),
                sections.panel("References")
                .when(attachments.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("Drop PNG or JPG references here.")))
                .child(div().flex().flex_wrap().gap_1().children(attachments.iter().enumerate().map(|(i, p)| {
                button(("att", i as u64), format!("✕ {}", p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()), MUTED).on_click(cx.listener(move |this, _, _, cx| {
                    if i < this.attachments.len() {
                        let removed = this.attachments.remove(i);
                        this.close_request_preview_for(&removed, cx);
                    }
                    cx.notify();
                }))
            })))
                .when(!attachments.is_empty(), |d| {
                d.child(button("tostyle", "Add these to the Style Bible references", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                    let Some(s) = this.backend.studio() else { return };
                    let dir = s.paths.root.join(".gamedev-agent/style-bible");
                    let mut n = 0;
                    for p in &this.attachments {
                        if let Some(name) = p.file_name() {
                            if std::fs::create_dir_all(&dir).is_ok() && std::fs::copy(p, dir.join(name)).is_ok() {
                                n += 1;
                            }
                        }
                    }
                    this.backend.log(studio_core::events::Level::Info, "style", format!("added {n} reference image(s) to {} — commit the studio bundle so agents see them", dir.display()));
                    this.scan_toolchain();
                    cx.notify();
                })))
            })))
            .child(sections.panel("Create asset")
                .child(
                div().flex().gap_2().child(primary("forge-go", "Generate", OK).on_click(cx.listener(|this, _, _, cx| {
                    let name = this.forge.name.read(cx).text.clone();
                    let desc = this.forge.desc.read(cx).text.clone();
                    if this.forge.kind == ForgeKind::ImageTo3d && !this.img3d_ready() {
                        cx.notify();
                        return;
                    }
                    let (prompt, labels) = if this.forge.kind == ForgeKind::ImageTo3d {
                        let n = if name.trim().is_empty() { "Untitled" } else { name.trim() };
                        super::img3d::build_img3d_prompt(n, &desc, &this.img3d.opts)
                    } else {
                        build_prompt(this.forge.kind, &name, &desc, &this.forge.clips, this.forge.hero)
                    };
                    this.forge.name.update(cx, |t, _| t.text.clear());
                    this.forge.desc.update(cx, |t, _| t.text.clear());
                    this.submit_with_attachments(prompt, labels, cx);
                    this.tab = Tab::Blueprint;
                })))
                .child(button("forge-queue", "+ Add to backlog", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                    let Some(s) = this.backend.studio() else { return };
                    let name = this.forge.name.read(cx).text.clone();
                    let desc = this.forge.desc.read(cx).text.clone();
                    if this.forge.kind == ForgeKind::ImageTo3d && !this.img3d_ready() {
                        cx.notify();
                        return;
                    }
                    let (prompt, labels) = if this.forge.kind == ForgeKind::ImageTo3d {
                        let n = if name.trim().is_empty() { "Untitled" } else { name.trim() };
                        super::img3d::build_img3d_prompt(n, &desc, &this.img3d.opts)
                    } else {
                        build_prompt(this.forge.kind, &name, &desc, &this.forge.clips, this.forge.hero)
                    };
                    let refs = std::mem::take(&mut this.attachments);
                    this.retire_request_preview(cx);
                    match s.enqueue(&prompt, &labels, &refs, this.backlog_priority) {
                        Ok(id) => this.backend.log(studio_core::events::Level::Info, "backlog", format!("queued #{id} — the autopilot (Backlog tab) will run it")),
                        Err(e) => this.backend.log(studio_core::events::Level::Error, "backlog", format!("{e:#}")),
                    }
                    this.forge.name.update(cx, |t, _| t.text.clear());
                    this.forge.desc.update(cx, |t, _| t.text.clear());
                    this.refresh_backlog();
                    cx.notify();
                }))),
            )
                .child(img3d_jobs))
            .child(sections.panel("External models")
                .child(self.extmodels_section(cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use studio_core::router::{classify, TaskKind};

    #[test]
    fn forge_prompts_route_to_the_right_agents() {
        let clips: BTreeSet<&str> = ["Idle", "Walk"].into_iter().collect();
        let (p, l) = build_prompt(ForgeKind::Character, "Ranger", "hooded archer", &clips, false);
        let c = classify(&p, &l);
        assert_eq!(c.kind, TaskKind::AssetOnly);
        assert!(c.roles.contains(&studio_core::Role::Modeling3d) && c.roles.contains(&studio_core::Role::AnimationRigging));
        let (p, l) = build_prompt(ForgeKind::SfxPack, "Footsteps", "grass, stone", &clips, false);
        assert!(classify(&p, &l).roles.contains(&studio_core::Role::AudioSound));
        let (p, l) = build_prompt(ForgeKind::UiScreen, "Pause Menu", "", &clips, false);
        assert!(classify(&p, &l).roles.contains(&studio_core::Role::UiDesign2d));
        let (p, l) = build_prompt(ForgeKind::RetroSfx, "Arcade", "", &clips, false);
        assert!(classify(&p, &l).roles.contains(&studio_core::Role::AudioSound) && p.contains("sfx_generate"));
        let (p, l) = build_prompt(ForgeKind::Material, "Mossy Rock", "", &clips, false);
        assert!(classify(&p, &l).roles.contains(&studio_core::Role::Modeling3d), "{:?}", classify(&p, &l));
        let (p, l) = build_prompt(ForgeKind::LevelBlockout, "Level1", "a short tutorial", &clips, false);
        let c = classify(&p, &l);
        assert!(c.roles.contains(&studio_core::Role::UnitySystems) && !c.roles.contains(&studio_core::Role::Modeling3d), "{c:?}");
        let (p, l) = build_prompt(ForgeKind::Prop, "Lantern", "", &clips, true);
        assert!(p.contains("Hero ≤ 50000 tris, ≤ 6 materials, textures ≤ 4096"));
        let (prop, _) = build_prompt(ForgeKind::Prop, "Lamp", "", &clips, false);
        assert!(prop.contains("Prop ≤ 3000 tris, ≤ 2 materials, textures ≤ 1024"));
        assert_eq!(classify(&p, &l).kind, TaskKind::AssetOnly);
    }
}
