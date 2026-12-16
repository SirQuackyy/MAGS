//! Git side of the smart merge.
//!
//! [`finish_merge`] runs while a `git merge` has stopped with conflicts (the studio's merge
//! queue and "Merge into my project" call it before aborting): conflicted Unity YAML files
//! are merged structurally from the index stages (`:1:` base, `:2:` yours, `:3:` theirs).
//! When every conflict is a Unity YAML file and all of them merge cleanly, the merge is
//! completed; when some properties truly conflict, a [`SceneSession`] is saved (in the
//! repository's git dir, never committed) and the caller aborts the merge as before — the
//! checkout is left untouched until the user resolves the conflicts and clicks Apply
//! ([`apply_session`]), which redoes the merge with their choices.

use super::merge::{merge3, Resolution};
use super::is_unity_yaml_path;
use crate::worktree::git;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;

const SESSION_DIR: &str = "studio-scene-merges";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionFile {
    pub path: String,
    /// Index mode of the file (`100644`).
    pub mode: String,
    pub base: Option<String>,
    pub ours: String,
    pub theirs: String,
}

/// A merge that stopped on Unity YAML conflicts the user has to decide.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneSession {
    pub id: String,
    pub created_ms: i64,
    /// Checkout the merge runs in (your project, or an integration worktree).
    pub worktree: PathBuf,
    /// Branch being merged in.
    pub branch: String,
    pub message: String,
    /// HEAD of `worktree` and tip of `branch` when the conflict was found.
    pub head: String,
    pub branch_head: String,
    /// Exact index records for every conflict, including auto-resolved paths.
    /// Older sessions cannot provide this evidence and must be reinspected.
    #[serde(default)]
    pub stages: String,
    pub files: Vec<SessionFile>,
    /// Unity YAML files the smart merge resolved on its own.
    pub auto_resolved: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SmartOutcome {
    /// Not (only) Unity YAML conflicts, or a file the structural merge cannot read.
    NotApplicable { reason: String },
    /// Every conflict merged structurally; the merge commit was created.
    Committed { files: Vec<String> },
    /// Real conflicts remain; the session was saved and the caller should abort the merge.
    Pending { session: String, files: usize, conflicts: usize },
}

fn now_ms() -> i64 {
    crate::db::now_ms()
}

fn rev(wt: &Path, r: &str) -> Result<String> {
    Ok(git(wt, &["rev-parse", "--verify", r])?.trim().to_owned())
}

/// The repository's shared git dir (`.git` of the main checkout, also for linked worktrees).
fn common_dir(wt: &Path) -> Result<PathBuf> {
    let d = git(wt, &["rev-parse", "--git-common-dir"])?;
    let p = PathBuf::from(d.trim());
    Ok(if p.is_absolute() { p } else { wt.join(p) })
}

fn sessions_dir(wt: &Path) -> Result<PathBuf> {
    Ok(common_dir(wt)?.join(SESSION_DIR))
}

fn conflicted(wt: &Path) -> Result<Vec<String>> {
    Ok(git(wt, &["diff", "--name-only", "--diff-filter=U"])?.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_owned).collect())
}

/// Raw content of an index stage, `None` when the stage is absent (added / deleted file).
fn stage(wt: &Path, n: u8, path: &str) -> Result<Option<String>> {
    let out = studio_proc::std_command(studio_proc::Tool::Git.default_program())
        .args(["cat-file", "blob", &format!(":{n}:{path}")])
        .current_dir(wt)
        .stdin(Stdio::null())
        .output()
        .context("running git cat-file")?;
    if !out.status.success() {
        return Ok(None);
    }
    Ok(Some(String::from_utf8(out.stdout).with_context(|| format!("{path} (stage {n}) is not UTF-8 text"))?))
}

fn index_stages(wt: &Path) -> Result<String> {
    let rows=git(wt,&["ls-files","--unmerged","-z"])?;
    anyhow::ensure!(!rows.is_empty(), "Missing conflict stages");
    for row in rows.split_terminator('\0') {
        let (header,_) = row.split_once('\t').context("Malformed Git stage")?;
        anyhow::ensure!(matches!(header.split_whitespace().next(),Some("100644"|"100755")), "Opaque or linked object needs native review");
    }
    Ok(rows)
}

