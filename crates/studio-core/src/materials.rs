//! Material library index: project materials (bridge `material_list`), studio-generated PBR
//! sets (`<Name>.material.json` specs written by `material_generate` / `material_from_textures`
//! and the Materials panel) and CC0 library hits — one searchable, taggable list with
//! duplicate detection (same shader + same texture set).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MaterialSource {
    Project,
    Generated,
    Library,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaterialEntry {
    pub name: String,
    /// Asset path (`Assets/...mat`), spec path for generated sets, or the library id.
    pub path: String,
    pub guid: Option<String>,
    pub shader: Option<String>,
    pub source: MaterialSource,
    /// slot / shader property → texture asset path.
    pub textures: BTreeMap<String, String>,
    /// Texture GUIDs (project materials) — the duplicate key.
    pub texture_guids: Vec<String>,
    pub tags: Vec<String>,
    /// Absolute path of a cached thumbnail PNG.
    pub thumbnail: Option<String>,
    /// stone / wood / … for generated sets.
    pub preset: Option<String>,
}

/// A studio-generated PBR set: `<dir>/<Name>.material.json` next to its `T_<Name>_*.png` maps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MaterialSpec {
    pub version: u32,
    pub name: String,
    pub preset: Option<String>,
    pub prompt: Option<String>,
    /// Derivation parameters (studio-media `PbrParams`).
    pub params: Value,
    /// slot (`baseMap`, `normalMap`, `metallicMap`, `occlusionMap`, `heightMap`) → path relative
    /// to the project/worktree root.
    pub maps: BTreeMap<String, String>,
    pub tiling: [f32; 2],
    /// `generated` (AI albedo) | `textures` (from existing maps/photo).
    pub origin: String,
    pub created: String,
    /// The Unity material once created (`Assets/...mat`).
    pub material_path: Option<String>,
}

impl Default for MaterialSpec {
    fn default() -> Self {
        Self { version: 1, name: String::new(), preset: None, prompt: None, params: Value::Null, maps: BTreeMap::new(), tiling: [1.0, 1.0], origin: "textures".into(), created: String::new(), material_path: None }
    }
}

pub const SPEC_SUFFIX: &str = ".material.json";

/// `T_<Name>.material.json` — shares the base colour's stem so it travels through review with it.
pub fn spec_file_name(name: &str) -> String {
    format!("T_{name}{SPEC_SUFFIX}")
}

/// Write `spec` as `<dir>/T_<Name>.material.json`; returns the path.
pub fn write_spec(dir: &Path, spec: &MaterialSpec) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let p = dir.join(spec_file_name(&spec.name));
    std::fs::write(&p, serde_json::to_vec_pretty(spec)?)?;
    Ok(p)
}

/// A material asset name for a set (`Cobble` → `M_Cobble`).
pub fn material_asset_name(name: &str) -> String {
    if name.starts_with("M_") {
        name.to_owned()
    } else {
        format!("M_{name}")
    }
}

/// Bridge `material_pbr_create` arguments for a spec whose maps live under `Assets/`.
pub fn create_args(spec: &MaterialSpec, material_path: &str) -> anyhow::Result<Value> {
    if !material_path.starts_with("Assets/") || !material_path.ends_with(".mat") {
        anyhow::bail!("material path must be Assets/….mat");
    }
    let mut textures = serde_json::Map::new();
    for (slot, p) in &spec.maps {
        if slot == "roughness" {
            continue; // Unity Lit reads smoothness from the packed metallic map
        }
        if !p.starts_with("Assets/") {
            anyhow::bail!("map `{p}` is not inside Assets/ yet (accept it in review / save it to the project first)");
        }
        textures.insert(slot.clone(), Value::String(p.clone()));
    }
    let metallic = spec.params.get("metallic").and_then(Value::as_f64).unwrap_or(0.0);
    Ok(serde_json::json!({
        "path": material_path,
        "overwrite": true,
        "textures": textures,
        "tiling": spec.tiling,
        "metallic": metallic,
        "smoothness": 1.0,
        "configureImporters": true,
    }))
}

