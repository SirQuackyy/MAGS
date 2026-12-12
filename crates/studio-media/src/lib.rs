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
//! | [`voice`] | Voice Quick Edit: push-to-talk capture, 16 kHz WAV, whisper.cpp / OpenAI transcription |
//! | [`library`] | `asset_library_search` / `asset_library_fetch` (Poly Haven, ambientCG, local packs) |
//! | [`genapi`] | HTTPS client for the paid generation APIs (exact-host allowlist, env keys, redaction) |
//! | [`imagegen`] | `image_generate` (OpenAI Images API, style-bible prompts) |
//! | [`tile`] | texture edge-seam check + mirror/blend tileable fix (`image_generate`, `texture_tileable`) |
//! | [`audiogen`] | `audio_generate` / `voice_list` (ElevenLabs SFX, music, TTS) |
//! | [`loop_seam`] | loop-point check for music/ambience (head/tail RMS, wrap click) |
//! | [`music`] | adaptive music: tempo/beat-grid detection, stem alignment + bar-exact fitting, stem mastering, preview mix buffers |
//! | [`a11y`], [`a11y_audit`] | `accessibility_audit` (CVD simulation, WCAG contrast, flashes, input/subtitle checks) |
//! | [`store_kit`], [`trailer`] | Store kit panel (Steam/itch image presets, ffmpeg highlight cuts, GIFs, screenshots) |
//! | [`heatmap`] | `playtest_heatmap` (gaussian splats over a top-down level capture) |
//! | [`contact_sheet`] | `cutscene_preview` contact sheets |
//! | [`vfx_textures`] | VFX generator: procedural particle textures, offline effect sketches, preview GIF args |
//! | [`exposure`] | lighting assistant: luminance histogram, clipped/crushed %, exposure verdict |
//! | [`golden`] | golden-image screenshot regression (ΔE / SSIM / AA tolerance / masks) |
//! | [`lipsync`], [`dubbing`] | `lipsync_generate` viseme tracks; `voice_dub` (ElevenLabs dubbing / timestamped TTS, forced alignment) |
//! | [`tripo`] | `model_from_image` (Tripo 3D image → model API v3: upload, task, poll, signed download) |
//! | [`pbr`] | `material_generate` / `material_from_textures` (albedo → height/normal/roughness/AO/metallic, URP packing) |
//! | [`color_cluster`] | `level_sketch` image import (cell colours → k-means palette) |
//! | [`anim2d`], [`imageedit`] | 2D animation suite: strip split, pivot alignment, palette lock, onion skin, grid spritesheets; OpenAI image edits with reference sprites |
//!
//! Every report type serialises to camelCase JSON for MCP responses.

pub mod a11y;
pub mod a11y_audit;
pub mod anim2d;
pub mod audio;
pub mod audiogen;
pub mod color_cluster;
pub mod contact_sheet;
pub mod exposure;
pub mod font_charset;
pub mod dubbing;
pub mod extmodels;
pub mod genapi;
pub mod golden;
pub mod heatmap;
pub mod image_diff;
pub mod imagegen;
pub mod imageedit;
pub mod library;
pub mod lipsync;
pub mod localization;
pub mod loop_seam;
pub mod music;
pub mod pbr;
pub mod player;
pub mod sfx;
pub mod sprite;
pub mod sprite_ops;
pub mod store_kit;
pub mod style;
pub mod tile;
pub mod trailer;
pub mod tripo;
pub mod upscale;
pub mod uxml;
pub mod voice;
pub mod voice_batch;
pub mod vfx_textures;

/// Forward-slash path relative to `root` when possible (stable in reports across OSes).
pub(crate) fn rel_path(root: &std::path::Path, p: &std::path::Path) -> String {
    let r = p.strip_prefix(root).unwrap_or(p);
    r.to_string_lossy().replace('\\', "/")
}
