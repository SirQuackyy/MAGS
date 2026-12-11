//! ambientCG (<https://ambientcg.com>) — CC0 PBR materials and HDRIs.
//!
//! API v2: `GET https://ambientcg.com/api/v2/full_json?q=…&type=…&limit=…&include=downloadData,previewData,tagData,displayData`
//! (`foundAssets[]` with `downloadFolders.default.downloadFiletypeCategories.zip.downloads[]`,
//! each `{downloadLink, fileName, size, attribute: "1K-JPG" | "2K-PNG" | "4K" …}`).
//! Downloads are zips served via a redirect to `*.struffelproductions.com`.

use super::http::{encode, Http};
use super::{ext_lower, sanitize_component, score, tokens, AssetType, Credit, FetchRequest, FetchResult, LibraryHit, Source, IMAGE_EXTS, MODEL_EXTS};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};

pub const API: &str = "https://ambientcg.com/api/v2/full_json";
pub const LICENSE: &str = "CC0 1.0";
pub const LICENSE_URL: &str = "https://docs.ambientcg.com/license/";

fn kind_of(data_type: &str) -> AssetType {
    let d = data_type.to_ascii_lowercase();
    if d.contains("hdri") {
        AssetType::Hdri
    } else if d.contains("3d") || d.contains("model") {
        AssetType::Model
    } else {
        AssetType::Texture
    }
}

pub fn search_url(query: &str, t: AssetType, limit: usize) -> String {
    let mut u = format!("{API}?q={}&limit={}&include=downloadData,previewData,tagData,displayData", encode(query.trim()), limit.clamp(1, 100));
    match t {
        AssetType::Texture => u.push_str("&type=Material,PlainTexture,Atlas,Decal"),
        AssetType::Hdri => u.push_str("&type=HDRI"),
        _ => {}
    }
    u
}

pub fn lookup_url(id: &str) -> String {
    format!("{API}?id={}&include=downloadData,displayData,tagData", encode(id))
}

fn downloads(a: &Value) -> Vec<&Value> {
    a.pointer("/downloadFolders/default/downloadFiletypeCategories")
        .and_then(Value::as_object)
        .map(|cats| cats.values().flat_map(|c| c["downloads"].as_array().map(|d| d.iter().collect::<Vec<_>>()).unwrap_or_default()).collect())
        .unwrap_or_default()
}

pub fn parse_search(v: &Value, query: &str, t: AssetType, limit: usize) -> Vec<LibraryHit> {
    let q = tokens(query);
    let mut hits: Vec<LibraryHit> = v["foundAssets"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|a| {
            let id = a["assetId"].as_str()?.to_owned();
            let kind = kind_of(a["dataType"].as_str().unwrap_or(""));
            if !t.matches(kind) {
                return None;
            }
            let name = a["displayName"].as_str().filter(|s| !s.is_empty()).unwrap_or(&id).to_owned();
            let tags: Vec<String> = a["tags"].as_array().map(|t| t.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
            let nt = tokens(&format!("{id} {name}"));
            let tt = tokens(&format!("{} {}", tags.join(" "), a["displayCategory"].as_str().unwrap_or("")));
            // the API already filtered by `q`; keep its order but rank exact name hits first
            let s = score(&q, &[(&nt, 3.0), (&tt, 1.5)]).max(0.5) + a["popularityScore"].as_f64().unwrap_or(0.0).max(1.0).log10() as f32 * 0.05;
            let attrs: Vec<String> = downloads(a).iter().filter_map(|d| d["attribute"].as_str().map(str::to_owned)).collect();
            Some(LibraryHit {
                source: Source::Ambientcg,
                id: id.clone(),
                name,
                asset_type: kind,
                tags,
                authors: vec!["ambientCG".into()],
                license: LICENSE.into(),
                url: a["shortLink"].as_str().map(str::to_owned).unwrap_or_else(|| format!("https://ambientcg.com/a/{id}")),
                thumbnail: a.pointer("/previewImage/256-PNG").and_then(Value::as_str).map(str::to_owned),
                score: s,
                details: json!({ "dataType": a["dataType"], "maps": a["maps"], "downloads": attrs, "category": a["displayCategory"] }),
            })
        })
        .collect();
    hits.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.id.cmp(&b.id)));
    hits.truncate(limit);
    hits
}

