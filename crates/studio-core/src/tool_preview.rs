//! Local preview receipts carried by managed tool events. Resolve only a
//! typed preview ID in the owning project, never paths from the tool transcript.
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
};
use studio_media::frame_capture::Capture;

use crate::{blueprint::AssetKind, review::IncludedFile, Role};

mod motion;
mod sprite_atlas;
pub use motion::{MotionLayout, MotionSeam};
pub use sprite_atlas::AtlasLayout;

const RECEIPT: &str = ".preview.json";
const LIMIT: u64 = 16 * 1024;
const EVENT_PREFIX: &str = "studio-vfx-preview: ";
const CUTSCENE_PREFIX: &str = "studio-cutscene-preview: ";
const SPRITE_PREFIX: &str = "studio-sprite-preview: ";
const ANIMATION_FRAMES_PREFIX: &str = "studio-animation-frames-preview: ";
const ANIMATION_SHEET_PREFIX: &str = "studio-animation-sheet-preview: ";
const UPSCALE_PREFIX: &str = "studio-upscale-preview: ";
const SEAM_REPAIR_PREFIX: &str = "studio-texture-seam-preview: ";
const CONTACT_SHEET_PREFIX: &str = "studio-motion-contact-sheets: ";
const TERRAIN_PREFIX: &str = "studio-terrain-preview: ";
const UI_SCREEN_PREVIEW_PREFIX: &str = "studio-ui-screen-preview: ";
const UI_MATRIX_PREFIX: &str = "studio-ui-resolution-matrix: ";
const GENERATED_LEVEL_PREFIX: &str = "studio-generated-level-preview: ";
const SFX_TAKES_PREFIX: &str = "studio-sfx-takes-preview: ";
const MAX_SFX_TAKES: usize = 32;
const MAX_TAKE_BYTES: u64 = 16 * 1024 * 1024;
const GENERATED_IMAGE_PREFIX: &str = "studio-generated-image-preview: ";
const GENERATED_LEVEL_FILE: &str = "01-generated.level.json";
const SKETCH_PREFIX: &str = "studio-level-sketch-preview: ";
const ACCESSIBILITY_PREFIX: &str = "studio-accessibility-preview: ";
const SHADER_PREFIX: &str = "studio-shader-preview: ";
const GOLDEN_COMPARE_PREFIX: &str = "studio-golden-comparison: ";
const GOLDEN_IMAGES: [&str; 3] = ["expected.png", "actual.png", "difference.png"];
const MAX_SPRITES: usize = 64;
pub const MAX_ANIMATION_PREVIEW_FRAMES: usize = MAX_SPRITES;
const SPRITE_RECEIPT_LIMIT: u64 = 64 * 1024;
const MAX_SPRITE_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Vfx,
    Cutscene,
    Sprite,
    AnimationSheet,
    AnimationFrames,
    TextureUpscale,
    TextureTileable,
    ShaderPreview,
    TerrainGenerate,
    MotionContactSheets,
    GoldenCompare,
    AccessibilityAudit,
    LevelSketch,
    LevelGenerate,
    ImageGenerate,
    SfxGenerate,
    UiResolutionMatrix,
    UiScreenPreview,
}

impl Kind {
    const ALL: [Self; 18] = [
        Self::Vfx, Self::Cutscene, Self::Sprite, Self::AnimationSheet, Self::AnimationFrames,
        Self::TextureUpscale, Self::TextureTileable, Self::ShaderPreview, Self::TerrainGenerate, Self::MotionContactSheets,
        Self::GoldenCompare, Self::AccessibilityAudit, Self::LevelSketch, Self::LevelGenerate,
        Self::ImageGenerate, Self::SfxGenerate, Self::UiResolutionMatrix,
        Self::UiScreenPreview,
    ];

