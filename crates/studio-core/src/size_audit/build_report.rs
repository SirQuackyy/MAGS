//! Player build size breakdown.
//!
//! Sources, best first:
//! 1. `Library/AgentBridge/build-reports/*.json` — written by the bridge's `build_player` from
//!    `BuildReport.packedAssets` (every asset with its packed size and type).
//! 2. The last "Build Report" block Unity prints to `Editor.log` after any player build (also
//!    ones started from File → Build) — category totals plus the asset list.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetSize {
    pub path: String,
    pub bytes: u64,
    pub category: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildSizeReport {
    /// Studio target (`windows64`, `android`, …) or `unknown` for Editor.log reports.
    pub target: String,
    pub ts_ms: i64,
    /// Complete build size on disk (bytes), when known.
    pub total_bytes: u64,
    /// Sum of user assets (categories).
    pub assets_bytes: u64,
    pub categories: BTreeMap<String, u64>,
    /// Largest first.
    pub assets: Vec<AssetSize>,
    pub output_path: String,
    pub result: String,
    /// `bridge` or `editor-log`.
    pub source: String,
}

/// Category for a Unity object type name (`Texture2D`, `Mesh`, `AudioClip`, `Shader`, …).
pub fn category_for_type(t: &str) -> &'static str {
    match t {
        "Texture2D" | "Texture3D" | "Cubemap" | "Texture2DArray" | "CubemapArray" | "RenderTexture" | "Sprite" | "SpriteAtlas" => "Textures",
        "Mesh" => "Meshes",
        "AnimationClip" | "AnimatorController" | "Avatar" | "AnimatorOverrideController" => "Animations",
        "AudioClip" | "AudioMixerController" => "Sounds",
        "Shader" | "ComputeShader" | "ShaderVariantCollection" => "Shaders",
        "MonoScript" => "Scripts",
        "Font" | "TMP_FontAsset" => "Fonts",
        "VideoClip" => "Video",
        "SceneAsset" | "LightingDataAsset" | "LightmapParameters" | "TerrainData" => "Levels",
        _ => "Other Assets",
    }
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct BridgeAsset {
    path: String,
    bytes: u64,
    #[serde(rename = "type")]
    ty: String,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct BridgeReport {
    target: String,
    ts_ms: i64,
    result: String,
    total_size: u64,
    output_path: String,
    assets: Vec<BridgeAsset>,
}

/// Parse the JSON the bridge writes after `build_player`.
pub fn parse_bridge_json(text: &str) -> Result<BuildSizeReport> {
    let b: BridgeReport = serde_json::from_str(text).context("build report JSON")?;
    let mut by_path: HashMap<String, (u64, &'static str)> = HashMap::new();
    for a in &b.assets {
        let e = by_path.entry(a.path.clone()).or_insert((0, category_for_type(&a.ty)));
        e.0 += a.bytes;
    }
    let mut categories: BTreeMap<String, u64> = BTreeMap::new();
    let mut assets: Vec<AssetSize> = by_path
        .into_iter()
        .map(|(path, (bytes, cat))| {
            *categories.entry(cat.to_owned()).or_insert(0) += bytes;
            AssetSize { path, bytes, category: cat.to_owned() }
        })
        .collect();
    assets.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.path.cmp(&b.path)));
    let assets_bytes = categories.values().sum();
    Ok(BuildSizeReport { target: if b.target.is_empty() { "unknown".into() } else { b.target }, ts_ms: b.ts_ms, total_bytes: b.total_size, assets_bytes, categories, assets, output_path: b.output_path, result: b.result, source: "bridge".into() })
}

