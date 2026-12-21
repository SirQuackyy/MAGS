//! Packs the user already has on disk: folders of downloaded packs (Kenney,
//! Quaternius, itch.io bundles — loose files *and* `.zip`s), and the Unity
//! Asset Store download cache (`%APPDATA%\Unity\Asset Store-5.x`, `.unitypackage`).
//!
//! The index is a flat list of candidate files (zip entries included, read from
//! the central directory only) cached for 15 minutes. Fetching is restricted to
//! files inside the configured roots with a known asset extension, so an agent
//! cannot use it to read arbitrary files.

use super::{ext_lower, sanitize_component, score, tokens, AssetType, Credit, FetchResult, LibraryHit, Source, AUDIO_EXTS, IMAGE_EXTS};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const LOCAL_MODEL_EXTS: &[&str] = &["fbx", "obj", "glb", "gltf", "blend", "dae"];
const MAX_ENTRIES: usize = 300_000;
const MAX_DEPTH: usize = 10;
const SKIP_DIRS: &[&str] = &["node_modules", "library", "temp", "obj", ".git", "$recycle.bin", "appdata"];

pub fn kind_for_ext(ext: &str) -> Option<AssetType> {
    let e = ext.to_ascii_lowercase();
    Some(if LOCAL_MODEL_EXTS.contains(&e.as_str()) {
        AssetType::Model
    } else if e == "hdr" || e == "exr" {
        AssetType::Hdri
    } else if IMAGE_EXTS.contains(&e.as_str()) {
        AssetType::Texture
    } else if AUDIO_EXTS.contains(&e.as_str()) {
        AssetType::Audio
    } else if e == "unitypackage" {
        AssetType::Package
    } else {
        return None;
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LocalEntry {
    pub path: PathBuf,
    /// Entry name inside `path` when `path` is a `.zip`.
    pub zip_entry: Option<String>,
    pub kind: AssetType,
    pub size: u64,
}

impl LocalEntry {
    pub fn id(&self) -> String {
        match &self.zip_entry {
            Some(e) => format!("{}!{e}", self.path.display()),
            None => self.path.display().to_string(),
        }
    }
    fn display_name(&self) -> String {
        let n = self.zip_entry.as_deref().map(|e| e.rsplit('/').next().unwrap_or(e).to_owned());
        n.unwrap_or_else(|| self.path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct LocalIndex {
    pub built_at: u64,
    pub roots: Vec<PathBuf>,
    pub entries: Vec<LocalEntry>,
    pub truncated: bool,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn index_zip(path: &Path, out: &mut Vec<LocalEntry>) {
    let Ok(f) = std::fs::File::open(path) else { return };
    let Ok(mut z) = zip::ZipArchive::new(f) else { return };
    if z.len() > 50_000 {
        return;
    }
    for i in 0..z.len() {
        let Ok(e) = z.by_index_raw(i) else { continue };
        if e.is_dir() {
            continue;
        }
        let Ok(name) = e.name().map(|n| n.replace('\\', "/")) else { continue };
        if name.split('/').any(|c| c == ".." || c.starts_with("__MACOSX")) {
            continue;
        }
        if let Some(kind) = kind_for_ext(&ext_lower(Path::new(&name))) {
            if kind != AssetType::Package {
                out.push(LocalEntry { path: path.to_path_buf(), zip_entry: Some(name), kind, size: e.size() });
            }
        }
    }
}

/// Walk `roots` (missing ones are skipped).
pub fn build(roots: &[PathBuf]) -> LocalIndex {
    let mut entries = vec![];
    let mut truncated = false;
    'roots: for root in roots.iter().filter(|r| r.is_dir()) {
        let walker = walkdir::WalkDir::new(root).max_depth(MAX_DEPTH).follow_links(false).into_iter().filter_entry(|e| {
            let n = e.file_name().to_string_lossy().to_ascii_lowercase();
            e.depth() == 0 || !(n.starts_with('.') || (e.file_type().is_dir() && SKIP_DIRS.contains(&n.as_str())))
        });
        for e in walker.flatten() {
            if entries.len() >= MAX_ENTRIES {
                truncated = true;
                break 'roots;
            }
            if !e.file_type().is_file() {
                continue;
            }
            let p = e.path();
            let ext = ext_lower(p);
            if ext == "zip" {
                index_zip(p, &mut entries);
                continue;
            }
            if let Some(kind) = kind_for_ext(&ext) {
                entries.push(LocalEntry { path: p.to_path_buf(), zip_entry: None, kind, size: e.metadata().map(|m| m.len()).unwrap_or(0) });
            }
        }
    }
    LocalIndex { built_at: now(), roots: roots.to_vec(), entries, truncated }
}

/// Cached index (15 min) at `cache` keyed by the root list.
pub fn load_or_build(cache: Option<&Path>, roots: &[PathBuf]) -> LocalIndex {
    if let Some(c) = cache {
        if let Some(v) = super::http::read_cache(c, Duration::from_secs(15 * 60)) {
            if let Ok(idx) = serde_json::from_value::<LocalIndex>(v) {
                if idx.roots == roots {
                    return idx;
                }
            }
        }
    }
    let idx = build(roots);
    if let (Some(c), Ok(v)) = (cache, serde_json::to_value(&idx)) {
        super::http::write_cache(c, &v);
    }
    idx
}

/// `canonicalize` without Windows' `\\?\` verbatim prefix (8.3 short names like `RUNNER~1`
/// are expanded too), so configured folders and resolved files compare and print cleanly.
pub fn canon(p: &Path) -> PathBuf {
    match std::fs::canonicalize(p) {
        Ok(c) => {
            let s = c.to_string_lossy();
            match s.strip_prefix(r"\\?\") {
                Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
                _ => c,
            }
        }
        Err(_) => p.to_path_buf(),
    }
}

fn root_of<'a>(roots: &'a [PathBuf], p: &Path) -> Option<&'a PathBuf> {
    roots.iter().find(|r| p.starts_with(r)).or_else(|| {
        let cp = canon(p);
        roots.iter().find(|r| cp.starts_with(canon(r)))
    })
}

/// Look for a licence file next to `p` or in its parents up to the root.
pub fn detect_license(roots: &[PathBuf], p: &Path) -> (String, Option<PathBuf>) {
    let root = root_of(roots, p);
    if p.components().any(|c| c.as_os_str().to_string_lossy().starts_with("Asset Store-")) {
        return ("Unity Asset Store EULA (Standard Unity Asset Store EULA — usable in your games, not redistributable as source assets)".into(), None);
    }
    let mut dir = p.parent();
    while let Some(d) = dir {
        if let Ok(rd) = std::fs::read_dir(d) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_ascii_lowercase();
                if (n.starts_with("license") || n.starts_with("licence") || n == "readme.txt") && e.path().is_file() {
                    let mut text = String::new();
                    if let Ok(f) = std::fs::File::open(e.path()) {
                        let _ = f.take(64 * 1024).read_to_string(&mut text);
                    }
                    let t = text.to_ascii_lowercase();
                    let lic = if t.contains("cc0") || t.contains("creative commons zero") || t.contains("publicdomain/zero") {
                        "CC0 1.0"
                    } else if t.contains("cc-by") || t.contains("creative commons attribution") {
                        "CC BY (attribution required — see licence file)"
                    } else {
                        "see licence file"
                    };
                    return (lic.into(), Some(e.path()));
                }
            }
        }
        if root.is_none() || root.is_some_and(|r| d == r.as_path() || canon(d) == canon(r)) {
            break;
        }
        dir = d.parent();
    }
    ("unknown — check the pack's licence before shipping".into(), None)
}

pub fn search(idx: &LocalIndex, query: &str, t: AssetType, limit: usize) -> Vec<LibraryHit> {
    let q = tokens(query);
    let mut hits: Vec<(f32, &LocalEntry)> = idx
        .entries
        .iter()
        .filter(|e| t.matches(e.kind))
        .filter_map(|e| {
            let rel = root_of(&idx.roots, &e.path).and_then(|r| e.path.strip_prefix(r).ok()).unwrap_or(&e.path);
            let mut dirs = rel.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
            let stem = match &e.zip_entry {
                Some(z) => {
                    dirs.push(' ');
                    dirs.push_str(&rel.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default());
                    let (d, f) = z.rsplit_once('/').unwrap_or(("", z));
                    dirs.push(' ');
                    dirs.push_str(d);
                    Path::new(f).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
                }
                None => rel.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
            };
            let st = tokens(&stem);
            let dt = tokens(&dirs);
            let s = score(&q, &[(&st, 3.0), (&dt, 1.0)]);
            (s > 0.0).then_some((s, e))
        })
        .collect();
    hits.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.id().cmp(&b.1.id())));
    hits.truncate(limit);
    hits.into_iter()
        .map(|(s, e)| {
            let (license, _) = detect_license(&idx.roots, &e.path);
            LibraryHit {
                source: Source::Local,
                id: e.id(),
                name: e.display_name(),
                asset_type: e.kind,
                tags: vec![],
                authors: vec![],
                license,
                url: e.path.display().to_string(),
                thumbnail: None,
                score: s,
                details: json!({ "sizeBytes": e.size, "zipEntry": e.zip_entry, "container": e.path }),
            }
        })
        .collect()
}

