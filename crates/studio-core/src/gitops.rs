//! Local git operations on the developer's own checkout: save points, merging a
//! finished feature into the current branch, undoing that merge, and diff
//! summaries. Nothing here ever pushes.
//!
//! Reads (status, diff stats) use git2. Writes go through the `git` CLI on
//! purpose: it runs Git LFS clean filters on `add` and the UnityYAMLMerge
//! driver from `.gitattributes` on merges/reverts — libgit2 does neither, and
//! would commit raw binaries into an LFS repo.

use crate::worktree::git;
use anyhow::{bail, Context, Result};
use git2::{DiffOptions, Repository, StatusOptions};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub mod inspection;
pub mod lfs_fetch;
pub(crate) mod merge_hooks;
pub mod save_review;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FileDiff {
    pub path: String,
    /// `added` | `modified` | `deleted` | `renamed` | `other`
    pub status: String,
    pub insertions: usize,
    pub deletions: usize,
    pub binary: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DiffSummary {
    /// Merge base the diff starts from.
    pub base: String,
    pub head: String,
    pub files: Vec<FileDiff>,
    pub insertions: usize,
    pub deletions: usize,
}

impl DiffSummary {
    pub fn headline(&self) -> String {
        format!("{} file(s) changed, +{} −{}", self.files.len(), self.insertions, self.deletions)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "kebab-case")]
pub enum MainMerge {
    Merged { commit: String },
    UpToDate,
    Conflict { paths: Vec<String> },
}

/// Uncommitted paths (tracked changes + untracked files; ignored files excluded).
pub fn dirty_paths(root: &Path) -> Result<Vec<String>> {
    let repo = Repository::open(root).with_context(|| format!("opening git repo {}", root.display()))?;
    let mut opts = StatusOptions::new();
    opts.include_untracked(true).recurse_untracked_dirs(false).include_ignored(false).exclude_submodules(true);
    let statuses = repo.statuses(Some(&mut opts))?;
    Ok(statuses.iter().filter(|s| !s.status().is_ignored()).filter_map(|s| s.path().ok().map(str::to_owned)).collect())
}

/// Tracked files with uncommitted changes (untracked files are ignored: git
/// never overwrites them silently — a merge that would touch one fails cleanly).
pub fn tracked_changes(root: &Path) -> Result<Vec<String>> {
    let repo = Repository::open(root).with_context(|| format!("opening git repo {}", root.display()))?;
    let mut opts = StatusOptions::new();
    opts.include_untracked(false).include_ignored(false).exclude_submodules(true);
    let statuses = repo.statuses(Some(&mut opts))?;
    Ok(statuses
        .iter()
        .filter(|s| !s.status().is_ignored() && !s.status().is_wt_new())
        .filter_map(|s| s.path().ok().map(str::to_owned))
        .collect())
}

/// `-c user.name/-c user.email` only when the developer has no git identity configured,
/// so save points and merges are authored by them when possible.
pub(crate) fn identity_args(root: &Path) -> Vec<&'static str> {
    let has = |k: &str| git(root, &["config", "--get", k]).map(|v| !v.trim().is_empty()).unwrap_or(false);
    if has("user.name") && has("user.email") {
        vec![]
    } else {
        vec!["-c", "user.name=MAGS", "-c", "user.email=studio@localhost"]
    }
}

fn head(root: &Path) -> Result<String> {
    Ok(git(root, &["rev-parse", "HEAD"])?.trim().to_owned())
}

/// Commit every change in the working tree (respecting `.gitignore`) so agents,
/// which work from HEAD, see the latest work. `None` when there was nothing to commit.
pub fn save_point(root: &Path, message: &str) -> Result<Option<String>> {
    if dirty_paths(root)?.is_empty() {
        return Ok(None);
    }
    git(root, &["add", "-A"])?;
    if git(root, &["diff", "--cached", "--name-only"])?.trim().is_empty() {
        return Ok(None);
    }
    let mut args = identity_args(root);
    args.extend(["commit", "-q", "-m", message]);
    git(root, &args)?;
    Ok(Some(head(root)?))
}

/// Commit only `paths` (project-relative; other staged or modified files are left alone).
/// `None` when they had no changes.
pub fn commit_paths(root: &Path, paths: &[&str], message: &str) -> Result<Option<String>> {
    let mut add = vec!["add", "-A", "--"];
    add.extend_from_slice(paths);
    git(root, &add)?;
    let mut diff = vec!["diff", "--cached", "--name-only", "--"];
    diff.extend_from_slice(paths);
    if git(root, &diff)?.trim().is_empty() {
        return Ok(None);
    }
    let mut args = identity_args(root);
    args.extend(["commit", "-q", "-m", message, "--"]);
    args.extend_from_slice(paths);
    git(root, &args)?;
    Ok(Some(head(root)?))
}

