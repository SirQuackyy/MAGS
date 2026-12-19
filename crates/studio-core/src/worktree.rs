//! Lazy git worktrees (`worktrees/<role>-<idea-id>`) created only for agents
//! activated by a task, with the Unity `Library/PackageCache` shared from the
//! main project through an NTFS directory junction (no admin rights needed;
//! a symlink on non-Windows hosts).
//!
//! DAG edges are realised as git merges: before a task starts, the branches of
//! its finished dependencies are merged into its worktree branch, so outputs
//! flow downstream. MAGS handles Unity conflicts without launching a GUI.

mod automatic;
mod sidecars;
pub(crate) use sidecars::{prepare_input, resolve_dependency_index};
pub(crate) fn generated_input(path: &str) -> bool {
    automatic::note(path) || (path.starts_with("Assets/") && path.ends_with(".cs.meta"))
}
mod semantic;
#[cfg(target_os = "macos")]
mod package_clones;

use crate::roles::Role;
use anyhow::{bail, Context, Result};
use git2::{BranchType, Repository, WorktreeAddOptions};
use std::path::{Path, PathBuf};

pub const WORKTREES_DIR: &str = "worktrees";
pub(crate) const PACKAGE_REPAIR_MESSAGE: &str = "MAGS: sync saved Mac package fixes";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct WorktreeInfo {
    pub name: String,
    pub path: PathBuf,
    pub branch: String,
    pub created: bool,
    pub package_cache_linked: bool,
}

pub fn role_branch(idea: &str, role: Role) -> String {
    format!("studio/{idea}/{}", role.dir())
}

pub fn integration_branch(idea: &str) -> String {
    format!("studio/{idea}/integration")
}

pub fn candidate_branch(idea: &str) -> String {
    format!("studio/{idea}/candidate")
}

#[derive(Debug, Clone)]
pub struct WorktreeManager {
    repo_root: PathBuf,
}

impl WorktreeManager {
    pub fn new(repo_root: impl Into<PathBuf>) -> Self {
        Self { repo_root: repo_root.into() }
    }

    pub fn repo_root(&self) -> &Path {
        &self.repo_root
    }

    fn repo(&self) -> Result<Repository> {
        Repository::open(&self.repo_root).with_context(|| format!("opening git repo {}", self.repo_root.display()))
    }

    pub fn path_for(&self, name: &str) -> PathBuf {
        self.repo_root.join(WORKTREES_DIR).join(name)
    }

    /// Ensure the integration branch `studio/<idea>` exists (from HEAD).
    pub fn ensure_integration_branch(&self, idea: &str) -> Result<String> {
        let repo = self.repo()?;
        let name = integration_branch(idea);
        if repo.find_branch(&name, BranchType::Local).is_err() {
            let head = repo.head()?.peel_to_commit().context("repository has no commits yet")?;
            repo.branch(&name, &head, false)?;
        }
        Ok(name)
    }

    /// Create (or reuse) the worktree for `role` on `idea`.
    pub fn ensure(&self, role: Role, idea: &str) -> Result<WorktreeInfo> {
        let name = format!("{}-{idea}", role.dir());
        let branch = role_branch(idea, role);
        self.ensure_named(&name, &branch, Some(&integration_branch(idea)), idea)
    }