    pub fn for_tool(tool: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.tool() == tool)
    }

    fn folder(self) -> &'static str {
        match self {
            Self::Vfx => "vfx",
            Self::Cutscene => "cutscenes",
            Self::Sprite => "sprites",
            Self::AnimationSheet => "animation-sheets",
            Self::AnimationFrames => "animation-frames",
            Self::TextureUpscale => "texture-upscale",
            Self::TextureTileable => "texture-seams",
            Self::ShaderPreview => "shaders",
            Self::TerrainGenerate => "terrain",
            Self::MotionContactSheets => "motion-contact-sheets",
            Self::GoldenCompare => "golden-comparisons",
            Self::AccessibilityAudit => "accessibility",
            Self::LevelSketch => "level-sketch",
            Self::LevelGenerate => "generated-levels",
            Self::ImageGenerate => "generated-images",
            Self::SfxGenerate => "generated-sfx",
            Self::UiResolutionMatrix => "ui-resolution-matrix",
            Self::UiScreenPreview => "ui-screen-preview",
        }
    }

    pub fn tool(self) -> &'static str {
        match self {
            Self::Vfx => "vfx_preview",
            Self::Cutscene => "cutscene_preview",
            Self::Sprite => "sprite_tool",
            Self::AnimationSheet => "spritesheet_pack",
            Self::AnimationFrames => "sprite_frames_generate",
            Self::TextureUpscale => "texture_upscale",
            Self::TextureTileable => "texture_tileable",
            Self::ShaderPreview => "shader_preview",
            Self::TerrainGenerate => "terrain_generate",
            Self::MotionContactSheets => "animation_contact_sheet_renderer",
            Self::GoldenCompare => "golden_compare",
            Self::AccessibilityAudit => "accessibility_audit",
            Self::LevelSketch => "level_sketch",
            Self::LevelGenerate => "level_generate",
            Self::ImageGenerate => "image_generate",
            Self::SfxGenerate => "sfx_generate",
            Self::UiResolutionMatrix => "ui_resolution_matrix_renderer",
            Self::UiScreenPreview => "ui_screen_generate",
        }
    }

    pub fn source(self) -> &'static str {
        match self {
            Self::Vfx => "Recorded VFX capture",
            Self::Cutscene => "Recorded cutscene cameras",
            Self::Sprite => "Recorded sprite output",
            Self::AnimationSheet => "Recorded animation sheet",
            Self::AnimationFrames => "Recorded animation frames",
            Self::TextureUpscale => "Recorded upscale · Source left, result right",
            Self::TextureTileable => "2 × 2 texture repeats · Source left, repair right",
            Self::ShaderPreview => "Recorded Unity shader render",
            Self::TerrainGenerate => "Recorded terrain map",
            Self::MotionContactSheets => "Recorded motion contact sheets",
            Self::GoldenCompare => "Recorded Golden comparison",
            Self::AccessibilityAudit => "Recorded color vision comparison",
            Self::LevelSketch => "Recorded level sketch · Source left, tiles right",
            Self::LevelGenerate => "Recorded generated level",
            Self::ImageGenerate => "Recorded generated image variants",
            Self::SfxGenerate => "Recorded procedural sound takes",
            Self::UiResolutionMatrix => "Recorded UI layout wireframes",
            Self::UiScreenPreview => "Proposed UI screen wireframes",
        }
    }

    pub fn submission_kind(self, role: Role) -> Option<AssetKind> {
        match (self, role) {
            (Self::Sprite | Self::AnimationSheet, Role::UiDesign2d) => Some(AssetKind::Sprite),
            (Self::AnimationSheet, Role::AnimationRigging) => Some(AssetKind::Animation),
            _ => None,
        }
    }

    fn prefix(self) -> &'static str {
        match self {
            Self::Vfx => EVENT_PREFIX,
            Self::Cutscene => CUTSCENE_PREFIX,
            Self::Sprite => SPRITE_PREFIX,
            Self::AnimationSheet => ANIMATION_SHEET_PREFIX,
            Self::AnimationFrames => ANIMATION_FRAMES_PREFIX,
            Self::TextureUpscale => UPSCALE_PREFIX,
            Self::TextureTileable => SEAM_REPAIR_PREFIX,
            Self::ShaderPreview => SHADER_PREFIX,
            Self::TerrainGenerate => TERRAIN_PREFIX,
            Self::MotionContactSheets => CONTACT_SHEET_PREFIX,
            Self::GoldenCompare => GOLDEN_COMPARE_PREFIX,
            Self::AccessibilityAudit => ACCESSIBILITY_PREFIX,
            Self::LevelSketch => SKETCH_PREFIX,
            Self::LevelGenerate => GENERATED_LEVEL_PREFIX,
            Self::ImageGenerate => GENERATED_IMAGE_PREFIX,
            Self::SfxGenerate => SFX_TAKES_PREFIX,
            Self::UiResolutionMatrix => UI_MATRIX_PREFIX,
            Self::UiScreenPreview => UI_SCREEN_PREVIEW_PREFIX,
        }
    }

    fn is_vfx(&self) -> bool {
        *self == Self::Vfx
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reference {
    #[serde(default, skip_serializing_if = "Kind::is_vfx")]
    kind: Kind,
    effect: String,
    capture: String,
    sha256: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    #[serde(default, skip_serializing_if = "Kind::is_vfx")]
    kind: Kind,
    idea: String,
    role: Role,
    worktree: PathBuf,
    files: Vec<File>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    atlas: Option<IncludedFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    motion: Vec<MotionLayout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    motion_glb_sha256: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    name: String,
    sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    original: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Asset {
    pub relative: PathBuf,
    pub sha256: String,
}

#[derive(Default)]
pub struct RecordedMotion {
    pub layouts: Vec<MotionLayout>,
    pub glb_sha256: Option<String>,
}

pub struct VerifiedSprite {
    pub image: Asset,
    pub atlas: Option<IncludedFile>,
}

/// An exact image selected from a Sprite Tools result, in its role checkout.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct SpriteSelection {
    pub receipt: Reference,
    pub index: usize,
}

impl SpriteSelection {
    /// Read the authoritative source mapping from the catalog, never an event's
    /// arguments or result paths. File contents are checked by `verify`.
    pub(crate) fn sources(
        receipt: &Reference,
        project: &Path,
        worktree: &Path,
        idea: &str,
        role: Role,
    ) -> Result<Vec<Option<String>>> {
        ensure!(receipt.kind.submission_kind(role).is_some(), "Select a recorded output from the producing role");
        let (_, manifest) = receipt.open_manifest(project, worktree, idea, role)?;
        ensure!(
            !receipt.is_atlas() || manifest.atlas.is_some(),
            "This older atlas preview has no verified rectangle manifest"
        );
        Ok(manifest.files.into_iter().map(|file| file.original).collect())
    }

    pub fn verify(
        &self,
        project: &Path,
        worktree: &Path,
        idea: &str,
        role: Role,
        expected_path: &str,
    ) -> Result<VerifiedSprite> {
        let r = &self.receipt;
        let kind = r.kind.submission_kind(role).context("This role cannot submit the selected output")?;
        ensure!(Reference::parse(serde_json::to_value(r)?).is_some(), "Select a recorded sprite result");
        let (folder, manifest) = r.open_manifest(project, worktree, idea, role)?;
        let record = manifest.files.get(self.index).context("Selected sprite is missing from its receipt")?;
        let original = record.original.as_deref().context("This older sprite preview has no verified staging source")?;
        let expected_prefix = format!("_Staging/{idea}/{}/", kind.staging_dir());
        ensure!(original == expected_path && original.starts_with(&expected_prefix)
            && png_name(Path::new(original)), "Selected sprite belongs to a different staging file");
        let image = Asset { relative: folder.join(&record.name), sha256: record.sha256.clone() };
        if r.is_atlas() {
            let atlas = manifest.atlas.as_ref()
                .context("This older atlas preview has no verified rectangle manifest")?;
            sprite_atlas::read_layout(project, &folder, &image, atlas, r.kind)?;
            sprite_atlas::verify_staging(worktree, Path::new(original), atlas)?;
        } else {
            exact_image(project, &image.relative, &image.sha256)?;
        }
        exact_image(worktree, Path::new(original), &image.sha256)?;
        Ok(VerifiedSprite { image, atlas: manifest.atlas })
    }
}

/// The overlay for a pending or historical Review row must describe the exact
/// proposed PNG and the companion file covered by that revision.
pub fn review_atlas(project: &Path, row: &crate::db::ReviewItem) -> Result<Option<AtlasLayout>> {
    let Some(expected) = row.auto_report.get("recordedSpriteAtlas") else { return Ok(None) };
    let expected: IncludedFile = serde_json::from_value(expected.clone())?;
    let selection: SpriteSelection = serde_json::from_value(row.auto_report["recordedSprite"].clone())?;
    let receipt = &selection.receipt;
    let (folder, manifest) = receipt.open_manifest(project, &row.worktree, &row.idea_id, row.role)?;
    let file = manifest.files.get(selection.index).context("Missing atlas in review receipt")?;
    ensure!(
        receipt.is_atlas()
            && manifest.atlas.as_ref() == Some(&expected)
            && file.original.as_deref() == Some(&row.path)
            && file.sha256 == row.sha256
            && crate::review::included_files(row)?.contains(&expected),
        "Atlas layout does not match this review revision"
    );
    let image = Asset { relative: folder.join(&file.name), sha256: file.sha256.clone() };
    sprite_atlas::read_layout(project, &folder, &image, &expected, receipt.kind).map(Some)
}

fn exact_image(root: &Path, relative: &Path, sha256: &str) -> Result<()> {
    let root = crate::guard::normalize_canonical_path(root.canonicalize()?);
    let name = relative.to_str().context("Sprite path must be Unicode")?;
    let (file, safe_relative) = crate::guard::resolve_in_root(&root, name)?;
    let meta = file.symlink_metadata()?;
    ensure!(Path::new(&safe_relative) == relative
        && meta.is_file()
        && meta.len() <= MAX_SPRITE_BYTES
        && crate::guard::dunce_canonical(&file) == file,
        "Recorded sprite file is missing, redirected or too large");
    ensure!(crate::review::sha256_file(&file)? == sha256, "Recorded sprite file changed");
    Ok(())
}

fn component(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 160
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn digest(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn png_name(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
}

fn sha(bytes: &[u8]) -> String {
    crate::golden::sha256_hex(bytes)
}

impl Reference {
    pub fn parse(value: serde_json::Value) -> Option<Self> {
        let r: Self = serde_json::from_value(value).ok()?;
        (component(&r.effect)
            && component(&r.capture)
            && r.capture.starts_with("capture-")
            && digest(&r.sha256))
        .then_some(r)
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn event_line(&self) -> Option<String> {
        let data = serde_json::to_string(self).ok()?;
        Some(format!("{}{data}\n", self.kind.prefix()))
    }

    pub fn in_event(body: &str) -> Option<Self> {
        let line = body.lines().next()?;
        Kind::ALL.into_iter().find_map(|kind| {
            let data = line.strip_prefix(kind.prefix())?;
            if data.len() > 512 {
                return None;
            }
            let reference = Self::parse(serde_json::from_str(data).ok()?)?;
            (reference.kind == kind).then_some(reference)
        })
    }

    pub fn resolve(
        &self,
        project: &Path,
        worktree: &Path,
        idea: &str,
        role: Role,
    ) -> Result<Vec<Asset>> {
        let (folder, manifest) = self.open_manifest(project, worktree, idea, role)?;
        Ok(manifest.files.into_iter().map(|file| Asset {
            relative: folder.join(file.name), sha256: file.sha256,
        }).collect())
    }

    pub fn recorded_motion(
        &self, project: &Path, worktree: &Path, idea: &str, role: Role,
    ) -> Result<RecordedMotion> {
        if self.kind != Kind::MotionContactSheets {
            return Ok(RecordedMotion::default());
        }
        let (_, manifest) = self.open_manifest(project, worktree, idea, role)?;
        Ok(RecordedMotion { layouts: manifest.motion, glb_sha256: manifest.motion_glb_sha256 })
    }

    /// Read the saved timestamps from the ordered, receipt-verified file names.
    /// Older captures store milliseconds. Ambiguous timelines remain browsable.
    pub fn vfx_frame_times(&self, assets: &[Asset]) -> Option<Vec<f64>> {
        if self.kind != Kind::Vfx {
            return None;
        }
        let names = assets.iter()
            .map(|asset| asset.relative.file_name()?.to_str())
            .collect::<Option<Vec<_>>>()?;
        let ["contact-sheet.png", frames @ ..] = names.as_slice() else { return None };
        let frames = frames.strip_suffix(&["preview.gif"]).unwrap_or(frames);
        let times = frames.iter().enumerate().map(|(index, name)| {
            let time = name.strip_prefix(&format!("frame_{index:03}-"))?
                .strip_suffix("s.png")?.parse::<f64>().ok()?;
            (0.0..=60.0).contains(&time).then_some(time)
        }).collect::<Option<Vec<_>>>()?;
        (times.len() >= 2 && times.windows(2).all(|pair| pair[0] < pair[1])).then_some(times)
    }

    pub fn is_atlas(&self) -> bool {
        self.kind == Kind::AnimationSheet || (self.kind == Kind::Sprite && self.effect == "pack_atlas")
    }

    /// Older receipts remain viewable as an image. Rectangle inspection and
    /// submission require a manifest recorded with the image.
    pub fn atlas_layout(
        &self,
        project: &Path,
        worktree: &Path,
        idea: &str,
        role: Role,
    ) -> Result<Option<AtlasLayout>> {
        if !self.is_atlas() {
            return Ok(None);
        }
        let (folder, manifest) = self.open_manifest(project, worktree, idea, role)?;
        let Some(atlas) = manifest.atlas else { return Ok(None) };
        let file = &manifest.files[0]; // Checked by open_manifest for atlas receipts.
        let image = Asset { relative: folder.join(&file.name), sha256: file.sha256.clone() };
        sprite_atlas::read_layout(project, &folder, &image, &atlas, self.kind).map(Some)
    }

    fn open_manifest(
        &self,
        project: &Path,
        worktree: &Path,
        idea: &str,
        role: Role,
    ) -> Result<(PathBuf, Manifest)> {
        ensure!(component(idea), "Invalid preview workflow");
        let folder = PathBuf::from(".gamedev-studio/previews")
            .join(idea)
            .join(self.kind.folder())
            .join(&self.effect)
            .join(&self.capture);
        let root = project.canonicalize()?;
        let mut path = root;
        for part in folder.join(RECEIPT).components() {
            ensure!(
                matches!(part, Component::Normal(_)),
                "Invalid saved capture ID"
            );
            path.push(part);
            ensure!(
                !path.symlink_metadata()?.is_symlink(),
                "Saved capture is redirected"
            );
        }
        ensure!(path.is_file(), "Saved capture receipt unavailable");
        let limit = if matches!(self.kind, Kind::Sprite | Kind::AnimationFrames | Kind::TextureUpscale | Kind::MotionContactSheets) { SPRITE_RECEIPT_LIMIT } else { LIMIT };
        let mut bytes = Vec::new();
        fs::File::open(path)?
            .take(limit + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 <= limit && sha(&bytes) == self.sha256,
            "Saved capture receipt changed"
        );
        let manifest: Manifest = serde_json::from_slice(&bytes)?;
        // A finished task can retire its Unity worktree while its capture is
        // still present in the main project. Only the same recorded path qualifies.
        let recorded_worktree = match worktree.canonicalize() {
            Ok(path) => path,
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound && worktree.is_absolute() =>
            {
                worktree.to_owned()
            }
            Err(error) => return Err(error.into()),
        };
        ensure!(
            manifest.kind == self.kind
                && manifest.role == role
                && manifest.idea == idea
                && crate::guard::normalize_canonical_path(manifest.worktree.clone())
                    == crate::guard::normalize_canonical_path(recorded_worktree),
            "Saved capture belongs to another workflow or worktree"
        );
        let mut names = std::collections::HashSet::new();
        let valid_count = match self.kind {
            Kind::Vfx => (3..=50).contains(&manifest.files.len()),
            Kind::Cutscene => (2..=crate::cutscene::MAX_SHOTS + 1).contains(&manifest.files.len()),
            Kind::Sprite | Kind::AnimationFrames | Kind::TextureUpscale | Kind::MotionContactSheets => (1..=MAX_SPRITES).contains(&manifest.files.len()),
            Kind::AnimationSheet => manifest.files.len() == 1 && manifest.atlas.is_some(),
            Kind::ShaderPreview | Kind::TerrainGenerate | Kind::AccessibilityAudit | Kind::LevelSketch
            | Kind::LevelGenerate | Kind::TextureTileable => manifest.files.len() == 1,
            Kind::ImageGenerate => (1..=studio_media::imagegen::MAX_COUNT as usize).contains(&manifest.files.len()),
            Kind::SfxGenerate => (1..=MAX_SFX_TAKES).contains(&manifest.files.len()),
            Kind::GoldenCompare => manifest.files.len() == GOLDEN_IMAGES.len(),
            Kind::UiResolutionMatrix | Kind::UiScreenPreview => manifest.files.len() == studio_media::uxml::default_matrix().len(),
        };
        ensure!(valid_count, "Unexpected saved capture size");
        for (index, file) in manifest.files.iter().enumerate() {
            let name = Path::new(&file.name);
            ensure!(
                name.components().count() == 1
                    && matches!(name.components().next(), Some(Component::Normal(_)))
                    && digest(&file.sha256),
                "Invalid file in saved capture"
            );
            let expected_name = match self.kind {
                Kind::GoldenCompare => file.name == format!("{:02}-{}", index + 1, GOLDEN_IMAGES[index]),
                Kind::LevelGenerate => file.name == GENERATED_LEVEL_FILE && file.original.is_none(),
                Kind::ImageGenerate => file.name == generated_image_name(index) && file.original.is_none(),
                Kind::SfxGenerate => file.original.is_none()
                    && (file.name == sfx_take_name(index, false) || file.name == sfx_take_name(index, true)),
                Kind::TextureTileable => file.name == "01-source-and-repair.png" && file.original.is_none(),
                Kind::Sprite | Kind::AnimationSheet | Kind::AnimationFrames | Kind::TextureUpscale | Kind::ShaderPreview | Kind::TerrainGenerate | Kind::MotionContactSheets | Kind::AccessibilityAudit | Kind::LevelSketch | Kind::UiResolutionMatrix | Kind::UiScreenPreview => png_name(name)
                    && file.name.starts_with(&format!("{:02}-", index + 1)),
                Kind::Vfx | Kind::Cutscene => {
                    (index == 0 && file.name == "contact-sheet.png")
                        || (index > 0 && file.name.starts_with("frame_") && file.name.ends_with(".png"))
                        || (self.kind == Kind::Vfx && index > 2 && file.name == "preview.gif")
                }
            };
            ensure!(expected_name, "Unexpected saved preview file");
            ensure!(
                names.insert(file.name.clone()),
                "Duplicate saved capture file"
            );
        }
        if manifest.atlas.is_some() {
            ensure!(self.is_atlas() && manifest.files.len() == 1, "Unexpected rectangle manifest");
        }
        ensure!(
            manifest.motion.is_empty()
                || (self.kind == Kind::MotionContactSheets
                    && manifest.motion.len() == manifest.files.len()
                    && manifest.motion.iter().all(|layout| layout.extent().is_some())),
            "Invalid motion contact sheet layout"
        );
        ensure!(
            manifest.motion_glb_sha256.as_deref().is_none_or(|sha| {
                self.kind == Kind::MotionContactSheets && !manifest.motion.is_empty() && digest(sha)
            }),
            "Invalid motion source revision"
        );
        Ok((folder, manifest))
    }
}

/// Store the receipt inside the same hidden staging directory as the capture.
/// It becomes visible in the single existing publication rename.
pub fn write(
    capture: &Capture,
    kind: Kind,
    effect: &str,
    idea: &str,
    role: Role,
    worktree: &Path,
) -> Result<Reference> {
    ensure!(
        component(effect) && component(idea),
        "Invalid preview identity"
    );
    let files = capture
        .files()
        .map(|path| {
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .context("Invalid capture filename")?;
            Ok(File {
                name: name.to_owned(),
                sha256: crate::review::sha256_file(&path)?,
                original: None,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let manifest = Manifest {
        kind,
        idea: idea.to_owned(),
        role,
        worktree: crate::guard::normalize_canonical_path(worktree.canonicalize()?),
        files,
        atlas: None,
        motion: Vec::new(),
        motion_glb_sha256: None,
    };
    let bytes = serde_json::to_vec(&manifest)?;
    ensure!(
        bytes.len() as u64 <= LIMIT,
        "Preview receipt exceeds its size limit"
    );
    let capture_name = capture.write_receipt(&bytes)?;
    Ok(Reference {
        kind,
        effect: effect.to_owned(),
        capture: capture_name,
        sha256: sha(&bytes),
    })
}

/// Publish exact copies of the sprite tool's output PNGs. The event only
/// records the catalog receipt. Nothing in the transcript can name a file to
/// open, and the copy remains inspectable after the role worktree is retired.
pub fn write_sprites(
    project: &Path,
    worktree: &Path,
    idea: &str,
    role: Role,
    operation: &str,
    paths: &[&str],
) -> Result<Reference> {
    write_png_preview(project, worktree, idea, role, PngPreview::Sprites { operation, paths })
}

/// Record a packed sheet from the producer's private output directory. The
/// editable role checkout owns the receipt, while concurrent packs cannot
/// replace the specific PNG and JSON used to build it.
pub fn write_animation_sheet(
    project: &Path,
    worktree: &Path,
    idea: &str,
    role: Role,
    source: &Path,
    png: &str,
) -> Result<Reference> {
    write_png_preview(project, worktree, idea, role, PngPreview::Sheet { source, png })
}

/// Save the processed frames in producer order without authorizing submission.
pub fn write_animation_frames(
    project: &Path,
    worktree: &Path,
    idea: &str,
    role: Role,
    source: &Path,
    paths: &[&str],
) -> Result<Reference> {
    ensure!(matches!(role, Role::UiDesign2d | Role::AnimationRigging), "This role cannot record animation frames");
    write_png_preview(project, worktree, idea, role, PngPreview::Frames { source, paths })
}

/// Save the ordered before/after comparisons from one role-scoped upscale call.
pub fn write_upscale_comparisons(
    project: &Path,
    worktree: &Path,
    idea: &str,
    role: Role,
    source: &Path,
    paths: &[&str],
) -> Result<Reference> {
    ensure!(role.may_call("texture_upscale"), "This role cannot save upscale previews");
    write_png_preview(project, worktree, idea, role, PngPreview::Upscale { source, paths })
}

/// Record the render's exact motion sheets in order. These are inspection
/// artifacts and cannot submit or approve the model they depict.
pub fn write_motion_contact_sheets(
    project: &Path,
    worktree: &Path,
    idea: &str,
    role: Role,
    source: &Path,
    paths: &[&str],
    motion: &RecordedMotion,
) -> Result<Reference> {
    ensure!(role.may_call("animation_contact_sheet_renderer"), "This role cannot record motion contact sheets");
    write_png_preview(project, worktree, idea, role, PngPreview::Motion { source, paths, motion })
}

/// Persist the PNG from this matched mailbox response in the Workflow's preview cache.
pub fn write_shader_preview(
    project: &Path,
    worktree: &Path,
    idea: &str,
    role: Role,
    request: &str,
    reported_path: &Path,
) -> Result<Reference> {
    ensure!(role.may_call("shader_preview"), "This role cannot record shader previews");
    let relative = shader_shot(worktree, request, reported_path)?;
    write_png_preview(project, worktree, idea, role, PngPreview::Shader { path: &relative })
}

/// Archive the exact map returned inline by Terrain Generate.
pub fn write_terrain_preview(
    project: &Path,
    worktree: &Path,
    idea: &str,
    role: Role,
    png: &[u8],
) -> Result<Reference> {
    write_single_png(project, worktree, idea, role, Kind::TerrainGenerate, png)
}

/// Preserve the exact comparison distributed with a managed accessibility audit.
pub fn write_accessibility_preview(
    project: &Path,
    worktree: &Path,
    idea: &str,
    role: Role,
    png: &[u8],
) -> Result<Reference> {
    write_single_png(project, worktree, idea, role, Kind::AccessibilityAudit, png)
}

/// Archive the exact source and interpreted tile comparison from an image import.
pub fn write_level_sketch_preview(
    project: &Path,
    worktree: &Path,
    idea: &str,
    role: Role,
    png: &[u8],
) -> Result<Reference> {
    write_single_png(project, worktree, idea, role, Kind::LevelSketch, png)
}

/// Archive the generated grid, including heights and markers, from the original tool result.
pub fn write_generated_level(
    project: &Path,
    worktree: &Path,
    idea: &str,
    role: Role,
    layout: &crate::levelgen::Layout,
) -> Result<Reference> {
    let kind = Kind::LevelGenerate;
    ensure!(role.may_call(kind.tool()), "This role cannot record generated levels");
    ensure!(component(idea), "Invalid preview workflow");
    let bytes = serde_json::to_vec(layout)?;
    ensure!(bytes.len() as u64 <= crate::levelgen::SAVED_LEVEL_PREVIEW_LIMIT, "Generated map exceeds the preview limit");
    let operation = "generate";
    let (folder, staged) = stage_preview(project, idea, kind, operation)?;
    fs::write(staged.path().join(GENERATED_LEVEL_FILE), &bytes)?;
    let manifest = Manifest {
        kind,
        idea: idea.to_owned(),
        role,
        worktree: crate::guard::normalize_canonical_path(worktree.canonicalize()?),
        files: vec![File {
            name: GENERATED_LEVEL_FILE.to_owned(),
            sha256: sha(&bytes),
            original: None,
        }],
        atlas: None,
        motion: Vec::new(),
        motion_glb_sha256: None,
    };
    publish_preview(&folder, staged, operation, &manifest)
}

fn sfx_take_name(index: usize, mastered: bool) -> String {
    let version = if mastered { "mastered" } else { "raw" };
    format!("{:02}-{version}.wav", index + 1)
}

/// Preserve the selected version of each take in variation order.
pub fn write_sfx_takes(
    project: &Path,
    worktree: &Path,
    idea: &str,
    role: Role,
    takes: &[(&str, bool)],
) -> Result<Reference> {
    let kind = Kind::SfxGenerate;
    ensure!(role.may_call(kind.tool()), "This role cannot record sound takes");
    ensure!(component(idea), "Invalid preview workflow");
    ensure!((1..=MAX_SFX_TAKES).contains(&takes.len()), "Unexpected sound take count");
    let root = crate::guard::normalize_canonical_path(worktree.canonicalize()?);
    let audio_staging = Path::new("_Staging").join(idea).join("audio");
    let operation = "takes";
    let (folder, staged) = stage_preview(project, idea, kind, operation)?;
    let mut remaining = MAX_SPRITE_BYTES;
    let mut files = Vec::with_capacity(takes.len());
    for (index, (path, mastered)) in takes.iter().enumerate() {
        let (file, relative) = crate::guard::resolve_in_root(&root, path)?;
        ensure!(
            &relative == path && Path::new(&relative).starts_with(&audio_staging)
                && file.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
                && file.symlink_metadata()?.is_file()
                && crate::guard::dunce_canonical(&file) == file,
            "Invalid sound preview source"
        );
        let limit = remaining.min(MAX_TAKE_BYTES);
        let mut wav = Vec::new();
        fs::File::open(file)?.take(limit + 1).read_to_end(&mut wav)?;
        ensure!(
            wav.len() as u64 <= limit && wav.starts_with(b"RIFF")
                && wav.get(8..12) == Some(b"WAVE"),
            "Invalid or oversized sound take"
        );
        remaining -= wav.len() as u64;
        let name = sfx_take_name(index, *mastered);
        fs::write(staged.path().join(&name), &wav)?;
        files.push(File { name, sha256: sha(&wav), original: None });
    }
    let manifest = Manifest {
        kind, idea: idea.to_owned(), role, worktree: root, files,
        atlas: None, motion: Vec::new(), motion_glb_sha256: None,
    };
    publish_preview(&folder, staged, operation, &manifest)
}

fn generated_image_name(index: usize) -> String {
    format!("{:02}-variant.png", index + 1)
}

/// Archive the original response bytes in order, independent of the staged
/// paths that an artist may later edit, replace or submit separately.
pub fn write_generated_images(
    project: &Path,
    worktree: &Path,
    idea: &str,
    role: Role,
    images: &[Vec<u8>],
) -> Result<Reference> {
    let kind = Kind::ImageGenerate;
    ensure!(role.may_call(kind.tool()), "This role cannot record generated images");
    ensure!(component(idea), "Invalid preview workflow");
    ensure!((1..=studio_media::imagegen::MAX_COUNT as usize).contains(&images.len()), "Unexpected generated image count");
    let mut remaining = MAX_SPRITE_BYTES;
    for png in images {
        ensure!(png.starts_with(b"\x89PNG\r\n\x1a\n"), "Generated preview is not a PNG");
        remaining = remaining.checked_sub(png.len() as u64).context("Generated previews exceed the size limit")?;
    }
    let worktree = crate::guard::normalize_canonical_path(worktree.canonicalize()?);
    let operation = "generate";
    let (folder, staged) = stage_preview(project, idea, kind, operation)?;
    let files = images.iter().enumerate().map(|(index, png)| {
        let name = generated_image_name(index);
        fs::write(staged.path().join(&name), png)?;
        Ok(File { name, sha256: sha(png), original: None })
    }).collect::<Result<Vec<_>>>()?;
    let manifest = Manifest {
        kind, idea: idea.to_owned(), role, worktree, files,
        atlas: None, motion: Vec::new(), motion_glb_sha256: None,
    };
    publish_preview(&folder, staged, operation, &manifest)
}

/// Preserve all wireframes of a single UI matrix run in their report order.
pub fn write_ui_wireframes(
    kind: Kind,
    project: &Path,
    worktree: &Path,
    idea: &str,
    role: Role,
    source: &Path,
    paths: &[&str],
) -> Result<Reference> {
    ensure!(matches!(kind, Kind::UiResolutionMatrix | Kind::UiScreenPreview), "Unexpected UI preview kind");
    ensure!(role.may_call(kind.tool()), "This role cannot record this UI preview");
    ensure!(paths.len() == studio_media::uxml::default_matrix().len(), "Expected every UI matrix wireframe");
    write_png_preview(project, worktree, idea, role, PngPreview::UiWireframes { kind, source, paths })
}

pub fn write_texture_seam_preview(
    project: &Path,
    worktree: &Path,
    idea: &str,
    role: Role,
    png: &[u8],
) -> Result<Reference> {
    write_single_png(project, worktree, idea, role, Kind::TextureTileable, png)
}

fn write_single_png(
    project: &Path,
    worktree: &Path,
    idea: &str,
    role: Role,
    kind: Kind,
    png: &[u8],
) -> Result<Reference> {
    ensure!(role.may_call(kind.tool()), "This role cannot record {} previews", kind.tool());
    let (operation, filename, max_bytes) = match kind {
        Kind::TerrainGenerate => ("map", "terrain.png", 4 * 1024 * 1024),
        Kind::AccessibilityAudit => ("color-vision", "color-vision.png", 8 * 1024 * 1024),
        Kind::LevelSketch => ("import-image", "source-and-tiles.png", 4 * 1024 * 1024),
        Kind::TextureTileable => ("repair", "source-and-repair.png", 8 * 1024 * 1024),
        _ => anyhow::bail!("Unsupported single PNG preview kind"),
    };
    ensure!(
        png.starts_with(b"\x89PNG\r\n\x1a\n") && png.len() <= max_bytes,
        "Preview PNG is invalid or too large"
    );
    let scratch = tempfile::tempdir()?;
    fs::write(scratch.path().join(filename), png)?;
    write_png_preview(project, worktree, idea, role, PngPreview::Single {
        kind, operation, source: scratch.path(), filename,
    })
}

/// Archive the exact decoded inputs and heat-map used by a managed QA comparison.
pub fn write_golden_comparison(
    project: &Path,
    worktree: &Path,
    idea: &str,
    role: Role,
    images: [&image::RgbaImage; 3],
) -> Result<Reference> {
    ensure!(role.may_call("golden_compare"), "This role cannot record Golden comparisons");
    let scratch = tempfile::tempdir()?;
    for (name, pixels) in GOLDEN_IMAGES.iter().zip(images) {
        pixels.save(scratch.path().join(name))?;
    }
    write_png_preview(project, worktree, idea, role, PngPreview::Golden { source: scratch.path() })
}

fn shader_shot(worktree: &Path, request: &str, reported_path: &Path) -> Result<String> {
    ensure!(component(request), "Invalid shader preview request");
    ensure!(reported_path.is_absolute(), "Shader preview path is not absolute");
    let reported = crate::guard::normalize_canonical_path(reported_path.canonicalize()?);
    let root = crate::guard::normalize_canonical_path(worktree.canonicalize()?);
    // Protocol-1 packages previously wrote shader renders into the camera cache.
    for folder in ["shader-previews", "shots"] {
        let relative = format!("Library/AgentBridge/{folder}/{request}.png");
        let expected = root.join(&relative);
        if reported == expected && crate::guard::dunce_canonical(&expected) == expected {
            return Ok(relative);
        }
    }
    anyhow::bail!("Shader preview does not belong to this Unity reply")
}

/// Bind a direct desktop preview to its exact response before handing it to Review.
pub(crate) fn direct_shader_preview(root: &Path, request: &str, reported: &Path) -> Result<Asset> {
    let relative = shader_shot(root, request, reported)?;
    let path = root.join(&relative);
    let metadata = path.symlink_metadata()?;
    ensure!(
        metadata.is_file() && (8..=MAX_SPRITE_BYTES).contains(&metadata.len()),
        "Shader preview is invalid or too large"
    );
    let mut file = fs::File::open(path)?;
    let mut header = [0; 8];
    file.read_exact(&mut header)?;
    ensure!(header == *b"\x89PNG\r\n\x1a\n", "Invalid shader preview PNG");
    let mut bytes = header.to_vec();
    file.take(MAX_SPRITE_BYTES - 7).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_SPRITE_BYTES, "Shader preview is too large");
    Ok(Asset { relative: relative.into(), sha256: sha(&bytes) })
}

enum PngPreview<'a> {
    Sprites { operation: &'a str, paths: &'a [&'a str] },
    Sheet { source: &'a Path, png: &'a str },
    Frames { source: &'a Path, paths: &'a [&'a str] },
    Upscale { source: &'a Path, paths: &'a [&'a str] },
    Shader { path: &'a str },
    Motion { source: &'a Path, paths: &'a [&'a str], motion: &'a RecordedMotion },
    Single { kind: Kind, operation: &'a str, source: &'a Path, filename: &'a str },
    Golden { source: &'a Path },
    UiWireframes { kind: Kind, source: &'a Path, paths: &'a [&'a str] },
}

fn write_png_preview(
    project: &Path,
    worktree: &Path,
    idea: &str,
    role: Role,
    mode: PngPreview<'_>,
) -> Result<Reference> {
    let (motion, motion_glb_sha256) = match &mode {
        PngPreview::Motion { paths, motion, .. } => {
            let layouts = motion.layouts.as_slice();
            ensure!(layouts.is_empty() || paths.len() == layouts.len(), "Missing motion sheet layout");
            ensure!(
                motion.glb_sha256.as_deref().is_none_or(|sha| !layouts.is_empty() && digest(sha)),
                "Invalid motion source revision"
            );
            (layouts, motion.glb_sha256.clone())
        }
        _ => (&[][..], None),
    };
    let image_path;
    let (kind, operation, source, paths) = match mode {
        PngPreview::Sprites { operation, paths } => (Kind::Sprite, operation, worktree, paths),
        PngPreview::Upscale { source, paths } => (Kind::TextureUpscale, "compare", source, paths),
        PngPreview::Frames { source, paths } => (Kind::AnimationFrames, "process", source, paths),
        PngPreview::Motion { source, paths, .. } => (Kind::MotionContactSheets, "render", source, paths),
        PngPreview::Single { kind, operation, source, filename } => {
            image_path = [filename];
            (kind, operation, source, image_path.as_slice())
        }
        PngPreview::UiWireframes { kind, source, paths } => (kind, "wireframes", source, paths),
        PngPreview::Golden { source } => (Kind::GoldenCompare, "compare", source, GOLDEN_IMAGES.as_slice()),
        PngPreview::Shader { path } => {
            image_path = [path];
            (Kind::ShaderPreview, "render", worktree, image_path.as_slice())
        }
        PngPreview::Sheet { source, png } => {
            image_path = [png];
            (Kind::AnimationSheet, "pack", source, image_path.as_slice())
        }
    };
    ensure!(component(idea) && component(operation), "Invalid sprite preview identity");
    ensure!((1..=MAX_SPRITES).contains(&paths.len()), "Sprite preview supports up to {MAX_SPRITES} images");
    ensure!(operation != "pack_atlas" || paths.len() == 1, "Expected one atlas PNG");
    let root = crate::guard::normalize_canonical_path(source.canonicalize()?);
    let (folder, staged) = stage_preview(project, idea, kind, operation)?;
    let mut remaining = MAX_SPRITE_BYTES;
    let mut files = Vec::with_capacity(paths.len());
    for (index, path) in paths.iter().enumerate() {
        let (file, relative) = crate::guard::resolve_in_root(&root, path)?;
        ensure!(relative == *path
            && file.symlink_metadata()?.is_file()
            && crate::guard::dunce_canonical(&file) == file,
            "Invalid sprite preview source");
        let basename = file.file_name().and_then(|name| name.to_str())
            .filter(|name| name.len() <= 160 && png_name(Path::new(name)))
            .context("Invalid sprite preview filename")?;
        let name = format!("{:02}-{basename}", index + 1);
        let target = staged.path().join(&name);
        let mut source = fs::File::open(file)?;
        let mut header = [0; 8];
        source.read_exact(&mut header)?;
        ensure!(header == *b"\x89PNG\r\n\x1a\n" && remaining >= 8, "Invalid or oversized sprite preview");
        use std::io::Write as _;
        let mut output = fs::File::create(&target)?;
        output.write_all(&header)?;
        remaining -= 8;
        let copied = std::io::copy(&mut source.take(remaining + 1), &mut output)?;
        ensure!(copied <= remaining, "Sprite preview exceeds the byte limit");
        remaining -= copied;
        if let Some(layout) = motion.get(index) {
            ensure!(layout.extent() == Some(image::image_dimensions(&target)?), "Motion layout does not match its PNG");
        }
        let original = kind.submission_kind(role).filter(|kind| {
            relative.len() <= 640
                && relative.starts_with(&format!("_Staging/{idea}/{}/", kind.staging_dir()))
        }).map(|_| relative);
        files.push(File { name, sha256: crate::review::sha256_file(&target)?, original });
    }
    let atlas = if kind == Kind::AnimationSheet || operation == "pack_atlas" {
        Some(sprite_atlas::capture(
            &root,
            Path::new(paths[0]),
            &staged.path().join(&files[0].name),
            staged.path(),
            kind,
        )?)
    } else {
        None
    };
    let manifest = Manifest {
        kind, idea: idea.to_owned(), role,
        worktree: crate::guard::normalize_canonical_path(worktree.canonicalize()?),
        files, atlas, motion: motion.to_vec(), motion_glb_sha256,
    };
    publish_preview(&folder, staged, operation, &manifest)
}

fn stage_preview(
    project: &Path,
    idea: &str,
    kind: Kind,
    operation: &str,
) -> Result<(PathBuf, tempfile::TempDir)> {
    let mut folder = project.canonicalize()?;
    for name in [".gamedev-studio", "previews", idea, kind.folder(), operation] {
        folder.push(name);
        match fs::create_dir(&folder) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        ensure!(folder.symlink_metadata()?.is_dir(), "Preview directory is redirected");
    }
    let staged = tempfile::Builder::new().prefix(".capture-").tempdir_in(&folder)?;
    Ok((folder, staged))
}

fn publish_preview(
    folder: &Path,
    staged: tempfile::TempDir,
    operation: &str,
    manifest: &Manifest,
) -> Result<Reference> {
    let bytes = serde_json::to_vec(manifest)?;
    ensure!(bytes.len() as u64 <= SPRITE_RECEIPT_LIMIT, "Preview receipt exceeds its size limit");
    fs::write(staged.path().join(RECEIPT), &bytes)?;
    let capture = staged.path().file_name().and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix('.')).context("Invalid preview directory")?
        .to_owned();
    let destination = folder.join(&capture);
    ensure!(!destination.exists(), "Preview destination already exists");
    fs::rename(staged.path(), destination)?;
    Ok(Reference { kind: manifest.kind, effect: operation.to_owned(), capture, sha256: sha(&bytes) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sound_take_receipt_keeps_order_and_selected_versions() -> Result<()> {
        let project = tempfile::tempdir()?;
        let worktree = tempfile::tempdir()?;
        let role = Role::AudioSound;
        let folder = "_Staging/idea/audio";
        let mastered = format!("{folder}/take.wav");
        let raw = format!("{folder}/raw/take.wav");
        fs::create_dir_all(worktree.path().join(folder).join("raw"))?;
        for (path, amplitude) in [(&mastered, 0.4), (&raw, 0.2)] {
            studio_media::audio::write_wav(
                &studio_media::audio::PcmBuffer {
                    sample_rate: 48_000,
                    channels: 1,
                    samples: vec![amplitude; 4_800],
                },
                &worktree.path().join(path),
                16,
            )?;
        }
        let record = |who, takes: &[(&str, bool)]| {
            write_sfx_takes(project.path(), worktree.path(), "idea", who, takes)
        };
        let takes = [(mastered.as_str(), true), (raw.as_str(), false)];
        assert!(record(Role::Modeling3d, &takes).is_err());
        assert!(record(role, &[]).is_err());
        assert!(record(role, &[("README.wav", false)]).is_err());
        let receipt = record(role, &takes)?;
        assert_eq!(Reference::in_event(&receipt.event_line().unwrap()), Some(receipt.clone()));
        assert_eq!(receipt.kind().submission_kind(role), None);
        assert!(receipt.resolve(project.path(), worktree.path(), "other", role).is_err());
        let assets = receipt.resolve(project.path(), worktree.path(), "idea", role)?;
        for ((asset, (source, _)), expected) in assets.iter().zip(takes).zip(["01-mastered.wav", "02-raw.wav"]) {
            assert_eq!(asset.relative.file_name().unwrap(), expected);
            let archive = fs::read(project.path().join(&asset.relative))?;
            assert_eq!(archive, fs::read(worktree.path().join(source))?);
            assert_eq!(sha(&archive), asset.sha256);
            let clip = studio_media::player::audition::Clip::read_bytes(
                project.path().join(&asset.relative).as_path(), archive, || true,
            )?;
            assert_eq!(clip.stats.duration_s, 0.1);
        }
        Ok(())
    }

    #[test]
    fn generated_image_receipt_keeps_each_variant_order_and_owner() -> Result<()> {
        use image::{DynamicImage, ImageFormat};
        let project = tempfile::tempdir()?;
        let worktree = tempfile::tempdir()?;
        let another = tempfile::tempdir()?;
        let mut images = Vec::new();
        for color in [[238, 36, 13, 255], [14, 62, 215, 120]] {
            let pixels = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(2, 2, image::Rgba(color)));
            let mut encoded = std::io::Cursor::new(Vec::new());
            pixels.write_to(&mut encoded, ImageFormat::Png)?;
            images.push(encoded.into_inner());
        }
        let record = |role, images: &[Vec<u8>]| write_generated_images(project.path(), worktree.path(), "idea", role, images);
        let role = Role::UiDesign2d;
        assert!(record(Role::AudioSound, &images).is_err());
        assert!(record(role, &[]).is_err());
        assert!(record(role, &[b"invalid".to_vec()]).is_err());
        let receipt = record(role, &images)?;
        let mut reversed = images.clone();
        reversed.reverse();
        let second = record(role, &reversed)?;
        assert_ne!(receipt, second);
        let receipt = Reference::in_event(&receipt.event_line().unwrap()).unwrap();
        assert_eq!(receipt.kind(), Kind::ImageGenerate);
        assert_eq!(receipt.kind().submission_kind(role), None);
        assert!(receipt.resolve(project.path(), worktree.path(), "other", role).is_err());
        assert!(receipt.resolve(project.path(), another.path(), "idea", role).is_err());
        assert!(receipt.resolve(project.path(), worktree.path(), "idea", Role::Modeling3d).is_err());
        let assets = receipt.resolve(project.path(), worktree.path(), "idea", role)?;
        assert_eq!(assets.len(), 2);
        for (index, asset) in assets.iter().enumerate() {
            assert_eq!(fs::read(project.path().join(&asset.relative))?, images[index]);
            assert_eq!(asset.sha256, sha(&images[index]));
        }
        assert!(fs::read_dir(worktree.path())?.next().is_none());
        Ok(())
    }

    #[test]
    fn generated_level_receipt_keeps_the_original_without_a_worktree_file() -> Result<()> {
        let project = tempfile::tempdir()?;
        let worktree = tempfile::tempdir()?;
        let params = crate::levelgen::GenParams::new(crate::levelgen::LevelKind::Bsp, 48, 32, 1);
        let layout = crate::levelgen::generate(&params)?;
        let role = Role::UnitySystems;
        assert!(write_generated_level(project.path(), worktree.path(), "idea", Role::AudioSound, &layout).is_err());
        let receipt = write_generated_level(project.path(), worktree.path(), "idea", role, &layout)?;
        assert!(fs::read_dir(worktree.path())?.next().is_none());
        let receipt = Reference::in_event(&receipt.event_line().unwrap()).unwrap();
        assert_eq!(receipt.kind().tool(), "level_generate");
        assert!(receipt.resolve(project.path(), worktree.path(), "other", role).is_err());
        assert!(receipt.resolve(project.path(), project.path(), "idea", role).is_err());
        assert!(receipt.resolve(project.path(), worktree.path(), "idea", Role::IdeationGeneralist).is_err());
        let asset = &receipt.resolve(project.path(), worktree.path(), "idea", role)?[0];
        let bytes = fs::read(project.path().join(&asset.relative))?;
        assert_eq!(bytes, serde_json::to_vec(&layout)?);
        assert_eq!(sha(&bytes), asset.sha256);
        Ok(())
    }

    #[test]
    fn shader_preview_requires_the_matching_reply_and_preserves_its_pixels() -> Result<()> {
        let project = tempfile::tempdir()?;
        let worktree = tempfile::tempdir()?;
        let shots = worktree.path().join("Library/AgentBridge/shots");
        fs::create_dir_all(&shots)?;
        let render = shots.join("matched.png");
        let other = shots.join("other.png");
        let original = b"\x89PNG\r\n\x1a\n exact shader pixels";
        fs::write(&render, original)?;
        fs::write(&other, b"\x89PNG\r\n\x1a\n another reply")?;
        let save = |role, id, path: &Path| {
            write_shader_preview(project.path(), worktree.path(), "idea", role, id, path)
        };
        let role = Role::Modeling3d;
        assert!(save(role, "matched", &other).is_err());
        assert!(save(role, "../matched", &render).is_err());
        assert!(save(Role::AudioSound, "matched", &render).is_err());
        let latest = worktree.path().join("Library/AgentBridge/shader-previews");
        fs::create_dir_all(&latest)?;
        let direct = latest.join("new.png");
        fs::write(&direct, original)?;
        let loaded = direct_shader_preview(worktree.path(), "new", &direct)?;
        assert_eq!(loaded.relative, Path::new("Library/AgentBridge/shader-previews/new.png"));
        assert_eq!(loaded.sha256, sha(original));
        assert!(direct_shader_preview(worktree.path(), "matched", &direct).is_err());
        assert!(direct_shader_preview(worktree.path(), "matched", &render).is_ok());
        let invalid = latest.join("broken.png");
        fs::write(&invalid, b"not a PNG")?;
        assert!(direct_shader_preview(worktree.path(), "broken", &invalid).is_err());
        let receipt = save(role, "matched", &render)?;
        assert!(save(Role::UiDesign2d, "matched", &render).is_ok());
        fs::remove_file(render)?;
        let assets = receipt.resolve(project.path(), worktree.path(), "idea", role)?;
        assert_eq!(assets.len(), 1);
        assert_eq!(fs::read(project.path().join(&assets[0].relative))?, original);
        assert_eq!(assets[0].sha256, sha(original));
        assert!(receipt.resolve(project.path(), worktree.path(), "idea", Role::UiDesign2d).is_err());
        Ok(())
    }

    #[test]
    fn sprite_receipt_retains_exact_outputs_in_order_and_binds_the_owner() -> Result<()> {
        let project = tempfile::tempdir()?;
        let worktree = tempfile::tempdir()?;
        let paths = ["Beacon frame.png", "Lantern frame.png"];
        for path in paths {
            fs::write(worktree.path().join(path), [b"\x89PNG\r\n\x1a\n".as_slice(), path.as_bytes()].concat())?;
        }
        let role = Role::UiDesign2d;
        let receipt = write_sprites(project.path(), worktree.path(), "idea", role, "outline", &paths)?;
        let event = receipt.event_line().unwrap();
        let receipt = Reference::in_event(&event).unwrap();
        assert_eq!(receipt.kind().tool(), "sprite_tool");
        let assets = receipt.resolve(project.path(), worktree.path(), "idea", role)?;
        assert_eq!(assets.len(), paths.len());
        for (asset, path) in assets.iter().zip(paths) {
            let recorded = fs::read(project.path().join(&asset.relative))?;
            assert_eq!(recorded, fs::read(worktree.path().join(path))?);
            assert_eq!(asset.sha256, sha(&recorded));
        }
        assert!(receipt.resolve(project.path(), project.path(), "idea", role).is_err());
        assert!(receipt.resolve(project.path(), worktree.path(), "other", role).is_err());
        assert!(receipt.resolve(project.path(), worktree.path(), "idea", Role::Modeling3d).is_err());
        assert!(write_sprites(project.path(), worktree.path(), "idea", role, "outline", &["../escape.png"]).is_err());
        fs::remove_file(worktree.path().join(paths[0]))?;
        assert!(receipt.resolve(project.path(), worktree.path(), "idea", role).is_ok());
        Ok(())
    }

    #[test]
    fn recorded_sprite_selection_checks_both_copies_and_exact_path() -> Result<()> {
        let project = tempfile::tempdir()?;
        let worktree = tempfile::tempdir()?;
        let source = "_Staging/idea/sprites/Beacon.png";
        let path = worktree.path().join(source);
        fs::create_dir_all(path.parent().unwrap())?;
        let bytes = b"\x89PNG\r\n\x1a\n sprite pixels";
        fs::write(&path, bytes)?;
        let role = Role::UiDesign2d;
        let receipt = write_sprites(project.path(), worktree.path(), "idea", role, "outline", &[source])?;
        let selection = SpriteSelection { receipt, index: 0 };
        let verify = |source| selection.verify(project.path(), worktree.path(), "idea", role, source);
        let asset = verify(source)?.image;
        assert_eq!(asset.sha256, sha(bytes));
        assert!(verify("_Staging/idea/sprites/Other.png").is_err());
        fs::write(&path, b"\x89PNG\r\n\x1a\n sprite PIXELS")?;
        assert!(verify(source).is_err());
        fs::write(&path, bytes)?;
        fs::write(project.path().join(asset.relative), b"\x89PNG\r\n\x1a\n sprite PIXELS")?;
        assert!(verify(source).is_err());
        Ok(())
    }

    #[test]
    fn saved_capture_is_scoped_and_rejects_a_replaced_receipt() {
        let project = tempfile::tempdir().unwrap();
        let worktree = tempfile::tempdir().unwrap();
        let folder = project
            .path()
            .join(".gamedev-studio/previews/idea-01/vfx/Ember/capture-old");
        fs::create_dir_all(&folder).unwrap();
        let files = [
            "contact-sheet.png",
            "frame_000-0.500s.png",
            "frame_001-1.000s.png",
        ]
        .into_iter()
        .map(|name| File {
            name: name.into(),
            sha256: sha(name.as_bytes()),
            original: None,
        })
        .collect();
        let manifest = Manifest {
            kind: Kind::Vfx,
            idea: "idea-01".into(),
            role: Role::Modeling3d,
            worktree: worktree.path().canonicalize().unwrap(),
            files,
            atlas: None,
            motion: Vec::new(),
            motion_glb_sha256: None,
        };
        let bytes = serde_json::to_vec(&manifest).unwrap();
        let path = folder.join(RECEIPT);
        fs::write(&path, &bytes).unwrap();
        let hint = json!({"effect":"Ember","capture":"capture-old","sha256":sha(&bytes)});
        let event = format!("{EVENT_PREFIX}{hint}\narguments:\n{{}}\n\nresult:\n{{}}");
        let receipt = Reference::in_event(&event).unwrap();
        let open = || receipt.resolve(project.path(), worktree.path(), "idea-01", Role::Modeling3d);
        let assets = open().unwrap();
        assert_eq!(assets.len(), 3);
        assert!(assets[0]
            .relative
            .ends_with("capture-old/contact-sheet.png"));
        assert_eq!(assets[0].sha256, sha(b"contact-sheet.png"));
        assert_eq!(receipt.vfx_frame_times(&assets), Some(vec![0.5, 1.0]));
        let mut samples = assets;
        samples[1].relative.set_file_name("frame_000-0.500125s.png");
        samples.push(Asset { relative: PathBuf::from("preview.gif"), sha256: sha(b"gif") });
        assert_eq!(receipt.vfx_frame_times(&samples), Some(vec![0.500125, 1.0]));
        samples[2].relative.set_file_name("frame_001-0.500125s.png");
        assert_eq!(receipt.vfx_frame_times(&samples), None);
        samples[2].relative.set_file_name("frame_002-1.0s.png");
        assert_eq!(receipt.vfx_frame_times(&samples), None);
        assert!(receipt
            .resolve(project.path(), project.path(), "idea-01", Role::Modeling3d)
            .is_err());
        assert!(receipt
            .resolve(project.path(), worktree.path(), "idea-01", Role::UiDesign2d)
            .is_err());
        assert!(receipt
            .resolve(
                project.path(),
                worktree.path(),
                "../idea-01",
                Role::Modeling3d
            )
            .is_err());
        assert!(Reference::parse(
            json!({"effect":"Ember","capture":"../capture-old","sha256":sha(&bytes)})
        )
        .is_none());
        let retired = worktree.path().canonicalize().unwrap();
        worktree.close().unwrap();
        assert!(receipt
            .resolve(project.path(), &retired, "idea-01", Role::Modeling3d)
            .is_ok());
        fs::write(&path, b"replaced").unwrap();
        assert!(receipt
            .resolve(project.path(), &retired, "idea-01", Role::Modeling3d)
            .is_err());
    }

    #[test]
    fn motion_receipt_binds_layout_and_rejects_incorrect_png_extent() -> Result<()> {
        let project = tempfile::tempdir()?;
        let source = tempfile::tempdir()?;
        let png = source.path().join("recorded.png");
        image::RgbaImage::new(96, 66).save(&png)?;
        let layout = MotionLayout {
            clip: Some("Walk".into()),
            angles: vec!["Front".into(), "Side".into()],
            times_s: vec![0.0, 0.5, 1.0],
            cell_width: 32,
            cell_height: 32,
            header_height: 2,
            loop_seam: None,
            root_displacements_m: None,
        };
        let role = Role::AnimationRigging;
        let write = |layouts, glb_sha256| write_motion_contact_sheets(
            project.path(), project.path(), "motion", role, source.path(), &["recorded.png"],
            &RecordedMotion { layouts, glb_sha256 },
        );
        let read = |receipt: &Reference, role| receipt.recorded_motion(project.path(), project.path(), "motion", role);
        let legacy = read(&write(Vec::new(), None)?, role)?;
        assert!(legacy.layouts.is_empty() && legacy.glb_sha256.is_none());
        let legacy_layouts = read(&write(vec![layout.clone()], None)?, role)?;
        assert_eq!(legacy_layouts.layouts.len(), 1);
        assert!(legacy_layouts.glb_sha256.is_none());
        let glb_sha = sha(b"Private model bytes");
        assert!(write(Vec::new(), Some(glb_sha.clone())).is_err());
        assert!(write(vec![layout.clone()], Some("not-a-sha".into())).is_err());
        let seam = MotionSeam::measured(0.0125, 3.25).unwrap();
        let displacement = vec![[0., 0., 0.], [0., 0., 0.5], [0., 0., 1.]];
        let measured = MotionLayout {
            loop_seam: Some(seam),
            root_displacements_m: Some(displacement.clone()),
            ..layout.clone()
        };
        let wrong_sample_count = MotionLayout {
            root_displacements_m: Some(vec![[0.; 3]]),
            ..layout.clone()
        };
        assert!(write(vec![wrong_sample_count], None).is_err());
        assert!(MotionSeam::measured(-1., 0.).is_none());
        assert!(MotionSeam::measured(0., f32::NAN).is_none());
        assert!(MotionSeam::measured(0., 240.).is_none());
        let bad_measurement = MotionLayout {
            loop_seam: Some(MotionSeam { position_m: -1., rotation_deg: 0.0 }),
            ..layout.clone()
        };
        assert!(write(vec![bad_measurement], None).is_err());
        let receipt = write(vec![measured], Some(glb_sha.clone()))?;
        let captured = read(&receipt, role)?;
        assert_eq!(captured.glb_sha256.as_deref(), Some(glb_sha.as_str()));
        let layouts = captured.layouts;
        assert_eq!(layouts[0].loop_seam, Some(seam));
        assert_eq!(layouts[0].root_displacements_m.as_ref(), Some(&displacement));
        assert_eq!(layouts[0].cell(1, 2), Some([64, 34, 32, 32]));
        assert_eq!(layouts[0].cell(2, 0), None);
        assert!(read(&receipt, Role::Modeling3d).is_err());
        let (folder, _) = receipt.open_manifest(project.path(), project.path(), "motion", role)?;
        let manifest = project.path().join(folder).join(RECEIPT);
        let altered = fs::read_to_string(&manifest)?.replace("Front", "Rear");
        fs::write(manifest, altered)?;
        assert!(read(&receipt, role).is_err());
        let bad = MotionLayout { cell_width: 33, ..layout.clone() };
        assert!(write(vec![bad], None).is_err());
        let turntable = MotionLayout { clip: None, times_s: vec![0.0], ..layout };
        assert_eq!(turntable.cell(1, 0), Some([32, 2, 32, 32]));
        Ok(())
    }

    #[test]
    fn motion_contact_sheets_archive_separate_requests_and_refuse_other_roles() -> Result<()> {
        let project = tempfile::tempdir()?;
        let worktree = tempfile::tempdir()?;
        let source = tempfile::tempdir()?;
        let names = ["first.png", "second.png"];
        let role = Role::AnimationRigging;
        let write = |role| write_motion_contact_sheets(
            project.path(), worktree.path(), "motion", role, source.path(), &names, &RecordedMotion::default(),
        );
        let resolve = |receipt: &Reference| receipt.resolve(project.path(), worktree.path(), "motion", role);
        let png = |label: &str| [b"\x89PNG\r\n\x1a\n".as_slice(), label.as_bytes()].concat();
        fs::write(source.path().join(names[0]), png("original A"))?;
        fs::write(source.path().join(names[1]), png("original B"))?;
        let first = write(role)?;
        fs::write(source.path().join(names[1]), png("new B"))?;
        let next = write(role)?;
        assert!(write(Role::AudioSound).is_err());
        assert!(first.resolve(project.path(), project.path(), "motion", role).is_err());
        assert!(first.kind().submission_kind(role).is_none());
        let first = Reference::in_event(&first.event_line().unwrap()).unwrap();
        let originals = resolve(&first)?;
        let newer = resolve(&next)?;
        assert_ne!(originals[1].relative, newer[1].relative);
        assert_eq!(fs::read(project.path().join(&originals[0].relative))?, png("original A"));
        assert_eq!(fs::read(project.path().join(&originals[1].relative))?, png("original B"));
        assert_eq!(fs::read(project.path().join(&newer[1].relative))?, png("new B"));
        Ok(())
    }

    #[test]
    fn terrain_preview_retains_exact_bytes_and_producing_scope() {
        let project = tempfile::tempdir().unwrap();
        let worktree = tempfile::tempdir().unwrap();
        let png = studio_media::exposure::encode_png(1, 1, vec![32, 96, 64, 255]).unwrap();
        let receipt = write_terrain_preview(
            project.path(), worktree.path(), "terrain-idea", Role::Modeling3d, &png,
        ).unwrap();
        let assets = receipt.resolve(project.path(), worktree.path(), "terrain-idea", Role::Modeling3d).unwrap();
        assert_eq!(assets.len(), 1);
        assert_eq!(assets[0].sha256, sha(&png));
        assert_eq!(fs::read(project.path().join(&assets[0].relative)).unwrap(), png);
        assert!(receipt.resolve(project.path(), project.path(), "terrain-idea", Role::Modeling3d).is_err());
        assert!(receipt.resolve(project.path(), worktree.path(), "other-idea", Role::Modeling3d).is_err());
        assert!(write_terrain_preview(
            project.path(), worktree.path(), "terrain-idea", Role::AudioSound, &png,
        ).is_err());
        assert!(write_terrain_preview(
            project.path(), worktree.path(), "terrain-idea", Role::Modeling3d, b"invalid",
        ).is_err());
    }

    #[test]
    fn accessibility_preview_binds_the_original_pixels_and_scope() -> Result<()> {
        let project = tempfile::tempdir()?;
        let worktree = tempfile::tempdir()?;
        let role = Role::QaTelemetry;
        let idea = "accessibility-idea";
        let png = studio_media::exposure::encode_png(1, 1, vec![20, 90, 70, 255])?;
        let preview = write_accessibility_preview(project.path(), worktree.path(), idea, role, &png)?;
        let line = preview.event_line().unwrap();
        let recorded = Reference::in_event(&line).unwrap();
        assert_eq!(recorded.kind(), Kind::AccessibilityAudit);
        assert_eq!(recorded.kind().submission_kind(role), None);
        let assets = recorded.resolve(project.path(), worktree.path(), idea, role)?;
        assert_eq!(assets.len(), 1);
        let path = project.path().join(&assets[0].relative);
        assert_eq!(fs::read(&path)?, png);
        assert_eq!(assets[0].sha256, sha(&png));
        assert!(recorded.resolve(project.path(), worktree.path(), "another-idea", role).is_err());
        assert!(recorded.resolve(project.path(), project.path(), idea, role).is_err());
        assert!(recorded.resolve(project.path(), worktree.path(), idea, Role::UiDesign2d).is_err());
        assert!(write_accessibility_preview(project.path(), worktree.path(), idea, Role::AudioSound, &png).is_err());
        Ok(())
    }

    #[test]
    fn ui_resolution_matrix_preserves_order_scope_and_separate_runs() -> Result<()> {
        let project = tempfile::tempdir()?;
        let worktree = tempfile::tempdir()?;
        let source = tempfile::tempdir()?;
        let role = Role::QaTelemetry;
        let idea = "ui-matrix-idea";
        let names = ["wide.png", "large.png", "ultrawide.png", "tall.png"];
        let write_images = |run: u8| -> Result<Vec<Vec<u8>>> {
            names.iter().enumerate().map(|(index, name)| {
                let png = studio_media::exposure::encode_png(1, 1, vec![run, index as u8, 70, 255])?;
                fs::write(source.path().join(name), &png)?;
                Ok(png)
            }).collect()
        };
        let first_pixels = write_images(10)?;
        let first = write_ui_wireframes(Kind::UiResolutionMatrix, project.path(), worktree.path(), idea, role, source.path(), &names)?;
        let second_pixels = write_images(11)?;
        let second = write_ui_wireframes(Kind::UiResolutionMatrix, project.path(), worktree.path(), idea, role, source.path(), &names)?;
        for (receipt, expected) in [(&first, first_pixels), (&second, second_pixels)] {
            assert_eq!(receipt.kind(), Kind::UiResolutionMatrix);
            assert_eq!(receipt.kind().submission_kind(role), None);
            let assets = receipt.resolve(project.path(), worktree.path(), idea, role)?;
            assert_eq!(assets.len(), names.len());
            for ((asset, png), name) in assets.iter().zip(expected).zip(names) {
                assert_eq!(fs::read(project.path().join(&asset.relative))?, png);
                assert_eq!(asset.sha256, sha(&png));
                assert!(Path::new(&asset.relative).to_string_lossy().ends_with(name));
            }
        }
        assert!(first.resolve(project.path(), worktree.path(), "different-idea", role).is_err());
        assert!(first.resolve(project.path(), project.path(), idea, role).is_err());
        assert!(first.resolve(project.path(), worktree.path(), idea, Role::UiDesign2d).is_err());
        assert!(write_ui_wireframes(Kind::UiResolutionMatrix, project.path(), worktree.path(), idea, Role::AudioSound, source.path(), &names).is_err());
        assert!(write_ui_wireframes(Kind::UiResolutionMatrix, project.path(), worktree.path(), idea, role, source.path(), &names[..3]).is_err());

        assert!(write_ui_wireframes(
            Kind::UiScreenPreview, project.path(), worktree.path(), idea, role, source.path(), &names,
        ).is_err());
        let systems = Role::UnitySystems;
        let screen = write_ui_wireframes(
            Kind::UiScreenPreview, project.path(), worktree.path(), idea, systems, source.path(), &names,
        )?;
        assert_eq!(screen.kind(), Kind::UiScreenPreview);
        assert_eq!(screen.resolve(project.path(), worktree.path(), idea, systems)?.len(), names.len());
        assert!(screen.resolve(project.path(), worktree.path(), idea, role).is_err());
        Ok(())
    }

    #[test]
    fn timeline_capture_uses_the_typed_history_marker() {
        for kind in [Kind::Cutscene, Kind::AnimationFrames, Kind::TextureUpscale, Kind::ShaderPreview, Kind::TerrainGenerate, Kind::MotionContactSheets, Kind::AccessibilityAudit, Kind::LevelSketch, Kind::UiResolutionMatrix, Kind::UiScreenPreview] {
            let reference = json!({
                "kind":kind, "effect":"Pier", "capture":"capture-test", "sha256":sha(b"manifest")
            });
            let item = |tool: &str| {
                json!({
                    "type":"mcpToolCall","id":"sample","server":crate::codex::agent::STUDIO_MCP_SERVER,
                    "tool":tool,"status":"completed","arguments":{},
                    "result":{"structuredContent":{"previewReceipt":reference}}
                })
            };
            let (_, _, body, _, _) = crate::timeline::describe_item(&item(kind.tool()));
            assert_eq!(Reference::in_event(&body).unwrap().kind(), kind);
            let (_, _, wrong, _, _) = crate::timeline::describe_item(&item("vfx_preview"));
            assert!(Reference::in_event(&wrong).is_none());
            let wrong_prefix = format!("{EVENT_PREFIX}{reference}");
            assert!(Reference::in_event(&wrong_prefix).is_none());
        }
    }

    #[test]
    fn managed_event_retains_the_reference_in_large_results() {
        let make = |server: &str, is_error: bool| {
            json!({
                "type":"mcpToolCall", "id":"sample", "server":server, "tool":"vfx_preview",
                "status":"completed", "arguments":{"name":"Ember"},
                "result":{"isError":is_error,"structuredContent":{
                    "previewReceipt":{"effect":"Ember","capture":"capture-one","sha256":sha(b"manifest")},
                    "frames":"f".repeat(crate::timeline::BODY_CAP + 1024),
                }}
            })
        };
        let managed = crate::codex::agent::STUDIO_MCP_SERVER;
        let (_, _, body, _, _) = crate::timeline::describe_item(&make(managed, false));
        let (capped, truncated) = crate::timeline::cap_body(&body, crate::timeline::BODY_CAP);
        assert!(truncated && Reference::in_event(&capped).is_some());
        for (server, error) in [("unmanaged", false), (managed, true)] {
            let (_, _, body, _, _) = crate::timeline::describe_item(&make(server, error));
            assert!(Reference::in_event(&body).is_none());
        }
    }
}
