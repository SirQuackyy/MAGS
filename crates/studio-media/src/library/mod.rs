//! Free / already-owned asset sources for the asset agents
//! (`asset_library_search` / `asset_library_fetch`):
//!
//! * [`polyhaven`] — Poly Haven (CC0 models, PBR textures, HDRIs), public API `api.polyhaven.com`.
//! * [`ambientcg`] — ambientCG (CC0 PBR materials, HDRIs), public API v2.
//! * [`local`] — packs the user already downloaded or bought (Kenney / Quaternius
//!   folders and zips, the Unity Asset Store cache of `.unitypackage`s).
//!
//! Security: client-only HTTPS to an allowlist of hosts ([`http`]), size caps,
//! every remote file name sanitised, zip entries flattened (zip-slip safe),
//! downloaded content is never executed. Callers pass a destination directory
//! that they already resolved inside the agent's worktree.

pub mod ambientcg;
pub mod http;
pub mod local;
pub mod polyhaven;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Polyhaven,
    Ambientcg,
    Local,
}

impl Source {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().replace(['-', '_', ' '], "").as_str() {
            "polyhaven" | "ph" => Some(Source::Polyhaven),
            "ambientcg" | "acg" => Some(Source::Ambientcg),
            "local" => Some(Source::Local),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssetType {
    Model,
    Texture,
    Hdri,
    Audio,
    Package,
    Any,
}

impl AssetType {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "model" | "models" | "mesh" => AssetType::Model,
            "texture" | "textures" | "material" | "materials" => AssetType::Texture,
            "hdri" | "hdris" | "skybox" => AssetType::Hdri,
            "audio" | "sound" | "sfx" | "music" => AssetType::Audio,
            "package" | "unitypackage" => AssetType::Package,
            "any" | "all" | "" => AssetType::Any,
            _ => return None,
        })
    }
    pub fn matches(self, other: AssetType) -> bool {
        self == AssetType::Any || other == AssetType::Any || self == other
    }
}

/// One search result.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryHit {
    pub source: Source,
    /// Pass back to `asset_library_fetch`.
    pub id: String,
    pub name: String,
    pub asset_type: AssetType,
    pub tags: Vec<String>,
    pub authors: Vec<String>,
    pub license: String,
    /// Web page (online) or file path (local).
    pub url: String,
    pub thumbnail: Option<String>,
    pub score: f32,
    /// Source-specific facts (polycount, max resolution, file size, zip entry…).
    pub details: Value,
}

/// Attribution recorded next to every fetched asset and in `Docs/CREDITS.md`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Credit {
    pub name: String,
    pub source: Source,
    pub source_id: String,
    pub url: String,
    pub authors: Vec<String>,
    pub license: String,
    pub license_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchResult {
    /// The primary file (model / first texture map / HDRI / package).
    pub main: PathBuf,
    pub files: Vec<PathBuf>,
    pub bytes: u64,
    pub asset_type: AssetType,
    pub credit: Credit,
    /// Hints for the agent (next steps, related files to fetch, licence caveats).
    pub notes: Vec<String>,
}

/// What to download.
#[derive(Debug, Clone)]
pub struct FetchRequest {
    pub id: String,
    pub asset_type: AssetType,
    /// `1k` / `2k` / `4k` (Poly Haven) or `1K` / `2K` (ambientCG); case-insensitive.
    pub resolution: String,
    /// Model: `fbx` | `gltf` | `blend`; texture: `jpg` | `png` | `exr`; HDRI: `hdr` | `exr`.
    pub format: Option<String>,
    /// Texture maps to download (Poly Haven names: Diffuse, nor_gl, Rough, AO, arm, Displacement, Metal).
    pub maps: Vec<String>,
}

