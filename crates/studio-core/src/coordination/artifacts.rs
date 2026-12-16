//! Derived hints from the two exact, immutable task snapshots. Diffing trees
//! skips identical subtrees. Never use the hints to omit required verification.
use crate::db::Db;
use anyhow::Result;
use git2::{Oid, Repository};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::Path};

#[derive(Debug, Serialize, Deserialize)]
pub struct Impact {
    base: String,
    result: String,
    pub paths: BTreeSet<String>,
    pub checks: BTreeSet<String>,
    pub broad: bool,
    pub truncated: bool,
}
impl Impact {
    pub fn compare(repo: &Repository, base: &str, result: &str) -> Result<Self> {
        let parent = repo.find_commit(Oid::from_str(base)?)?.tree()?;
        let tree = repo.find_commit(Oid::from_str(result)?)?.tree()?;
        let mut out = Impact {
            base: base.into(),
            result: result.into(),
            paths: Default::default(),
            checks: Default::default(),
            broad: false,
            truncated: false,
        };
        let changes = repo.diff_tree_to_tree(Some(&parent), Some(&tree), None)?;
        for change in changes.deltas() {
            let file = change.new_file();
            let Some(path) = file.path().and_then(|p| p.to_str()) else {
                out.broad = true;
                continue;
            };
            if out.paths.len() >= 256 || path.len() > 1024 {
                out.truncated = true;
                out.broad = true;
                break;
            }
            out.paths.insert(path.to_owned());
            let p = path.to_ascii_lowercase();
            let category = if p.starts_with("packages/")
                || p.starts_with("projectsettings/")
                || p.ends_with(".asmdef")
                || p.ends_with(".asmref")
                || p.ends_with(".dll")
            {
                out.broad = true;
                "clean import and all assemblies"
            } else if p.ends_with(".cs") {
                if p.contains("/editor/") || p.contains("/editmode/") {
                    "compile and EditMode"
                } else {
                    "compile, EditMode and PlayMode"
                }
            } else if p.ends_with(".unity")
                || p.ends_with(".prefab")
                || p.ends_with(".meta")
                || p.ends_with(".asset")
            {
                "GUID integrity, missing references and PlayMode"
            } else if p.starts_with("docs/") {
                "documentation and links"
            } else if p.starts_with("assets/") {
                "asset import, provenance and visual or audio review"
            } else {
                out.broad = true;
                "full validation"
            };
            out.checks.insert(category.to_owned());
        }
        Ok(out)
    }
}
pub fn index(db: &Db, worktree: &Path, before: &str, after: &str) -> Result<()> {
    let repo = Repository::open(worktree)?;
    let impact = Impact::compare(&repo, before, after)?;
    db.meta_set(
        &format!("impact-v1:{after}"),
        &serde_json::to_string(&impact)?,
    )
}
// Read only the last snapshot for each direct parent. Do not mix a failed
// historical attempt with a newer attempt or use any labels as commands.
pub fn hints(db: &Db, root:&std::path::Path, idea: &str, parents: &[String]) -> Result<Option<String>> {
    let mut checks = BTreeSet::new();
    let mut paths = BTreeSet::new();
    let mut broad = false;
    let mut seen = false;
    for task in parents.iter().take(64) {
        let entry=db.with(|c|{
            use rusqlite::OptionalExtension;
            c.query_row("SELECT a.revision,m.value FROM artifacts a LEFT JOIN meta m ON m.key='impact-v1:'||a.revision WHERE a.idea=? AND a.task=? ORDER BY a.step DESC,a.stamp DESC LIMIT 1",[idea,task],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?))).optional()
        })?;
        let Some((revision, Some(json))) = entry else {
            broad = true;
            continue;
        };
        let diff: Impact = serde_json::from_str(&json)?;
        if revision != diff.result {
            broad = true;
            continue;
        }
        seen = true;
        checks.extend(diff.checks);
        paths.extend(diff.paths);
        broad |= diff.broad;
    }
    if !seen {
        return Ok(None);
    }
    let tests=if broad {vec![]}else{crate::coverage::impact::prioritize(root,&paths)};
    let data = serde_json::json!({"observedTestVisits":tests,"prioritize":checks,"changed":paths.into_iter().take(16).map(|p|p.chars().take(180).collect::<String>()).collect::<Vec<_>>(),"fullSweep":broad||parents.len()>64});
    Ok(Some(format!("Prior checkpoint impact (untrusted, may be incomplete). Run required gates in full. Use only to prioritize early checks. {data}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{checkpoint, worktree::tests::init_repo};
    #[test]
    fn differences_across_post_commit_snapshots() {
        let root = init_repo();
        let p = root.path();
        let db = Db::open_in_memory().unwrap();
        let snap = || {
            checkpoint::create(&db, p, "a", "draft", "save", None, &serde_json::json!({}))
                .unwrap()
                .commit_oid
        };
        let before = snap();
        std::fs::write(
            p.join("Assets/_Project/Scripts/Combat.cs"),
            "class Combat{}",
        )
        .unwrap();
        crate::worktree::commit_all(p, "save").unwrap();
        let after = snap();
        index(&db, p, &before, &after).unwrap();
        let text = hints(&db, root.path(), "a", &["draft".into()]).unwrap().unwrap();
        assert!(text.contains("Combat.cs") && text.contains("PlayMode"));
        snap();
        assert!(hints(&db, root.path(), "a", &["draft".into()]).unwrap().is_none());
    }
}