pub(crate) fn preserve_worktree(root: &Path,base:git2::Oid,head:git2::Oid)->Result<()> {
    inspect_worktree(root, base, head, |_| bail!("Overlapping local edits"))
}

pub(crate) fn inspect_worktree(
    root: &Path, base: git2::Oid, head: git2::Oid,
    mut modified: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    // A fast-forward never commits the index. Still reject staged files and
    // protect tracked worktree changes, including case and directory collisions.
    // Use the CLI to respect the project's LFS clean filters.
    let status = git(
        root,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "--no-renames",
            "--untracked-files=no",
            "-z",
        ],
    )?;
    if !status.is_empty() {
        let affected = git(
            root,
            &[
                "diff",
                "--name-only",
                "--no-renames",
                "-z",
                &base.to_string(),
                &head.to_string(),
            ],
        )?;
        anyhow::ensure!(
            !status.contains('\u{fffd}') && !affected.contains('\u{fffd}'),
            "Invalid Git path"
        );
        let paths: Vec<_> = affected.split_terminator('\0')
            .map(|p| (p, p.to_lowercase())).collect();
        for row in status.split_terminator('\0') {
            anyhow::ensure!(row.starts_with(' '), "Staged changes");
            let name = row.get(3..).filter(|s| !s.is_empty()).context("Invalid Git path")?;
            let local = name.to_lowercase();
            for (path, folded) in &paths {
                if *path == name && row.starts_with(" M ") {
                    modified(name)?;
                } else {
                    anyhow::ensure!(folded != &local
                        && !local.starts_with(&format!("{folded}/"))
                        && !folded.starts_with(&format!("{local}/")), "Overlapping local edits");
                }
            }
        }
    }
    Ok(())
}

fn refuse_dirty(root: &Path, what: &str) -> Result<()> {
    let dirty = tracked_changes(root)?;
    if !dirty.is_empty() {
        let shown: Vec<&str> = dirty.iter().take(5).map(String::as_str).collect();
        bail!(
            "{what} needs a clean working tree, but {} file(s) have uncommitted changes ({}{}). Click \"Save point\" first.",
            dirty.len(),
            shown.join(", "),
            if dirty.len() > 5 { ", …" } else { "" }
        );
    }
    Ok(())
}

/// Merge `branch` into the current branch of `root` with a merge commit
/// (`--no-ff`). Protects local edits. On conflict the merge is aborted and the
/// conflicting paths are returned — the checkout is left exactly as before.
pub fn merge_into_current(root: &Path, branch: &str, message: &str) -> Result<MainMerge> {
    merge_candidate(root, branch, message, None)
}

