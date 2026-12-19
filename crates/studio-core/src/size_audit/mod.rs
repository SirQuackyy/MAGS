//! Build-size & asset optimizer.
//!
//! * [`audit`] — per-platform rules over the import settings the bridge's `import_audit`
//!   command reports (textures, audio, models), each with an estimated saving and, where it is
//!   safe, a concrete [`ImportFix`] the bridge's `import_fix` command applies.
//! * [`build_report`] — size by category / asset after a player build (bridge JSON written by
//!   `build_player`, or the "Build Report" section Unity prints to Editor.log) and deltas
//!   between builds.
//! * [`addressables`] — Addressables group / bundle breakdown from the group assets and the built
//!   bundle folders (no Addressables API needed).
//! * [`lod`] — auto-LOD for `.glb` models through the meshoptimizer capability (gltfpack).
//! * [`journal_append`] / [`journal_pop`] — undo for applied import fixes (previous values).

pub mod addressables;
pub mod build_report;
pub mod lod;

use crate::code_health::Severity;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

/// Unity build platform family for importer overrides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Standalone,
    Android,
    Ios,
    Webgl,
}

impl Platform {
    /// `windows64` / `macos` / `linux64` / `desktop` → Standalone, `android`, `ios` / `iphone`, `webgl`.
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "standalone" | "desktop" | "windows" | "windows64" | "win64" | "macos" | "osx" | "linux" | "linux64" | "pc" => Some(Platform::Standalone),
            "android" => Some(Platform::Android),
            "ios" | "iphone" => Some(Platform::Ios),
            "webgl" | "web" => Some(Platform::Webgl),
            _ => None,
        }
    }

    /// Platform string for `TextureImporter.GetPlatformTextureSettings` / `AudioImporter` overrides.
    pub fn unity_name(self) -> &'static str {
        match self {
            Platform::Standalone => "Standalone",
            Platform::Android => "Android",
            Platform::Ios => "iPhone",
            Platform::Webgl => "WebGL",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Platform::Standalone => "Desktop",
            Platform::Android => "Android",
            Platform::Ios => "iOS",
            Platform::Webgl => "WebGL",
        }
    }

    pub fn mobile(self) -> bool {
        matches!(self, Platform::Android | Platform::Ios)
    }

    /// Download size matters (mobile stores, browsers).
    pub fn size_sensitive(self) -> bool {
        self != Platform::Standalone
    }

    pub const ALL: [Platform; 4] = [Platform::Standalone, Platform::Android, Platform::Ios, Platform::Webgl];
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TextureInfo {
    pub path: String,
    /// Source image size (before max-size clamping).
    pub width: u32,
    pub height: u32,
    /// Effective max size for this platform (override or default).
    pub max_size: u32,
    /// `TextureImporterFormat` name for this platform (`Automatic`, `ASTC_6x6`, `DXT5`…).
    pub format: String,
    /// What `Automatic` resolves to on this platform (`TextureImporter.GetAutomaticFormat`).
    pub auto_format: String,
    /// `Uncompressed` / `Compressed` / `CompressedHQ` / `CompressedLQ`.
    pub compression: String,
    pub overridden: bool,
    pub mipmaps: bool,
    /// `Default` / `NormalMap` / `Sprite` / `GUI` / `Lightmap` / …
    pub texture_type: String,
    pub srgb: bool,
    /// `None` / `ToNearest` / `ToLarger` / `ToSmaller`.
    pub npot_scale: String,
    pub readable: bool,
    /// `Point` / `Bilinear` / `Trilinear`.
    pub filter_mode: String,
    pub file_bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AudioInfo {
    pub path: String,
    pub length: f64,
    pub channels: u32,
    pub frequency: u32,
    /// `DecompressOnLoad` / `CompressedInMemory` / `Streaming`.
    pub load_type: String,
    /// `PCM` / `Vorbis` / `ADPCM` / `MP3` / `AAC`…
    pub compression_format: String,
    pub quality: f64,
    /// `PreserveSampleRate` / `OptimizeSampleRate` / `OverrideSampleRate`.
    pub sample_rate_setting: String,
    pub sample_rate: u32,
    pub force_to_mono: bool,
    pub overridden: bool,
    pub file_bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ModelInfo {
    pub path: String,
    pub triangles: u64,
    pub vertices: u64,
    pub meshes: u32,
    pub readable: bool,
    /// `Off` / `Low` / `Medium` / `High`.
    pub mesh_compression: String,
    pub uv_channels: u32,
    pub blend_shapes: u32,
    pub skinned: bool,
    pub has_lod_group: bool,
    pub file_bytes: u64,
}

/// What `import_audit` returns.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ImportData {
    pub platform: String,
    pub textures: Vec<TextureInfo>,
    pub audio: Vec<AudioInfo>,
    pub models: Vec<ModelInfo>,
    pub truncated: bool,
}

/// A settings change for one asset (`import_fix` input).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportFix {
    pub path: String,
    /// `texture` / `audio` / `model`.
    pub kind: String,
    pub settings: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SizeFinding {
    pub rule: String,
    pub severity: Severity,
    pub path: String,
    pub kind: String,
    pub message: String,
    /// Estimated bytes saved (build size / memory) when the fix is applied.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saving_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<ImportFix>,
    /// `true` for large meshes without LODs: the fix is "Generate LODs", not an import setting.
    #[serde(default)]
    pub lod: bool,
}

pub const RULES: &[(&str, &str)] = &[
    ("tex-oversize", "texture max size larger than it can be shown on this platform"),
    ("tex-uncompressed", "large uncompressed texture"),
    ("tex-format", "texture format that does not suit the platform (ASTC on mobile, BC/DXT on desktop)"),
    ("tex-ui-mipmaps", "mipmaps on a UI / sprite texture (+33 % memory, never sampled)"),
    ("tex-missing-mipmaps", "3D texture without mipmaps (shimmering + bandwidth)"),
    ("tex-srgb-data", "data map (normal / mask / roughness…) imported as sRGB colour"),
    ("tex-npot", "non-power-of-two texture without NPOT scaling"),
    ("tex-readable", "Read/Write enabled (keeps a CPU copy: double memory)"),
    ("audio-long-decompress", "long clip decompressed on load (huge PCM in memory)"),
    ("audio-short-streaming", "very short clip streamed (stream overhead, latency)"),
    ("audio-pcm", "long clip stored as PCM (uncompressed)"),
    ("audio-sample-rate", "sample rate above 44.1 kHz kept"),
    ("audio-stereo-sfx", "short stereo sound effect (mono halves the size)"),
    ("mesh-readable", "mesh Read/Write enabled (keeps a CPU copy)"),
    ("mesh-compression-off", "large mesh without mesh compression on a size-sensitive platform"),
    ("mesh-uv-channels", "many UV channels (UV2+ only matter for lightmaps / custom shaders)"),
    ("mesh-no-lod", "large static mesh without LODs"),
];

fn is_pow2(n: u32) -> bool {
    n != 0 && n & (n - 1) == 0
}

fn lower(s: &str) -> String {
    s.to_ascii_lowercase()
}

fn is_ui_texture(t: &TextureInfo) -> bool {
    let p = lower(&t.path);
    t.texture_type == "Sprite" || t.texture_type == "GUI" || p.contains("/ui/") || p.contains("/hud/") || p.contains("/icons/")
}

fn is_icon(t: &TextureInfo) -> bool {
    let name = lower(t.path.rsplit('/').next().unwrap_or(&t.path));
    name.starts_with("icon") || name.contains("_icon") || lower(&t.path).contains("/icons/")
}

fn data_map_kind(path: &str) -> Option<&'static str> {
    let stem = lower(path.rsplit('/').next().unwrap_or(path));
    let stem = stem.rsplit_once('.').map(|(s, _)| s).unwrap_or(&stem);
    let has = |suffixes: &[&str]| suffixes.iter().any(|s| stem.ends_with(s) || stem.contains(&format!("{s}_")));
    if has(&["_normal", "_nrm", "_norm", "_n", "_nor", "normalmap", "_nor_gl"]) {
        Some("normal")
    } else if has(&["_rough", "_roughness", "_metal", "_metallic", "_mask", "_ao", "_occlusion", "_height", "_mra", "_orm", "_arm", "_smoothness", "_spec", "_displacement", "_disp"]) {
        Some("mask")
    } else {
        None
    }
}