fn stage_mode(wt: &Path, path: &str) -> String {
    git(wt, &["ls-files", "-s", "--", path])
        .ok()
        .and_then(|s| s.lines().find(|l| l.split_whitespace().nth(2) == Some("2")).or_else(|| s.lines().next()).and_then(|l| l.split_whitespace().next()).map(str::to_owned))
        .unwrap_or_else(|| "100644".into())
}

/// Stage `text` as the resolved content of `path` and write it to the working tree through
/// git (so line-ending / filter settings apply exactly as for a normal checkout).
fn write_resolved(wt: &Path, path: &str, mode: &str, text: &str) -> Result<()> {
    let mut child = studio_proc::std_command(studio_proc::Tool::Git.default_program())
        .args(["hash-object", "-w", "--no-filters", "--stdin"])
        .current_dir(wt)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("running git hash-object")?;
    child.stdin.take().context("stdin")?.write_all(text.as_bytes())?;
    let out = child.wait_with_output()?;
    if !out.status.success() {
        bail!("git hash-object failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let sha = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    git(wt, &["update-index", "--cacheinfo", &format!("{mode},{sha},{path}")])?;
    git(wt, &["checkout", "--", path])?;
    Ok(())
}

fn commit_merge(wt: &Path, identity: &[&str]) -> Result<String> {
    let mut args: Vec<&str> = identity.to_vec();
    args.extend(["commit", "--no-edit", "-q"]);
    git(wt, &args)?;
    rev(wt, "HEAD")
}

fn session_path(wt: &Path, id: &str) -> Result<PathBuf> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        bail!("bad merge session id");
    }
    Ok(sessions_dir(wt)?.join(format!("{id}.json")))
}

fn slug(s: &str) -> String {
    let v: String = s.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    v.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-").chars().take(60).collect()
}

/// Finish (or park) a merge that stopped with conflicts in `wt`. Call before `git merge --abort`.
pub fn finish_merge(wt: &Path, branch: &str, message: &str, identity: &[&str]) -> Result<SmartOutcome> {
    let paths = conflicted(wt)?;
    if paths.is_empty() {
        return Ok(SmartOutcome::NotApplicable { reason: "no conflicted files".into() });
    }
    if let Some(p) = paths.iter().find(|p| !is_unity_yaml_path(p)) {
        return Ok(SmartOutcome::NotApplicable { reason: format!("{p} is not a Unity scene/prefab/asset") });
    }
    let mut clean: Vec<(String, String, String)> = vec![];
    let mut pending: Vec<SessionFile> = vec![];
    let mut conflicts = 0;
    for p in &paths {
        let (Some(ours), Some(theirs)) = (stage(wt, 2, p)?, stage(wt, 3, p)?) else {
            return Ok(SmartOutcome::NotApplicable { reason: format!("{p} was deleted on one side") });
        };
        let base = stage(wt, 1, p)?;
        let r = match merge3(base.as_deref(), &ours, &theirs) {
            Ok(r) => r,
            Err(e) => return Ok(SmartOutcome::NotApplicable { reason: format!("{p}: {e:#}") }),
        };
        let mode = stage_mode(wt, p);
        match r.clean_text() {
            Some(text) => clean.push((p.clone(), mode, text)),
            None => {
                conflicts += r.conflicts.len();
                pending.push(SessionFile { path: p.clone(), mode, base, ours, theirs });
            }
        }
    }
    if pending.is_empty() {
        for (p, mode, text) in &clean {
            write_resolved(wt, p, mode, text)?;
        }
        commit_merge(wt, identity)?;
        return Ok(SmartOutcome::Committed { files: clean.into_iter().map(|(p, _, _)| p).collect() });
    }
    let head = rev(wt, "HEAD")?;
    let branch_head = rev(wt, "MERGE_HEAD")?;
    let wt_abs = std::fs::canonicalize(wt).unwrap_or_else(|_| wt.to_path_buf());
    // one open session per (checkout, branch)
    for s in list_sessions(wt)? {
        if s.branch == branch && same_path(&s.worktree, &wt_abs) {
            let _ = std::fs::remove_file(session_path(wt, &s.id)?);
        }
    }
    let id = format!("{}-{}", now_ms(), slug(branch));
    let s = SceneSession {
        id: id.clone(),
        created_ms: now_ms(),
        worktree: wt_abs,
        branch: branch.to_owned(),
        message: message.to_owned(),
        head,
        branch_head,
        stages: index_stages(wt)?,
        files: pending,
        auto_resolved: clean.into_iter().map(|(p, _, _)| p).collect(),
    };
    let dir = sessions_dir(wt)?;
    std::fs::create_dir_all(&dir)?;
    std::fs::write(session_path(wt, &id)?, serde_json::to_vec_pretty(&s)?)?;
    Ok(SmartOutcome::Pending { session: id, files: s.files.len(), conflicts })
}