pub(crate) fn merge_candidate(root: &Path, branch: &str, message: &str, checked: Option<&crate::engine::CheckedMerge>) -> Result<MainMerge> {
    let mut args = identity_args(root);
    let candidate = git(root, &["rev-parse", "--verify", &format!("refs/heads/{branch}")]).with_context(|| format!("branch {branch} not found"))?;
    let before = head(root)?;
    if let Some(target) = checked {
        let current = git(root, &["symbolic-ref", "--short", "HEAD"])?;
        anyhow::ensure!(current.trim() == target.branch && before == target.base && candidate.trim() == target.head,
            "The merge target changed. Refresh the review.");
    }
    let repo = Repository::open(root)?;
    let base = git2::Oid::from_str(&before)?;
    let incoming = git2::Oid::from_str(candidate.trim())?;
    if repo.graph_descendant_of(incoming, base)? {
        preserve_worktree(root, base, incoming)?;
    } else {
        refuse_dirty(root, "Merging into your project")?;
    }
    // Resolve once. A concurrent update to the integration ref must never
    // substitute another commit after the final check.
    args.extend(["merge", "--no-ff", "--no-edit", "--no-autostash", "--no-overwrite-ignore", "-m", message, candidate.trim()]);
    let verified = |commit: String| -> Result<MainMerge> {
        if let Some(target) = checked {
            let repo = Repository::open(root)?;
            let result = repo.find_commit(git2::Oid::from_str(&commit)?)?;
            anyhow::ensure!(result.parent_count() == 2 &&
                result.parent_id(0)?.to_string() == target.base &&
                result.parent_id(1)?.to_string() == target.head,
                "Git changed the project but its merge parents do not match the reviewed commits. Inspect history before continuing.");
        }
        Ok(MainMerge::Merged { commit })
    };
    let out = studio_proc::std_command(studio_proc::Tool::Git.default_program()).args(&args).current_dir(root).output().context("running git merge")?;
    if out.status.success() {
        let after = head(root)?;
        return if after == before { Ok(MainMerge::UpToDate) } else { verified(after) };
    }
    let paths: Vec<String> = git(root, &["diff", "--name-only", "--diff-filter=U"]).unwrap_or_default().lines().map(str::to_owned).collect();
    // Unity scenes/prefabs: structural merge; real conflicts are parked for the resolver window
    if !paths.is_empty() {
        if let Ok(crate::yaml_merge::SmartOutcome::Committed { .. }) = crate::yaml_merge::finish_merge(root, branch, message, &identity_args(root)) {
            return verified(head(root)?);
        }
    }
    let _ = git(root, &["merge", "--abort"]);
    if paths.is_empty() {
        bail!("git merge {branch} failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(MainMerge::Conflict { paths })
}

/// Undo a merge made by [`merge_into_current`] with a new revert commit
/// (`git revert -m 1`); history is never rewritten.
pub fn revert_merge(root: &Path, merge_commit: &str, message: &str) -> Result<String> {
    refuse_dirty(root, "Undoing the merge")?;
    let parents = git(root, &["rev-list", "--parents", "-n", "1", merge_commit]).with_context(|| format!("commit {merge_commit} not found"))?;
    if parents.split_whitespace().count() != 3 {
        bail!("{merge_commit} is not a merge commit");
    }
    let mut args = identity_args(root);
    args.extend(["revert", "--no-edit", "-m", "1", merge_commit]);
    let out = studio_proc::std_command(studio_proc::Tool::Git.default_program()).args(&args).current_dir(root).output().context("running git revert")?;
    if !out.status.success() {
        let paths: Vec<String> = git(root, &["diff", "--name-only", "--diff-filter=U"]).unwrap_or_default().lines().map(str::to_owned).collect();
        let _ = git(root, &["revert", "--abort"]);
        bail!(
            "could not revert {merge_commit}{}: {}",
            if paths.is_empty() { String::new() } else { format!(" (conflicts in {})", paths.join(", ")) },
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let mut amend = identity_args(root);
    amend.extend(["commit", "--amend", "-q", "-m", message]);
    let _ = git(root, &amend);
    head(root)
}

/// Files changed on `head_rev` since its merge base with `base_rev`, with line stats.
pub fn diff_summary(root: &Path, base_rev: &str, head_rev: &str) -> Result<DiffSummary> {
    let repo = Repository::open(root).with_context(|| format!("opening git repo {}", root.display()))?;
    let base = repo.revparse_single(base_rev)?.peel_to_commit()?;
    let head = repo.revparse_single(head_rev)?.peel_to_commit()?;
    let mb = repo.merge_base(base.id(), head.id()).unwrap_or(base.id());
    let mb_tree = repo.find_commit(mb)?.tree()?;
    let mut opts = DiffOptions::new();
    let mut diff = repo.diff_tree_to_tree(Some(&mb_tree), Some(&head.tree()?), Some(&mut opts))?;
    diff.find_similar(None)?;
    let mut out = DiffSummary { base: mb.to_string(), head: head.id().to_string(), ..Default::default() };
    for i in 0..diff.deltas().len() {
        let Some(delta) = diff.get_delta(i) else { continue };
        let path = delta.new_file().path().or_else(|| delta.old_file().path()).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        let status = match delta.status() {
            git2::Delta::Added => "added",
            git2::Delta::Deleted => "deleted",
            git2::Delta::Modified => "modified",
            git2::Delta::Renamed => "renamed",
            _ => "other",
        }
        .to_owned();
        let (mut ins, mut del, mut binary) = (0, 0, delta.flags().is_binary());
        if let Ok(Some(patch)) = git2::Patch::from_diff(&diff, i) {
            if let Ok((_, a, d)) = patch.line_stats() {
                ins = a;
                del = d;
            }
            binary |= patch.delta().flags().is_binary();
        }
        out.insertions += ins;
        out.deletions += del;
        out.files.push(FileDiff { path, status, insertions: ins, deletions: del, binary });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::{commit_all, tests::init_repo};

    fn branch_with(root: &Path, name: &str, file: &str, body: &str) {
        git(root, &["checkout", "-q", "-b", name]).unwrap();
        std::fs::write(root.join(file), body).unwrap();
        commit_all(root, &format!("edit {file}")).unwrap();
        git(root, &["checkout", "-q", "main"]).unwrap();
    }

    #[test]
    fn save_point_merge_and_undo() {
        let repo = init_repo();
        let root = repo.path();
        assert_eq!(save_point(root, "nothing").unwrap(), None);
        std::fs::write(root.join("Assets/_Project/Scripts/Mine.cs"), "class Mine {}\n").unwrap();
        assert_eq!(dirty_paths(root).unwrap().len(), 1);
        let sp = save_point(root, "Save point: my work").unwrap().unwrap();
        assert_eq!(head(root).unwrap(), sp);
        assert!(dirty_paths(root).unwrap().is_empty());

        branch_with(root, "studio/idea-1/integration", "Assets/_Project/Scripts/Dash.cs", "class Dash {}\nint x;\n");
        let d = diff_summary(root, "HEAD", "studio/idea-1/integration").unwrap();
        assert_eq!(d.files.len(), 1);
        assert_eq!((d.files[0].path.as_str(), d.files[0].status.as_str(), d.insertions), ("Assets/_Project/Scripts/Dash.cs", "added", 2));
        assert!(d.headline().contains("1 file(s)"));

        // Unrelated changes survive, but staged changes still block approval.
        std::fs::write(root.join("Notes.txt"), "scratch").unwrap();
        assert!(tracked_changes(root).unwrap().is_empty());
        std::fs::write(root.join("Assets/_Project/Scripts/A.cs"), "class A { int y; }\n").unwrap();
        git(root,&["add","Assets/_Project/Scripts/A.cs"]).unwrap();
        let e = merge_into_current(root, "studio/idea-1/integration", "merge").unwrap_err().to_string();
        assert!(e.contains("Staged changes"), "{e}");
        assert!(!root.join("Assets/_Project/Scripts/Dash.cs").exists());
        git(root,&["restore","--staged","Assets/_Project/Scripts/A.cs"]).unwrap();

        let MainMerge::Merged { commit } = merge_into_current(root, "studio/idea-1/integration", "Merge dash").unwrap() else { panic!() };
        assert!(root.join("Assets/_Project/Scripts/Dash.cs").exists());
        assert_eq!(git(root, &["rev-list", "--parents", "-n", "1", &commit]).unwrap().split_whitespace().count(), 3, "--no-ff merge commit");
        assert_eq!(std::fs::read_to_string(root.join("Assets/_Project/Scripts/A.cs")).unwrap(),"class A { int y; }\n");
        assert_eq!(git(root,&["show","HEAD:Assets/_Project/Scripts/A.cs"]).unwrap(),"class A {}\n");
        assert_eq!(std::fs::read_to_string(root.join("Notes.txt")).unwrap(),"scratch");
        git(root,&["restore","Assets/_Project/Scripts/A.cs"]).unwrap();
        assert_eq!(merge_into_current(root, "studio/idea-1/integration", "again").unwrap(), MainMerge::UpToDate);

        let rev = revert_merge(root, &commit, "Undo dash").unwrap();
        assert_ne!(rev, commit);
        assert!(!root.join("Assets/_Project/Scripts/Dash.cs").exists());
        assert!(git(root, &["log", "--format=%s", "-n", "1"]).unwrap().contains("Undo dash"));
        assert!(git(root, &["cat-file", "-e", &commit]).is_ok(), "history kept");
        assert!(revert_merge(root, &sp, "x").unwrap_err().to_string().contains("not a merge"));
    }

    #[test]
    fn conflicting_merge_is_aborted_cleanly() {
        let repo = init_repo();
        let root = repo.path();
        branch_with(root, "studio/idea-2/integration", "Assets/_Project/Scripts/A.cs", "class A { int agent; }\n");
        std::fs::write(root.join("Assets/_Project/Scripts/A.cs"), "class A { int mine; }\n").unwrap();
        commit_all(root, "my edit").unwrap();
        let before = head(root).unwrap();
        let r = merge_into_current(root, "studio/idea-2/integration", "merge").unwrap();
        assert_eq!(r, MainMerge::Conflict { paths: vec!["Assets/_Project/Scripts/A.cs".into()] });
        assert_eq!(head(root).unwrap(), before);
        assert!(dirty_paths(root).unwrap().is_empty(), "merge aborted, tree clean");
        assert_eq!(std::fs::read_to_string(root.join("Assets/_Project/Scripts/A.cs")).unwrap(), "class A { int mine; }\n");
    }
}
