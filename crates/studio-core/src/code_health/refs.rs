//! Unity GUID reference graph → unused scripts and unused assets, and "Move to _Unused/".
//!
//! Every asset's GUID comes from its `.meta`. Text-serialized assets (scenes, prefabs,
//! materials, ScriptableObjects, controllers, UXML/USS, asmdefs, …) are scanned for the GUIDs
//! they reference. Roots: enabled scenes in Build Settings (all scenes if none are listed),
//! everything under `Resources/`, `StreamingAssets/`, `Editor/`-only folders, Addressables
//! entries, `Assets/AddressableAssetsData/`, and GUIDs referenced from `ProjectSettings/`.
//! An asset nothing reachable references is an "unused" *candidate* — code can still load
//! things by path or name, so the UI always asks before moving anything.

use super::lints::{rel, skip_dir, CsFile, ProjectModel};
use super::HealthConfig;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnusedAsset {
    pub path: String,
    pub bytes: u64,
    pub kind: String,
}

#[derive(Debug, Default)]
pub struct UnusedResult {
    pub unused_scripts: Vec<String>,
    pub unused_assets: Vec<UnusedAsset>,
    pub assets_scanned: usize,
    pub notes: Vec<String>,
}

pub mod usage;

/// Extensions whose files are YAML/JSON text that can reference other assets by GUID.
const TEXT_ASSET_EXT: &[&str] = &[
    "unity", "prefab", "asset", "mat", "controller", "overridecontroller", "anim", "playable", "spriteatlas", "spriteatlasv2", "mixer", "physicmaterial", "physicsmaterial2d",
    "lighting", "terrainlayer", "renderTexture", "rendertexture", "flare", "signal", "preset", "shadergraph", "shadersubgraph", "vfx", "uxml", "uss", "tss", "asmdef", "asmref",
    "giparams", "mask", "cubemap", "brush", "guiskin", "fontsettings", "inputactions", "index", "lighting",
];

/// Never reported as unused assets (code, plugins, docs, shaders that may be found by name).
const NEVER_UNUSED_EXT: &[&str] = &[
    "cs", "asmdef", "asmref", "dll", "so", "a", "aar", "jar", "bundle", "framework", "dylib", "jslib", "jspre", "mm", "m", "h", "cpp", "c", "rsp", "md", "txt", "pdf", "shader",
    "cginc", "hlsl", "compute", "raytrace", "meta", "xml", "plist", "keystore", "json",
];

/// Folder segments whose content is always kept (loaded by name, editor-only, tests, plugins…).
const ROOT_SEGMENTS: &[&str] = &["Resources", "StreamingAssets", "Editor", "Editor Default Resources", "Gizmos", "Plugins", "Tests", "Test", "AddressableAssetsData", "_Unused", "TextMesh Pro", "Samples"];

pub(crate) fn guid_refs(text: &str) -> impl Iterator<Item = &str> + '_ {
    // `guid: <32 hex>` (YAML), `guid=<32 hex>` (UXML/USS project:// URLs), `GUID:<32 hex>` (asmdef)
    let bytes = text.as_bytes();
    let mut i = 0usize;
    std::iter::from_fn(move || {
        while i + 4 < bytes.len() {
            let at = i;
            i += 1;
            let w = &bytes[at..at + 4];
            if !(w.eq_ignore_ascii_case(b"guid")) {
                continue;
            }
            let mut j = at + 4;
            while j < bytes.len() && (bytes[j] == b':' || bytes[j] == b'=' || bytes[j] == b' ' || bytes[j] == b'"') {
                j += 1;
            }
            if j == at + 4 || j + 32 > bytes.len() {
                continue;
            }
            let cand = &bytes[j..j + 32];
            if cand.iter().all(|c| c.is_ascii_hexdigit()) && bytes.get(j + 32).is_none_or(|c| !c.is_ascii_hexdigit()) {
                i = j + 32;
                // all-zero GUIDs are "none"; 0000000000000000e000000000000000 / f000… are built-in resources
                let s = std::str::from_utf8(cand).unwrap_or("");
                if s.starts_with("0000000000000000") {
                    continue;
                }
                return Some(s);
            }
        }
        None
    })
}