/// Lower-case alphanumeric tokens (`ArmChair_01` → `armchair`, `01`; camelCase is split too).
pub fn tokens(s: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut prev_lower = false;
    for c in s.chars() {
        if c.is_alphanumeric() {
            if c.is_uppercase() && prev_lower && !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            prev_lower = c.is_lowercase() || c.is_ascii_digit();
            cur.extend(c.to_lowercase());
        } else {
            prev_lower = false;
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Score `query` tokens against weighted fields: exact token hits count fully,
/// prefix/substring hits half. Every query token must hit somewhere (AND), else 0.
pub fn score(query: &[String], fields: &[(&[String], f32)]) -> f32 {
    if query.is_empty() {
        return 0.1;
    }
    let mut total = 0.0;
    for q in query {
        let mut best = 0.0f32;
        for (toks, w) in fields {
            for t in toks.iter() {
                let s = if t == q {
                    *w
                } else if t.starts_with(q.as_str()) || (q.len() >= 4 && t.contains(q.as_str())) {
                    *w * 0.5
                } else if q.len() > 3 && q.ends_with('s') && t == &q[..q.len() - 1] {
                    *w * 0.9 // crude plural: "crates" → "crate"
                } else {
                    0.0
                };
                best = best.max(s);
            }
        }
        if best == 0.0 {
            return 0.0;
        }
        total += best;
    }
    total
}

/// Safe single path component from a remote name: `[A-Za-z0-9._-]`, no leading dots, ≤ 120 chars.
pub fn sanitize_component(name: &str) -> Option<String> {
    let s: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' }).collect();
    let s = s.trim_start_matches('.').chars().take(120).collect::<String>();
    let s = s.trim_end_matches('.').to_owned();
    if s.is_empty() || s == "." || s == ".." {
        None
    } else {
        Some(s)
    }
}

/// Safe relative path (`textures/x.jpg`) — every component sanitised, ≤ 4 levels, no `..` or absolute paths.
pub fn sanitize_rel(rel: &str) -> Option<PathBuf> {
    let rel = rel.replace('\\', "/");
    if rel.starts_with('/') || rel.contains(':') {
        return None;
    }
    let parts: Vec<&str> = rel.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    if parts.is_empty() || parts.len() > 4 || parts.contains(&"..") {
        return None;
    }
    let mut out = PathBuf::new();
    for p in parts {
        out.push(sanitize_component(p)?);
    }
    Some(out)
}

/// Extensions worth extracting from texture/HDRI archives.
pub const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "tga", "tif", "tiff", "exr", "hdr", "psd"];
pub const MODEL_EXTS: &[&str] = &["fbx", "obj", "glb", "gltf", "blend", "dae", "bin", "mtl"];
pub const AUDIO_EXTS: &[&str] = &["wav", "ogg", "mp3", "flac", "aif", "aiff"];

pub fn ext_lower(p: &std::path::Path) -> String {
    p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokenizing_and_scoring() {
        assert_eq!(tokens("ArmChair_01 wooden-Crate"), vec!["arm", "chair", "01", "wooden", "crate"]);
        let name = tokens("Wooden Crate 02");
        let tags = tokens("box storage");
        let q = tokens("crate");
        assert!(score(&q, &[(&name, 3.0), (&tags, 1.0)]) >= 3.0);
        assert_eq!(score(&tokens("crate barrel"), &[(&name, 3.0)]), 0.0, "AND semantics");
        assert!(score(&tokens("crates"), &[(&name, 3.0)]) > 2.0, "plural");
        assert!(score(&tokens("stor"), &[(&tags, 1.0)]) > 0.0, "prefix");
    }

    #[test]
    fn sanitizing() {
        assert_eq!(sanitize_component("Arm Chair (1).fbx").unwrap(), "Arm_Chair__1_.fbx");
        assert!(sanitize_component("..").is_none());
        assert_eq!(sanitize_component(".hidden").unwrap(), "hidden");
        assert_eq!(sanitize_rel("textures/a_diff_1k.jpg").unwrap(), PathBuf::from("textures/a_diff_1k.jpg"));
        assert!(sanitize_rel("../../etc/passwd").is_none());
        assert!(sanitize_rel("/abs/x").is_none());
        assert!(sanitize_rel("C:/x").is_none());
        assert!(sanitize_rel("a/b/c/d/e").is_none());
        assert_eq!(Source::parse("Poly Haven"), Some(Source::Polyhaven));
        assert_eq!(AssetType::parse("materials"), Some(AssetType::Texture));
    }
}