/// Bytes per pixel of a texture format (block-compressed formats amortised).
fn bpp(format: &str, compression: &str, platform: Platform) -> f64 {
    let f = format.to_ascii_uppercase();
    match f.as_str() {
        "RGBA32" | "ARGB32" | "BGRA32" => 4.0,
        "RGB24" => 3.0,
        "RGBA16" | "ARGB16" | "RGB16" | "R16" | "RHALF" => 2.0,
        "ALPHA8" | "R8" => 1.0,
        "RGBAHALF" => 8.0,
        "RGBAFLOAT" => 16.0,
        "DXT1" | "BC4" | "ETC_RGB4" | "ETC2_RGB4" | "ETC2_RGB4_PUNCHTHROUGH_ALPHA" | "EAC_R" => 0.5,
        "DXT5" | "BC5" | "BC6H" | "BC7" | "ETC2_RGBA8" | "EAC_RG" | "ASTC_4X4" | "ASTC_HDR_4X4" => 1.0,
        "ASTC_5X5" | "ASTC_HDR_5X5" => 0.64,
        "ASTC_6X6" | "ASTC_HDR_6X6" => 0.445,
        "ASTC_8X8" | "ASTC_HDR_8X8" => 0.25,
        "ASTC_10X10" | "ASTC_HDR_10X10" => 0.16,
        "ASTC_12X12" | "ASTC_HDR_12X12" => 0.111,
        // Automatic: depends on the compression quality setting and the platform default
        _ => match compression {
            "Uncompressed" => 4.0,
            "CompressedHQ" => 1.0,
            "CompressedLQ" => if platform.mobile() { 0.25 } else { 0.5 },
            _ => if platform.mobile() { 0.445 } else { 1.0 },
        },
    }
}