fn same_path(a: &Path, b: &Path) -> bool {
    let c = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    c(a) == c(b)
}

/// Every saved session of this repository (newest first).
pub fn list_sessions(any_checkout: &Path) -> Result<Vec<SceneSession>> {
    let dir = sessions_dir(any_checkout)?;
    let mut out = vec![];
    let Ok(rd) = std::fs::read_dir(&dir) else { return Ok(out) };
    for e in rd.flatten() {
        if e.path().extension().and_then(|x| x.to_str()) != Some("json") {
            continue;
        }
        if let Ok(s) = std::fs::read(e.path()).map_err(anyhow::Error::from).and_then(|b| serde_json::from_slice::<SceneSession>(&b).map_err(anyhow::Error::from)) {
            out.push(s);
        }
    }
    out.sort_by_key(|s| std::cmp::Reverse(s.created_ms));
    Ok(out)
}

pub fn load_session(any_checkout: &Path, id: &str) -> Result<SceneSession> {
    let p = session_path(any_checkout, id)?;
    let b = std::fs::read(&p).with_context(|| format!("merge session {id} not found"))?;
    Ok(serde_json::from_slice(&b)?)
}

pub fn discard_session(any_checkout: &Path, id: &str) -> Result<()> {
    let p = session_path(any_checkout, id)?;
    if p.exists() {
        std::fs::remove_file(p)?;
    }
    Ok(())
}

/// The session is out of date: the checkout or the branch moved since it was saved.
pub fn is_stale(s: &SceneSession) -> bool {
    if s.stages.is_empty() || !s.worktree.is_dir() {
        return true;
    }
    rev(&s.worktree, "HEAD").ok().as_deref() != Some(s.head.as_str()) || (s.branch!=s.branch_head && rev(&s.worktree, &format!("refs/heads/{}", s.branch)).ok().as_deref() != Some(s.branch_head.as_str()))
}

