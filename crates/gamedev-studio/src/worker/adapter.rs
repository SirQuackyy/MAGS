//! The account adapter has no user-controlled executable or endpoint setting.
//! macOS ships it inside the signed bundle. Portable builds pin the complete
//! helper manifest at compile time, before handing over short-lived tokens.
use anyhow::{Context, Result, ensure};
#[cfg(any(not(target_os = "macos"), test))]
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::{Path, PathBuf},
};

// The binding filename is the hash of std::fs::canonicalize, including
// Windows' extended prefix. Pass those exact bytes to both sidecar modes.
// Keep the engine's shorter path for project and supervisor bookkeeping.
pub(crate) fn companion_project(root: &Path) -> Result<PathBuf> {
    let binding = root.canonicalize()?;
    #[cfg(windows)]
    ensure!(
        windows_binding_matches(
            root.to_str().context("Invalid Windows project path")?,
            binding.to_str().context("Invalid Windows binding path")?
        ),
        "Project path changed during verification"
    );
    #[cfg(not(windows))]
    ensure!(root == binding, "Project path changed during verification");
    Ok(binding)
}

#[cfg(any(windows, test))]
fn windows_binding_matches(engine: &str, binding: &str) -> bool {
    // Mirrors studio_core::guard::dunce_canonical. A UNC authority must never
    // be reduced to a drive, a relative path, or a different server.
    let Some(path) = binding.strip_prefix(r"\\?\") else {
        return engine == binding;
    };
    if path.starts_with(r"UNC\") {
        engine == binding
    } else {
        engine == path
    }
}

const SYNC_ENTRY: &str = "account-companion.mjs";
const PICKUP_ENTRY: &str = "account-local.mjs";

pub(crate) fn companion_paths(exe: &Path) -> Result<(PathBuf, PathBuf)> {
    package_paths(exe, SYNC_ENTRY)
}

fn package_paths(exe: &Path, entry: &str) -> Result<(PathBuf, PathBuf)> {
    let dir = exe
        .parent()
        .context("Missing MAGS installation directory")?;
    #[cfg(target_os = "macos")]
    let assets = dir
        .parent()
        .context("Missing app bundle")?
        .join("Resources");
    #[cfg(not(target_os = "macos"))]
    let assets = dir.to_path_buf();
    let node = dir.join(format!("mags-node{}", std::env::consts::EXE_SUFFIX));
    let adapter = assets.join("AccountSync/clients").join(entry);
    ensure!(
        [&node, &adapter]
            .iter()
            .all(|p| p.symlink_metadata().is_ok_and(|m| m.is_file())),
        "Companion adapter is not installed"
    );
    Ok((node, adapter))
}

#[cfg(any(not(target_os = "macos"), test))]
fn verify_manifest(root: &Path, pinned: &str, node: &Path, adapter: &Path) -> Result<()> {
    use std::path::Component;
    let path = root.join("AccountSync/manifest.json");
    let meta = path.symlink_metadata()?;
    ensure!(meta.is_file() && meta.len() < 500_000);
    let bytes = std::fs::read(path)?;
    ensure!(
        super::hex(&Sha256::digest(&bytes)) == pinned,
        "Untrusted Companion package"
    );
    let files: BTreeMap<String, String> = serde_json::from_slice(&bytes)?;
    ensure!(files.len() <= 2048);
    let mut has_node = false;
    let mut has_entry = false;
    for (key, digest) in files {
        let rel = Path::new(&key);
        ensure!(rel.components().all(|c| matches!(c, Component::Normal(_))));
        let mut path = root.to_owned();
        for part in rel.components() {
            path.push(part);
            ensure!(!path.symlink_metadata()?.is_symlink());
        }
        ensure!(path == node || rel.starts_with("AccountSync"));
        let mut input = std::fs::File::open(&path)?;
        let meta = input.metadata()?;
        ensure!(meta.is_file() && meta.len() <= 256 * 1024 * 1024);
        let mut sha = Sha256::new();
        let mut buf = [0u8; 65536];
        loop {
            let n = std::io::Read::read(&mut input, &mut buf)?;
            if n == 0 {
                break;
            }
            sha.update(&buf[..n]);
        }
        ensure!(
            super::hex(&sha.finalize()) == digest,
            "Companion package changed"
        );
        has_node |= path == node;
        has_entry |= path == adapter;
    }
    ensure!(has_node && has_entry);
    Ok(())
}