/// The format actually used: the override, else what `Automatic` resolves to.
fn effective_format(t: &TextureInfo) -> &str {
    if t.format == "Automatic" && !t.auto_format.is_empty() { &t.auto_format } else { &t.format }
}

/// Size after max-size clamping (aspect kept).
fn effective_dims(t: &TextureInfo) -> (u32, u32) {
    let (w, h) = (t.width.max(1), t.height.max(1));
    let m = w.max(h);
    if t.max_size > 0 && m > t.max_size {
        let s = t.max_size as f64 / m as f64;
        (((w as f64) * s).round().max(1.0) as u32, ((h as f64) * s).round().max(1.0) as u32)
    } else {
        (w, h)
    }
}

/// Estimated in-build bytes for a texture with the given settings.
pub fn texture_bytes(t: &TextureInfo, platform: Platform) -> u64 {
    let (w, h) = effective_dims(t);
    let mut b = w as f64 * h as f64 * bpp(effective_format(t), &t.compression, platform);
    if t.mipmaps {
        b *= 4.0 / 3.0;
    }
    b as u64
}

fn with(t: &TextureInfo, f: impl FnOnce(&mut TextureInfo)) -> TextureInfo {
    let mut c = t.clone();
    f(&mut c);
    c
}

fn tex_fix(t: &TextureInfo, settings: Value) -> Option<ImportFix> {
    Some(ImportFix { path: t.path.clone(), kind: "texture".into(), settings: settings.as_object().cloned().unwrap_or_default() })
}

/// Texture size limit for this platform and usage.
pub fn texture_limit(t: &TextureInfo, platform: Platform) -> u32 {
    if is_icon(t) {
        if platform.mobile() { 256 } else { 512 }
    } else if is_ui_texture(t) {
        if platform.mobile() { 1024 } else { 2048 }
    } else if platform == Platform::Standalone {
        4096
    } else {
        2048
    }
}

/// Mobile format recommendation: ASTC 6x6 (good quality/size balance; 4x4 for UI with alpha detail).
fn mobile_format(t: &TextureInfo) -> &'static str {
    if is_ui_texture(t) { "ASTC_4x4" } else { "ASTC_6x6" }
}