    pub fn task_name(idea: &str, role: Role, task: &str) -> String {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(format!("{idea}\0{role}\0{task}").as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect::<String>();
        format!("{}-task-{}",role.dir(), &digest[..24])
    }

    pub(crate) fn ensure_task_at(&self,role:Role,idea:&str,task:&str,base:&str)->Result<WorktreeInfo>{
        let name=Self::task_name(idea,role,task);
        let branch=format!("studio/{idea}/{name}");
        let repo=self.repo()?;
        if repo.find_branch(&branch,BranchType::Local).is_err(){
            repo.branch(&branch,&repo.find_commit(base.parse()?)?,false)?;
        }
        self.ensure_named(&name,&branch,None,idea)
    }

    pub fn ensure_task(&self, role: Role, idea: &str, task: &str) -> Result<WorktreeInfo> {
        let name = Self::task_name(idea, role, task);
        let branch = format!("studio/{idea}/{name}");
        let role_tree = self.ensure(role, idea)?;
        let info = self.ensure_named(&name, &branch, Some(&role_tree.branch), idea)?;
        anyhow::ensure!(git(&info.path,&["symbolic-ref","--short","HEAD"])?.trim()==branch,
            "Task checkout changed for {task}. Restore its branch before resuming.");
        Ok(info)
    }

    /// Private working ref. Only the verifier may promote it to integration.
    pub(crate) fn candidate(&self,idea:&str)->Result<WorktreeInfo>{
        let base=self.ensure_integration_branch(idea)?;
        self.ensure_named(&format!("candidate-{idea}"), &candidate_branch(idea), Some(&base), idea)
    }
    /// Worktree on the integration branch itself (used by the merge queue).
    pub fn ensure_integration(&self, idea: &str) -> Result<WorktreeInfo> {
        let branch = self.ensure_integration_branch(idea)?;
        self.ensure_named(&format!("integration-{idea}"), &branch, None, idea)
    }

    fn ensure_named(&self, name: &str, branch: &str, base: Option<&str>, idea: &str) -> Result<WorktreeInfo> {
        let repo = self.repo()?;
        let path = self.path_for(name);
        if path.join(".git").exists() {
            let linked = self.link_package_cache(&path).unwrap_or(false);
            return Ok(WorktreeInfo { name: name.into(), path, branch: branch.into(), created: false, package_cache_linked: linked });
        }
        // Stale registration (folder deleted by hand) → prune it.
        if let Ok(wt) = repo.find_worktree(name) {
            if wt.validate().is_err() {
                let mut opts = git2::WorktreePruneOptions::new();
                opts.valid(true).working_tree(true);
                wt.prune(Some(&mut opts))?;
            }
        }
        if let Some(base) = base {
            if repo.find_branch(base, BranchType::Local).is_err() {
                self.ensure_integration_branch(idea)?;
            }
        }
        let br = match repo.find_branch(branch, BranchType::Local) {
            Ok(b) => b,
            Err(_) => {
                let from = match base {
                    Some(b) => repo.find_branch(b, BranchType::Local)?.get().peel_to_commit()?,
                    None => repo.head()?.peel_to_commit()?,
                };
                repo.branch(branch, &from, false)?
            }
        };
        std::fs::create_dir_all(self.repo_root.join(WORKTREES_DIR))?;
        let reference = br.into_reference();
        let mut opts = WorktreeAddOptions::new();
        opts.reference(Some(&reference));
        repo.worktree(name, &path, Some(&opts))
            .with_context(|| format!("git worktree add {} ({branch})", path.display()))?;
        // libgit2 leaves LFS pointers in place. Restore cached Unity inputs before
        // the first import. Never fetch, change the index or refill a reused tree.
        if repo.commondir().join("lfs/objects").is_dir() {
            if let Err(error) = git(&path, &["lfs", "checkout", "Assets/**", "Packages/**"]) {
                tracing::warn!(%error, worktree = %path.display(), "Could not restore cached Unity LFS files");
            }
        }
        #[cfg(target_os = "macos")]
        package_clones::reuse_archives(&self.repo_root, &path);
        let linked = self.link_package_cache(&path).unwrap_or(false);
        Ok(WorktreeInfo { name: name.into(), path, branch: branch.into(), created: true, package_cache_linked: linked })
    }

    /// Share the main project's read-only `Library/PackageCache` with a worktree.
    pub fn link_package_cache(&self, worktree: &Path) -> Result<bool> {
        if worktree.join(ISOLATED_PACKAGE_CACHE_MARKER).exists() {
            return Ok(false);
        }
        let src = self.repo_root.join("Library").join("PackageCache");
        if !src.is_dir() {
            return Ok(false);
        }
        let lib = worktree.join("Library");
        let dst = lib.join("PackageCache");
        if dst.exists() || std::fs::symlink_metadata(&dst).is_ok() {
            return Ok(true);
        }
        std::fs::create_dir_all(&lib)?;
        create_dir_link(&src, &dst)?;
        Ok(true)
    }

    pub fn list(&self) -> Result<Vec<(String, PathBuf, bool)>> {
        let repo = self.repo()?;
        let names = repo.worktrees()?;
        let mut out = vec![];
        for i in 0..names.len() {
            let Ok(Some(n)) = names.get(i) else { continue };
            if let Ok(wt) = repo.find_worktree(n) {
                out.push((n.to_owned(), wt.path().to_path_buf(), wt.validate().is_ok()));
            }
        }
        Ok(out)
    }

    /// Remove a worktree (and optionally its branch). The junction is removed
    /// first so the shared PackageCache is never deleted through it.
    pub fn remove(&self, name: &str, delete_branch: Option<&str>) -> Result<()> {
        let path = self.path_for(name);
        let pc = path.join("Library").join("PackageCache");
        if std::fs::symlink_metadata(&pc).map(|m| m.file_type().is_symlink() || is_junction(&pc)).unwrap_or(false) {
            remove_dir_link(&pc)?;
        }
        let repo = self.repo()?;
        if let Ok(wt) = repo.find_worktree(name) {
            if path.exists() {
                std::fs::remove_dir_all(&path).with_context(|| format!("removing {}", path.display()))?;
            }
            let mut opts = git2::WorktreePruneOptions::new();
            opts.valid(true).working_tree(true);
            wt.prune(Some(&mut opts))?;
        }
        if let Some(b) = delete_branch {
            if let Ok(mut br) = repo.find_branch(b, BranchType::Local) {
                br.delete()?;
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
fn create_dir_link(src: &Path, dst: &Path) -> Result<()> {
    junction::create(src, dst).with_context(|| format!("junction {} -> {}", dst.display(), src.display()))
}

#[cfg(not(windows))]
fn create_dir_link(src: &Path, dst: &Path) -> Result<()> {
    std::os::unix::fs::symlink(src, dst).with_context(|| format!("symlink {} -> {}", dst.display(), src.display()))
}

/// Marker for worktrees that resolve their own packages (Unity upgrades, dependency updates):
/// sharing the main project's `Library/PackageCache` there would let Package Manager rewrite
/// it for *other* versions. Ignored by git (`/.gamedev-studio/`).
pub const ISOLATED_PACKAGE_CACHE_MARKER: &str = ".gamedev-studio/isolated-package-cache";

/// Mark `worktree` as resolving its own packages and remove an existing PackageCache link
/// (only the link — never the main project's cache it points to).
pub fn isolate_package_cache(worktree: &Path) -> Result<()> {
    let marker = worktree.join(ISOLATED_PACKAGE_CACHE_MARKER);
    std::fs::create_dir_all(marker.parent().unwrap())?;
    std::fs::write(&marker, "this worktree resolves its own Unity packages\n")?;
    let dst = worktree.join("Library").join("PackageCache");
    if let Ok(m) = std::fs::symlink_metadata(&dst) {
        if m.file_type().is_symlink() || is_junction(&dst) {
            remove_dir_link(&dst)?;
        }
    }
    Ok(())
}

#[cfg(windows)]
fn is_junction(p: &Path) -> bool {
    junction::exists(p).unwrap_or(false)
}

#[cfg(not(windows))]
fn is_junction(_p: &Path) -> bool {
    false
}

#[cfg(windows)]
fn remove_dir_link(p: &Path) -> Result<()> {
    junction::delete(p).ok();
    std::fs::remove_dir(p).ok();
    Ok(())
}

#[cfg(not(windows))]
fn remove_dir_link(p: &Path) -> Result<()> {
    std::fs::remove_file(p)?;
    Ok(())
}

/// Run `git` in `dir` (hidden window) and return stdout.
pub fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = studio_proc::std_command(studio_proc::Tool::Git.default_program())
        .args(args)
        .current_dir(dir)
        .output()
        .context("running git")?;
    if !out.status.success() {
        bail!("git {} failed: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub enum MergeOutcome {
    UpToDate,
    Merged,
    Conflict(Vec<String>),
}

/// Worktrees for a failed idea still branch from the old integration commit.
/// Carry over only a saved, exact MAGS package repair. Never replace a custom
/// dependency, bring unrelated project changes across or stage the user's files.
pub(crate) fn carry_mac_packages(root: &Path, wt: &Path) -> Result<bool> {
    use crate::capabilities::{JOLT_ARCHIVE, JOLT_PIN};
    const MANIFEST: &str = "Packages/manifest.json";
    let archive = format!("Packages/{JOLT_ARCHIVE}");
    if !root.join(MANIFEST).is_file() || !wt.join(MANIFEST).is_file() { return Ok(false); }
    let main = std::fs::read_to_string(root.join(MANIFEST))?;
    let old = std::fs::read_to_string(wt.join(MANIFEST))?;
    if old == main { return Ok(false); }
    let saved: serde_json::Value = serde_json::from_str(&main)?;
    let mut next: serde_json::Value = serde_json::from_str(&old)?;
    let src = &saved["dependencies"];
    let Some(deps) = next.get_mut("dependencies").and_then(|d| d.as_object_mut()) else { return Ok(false) };
    let mut paths = vec![MANIFEST];
    let prior = deps.get("com.seep.jolt").and_then(|v| v.as_str());
    let jolt = src["com.seep.jolt"] == format!("file:{JOLT_ARCHIVE}")
        && (prior == Some(JOLT_PIN) || (prior == Some(crate::capabilities::PREVIOUS_JOLT)
            && crate::capabilities::shipped_jolt_v1(wt)));
    let ui = deps.contains_key("com.tayx.graphy") && !deps.contains_key("com.unity.ugui")
        && src["com.unity.ugui"].as_str().is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b == b'.' || b.is_ascii_digit()));
    if !jolt && !ui { return Ok(false); }
    if jolt {
        deps.insert("com.seep.jolt".into(), src["com.seep.jolt"].clone());
        paths.push(&archive);
    }
    if ui { deps.insert("com.unity.ugui".into(), src["com.unity.ugui"].clone()); }
    if next != saved { bail!("Package versions differ in {}. Reconcile the manifest before retrying.", wt.display()); }
    for dir in [root, wt] {
        if dir.join("Packages").is_symlink() || paths.iter().any(|p| dir.join(p).is_symlink()) {
            bail!("Refusing to replace a symlinked Unity package in {}", dir.display());
        }
    }
    let head = git(root, &["rev-parse", "HEAD"])?;
    let head = head.trim();
    for p in &paths {
        if !git(root, &["diff", "--name-only", head, "--", p])?.trim().is_empty()
            || git(root, &["ls-tree", "--name-only", head, "--", p])?.trim() != *p {
            bail!("Save point the repaired Unity packages before retrying.");
        }
        if !git(wt, &["status", "--porcelain", "--", p])?.trim().is_empty() {
            bail!("Pending package edits in {}. Resolve them before retrying.", wt.display());
        }
    }
    if jolt && wt.join(&archive).exists() {
        bail!("A local Jolt archive already exists in {}. Check its version before retrying.", wt.display());
    }
    let mut restore = vec!["restore", "--source", head, "--worktree", "--"];
    restore.extend_from_slice(&paths);
    git(wt, &restore)?;
    crate::gitops::commit_paths(wt, &paths, PACKAGE_REPAIR_MESSAGE)?;
    Ok(true)
}

/// Merge `branch` into the branch checked out in `worktree` (`--no-ff`). On
/// conflict the merge is aborted and conflicted paths are returned.
pub fn merge_branch(worktree: &Path, branch: &str, message: &str) -> Result<MergeOutcome> {
    merge_task_branch(worktree,branch,message,false)
}
pub(crate) fn merge_task_branch(worktree:&Path,branch:&str,message:&str,allow_generated:bool)->Result<MergeOutcome>{
    let before = git(worktree, &["rev-parse", "HEAD"])?;
    let mut command = studio_proc::std_command(studio_proc::Tool::Git.default_program());
    command.args(["-c", "user.name=MAGS", "-c", "user.email=studio@localhost",
        "-c", "merge.unityyamlmerge.driver=false"]);
    if automatic::only_test_renames(worktree, branch).unwrap_or(false) {
        command.args(["-c", "merge.renames=false"]);
    }
    let out = command.args(["merge", "--no-ff", "--no-edit", "-m", message, branch])
        .current_dir(worktree)
        .output()?;
    if out.status.success() {
        let after = git(worktree, &["rev-parse", "HEAD"])?;
        return Ok(if before == after { MergeOutcome::UpToDate } else { MergeOutcome::Merged });
    }
    let conflicts: Vec<String> = git(worktree, &["diff", "--name-only", "--diff-filter=U"])
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect();
    if allow_generated && !conflicts.is_empty() && conflicts.iter().all(|p|p.ends_with(".asmdef") || p.ends_with(".strings.json")) {
        match semantic::adopt(worktree,&conflicts,message){
            Ok(())=>return Ok(MergeOutcome::Merged),
            Err(e)=>{
                tracing::info!("Structured merge needs review: {e}");
                #[cfg(test)] eprintln!("Structured merge needs review: {e}");
            }
        }
        git(worktree,&["merge","--abort"])?;
        return Ok(MergeOutcome::Conflict(conflicts))
    }
    if allow_generated && conflicts.iter().any(|p| p.ends_with(".cs.meta"))
        && conflicts.iter().all(|p| generated_input(p))
    {
        match sidecars::adopt(worktree,&conflicts,message){
            Ok(true)=>return Ok(MergeOutcome::Merged),
            _=>{git(worktree,&["merge","--abort"])?;return Ok(MergeOutcome::Conflict(conflicts))}
        }
    }
    if automatic::join_notes(worktree, &conflicts, message).unwrap_or(false) {
        return Ok(MergeOutcome::Merged);
    }
    // Unity scenes/prefabs: structural merge; real conflicts are parked for the resolver window
    if !conflicts.is_empty() {
        let id = ["-c", "user.name=MAGS", "-c", "user.email=studio@localhost"];
        if let Ok(crate::yaml_merge::SmartOutcome::Committed { .. }) = crate::yaml_merge::finish_merge(worktree, branch, message, &id) {
            return Ok(MergeOutcome::Merged);
        }
    }
    let _ = git(worktree, &["merge", "--abort"]);
    if conflicts.is_empty() {
        bail!("git merge {branch} failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(MergeOutcome::Conflict(conflicts))
}

/// Stage everything (respecting .gitignore) and commit if there are changes.
pub fn commit_all(worktree: &Path, message: &str) -> Result<Option<String>> {
    let exclusions = automatic::test_exclusions(worktree)?;
    let mut args = vec!["add", "-A", "--", ".", ":(exclude,glob)**/Library/MAGS-Team/**", ":(exclude,glob)**/.mags-workspace.json"];
    args.extend(exclusions.iter().map(String::as_str));
    git(worktree, &args)?;
    let status = git(worktree, &["diff", "--cached", "--name-only"])?;
    if status.trim().is_empty() {
        return Ok(None);
    }
    git(
        worktree,
        &["-c", "user.name=MAGS", "-c", "user.email=studio@localhost", "commit", "-q", "-m", message],
    )?;
    Ok(Some(git(worktree, &["rev-parse", "HEAD"])?.trim().to_owned()))
}

/// Revert uncommitted changes for which `allowed(rel)` is false: tracked files
/// are checked out from HEAD, untracked ones deleted. Ignored files (Library/,
/// _Staging/ ignores, …) are not touched. Returns the reverted paths.
pub fn sweep(worktree: &Path, allowed: impl Fn(&str) -> bool) -> Result<Vec<String>> {
    let status = git(worktree, &["status", "--porcelain", "-uall", "--no-renames"])?;
    let mut reverted = vec![];
    for line in status.lines() {
        if line.len() < 4 {
            continue;
        }
        let (xy, path) = line.split_at(3);
        let path = path.trim().trim_matches('"').to_owned();
        if path == ".mags-workspace.json" || path.starts_with("Library/MAGS-Team/") || allowed(&path) {
            continue;
        }
        let abs = worktree.join(&path);
        if xy.starts_with("??") {
            let _ = std::fs::remove_file(&abs);
        } else {
            let _ = git(worktree, &["checkout", "HEAD", "--", &path]);
        }
        reverted.push(path);
    }
    Ok(reverted)
}

/// Files changed on the worktree branch relative to `base` (for the merge gate).
pub fn changed_files(worktree: &Path, base: &str) -> Result<Vec<String>> {
    Ok(git(worktree, &["diff", "--name-only", &format!("{base}...HEAD")])?
        .lines()
        .map(str::to_owned)
        .collect())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn init_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]).unwrap();
        // Tests compare file bytes after checkouts: no CRLF conversion (Git for Windows defaults to autocrlf).
        git(dir.path(), &["config", "core.autocrlf", "false"]).unwrap();
        std::fs::write(dir.path().join(".gitignore"), "/worktrees/\n/Library/\n/_Staging/\n").unwrap();
        std::fs::create_dir_all(dir.path().join("Assets/_Project/Scripts")).unwrap();
        std::fs::write(dir.path().join("Assets/_Project/Scripts/A.cs"), "class A {}\n").unwrap();
        commit_all(dir.path(), "init").unwrap();
        dir
    }

    #[test]
    fn saved_repairs_reach_existing_branches_without_touching_local_edits() {
        let dir = init_repo();
        let root = dir.path();
        let pkg = root.join("Packages");
        std::fs::create_dir_all(&pkg).unwrap();
        let mut manifest = serde_json::json!({"dependencies":{"com.seep.jolt":crate::capabilities::JOLT_PIN,"com.tayx.graphy":"4"}});
        std::fs::write(pkg.join("manifest.json"), manifest.to_string()).unwrap();
        commit_all(root, "original packages").unwrap();
        let mgr = WorktreeManager::new(root);
        let wt = mgr.ensure(Role::UnitySystems, "idea-0002-test").unwrap().path;
        manifest["dependencies"]["com.seep.jolt"] = format!("file:{}", crate::capabilities::JOLT_ARCHIVE).into();
        manifest["dependencies"]["com.unity.ugui"] = "2.5.0".into();
        std::fs::write(pkg.join("manifest.json"), manifest.to_string()).unwrap();
        std::fs::write(pkg.join(crate::capabilities::JOLT_ARCHIVE), b"archive").unwrap();
        assert!(carry_mac_packages(root, &wt).is_err());
        commit_all(root, "save point").unwrap();
        std::fs::write(wt.join("notes.txt"), "local").unwrap();
        git(&wt, &["add", "notes.txt"]).unwrap();
        assert!(carry_mac_packages(root, &wt).unwrap());
        assert!(!carry_mac_packages(root, &wt).unwrap());
        assert_eq!(git(&wt, &["diff", "--cached", "--name-only"]).unwrap().trim(), "notes.txt");
        assert_eq!(std::fs::read_to_string(wt.join("Packages/manifest.json")).unwrap(), manifest.to_string());
        assert_eq!(std::fs::read(wt.join("Packages").join(crate::capabilities::JOLT_ARCHIVE)).unwrap(), b"archive");
    }

    #[test]
    fn new_worktree_restores_local_lfs_but_reuse_preserves_edits() {
        let dir = init_repo();
        let root = dir.path();
        if git(root, &["lfs", "version"]).is_err() { return; }
        git(root, &["lfs", "install", "--local", "--skip-repo"]).unwrap();
        std::fs::write(root.join(".gitattributes"), "*.png filter=lfs diff=lfs merge=lfs -text\n").unwrap();
        const ICON: &str = "Packages/fixture/Icons/Light/icon.png";
        std::fs::create_dir_all(root.join("Packages/fixture/Icons/Light")).unwrap();
        std::fs::write(root.join(ICON), b"original cached bytes").unwrap();
        commit_all(root, "cached icon").unwrap();
        assert!(git(root, &["show", &format!("HEAD:{ICON}")]).unwrap().contains("oid sha256:"));
        let manager = WorktreeManager::new(root);
        let a = manager.ensure(Role::UnitySystems, "idea-0002-lfs").unwrap();
        assert_eq!(std::fs::read(a.path.join(ICON)).unwrap(), b"original cached bytes");
        assert!(git(&a.path, &["status", "--porcelain"]).unwrap().is_empty());
        std::fs::write(a.path.join(ICON), b"edited").unwrap();
        let b = manager.ensure(Role::UnitySystems, "idea-0002-lfs").unwrap();
        assert_eq!(std::fs::read(b.path.join(ICON)).unwrap(), b"edited");
    }

    #[test]
    fn lazy_worktree_with_package_cache_link_and_merge() {
        let dir = init_repo();
        std::fs::create_dir_all(dir.path().join("Library/PackageCache/com.unity.x")).unwrap();
        let mgr = WorktreeManager::new(dir.path());
        let a = mgr.ensure(Role::UnitySystems, "idea-0001-dash").unwrap();
        assert!(a.created && a.package_cache_linked);
        assert!(a.path.join("Library/PackageCache/com.unity.x").exists());
        assert_eq!(a.branch, "studio/idea-0001-dash/unity-systems");
        let again = mgr.ensure(Role::UnitySystems, "idea-0001-dash").unwrap();
        assert!(!again.created);

        std::fs::write(a.path.join("Assets/_Project/Scripts/Dash.cs"), "class Dash {}\n").unwrap();
        assert!(commit_all(&a.path, "dash").unwrap().is_some());

        let q = mgr.ensure(Role::QaTelemetry, "idea-0001-dash").unwrap();
        assert_eq!(merge_branch(&q.path, &a.branch, "merge deps").unwrap(), MergeOutcome::Merged);
        assert!(q.path.join("Assets/_Project/Scripts/Dash.cs").exists());
        assert_eq!(changed_files(&q.path, "main").unwrap(), vec!["Assets/_Project/Scripts/Dash.cs"]);

        // sweep reverts a disallowed shell write but keeps allowed ones
        std::fs::write(a.path.join("Assets/_Project/Scripts/Ok.cs"), "ok").unwrap();
        std::fs::write(a.path.join("rogue.txt"), "x").unwrap();
        let r = sweep(&a.path, |f| f.starts_with("Assets/")).unwrap();
        assert_eq!(r, vec!["rogue.txt"]);
        assert!(!a.path.join("rogue.txt").exists() && a.path.join("Assets/_Project/Scripts/Ok.cs").exists());

        mgr.remove(&a.name, None).unwrap();
        assert!(dir.path().join("Library/PackageCache/com.unity.x").exists(), "shared cache must survive");
        assert!(!a.path.exists());
    }
}