fn ext_of(path: &str) -> String {
    Path::new(path).extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

fn is_root_path(path: &str, keep: &[String]) -> bool {
    path.split('/').any(|s| ROOT_SEGMENTS.contains(&s)) || keep.iter().any(|k| path.starts_with(k.as_str()))
}

fn kind_of(ext: &str) -> &'static str {
    match ext {
        "png" | "jpg" | "jpeg" | "tga" | "psd" | "tif" | "tiff" | "exr" | "hdr" | "bmp" | "gif" => "texture",
        "fbx" | "obj" | "glb" | "gltf" | "blend" | "dae" | "3ds" | "max" => "model",
        "wav" | "ogg" | "mp3" | "aif" | "aiff" | "flac" => "audio",
        "mat" => "material",
        "anim" | "controller" | "overridecontroller" => "animation",
        "prefab" => "prefab",
        "unity" => "scene",
        "asset" => "asset",
        "ttf" | "otf" => "font",
        "mp4" | "mov" | "webm" => "video",
        _ => "other",
    }
}

/// Build-settings scene paths (`enabled: 1`) from ProjectSettings/EditorBuildSettings.asset.
pub fn build_scenes(root: &Path) -> Vec<String> {
    let Ok(t) = std::fs::read_to_string(root.join("ProjectSettings/EditorBuildSettings.asset")) else { return vec![] };
    let mut out = vec![];
    let mut enabled = false;
    for l in t.lines() {
        let l = l.trim().trim_start_matches("- ");
        if let Some(v) = l.strip_prefix("enabled:") {
            enabled = v.trim() == "1";
        } else if let Some(p) = l.strip_prefix("path:") {
            if enabled && !p.trim().is_empty() {
                out.push(p.trim().to_owned());
            }
        }
    }
    out
}