fn audit_texture(t: &TextureInfo, p: Platform, out: &mut Vec<SizeFinding>) {
    let now = texture_bytes(t, p);
    let push = |out: &mut Vec<SizeFinding>, rule: &str, sev: Severity, msg: String, after: Option<TextureInfo>, fix: Option<ImportFix>| {
        let saving = after.map(|a| now.saturating_sub(texture_bytes(&a, p))).filter(|s| *s > 0);
        out.push(SizeFinding { rule: rule.into(), severity: sev, path: t.path.clone(), kind: "texture".into(), message: msg, saving_bytes: saving, fix, lod: false });
    };
    let (w, h) = effective_dims(t);
    let limit = texture_limit(t, p);
    if w.max(h) > limit {
        push(out, "tex-oversize", if w.max(h) >= limit * 2 { Severity::High } else { Severity::Medium }, format!("{}×{} on {} (limit {limit} for this kind of texture)", w, h, p.label()), Some(with(t, |c| c.max_size = limit)), tex_fix(t, json!({"maxSize": limit})));
    }
    let pixel_art = t.filter_mode == "Point";
    let uncompressed = t.compression == "Uncompressed" || matches!(t.format.as_str(), "RGBA32" | "ARGB32" | "RGB24" | "RGBA16" | "ARGB16");
    if uncompressed && !pixel_art && w.max(h) >= 256 && !matches!(t.texture_type.as_str(), "Lightmap" | "Cookie" | "Cursor") {
        let fmt = if p.mobile() { mobile_format(t) } else { "Automatic" };
        push(
            out,
            "tex-uncompressed",
            Severity::Medium,
            format!("{}×{} stored uncompressed ({})", w, h, if t.format == "Automatic" { t.compression.clone() } else { t.format.clone() }),
            Some(with(t, |c| {
                c.compression = "Compressed".into();
                c.format = fmt.into();
            })),
            tex_fix(t, json!({"compression": "Compressed", "format": fmt})),
        );
    } else if !uncompressed {
        let f = effective_format(t).to_ascii_uppercase();
        if p.mobile() && (f.starts_with("DXT") || f.starts_with("BC") || f.starts_with("PVRTC")) {
            let fmt = mobile_format(t);
            push(out, "tex-format", Severity::Medium, format!("{} on {} (decompressed on the CPU or unsupported) — use ASTC", effective_format(t), p.label()), Some(with(t, |c| c.format = fmt.into())), tex_fix(t, json!({"format": fmt})));
        } else if p == Platform::Standalone && t.overridden && (f.starts_with("ASTC") || f.starts_with("ETC")) {
            push(out, "tex-format", Severity::Medium, format!("{} on desktop — most desktop GPUs need BC/DXT", t.format), None, tex_fix(t, json!({"format": "Automatic"})));
        } else if p.mobile() && !t.overridden && t.format == "Automatic" && !f.starts_with("ASTC") && w.max(h) >= 512 && !pixel_art {
            let fmt = mobile_format(t);
            push(out, "tex-format", Severity::Low, format!("no {} override — pin {fmt} so the player-settings default (ETC2 on some versions) is not used", p.label()), Some(with(t, |c| c.format = fmt.into())), tex_fix(t, json!({"format": fmt})));
        }
    }
    if t.mipmaps && is_ui_texture(t) {
        push(out, "tex-ui-mipmaps", Severity::Medium, "UI / sprite texture with mipmaps".into(), Some(with(t, |c| c.mipmaps = false)), tex_fix(t, json!({"mipmaps": false})));
    }
    if !t.mipmaps && matches!(t.texture_type.as_str(), "Default" | "NormalMap") && !is_ui_texture(t) && !pixel_art && w.max(h) >= 256 {
        push(out, "tex-missing-mipmaps", Severity::Low, "3D texture without mipmaps (aliasing, more memory bandwidth when far away)".into(), None, tex_fix(t, json!({"mipmaps": true})));
    }
    match data_map_kind(&t.path) {
        Some("normal") if t.texture_type != "NormalMap" && t.texture_type != "Sprite" => {
            push(out, "tex-srgb-data", Severity::Medium, "looks like a normal map but is imported as a colour texture".into(), None, tex_fix(t, json!({"textureType": "NormalMap"})));
        }
        Some("mask") if t.srgb && t.texture_type == "Default" => {
            push(out, "tex-srgb-data", Severity::Medium, "data map (mask / roughness / AO / height) imported as sRGB — values are gamma-shifted".into(), None, tex_fix(t, json!({"srgb": false})));
        }
        _ => {}
    }
    if (!is_pow2(t.width) || !is_pow2(t.height)) && matches!(t.texture_type.as_str(), "Default" | "NormalMap") && t.npot_scale == "None" && !is_ui_texture(t) && t.width > 0 {
        push(out, "tex-npot", Severity::Low, format!("{}×{} is not a power of two (no mipmaps / some compressed formats on older GPUs)", t.width, t.height), None, tex_fix(t, json!({"npotScale": "ToNearest"})));
    }
    if t.readable {
        push(out, "tex-readable", Severity::Medium, "Read/Write enabled — a CPU copy stays in memory".into(), None, tex_fix(t, json!({"readable": false})));
        if let Some(last) = out.last_mut() {
            last.saving_bytes = Some(now);
        }
    }
}

/// PCM bytes for the clip (16-bit).
fn pcm_bytes(a: &AudioInfo) -> u64 {
    (a.length.max(0.0) * a.frequency.max(1) as f64 * a.channels.max(1) as f64 * 2.0) as u64
}

fn is_music(a: &AudioInfo) -> bool {
    let p = lower(&a.path);
    p.contains("music") || p.contains("/mus_") || p.contains("mus_") || p.contains("ambien") || p.contains("/amb") || p.contains("soundtrack") || p.contains("/bgm")
}

