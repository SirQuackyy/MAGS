//! Unity project hygiene shared by every worktree:
//! * deterministic `.meta` GUIDs (same path ⇒ same GUID on every branch, so
//!   parallel worktrees never mint conflicting asset IDs),
//! * import-preset selection for accepted assets,
//! * seeding a worktree's `Library/` from the main project,
//! * launching the Unity Editor GUI on a project.

use crate::blueprint::AssetKind;
use anyhow::{Context, Result};
use sha2::Digest;
use std::path::{Path, PathBuf};

/// 32-hex GUID derived from the project-relative path.
pub fn deterministic_guid(rel: &str) -> String {
    let digest = sha2::Sha256::digest(format!("gamedev-studio:{}", rel.replace('\\', "/")).as_bytes());
    digest.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn meta_for_file(guid: &str) -> String {
    format!("fileFormatVersion: 2\nguid: {guid}\n")
}

pub(crate) fn is_generated_file_meta(rel: &str, bytes: &[u8]) -> bool {
    let expected = meta_for_file(&deterministic_guid(rel));
    bytes == expected.as_bytes()
        || (bytes.len() == expected.len() + 2 && bytes == expected.replace('\n', "\r\n").as_bytes())
}

pub(crate) fn meta_for_folder(guid: &str) -> String {
    format!(
        "fileFormatVersion: 2\nguid: {guid}\nfolderAsset: yes\nDefaultImporter:\n  externalObjects: {{}}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n"
    )
}

/// A task must never assign an ID to a script already present in its input.
/// Include assets committed by the worker during the turn as well as new files
/// still waiting to be captured. Do not backfill missing metadata on old folders.
pub(crate) fn ensure_added_metas(worktree: &Path, base: &str) -> Result<Vec<String>> {
    let repo = git2::Repository::open(worktree)?;
    let tree = repo.revparse_single(base)?.peel_to_tree()?;
    let mut paths = std::collections::BTreeSet::new();
    let added = crate::worktree::git(worktree, &[
        "diff", "--name-only", "-z", "--no-renames", "--diff-filter=A", base, "--", "Assets",
    ])?;
    let others = crate::worktree::git(worktree, &[
        "ls-files", "--others", "--exclude-standard", "-z", "--", "Assets",
    ])?;
    for name in added.split_terminator('\0').chain(others.split_terminator('\0')) {
        let path = Path::new(name);
        if path.extension().is_some_and(|e| e == "meta") || name.contains(char::REPLACEMENT_CHARACTER)
            || !path.starts_with("Assets") || path.components().any(|c| {
                let part = c.as_os_str().to_string_lossy();
                part.starts_with('.') || part.ends_with('~')
            })
        {
            continue;
        }
        let absolute = worktree.join(path);
        if !absolute.is_file() || absolute.is_symlink() {
            continue;
        }
        for part in path.ancestors().take_while(|p| *p != Path::new("Assets")) {
            match tree.get_path(part) {
                Ok(_) => break,
                Err(e) if e.code() == git2::ErrorCode::NotFound => (),
                Err(e) => return Err(e.into()),
            }
            paths.insert(part.to_path_buf());
        }
    }
    write_missing_metas(worktree, paths)
}

/// Explicit whole-project initialization for callers outside task execution.
pub fn ensure_meta_files(worktree: &Path) -> Result<Vec<String>> {
    ensure_selected_meta_files(worktree, None)
}

/// Keep review imports scoped to the files being accepted and their ancestor folders.
pub(crate) fn ensure_selected_meta_files(worktree: &Path, files: Option<&[PathBuf]>) -> Result<Vec<String>> {
    let assets = worktree.join("Assets");
    if !assets.is_dir() {
        return Ok(Vec::new());
    }
    let mut paths = vec![];
    for entry in walkdir::WalkDir::new(&assets).min_depth(1).into_iter().filter_entry(|e| {
        let n = e.file_name().to_string_lossy();
        !(n.starts_with('.') || n.ends_with('~') || e.file_type().is_symlink())
            && files.is_none_or(|paths| paths.iter().any(|p| p.starts_with(e.path())))
    }) {
        let entry = entry?;
        if entry.path().extension().is_none_or(|x| x != "meta") {
            paths.push(entry.path().strip_prefix(worktree)?.to_path_buf());
        }
    }
    write_missing_metas(worktree, paths)
}

fn write_missing_metas(worktree: &Path, paths: impl IntoIterator<Item = PathBuf>) -> Result<Vec<String>> {
    use std::io::Write;
    let mut created = vec![];
    for path in paths {
        let p = worktree.join(&path);
        if path.ancestors().any(|part| worktree.join(part).is_symlink()) {
            continue;
        }
        let rel = path.to_string_lossy().replace('\\', "/");
        let sidecar = format!("{rel}.meta");
        let meta = worktree.join(&sidecar);
        let guid = deterministic_guid(&rel);
        let body = if p.is_dir() { meta_for_folder(&guid) } else { meta_for_file(&guid) };
        match std::fs::File::create_new(&meta) {
            Ok(mut f) => f.write_all(body.as_bytes())?,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
        created.push(sidecar);
    }
    Ok(created)
}

/// Import preset for an accepted asset (names match the bridge `import_settings` command).
pub fn import_preset(kind: AssetKind, dest_rel: &str, auto_report: &serde_json::Value) -> Option<(String, serde_json::Value)> {
    let lower = dest_rel.to_ascii_lowercase();
    let ext = lower.rsplit('.').next().unwrap_or_default();
    Some(match kind {
        // CC0 texture sets / HDRIs fetched from the asset library are staged as `model`.
        AssetKind::Model if matches!(ext, "hdr" | "exr") => ("texture-hdri".into(), serde_json::json!({})),
        AssetKind::Model if matches!(ext, "png" | "jpg" | "jpeg" | "tga" | "tif" | "tiff" | "psd") => {
            let stem = lower.rsplit('/').next().unwrap_or_default();
            if ["_normal", "_nrm", "_nor", "_n.", "normalgl", "normaldx", "_normal_gl", "_nor_gl"].iter().any(|k| stem.contains(k)) {
                ("texture-normal".into(), serde_json::json!({}))
            } else if ["rough", "metal", "_ao", "ambientocclusion", "_disp", "displacement", "height", "_mask", "_arm", "_orm", "specular", "gloss", "opacity"]
                .iter()
                .any(|k| stem.contains(k))
            {
                ("texture-mask".into(), serde_json::json!({}))
            } else {
                ("texture-albedo".into(), serde_json::json!({}))
            }
        }
        AssetKind::Model => {
            let humanoid = auto_report.pointer("/audit/humanoidGuess").and_then(|v| v.as_bool()).unwrap_or(false);
            let bones = auto_report.pointer("/audit/bones").and_then(|v| v.as_u64()).unwrap_or(0);
            if humanoid || bones > 0 {
                ("model-character".into(), serde_json::json!({ "humanoid": humanoid }))
            } else {
                ("model-prop".into(), serde_json::json!({}))
            }
        }
        AssetKind::Animation => ("model-animation".into(), serde_json::json!({})),
        AssetKind::Sprite => {
            if lower.contains("/pixelfx/") || lower.contains("/pixel/") || lower.contains("_pixel") {
                ("sprite-pixel".into(), serde_json::json!({}))
            } else if lower.contains("/ui/") || lower.contains("icon") {
                ("sprite-ui".into(), serde_json::json!({}))
            } else if lower.contains("_n.") || lower.contains("normal") {
                ("texture-normal".into(), serde_json::json!({}))
            } else {
                ("sprite-2d".into(), serde_json::json!({}))
            }
        }
        AssetKind::Ui => {
            if matches!(ext, "png" | "tga" | "jpg" | "jpeg" | "psd") {
                ("sprite-ui".into(), serde_json::json!({}))
            } else {
                return None; // .uxml / .uss need no importer preset
            }
        }
        // Effekseer imports its own textures/materials through EffekseerEffectAsset.
        AssetKind::Vfx => return None,
        AssetKind::Audio => {
            let dur = auto_report.pointer("/audio/durationS").and_then(|v| v.as_f64()).unwrap_or(0.0);
            if lower.contains("/music/") || lower.contains("/ambience/") || dur > 10.0 {
                ("audio-music".into(), serde_json::json!({}))
            } else if lower.contains("/ui/") {
                ("audio-ui".into(), serde_json::json!({}))
            } else {
                ("audio-sfx".into(), serde_json::json!({}))
            }
        }
    })
}

const LIBRARY_SKIP: &[&str] = &["PackageCache", "Bee", "Temp", "AgentBridge", "Il2cppBuildCache", "PlayerDataCache", "BuildPlayerData"];

fn dir_size(p: &Path) -> u64 {
    walkdir::WalkDir::new(p).into_iter().flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()
}

/// Materialize each artifact into a private staging directory. Never hardlink
/// Unity's mutable files. APFS can clone files and Linux can use FICLONE.
fn seed_file(src:&Path,dst:&Path)->std::io::Result<()>{
    #[cfg(target_os="macos")]
    {
        use std::{ffi::CString,os::unix::ffi::OsStrExt};
        let a=CString::new(src.as_os_str().as_bytes())?;
        let b=CString::new(dst.as_os_str().as_bytes())?;
        const CLONE_NOFOLLOW:u32=1; // Darwin sys/clonefile.h
        // SAFETY: both nul-terminated paths live through this synchronous call.
        if unsafe{libc::clonefile(a.as_ptr(),b.as_ptr(),CLONE_NOFOLLOW)}==0{return Ok(())}
    }
    #[cfg(target_os="linux")]
    {
        use std::os::fd::AsRawFd;
        let input=std::fs::File::open(src)?;
        let mut output=std::fs::File::create_new(dst)?;
        // SAFETY: both descriptors stay open, FICLONE takes an integer source fd.
        if unsafe{libc::ioctl(output.as_raw_fd(),libc::FICLONE as _,input.as_raw_fd())}!=0{
            std::io::copy(&mut &input,&mut output)?;
        }
        output.set_permissions(input.metadata()?.permissions())?;
    }
    #[cfg(not(target_os="linux"))]
    std::fs::copy(src,dst)?;
    Ok(())
}

/// Copy `<main>/Library` into `<worktree>/Library` (skipping caches that are
/// shared or rebuilt) when the worktree has none and it is under `max_gb`.
pub fn seed_library(main_root: &Path, worktree: &Path, max_gb: f64) -> Result<Option<u64>> {
    let src = main_root.join("Library");
    let dst = worktree.join("Library");
    if !max_gb.is_finite() || max_gb <= 0.0 || !src.is_dir() || src.is_symlink() || dst.exists() || dst.is_symlink() {
        return Ok(None);
    }
    let size: u64 = std::fs::read_dir(&src)?
        .flatten()
        .filter(|e| !LIBRARY_SKIP.iter().any(|s| e.file_name() == *s))
        .map(|e| if e.path().is_dir() { dir_size(&e.path()) } else { e.metadata().map(|m| m.len()).unwrap_or(0) })
        .sum();
    if size as f64 > max_gb * 1024.0 * 1024.0 * 1024.0 {
        return Ok(None);
    }
    // Publish only a complete warm seed. A failed copy never leaves a seemingly
    // usable ArtifactDB, and an existing Library is always owned by its Editor.
    let stage=tempfile::Builder::new().prefix(".mags-seed-").tempdir_in(worktree)?;
    for e in walkdir::WalkDir::new(&src).min_depth(1).into_iter().filter_entry(|e| {
        e.depth() != 1 || !LIBRARY_SKIP.iter().any(|s| e.file_name() == *s)
    }) {
        let e = e?;
        let rel = e.path().strip_prefix(&src).unwrap();
        let target = stage.path().join(rel);
        if e.file_type().is_dir() {
            std::fs::create_dir_all(&target)?;
        } else if e.file_type().is_file() {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            seed_file(e.path(), &target).with_context(|| format!("copy {}", e.path().display()))?;
        }
    }
    if dst.exists() || dst.is_symlink() {return Ok(None)}
    std::fs::rename(stage.path(),&dst)?;
    Ok(Some(size))
}

/// Open the Unity Editor GUI on `project` (the console is hidden; the Editor window shows).
pub fn launch_editor(unity_exe: &Path, project: &Path) -> Result<()> {
    studio_proc::std_command(unity_exe)
        .arg("-projectPath")
        .arg(project)
        .spawn()
        .with_context(|| format!("launching {}", unity_exe.display()))?;
    Ok(())
}

/// Launch a built player (no console window). macOS players are `.app` bundles → `open`.
pub fn launch_player(exe: &Path) -> Result<()> {
    if exe.extension().is_some_and(|e| e == "app") {
        studio_proc::std_command("/usr/bin/open").arg(exe).spawn().with_context(|| format!("opening {}", exe.display()))?;
        return Ok(());
    }
    studio_proc::std_command(exe)
        .current_dir(exe.parent().unwrap_or(Path::new(".")))
        .spawn()
        .with_context(|| format!("launching {}", exe.display()))?;
    Ok(())
}

/// The standalone target matching this machine: `("windows64", "<name>.exe")` on Windows,
/// `("macos", "<name>.app")` on macOS (Linux builds for Windows, which needs that module).
pub fn host_build_target(name: &str) -> (&'static str, String) {
    if cfg!(target_os = "macos") {
        ("macos", format!("{name}.app"))
    } else {
        ("windows64", format!("{name}.exe"))
    }
}

/// Bundled `com.studio.agentbridge` version (from the embedded package.json).
pub fn bundled_bridge_version() -> Option<String> {
    let bytes = studio_templates::bundled_file("Packages/com.studio.agentbridge/package.json")?;
    let v: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    v.get("version").and_then(|x| x.as_str()).map(str::to_owned)
}

/// Installed package version in a project.
pub fn installed_bridge_version(project: &Path) -> Option<String> {
    let s = std::fs::read_to_string(project.join("Packages/com.studio.agentbridge/package.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&s).ok()?;
    v.get("version").and_then(|x| x.as_str()).map(str::to_owned)
}

/// Overwrite `Packages/com.studio.agentbridge/**` with the bundled copy (nothing else).
pub fn update_bridge_package(project: &Path) -> Result<usize> {
    let mut n = 0;
    for (rel, bytes) in studio_templates::bundled_files() {
        if let Some(_tail) = rel.strip_prefix("Packages/com.studio.agentbridge/") {
            let dst = project.join(rel);
            if let Some(d) = dst.parent() {
                std::fs::create_dir_all(d)?;
            }
            std::fs::write(&dst, bytes)?;
            n += 1;
        }
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_update_installs_generated_model_texture_defaults() -> Result<()> {
        let project = tempfile::tempdir()?;
        let bridge = project.path().join("Packages/com.studio.agentbridge");
        let original = project.path().join("Assets/Original.png");
        std::fs::create_dir_all(&bridge)?;
        std::fs::create_dir_all(original.parent().unwrap())?;
        std::fs::write(bridge.join("package.json"), br#"{"version":"0.0.0"}"#)?;
        std::fs::write(&original, b"artist texture")?;

        assert!(update_bridge_package(project.path())? > 0);
        let bundled = bundled_bridge_version().context("missing bundled package version")?;
        assert_eq!(installed_bridge_version(project.path()).as_deref(), Some(bundled.as_str()));
        let runtime = std::fs::read_to_string(bridge.join("Editor/Core/Bridge.cs"))?;
        assert!(runtime.contains(&format!(r#"public const string Version = "{bundled}";"#)));
        assert!(bridge.join("Editor/Core/GeneratedModelTextureDefaults.cs").is_file());
        assert_eq!(std::fs::read(original)?, b"artist texture");
        Ok(())
    }

    #[test]
    fn deterministic_metas_match_across_worktrees() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        for d in [a.path(), b.path()] {
            std::fs::create_dir_all(d.join("Assets/_Project/Art/Models/idea-1")).unwrap();
            std::fs::write(d.join("Assets/_Project/Art/Models/idea-1/crate.fbx"), b"x").unwrap();
        }
        let ca = ensure_meta_files(a.path()).unwrap();
        ensure_meta_files(b.path()).unwrap();
        assert!(ca.contains(&"Assets/_Project/Art/Models/idea-1/crate.fbx.meta".to_string()));
        assert!(ca.contains(&"Assets/_Project.meta".to_string()));
        let ma = std::fs::read_to_string(a.path().join("Assets/_Project/Art/Models/idea-1/crate.fbx.meta")).unwrap();
        let mb = std::fs::read_to_string(b.path().join("Assets/_Project/Art/Models/idea-1/crate.fbx.meta")).unwrap();
        assert_eq!(ma, mb);
        assert!(std::fs::read_to_string(a.path().join("Assets/_Project.meta")).unwrap().contains("folderAsset: yes"));
        assert!(ensure_meta_files(a.path()).unwrap().is_empty(), "idempotent");
        assert_eq!(deterministic_guid("Assets/x.png").len(), 32);
    }

    #[test]
    fn turn_only_assigns_ids_to_added_assets() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let git = |args: &[&str]| crate::worktree::git(root, args);
        git(&["init", "-q"])?;
        git(&["config", "user.email", "test@example.invalid"])?;
        git(&["config", "user.name", "Test"])?;
        std::fs::create_dir_all(root.join("Assets/Existing"))?;
        std::fs::write(root.join("Assets/Existing/Old.cs"), "old")?;
        std::fs::write(root.join(".gitignore"), "*.ignore")?;
        git(&["add", "."])?;
        git(&["commit", "-qm", "baseline"])?;
        let base = git(&["rev-parse", "HEAD"])?;
        std::fs::create_dir_all(root.join("Assets/Existing/New"))?;
        std::fs::write(root.join("Assets/Existing/New/Added.cs"), "new")?;
        git(&["add", "."])?;
        git(&["commit", "-qm", "worker commit"])?;
        for name in ["Old.cs", "New/Other.cs", "Skip.ignore", "Saved.cs", "Saved.cs.meta"] {
            std::fs::write(root.join("Assets/Existing").join(name), "saved")?;
        }
        let created = ensure_added_metas(root, base.trim())?;
        assert_eq!(created, ["Assets/Existing/New.meta", "Assets/Existing/New/Added.cs.meta", "Assets/Existing/New/Other.cs.meta"]);
        assert_eq!(std::fs::read_to_string(root.join("Assets/Existing/Saved.cs.meta"))?, "saved");
        assert!(ensure_added_metas(root, base.trim())?.is_empty());
        Ok(())
    }

    #[test]
    fn presets() {
        let rep = serde_json::json!({"audit": {"humanoidGuess": true, "bones": 52}});
        assert_eq!(import_preset(AssetKind::Model, "Assets/_Project/Art/Models/i/hero.fbx", &rep).unwrap().0, "model-character");
        assert_eq!(import_preset(AssetKind::Model, "Assets/a.fbx", &serde_json::json!({})).unwrap().0, "model-prop");
        assert_eq!(import_preset(AssetKind::Audio, "Assets/_Project/Audio/i/music/theme.ogg", &serde_json::json!({})).unwrap().0, "audio-music");
        assert_eq!(import_preset(AssetKind::Sprite, "Assets/_Project/Art/Sprites/i/ui/btn.png", &serde_json::json!({})).unwrap().0, "sprite-ui");
        assert!(import_preset(AssetKind::Ui, "Assets/_Project/UI/i/hud.uxml", &serde_json::json!({})).is_none());
        // CC0 library texture sets / HDRIs staged as `model`
        let m = |p: &str| import_preset(AssetKind::Model, p, &serde_json::json!({})).unwrap().0;
        assert_eq!(m("Assets/_Project/Art/Models/i/Rock051.png"), "texture-albedo");
        assert_eq!(m("Assets/_Project/Art/Models/i/Rock051_NormalGL.png"), "texture-normal");
        assert_eq!(m("Assets/_Project/Art/Models/i/Rock051_Roughness.jpg"), "texture-mask");
        assert_eq!(m("Assets/_Project/Art/Models/i/Rock051_AmbientOcclusion.png"), "texture-mask");
        assert_eq!(m("Assets/_Project/Art/Models/i/kloppenheim_06_2k.hdr"), "texture-hdri");
        assert_eq!(m("Assets/_Project/Art/Models/i/crate.glb"), "model-prop");
        assert_eq!(import_preset(AssetKind::Sprite, "Assets/_Project/Art/Sprites/i/pixelfx/frost-nova.png", &serde_json::json!({})).unwrap().0, "sprite-pixel");
    }

    #[test]
    fn seeds_library_without_caches() {
        let main = tempfile::tempdir().unwrap();
        let wt = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(main.path().join("Library/Artifacts/aa")).unwrap();
        std::fs::write(main.path().join("Library/Artifacts/aa/x"), b"123").unwrap();
        std::fs::write(main.path().join("Library/ArtifactDB"), b"db").unwrap();
        std::fs::create_dir_all(main.path().join("Library/PackageCache/p")).unwrap();
        std::fs::create_dir_all(main.path().join("Library/Bee/x")).unwrap();
        assert!(seed_library(main.path(), wt.path(), 1.0).unwrap().is_some());
        assert!(wt.path().join("Library/Artifacts/aa/x").exists());
        std::fs::write(wt.path().join("Library/Artifacts/aa/x"),b"new").unwrap();
        assert_eq!(std::fs::read(main.path().join("Library/Artifacts/aa/x")).unwrap(),b"123");
        assert!(!wt.path().join("Library/PackageCache").exists());
        assert!(!wt.path().join("Library/Bee").exists());
        assert!(seed_library(main.path(), wt.path(), 1.0).unwrap().is_none(), "already seeded");
    }
}