pub(crate) fn verify(node: &Path, adapter: &Path) -> Result<()> {
    verify_entry(node, adapter, SYNC_ENTRY)
}

fn verify_entry(node: &Path, adapter: &Path, entry: &str) -> Result<()> {
    ensure!(adapter.file_name().is_some_and(|name| name == entry));
    #[cfg(target_os = "macos")]
    {
        let paths = package_paths(&std::env::current_exe()?, entry)?;
        ensure!(node == paths.0 && adapter == paths.1);
        let app = node
            .ancestors()
            .nth(3)
            .context("Missing signed MAGS bundle")?;
        ensure!(app.extension().is_some_and(|v| v == "app"));
        ensure!(
            std::process::Command::new("/usr/bin/codesign")
                .args(["--verify", "--strict", "--deep"])
                .arg(app)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()?
                .success(),
            "The Companion bundle signature is invalid"
        );
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let pin = option_env!("MAGS_COMPANION_DIGEST")
            .context("Build lacks a pinned Companion package")?;
        verify_manifest(
            node.parent().context("Missing install root")?,
            pin,
            node,
            adapter,
        )
    }
}

pub(crate) fn companion_env() -> Result<BTreeMap<OsString, OsString>> {
    let mut env = BTreeMap::new();
    #[cfg(unix)]
    {
        env.insert(
            "HOME".into(),
            std::env::var_os("HOME").context("Missing home")?,
        );
        env.insert("PATH".into(), "/usr/bin:/bin:/usr/sbin:/sbin".into());
    }
    #[cfg(windows)]
    {
        for key in [
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "TEMP",
            "TMP",
            "SYSTEMROOT",
        ] {
            if let Some(v) = std::env::var_os(key) {
                env.insert(key.into(), v);
            }
        }
        env.insert(
            "HOME".into(),
            std::env::var_os("USERPROFILE").context("Missing user profile")?,
        );
        let system =
            PathBuf::from(std::env::var_os("SYSTEMROOT").context("Missing system directory")?);
        let mut bins = vec![system.join("System32")];
        if let Some(programs) = std::env::var_os("ProgramFiles") {
            bins.push(PathBuf::from(programs).join("Git/cmd"));
        }
        env.insert("PATH".into(), std::env::join_paths(bins)?);
    }
    Ok(env)
}

/// The pickup helper owns a separate browser grant. Neither the parent
/// process environment nor the sync adapter's credentials travel with it.
pub(super) fn pickup_command() -> Result<std::process::Command> {
    let (node, entry) = package_paths(&std::env::current_exe()?, PICKUP_ENTRY)?;
    verify_entry(&node, &entry, PICKUP_ENTRY)?;
    let mut cmd = studio_proc::std_command(&node);
    cmd.arg(&entry)
        .arg("--studio")
        .current_dir(entry.parent().context("Missing pickup directory")?)
        .env_clear()
        .envs(pickup_env()?);
    Ok(cmd)
}