fn audit_audio(a: &AudioInfo, p: Platform, out: &mut Vec<SizeFinding>) {
    let push = |out: &mut Vec<SizeFinding>, rule: &str, sev: Severity, msg: String, saving: Option<u64>, settings: Value| {
        out.push(SizeFinding {
            rule: rule.into(),
            severity: sev,
            path: a.path.clone(),
            kind: "audio".into(),
            message: msg,
            saving_bytes: saving.filter(|s| *s > 0),
            fix: Some(ImportFix { path: a.path.clone(), kind: "audio".into(), settings: settings.as_object().cloned().unwrap_or_default() }),
            lod: false,
        })
    };
    let pcm = pcm_bytes(a);
    if a.length > 10.0 && a.load_type == "DecompressOnLoad" {
        let to = if a.length > 30.0 || is_music(a) { "Streaming" } else { "CompressedInMemory" };
        push(out, "audio-long-decompress", if a.length > 30.0 { Severity::High } else { Severity::Medium }, format!("{:.0} s clip decompressed on load (~{} of PCM in memory)", a.length, crate::perf::fmt_bytes(pcm as f64)), Some(pcm * 9 / 10), json!({"loadType": to}));
    }
    if a.length > 0.0 && a.length < 2.0 && a.load_type == "Streaming" {
        push(out, "audio-short-streaming", Severity::Low, format!("{:.2} s clip is streamed (open-file overhead and latency)", a.length), None, json!({"loadType": "DecompressOnLoad"}));
    }
    if a.compression_format == "PCM" && a.length > 2.0 {
        push(out, "audio-pcm", Severity::Medium, format!("{:.0} s clip stored as PCM", a.length), Some(pcm * 7 / 8), json!({"compressionFormat": "Vorbis", "quality": 0.6}));
    }
    if a.frequency > 44_100 && a.sample_rate_setting == "PreserveSampleRate" {
        let saving = if a.compression_format == "PCM" { Some(pcm - pcm * 44_100 / a.frequency as u64) } else { None };
        push(out, "audio-sample-rate", Severity::Low, format!("{} Hz kept (inaudible above 44.1 kHz in games)", a.frequency), saving, json!({"sampleRateSetting": "OptimizeSampleRate"}));
    }
    if a.channels == 2 && a.length > 0.0 && a.length < 5.0 && !a.force_to_mono && !is_music(a) {
        let saving = if p.size_sensitive() || a.compression_format == "PCM" { Some(pcm / 2) } else { Some(pcm / 2 / 8) };
        push(out, "audio-stereo-sfx", Severity::Low, format!("{:.1} s stereo sound effect", a.length), saving, json!({"forceToMono": true}));
    }
}

/// Triangle count above which a static mesh should have LODs.
pub fn lod_threshold(p: Platform) -> u64 {
    if p.mobile() { 7_500 } else { 20_000 }
}

fn audit_model(m: &ModelInfo, p: Platform, out: &mut Vec<SizeFinding>) {
    let push = |out: &mut Vec<SizeFinding>, rule: &str, sev: Severity, msg: String, saving: Option<u64>, settings: Option<Value>, lod: bool| {
        out.push(SizeFinding {
            rule: rule.into(),
            severity: sev,
            path: m.path.clone(),
            kind: "model".into(),
            message: msg,
            saving_bytes: saving.filter(|s| *s > 0),
            fix: settings.map(|s| ImportFix { path: m.path.clone(), kind: "model".into(), settings: s.as_object().cloned().unwrap_or_default() }),
            lod,
        })
    };
    if m.readable {
        // position + normal + tangent + 2 UVs ≈ 48 bytes per vertex kept on the CPU
        push(out, "mesh-readable", Severity::Medium, format!("Read/Write enabled on {} vertices — only needed for runtime mesh access / non-convex MeshColliders on scaled objects", m.vertices), Some(m.vertices * 48), Some(json!({"readable": false})), false);
    }
    if m.mesh_compression == "Off" && m.vertices > 20_000 && p.size_sensitive() {
        push(out, "mesh-compression-off", Severity::Low, format!("{} vertices without mesh compression (lossy; check silhouettes after enabling)", m.vertices), Some(m.vertices * 12), Some(json!({"meshCompression": "Medium"})), false);
    }
    if m.uv_channels > 2 {
        push(out, "mesh-uv-channels", Severity::Low, format!("{} UV channels — strip the unused ones in the DCC tool", m.uv_channels), None, None, false);
    }
    if m.triangles > lod_threshold(p) && !m.has_lod_group && !m.skinned {
        push(out, "mesh-no-lod", if m.triangles > lod_threshold(p) * 4 { Severity::High } else { Severity::Medium }, format!("{} triangles and no LODGroup", m.triangles), None, None, true);
    }
}