/// Where the Materials panel (human, main project) writes generated sets.
pub fn project_material_dir(name: &str) -> String {
    format!("Assets/_Project/Materials/Generated/{name}")
}

/// Where agents stage generated sets for review.
pub fn staging_material_dir(idea: &str, name: &str) -> String {
    format!("_Staging/{idea}/models/materials/{name}")
}

/// `CobbleStone_01` / `cobble-stone` → `cobble`, `stone`, `01` (lower-case words, camelCase split).
pub fn words(s: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut prev_lower = false;
    for c in s.chars() {
        if !c.is_ascii_alphanumeric() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            prev_lower = false;
            continue;
        }
        if c.is_ascii_uppercase() && prev_lower && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        prev_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        cur.push(c.to_ascii_lowercase());
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

const FAMILY_WORDS: &[(&str, &[&str])] = &[
    ("stone", &["stone", "rock", "cobble", "cobblestone", "brick", "marble", "granite", "concrete", "slate", "pebble"]),
    ("wood", &["wood", "wooden", "plank", "planks", "bark", "oak", "pine", "timber"]),
    ("metal", &["metal", "iron", "steel", "rust", "rusty", "copper", "gold", "brass", "chrome", "aluminium", "aluminum"]),
    ("fabric", &["fabric", "cloth", "leather", "carpet", "wool", "denim", "canvas"]),
    ("ground", &["ground", "dirt", "soil", "mud", "sand", "grass", "gravel", "snow", "moss"]),
    ("plastic", &["plastic", "rubber", "vinyl"]),
];

/// Automatic tags: material family from the name/path/preset, plus the render pipeline.
pub fn auto_tags(name: &str, path: &str, shader: Option<&str>, preset: Option<&str>) -> Vec<String> {
    let mut tags = BTreeSet::new();
    let ws: BTreeSet<String> = words(name).into_iter().chain(words(path)).collect();
    for (family, keys) in FAMILY_WORDS {
        if keys.iter().any(|k| ws.contains(*k)) || preset == Some(*family) {
            tags.insert(family.to_string());
        }
    }
    if let Some(s) = shader {
        let s = s.to_ascii_lowercase();
        if s.contains("universal") {
            tags.insert("urp".into());
        } else if s == "standard" || s.starts_with("standard ") {
            tags.insert("built-in".into());
        } else if s.contains("hdrp") {
            tags.insert("hdrp".into());
        } else {
            tags.insert("custom-shader".into());
        }
    }
    tags.into_iter().collect()
}

/// Entries from the bridge's `material_list` result:
/// `{materials:[{path, guid, name, shader, textures:{prop:{path, guid}}, thumbnail?}]}`.
pub fn from_bridge_list(v: &Value) -> Vec<MaterialEntry> {
    let Some(list) = v.get("materials").and_then(Value::as_array) else { return vec![] };
    list.iter()
        .filter_map(|m| {
            let path = m.get("path")?.as_str()?.to_owned();
            let name = m.get("name").and_then(Value::as_str).map(str::to_owned).unwrap_or_else(|| file_stem(&path));
            let shader = m.get("shader").and_then(Value::as_str).map(str::to_owned);
            let mut textures = BTreeMap::new();
            let mut guids = BTreeSet::new();
            if let Some(t) = m.get("textures").and_then(Value::as_object) {
                for (prop, tex) in t {
                    if let Some(p) = tex.get("path").and_then(Value::as_str) {
                        textures.insert(prop.clone(), p.to_owned());
                    }
                    if let Some(g) = tex.get("guid").and_then(Value::as_str).filter(|g| !g.is_empty()) {
                        guids.insert(g.to_owned());
                    }
                }
            }
            let tags = auto_tags(&name, &path, shader.as_deref(), None);
            Some(MaterialEntry {
                name,
                path,
                guid: m.get("guid").and_then(Value::as_str).map(str::to_owned),
                shader,
                source: MaterialSource::Project,
                textures,
                texture_guids: guids.into_iter().collect(),
                tags,
                thumbnail: m.get("thumbnail").and_then(Value::as_str).map(str::to_owned),
                preset: None,
            })
        })
        .collect()
}

/// Entries for CC0 library hits (`asset_library_search` results with `assetType: texture`).
pub fn from_library_hits(v: &Value) -> Vec<MaterialEntry> {
    let Some(list) = v.get("results").and_then(Value::as_array).or_else(|| v.as_array()) else { return vec![] };
    list.iter()
        .filter(|h| h.get("assetType").and_then(Value::as_str).is_none_or(|t| t == "texture"))
        .filter_map(|h| {
            let id = h.get("id")?.as_str()?.to_owned();
            let name = h.get("name").and_then(Value::as_str).unwrap_or(&id).to_owned();
            let source = h.get("source").and_then(Value::as_str).unwrap_or("library");
            let mut tags = auto_tags(&name, &id, None, None);
            if let Some(t) = h.get("tags").and_then(Value::as_array) {
                tags.extend(t.iter().filter_map(Value::as_str).map(|s| s.to_ascii_lowercase()));
            }
            tags.push("cc0".into());
            tags.sort();
            tags.dedup();
            Some(MaterialEntry {
                name,
                path: format!("{source}:{id}"),
                guid: None,
                shader: None,
                source: MaterialSource::Library,
                textures: BTreeMap::new(),
                texture_guids: vec![],
                tags,
                thumbnail: h.get("thumbnail").and_then(Value::as_str).map(str::to_owned),
                preset: None,
            })
        })
        .collect()
}

fn file_stem(p: &str) -> String {
    let f = p.rsplit('/').next().unwrap_or(p);
    f.strip_suffix(SPEC_SUFFIX).or_else(|| f.rsplit_once('.').map(|(s, _)| s)).unwrap_or(f).to_owned()
}

/// Find `*.material.json` specs under `Assets/_Project/**` (generated sets and accepted review
/// items) and the staging folders `_Staging/*/{models,sprites}/materials/**`, bounded.
pub fn scan_specs(root: &Path) -> Vec<(String, MaterialSpec)> {
    let mut out = vec![];
    let mut dirs: Vec<(PathBuf, usize)> = vec![(root.join("Assets/_Project"), 7)];
    if let Ok(rd) = std::fs::read_dir(root.join("_Staging")) {
        for e in rd.flatten() {
            dirs.push((e.path().join("models/materials"), 3));
            dirs.push((e.path().join("sprites/materials"), 3));
        }
    }
    for (d, depth) in dirs {
        if !d.is_dir() {
            continue;
        }
        for e in walkdir::WalkDir::new(&d).max_depth(depth).into_iter().flatten().take(50_000) {
            let p = e.path();
            if !p.to_string_lossy().ends_with(SPEC_SUFFIX) {
                continue;
            }
            let Ok(meta) = e.metadata() else { continue };
            if meta.len() > 256 * 1024 {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(p) else { continue };
            let Ok(spec) = serde_json::from_str::<MaterialSpec>(&text) else { continue };
            let rel = p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/");
            out.push((rel, spec));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

pub fn from_specs(specs: &[(String, MaterialSpec)]) -> Vec<MaterialEntry> {
    specs
        .iter()
        .map(|(rel, s)| MaterialEntry {
            name: s.name.clone(),
            path: s.material_path.clone().unwrap_or_else(|| rel.clone()),
            guid: None,
            shader: None,
            source: MaterialSource::Generated,
            textures: s.maps.clone(),
            texture_guids: vec![],
            tags: {
                let mut t = auto_tags(&s.name, rel, None, s.preset.as_deref());
                t.push("generated".into());
                t
            },
            thumbnail: None,
            preset: s.preset.clone(),
        })
        .collect()
}

/// Project + generated + library, generated sets folded into the project material they created.
pub fn merge(project: Vec<MaterialEntry>, generated: Vec<MaterialEntry>, library: Vec<MaterialEntry>) -> Vec<MaterialEntry> {
    let mut out = project;
    for g in generated {
        if let Some(p) = out.iter_mut().find(|p| p.path == g.path) {
            for t in g.tags {
                if !p.tags.contains(&t) {
                    p.tags.push(t);
                }
            }
            p.preset = p.preset.clone().or(g.preset);
        } else {
            out.push(g);
        }
    }
    out.extend(library);
    out
}

/// Search: every query word must appear in the name, path, tags or shader. Ranked by name hits.
pub fn search<'a>(entries: &'a [MaterialEntry], query: &str, source: Option<MaterialSource>, tag: Option<&str>) -> Vec<&'a MaterialEntry> {
    let q = words(query);
    let mut hits: Vec<(i32, &MaterialEntry)> = entries
        .iter()
        .filter(|e| source.is_none_or(|s| e.source == s))
        .filter(|e| tag.is_none_or(|t| e.tags.iter().any(|x| x == t)))
        .filter_map(|e| {
            let name_w = words(&e.name);
            let rest: Vec<String> = words(&e.path).into_iter().chain(e.tags.iter().cloned()).chain(e.shader.iter().flat_map(|s| words(s))).collect();
            let mut score = 0;
            for w in &q {
                if name_w.iter().any(|n| n.starts_with(w.as_str())) {
                    score += 3;
                } else if rest.iter().any(|n| n.starts_with(w.as_str())) {
                    score += 1;
                } else {
                    return None;
                }
            }
            Some((score, e))
        })
        .collect();
    hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    hits.into_iter().map(|(_, e)| e).collect()
}

/// Groups of project materials that share a shader and the exact same texture set.
pub fn duplicates(entries: &[MaterialEntry]) -> Vec<Vec<String>> {
    let mut groups: BTreeMap<(String, Vec<String>), Vec<String>> = BTreeMap::new();
    for e in entries.iter().filter(|e| e.source == MaterialSource::Project && !e.texture_guids.is_empty()) {
        let mut g = e.texture_guids.clone();
        g.sort();
        groups.entry((e.shader.clone().unwrap_or_default(), g)).or_default().push(e.path.clone());
    }
    groups.into_values().filter(|v| v.len() > 1).collect()
}

/// Every distinct tag with its count (for the filter chips).
pub fn tag_counts(entries: &[MaterialEntry]) -> Vec<(String, usize)> {
    let mut m: BTreeMap<String, usize> = BTreeMap::new();
    for e in entries {
        for t in &e.tags {
            *m.entry(t.clone()).or_default() += 1;
        }
    }
    let mut v: Vec<_> = m.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn bridge_list() -> Value {
        json!({"materials": [
            {"path":"Assets/_Project/Materials/M_CobbleStone.mat","guid":"g1","name":"M_CobbleStone","shader":"Universal Render Pipeline/Lit",
             "textures":{"_BaseMap":{"path":"Assets/T/cobble_d.png","guid":"t1"},"_BumpMap":{"path":"Assets/T/cobble_n.png","guid":"t2"}}},
            {"path":"Assets/Props/M_Cobble_Copy.mat","guid":"g2","name":"M_Cobble_Copy","shader":"Universal Render Pipeline/Lit",
             "textures":{"_BumpMap":{"path":"Assets/T/cobble_n.png","guid":"t2"},"_BaseMap":{"path":"Assets/T/cobble_d.png","guid":"t1"}}},
            {"path":"Assets/Props/RustyIron.mat","guid":"g3","shader":"Standard","textures":{}},
            {"guid":"broken-no-path"}
        ]})
    }

    #[test]
    fn index_tags_search_and_duplicates() {
        let p = from_bridge_list(&bridge_list());
        assert_eq!(p.len(), 3, "entries without a path are skipped");
        assert_eq!(p[2].name, "RustyIron", "name falls back to the file stem");
        assert!(p[0].tags.contains(&"stone".into()) && p[0].tags.contains(&"urp".into()));
        assert!(p[2].tags.contains(&"metal".into()) && p[2].tags.contains(&"built-in".into()));
        let d = duplicates(&p);
        assert_eq!(d, vec![vec!["Assets/_Project/Materials/M_CobbleStone.mat".to_string(), "Assets/Props/M_Cobble_Copy.mat".to_string()]]);
        let lib = from_library_hits(&json!({"results":[{"source":"ambientcg","id":"Rock023","name":"Rock 023","assetType":"texture","tags":["rock","cliff"]},{"source":"polyhaven","id":"chair","assetType":"model"}]}));
        assert_eq!(lib.len(), 1, "models are not materials");
        assert!(lib[0].tags.contains(&"cc0".into()) && lib[0].tags.contains(&"stone".into()));
        let all = merge(p, vec![], lib);
        let hits = search(&all, "cobble", None, None);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].name, "M_CobbleStone", "equal score → alphabetical");
        assert_eq!(search(&all, "stone urp", None, None).len(), 2, "every word must match");
        assert_eq!(search(&all, "", Some(MaterialSource::Library), None).len(), 1);
        assert_eq!(search(&all, "", None, Some("metal")).len(), 1);
        assert!(search(&all, "lava", None, None).is_empty());
        let counts = tag_counts(&all);
        assert_eq!(counts[0], ("stone".to_string(), 3));
    }

    #[test]
    fn specs_scan_and_merge() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let gen = root.join("Assets/_Project/Materials/Generated/Bark");
        std::fs::create_dir_all(&gen).unwrap();
        let spec = MaterialSpec { name: "Bark".into(), preset: Some("wood".into()), origin: "generated".into(), material_path: Some("Assets/_Project/Materials/Generated/Bark/M_Bark.mat".into()), ..Default::default() };
        std::fs::write(gen.join(spec_file_name("Bark")), serde_json::to_string(&spec).unwrap()).unwrap();
        let staged = root.join("_Staging/idea-1/models/materials/Moss");
        std::fs::create_dir_all(&staged).unwrap();
        std::fs::write(staged.join("Moss.material.json"), r#"{"name":"Moss","preset":"ground"}"#).unwrap();
        std::fs::write(staged.join("junk.material.json"), "not json").unwrap();
        let specs = scan_specs(root);
        assert_eq!(specs.iter().map(|(r, _)| r.as_str()).collect::<Vec<_>>(), ["Assets/_Project/Materials/Generated/Bark/T_Bark.material.json", "_Staging/idea-1/models/materials/Moss/Moss.material.json"]);
        // bridge args for creating the Unity material from a spec in Assets/
        let mut s2 = spec.clone();
        s2.maps.insert("baseMap".into(), "Assets/_Project/Materials/Generated/Bark/T_Bark.png".into());
        s2.maps.insert("roughness".into(), "Assets/_Project/Materials/Generated/Bark/T_Bark_Roughness.png".into());
        let a = create_args(&s2, "Assets/_Project/Materials/Generated/Bark/M_Bark.mat").unwrap();
        assert_eq!(a["textures"]["baseMap"], "Assets/_Project/Materials/Generated/Bark/T_Bark.png");
        assert!(a["textures"].get("roughness").is_none(), "Lit reads smoothness from the packed map");
        s2.maps.insert("normalMap".into(), "_Staging/i/models/materials/Bark/T_Bark_Normal.png".into());
        assert!(create_args(&s2, "Assets/x.mat").is_err(), "maps must be imported first");
        assert!(create_args(&spec, "Packages/x.mat").is_err());
        assert_eq!(material_asset_name("Bark"), "M_Bark");
        let w = write_spec(&root.join("tmp"), &spec).unwrap();
        assert!(w.ends_with("T_Bark.material.json"));
        let g = from_specs(&specs);
        assert!(g[0].tags.contains(&"wood".into()) && g[0].tags.contains(&"generated".into()));
        // the generated set folds into the project material it created
        let project = vec![MaterialEntry { name: "M_Bark".into(), path: "Assets/_Project/Materials/Generated/Bark/M_Bark.mat".into(), guid: None, shader: Some("Universal Render Pipeline/Lit".into()), source: MaterialSource::Project, textures: BTreeMap::new(), texture_guids: vec![], tags: vec!["urp".into()], thumbnail: None, preset: None }];
        let all = merge(project, g, vec![]);
        assert_eq!(all.len(), 2);
        assert!(all[0].tags.contains(&"generated".into()) && all[0].preset.as_deref() == Some("wood"));
        assert_eq!(words("CobbleStone_01-wet"), ["cobble", "stone", "01", "wet"]);
        assert_eq!(staging_material_dir("idea-1", "Moss"), "_Staging/idea-1/models/materials/Moss");
    }
}
