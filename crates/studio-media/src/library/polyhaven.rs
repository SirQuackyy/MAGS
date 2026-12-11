//! Poly Haven (<https://polyhaven.com>) — CC0 models, textures and HDRIs.
//!
//! API: `GET https://api.polyhaven.com/assets?t=models|textures|hdris|all`
//! (map id → info), `GET /files/<id>` (per-format, per-resolution file tree
//! with `url`, `size`, `md5` and, for models, `include` dependencies).

use super::http::{read_cache, write_cache, Http};
use super::{sanitize_component, sanitize_rel, score, tokens, AssetType, Credit, FetchRequest, FetchResult, LibraryHit, Source};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const API: &str = "https://api.polyhaven.com";
pub const LICENSE: &str = "CC0 1.0";
pub const LICENSE_URL: &str = "https://creativecommons.org/publicdomain/zero/1.0/";

#[derive(Debug, Clone)]
pub struct PhAsset {
    pub id: String,
    pub name: String,
    pub kind: AssetType,
    pub tags: Vec<String>,
    pub categories: Vec<String>,
    pub authors: Vec<String>,
    pub description: String,
    pub info: Value,
}

fn kind_of(t: i64) -> AssetType {
    match t {
        0 => AssetType::Hdri,
        1 => AssetType::Texture,
        _ => AssetType::Model,
    }
}

pub fn type_param(t: AssetType) -> &'static str {
    match t {
        AssetType::Model => "models",
        AssetType::Texture => "textures",
        AssetType::Hdri => "hdris",
        _ => "all",
    }
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default()
}

/// Parse `/assets` output.
pub fn parse_listing(v: &Value) -> Vec<PhAsset> {
    let Some(map) = v.as_object() else { return vec![] };
    let mut out: Vec<PhAsset> = map
        .iter()
        .map(|(id, a)| PhAsset {
            id: id.clone(),
            name: a["name"].as_str().unwrap_or(id).to_owned(),
            kind: kind_of(a["type"].as_i64().unwrap_or(2)),
            tags: strs(&a["tags"]),
            categories: strs(&a["categories"]),
            authors: a["authors"].as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default(),
            description: a["description"].as_str().unwrap_or_default().to_owned(),
            info: a.clone(),
        })
        .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

pub fn search(assets: &[PhAsset], query: &str, t: AssetType, limit: usize) -> Vec<LibraryHit> {
    let q = tokens(query);
    let mut hits: Vec<LibraryHit> = assets
        .iter()
        .filter(|a| t.matches(a.kind))
        .filter_map(|a| {
            let name = tokens(&format!("{} {}", a.id, a.name));
            let tags = tokens(&a.tags.join(" "));
            let cats = tokens(&format!("{} {}", a.categories.join(" "), a.info["category"].as_str().unwrap_or("")));
            let desc = tokens(&a.description);
            let s = score(&q, &[(&name, 3.0), (&tags, 2.0), (&cats, 1.5), (&desc, 0.5)]);
            if s <= 0.0 {
                return None;
            }
            // popularity breaks ties
            let pop = a.info["download_count"].as_f64().unwrap_or(0.0).max(1.0).log10() as f32 * 0.05;
            Some(LibraryHit {
                source: Source::Polyhaven,
                id: a.id.clone(),
                name: a.name.clone(),
                asset_type: a.kind,
                tags: a.tags.clone(),
                authors: a.authors.clone(),
                license: LICENSE.into(),
                url: format!("https://polyhaven.com/a/{}", a.id),
                thumbnail: a.info["thumbnail_url"].as_str().map(str::to_owned).or_else(|| Some(format!("https://cdn.polyhaven.com/asset_img/thumbs/{}.png?width=256&height=256", a.id))),
                score: s + pop,
                details: json!({
                    "category": a.info["category"],
                    "polycount": a.info["polycount"],
                    "maxResolution": a.info["max_resolution"],
                    "dimensionsMm": a.info["dimensions"],
                    "description": a.description,
                }),
            })
        })
        .collect();
    hits.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.id.cmp(&b.id)));
    hits.truncate(limit);
    hits
}