/// Run every rule for one platform. Findings are sorted by estimated saving, then severity.
pub fn audit(data: &ImportData, platform: Platform) -> Vec<SizeFinding> {
    let mut out = vec![];
    for t in &data.textures {
        audit_texture(t, platform, &mut out);
    }
    for a in &data.audio {
        audit_audio(a, platform, &mut out);
    }
    for m in &data.models {
        audit_model(m, platform, &mut out);
    }
    out.sort_by(|a, b| b.saving_bytes.unwrap_or(0).cmp(&a.saving_bytes.unwrap_or(0)).then(b.severity.cmp(&a.severity)).then(a.path.cmp(&b.path)));
    out
}

/// Combine every fix for the same asset into one settings object (later rules win).
pub fn merge_fixes<'a>(findings: impl IntoIterator<Item = &'a SizeFinding>) -> Vec<ImportFix> {
    let mut by_path: Vec<ImportFix> = vec![];
    for f in findings {
        let Some(fix) = &f.fix else { continue };
        match by_path.iter_mut().find(|x| x.path == fix.path) {
            Some(x) => x.settings.extend(fix.settings.clone()),
            None => by_path.push(fix.clone()),
        }
    }
    by_path
}

// ------------------------------------------------------------------ undo journal

/// One applied batch (`import_fix` result): enough to re-apply the previous values.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JournalEntry {
    pub ts_ms: i64,
    pub platform: String,
    /// `[{path, kind, previous: {...}, applied: {...}}]` as returned by the bridge.
    pub items: Vec<Value>,
}

impl JournalEntry {
    /// The fixes that restore every item's previous settings.
    pub fn undo_fixes(&self) -> Vec<ImportFix> {
        self.items
            .iter()
            .filter_map(|i| {
                Some(ImportFix {
                    path: i.get("path")?.as_str()?.to_owned(),
                    kind: i.get("kind")?.as_str()?.to_owned(),
                    settings: i.get("previous")?.as_object()?.clone(),
                })
            })
            .collect()
    }
}

fn journal_path(project: &Path) -> PathBuf {
    project.join(".gamedev-studio").join("import-fixes.jsonl")
}

fn lock_journal(path: &Path) -> Result<std::fs::File> {
    std::fs::create_dir_all(path.parent().context("journal dir")?)?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path.with_extension("lock"))?;
    lock.lock()?;
    Ok(lock)
}

pub fn journal_append(project: &Path, e: &JournalEntry) -> Result<()> {
    use std::io::Write;
    let path = journal_path(project);
    let _lock = lock_journal(&path)?;
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    let line = serde_json::to_string(e)? + "\n";
    file.write_all(line.as_bytes())?;
    file.sync_data()?;
    Ok(())
}