/// Choose the zip for `res` (`1K`) and `fmt` (`JPG` / `PNG`; HDRIs have no format suffix).
pub fn pick_download(a: &Value, res: &str, fmt: Option<&str>) -> Result<(String, String, Option<u64>)> {
    let all = downloads(a);
    if all.is_empty() {
        bail!("no downloads listed");
    }
    let res = if res.is_empty() { "1K".to_owned() } else { res.to_ascii_uppercase() };
    let fmt = fmt.map(|f| f.to_ascii_uppercase()).unwrap_or_else(|| "JPG".into());
    let attr = |d: &Value| d["attribute"].as_str().unwrap_or("").to_ascii_uppercase();
    let wanted = [format!("{res}-{fmt}"), res.clone()];
    let d = wanted
        .iter()
        .find_map(|w| all.iter().find(|d| attr(d) == *w))
        .or_else(|| all.iter().find(|d| attr(d).starts_with(&res)))
        .with_context(|| format!("no {res} download; available: {}", all.iter().map(|d| attr(d)).collect::<Vec<_>>().join(", ")))?;
    let url = d["downloadLink"].as_str().or_else(|| d["fullDownloadPath"].as_str()).context("download link")?.to_owned();
    let name = d["fileName"].as_str().and_then(sanitize_component).context("download file name")?;
    Ok((url, name, d["size"].as_u64()))
}

/// Extract image/model files from `zip_path` flat into `dest_dir` (zip-slip safe:
/// directory parts are dropped and names sanitised), capped at `max_total` bytes and 200 entries.
pub fn extract_flat(zip_path: &Path, dest_dir: &Path, prefix: &str, max_total: u64) -> Result<Vec<PathBuf>> {
    let f = std::fs::File::open(zip_path)?;
    let mut zip = zip::ZipArchive::new(f).context("not a zip archive")?;
    if zip.len() > 2000 {
        bail!("archive has too many entries");
    }
    let mut out = vec![];
    let mut total = 0u64;
    for i in 0..zip.len() {
        let mut e = zip.by_index(i)?;
        if e.is_dir() {
            continue;
        }
        let Ok(raw) = e.name().map(|n| n.replace('\\', "/")) else { continue };
        let base = raw.rsplit('/').next().unwrap_or("");
        let Some(mut name) = sanitize_component(base) else { continue };
        let ext = ext_lower(Path::new(&name));
        if !(IMAGE_EXTS.contains(&ext.as_str()) || MODEL_EXTS.contains(&ext.as_str())) {
            continue;
        }
        if !prefix.is_empty() && !name.starts_with(prefix) {
            name = format!("{prefix}_{name}");
        }
        if out.len() >= 200 {
            bail!("archive has too many files");
        }
        total += e.size();
        if total > max_total {
            bail!("archive expands beyond {} MB", max_total >> 20);
        }
        let dest = dest_dir.join(&name);
        let mut w = std::fs::File::create(&dest)?;
        let mut limited = (&mut e).take(max_total);
        std::io::copy(&mut limited, &mut w)?;
        out.push(dest);
    }
    if out.is_empty() {
        bail!("archive contained no usable texture/model files");
    }
    out.sort();
    Ok(out)
}

/// Normalise an extracted set so it travels as one review item: drop previews / DirectX
/// normals / tonemapped HDRI previews, strip the `_1K-JPG` attribute, and name the
/// albedo (or the HDRI) `<id>.<ext>` so every other map is a `<id>_…` sidecar.
pub fn tidy_set(id: &str, files: Vec<PathBuf>) -> Result<(PathBuf, Vec<PathBuf>)> {
    let mut kept = vec![];
    for f in files {
        let name = f.file_name().and_then(|n| n.to_str()).unwrap_or("").to_owned();
        let stem = Path::new(&name).file_stem().and_then(|s| s.to_str()).unwrap_or("").to_owned();
        let low = name.to_ascii_lowercase();
        let preview = stem.eq_ignore_ascii_case(id) && (low.ends_with(".png") || low.ends_with(".jpg"));
        if preview || low.contains("normaldx") || low.contains("tonemapped") {
            let _ = std::fs::remove_file(&f);
            continue;
        }
        kept.push(f);
    }
    if kept.is_empty() {
        bail!("no usable maps in the download");
    }
    let is_main = |p: &PathBuf| {
        let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_ascii_lowercase();
        n.contains("_color") || n.contains("albedo") || n.contains("basecolor") || n.ends_with(".exr") || n.ends_with(".hdr")
    };
    let main_idx = kept.iter().position(is_main).unwrap_or(0);
    let mut out = vec![];
    let mut main = kept[main_idx].clone();
    for (i, f) in kept.iter().enumerate() {
        let name = f.file_name().and_then(|n| n.to_str()).unwrap_or("").to_owned();
        let ext = ext_lower(f);
        let new_name = if i == main_idx {
            format!("{id}.{ext}")
        } else {
            // `<Id>_1K-JPG_NormalGL.jpg` → `<Id>_NormalGL.jpg`
            let stem = Path::new(&name).file_stem().and_then(|s| s.to_str()).unwrap_or("").to_owned();
            let parts: Vec<&str> = stem.split('_').collect();
            let rest: Vec<&str> = parts
                .iter()
                .skip(1)
                .filter(|p| !(p.len() >= 2 && p.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false) && p.to_ascii_uppercase().contains('K')))
                .copied()
                .collect();
            let suffix = if rest.is_empty() { format!("map{i}") } else { rest.join("_") };
            format!("{id}_{suffix}.{ext}")
        };
        let dest = f.with_file_name(sanitize_component(&new_name).context("bad map name")?);
        if dest != *f {
            std::fs::rename(f, &dest)?;
        }
        if i == main_idx {
            main = dest.clone();
        }
        out.push(dest);
    }
    out.sort();
    Ok((main, out))
}

