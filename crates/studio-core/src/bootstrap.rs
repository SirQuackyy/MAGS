//! "Initialize Game Project": inject the embedded bundle and wire git.

use crate::config::StudioConfig;
use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
pub use studio_templates::{InitReport, OverwritePolicy};

/// Install `.gamedev-agent/`, `.codex/config.toml`, `.gitattributes`,
/// `.gitignore`, `Docs/GDD.md` and `Packages/com.studio.agentbridge`, make
/// sure the folder is a git repo, and register the UnityYAMLMerge driver.
pub fn initialize(root: &Path, cfg: &StudioConfig, policy: OverwritePolicy) -> Result<InitReport> {
    let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Game".into());
    let report = studio_templates::initialize_project(&studio_templates::InitOptions {
        project_root: root.to_path_buf(),
        project_name: name,
        unity_version: cfg.unity.version.clone(),
        render_pipeline: cfg.unity.render_pipeline.clone(),
        studio_mcp_exe: cfg.studio_mcp_exe(),
        policy,
    })?;
    if git2::Repository::open(root).is_err() {
        crate::worktree::git(root, &["init", "-q"])?;
    }
    if let Some(tool) = unity_yaml_merge(cfg) {
        let t = tool.to_string_lossy().replace('\\', "/");
        crate::worktree::git(root, &["config", "merge.unityyamlmerge.name", "Unity SmartMerge (UnityYAMLMerge)"])?;
        crate::worktree::git(root, &["config", "merge.unityyamlmerge.driver", &format!("\"{t}\" merge -p %O %B %A %A")])?;
        crate::worktree::git(root, &["config", "merge.unityyamlmerge.recursive", "binary"])?;
    }
    std::fs::create_dir_all(root.join(".gamedev-studio"))?;
    Ok(report)
}

/// UnityYAMLMerge next to the configured editor: `<Editor>/Data/Tools/UnityYAMLMerge.exe` on
/// Windows/Linux, `Unity.app/Contents/Helpers/UnityYAMLMerge` on macOS.
pub fn unity_yaml_merge(cfg: &StudioConfig) -> Option<PathBuf> {
    let exe = cfg.unity.editor_path.clone()?;
    let dir = exe.parent()?;
    let p = if dir.file_name().is_some_and(|n| n == "MacOS") {
        dir.parent()?.join("Helpers").join("UnityYAMLMerge")
    } else {
        dir.join("Data").join("Tools").join(if cfg!(windows) { "UnityYAMLMerge.exe" } else { "UnityYAMLMerge" })
    };
    p.is_file().then_some(p)
}

/// Paths the studio bundle installs (committed so agent worktrees, which are
/// checked out from HEAD, can see the rules, memories and the Unity bridge).
pub const BUNDLE_PATHS: &[&str] = &[
    ".gamedev-agent",
    ".codex/config.toml",
    ".gitattributes",
    ".gitignore",
    "Docs",
    "Tests/Replays",
    "Packages/com.studio.agentbridge",
];

/// True when HEAD contains the studio bundle (agents in worktrees can see it).
pub fn bundle_committed(root: &Path) -> bool {
    crate::worktree::git(root, &["cat-file", "-e", "HEAD:.gamedev-agent/GLOBAL_RULES.md"]).is_ok()
        && crate::worktree::git(root, &["cat-file", "-e", "HEAD:Packages/com.studio.agentbridge/package.json"]).is_ok()
}

/// Commit only the studio bundle paths (never the user's other changes).
pub fn commit_bundle(root: &Path) -> Result<Option<String>> {
    commit_bundle_paths(root, true)
}

/// Initialization leaves a customized package and its existing staging alone.
pub fn commit_initialized_bundle(root: &Path, report: &InitReport) -> Result<Option<String>> {
    commit_bundle_paths(root, !report.kept_existing_bridge)
}