/// Validate a local id: inside a root, known extension, and (for zips) an existing entry.
pub fn resolve(roots: &[PathBuf], id: &str) -> Result<(PathBuf, Option<String>, AssetType)> {
    let (file, entry) = match id.split_once('!') {
        Some((f, e)) if f.to_ascii_lowercase().ends_with(".zip") => (f, Some(e.to_owned())),
        _ => (id, None),
    };
    let p = PathBuf::from(file);
    anyhow::ensure!(p.exists(), "`{file}` does not exist");
    let canon = self::canon(&p);
    let canon_roots: Vec<PathBuf> = roots.iter().filter(|r| r.exists()).map(|r| self::canon(r)).collect();
    if !canon_roots.iter().any(|r| canon.starts_with(r)) {
        bail!("`{file}` is outside the configured asset_library folders");
    }
    if !canon.is_file() {
        bail!("`{file}` is not a file");
    }
    let kind = match &entry {
        Some(e) => {
            if e.split('/').any(|c| c == "..") {
                bail!("invalid zip entry");
            }
            kind_for_ext(&ext_lower(Path::new(e))).filter(|k| *k != AssetType::Package).context("unsupported file type inside the zip")?
        }
        None => kind_for_ext(&ext_lower(&canon)).context("not an asset file type (model, texture, HDRI, audio or .unitypackage)")?,
    };
    Ok((canon, entry, kind))
}