/// `"3.3 mb"` / `"95.0 kb"` / `"1.2 gb"` / `"512 b"` → bytes (Unity uses 1024 multiples).
pub fn parse_size(num: &str, unit: &str) -> Option<u64> {
    let n: f64 = num.trim().parse().ok()?;
    let m = match unit.trim().to_ascii_lowercase().as_str() {
        "b" | "bytes" => 1.0,
        "kb" => 1024.0,
        "mb" => 1024.0 * 1024.0,
        "gb" => 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((n * m).round() as u64)
}

fn split_size_prefix(s: &str) -> Option<(u64, &str)> {
    // "<num> <unit>\t <pct>% <rest>" or "<num> <unit>\t <pct>%"
    let s = s.trim_start();
    let mut parts = s.splitn(3, char::is_whitespace);
    let num = parts.next()?;
    let unit = parts.next()?;
    let bytes = parse_size(num, unit)?;
    Some((bytes, parts.next().unwrap_or("").trim_start()))
}

/// The last "Build Report" block in an Editor.log.
pub fn parse_editor_log(log: &str) -> Option<BuildSizeReport> {
    let start = log.rfind("Build Report\n").or_else(|| log.rfind("Build Report\r\n"))?;
    let block = &log[start..];
    let mut r = BuildSizeReport { target: "unknown".into(), source: "editor-log".into(), result: "Succeeded".into(), ..Default::default() };
    let mut in_assets = false;
    for raw in block.lines().skip(1) {
        let l = raw.trim_end();
        if l.starts_with("----") {
            break;
        }
        if l.starts_with("Used Assets") {
            in_assets = true;
            continue;
        }
        if l.starts_with("Uncompressed usage by category") {
            continue;
        }
        if let Some(rest) = l.strip_prefix("Complete build size") {
            if let Some((b, _)) = split_size_prefix(rest) {
                r.total_bytes = b;
            }
            continue;
        }
        if in_assets {
            // " 1.3 mb\t 1.6% Assets/Textures/Big.png"
            if let Some((bytes, rest)) = split_size_prefix(l) {
                let path = rest.split_once('%').map(|(_, p)| p.trim()).unwrap_or(rest).to_owned();
                if !path.is_empty() {
                    let category = category_for_path(&path).to_owned();
                    r.assets.push(AssetSize { path, bytes, category });
                }
            }
            continue;
        }
        // "Textures               3.3 mb	 47.7% "
        let cols: Vec<&str> = l.split_whitespace().collect();
        if cols.len() >= 3 {
            let pct_at = cols.iter().position(|c| c.ends_with('%'));
            if let Some(pi) = pct_at.filter(|p| *p >= 3) {
                let name = cols[..pi - 2].join(" ");
                if let Some(b) = parse_size(cols[pi - 2], cols[pi - 1]) {
                    if name == "Total User Assets" {
                        r.assets_bytes = b;
                    } else if !name.is_empty() {
                        r.categories.insert(name, b);
                    }
                }
            }
        }
    }
    r.assets.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.path.cmp(&b.path)));
    if r.categories.is_empty() && r.assets.is_empty() {
        return None;
    }
    if r.assets_bytes == 0 {
        r.assets_bytes = r.categories.values().sum();
    }
    Some(r)
}

/// Category from a file path (Editor.log lists paths, not types).
pub fn category_for_path(p: &str) -> &'static str {
    let ext = p.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "tga" | "psd" | "tif" | "tiff" | "exr" | "hdr" | "bmp" | "gif" | "spriteatlas" | "spriteatlasv2" | "rendertexture" => "Textures",
        "fbx" | "obj" | "glb" | "gltf" | "blend" | "mesh" => "Meshes",
        "anim" | "controller" | "overridecontroller" => "Animations",
        "wav" | "ogg" | "mp3" | "aif" | "aiff" | "flac" | "mixer" => "Sounds",
        "shader" | "shadergraph" | "compute" | "shadervariants" => "Shaders",
        "cs" | "dll" => "Scripts",
        "ttf" | "otf" => "Fonts",
        "unity" => "Levels",
        "mp4" | "mov" | "webm" => "Video",
        _ if p.starts_with("Built-in Shader") => "Shaders",
        _ => "Other Assets",
    }
}

pub fn reports_dir(project: &Path) -> PathBuf {
    project.join("Library").join("AgentBridge").join("build-reports")
}

/// Bridge reports, oldest first, optionally for one target.
pub fn load_reports(project: &Path, target: Option<&str>) -> Vec<BuildSizeReport> {
    let Ok(rd) = std::fs::read_dir(reports_dir(project)) else { return vec![] };
    let mut v: Vec<BuildSizeReport> = rd
        .flatten()
        .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("json"))
        .filter(|e| e.metadata().map(|m| m.len() < 64_000_000).unwrap_or(false))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| parse_bridge_json(&t).ok())
        .filter(|r| target.is_none_or(|t| r.target == t))
        .collect();
    v.sort_by_key(|r| r.ts_ms);
    v
}

/// Unity's Editor.log for this OS user.
pub fn editor_log_path() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Unity").join("Editor").join("Editor.log"))
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Logs/Unity/Editor.log"))
    } else {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config/unity3d/Editor.log"))
    }
}

