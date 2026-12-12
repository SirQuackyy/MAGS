//! External 3D model sources with licence tracking (`extmodels_search` / `extmodels_import`,
//! Asset Forge → External models):
//!
//! * [`sketchfab`] — Sketchfab Data API v3. Search and model details are public; downloading
//!   needs the user's API token (`SKETCHFAB_API_TOKEN`, Sketchfab → Settings → Password & API),
//!   sent as `Authorization: Token …` to `api.sketchfab.com` only. The download endpoint answers
//!   with short-lived signed archive URLs on `sketchfab-prod-media.s3.amazonaws.com`, fetched
//!   **without** the token, each redirect hop re-checked.
//! * [`polypizza`] — Poly Pizza (low-poly CC0 / CC-BY), API v1.1 with an API key
//!   (`POLYPIZZA_API_KEY`, header `x-auth-token`).
//! * [`fab`] — Epic's Fab has no public API (its web endpoints are undocumented and downloads need
//!   an Epic login), so Fab models are files the user downloaded, imported with a licence
//!   declaration.
//!
//! Every import records a `<asset>.license.json` sidecar (source, URL, author, licence, TASL
//! attribution) that the licence audit and the credits pick up, and runs the licence policy in
//! [`license`] first (non-commercial licences in a commercial project, no-derivatives licences
//! with the studio's clean-up, editorial/unknown licences are blocked unless overridden).
//!
//! Security: HTTPS client only (`genapi`'s exact-host API allowlist plus per-source download host
//! checks), size caps, archive entries sanitised (zip-slip safe), downloaded files are data —
//! never executed.

pub mod fab;
pub mod license;
pub mod polypizza;
pub mod sketchfab;

use anyhow::{bail, Context, Result};
pub use license::{attribution, check, ExtLicense, Verdict};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExtSource {
    Sketchfab,
    Polypizza,
    Fab,
}

impl ExtSource {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().replace([' ', '-', '_'], "").as_str() {
            "sketchfab" | "sf" => Some(ExtSource::Sketchfab),
            "polypizza" | "pp" | "poly.pizza" => Some(ExtSource::Polypizza),
            "fab" | "epicfab" => Some(ExtSource::Fab),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ExtSource::Sketchfab => "Sketchfab",
            ExtSource::Polypizza => "Poly Pizza",
            ExtSource::Fab => "Fab",
        }
    }

    /// Secret the source needs (search / download).
    pub fn key_name(self) -> Option<&'static str> {
        match self {
            ExtSource::Sketchfab => Some(sketchfab::TOKEN_ENV),
            ExtSource::Polypizza => Some(polypizza::KEY_ENV),
            ExtSource::Fab => None,
        }
    }

    /// Whether the thumbnail / archive at `host` may be fetched for this source (HTTPS, no port —
    /// checked by the client).
    pub fn download_host_ok(self, host: &str) -> bool {
        let h = host.to_ascii_lowercase();
        match self {
            ExtSource::Sketchfab => sketchfab::DOWNLOAD_HOSTS.contains(&h.as_str()),
            ExtSource::Polypizza => polypizza::DOWNLOAD_HOSTS.contains(&h.as_str()),
            ExtSource::Fab => false,
        }
    }
}

/// One search result / model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtModel {
    pub source: ExtSource,
    pub id: String,
    pub name: String,
    pub author: String,
    pub author_url: Option<String>,
    /// The model's web page (also the attribution link).
    pub page_url: String,
    pub license: ExtLicense,
    /// The licence as the source names it.
    pub license_label: String,
    pub license_url: String,
    pub thumbnail: Option<String>,
    pub triangles: Option<u64>,
    pub vertices: Option<u64>,
    /// Archive formats the source offers (`glb`, `gltf`, …).
    pub formats: Vec<String>,
    /// Size of the archive the import would download, when known.
    pub download_bytes: Option<u64>,
    pub animated: bool,
    pub downloadable: bool,
    pub tags: Vec<String>,
    /// Poly Pizza: the direct `.glb` URL from the search result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direct_download: Option<String>,
}