/// Read one texture from the configured library without unpacking or copying it to a project.
pub fn texture_preview_bytes(roots: &[PathBuf], id: &str, cap: u64) -> Result<Vec<u8>> {
    let (path, member, kind) = resolve(roots, id)?;
    anyhow::ensure!(kind == AssetType::Texture, "Not a texture");
    let file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    match member {
        Some(member) => {
            let mut archive = zip::ZipArchive::new(file)?;
            let entry = archive.by_name(&member)?;
            anyhow::ensure!(!entry.is_dir() && entry.size() <= cap, "Texture exceeds the preview byte limit");
            entry.take(cap + 1).read_to_end(&mut bytes)?;
        }
        None => {
            anyhow::ensure!(file.metadata()?.len() <= cap, "Texture exceeds the preview byte limit");
            file.take(cap + 1).read_to_end(&mut bytes)?;
        }
    }
    anyhow::ensure!(bytes.len() as u64 <= cap, "Texture exceeds the preview byte limit");
    Ok(bytes)
}

fn same_stem_siblings(p: &Path) -> Vec<PathBuf> {
    let Some(stem) = p.file_stem().and_then(|s| s.to_str()) else { return vec![] };
    let Some(dir) = p.parent() else { return vec![] };
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|q| q != p && q.is_file())
        .filter(|q| {
            let n = q.file_name().and_then(|n| n.to_str()).unwrap_or("");
            (n.starts_with(&format!("{stem}.")) || n.starts_with(&format!("{stem}_"))) && kind_for_ext(&ext_lower(q)).is_some()
        })
        .take(16)
        .collect();
    out.sort();
    out
}