fn pickup_env() -> Result<BTreeMap<OsString, OsString>> {
    let mut env = companion_env()?;
    let mut paths: Vec<_> = std::env::split_paths(
        env.get(std::ffi::OsStr::new("PATH"))
            .context("Missing system search path")?,
    )
    .collect();
    #[cfg(unix)]
    {
        let home = PathBuf::from(
            env.get(std::ffi::OsStr::new("HOME"))
                .context("Missing home")?,
        );
        ensure!(home.is_absolute());
        paths.extend([
            PathBuf::from("/usr/local/bin"),
            home.join(".local/bin"),
            home.join(".cargo/bin"),
        ]);
        for name in ["USER", "LANG", "TMPDIR"] {
            if let Some(value) = std::env::var_os(name) {
                env.insert(name.into(), value);
            }
        }
    }
    #[cfg(target_os = "macos")]
    paths.extend([
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/Applications/Codex.app/Contents/Resources"),
    ]);
    #[cfg(target_os = "linux")]
    for name in [
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "XDG_RUNTIME_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
        "XAUTHORITY",
    ] {
        if let Some(value) = std::env::var_os(name) {
            env.insert(name.into(), value);
        }
    }
    #[cfg(windows)]
    {
        for name in ["WINDIR", "ProgramFiles", "ProgramW6432"] {
            if let Some(value) = std::env::var_os(name) {
                env.insert(name.into(), value);
            }
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            paths.push(local.join("Microsoft/WinGet/Links"));
            paths.push(local.join("Programs/Codex"));
        }
        if let Some(programs) = std::env::var_os("ProgramFiles").map(PathBuf::from) {
            paths.push(programs.join("nodejs"));
            paths.push(programs.join("OpenAI/Codex"));
        }
    }
    ensure!(
        paths.iter().all(|p| p.is_absolute()),
        "Invalid system search path"
    );
    env.insert("PATH".into(), std::env::join_paths(paths)?);
    Ok(env)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn windows_binding_paths_preserve_extended_drive_and_unc_identity() {
        assert!(windows_binding_matches(r"D:\game A", r"\\?\D:\game A"));
        assert!(!windows_binding_matches(r"E:\game A", r"\\?\D:\game A"));
        let share = r"\\?\UNC\server\share\Game";
        assert!(windows_binding_matches(share, share));
        assert!(!windows_binding_matches(r"UNC\server\share\Game", share));
        assert!(!windows_binding_matches(r"\\?\UNC\other\share\Game", share));
    }
    #[cfg(any(target_os = "linux", windows))]
    #[test]
    #[ignore = "requires a verified portable release staged before compilation"]
    fn staged_companion_matches_compiled_digest() {
        let dir = std::env::var_os("MAGS_TEST_COMPANION_DIR").expect("staged helper directory");
        let root = std::path::PathBuf::from(dir).canonicalize().unwrap();
        let (node, entry) = companion_paths(&root.join("gamedev-studio")).unwrap();
        assert_eq!(
            option_env!("MAGS_COMPANION_DIGEST").expect("missing compile-time Companion pin"),
            std::env::var("MAGS_COMPANION_DIGEST").expect("missing expected Companion pin")
        );
        verify(&node, &entry).unwrap();
        let (node, pickup) = package_paths(&root.join("gamedev-studio"), PICKUP_ENTRY).unwrap();
        verify_entry(&node, &pickup, PICKUP_ENTRY).unwrap();
    }
    #[test]
    fn pickup_excludes_inherited_auth_and_node_configuration() {
        let env = pickup_env().unwrap();
        for field in [
            "CODEX_HOME",
            "NODE_OPTIONS",
            "NODE_PATH",
            "OPENAI_API_KEY",
            "AWS_SESSION_TOKEN",
            "MAGS_CONFIG_DIR",
            "MAGS_ACCOUNT_TOKEN",
            "BROWSER",
            "LD_PRELOAD",
        ] {
            assert!(!env.contains_key(std::ffi::OsStr::new(field)));
        }
        let path = env.get(std::ffi::OsStr::new("PATH")).unwrap();
        assert!(std::env::split_paths(path).all(|p| p.is_absolute()));
    }

    #[test]
    fn portable_pin_covers_runtime_entrypoint_and_every_import() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let node = root.join("mags-node");
        let adapter = root.join("AccountSync/clients/account-companion.mjs");
        let helper = root.join("AccountSync/clients/module.mjs");
        std::fs::create_dir_all(adapter.parent().unwrap()).unwrap();
        let mut files = BTreeMap::new();
        for path in [&node, &adapter, &helper] {
            std::fs::write(path, "fixture").unwrap();
            files.insert(
                path.strip_prefix(root).unwrap(),
                super::super::hex(&Sha256::digest(b"fixture")),
            );
        }
        let bytes = serde_json::to_vec(&files).unwrap();
        let digest = super::super::hex(&Sha256::digest(&bytes));
        std::fs::write(root.join("AccountSync/manifest.json"), bytes).unwrap();
        verify_manifest(root, &digest, &node, &adapter).unwrap();
        let unpinned = adapter.with_file_name(PICKUP_ENTRY);
        std::fs::write(&unpinned, "fixture").unwrap();
        assert!(verify_manifest(root, &digest, &node, &unpinned).is_err());
        assert!(verify_manifest(root, "wrong", &node, &adapter).is_err());
        std::fs::write(helper, "changed").unwrap();
        assert!(verify_manifest(root, &digest, &node, &adapter).is_err());
    }
}