pub fn journal_entries(project: &Path) -> Vec<JournalEntry> {
    std::fs::read_to_string(journal_path(project)).unwrap_or_default().lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// Remove and return the newest entry.
pub fn journal_pop(project: &Path) -> Result<Option<JournalEntry>> {
    remove_latest(project, None)
}

/// A new entry may have arrived while Unity restored the reviewed batch.
pub fn journal_pop_if_latest(project: &Path, expected: &JournalEntry) -> Result<bool> {
    Ok(remove_latest(project, Some(expected))?.is_some())
}

fn remove_latest(project: &Path, expected: Option<&JournalEntry>) -> Result<Option<JournalEntry>> {
    use std::io::Write;
    let path = journal_path(project);
    let _lock = lock_journal(&path)?;
    let body = match std::fs::read_to_string(&path) {
        Ok(body) => body,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let body = body.trim_end_matches(['\r', '\n']);
    if body.is_empty() {
        return Ok(None);
    }
    let (previous, line) = body.rsplit_once('\n').unwrap_or(("", body));
    let last: JournalEntry = serde_json::from_str(line).context("newest import fix entry is incomplete")?;
    if expected.is_some_and(|entry| entry != &last) {
        return Ok(None);
    }
    let mut replacement = tempfile::NamedTempFile::new_in(path.parent().context("journal dir")?)?;
    if !previous.is_empty() {
        writeln!(replacement, "{previous}")?;
    }
    replacement.as_file().sync_all()?;
    replacement.persist(&path)?;
    Ok(Some(last))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tex(path: &str) -> TextureInfo {
        TextureInfo {
            path: path.into(),
            width: 4096,
            height: 4096,
            max_size: 8192,
            format: "Automatic".into(),
            compression: "Compressed".into(),
            mipmaps: true,
            texture_type: "Default".into(),
            srgb: true,
            npot_scale: "ToNearest".into(),
            filter_mode: "Bilinear".into(),
            ..Default::default()
        }
    }

    fn rules_for(f: &[SizeFinding], path: &str) -> Vec<String> {
        let mut v: Vec<String> = f.iter().filter(|x| x.path == path).map(|x| x.rule.clone()).collect();
        v.sort();
        v
    }

    #[test]
    fn texture_rules_per_platform() {
        let ui = TextureInfo { texture_type: "Sprite".into(), width: 2048, height: 2048, max_size: 2048, ..tex("Assets/_Project/UI/Panel.png") };
        let normal = TextureInfo { width: 1024, height: 1024, max_size: 1024, ..tex("Assets/_Project/Art/Rock_Normal.png") };
        let mask = TextureInfo { width: 1024, height: 1024, max_size: 1024, ..tex("Assets/_Project/Art/Rock_MRA.png") };
        let raw = TextureInfo { compression: "Uncompressed".into(), width: 1024, height: 1024, max_size: 2048, readable: true, ..tex("Assets/_Project/Art/Raw.png") };
        let pixel = TextureInfo { compression: "Uncompressed".into(), filter_mode: "Point".into(), width: 512, height: 512, max_size: 512, texture_type: "Sprite".into(), mipmaps: false, ..tex("Assets/_Project/Art/Hero.png") };
        let npot = TextureInfo { width: 1000, height: 600, max_size: 2048, npot_scale: "None".into(), ..tex("Assets/_Project/Art/Npot.png") };
        let dxt = TextureInfo { format: "DXT5".into(), overridden: true, width: 512, height: 512, max_size: 512, ..tex("Assets/_Project/Art/Dxt.png") };
        let big = tex("Assets/_Project/Art/Big.png");
        let data = ImportData { textures: vec![ui.clone(), normal, mask, raw, pixel, npot, dxt, big], ..Default::default() };

        let android = audit(&data, Platform::Android);
        assert_eq!(rules_for(&android, &ui.path), vec!["tex-format", "tex-oversize", "tex-ui-mipmaps"], "UI ≤ 1024 on mobile, no mips, pinned ASTC");
        assert_eq!(android.iter().find(|f| f.path == ui.path && f.rule == "tex-format").unwrap().fix.as_ref().unwrap().settings["format"], "ASTC_4x4", "UI keeps finer blocks");
        assert_eq!(rules_for(&android, "Assets/_Project/Art/Rock_Normal.png"), vec!["tex-format", "tex-srgb-data"]);
        assert_eq!(rules_for(&android, "Assets/_Project/Art/Rock_MRA.png"), vec!["tex-format", "tex-srgb-data"]);
        assert_eq!(rules_for(&android, "Assets/_Project/Art/Raw.png"), vec!["tex-readable", "tex-uncompressed"]);
        assert!(rules_for(&android, "Assets/_Project/Art/Hero.png").is_empty(), "pixel art may stay uncompressed");
        assert_eq!(rules_for(&android, "Assets/_Project/Art/Npot.png"), vec!["tex-format", "tex-npot"]);
        assert_eq!(rules_for(&android, "Assets/_Project/Art/Dxt.png"), vec!["tex-format"]);
        assert_eq!(rules_for(&android, "Assets/_Project/Art/Big.png"), vec!["tex-format", "tex-oversize"]);
        let over = android.iter().find(|f| f.rule == "tex-oversize" && f.path.ends_with("Big.png")).unwrap();
        assert_eq!(over.severity, Severity::High, "4096 vs limit 2048");
        assert_eq!(over.fix.as_ref().unwrap().settings["maxSize"], 2048);
        assert!(over.saving_bytes.unwrap() > 5_000_000, "{over:?}");
        let unc = android.iter().find(|f| f.rule == "tex-uncompressed").unwrap();
        assert_eq!(unc.fix.as_ref().unwrap().settings["format"], "ASTC_6x6");

        // Automatic already resolving to ASTC on Android: no pin advice, size estimated from ASTC
        let auto_astc = TextureInfo { auto_format: "ASTC_6x6".into(), width: 1024, height: 1024, max_size: 1024, ..tex("Assets/_Project/Art/Auto.png") };
        let auto_etc = TextureInfo { auto_format: "ETC2_RGBA8".into(), width: 1024, height: 1024, max_size: 1024, ..tex("Assets/_Project/Art/AutoEtc.png") };
        let a = audit(&ImportData { textures: vec![auto_astc.clone(), auto_etc.clone()], ..Default::default() }, Platform::Android);
        assert!(rules_for(&a, &auto_astc.path).is_empty(), "{a:?}");
        assert_eq!(rules_for(&a, &auto_etc.path), vec!["tex-format"]);
        assert!(texture_bytes(&auto_astc, Platform::Android) < texture_bytes(&auto_etc, Platform::Android));

        let desktop = audit(&data, Platform::Standalone);
        assert!(rules_for(&desktop, "Assets/_Project/Art/Big.png").is_empty(), "4K is fine on desktop");
        assert_eq!(rules_for(&desktop, "Assets/_Project/Art/Dxt.png"), Vec::<String>::new());
        assert_eq!(rules_for(&desktop, &ui.path), vec!["tex-ui-mipmaps"]);
        let unc = desktop.iter().find(|f| f.rule == "tex-uncompressed").unwrap();
        assert_eq!(unc.fix.as_ref().unwrap().settings["format"], "Automatic");
        // sorted by saving
        let savings: Vec<u64> = android.iter().map(|f| f.saving_bytes.unwrap_or(0)).collect();
        assert!(savings.windows(2).all(|w| w[0] >= w[1]));
    }

    #[test]
    fn audio_and_model_rules() {
        let music = AudioInfo { path: "Assets/_Project/Audio/Music/Theme.wav".into(), length: 120.0, channels: 2, frequency: 48_000, load_type: "DecompressOnLoad".into(), compression_format: "PCM".into(), sample_rate_setting: "PreserveSampleRate".into(), ..Default::default() };
        let sfx = AudioInfo { path: "Assets/_Project/Audio/SFX/Jump.wav".into(), length: 0.4, channels: 2, frequency: 44_100, load_type: "Streaming".into(), compression_format: "ADPCM".into(), sample_rate_setting: "OptimizeSampleRate".into(), ..Default::default() };
        let rock = ModelInfo { path: "Assets/_Project/Models/Rock.fbx".into(), triangles: 50_000, vertices: 30_000, readable: true, mesh_compression: "Off".into(), uv_channels: 3, ..Default::default() };
        let hero = ModelInfo { path: "Assets/_Project/Models/Hero.fbx".into(), triangles: 50_000, vertices: 30_000, skinned: true, mesh_compression: "Medium".into(), ..Default::default() };
        let data = ImportData { audio: vec![music.clone(), sfx.clone()], models: vec![rock.clone(), hero.clone()], ..Default::default() };
        let f = audit(&data, Platform::Android);
        assert_eq!(rules_for(&f, &music.path), vec!["audio-long-decompress", "audio-pcm", "audio-sample-rate"], "music is never forced mono");
        let long = f.iter().find(|x| x.rule == "audio-long-decompress").unwrap();
        assert_eq!(long.fix.as_ref().unwrap().settings["loadType"], "Streaming");
        assert_eq!(long.severity, Severity::High);
        assert_eq!(rules_for(&f, &sfx.path), vec!["audio-short-streaming", "audio-stereo-sfx"]);
        assert_eq!(rules_for(&f, &rock.path), vec!["mesh-compression-off", "mesh-no-lod", "mesh-readable", "mesh-uv-channels"]);
        assert!(f.iter().any(|x| x.rule == "mesh-no-lod" && x.lod && x.fix.is_none()));
        assert!(rules_for(&f, &hero.path).is_empty(), "skinned meshes get no LOD advice");
        let fixes = merge_fixes(f.iter().filter(|x| x.path == music.path));
        assert_eq!(fixes.len(), 1);
        assert_eq!(fixes[0].settings.len(), 4, "{:?}", fixes[0].settings);
        assert!(Platform::parse("windows64") == Some(Platform::Standalone) && Platform::parse("ios").unwrap().unity_name() == "iPhone");
    }

    #[test]
    fn journal_round_trip() {
        let d = tempfile::tempdir().unwrap();
        assert!(journal_pop(d.path()).is_err() || journal_entries(d.path()).is_empty());
        let e = JournalEntry { ts_ms: 1, platform: "Android".into(), items: vec![json!({"path": "Assets/a.png", "kind": "texture", "previous": {"maxSize": 4096}, "applied": {"maxSize": 2048}})] };
        journal_append(d.path(), &e).unwrap();
        journal_append(d.path(), &JournalEntry { ts_ms: 2, ..e.clone() }).unwrap();
        assert_eq!(journal_entries(d.path()).len(), 2);
        assert!(!journal_pop_if_latest(d.path(), &e).unwrap());
        assert_eq!(journal_entries(d.path()).len(), 2);
        let last = journal_entries(d.path()).pop().unwrap();
        assert_eq!(last.ts_ms, 2);
        assert!(journal_pop_if_latest(d.path(), &last).unwrap());
        let undo = last.undo_fixes();
        assert_eq!(undo[0].settings["maxSize"], 4096);
        assert_eq!(journal_entries(d.path()).len(), 1);
    }
}