/// Textures that probably belong to a model: same folder, or a `Textures`/`textures` folder next to it or one level up.
fn texture_candidates(p: &Path) -> Vec<String> {
    let mut dirs = vec![];
    if let Some(d) = p.parent() {
        dirs.push(d.to_path_buf());
        for n in ["Textures", "textures", "Texture", "texture"] {
            dirs.push(d.join(n));
            if let Some(up) = d.parent() {
                dirs.push(up.join(n));
            }
        }
    }
    let mut out = vec![];
    for d in dirs {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let q = e.path();
            if q.is_file() && kind_for_ext(&ext_lower(&q)) == Some(AssetType::Texture) {
                out.push(q.display().to_string());
            }
            if out.len() >= 20 {
                return out;
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Copy a local asset (or zip entry) into `dest_dir`, with same-stem sidecars.
pub fn fetch(roots: &[PathBuf], id: &str, dest_dir: &Path, max_bytes: u64) -> Result<FetchResult> {
    let (file, entry, kind) = resolve(roots, id)?;
    std::fs::create_dir_all(dest_dir)?;
    let (license, license_file) = detect_license(roots, &file);
    let mut files = vec![];
    let mut bytes = 0u64;
    let mut notes = vec![];
    match &entry {
        Some(e) => {
            let f = std::fs::File::open(&file)?;
            let mut z = zip::ZipArchive::new(f)?;
            let mut ze = z.by_name(e).with_context(|| format!("`{e}` not found in {}", file.display()))?;
            if ze.size() > max_bytes {
                bail!("zip entry is larger than the download cap");
            }
            let base = e.rsplit('/').next().unwrap_or(e);
            let name = sanitize_component(base).context("bad entry name")?;
            let dest = dest_dir.join(&name);
            let mut w = std::fs::File::create(&dest)?;
            bytes += std::io::copy(&mut (&mut ze).take(max_bytes), &mut w)?;
            files.push(dest);
            notes.push(format!("Extracted `{e}` from {}.", file.display()));
        }
        None => {
            let meta = std::fs::metadata(&file)?;
            if meta.len() > max_bytes {
                bail!("`{}` is {} MB, over the {} MB cap", file.display(), meta.len() >> 20, max_bytes >> 20);
            }
            let mut srcs = vec![file.clone()];
            if kind == AssetType::Model {
                srcs.extend(same_stem_siblings(&file));
            }
            for s in srcs {
                let name = sanitize_component(&s.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).context("bad file name")?;
                let dest = dest_dir.join(name);
                bytes += std::fs::copy(&s, &dest)?;
                files.push(dest);
            }
            if kind == AssetType::Model {
                let tex = texture_candidates(&file);
                if !tex.is_empty() {
                    notes.push(format!("Texture candidates for this model (fetch the ones it uses with source:\"local\"): {}", tex.join(" | ")));
                }
            }
            if kind == AssetType::Package {
                notes.push(".unitypackage staged — it cannot go through submit_for_review. Ask the Unity Systems agent to import it with the bridge's import_unitypackage command (or import it from the Studio window in Unity).".into());
            }
        }
    }
    if let Some(l) = &license_file {
        notes.push(format!("Licence file: {}", l.display()));
    }
    let name = files[0].file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(FetchResult {
        main: files[0].clone(),
        files,
        bytes,
        asset_type: kind,
        credit: Credit { name, source: Source::Local, source_id: id.to_owned(), url: file.display().to_string(), authors: vec![], license, license_url: None },
        notes,
    })
}

/// Default library folders: Unity Asset Store cache, `~/GameAssets`, `~/Downloads`.
pub fn default_folders() -> Vec<PathBuf> {
    let mut out = vec![];
    if cfg!(windows) {
        if let Some(a) = std::env::var_os("APPDATA") {
            out.push(PathBuf::from(a).join("Unity").join("Asset Store-5.x"));
        }
    } else if cfg!(target_os = "macos") {
        if let Some(h) = std::env::var_os("HOME") {
            out.push(PathBuf::from(h).join("Library/Unity/Asset Store-5.x"));
        }
    } else if let Some(h) = std::env::var_os("HOME") {
        out.push(PathBuf::from(h).join(".local/share/unity3d/Asset Store-5.x"));
    }
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(PathBuf::from);
    if let Some(h) = home {
        out.push(h.join("GameAssets"));
        out.push(h.join("Downloads"));
    }
    out
}

#[cfg(test)]
mod tests {

    /// Windows: the configured folder (`C:\\Users\\RUNNER~1\\…`) and the canonical file path
    /// (`\\?\\C:\\Users\\runneradmin\\…`) differ; reproduced here with a symlinked root.
    #[cfg(unix)]
    #[test]
    fn licence_found_when_root_and_file_paths_differ_in_form() {
        let t = tempfile::tempdir().unwrap();
        let real = t.path().join("real");
        std::fs::create_dir_all(real.join("kenney_kit/Models")).unwrap();
        std::fs::write(real.join("kenney_kit/Models/barrel.fbx"), b"fbx").unwrap();
        std::fs::write(real.join("kenney_kit/License.txt"), "Creative Commons Zero, CC0").unwrap();
        let link = t.path().join("packs");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let roots = vec![link.clone()];
        let (path, _, _) = resolve(&roots, link.join("kenney_kit/Models/barrel.fbx").to_str().unwrap()).unwrap();
        assert!(path.starts_with(canon(&real)), "resolved to the canonical file");
        let (lic, file) = detect_license(&roots, &path);
        assert_eq!(lic, "CC0 1.0");
        assert!(file.unwrap().ends_with("License.txt"));
    }

    use super::*;
    use std::io::Write;

    fn pack() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let k = dir.path().join("kenney_survival-kit");
        std::fs::create_dir_all(k.join("Models/FBX format")).unwrap();
        std::fs::create_dir_all(k.join("Models/Textures")).unwrap();
        std::fs::write(k.join("Models/FBX format/barrel.fbx"), b"fbx").unwrap();
        std::fs::write(k.join("Models/FBX format/campfire-pit.fbx"), b"fbx").unwrap();
        std::fs::write(k.join("Models/Textures/colormap.png"), b"png").unwrap();
        std::fs::write(k.join("License.txt"), "Creative Commons Zero, CC0\nhttp://creativecommons.org/publicdomain/zero/1.0/").unwrap();
        std::fs::write(k.join("notes.txt"), "ignore me").unwrap();
        std::fs::create_dir_all(dir.path().join(".git")).unwrap();
        std::fs::write(dir.path().join(".git/x.png"), b"no").unwrap();
        // a zipped audio pack
        let zp = dir.path().join("kenney_interface-sounds.zip");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&zp).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        for n in ["Audio/click_001.ogg", "Audio/confirmation_002.ogg", "License.txt", "../evil.ogg"] {
            z.start_file(n, o).unwrap();
            z.write_all(b"data").unwrap();
        }
        z.finish().unwrap();
        dir
    }

    #[test]
    fn indexes_folders_and_zips() {
        let d = pack();
        let idx = build(&[d.path().to_path_buf(), d.path().join("missing")]);
        let kinds: Vec<(String, AssetType)> = idx.entries.iter().map(|e| (e.display_name(), e.kind)).collect();
        assert!(kinds.contains(&("barrel.fbx".into(), AssetType::Model)));
        assert!(kinds.contains(&("colormap.png".into(), AssetType::Texture)));
        assert!(kinds.contains(&("click_001.ogg".into(), AssetType::Audio)));
        assert!(!kinds.iter().any(|(n, _)| n == "x.png" || n == "evil.ogg" || n == "notes.txt"));
        let hits = search(&idx, "barrel", AssetType::Model, 5);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].license, "CC0 1.0");
        let clicks = search(&idx, "click", AssetType::Audio, 5);
        assert_eq!(clicks[0].name, "click_001.ogg");
        assert!(clicks[0].id.contains(".zip!Audio/click_001.ogg"));
        // folder tokens count too ("survival kit" lives in the directory name)
        assert_eq!(search(&idx, "survival campfire", AssetType::Any, 5)[0].name, "campfire-pit.fbx");
    }

    #[test]
    fn texture_preview_reads_bounded_loose_and_zip_bytes_without_extracting() {
        let root = tempfile::tempdir().unwrap();
        let loose = root.path().join("grass.png");
        std::fs::write(&loose, b"png").unwrap();
        let zip = root.path().join("pack.zip");
        let mut writer = zip::ZipWriter::new(std::fs::File::create(&zip).unwrap());
        writer.start_file("floor/grass.png", zip::write::SimpleFileOptions::default()).unwrap();
        writer.write_all(b"zip").unwrap();
        writer.finish().unwrap();
        let roots = [root.path().to_path_buf()];
        let member = format!("{}!floor/grass.png", zip.display());
        assert_eq!(texture_preview_bytes(&roots, loose.to_str().unwrap(), 3).unwrap(), b"png");
        assert_eq!(texture_preview_bytes(&roots, &member, 3).unwrap(), b"zip");
        assert!(texture_preview_bytes(&roots, &member, 2).is_err());
        assert!(texture_preview_bytes(&[], &member, 3).is_err());
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 2);
    }

    #[test]
    fn fetch_is_confined_to_roots() {
        let d = pack();
        let roots = vec![d.path().to_path_buf()];
        let idx = build(&roots);
        let out = tempfile::tempdir().unwrap();
        let barrel = search(&idx, "barrel", AssetType::Model, 1).remove(0);
        let r = fetch(&roots, &barrel.id, out.path(), 1 << 20).unwrap();
        assert!(out.path().join("barrel.fbx").is_file());
        assert!(r.notes.iter().any(|n| n.contains("colormap.png")), "{:?}", r.notes);
        let click = search(&idx, "click", AssetType::Audio, 1).remove(0);
        let r = fetch(&roots, &click.id, out.path(), 1 << 20).unwrap();
        assert_eq!(std::fs::read(&r.main).unwrap(), b"data");
        // outside the roots / not an asset / traversal inside a zip
        let other = tempfile::tempdir().unwrap();
        std::fs::write(other.path().join("secret.png"), b"s").unwrap();
        assert!(fetch(&roots, &other.path().join("secret.png").display().to_string(), out.path(), 1 << 20).is_err());
        assert!(fetch(&roots, &d.path().join("kenney_survival-kit/notes.txt").display().to_string(), out.path(), 1 << 20).is_err());
        let zp = d.path().join("kenney_interface-sounds.zip").display().to_string();
        assert!(fetch(&roots, &format!("{zp}!../evil.ogg"), out.path(), 1 << 20).is_err());
        assert!(fetch(&roots, &format!("{zp}!License.txt"), out.path(), 1 << 20).is_err());
        // cache round trip
        let cache = out.path().join("idx.json");
        let a = load_or_build(Some(&cache), &roots);
        let b = load_or_build(Some(&cache), &roots);
        assert_eq!(a.entries, b.entries);
    }
}