/// Latest report for `target`: the newest bridge report, else the Editor.log block.
pub fn latest(project: &Path, target: Option<&str>) -> Option<BuildSizeReport> {
    load_reports(project, target).pop().or_else(|| {
        let p = editor_log_path()?;
        // tail only: Editor.log grows to hundreds of MB in long sessions
        let len = std::fs::metadata(&p).ok()?.len();
        let text = read_tail(&p, len.min(16 * 1024 * 1024)).ok()?;
        let mut r = parse_editor_log(&text)?;
        r.ts_ms = std::fs::metadata(&p).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as i64).unwrap_or(0);
        Some(r)
    })
}

fn read_tail(p: &Path, n: u64) -> Result<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(p)?;
    let len = f.metadata()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(n)))?;
    let mut buf = vec![];
    f.read_to_end(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SizeDelta {
    pub total_delta: i64,
    pub assets_delta: i64,
    pub categories: Vec<(String, i64)>,
    /// `(path, before, after)` — biggest growth first.
    pub grown: Vec<(String, u64, u64)>,
    pub added: Vec<AssetSize>,
    pub removed: Vec<AssetSize>,
}

/// What changed from `prev` to `cur` (top `n` per list).
pub fn delta(prev: &BuildSizeReport, cur: &BuildSizeReport, n: usize) -> SizeDelta {
    let old: HashMap<&str, u64> = prev.assets.iter().map(|a| (a.path.as_str(), a.bytes)).collect();
    let new: HashMap<&str, u64> = cur.assets.iter().map(|a| (a.path.as_str(), a.bytes)).collect();
    let mut grown: Vec<(String, u64, u64)> = cur.assets.iter().filter_map(|a| old.get(a.path.as_str()).filter(|b| a.bytes > **b).map(|b| (a.path.clone(), *b, a.bytes))).collect();
    grown.sort_by(|a, b| (b.2 - b.1).cmp(&(a.2 - a.1)).then(a.0.cmp(&b.0)));
    grown.truncate(n);
    let mut added: Vec<AssetSize> = cur.assets.iter().filter(|a| !old.contains_key(a.path.as_str())).cloned().collect();
    added.truncate(n);
    let mut removed: Vec<AssetSize> = prev.assets.iter().filter(|a| !new.contains_key(a.path.as_str())).cloned().collect();
    removed.truncate(n);
    let mut cats: Vec<String> = prev.categories.keys().chain(cur.categories.keys()).cloned().collect();
    cats.sort();
    cats.dedup();
    let mut categories: Vec<(String, i64)> = cats
        .into_iter()
        .map(|c| {
            let d = *cur.categories.get(&c).unwrap_or(&0) as i64 - *prev.categories.get(&c).unwrap_or(&0) as i64;
            (c, d)
        })
        .filter(|(_, d)| *d != 0)
        .collect();
    categories.sort_by_key(|c| std::cmp::Reverse(c.1.abs()));
    SizeDelta { total_delta: cur.total_bytes as i64 - prev.total_bytes as i64, assets_delta: cur.assets_bytes as i64 - prev.assets_bytes as i64, categories, grown, added, removed }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "Some earlier output\nBuild Report\nUncompressed usage by category (Percentages based on user generated assets only):\nTextures               1.0 mb\t 10.0% \nShaders                2.0 mb\t 20.0% \nTotal User Assets      3.0 mb\t 100.0% \nComplete build size    100.0 mb\nUsed Assets and files from the Resources folder, sorted by uncompressed size:\n 1.0 mb\t 10.0% Assets/Old.png\n-------------------------------------------------------------------------------\nlater\nBuild Report\nUncompressed usage by category (Percentages based on user generated assets only):\nTextures               3.3 mb\t 47.7% \nMeshes                 0.0 kb\t 0.0% \nAnimations             0.0 kb\t 0.0% \nSounds                 512.0 kb\t 7.0% \nShaders                2.9 mb\t 42.6% \nOther Assets           95.0 kb\t 1.4% \nLevels                 28.6 kb\t 0.4% \nScripts                503.4 kb\t 7.2% \nIncluded DLLs          0.0 kb\t 0.0% \nFile headers           25.8 kb\t 0.4% \nTotal User Assets      6.9 mb\t 100.0% \nComplete build size    102.8 mb\nUsed Assets and files from the Resources folder, sorted by uncompressed size:\n 2.7 mb\t 3.5% Built-in Shader: Hidden/Universal Render Pipeline/Lit\n 1.3 mb\t 1.6% Assets/Textures/Big Rock.png\n 512.0 kb\t 0.6% Assets/Audio/Theme.ogg\n-------------------------------------------------------------------------------\nUnloading 3 unused Assets\n";

    #[test]
    fn editor_log_last_block() {
        let r = parse_editor_log(LOG).unwrap();
        assert_eq!(r.categories["Textures"], (3.3 * 1024.0 * 1024.0_f64).round() as u64);
        assert_eq!(r.categories["Included DLLs"], 0);
        assert_eq!(r.categories["File headers"], (25.8 * 1024.0_f64).round() as u64);
        assert_eq!(r.categories.len(), 10);
        assert_eq!(r.total_bytes, (102.8 * 1024.0 * 1024.0_f64).round() as u64);
        assert_eq!(r.assets_bytes, (6.9 * 1024.0 * 1024.0_f64).round() as u64);
        assert_eq!(r.assets.len(), 3);
        assert_eq!(r.assets[1].path, "Assets/Textures/Big Rock.png", "paths with spaces survive");
        assert_eq!(r.assets[1].category, "Textures");
        assert_eq!(r.assets[0].category, "Shaders");
        assert!(!r.assets.iter().any(|a| a.path == "Assets/Old.png"), "only the last report");
        assert!(parse_editor_log("no report here").is_none());
        assert_eq!(parse_size("1.5", "kb"), Some(1536));
        assert_eq!(parse_size("x", "kb"), None);
    }

    #[test]
    fn bridge_json_and_delta() {
        let a = r#"{"version":1,"target":"android","tsMs":1000,"result":"Succeeded","totalSize":5000000,"outputPath":"Builds/Android/Game.apk",
            "assets":[{"path":"Assets/A.png","bytes":3000,"type":"Texture2D"},{"path":"Assets/A.png","bytes":1000,"type":"Sprite"},{"path":"Assets/M.fbx","bytes":2000,"type":"Mesh"},{"path":"Assets/Gone.wav","bytes":500,"type":"AudioClip"}]}"#;
        let b = r#"{"version":1,"target":"android","tsMs":2000,"result":"Succeeded","totalSize":5600000,"outputPath":"Builds/Android/Game.apk",
            "assets":[{"path":"Assets/A.png","bytes":9000,"type":"Texture2D"},{"path":"Assets/M.fbx","bytes":2000,"type":"Mesh"},{"path":"Assets/New.shader","bytes":700,"type":"Shader"}]}"#;
        let ra = parse_bridge_json(a).unwrap();
        assert_eq!(ra.assets[0].path, "Assets/A.png");
        assert_eq!(ra.assets[0].bytes, 4000, "texture + its sprite sub-asset");
        assert_eq!(ra.categories["Textures"], 4000);
        assert_eq!(ra.categories["Sounds"], 500);
        assert_eq!(ra.assets_bytes, 6500);
        let rb = parse_bridge_json(b).unwrap();
        let d = delta(&ra, &rb, 10);
        assert_eq!(d.total_delta, 600_000);
        assert_eq!(d.assets_delta, 11_700 - 6_500);
        assert_eq!(d.grown, vec![("Assets/A.png".to_string(), 4000, 9000)]);
        assert_eq!(d.added.iter().map(|x| x.path.as_str()).collect::<Vec<_>>(), vec!["Assets/New.shader"]);
        assert_eq!(d.removed.iter().map(|x| x.path.as_str()).collect::<Vec<_>>(), vec!["Assets/Gone.wav"]);
        assert_eq!(d.categories[0], ("Textures".to_string(), 5000), "biggest category change first");
        assert!(d.categories.iter().all(|(c, _)| c != "Meshes"), "unchanged categories are dropped");

        // reports on disk, filtered per target and sorted
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(reports_dir(dir.path())).unwrap();
        std::fs::write(reports_dir(dir.path()).join("2-android.json"), b).unwrap();
        std::fs::write(reports_dir(dir.path()).join("1-android.json"), a).unwrap();
        std::fs::write(reports_dir(dir.path()).join("3-webgl.json"), a.replace("android", "webgl").replace("1000,", "3000,")).unwrap();
        let all = load_reports(dir.path(), Some("android"));
        assert_eq!(all.iter().map(|r| r.ts_ms).collect::<Vec<_>>(), vec![1000, 2000]);
        assert_eq!(latest(dir.path(), Some("webgl")).unwrap().target, "webgl");
    }
}