impl ExtModel {
    pub fn attribution(&self) -> String {
        attribution(&self.name, &self.page_url, &self.author, self.license, &self.license_url)
    }
}

/// What to search for.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExtQuery {
    pub text: String,
    /// Only these licences (empty = any the policy may allow).
    pub licenses: Vec<ExtLicense>,
    pub max_triangles: Option<u64>,
    pub animated: Option<bool>,
    pub limit: u32,
    /// Next-page cursor from a previous [`ExtPage`].
    pub cursor: Option<String>,
}

impl ExtQuery {
    pub fn limit(&self) -> u32 {
        if self.limit == 0 {
            24
        } else {
            self.limit.clamp(1, 24)
        }
    }

    /// Client-side filtering for what the source cannot filter itself.
    pub fn accepts(&self, m: &ExtModel) -> bool {
        (self.licenses.is_empty() || self.licenses.contains(&m.license))
            && self.max_triangles.is_none_or(|max| m.triangles.is_none_or(|t| t <= max))
            && self.animated.is_none_or(|a| a == m.animated)
            && m.downloadable
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtPage {
    pub models: Vec<ExtModel>,
    pub next_cursor: Option<String>,
    pub total: Option<u64>,
}

/// Licence sidecar written next to imported files (`<stem>.license.json`), in the same shape as
/// `asset_library_fetch` writes, so the licence audit and credits read it unchanged.
pub fn license_sidecar(m: &ExtModel, files: &[String], idea: &str, date: &str, override_reason: Option<&str>) -> serde_json::Value {
    serde_json::json!({
        "credit": {
            "name": m.name,
            "source": match m.source { ExtSource::Sketchfab => "sketchfab", ExtSource::Polypizza => "polypizza", ExtSource::Fab => "fab" },
            "sourceId": m.id,
            "url": m.page_url,
            "authors": if m.author.is_empty() { vec![] } else { vec![m.author.clone()] },
            "license": m.license.spdx(),
            "licenseUrl": if m.license_url.is_empty() { m.license.default_url().to_string() } else { m.license_url.clone() },
        },
        "attribution": m.attribution(),
        "licenseLabel": m.license_label,
        "authorUrl": m.author_url,
        "idea": idea,
        "fetched": date,
        "files": files,
        "licenseOverride": override_reason,
    })
}

/// Size cap for one model archive (bytes).
pub const MAX_ARCHIVE_BYTES: u64 = 400 << 20;
/// Size cap for the unpacked content of one archive.
pub const MAX_UNPACKED_BYTES: u64 = 1 << 30;

/// The archive kind from its first bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    Zip,
    Glb,
    Other,
}

pub fn sniff(bytes: &[u8]) -> ArchiveKind {
    if bytes.starts_with(b"PK\x03\x04") {
        ArchiveKind::Zip
    } else if bytes.starts_with(b"glTF") {
        ArchiveKind::Glb
    } else {
        ArchiveKind::Other
    }
}

/// Model files the import pipeline can post-process.
pub const MODEL_EXTS: &[&str] = &["glb", "gltf", "fbx", "obj", "blend"];

/// Unpack a downloaded model archive into `dest` (a fresh folder) keeping relative paths
/// (glTF references its `.bin` and textures relatively). Entries are sanitised: no absolute
/// paths, `..`, drive letters or symlinks; total size capped. Returns the main model file and
/// every written file.
pub fn unpack_model(bytes: &[u8], dest: &Path, fallback_name: &str) -> Result<(PathBuf, Vec<PathBuf>)> {
    std::fs::create_dir_all(dest)?;
    match sniff(bytes) {
        ArchiveKind::Glb => {
            let p = dest.join(format!("{fallback_name}.glb"));
            std::fs::write(&p, bytes)?;
            Ok((p.clone(), vec![p]))
        }
        ArchiveKind::Zip => {
            let mut z = zip::ZipArchive::new(std::io::Cursor::new(bytes)).context("the download is not a valid zip archive")?;
            let mut files = vec![];
            let mut renamed: Vec<(String, PathBuf)> = vec![];
            let mut total: u64 = 0;
            for i in 0..z.len() {
                let mut e = z.by_index(i)?;
                if e.is_dir() {
                    continue;
                }
                let raw_name = e.name()?.to_string();
                if e.is_symlink() {
                    bail!("archive contains a symlink ({raw_name}) — refusing");
                }
                let original = raw_name.replace('\\', "/");
                let Some(rel) = crate::library::sanitize_rel(&original) else {
                    bail!("unsafe path in archive: {original:?}");
                };
                let original = original.trim_start_matches("./").to_owned();
                if rel.to_string_lossy().replace('\\', "/") != original {
                    renamed.push((original, rel.clone()));
                }
                total += e.size();
                if total > MAX_UNPACKED_BYTES {
                    bail!("archive unpacks to more than {} MB", MAX_UNPACKED_BYTES >> 20);
                }
                let out = dest.join(&rel);
                if let Some(d) = out.parent() {
                    std::fs::create_dir_all(d)?;
                }
                let mut f = std::fs::File::create(&out)?;
                std::io::copy(&mut (&mut e).take(MAX_UNPACKED_BYTES), &mut f)?;
                files.push(out);
            }
            let main = pick_main(&files).context("no .glb / .gltf / .fbx / .obj model inside the archive")?;
            if !renamed.is_empty() && crate::library::ext_lower(&main) == "gltf" {
                fix_gltf_uris(&main, dest, &renamed)?;
            }
            Ok((main, files))
        }
        ArchiveKind::Other => bail!("the download is neither a zip archive nor a .glb file"),
    }
}

use std::io::Read;

/// Stage a local file (a downloaded Fab model): a zip or `.glb` is unpacked like a download; a
/// plain `.gltf`/`.fbx`/`.obj`/`.blend` is copied in under a sanitised name.
pub fn stage_local_file(src: &Path, dest: &Path, fallback_name: &str) -> Result<(PathBuf, Vec<PathBuf>)> {
    let len = std::fs::metadata(src)?.len();
    if len > MAX_ARCHIVE_BYTES {
        bail!("the file is {} MB, over the {} MB cap", len >> 20, MAX_ARCHIVE_BYTES >> 20);
    }
    let bytes = std::fs::read(src)?;
    if sniff(&bytes) != ArchiveKind::Other {
        return unpack_model(&bytes, dest, fallback_name);
    }
    let ext = crate::library::ext_lower(src);
    if !MODEL_EXTS.contains(&ext.as_str()) {
        bail!("`{}` is not a model file or a zip of one", src.display());
    }
    std::fs::create_dir_all(dest)?;
    let name = src.file_name().and_then(|n| n.to_str()).and_then(crate::library::sanitize_component).unwrap_or_else(|| format!("{fallback_name}.{ext}"));
    let out = dest.join(name);
    std::fs::write(&out, &bytes)?;
    Ok((out.clone(), vec![out]))
}

/// Percent-decode a glTF URI (`Material%201_baseColor.png` → `Material 1_baseColor.png`).
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Point a `.gltf`'s buffer / image URIs at the sanitised file names the unpacker wrote.
fn fix_gltf_uris(gltf: &Path, root: &Path, renamed: &[(String, PathBuf)]) -> Result<()> {
    let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(gltf)?).context("the .gltf is not valid JSON")?;
    let base = gltf.parent().unwrap_or(root).to_path_buf();
    let dir_rel = base.strip_prefix(root).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
    let mut changed = false;
    for key in ["buffers", "images"] {
        let Some(arr) = v.get_mut(key).and_then(|a| a.as_array_mut()) else { continue };
        for item in arr {
            let Some(uri) = item.get("uri").and_then(|u| u.as_str()).map(str::to_owned) else { continue };
            if uri.starts_with("data:") {
                continue;
            }
            let decoded = percent_decode(&uri);
            let full = if dir_rel.is_empty() { decoded.clone() } else { format!("{dir_rel}/{decoded}") };
            if let Some((_, new_rel)) = renamed.iter().find(|(o, _)| *o == full) {
                let new_abs = root.join(new_rel);
                let rel_to_gltf = new_abs.strip_prefix(&base).map(|p| p.to_path_buf()).unwrap_or_else(|_| new_rel.clone());
                item["uri"] = serde_json::Value::String(rel_to_gltf.to_string_lossy().replace('\\', "/"));
                changed = true;
            }
        }
    }
    if changed {
        std::fs::write(gltf, serde_json::to_vec_pretty(&v)?)?;
    }
    Ok(())
}