/// Fetch (and cache for 24 h) the asset listing for `t`.
pub fn listing(http: &Http, cache_dir: Option<&Path>, t: AssetType) -> Result<Vec<PhAsset>> {
    let tp = type_param(t);
    let cache = cache_dir.map(|d| d.join(format!("polyhaven-{tp}.json")));
    if let Some(v) = cache.as_deref().and_then(|c| read_cache(c, Duration::from_secs(24 * 3600))) {
        return Ok(parse_listing(&v));
    }
    let v = http.get_json(&format!("{API}/assets?t={tp}"))?;
    if let Some(c) = &cache {
        write_cache(c, &v);
    }
    Ok(parse_listing(&v))
}

/// One file to download: relative destination path, URL, expected size.
#[derive(Debug, Clone, PartialEq)]
pub struct PlannedFile {
    pub rel: PathBuf,
    pub url: String,
    pub size: Option<u64>,
}

fn pick_res<'a>(node: &'a Value, want: &str) -> Result<(&'a Value, String)> {
    let obj = node.as_object().context("no resolutions")?;
    let want = want.to_ascii_lowercase();
    if let Some(v) = obj.get(&want) {
        return Ok((v, want));
    }
    // closest lower resolution, else the smallest available
    let num = |s: &str| s.trim_end_matches('k').parse::<u32>().unwrap_or(0);
    let w = num(&want);
    let mut keys: Vec<&String> = obj.keys().collect();
    keys.sort_by_key(|k| num(k));
    let pick = keys.iter().rev().find(|k| num(k) <= w).or_else(|| keys.first()).context("no resolutions")?;
    Ok((&obj[pick.as_str()], pick.to_string()))
}

fn file_name(url: &str) -> Result<String> {
    let last = url.split('?').next().unwrap_or(url).rsplit('/').next().unwrap_or("");
    sanitize_component(last).with_context(|| format!("unusable file name in {url}"))
}

/// Turn a `/files/<id>` tree into a download plan.
pub fn plan(files: &Value, kind: AssetType, req: &FetchRequest) -> Result<(Vec<PlannedFile>, String)> {
    let res_want = if req.resolution.is_empty() { "1k" } else { req.resolution.as_str() };
    let mut out = vec![];
    match kind {
        AssetType::Model => {
            let fmt = req.format.clone().unwrap_or_else(|| "fbx".into()).to_ascii_lowercase();
            let node = files.get(&fmt).with_context(|| format!("format `{fmt}` not offered; available: {}", files.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>().join(", ")).unwrap_or_default()))?;
            let (r, res) = pick_res(node, res_want)?;
            let f = r.get(&fmt).context("missing file entry")?;
            let url = f["url"].as_str().context("missing url")?.to_owned();
            out.push(PlannedFile { rel: PathBuf::from(file_name(&url)?), url, size: f["size"].as_u64() });
            if let Some(inc) = f["include"].as_object() {
                for (rel, e) in inc {
                    let rel = sanitize_rel(rel).with_context(|| format!("unsafe include path `{rel}`"))?;
                    out.push(PlannedFile { rel, url: e["url"].as_str().context("include url")?.to_owned(), size: e["size"].as_u64() });
                }
            }
            Ok((out, res))
        }
        AssetType::Texture => {
            let fmt = req.format.clone().unwrap_or_else(|| "jpg".into()).to_ascii_lowercase();
            let maps: Vec<String> = if req.maps.is_empty() { ["Diffuse", "nor_gl", "Rough", "AO"].map(String::from).to_vec() } else { req.maps.clone() };
            let mut res_used = String::new();
            for m in &maps {
                let Some(node) = files.get(m.as_str()) else {
                    if req.maps.is_empty() {
                        continue; // default set: skip maps this texture lacks
                    }
                    bail!("map `{m}` not offered; available: {}", files.as_object().map(|o| o.keys().cloned().collect::<Vec<_>>().join(", ")).unwrap_or_default());
                };
                let (r, res) = pick_res(node, res_want)?;
                let f = r.get(&fmt).with_context(|| format!("map `{m}` has no {fmt}"))?;
                let url = f["url"].as_str().context("missing url")?.to_owned();
                // the first map (albedo by default) is `<id>.<ext>` so the others (`<id>_nor_gl_1k…`)
                // are its sidecars and Accept & Import moves the whole set together
                let rel = if out.is_empty() { PathBuf::from(format!("{}.{fmt}", sanitize_component(&req.id).context("bad id")?)) } else { PathBuf::from(file_name(&url)?) };
                out.push(PlannedFile { rel, url, size: f["size"].as_u64() });
                res_used = res;
            }
            if out.is_empty() {
                bail!("none of the requested maps exist");
            }
            Ok((out, res_used))
        }
        AssetType::Hdri => {
            let fmt = req.format.clone().unwrap_or_else(|| "hdr".into()).to_ascii_lowercase();
            let node = files.get("hdri").context("no hdri files")?;
            let (r, res) = pick_res(node, res_want)?;
            let f = r.get(&fmt).with_context(|| format!("HDRI has no {fmt} (use hdr or exr)"))?;
            let url = f["url"].as_str().context("missing url")?.to_owned();
            out.push(PlannedFile { rel: PathBuf::from(file_name(&url)?), url, size: f["size"].as_u64() });
            Ok((out, res))
        }
        other => bail!("Poly Haven has no {other:?} assets"),
    }
}

