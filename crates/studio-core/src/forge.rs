//! GitHub (`gh`) / GitLab (`glab`) issues, the merge queue and PR creation.

use crate::config::Forge;
use crate::roles::Role;
use crate::worktree::{self, MergeOutcome, WorktreeManager};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    pub body: String,
    pub labels: Vec<String>,
    pub url: String,
}

pub fn detect_forge(repo: &Path, configured: Forge) -> Forge {
    if configured != Forge::Auto {
        return configured;
    }
    let url = worktree::git(repo, &["remote", "get-url", "origin"]).unwrap_or_default().to_lowercase();
    if url.contains("gitlab") {
        Forge::Gitlab
    } else if url.contains("github") {
        Forge::Github
    } else {
        Forge::None
    }
}

fn run(tool: studio_proc::Tool, dir: &Path, args: &[&str]) -> Result<String> {
    let prog = tool.resolve(None).with_context(|| format!("{} not found on PATH", tool.default_program()))?;
    let out = studio_proc::std_command(prog).args(args).current_dir(dir).output()?;
    if !out.status.success() {
        bail!("{} {} failed: {}", tool.default_program(), args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn parse_gh_issues(json: &str) -> Result<Vec<Issue>> {
    #[derive(Deserialize)]
    struct L {
        name: String,
    }
    #[derive(Deserialize)]
    struct I {
        number: u64,
        title: String,
        #[serde(default)]
        body: String,
        #[serde(default)]
        labels: Vec<L>,
        #[serde(default)]
        url: String,
    }
    let v: Vec<I> = serde_json::from_str(json)?;
    Ok(v.into_iter()
        .map(|i| Issue { number: i.number, title: i.title, body: i.body, labels: i.labels.into_iter().map(|l| l.name).collect(), url: i.url })
        .collect())
}

pub fn parse_glab_issues(json: &str) -> Result<Vec<Issue>> {
    #[derive(Deserialize)]
    struct I {
        iid: u64,
        title: String,
        #[serde(default)]
        description: Option<String>,
        #[serde(default)]
        labels: Vec<String>,
        #[serde(default)]
        web_url: String,
    }
    let v: Vec<I> = serde_json::from_str(json)?;
    Ok(v.into_iter()
        .map(|i| Issue { number: i.iid, title: i.title, body: i.description.unwrap_or_default(), labels: i.labels, url: i.web_url })
        .collect())
}

pub fn list_issues(repo: &Path, forge: Forge) -> Result<Vec<Issue>> {
    match forge {
        Forge::Github => parse_gh_issues(&run(
            studio_proc::Tool::Gh,
            repo,
            &["issue", "list", "--state", "open", "--limit", "50", "--json", "number,title,body,labels,url"],
        )?),
        Forge::Gitlab => parse_glab_issues(&run(studio_proc::Tool::Glab, repo, &["issue", "list", "--output", "json"])?),
        _ => bail!("no GitHub/GitLab remote detected (configure harness.forge)"),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct MergeReport {
    pub integration_branch: String,
    pub merged: Vec<String>,
    pub conflicts: Vec<(String, Vec<String>)>,
    pub gate_violations: Vec<String>,
}

/// Merge every role branch (in the given order) into the integration
/// branch, after a final diff audit of the role's *own* commits against its
/// write allowlist. `accepted_dirs` = destination folders of Tier-2 items
/// the studio imported for each role (those files are harness-written).
#[cfg(test)]
fn run_merge_queue(
    mgr: &WorktreeManager,
    idea: &str,
    roles_in_order: &[Role],
    base: &str,
    accepted_dirs: &std::collections::BTreeMap<Role, Vec<String>>,
) -> Result<MergeReport> {
    run_reviewed_queue(mgr, idea, roles_in_order, base, accepted_dirs, &mgr.ensure_integration(idea)?, false, |_| Ok(()))
}

/// A reviewed role patch must wait until the task, plugin and role audits have
/// all run. The callback receives the exact heads that passed the role audit.
pub(crate) fn run_reviewed_queue(
    mgr: &WorktreeManager,
    idea: &str,
    roles_in_order: &[Role],
    base: &str,
    accepted_dirs: &std::collections::BTreeMap<Role, Vec<String>>,
    integ: &worktree::WorktreeInfo,
    allow_generated: bool,
    apply: impl FnOnce(&[(Role, String, String)]) -> Result<()>,
) -> Result<MergeReport> {
    let mut audited = vec![];
    let mut report = MergeReport { integration_branch: integ.branch.clone(), merged: vec![], conflicts: vec![], gate_violations: vec![] };
    for role in roles_in_order {
        let branch = worktree::role_branch(idea, *role);
        let wt = mgr.path_for(&format!("{}-{idea}", role.dir()));
        anyhow::ensure!(wt.join(".git").is_file(), "Missing {role} checkout. Cannot audit its changes.");
        anyhow::ensure!(worktree::git(&wt,&["status","--porcelain","--untracked-files=all"])?.is_empty(), "Uncommitted role changes for {role}");
        anyhow::ensure!(worktree::git(&wt, &["symbolic-ref", "--short", "HEAD"])?.trim() == branch, "Role checkout changed");
        let head = worktree::git(&wt, &["rev-parse", "HEAD"])?.trim().to_owned();
        let guard = crate::guard::WriteGuard::new(*role, Some(idea));
        let dirs = accepted_dirs.get(role).cloned().unwrap_or_default();
        let bad: Vec<String> = own_changes(&wt, base)?
            .into_iter()
            .filter(|f| !gate_allows(&guard, idea, &dirs, f))
            .filter(|f| !saved_package_copy(&wt, base, f).unwrap_or(false))
            .filter(|f| !crate::journal_merge::inherited(&wt, base, idea, f).unwrap_or(false))
            .collect();
        if !bad.is_empty() {
            report.gate_violations.extend(bad.iter().map(|f| format!("{role}: {f}")));
            continue;
        }
        anyhow::ensure!(worktree::git(&wt, &["rev-parse", "HEAD"])?.trim() == head, "Role changed during audit");
        audited.push((*role, role.dir().to_owned(), head));
    }
    if report.gate_violations.is_empty() { apply(&audited)?; }
    for (role, _, head) in audited {
        let branch = worktree::role_branch(idea, role);
        anyhow::ensure!(worktree::git(&integ.path, &["rev-parse", &branch])?.trim() == head, "Audited branch changed");
        match worktree::merge_branch(&integ.path, &head, &format!("Merge {role} work for {idea}"))? {
            MergeOutcome::Merged | MergeOutcome::UpToDate => report.merged.push(branch),
            MergeOutcome::Conflict(files) => report.conflicts.push((branch, files)),
        }
    }
    // Role branches can agree while the project has advanced. Integrate
    // that exact commit in the managed checkout before checking the result.
    if report.conflicts.is_empty() && report.gate_violations.is_empty() {
        integrate_project(mgr.repo_root(), &integ.path, &mut report, allow_generated)?;
    }
    // shipped save formats need a migration + fixture when the save type changes
    { let changed=worktree::changed_files(&integ.path,base)?;
        report.gate_violations.extend(crate::save_schema::merge_gate_check(&integ.path, &changed));
    }
    Ok(report)
}

fn integrate_project(root: &Path, checkout: &Path, report: &mut MergeReport, allow_generated: bool) -> Result<()> {
    use anyhow::ensure;
    let project = git2::Repository::open(root)?;
    let branch = project.head()?;
    ensure!(branch.is_branch() && !branch.shorthand()?.starts_with("studio/"), "Select a project branch for integration");
    let target = branch.peel_to_commit()?.id();
    let repo = git2::Repository::open(checkout)?;
    let current = repo.head()?;
    ensure!(current.shorthand()? == report.integration_branch, "Integration branch changed");
    let parent = current.peel_to_commit()?;
    if parent.id() == target || repo.graph_descendant_of(parent.id(), target)? {
        return Ok(());
    }
    ensure!(repo.state() == git2::RepositoryState::Clean &&
        worktree::git(checkout, &["status","--porcelain=v1","--untracked-files=all"])?.is_empty(),
        "Save changes in the integration checkout before updating the project base");
    let incoming = repo.find_commit(target)?;
    let index = repo.merge_commits(&parent, &incoming, None)?;
    if index.has_conflicts() {
        let mut paths = vec![];
        for entry in index.conflicts()? {
            let entry = entry?;
            for part in [entry.our, entry.their, entry.ancestor].into_iter().flatten() {
                paths.push(String::from_utf8(part.path)?);
            }
        }
        paths.sort();
        paths.dedup();
        // Keep the project's importer identities. The private index verifies
        // all real ancestors and rejects any referenced, edited or new script.
        // Compare the rest of the tree with Git's own merge before adopting it.
        if allow_generated {
            if let Some(result)=generated_candidate(checkout,&repo,&parent,&incoming,&paths)? {
                ensure!(project.head()?.name()==branch.name() && project.head()?.peel_to_commit()?.id()==target
                    && repo.head()?.peel_to_commit()?.id()==parent.id(), "Project changed during rehearsal");
                worktree::git(checkout,&["merge","--ff-only","--no-autostash","--no-overwrite-ignore",&result.to_string()])?;
                ensure!(repo.head()?.peel_to_commit()?.id()==result && project.head()?.peel_to_commit()?.id()==target,
                    "Candidate changed during integration");
                report.merged.push("project-base".into());
                return Ok(());
            }
        }
        report.conflicts.push(("project-base".into(), paths));
        return Ok(());
    }
    // Use Git's merge drivers, including Unity's, and never auto-stash.
    // A clean in-memory merge is only a preflight, never a review decision.
    ensure!(project.head()?.name()==branch.name() && project.head()?.peel_to_commit()?.id()==target
        && repo.head()?.peel_to_commit()?.id()==parent.id(), "Branches moved during integration");
    worktree::git(checkout, &["-c","user.name=MAGS","-c","user.email=studio@localhost",
        "-c","merge.unityyamlmerge.driver=false","merge","--no-ff","--no-edit","--no-autostash","--no-overwrite-ignore",
        "-m","Update workflow with the current project base",&target.to_string()]).or_else(|err| {
        if repo.state()==git2::RepositoryState::Merge {worktree::git(checkout,&["merge","--abort"])?;}
        Err(err)
    })?;
    ensure!(project.head()?.peel_to_commit()?.id()==target && repo.graph_descendant_of(repo.head()?.peel_to_commit()?.id(),target)?,
        "Project changed while preparing integration. Recheck the merge.");
    report.merged.push("project-base".into());
    Ok(())
}

fn generated_candidate(root: &Path, repo: &git2::Repository, parent: &git2::Commit,
                       project: &git2::Commit, paths: &[String]) -> Result<Option<git2::Oid>> {
    if paths.is_empty() || paths.iter().any(|p| !(p.ends_with(".cs.meta") || p.ends_with("/MEMORY.md"))) {
        return Ok(None);
    }
    let mut index=repo.merge_commits(project,parent,None)?;
    if !index.has_conflicts() || worktree::resolve_dependency_index(root,repo,&mut index,project,parent).is_err() {
        return Ok(None);
    }
    let resolved=repo.find_tree(index.write_tree_to(repo)?)?;
    let output=studio_proc::std_command(studio_proc::Tool::Git.default_program())
        .current_dir(root).args(["-c","merge.unityyamlmerge.driver=false","merge-tree","--write-tree",
            "--name-only","-z",&parent.id().to_string(),&project.id().to_string()]).output()?;
    if output.status.code()!=Some(1) {return Ok(None)}
    let mut words=std::str::from_utf8(&output.stdout)?.split('\0');
    let expected=repo.find_tree(words.next().unwrap_or_default().parse()?)?;
    let mut reported=words.take_while(|v| !v.is_empty()).collect::<Vec<_>>();
    reported.sort_unstable();
    if reported!=paths || repo.diff_tree_to_tree(Some(&expected),Some(&resolved),None)?.deltas().any(|d| {
        [d.old_file(),d.new_file()].iter().any(|f|
            f.path().and_then(Path::to_str).is_none_or(|p|!paths.iter().any(|v|v==p)))
    }) {return Ok(None)}
    let sig=git2::Signature::now("MAGS","studio@localhost")?;
    Ok(Some(repo.commit(None,&sig,&sig,"Preserve project import identities and additive role notes",
        &resolved,&[parent,project])?))
}

/// Files changed by the branch's own first-parent commits and merge resolutions since
/// `base` — files merged in from dependency branches are audited on their own branch.
pub fn own_changes(wt: &Path, base: &str) -> Result<Vec<String>> {
    // Combined diffs expose merge-created edits. Besides these, audit the
    // non-merge origins of any side history not attributable to a pinned input.
    let out = worktree::git(wt, &["log", "--first-parent", "--diff-merges=combined","--no-renames", "--name-only", "-z","--format=", &format!("{base}..HEAD")])?;
    anyhow::ensure!(!out.contains('\u{fffd}'), "Cannot verify non-UTF-8 path");
    let mut v: Vec<String> = out.split('\0').filter(|l| !l.is_empty()).map(str::to_owned).collect();
    v.sort();
    v.dedup();
    Ok(v)
}

// carry_mac_packages copies pinned files from the user's saved project onto
// older branches. Check both the resulting bytes and every own commit touching
// the file. A matching subject alone must never grant package write access.
pub(crate) fn saved_package_copy(wt: &Path, base: &str, path: &str) -> Result<bool> {
    use crate::capabilities::{JOLT_ARCHIVE, PREVIOUS_JOLT};
    const MANIFEST: &str = "Packages/manifest.json";
    let current = format!("Packages/{JOLT_ARCHIVE}");
    let legacy = format!("Packages/{}", PREVIOUS_JOLT.trim_start_matches("file:"));
    let repair_path = |p: &str| p == MANIFEST || p == current || p == legacy;
    if !repair_path(path) { return Ok(false); }
    let entry = |rev: &str| worktree::git(wt, &["ls-tree", rev, "--", path]);
    let pinned = entry(base)?;
    if !pinned.starts_with("100644 blob ") || entry("HEAD")? != pinned { return Ok(false); }
    let log = worktree::git(wt, &["log", "--first-parent", "--no-merges", "--no-renames",
        "--format=%H", &format!("{base}..HEAD"), "--", path])?;
    if log.trim().is_empty() { return Ok(false); }
    for commit in log.lines() {
        let change = worktree::git(wt, &["show", "--format=%s", "--name-only", "--no-renames", commit])?;
        let mut lines = change.lines().filter(|s| !s.is_empty());
        if lines.next() != Some(crate::worktree::PACKAGE_REPAIR_MESSAGE) { return Ok(false); }
        let files: Vec<_> = lines.collect();
        if !files.contains(&MANIFEST) || files.len() > 2 || !files.iter().all(|p| repair_path(p))
            || entry(commit)? != pinned { return Ok(false); }
    }
    Ok(true)
}

/// Merge-gate rule for one changed path of `guard.role`'s branch.
fn bridge_key(idea: &str, role: Role) -> String {
    format!("bridge-paths:{idea}:{}", role.dir())
}

/// Remember paths a bridge command wrote outside the role's allowlist (e.g. the contents of an
/// imported `.unitypackage`, blockout textures) so the post-turn sweep and the merge gate keep
/// them. Only `Assets/` paths are recorded; nested files are widened to their folder, files at
/// the `Assets/` root stay exact.
pub fn record_bridge_paths(db: &crate::db::Db, idea: &str, role: Role, paths: &[String]) -> anyhow::Result<usize> {
    let key = bridge_key(idea, role);
    let mut set: std::collections::BTreeSet<String> =
        db.meta_get(&key)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
    let before = set.len();
    for p in paths {
        let p = p.replace('\\', "/");
        let p = p.trim_end_matches('/');
        if !p.starts_with("Assets/") || p.split('/').any(|c| c == ".." || c.is_empty()) {
            continue;
        }
        match p.rsplit_once('/') {
            Some((dir, _)) if dir != "Assets" => set.insert(dir.to_owned()),
            _ => set.insert(p.to_owned()),
        };
    }
    db.meta_set(&key, &serde_json::to_string(&set)?)?;
    Ok(set.len() - before)
}

/// Restrict the cutscene merge exception to the reviewed generated folder
/// and the single scene Unity actually saved, even in a shared Scenes folder.
pub fn record_cutscene_build(
    db: &crate::db::Db,
    idea: &str,
    role: Role,
    plan: &crate::cutscene::CutscenePlan,
    saved_scene: Option<&str>,
) -> anyhow::Result<()> {
    let key = bridge_key(idea, role);
    let mut set: std::collections::BTreeSet<String> =
        db.meta_get(&key)?.map(|v| serde_json::from_str(&v)).transpose()?.unwrap_or_default();
    let directory = &plan.asset_dir;
    anyhow::ensure!(directory == &format!("Assets/_Project/Cutscenes/{}", plan.name)
        && !matches!(plan.name.as_str(), "" | "." | "..") && !plan.name.contains(['/', '\\']),
        "Unexpected cutscene output folder.");
    set.insert(directory.clone());
    if let Some(path) = saved_scene {
        anyhow::ensure!(path.starts_with("Assets/") && path.ends_with(".unity") && !path.contains('\\')
            && path.split('/').all(|c| !matches!(c, "" | "." | "..")), "Unexpected saved scene path.");
        set.insert(path.into());
    }
    db.meta_set(&key, &serde_json::to_string(&set)?)?;
    Ok(())
}

/// Paths recorded by [`record_bridge_paths`].
pub fn bridge_paths(db: &crate::db::Db, idea: &str, role: Role) -> Vec<String> {
    db.meta_get(&bridge_key(idea, role)).ok().flatten().and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default()
}

pub fn gate_allows(guard: &crate::guard::WriteGuard, _idea: &str, accepted_dirs: &[String], f: &str) -> bool {
    let role = guard.role;
    // Tier-2 assets the studio itself imported for this role (+ their .meta / sidecars), and
    // paths the Unity bridge wrote for it (see [`record_bridge_paths`]).
    if accepted_dirs.iter().any(|d| {
        let d = d.trim_end_matches('/');
        f == d || f.strip_suffix(".meta") == Some(d) || f.starts_with(&format!("{d}/"))
    }) {
        return true;
    }
    let unity_tools = role.tools().iter().any(|t| t.starts_with("unity_"));
    // .meta files Unity (or the studio's deterministic GUID pass) writes next to files the role may own
    if f.starts_with("Assets/") && f.ends_with(".meta") {
        let owner = f.trim_end_matches(".meta");
        if unity_tools || guard.check_rel(owner).is_allowed() || owner.ends_with('/') || !owner.contains('.') {
            return true;
        }
    }
    // assets created through the bridge (create_asset/material/animator, prefab_wire)
    if unity_tools && f.starts_with("Assets/_Project/") && crate::guard::is_raw_unity_yaml(f) {
        return true;
    }
    // project-level settings changed through the Editor (setup_project, package_add) and
    // Addressables' settings/groups (written by the Addressables editor API, never by hand)
    if role == Role::UnitySystems && (f.starts_with("ProjectSettings/") || f == "Packages/packages-lock.json" || f.starts_with("Assets/AddressableAssetsData/")) {
        return true;
    }
    guard.check_rel(f).is_allowed()
}

#[derive(Debug, Clone, Serialize)]
pub struct PrRequest {
    pub title: String,
    pub body: String,
    pub head: String,
    pub base: String,
}

/// Push the integration branch and open a PR/MR. Outward-facing: only called
/// on an explicit user action (or `auto_open_pr = true`).
pub(crate) fn open_pr(repo: &Path, forge: Forge, pr: &PrRequest, commit:&str, base:&str) -> Result<String> {
    let remote=|name:&str|->Result<String>{Ok(worktree::git(repo,&["ls-remote","--refs","origin",&format!("refs/heads/{name}")])?.split_whitespace().next().context("Missing remote branch")?.to_owned())};
    anyhow::ensure!(remote(&pr.base)?==base,"Remote destination changed. Revalidate before opening a verified PR.");
    worktree::git(repo,&["push","origin",&format!("{commit}:refs/heads/{}",pr.head)])?;
    anyhow::ensure!(remote(&pr.head)?==commit && remote(&pr.base)?==base,"Remote candidate changed. Recheck the PR.");
    let body_file = repo.join(".gamedev-studio").join("pr-body.md");
    std::fs::create_dir_all(body_file.parent().unwrap())?;
    std::fs::write(&body_file, &pr.body)?;
    let body_path = body_file.to_string_lossy().into_owned();
    let out = match forge {
        Forge::Github => run(
            studio_proc::Tool::Gh,
            repo,
            &["pr", "create", "--base", &pr.base, "--head", &pr.head, "--title", &pr.title, "--body-file", &body_path],
        )?,
        Forge::Gitlab => run(
            studio_proc::Tool::Glab,
            repo,
            &["mr", "create", "--source-branch", &pr.head, "--target-branch", &pr.base, "--title", &pr.title, "--description", &pr.body, "--yes"],
        )?,
        _ => bail!("no forge configured"),
    };
    Ok(out.lines().rev().find(|l| l.starts_with("http")).unwrap_or(out.trim()).to_owned())
}

pub fn default_branch(repo: &Path) -> String {
    worktree::git(repo, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"])
        .ok()
        .map(|s| s.trim().trim_start_matches("origin/").to_owned())
        .filter(|s| !s.is_empty())
        .or_else(|| worktree::git(repo, &["rev-parse", "--abbrev-ref", "HEAD"]).ok().map(|s| s.trim().to_owned()))
        .unwrap_or_else(|| "main".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_only_generated_project_inputs_and_keep_project_identity() -> Result<()> {
        use crate::worktree::{git,commit_all,tests::init_repo};
        let dir=init_repo();
        let root=dir.path();
        let file="Assets/_Project/Scripts/A.cs.meta";
        let notes=".gamedev-agent/qa-telemetry/MEMORY.md";
        std::fs::create_dir_all(root.join(notes).parent().unwrap())?;
        std::fs::write(root.join(notes),"## Journal\n- original\n")?;
        commit_all(root,"setup")?;
        git(root,&["checkout","-qb","candidate"])?;
        let save=|name:&str,c:char|->Result<()>{
            std::fs::write(root.join(file),format!("fileFormatVersion: 2\nguid: {}\n",c.to_string().repeat(32)))?;
            std::fs::write(root.join(notes),format!("## Journal\n- original\n- {name}\n"))?;
            commit_all(root,name)?;
            Ok(())
        };
        save("candidate",'a')?;
        git(root,&["checkout","-q","main"])?;
        save("project",'b')?;
        let repo=git2::Repository::open(root)?;
        let parent=repo.revparse_single("candidate")?.peel_to_commit()?;
        let incoming=repo.head()?.peel_to_commit()?;
        let paths=vec![notes.to_string(),file.to_string()];
        let merged=generated_candidate(root,&repo,&parent,&incoming,&paths)?.unwrap();
        let tree=repo.find_commit(merged)?.tree()?;
        assert_eq!(tree.get_path(Path::new(file))?.id(),incoming.tree()?.get_path(Path::new(file))?.id());
        let text=repo.find_blob(tree.get_path(Path::new(notes))?.id())?;
        assert_eq!(text.content(),b"## Journal\n- original\n- project\n- candidate\n");
        assert_eq!(repo.head()?.peel_to_commit()?.id(),incoming.id());
        std::fs::write(root.join("Assets/link.txt"),"a".repeat(32))?;
        commit_all(root,"external reference")?;
        assert!(generated_candidate(root,&repo,&parent,&repo.head()?.peel_to_commit()?,&paths)?.is_none());
        Ok(())
    }

    #[test]
    fn parses_issue_json() {
        let gh = r#"[{"number":12,"title":"Grapple hook","body":"add it","labels":[{"name":"feature"}],"url":"https://github.com/o/r/issues/12"}]"#;
        let i = parse_gh_issues(gh).unwrap();
        assert_eq!(i[0].labels, vec!["feature"]);
        let gl = r#"[{"iid":3,"title":"Fix save","description":null,"labels":["bug"],"web_url":"https://gitlab.com/o/r/-/issues/3"}]"#;
        assert_eq!(parse_glab_issues(gl).unwrap()[0].number, 3);
    }

    #[test]
    fn cutscene_build_protects_sibling_scenes_and_skips_unsaved_scenes() {
        let db = crate::db::Db::open_in_memory().unwrap();
        let role = Role::AnimationRigging;
        let sc = crate::cutscene::parse("[[shot]]\nid='close'\nduration=2.0\nsubject='Pier/Lamp'\n").unwrap();
        let plan = crate::cutscene::plan(&sc, "pier").unwrap();
        let idea = "idea-0002-cut";
        let guard = crate::guard::WriteGuard::new(role, Some(idea));
        let scene = "Assets/SharedScenes/Intro.unity";
        record_cutscene_build(&db, idea, role, &plan, None).unwrap();
        assert_eq!(bridge_paths(&db, idea, role), vec![plan.asset_dir.clone()]);
        record_cutscene_build(&db, idea, role, &plan, Some(scene)).unwrap();
        let paths = bridge_paths(&db, idea, role);
        for file in [scene, &format!("{scene}.meta"), &plan.timeline_path] {
            assert!(gate_allows(&guard, idea, &paths, file));
        }
        assert!(!gate_allows(&guard, idea, &paths, "Assets/SharedScenes/Other.unity"));
        assert!(record_cutscene_build(&db, idea, role, &plan, Some("Assets/../Other.unity")).is_err());
        assert_eq!(paths, bridge_paths(&db, idea, role));
    }

    #[test]
    fn bridge_paths_widen_the_gate_narrowly() {
        let db = crate::db::Db::open_in_memory().unwrap();
        let idea = "idea-0002-pack";
        let paths = vec![
            "Assets/PolygonCity/Models/Car.fbx".to_string(),
            "Assets/PolygonCity/Models/Car.fbx.meta".to_string(),
            "Assets/readme.txt".to_string(),
            "Assets/../ProjectSettings/x.asset".to_string(),
            "Packages/manifest.json".to_string(),
        ];
        assert_eq!(record_bridge_paths(&db, idea, Role::UnitySystems, &paths).unwrap(), 2);
        let dirs = bridge_paths(&db, idea, Role::UnitySystems);
        assert_eq!(dirs, vec!["Assets/PolygonCity/Models".to_string(), "Assets/readme.txt".to_string()]);
        assert!(bridge_paths(&db, idea, Role::QaTelemetry).is_empty(), "per role");
        let guard = crate::guard::WriteGuard::new(Role::UnitySystems, Some(idea));
        assert!(gate_allows(&guard, idea, &dirs, "Assets/PolygonCity/Models/Car.fbx"));
        assert!(gate_allows(&guard, idea, &dirs, "Assets/readme.txt.meta"));
        assert!(!gate_allows(&guard, idea, &dirs, "Assets/readme.txt.bak"));
        assert!(!gate_allows(&guard, idea, &dirs, "Assets/PolygonCity/Editor/Evil.cs"), "siblings of the recorded folder stay gated");
    }

    #[test]
    fn saved_repair_requires_pinned_bytes_and_unmodified_history() {
        let repo = crate::worktree::tests::init_repo();
        let mgr = WorktreeManager::new(repo.path());
        let qa = mgr.ensure(Role::QaTelemetry, "idea-0001-repair").unwrap();
        let archive = format!("Packages/{}", crate::capabilities::JOLT_ARCHIVE);
        for root in [repo.path(), qa.path.as_path()] {
            std::fs::create_dir_all(root.join("Packages")).unwrap();
            std::fs::write(root.join(&archive), b"saved archive").unwrap();
            std::fs::write(root.join("Packages/manifest.json"), b"saved manifest").unwrap();
            worktree::commit_all(root, if root == repo.path() { "save" } else { worktree::PACKAGE_REPAIR_MESSAGE }).unwrap();
        }
        assert!(saved_package_copy(&qa.path, "main", &archive).unwrap());
        assert!(saved_package_copy(&qa.path, "main", "Packages/manifest.json").unwrap());
        assert!(!saved_package_copy(&qa.path, "main", "Packages/other.tgz").unwrap());
        std::fs::write(qa.path.join(&archive), b"replacement").unwrap();
        worktree::commit_all(&qa.path, worktree::PACKAGE_REPAIR_MESSAGE).unwrap();
        assert!(!saved_package_copy(&qa.path, "main", &archive).unwrap());
        std::fs::write(qa.path.join(&archive), b"saved archive").unwrap();
        worktree::commit_all(&qa.path, "restore").unwrap();
        assert!(!saved_package_copy(&qa.path, "main", &archive).unwrap());
    }

    #[test]
    fn merge_queue_with_gate() {
        let repo = crate::worktree::tests::init_repo();
        let mgr = WorktreeManager::new(repo.path());
        let idea = "idea-0001-x";
        let sys = mgr.ensure(Role::UnitySystems, idea).unwrap();
        std::fs::write(sys.path.join("Assets/_Project/Scripts/X.cs"), "class X{}").unwrap();
        worktree::commit_all(&sys.path, "x").unwrap();
        let model = mgr.ensure(Role::Modeling3d, idea).unwrap();
        // a modeling branch that sneaks in a script → blocked by the merge gate
        std::fs::write(model.path.join("Assets/_Project/Scripts/Evil.cs"), "class Evil{}").unwrap();
        worktree::commit_all(&model.path, "evil").unwrap();
        // QA merges systems' branch, then adds its own test: the merged script must not count against QA
        let qa = mgr.ensure(Role::QaTelemetry, idea).unwrap();
        worktree::merge_branch(&qa.path, &sys.branch, "deps").unwrap();
        std::fs::create_dir_all(qa.path.join("Assets/_Project/Tests/PlayMode")).unwrap();
        std::fs::write(qa.path.join("Assets/_Project/Tests/PlayMode/XTests.cs"), "class XTests{}").unwrap();
        worktree::commit_all(&qa.path, "qa").unwrap();
        assert_eq!(own_changes(&qa.path, "main").unwrap(), vec!["Assets/_Project/Tests/PlayMode/XTests.cs"]);
        let r = run_merge_queue(&mgr, idea, &[Role::UnitySystems, Role::Modeling3d, Role::QaTelemetry], "main", &Default::default()).unwrap();
        assert_eq!(r.merged, vec!["studio/idea-0001-x/unity-systems", "studio/idea-0001-x/qa-telemetry"]);
        assert_eq!(r.gate_violations, vec!["3d-modeling: Assets/_Project/Scripts/Evil.cs"]);
        let g = crate::guard::WriteGuard::new(Role::UnitySystems, Some(idea));
        assert!(gate_allows(&g, idea, &[], "Assets/_Project/Scripts/X.cs.meta"));
        assert!(gate_allows(&g, idea, &[], "Assets/_Project/Prefabs/Hook.prefab"));
        assert!(gate_allows(&g, idea, &[], "ProjectSettings/ProjectSettings.asset"));
        assert!(!gate_allows(&g, idea, &[], "Docs/GDD.md"));
        let m = crate::guard::WriteGuard::new(Role::Modeling3d, Some(idea));
        assert!(!gate_allows(&m, idea, &[], "Assets/_Project/Prefabs/Hook.prefab"), "no YAML for roles without Unity tools");
        assert!(!gate_allows(&m, idea, &[], "Assets/_Project/Art/Models/idea-0001-x/x.fbx"), "only recorded imports");
        let dirs = vec!["Assets/_Project/Art/Models/idea-0001-x".to_string()];
        assert!(gate_allows(&m, idea, &dirs, "Assets/_Project/Art/Models/idea-0001-x/x.fbx"));
        assert!(gate_allows(&m, idea, &dirs, "Assets/_Project/Art/Models/idea-0001-x/x.fbx.meta"));
        let integ = mgr.ensure_integration(idea).unwrap();
        assert!(integ.path.join("Assets/_Project/Scripts/X.cs").exists());
        assert!(!integ.path.join("Assets/_Project/Scripts/Evil.cs").exists());
    }
}