/// The model file to post-process: `.glb` > `.gltf` > `.fbx` > `.obj` > `.blend`, shallowest first.
pub fn pick_main(files: &[PathBuf]) -> Option<PathBuf> {
    let rank = |p: &PathBuf| MODEL_EXTS.iter().position(|e| crate::library::ext_lower(p) == *e);
    files.iter().filter(|p| rank(p).is_some()).min_by_key(|p| (rank(p).unwrap_or(99), p.components().count(), p.to_string_lossy().len())).cloned()
}

/// Folder-safe slug for a model name (`Old Bourbon Barrels!` → `Old_Bourbon_Barrels`).
pub fn slug(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let s = s.split('_').filter(|w| !w.is_empty()).collect::<Vec<_>>().join("_");
    let s: String = s.chars().take(48).collect();
    if s.is_empty() {
        "model".into()
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut buf);
            let o = zip::write::SimpleFileOptions::default();
            for (n, d) in entries {
                w.start_file(*n, o).unwrap();
                w.write_all(d).unwrap();
            }
            w.finish().unwrap();
        }
        buf.into_inner()
    }

    #[test]
    fn unpack_keeps_gltf_layout_and_picks_the_model() {
        let d = tempfile::tempdir().unwrap();
        let z = zip_of(&[("scene.gltf", b"{}"), ("scene.bin", b"\0\0"), ("textures/Barrel_baseColor.png", b"png"), ("license.txt", b"CC-BY")]);
        let (main, files) = unpack_model(&z, d.path(), "Barrel").unwrap();
        assert!(main.ends_with("scene.gltf"));
        assert_eq!(files.len(), 4);
        assert!(d.path().join("textures/Barrel_baseColor.png").is_file());
    }

    #[test]
    fn unpack_rewrites_gltf_uris_of_renamed_files() {
        let d = tempfile::tempdir().unwrap();
        let gltf = br#"{"buffers":[{"uri":"scene data.bin"}],"images":[{"uri":"textures/Material%201_baseColor.png"},{"uri":"data:image/png;base64,AAAA"}]}"#;
        let z = zip_of(&[("scene.gltf", gltf), ("scene data.bin", b"\0"), ("textures/Material 1_baseColor.png", b"png")]);
        let (main, _) = unpack_model(&z, d.path(), "m").unwrap();
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&main).unwrap()).unwrap();
        assert_eq!(v["buffers"][0]["uri"], "scene_data.bin");
        assert_eq!(v["images"][0]["uri"], "textures/Material_1_baseColor.png");
        assert!(v["images"][1]["uri"].as_str().unwrap().starts_with("data:"));
        assert!(d.path().join("textures/Material_1_baseColor.png").is_file() && d.path().join("scene_data.bin").is_file());
        assert_eq!(percent_decode("a%20b%zz"), "a b%zz");
    }

    #[test]
    fn unpack_refuses_zip_slip_and_junk() {
        let d = tempfile::tempdir().unwrap();
        assert!(unpack_model(&zip_of(&[("../evil.glb", b"x")]), d.path(), "m").is_err());
        assert!(unpack_model(&zip_of(&[("/abs/evil.glb", b"x")]), d.path(), "m").is_err());
        assert!(unpack_model(&zip_of(&[("readme.txt", b"x")]), d.path(), "m").is_err(), "no model inside");
        assert!(unpack_model(b"<html>nope</html>", d.path(), "m").is_err());
        let (main, _) = unpack_model(b"glTF\x02\0\0\0rest", d.path(), "Crate").unwrap();
        assert!(main.ends_with("Crate.glb"));
    }

    #[test]
    fn local_files_are_staged() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("Market Stall.fbx");
        std::fs::write(&f, b"Kaydara FBX Binary").unwrap();
        let (main, files) = stage_local_file(&f, &d.path().join("out"), "Stall").unwrap();
        assert!(main.ends_with("Market_Stall.fbx") && files.len() == 1);
        let z = d.path().join("pack.zip");
        std::fs::write(&z, zip_of(&[("Stall/Stall.glb", b"glTF")])).unwrap();
        let (main, _) = stage_local_file(&z, &d.path().join("out2"), "Stall").unwrap();
        assert!(main.ends_with("Stall/Stall.glb"));
        let pdf = d.path().join("readme.pdf");
        std::fs::write(&pdf, b"%PDF").unwrap();
        assert!(stage_local_file(&pdf, &d.path().join("out3"), "x").is_err());
    }

    #[test]
    fn main_file_preference_and_slugs() {
        let f = |s: &str| PathBuf::from(s);
        assert_eq!(pick_main(&[f("a/x.obj"), f("scene.gltf"), f("deep/m.glb")]).unwrap(), f("deep/m.glb"));
        assert_eq!(pick_main(&[f("source/x.fbx"), f("x.fbx")]).unwrap(), f("x.fbx"));
        assert_eq!(slug("Old Bourbon Barrels!"), "Old_Bourbon_Barrels");
        assert_eq!(slug("…"), "model");
    }

    #[test]
    fn query_filters_client_side() {
        let m = ExtModel {
            source: ExtSource::Sketchfab,
            id: "a".into(),
            name: "Barrel".into(),
            author: "x".into(),
            author_url: None,
            page_url: "https://sketchfab.com/3d-models/a".into(),
            license: ExtLicense::CcBy,
            license_label: "CC Attribution".into(),
            license_url: String::new(),
            thumbnail: None,
            triangles: Some(3000),
            vertices: None,
            formats: vec!["glb".into()],
            download_bytes: None,
            animated: false,
            downloadable: true,
            tags: vec![],
            direct_download: None,
        };
        let mut q = ExtQuery { licenses: vec![ExtLicense::Cc0], ..Default::default() };
        assert!(!q.accepts(&m));
        q.licenses = vec![ExtLicense::Cc0, ExtLicense::CcBy];
        q.max_triangles = Some(2000);
        assert!(!q.accepts(&m));
        q.max_triangles = Some(5000);
        assert!(q.accepts(&m));
        assert_eq!(ExtQuery::default().limit(), 24);
        let side = license_sidecar(&m, &["_Staging/i/models/raw/Barrel/scene.gltf".into()], "idea-1", "2026-12-12", None);
        assert_eq!(side["credit"]["license"], "CC-BY-4.0");
        assert_eq!(side["credit"]["source"], "sketchfab");
        assert!(side["attribution"].as_str().unwrap().contains("by x, licensed under CC Attribution"));
        assert!(ExtSource::Sketchfab.download_host_ok("sketchfab-prod-media.s3.amazonaws.com"));
        assert!(!ExtSource::Sketchfab.download_host_ok("evil.s3.amazonaws.com"));
        assert!(!ExtSource::Fab.download_host_ok("www.fab.com"));
    }
}