/// Download one asset into `dest_dir` (already resolved inside the worktree).
pub fn fetch(http: &Http, req: &FetchRequest, dest_dir: &Path) -> Result<FetchResult> {
    let id = sanitize_component(&req.id).filter(|s| *s == req.id).context("invalid Poly Haven id")?;
    let info = http.get_json(&format!("{API}/info/{id}"))?;
    let kind = kind_of(info["type"].as_i64().context("unknown Poly Haven asset")?);
    if !req.asset_type.matches(kind) {
        bail!("`{id}` is a {kind:?}, not a {:?}", req.asset_type);
    }
    let files = http.get_json(&format!("{API}/files/{id}"))?;
    let (plan, res) = plan(&files, kind, req)?;
    let total: u64 = plan.iter().filter_map(|p| p.size).sum();
    if total > http.max_bytes {
        bail!("`{id}` at {res} is {} MB, over the {} MB cap — pick a lower resolution", total >> 20, http.max_bytes >> 20);
    }
    std::fs::create_dir_all(dest_dir)?;
    let mut written = vec![];
    let mut bytes = 0;
    for f in &plan {
        let dest = dest_dir.join(&f.rel);
        bytes += http.download(&f.url, &dest, f.size)?;
        written.push(dest);
    }
    let authors = info["authors"].as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
    let name = info["name"].as_str().unwrap_or(&id).to_owned();
    let mut notes = vec![format!("Poly Haven `{id}` ({kind:?}, {res}) — CC0, attribution optional but recorded.")];
    match kind {
        AssetType::Model => notes.push(
            "Next: run blender_batch {recipe:\"unity_fbx_export\"} on the main file to get a Unity-ready SM_<Name>.fbx with textures as sidecars, then mesh_budget_and_rig_auditor and submit_for_review.".into(),
        ),
        AssetType::Texture => notes.push("Normal map is OpenGL-style (nor_gl), which is what Unity expects. Submit the maps with kind:\"model\" (3D) or kind:\"sprite\" (2D).".into()),
        AssetType::Hdri => notes.push("HDRI: submit with kind:\"model\"; once imported set Texture Shape = Cube (unity_import_settings) and use it as a Skybox/Panoramic material.".into()),
        _ => {}
    }
    Ok(FetchResult {
        main: written.first().cloned().unwrap_or_else(|| dest_dir.to_path_buf()),
        files: written,
        bytes,
        asset_type: kind,
        credit: Credit {
            name,
            source: Source::Polyhaven,
            source_id: id.clone(),
            url: format!("https://polyhaven.com/a/{id}"),
            authors,
            license: LICENSE.into(),
            license_url: Some(LICENSE_URL.into()),
        },
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Value {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/assetlib").join(name);
        serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap()
    }

    fn req(kind: AssetType) -> FetchRequest {
        FetchRequest { id: "x".into(), asset_type: kind, resolution: "1k".into(), format: None, maps: vec![] }
    }

    #[test]
    fn parses_real_listing_and_searches() {
        let assets = parse_listing(&fixture("polyhaven_assets.json"));
        assert_eq!(assets.len(), 6);
        assert!(assets.iter().any(|a| a.kind == AssetType::Hdri));
        assert!(assets.iter().any(|a| a.kind == AssetType::Texture));
        let chair = search(&assets, "chair", AssetType::Any, 5);
        assert_eq!(chair[0].id, "ArmChair_01");
        assert_eq!(chair[0].asset_type, AssetType::Model);
        assert_eq!(chair[0].license, "CC0 1.0");
        assert!(chair[0].details["polycount"].as_u64().unwrap() > 1000);
        assert!(search(&assets, "chair", AssetType::Hdri, 5).is_empty());
        let asphalt = search(&assets, "asphalt road", AssetType::Texture, 5);
        assert_eq!(asphalt[0].id, "aerial_asphalt_01");
    }

    #[test]
    fn plans_model_with_includes() {
        let (p, res) = plan(&fixture("polyhaven_files_model.json"), AssetType::Model, &req(AssetType::Model)).unwrap();
        assert_eq!(res, "1k");
        assert_eq!(p[0].rel, PathBuf::from("ArmChair_01_1k.fbx"));
        assert!(p.iter().any(|f| f.rel.starts_with("textures")));
        assert!(p.iter().all(|f| f.url.starts_with("https://dl.polyhaven.org/") && f.size.is_some()));
        let mut g = req(AssetType::Model);
        g.format = Some("gltf".into());
        g.resolution = "8k".into(); // falls back to the closest lower resolution
        let (p, res) = plan(&fixture("polyhaven_files_model.json"), AssetType::Model, &g).unwrap();
        assert_eq!(res, "1k");
        assert!(p[0].rel.to_string_lossy().ends_with(".gltf"));
        g.format = Some("usdz".into());
        assert!(plan(&fixture("polyhaven_files_model.json"), AssetType::Model, &g).is_err());
    }

    #[test]
    fn plans_texture_and_hdri() {
        let mut tr = req(AssetType::Texture);
        tr.id = "aerial_asphalt_01".into();
        let (p, _) = plan(&fixture("polyhaven_files_texture.json"), AssetType::Texture, &tr).unwrap();
        let names: Vec<String> = p.iter().map(|f| f.rel.to_string_lossy().into_owned()).collect();
        assert_eq!(names.len(), 4, "{names:?}");
        assert_eq!(names[0], "aerial_asphalt_01.jpg");
        assert!(names[1..].iter().all(|n| n.starts_with("aerial_asphalt_01_")), "{names:?}");
        assert!(names.iter().any(|n| n.contains("nor_gl")));
        let mut r = req(AssetType::Texture);
        r.maps = vec!["arm".into()];
        r.format = Some("png".into());
        let (p, _) = plan(&fixture("polyhaven_files_texture.json"), AssetType::Texture, &r).unwrap();
        assert!(p[0].rel.to_string_lossy().ends_with(".png"));
        r.maps = vec!["Sparkle".into()];
        assert!(plan(&fixture("polyhaven_files_texture.json"), AssetType::Texture, &r).is_err());
        let (p, _) = plan(&fixture("polyhaven_files_hdri.json"), AssetType::Hdri, &req(AssetType::Hdri)).unwrap();
        assert!(p[0].rel.to_string_lossy().ends_with("_1k.hdr"));
    }

    /// Live: `cargo test -p studio-media -- --ignored polyhaven_live`
    #[test]
    #[ignore]
    fn polyhaven_live() {
        let http = Http::new(64 << 20);
        let dir = tempfile::tempdir().unwrap();
        let assets = listing(&http, Some(dir.path()), AssetType::Hdri).unwrap();
        assert!(assets.len() > 100);
        let hit = &search(&assets, "sunset", AssetType::Hdri, 1)[0];
        let mut r = req(AssetType::Hdri);
        r.id = hit.id.clone();
        let res = fetch(&http, &r, &dir.path().join("hdri")).unwrap();
        assert!(res.bytes > 100_000);
        assert!(res.main.is_file());
    }
}