pub fn fetch(http: &Http, req: &FetchRequest, dest_dir: &Path) -> Result<FetchResult> {
    let id = sanitize_component(&req.id).filter(|s| *s == req.id).context("invalid ambientCG id")?;
    let v = http.get_json(&lookup_url(&id))?;
    let a = v["foundAssets"]
        .as_array()
        .and_then(|arr| arr.iter().find(|a| a["assetId"].as_str().map(|x| x.eq_ignore_ascii_case(&id)).unwrap_or(false)))
        .with_context(|| format!("ambientCG asset `{id}` not found"))?
        .clone();
    let kind = kind_of(a["dataType"].as_str().unwrap_or(""));
    if !req.asset_type.matches(kind) {
        bail!("`{id}` is a {kind:?}, not a {:?}", req.asset_type);
    }
    let (url, file, size) = pick_download(&a, &req.resolution, req.format.as_deref())?;
    std::fs::create_dir_all(dest_dir)?;
    let zip_path = dest_dir.join(format!(".{file}.download"));
    let bytes = http.download(&url, &zip_path, size)?;
    let files = if ext_lower(Path::new(&file)) == "zip" {
        let r = extract_flat(&zip_path, dest_dir, &id, http.max_bytes.saturating_mul(4));
        let _ = std::fs::remove_file(&zip_path);
        r?
    } else {
        let dest = dest_dir.join(&file);
        std::fs::rename(&zip_path, &dest)?;
        vec![dest]
    };
    let (main, files) = tidy_set(&id, files)?;
    let name = a["displayName"].as_str().filter(|s| !s.is_empty()).unwrap_or(&id).to_owned();
    let mut notes = vec![format!("ambientCG `{id}` ({kind:?}) — CC0.")];
    if kind == AssetType::Texture {
        notes.push(format!("Maps are named {id}.<ext> (albedo) + {id}_<Map>.<ext>, so Accept & Import moves the whole set together. NormalGL is the Unity (OpenGL) normal map; DirectX normals and previews were dropped."));
    }
    Ok(FetchResult {
        main,
        files,
        bytes,
        asset_type: kind,
        credit: Credit {
            name,
            source: Source::Ambientcg,
            source_id: id.clone(),
            url: format!("https://ambientcg.com/a/{id}"),
            authors: vec!["ambientCG".into()],
            license: LICENSE.into(),
            license_url: Some(LICENSE_URL.into()),
        },
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn fixture() -> Value {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/assetlib/ambientcg_full_json.json");
        serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap()
    }

    #[test]
    fn parses_real_search_response() {
        let hits = parse_search(&fixture(), "brick", AssetType::Any, 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "Ground111");
        assert_eq!(hits[0].asset_type, AssetType::Texture);
        assert!(hits[0].thumbnail.as_deref().unwrap().starts_with("https://"));
        assert!(hits[0].details["downloads"].as_array().unwrap().iter().any(|d| d == "1K-JPG"));
        assert!(parse_search(&fixture(), "brick", AssetType::Hdri, 10).is_empty());
        assert!(search_url("red brick", AssetType::Texture, 5).contains("q=red%20brick"));
    }

    #[test]
    fn picks_downloads() {
        let a = &fixture()["foundAssets"][0];
        let (url, name, size) = pick_download(a, "1k", None).unwrap();
        assert!(url.starts_with("https://ambientcg.com/get?file="));
        assert_eq!(name, "Ground111_1K-JPG.zip");
        assert!(size.unwrap() > 1_000_000);
        assert_eq!(pick_download(a, "1K", Some("png")).unwrap().1, "Ground111_1K-PNG.zip");
        assert!(pick_download(a, "16K", None).is_err());
    }

    #[test]
    fn zip_extraction_is_flat_and_filtered() {
        let dir = tempfile::tempdir().unwrap();
        let zp = dir.path().join("a.zip");
        {
            let mut z = zip::ZipWriter::new(std::fs::File::create(&zp).unwrap());
            let o = zip::write::SimpleFileOptions::default();
            for (n, data) in [("../../evil.png", &b"x"[..]), ("Ground111_1K-JPG_Color.jpg", b"jpg"), ("sub/dir/Ground111_1K-JPG_NormalGL.jpg", b"n"), ("run.bat", b"echo"), ("Ground111.usda", b"u")] {
                z.start_file(n, o).unwrap();
                z.write_all(data).unwrap();
            }
            z.finish().unwrap();
        }
        let out_dir = dir.path().join("out");
        std::fs::create_dir_all(&out_dir).unwrap();
        let files = extract_flat(&zp, &out_dir, "Ground111", 1 << 20).unwrap();
        let names: Vec<String> = files.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["Ground111_1K-JPG_Color.jpg", "Ground111_1K-JPG_NormalGL.jpg", "Ground111_evil.png"]);
        assert!(files.iter().all(|p| p.parent().unwrap() == out_dir));
        assert!(!dir.path().join("evil.png").exists() && !out_dir.join("run.bat").exists());
        assert!(extract_flat(&zp, &out_dir, "G", 2).is_err(), "size cap");
    }

    #[test]
    fn material_sets_travel_together() {
        let dir = tempfile::tempdir().unwrap();
        let names = ["Planks037A.png", "Planks037A_1K-JPG_Color.jpg", "Planks037A_1K-JPG_NormalGL.jpg", "Planks037A_1K-JPG_NormalDX.jpg", "Planks037A_1K-JPG_Roughness.jpg", "Planks037A_1K-JPG_AmbientOcclusion.jpg"];
        let files: Vec<PathBuf> = names.iter().map(|n| { let p = dir.path().join(n); std::fs::write(&p, b"x").unwrap(); p }).collect();
        let (main, out) = tidy_set("Planks037A", files).unwrap();
        assert_eq!(main.file_name().unwrap(), "Planks037A.jpg");
        let got: Vec<String> = out.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(got, vec!["Planks037A.jpg", "Planks037A_AmbientOcclusion.jpg", "Planks037A_NormalGL.jpg", "Planks037A_Roughness.jpg"]);
        assert!(!dir.path().join("Planks037A.png").exists() && !dir.path().join("Planks037A_1K-JPG_NormalDX.jpg").exists());
        // HDRI zip: the EXR becomes the main file, the tonemapped preview is dropped
        let h = ["Sky011_1K-HDR.exr", "Sky011_1K-TONEMAPPED.jpg", "Sky011.png"];
        let files: Vec<PathBuf> = h.iter().map(|n| { let p = dir.path().join(n); std::fs::write(&p, b"x").unwrap(); p }).collect();
        let (main, out) = tidy_set("Sky011", files).unwrap();
        assert_eq!(main.file_name().unwrap(), "Sky011.exr");
        assert_eq!(out.len(), 1);
    }

    /// Live: `cargo test -p studio-media -- --ignored ambientcg_live`
    #[test]
    #[ignore]
    fn ambientcg_live() {
        let http = Http::new(64 << 20);
        let v = http.get_json(&search_url("planks", AssetType::Texture, 3)).unwrap();
        let hits = parse_search(&v, "planks", AssetType::Texture, 3);
        assert!(!hits.is_empty());
        let dir = tempfile::tempdir().unwrap();
        let r = FetchRequest { id: hits[0].id.clone(), asset_type: AssetType::Texture, resolution: "1K".into(), format: None, maps: vec![] };
        let res = fetch(&http, &r, &dir.path().join("t")).unwrap();
        assert!(res.files.len() >= 3, "{:?}", res.files);
    }
}