fn commit_bundle_paths(root: &Path, include_bridge: bool) -> Result<Option<String>> {
    let present: Vec<&str> = BUNDLE_PATHS.iter().copied()
        .filter(|path| include_bridge || *path != "Packages/com.studio.agentbridge")
        .filter(|path| root.join(path).exists())
        .collect();
    if present.is_empty() {
        return Ok(None);
    }
    let mut add = vec!["add", "--"];
    add.extend(present.iter().copied());
    crate::worktree::git(root, &add)?;
    let mut inspect = vec!["diff", "--cached", "--name-only", "--"];
    inspect.extend(present.iter().copied());
    let staged = crate::worktree::git(root, &inspect)?;
    if staged.trim().is_empty() {
        return Ok(None);
    }
    let mut commit = vec![
        "-c", "user.name=MAGS", "-c", "user.email=studio@localhost",
        "commit", "-q", "-m", "Add MAGS bundle (.gamedev-agent, Unity bridge, codex config)", "--",
    ];
    commit.extend(present.iter().copied());
    crate::worktree::git(root, &commit)?;
    Ok(Some(crate::worktree::git(root, &["rev-parse", "HEAD"])?.trim().to_owned()))
}

/// Uncommitted changes in the main project (agents work from HEAD and won't see them).
pub fn uncommitted_changes(root: &Path) -> usize {
    crate::worktree::git(root, &["status", "--porcelain"]).map(|s| s.lines().count()).unwrap_or(0)
}

/// Turn on the commented Git LFS rules in `.gitattributes` and install repo-local LFS hooks.
pub fn enable_lfs(root: &Path) -> Result<usize> {
    let p = root.join(".gitattributes");
    let text = std::fs::read_to_string(&p).unwrap_or_default();
    let mut n = 0;
    let out: Vec<String> = text
        .lines()
        .map(|l| {
            let t = l.trim_start();
            if t.starts_with('#') && t.contains("filter=lfs") {
                let un = t.trim_start_matches('#').trim_start();
                if un.starts_with('*') || un.starts_with('/') || un.starts_with("**") {
                    n += 1;
                    return un.to_owned();
                }
            }
            l.to_owned()
        })
        .collect();
    std::fs::write(&p, out.join("\n") + "\n")?;
    crate::worktree::git(root, &["lfs", "install", "--local"]).context("git lfs install (is Git LFS installed?)")?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn committing_initialization_preserves_a_custom_bridge_index() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        crate::worktree::git(root, &["init", "-q", "-b", "main"]).unwrap();
        let bridge = "Packages/com.studio.agentbridge/package.json";
        std::fs::create_dir_all(root.join(bridge).parent().unwrap()).unwrap();
        std::fs::write(root.join(bridge), b"custom package in index").unwrap();
        crate::worktree::git(root, &["add", "--", bridge]).unwrap();
        std::fs::write(root.join(bridge), b"uncommitted package changes").unwrap();

        let report = initialize(root, &StudioConfig::default(), OverwritePolicy::SkipExisting).unwrap();
        assert!(report.kept_existing_bridge);
        assert!(commit_initialized_bundle(root, &report).unwrap().is_some());
        let tracked = crate::worktree::git(root, &["ls-tree", "-r", "--name-only", "HEAD"]).unwrap();
        assert!(tracked.contains(".gamedev-agent/GLOBAL_RULES.md"));
        assert!(!tracked.contains(bridge));
        let indexed = crate::worktree::git(root, &["show", &format!(":{bridge}")]).unwrap();
        assert_eq!(indexed.trim(), "custom package in index");
        assert_eq!(std::fs::read(root.join(bridge)).unwrap(), b"uncommitted package changes");
        assert!(commit_initialized_bundle(root, &report).unwrap().is_none());
    }

    #[test]
    fn initialize_and_commit_bundle_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        crate::worktree::git(root, &["init", "-q", "-b", "main"]).unwrap();
        crate::worktree::git(root, &["config", "core.autocrlf", "false"]).unwrap();
        std::fs::write(root.join("user_change.txt"), "mine").unwrap();
        let cfg = StudioConfig::default();
        initialize(root, &cfg, OverwritePolicy::SkipExisting).unwrap();
        assert!(!bundle_committed(root));
        assert!(commit_bundle(root).unwrap().is_some());
        assert!(bundle_committed(root));
        let tracked = crate::worktree::git(root, &["ls-files"]).unwrap();
        assert!(tracked.contains(".gamedev-agent/GLOBAL_RULES.md"));
        assert!(!tracked.contains("user_change.txt"), "user's own files are never committed");
        assert_eq!(uncommitted_changes(root), 1);
    }
}
