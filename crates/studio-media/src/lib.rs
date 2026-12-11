//! Media tooling for GameDev Agent Studio's 2D/UI and audio agents.
//!
//! | module | backs MCP tool |
//! |---|---|
//! | [`audio`] | `audio_batch_master` (+ waveform/LUFS readouts in the review queue) |
//! | [`player`] | review-queue click-to-play / loop tester (Windows, macOS) |
//! | [`sprite`] | sprite/alpha/mip inspector, `oxipng` optimisation |
//! | [`image_diff`] | before/after heat-map in the visual diff review |
//! | [`uxml`] | `ui_resolution_matrix_renderer` |
//! | [`localization`] | `localization_string_extractor` |
//! | [`style`] | `style_bible_checker` (heuristic pre-filter, not CLIP) |
//! | [`sfx`] | `sfx_generate` (sfxr-style procedural SFX, no API key) |
//! | [`sprite_ops`] | `sprite_tool` (atlas packing, grid slicing, pixelate, palette ops, outline/trim/pad) |
//! | [`library`] | `asset_library_search` / `asset_library_fetch` (Poly Haven, ambientCG, local packs) |
//! | [`a11y`], [`a11y_audit`] | `accessibility_audit` (CVD simulation, WCAG contrast, flashes, input/subtitle checks) |
//! | [`store_kit`], [`trailer`] | Store kit panel (Steam/itch image presets, ffmpeg highlight cuts, GIFs, screenshots) |
//!
//! Every report type serialises to camelCase JSON for MCP responses.

pub mod a11y;
pub mod a11y_audit;
pub mod audio;
pub mod image_diff;
pub mod localization;
pub mod library;
pub mod player;
pub mod sfx;
pub mod sprite;
pub mod sprite_ops;
pub mod store_kit;
pub mod style;
pub mod trailer;
pub mod uxml;

/// Forward-slash path relative to `root` when possible (stable in reports across OSes).
pub(crate) fn rel_path(root: &std::path::Path, p: &std::path::Path) -> String {
    let r = p.strip_prefix(root).unwrap_or(p);
    r.to_string_lossy().replace('\\', "/")
}