pub fn find_unused(root: &Path, files: &[CsFile], project: &ProjectModel, cfg: &HealthConfig) -> Result<UnusedResult> {
    let mut res = UnusedResult::default();
    // ---- inventory: GUID ↔ path, references per asset
    let mut guid_path: HashMap<String, String> = HashMap::new();
    let mut assets: Vec<(String, u64)> = vec![];
    let assets_dir = root.join("Assets");
    if !assets_dir.is_dir() {
        res.notes.push("no Assets/ folder".into());
        return Ok(res);
    }
    let walker = walkdir::WalkDir::new(&assets_dir).into_iter().filter_entry(|e| !(e.file_type().is_dir() && e.file_name().to_str().is_some_and(skip_dir)));
    for e in walker.flatten() {
        if !e.file_type().is_file() {
            continue;
        }
        let p = rel(root, e.path());
        if let Some(asset) = p.strip_suffix(".meta") {
            if let Ok(m) = std::fs::read_to_string(e.path()) {
                if let Some(g) = crate::index::parse_meta_guid(&m) {
                    guid_path.insert(g, asset.to_owned());
                }
            }
        } else {
            assets.push((p, e.metadata().map(|m| m.len()).unwrap_or(0)));
        }
    }
    res.assets_scanned = assets.len();
    let path_guid: HashMap<&str, &str> = guid_path.iter().map(|(g, p)| (p.as_str(), g.as_str())).collect();
    let mut refs: HashMap<String, BTreeSet<String>> = HashMap::new();
    let mut referenced_anywhere: HashSet<String> = HashSet::new();
    for (p, size) in &assets {
        let ext = ext_of(p);
        if !TEXT_ASSET_EXT.contains(&ext.as_str()) || *size > 64_000_000 {
            continue;
        }
        let Ok(bytes) = std::fs::read(root.join(p)) else { continue };
        // binary-serialized assets: skip (no GUIDs we can read)
        if bytes.iter().take(512).any(|b| *b == 0) {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        let set: BTreeSet<String> = guid_refs(&text).map(str::to_owned).filter(|g| path_guid.get(p.as_str()) != Some(&g.as_str())).collect();
        referenced_anywhere.extend(set.iter().cloned());
        refs.insert(p.clone(), set);
    }

    // ---- roots
    let mut roots: Vec<String> = vec![];
    let scenes = build_scenes(root);
    if scenes.is_empty() {
        res.notes.push("no enabled scenes in Build Settings — every scene was treated as a root".into());
        roots.extend(assets.iter().filter(|(p, _)| p.ends_with(".unity")).map(|(p, _)| p.clone()));
    } else {
        roots.extend(scenes);
    }
    roots.extend(assets.iter().filter(|(p, _)| is_root_path(p, &cfg.keep_paths)).map(|(p, _)| p.clone()));
    // Addressables entries + project settings references
    let mut root_guids: BTreeSet<String> = BTreeSet::new();
    let ps = root.join("ProjectSettings");
    if let Ok(rd) = std::fs::read_dir(&ps) {
        for e in rd.flatten() {
            // build scenes are handled above (disabled entries must not count)
            if e.file_name() == "EditorBuildSettings.asset" {
                continue;
            }
            if let Ok(t) = std::fs::read_to_string(e.path()) {
                root_guids.extend(guid_refs(&t).map(str::to_owned));
            }
        }
    }
    let addressables = root.join("Assets/AddressableAssetsData");
    if addressables.is_dir() {
        for e in walkdir::WalkDir::new(&addressables).into_iter().flatten() {
            if e.path().extension().and_then(|x| x.to_str()) == Some("asset") {
                if let Ok(t) = std::fs::read_to_string(e.path()) {
                    root_guids.extend(guid_refs(&t).map(str::to_owned));
                }
            }
        }
    }
    roots.extend(root_guids.iter().filter_map(|g| guid_path.get(g).cloned()));

    // ---- reachability (asset → referenced GUIDs → assets). Folders: an Addressables folder
    // entry or a referenced folder GUID keeps everything below it.
    let mut used: HashSet<String> = HashSet::new();
    let mut used_dirs: Vec<String> = vec![];
    let mut q: VecDeque<String> = roots.into_iter().collect();
    while let Some(p) = q.pop_front() {
        if !used.insert(p.clone()) {
            continue;
        }
        if root.join(&p).is_dir() {
            used_dirs.push(format!("{p}/"));
        }
        if let Some(set) = refs.get(&p) {
            for g in set {
                if let Some(t) = guid_path.get(g) {
                    if !used.contains(t) {
                        q.push_back(t.clone());
                    }
                }
            }
        }
    }

    // ---- unused assets
    for (p, size) in &assets {
        let ext = ext_of(p);
        if NEVER_UNUSED_EXT.contains(&ext.as_str()) || used.contains(p) || used_dirs.iter().any(|d| p.starts_with(d.as_str())) || is_root_path(p, &cfg.keep_paths) {
            continue;
        }
        if !path_guid.contains_key(p.as_str()) {
            continue; // no .meta yet (never imported) — not Unity's concern yet
        }
        res.unused_assets.push(UnusedAsset { path: p.clone(), bytes: *size, kind: kind_of(&ext).into() });
    }
    res.unused_assets.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.path.cmp(&b.path)));

    // ---- unused scripts: Unity-object classes whose script GUID nothing references and whose
    // class name no other script mentions
    let mut p = super::lints::parser();
    for f in files {
        if !f.path.starts_with("Assets/") || is_root_path(&f.path, &cfg.keep_paths) {
            continue;
        }
        let Some(tree) = p.parse(&f.src, None) else { continue };
        let classes: Vec<String> = super::lints::descendants(tree.root_node())
            .into_iter()
            .filter(|n| n.kind() == "class_declaration")
            .filter_map(|n| n.child_by_field_name("name").map(|x| super::lints::text(x, &f.src).to_owned()))
            .collect();
        let unity: Vec<&String> = classes.iter().filter(|c| project.is_unity_object(c)).collect();
        if unity.is_empty() {
            continue;
        }
        let guid = path_guid.get(f.path.as_str()).copied();
        if guid.is_some_and(|g| referenced_anywhere.contains(g)) {
            continue;
        }
        let mentioned = unity.iter().any(|c| files.iter().any(|o| o.path != f.path && mentions(&o.src, c)));
        if !mentioned {
            res.unused_scripts.push(f.path.clone());
        }
    }
    Ok(res)
}

/// Whole-word occurrence of `word` in `src`.
fn mentions(src: &str, word: &str) -> bool {
    let b = src.as_bytes();
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut from = 0;
    while let Some(i) = src[from..].find(word) {
        let s = from + i;
        let e = s + word.len();
        if (s == 0 || !ident(b[s - 1])) && (e >= b.len() || !ident(b[e])) {
            return true;
        }
        from = e;
    }
    false
}