/// Redo the session's merge with the user's choices (`path → conflict id → resolution`) and
/// commit it. On any problem the merge is aborted and the checkout is left as it was.
pub fn apply_session(s: &SceneSession, res: &BTreeMap<String, BTreeMap<usize, Resolution>>, identity: &[&str]) -> Result<String> {
    let wt = s.worktree.as_path();
    if is_stale(s) {
        bail!("{} or {} changed since the conflict was found — merge again to get fresh choices", wt.display(), s.branch);
    }
    let dirty = git(wt, &["status", "--porcelain", "--untracked-files=no"])?;
    if !dirty.trim().is_empty() {
        bail!("the checkout has uncommitted changes ({}) — save a point first", dirty.lines().next().unwrap_or("").trim());
    }
    // resolve everything in memory first, so a bad choice never touches the checkout
    let mut planned: BTreeMap<String, (String, String)> = BTreeMap::new();
    for f in &s.files {
        let r = merge3(f.base.as_deref(), &f.ours, &f.theirs)?;
        let empty = BTreeMap::new();
        let text = r.render(res.get(&f.path).unwrap_or(&empty)).with_context(|| f.path.clone())?;
        planned.insert(f.path.clone(), (f.mode.clone(), text));
    }
    let mut args: Vec<&str> = identity.to_vec();
    args.extend(["-c", "merge.unityyamlmerge.driver=false", "merge", "--no-ff", "--no-commit","--no-autostash","--no-overwrite-ignore", "-m", &s.message, &s.branch_head]);
    let out = studio_proc::std_command(studio_proc::Tool::Git.default_program()).args(&args).current_dir(wt).stdin(Stdio::null()).output().context("running git merge")?;
    let result = (|| -> Result<String> {
        anyhow::ensure!(!out.status.success() && !is_stale(s) && rev(wt,"MERGE_HEAD")?==s.branch_head
            && index_stages(wt)?==s.stages, "The reviewed conflict stages or modes changed. Inspect again.");
        anyhow::ensure!(planned.len()==s.files.len() && res.keys().all(|p| planned.contains_key(p)), "Unexpected or duplicate scene decision");
        for f in &s.files {
            anyhow::ensure!(stage(wt,1,&f.path)?==f.base && stage(wt,2,&f.path)?.as_ref()==Some(&f.ours)
                && stage(wt,3,&f.path)?.as_ref()==Some(&f.theirs) && stage_mode(wt,&f.path)==f.mode,
                "Reviewed scene input changed for {}",f.path);
        }
        let now = conflicted(wt)?;
        if now.is_empty() {
            bail!("git merge {} failed: {}", s.branch, String::from_utf8_lossy(&out.stderr).trim());
        }
        for p in &now {
            if let Some((mode, text)) = planned.get(p) {
                write_resolved(wt, p, mode, text)?;
            } else if is_unity_yaml_path(p) {
                let (Some(o), Some(t)) = (stage(wt, 2, p)?, stage(wt, 3, p)?) else { bail!("{p} was deleted on one side — resolve it by hand") };
                let r = merge3(stage(wt, 1, p)?.as_deref(), &o, &t)?;
                let Some(text) = r.clean_text() else { bail!("{p} has new conflicts — merge again") };
                write_resolved(wt, p, &stage_mode(wt, p), &text)?;
            } else {
                bail!("{p} also conflicts and is not a Unity scene/prefab — resolve it by hand");
            }
        }
        commit_merge(wt, identity)
    })();
    match result {
        Ok(commit) => {
            let _ = discard_session(wt, &s.id);
            Ok(commit)
        }
        Err(e) => {
            let _ = git(wt, &["merge", "--abort"]);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::{commit_all, tests::init_repo};

    const SCENE: &str = "%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &100
GameObject:
  m_ObjectHideFlags: 0
  m_Component:
  - component: {fileID: 400}
  m_Layer: 0
  m_Name: Player
--- !u!4 &400
Transform:
  m_ObjectHideFlags: 0
  m_GameObject: {fileID: 100}
  m_LocalRotation: {x: 0, y: 0, z: 0, w: 1}
  m_LocalPosition: {x: 0, y: 1, z: 0}
  m_LocalScale: {x: 1, y: 1, z: 1}
  m_Children: []
  m_Father: {fileID: 0}
";

    fn on_branch(root: &Path, name: &str, edit: impl Fn(&str) -> String) {
        git(root, &["checkout", "-q", "-b", name]).unwrap();
        let p = root.join("Assets/_Project/Main.unity");
        let t = std::fs::read_to_string(&p).unwrap();
        std::fs::write(&p, edit(&t)).unwrap();
        commit_all(root, &format!("edit on {name}")).unwrap();
        git(root, &["checkout", "-q", "main"]).unwrap();
    }

    fn scene_repo() -> tempfile::TempDir {
        let repo = init_repo();
        std::fs::write(repo.path().join("Assets/_Project/Main.unity"), SCENE).unwrap();
        commit_all(repo.path(), "scene").unwrap();
        repo
    }

    const ID: [&str; 4] = ["-c", "user.name=T", "-c", "user.email=t@localhost"];

    #[test]
    fn adjacent_property_edits_merge_without_the_user() {
        let repo = scene_repo();
        let root = repo.path();
        on_branch(root, "studio/idea-1/integration", |t| t.replace("m_LocalRotation: {x: 0, y: 0, z: 0, w: 1}", "m_LocalRotation: {x: 0, y: 1, z: 0, w: 0}"));
        let mine = std::fs::read_to_string(root.join("Assets/_Project/Main.unity")).unwrap().replace("m_LocalPosition: {x: 0, y: 1, z: 0}", "m_LocalPosition: {x: 5, y: 1, z: 0}");
        std::fs::write(root.join("Assets/_Project/Main.unity"), &mine).unwrap();
        commit_all(root, "my move").unwrap();
        // git's line merge conflicts on the adjacent lines; the structural merge does not
        let m = crate::gitops::merge_into_current(root, "studio/idea-1/integration", "Merge feature").unwrap();
        assert!(matches!(m, crate::gitops::MainMerge::Merged { .. }), "{m:?}");
        let out = std::fs::read_to_string(root.join("Assets/_Project/Main.unity")).unwrap();
        assert!(out.contains("m_LocalPosition: {x: 5, y: 1, z: 0}") && out.contains("m_LocalRotation: {x: 0, y: 1, z: 0, w: 0}"), "{out}");
        assert!(git(root, &["status", "--porcelain"]).unwrap().trim().is_empty());
        assert_eq!(git(root, &["rev-list", "--parents", "-n", "1", "HEAD"]).unwrap().split_whitespace().count(), 3, "a real merge commit");
        assert!(list_sessions(root).unwrap().is_empty());
    }

    #[test]
    fn real_conflicts_park_a_session_and_apply_redoes_the_merge() {
        let repo = scene_repo();
        let root = repo.path();
        on_branch(root, "studio/idea-2/integration", |t| t.replace("m_LocalPosition: {x: 0, y: 1, z: 0}", "m_LocalPosition: {x: 2, y: 1, z: 0}").replace("m_Layer: 0", "m_Layer: 5"));
        let mine = SCENE.replace("m_LocalPosition: {x: 0, y: 1, z: 0}", "m_LocalPosition: {x: 9, y: 1, z: 0}");
        std::fs::write(root.join("Assets/_Project/Main.unity"), &mine).unwrap();
        commit_all(root, "my move").unwrap();
        let before = rev(root, "HEAD").unwrap();
        let m = crate::gitops::merge_into_current(root, "studio/idea-2/integration", "Merge feature").unwrap();
        assert!(matches!(m, crate::gitops::MainMerge::Conflict { .. }), "{m:?}");
        assert_eq!(rev(root, "HEAD").unwrap(), before, "checkout untouched");
        assert_eq!(std::fs::read_to_string(root.join("Assets/_Project/Main.unity")).unwrap(), mine);
        let sessions = list_sessions(root).unwrap();
        assert_eq!(sessions.len(), 1);
        let s = &sessions[0];
        assert!(!is_stale(s));
        assert_eq!(s.files.len(), 1);
        let r = merge3(s.files[0].base.as_deref(), &s.files[0].ours, &s.files[0].theirs).unwrap();
        assert_eq!(r.conflicts.len(), 1, "the layer change merges, the position does not");
        // a missing choice is refused without touching anything
        assert!(apply_session(s, &BTreeMap::new(), &ID).is_err());
        assert_eq!(rev(root, "HEAD").unwrap(), before);
        let res = BTreeMap::from([("Assets/_Project/Main.unity".to_owned(), BTreeMap::from([(0usize, Resolution::Edit("{x: 4, y: 1, z: 0}".into()))]))]);
        for mode in 0..4 {
            let mut forged=s.clone();
            match mode {
                0=>forged.stages.clear(),
                1=>forged.stages.push('x'),
                2=>forged.files[0].mode="100755".into(),
                _=>forged.files[0].ours.push_str("\n# different content"),
            }
            assert!(apply_session(&forged,&res,&ID).is_err());
            assert_eq!(rev(root,"HEAD").unwrap(),before);
            assert!(git(root,&["status","--porcelain"]).unwrap().trim().is_empty());
        }
        let commit = apply_session(s, &res, &ID).unwrap();
        assert_eq!(rev(root, "HEAD").unwrap(), commit);
        let out = std::fs::read_to_string(root.join("Assets/_Project/Main.unity")).unwrap();
        assert!(out.contains("m_LocalPosition: {x: 4, y: 1, z: 0}") && out.contains("m_Layer: 5"), "{out}");
        assert!(list_sessions(root).unwrap().is_empty(), "session closed");
        assert!(git(root, &["status", "--porcelain"]).unwrap().trim().is_empty());
    }

    #[test]
    fn other_conflicts_keep_the_old_behaviour() {
        let repo = scene_repo();
        let root = repo.path();
        git(root, &["checkout", "-q", "-b", "studio/idea-3/integration"]).unwrap();
        std::fs::write(root.join("Assets/_Project/Scripts/A.cs"), "class A { int agent; }\n").unwrap();
        commit_all(root, "agent").unwrap();
        git(root, &["checkout", "-q", "main"]).unwrap();
        std::fs::write(root.join("Assets/_Project/Scripts/A.cs"), "class A { int mine; }\n").unwrap();
        commit_all(root, "mine").unwrap();
        let m = crate::gitops::merge_into_current(root, "studio/idea-3/integration", "Merge").unwrap();
        assert_eq!(m, crate::gitops::MainMerge::Conflict { paths: vec!["Assets/_Project/Scripts/A.cs".into()] });
        assert!(list_sessions(root).unwrap().is_empty());
        assert!(session_path(root, "../x").is_err());
    }

    #[test]
    fn merge_queue_branches_merge_structurally_too() {
        let repo = scene_repo();
        let root = repo.path();
        on_branch(root, "studio/idea-5/unity-systems", |t| t.replace("m_LocalScale: {x: 1, y: 1, z: 1}", "m_LocalScale: {x: 2, y: 2, z: 2}"));
        git(root, &["checkout", "-q", "-b", "studio/idea-5/integration"]).unwrap();
        let p = root.join("Assets/_Project/Main.unity");
        std::fs::write(&p, SCENE.replace("m_LocalPosition: {x: 0, y: 1, z: 0}", "m_LocalPosition: {x: 1, y: 1, z: 0}")).unwrap();
        commit_all(root, "integration edit").unwrap();
        let r = crate::worktree::merge_branch(root, "studio/idea-5/unity-systems", "Merge unity-systems").unwrap();
        assert_eq!(r, crate::worktree::MergeOutcome::Merged);
        let out = std::fs::read_to_string(&p).unwrap();
        assert!(out.contains("m_LocalScale: {x: 2, y: 2, z: 2}") && out.contains("m_LocalPosition: {x: 1, y: 1, z: 0}"));
    }

    #[test]
    fn stale_sessions_are_refused() {
        let repo = scene_repo();
        let root = repo.path();
        on_branch(root, "studio/idea-4/integration", |t| t.replace("m_Name: Player", "m_Name: Hero"));
        std::fs::write(root.join("Assets/_Project/Main.unity"), SCENE.replace("m_Name: Player", "m_Name: Knight")).unwrap();
        commit_all(root, "rename").unwrap();
        let _ = crate::gitops::merge_into_current(root, "studio/idea-4/integration", "Merge").unwrap();
        let s = list_sessions(root).unwrap().remove(0);
        std::fs::write(root.join("Notes.md"), "x").unwrap();
        commit_all(root, "moved on").unwrap();
        assert!(is_stale(&s));
        let res = BTreeMap::from([("Assets/_Project/Main.unity".to_owned(), BTreeMap::from([(0usize, Resolution::Ours)]))]);
        assert!(apply_session(&s, &res, &ID).unwrap_err().to_string().contains("merge again"));
        discard_session(root, &s.id).unwrap();
        assert!(list_sessions(root).unwrap().is_empty());
    }
}