/// Move assets (and their `.meta`, so GUIDs survive) to `Assets/_Unused/<path under Assets>`.
/// Returns `(from, to)` pairs. Refuses paths outside `Assets/`, already under `_Unused/`, or
/// whose target exists.
pub fn move_to_unused(root: &Path, paths: &[String]) -> Result<Vec<(String, String)>> {
    let mut moved = vec![];
    for p in paths {
        let p = p.replace('\\', "/");
        if !p.starts_with("Assets/") || p.contains("/../") || p.ends_with("/..") || p.starts_with("Assets/_Unused/") || p.ends_with(".meta") {
            bail!("`{p}` cannot be moved to _Unused/ (must be an asset under Assets/)");
        }
        let src = root.join(&p);
        let (canon_root, canon_src) = (crate::guard::dunce_canonical(root), crate::guard::dunce_canonical(&src));
        if !canon_src.starts_with(&canon_root) || !src.is_file() {
            bail!("`{p}` is not a file in this project");
        }
        let to = format!("Assets/_Unused/{}", &p["Assets/".len()..]);
        let dst = root.join(&to);
        if dst.exists() {
            bail!("`{to}` already exists");
        }
        std::fs::create_dir_all(dst.parent().context("target folder")?)?;
        std::fs::rename(&src, &dst).with_context(|| format!("moving {p}"))?;
        let meta: PathBuf = PathBuf::from(format!("{}.meta", src.display()));
        if meta.is_file() {
            std::fs::rename(&meta, format!("{}.meta", dst.display())).with_context(|| format!("moving {p}.meta"))?;
        }
        moved.push((p.clone(), to));
    }
    Ok(moved)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(root: &Path, p: &str, body: &str) {
        let f = root.join(p);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, body).unwrap();
    }

    fn meta(root: &Path, p: &str, guid: &str) {
        w(root, &format!("{p}.meta"), &format!("fileFormatVersion: 2\nguid: {guid}\n"));
    }

    fn g(n: u8) -> String {
        format!("{:032x}", 0x1000_0000_0000_0000_0000_0000_0000_0000u128 + n as u128)
    }

    #[test]
    fn guid_scanner() {
        let t = "m_Script: {fileID: 11500000, guid: 0123456789abcdef0123456789abcdef, type: 3}\n<Style src=\"project://database/Assets/UI/a.uss?fileID=7433441132597879392&amp;guid=fedcba9876543210fedcba9876543210&amp;type=3\" />\n\"GUID:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\" guid: 0000000000000000e000000000000000 guid: 12345";
        let v: Vec<&str> = guid_refs(t).collect();
        assert_eq!(v, vec!["0123456789abcdef0123456789abcdef", "fedcba9876543210fedcba9876543210", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"]);
    }

    #[test]
    fn reference_graph_finds_unused_assets_and_scripts() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        // build settings: Main only
        w(r, "ProjectSettings/EditorBuildSettings.asset", "EditorBuildSettings:\n  m_Scenes:\n  - enabled: 1\n    path: Assets/Scenes/Main.unity\n    guid: 10000000000000000000000000000001\n  - enabled: 0\n    path: Assets/Scenes/Old.unity\n    guid: 10000000000000000000000000000002\n");
        w(r, "ProjectSettings/GraphicsSettings.asset", &format!("m_CustomRenderPipeline: {{fileID: 11400000, guid: {}, type: 2}}\n", g(20)));
        // Main → Player.prefab → Mat → albedo.png ; Player.prefab uses Player.cs
        w(r, "Assets/Scenes/Main.unity", &format!("%YAML 1.1\n--- !u!1001 &1\nPrefabInstance:\n  m_SourcePrefab: {{fileID: 100100000, guid: {}, type: 3}}\n", g(3)));
        meta(r, "Assets/Scenes/Main.unity", "10000000000000000000000000000001");
        w(r, "Assets/Scenes/Old.unity", &format!("%YAML 1.1\nx: {{guid: {}}}\n", g(9)));
        meta(r, "Assets/Scenes/Old.unity", "10000000000000000000000000000002");
        w(r, "Assets/Prefabs/Player.prefab", &format!("%YAML 1.1\nm_Script: {{fileID: 11500000, guid: {}, type: 3}}\nm_Materials:\n  - {{fileID: 2100000, guid: {}, type: 2}}\n", g(5), g(4)));
        meta(r, "Assets/Prefabs/Player.prefab", &g(3));
        w(r, "Assets/Art/Player.mat", &format!("%YAML 1.1\nm_Texture: {{fileID: 2800000, guid: {}, type: 3}}\n", g(6)));
        meta(r, "Assets/Art/Player.mat", &g(4));
        w(r, "Assets/Art/albedo.png", "PNG");
        meta(r, "Assets/Art/albedo.png", &g(6));
        w(r, "Assets/Art/unused_big.png", &"x".repeat(5000));
        meta(r, "Assets/Art/unused_big.png", &g(7));
        w(r, "Assets/Art/old_only.png", "x");
        meta(r, "Assets/Art/old_only.png", &g(9));
        w(r, "Assets/Resources/LoadedByName.png", "x");
        meta(r, "Assets/Resources/LoadedByName.png", &g(8));
        w(r, "Assets/Settings/URP.asset", "%YAML 1.1\n");
        meta(r, "Assets/Settings/URP.asset", &g(20));
        w(r, "Assets/Pipeline/Other.asset", "%YAML 1.1\n");
        meta(r, "Assets/Pipeline/Other.asset", &g(21));
        // scripts
        let player = "using UnityEngine; public class Player : MonoBehaviour { }";
        let orphan = "using UnityEngine; public class Orphan : MonoBehaviour { }";
        let spawned = "using UnityEngine; public class Spawned : MonoBehaviour { }";
        let spawner = "using UnityEngine; public class Spawner : MonoBehaviour { void Start() { gameObject.AddComponent<Spawned>(); } }";
        let plain = "public static class MathUtil { }";
        let files: Vec<CsFile> = [("Player", player, 5u8), ("Orphan", orphan, 10), ("Spawned", spawned, 11), ("Spawner", spawner, 12), ("MathUtil", plain, 13)]
            .iter()
            .map(|(n, s, id)| {
                let p = format!("Assets/Scripts/{n}.cs");
                w(r, &p, s);
                meta(r, &p, &g(*id));
                CsFile { path: p, src: (*s).into() }
            })
            .collect();
        let project = ProjectModel::build(&files);
        let u = find_unused(r, &files, &project, &HealthConfig::default()).unwrap();
        let unused: Vec<&str> = u.unused_assets.iter().map(|a| a.path.as_str()).collect();
        assert_eq!(unused.len(), 4, "{unused:?}");
        assert!(unused.contains(&"Assets/Art/unused_big.png"));
        assert!(unused.contains(&"Assets/Art/old_only.png"), "only a disabled scene uses it");
        assert!(unused.contains(&"Assets/Scenes/Old.unity"));
        assert!(unused.contains(&"Assets/Pipeline/Other.asset"));
        assert!(!unused.contains(&"Assets/Settings/URP.asset"), "referenced from ProjectSettings");
        assert!(!unused.contains(&"Assets/Art/albedo.png") && !unused.contains(&"Assets/Resources/LoadedByName.png"));
        assert_eq!(u.unused_assets[0].path, "Assets/Art/unused_big.png", "largest first");
        // Orphan: nothing references it. Player: prefab m_Script. Spawned: AddComponent<Spawned> in code.
        // Spawner: no reference either (only a MonoBehaviour that nobody attaches).
        assert_eq!(u.unused_scripts, vec!["Assets/Scripts/Orphan.cs".to_string(), "Assets/Scripts/Spawner.cs".into()]);
    }

    #[test]
    fn move_keeps_meta() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        w(r, "Assets/Art/a.png", "x");
        meta(r, "Assets/Art/a.png", &g(1));
        let moved = move_to_unused(r, &["Assets/Art/a.png".into()]).unwrap();
        assert_eq!(moved, vec![("Assets/Art/a.png".to_string(), "Assets/_Unused/Art/a.png".to_string())]);
        assert!(r.join("Assets/_Unused/Art/a.png").is_file() && r.join("Assets/_Unused/Art/a.png.meta").is_file());
        assert!(!r.join("Assets/Art/a.png").exists());
        assert!(move_to_unused(r, &["Assets/_Unused/Art/a.png".into()]).is_err());
        assert!(move_to_unused(r, &["Packages/x/y.png".into()]).is_err());
        assert!(move_to_unused(r, &["Assets/../secret.txt".into()]).is_err());
        assert!(move_to_unused(r, &["Assets/Art/missing.png".into()]).is_err());
    }
}
