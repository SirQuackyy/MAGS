//! A combined diff may list another role's journal even when the scheduler
//! only interleaved existing entries. Require a lossless union at every
//! first-parent edit, and an exact final match with the owning role.
use anyhow::{ensure, Result};
use git2::{Commit, Repository};
use std::{collections::BTreeMap, path::Path};

fn read(repo: &Repository, c: &Commit, path: &str) -> Result<BTreeMap<String, usize>> {
    let entry = c.tree()?.get_path(Path::new(path))?;
    ensure!(entry.filemode() == 0o100644, "Unexpected journal mode");
    let blob = repo.find_blob(entry.id())?;
    ensure!(
        blob.size() <= 4_194_304 && !blob.is_binary(),
        "Invalid journal"
    );
    let mut lines = BTreeMap::new();
    for line in std::str::from_utf8(blob.content())?.split_inclusive('\n') {
        *lines.entry(line.to_string()).or_insert(0) += 1;
    }
    Ok(lines)
}
pub fn inherited(wt: &Path, base: &str, idea: &str, path: &str) -> Result<bool> {
    let Some(owner) = crate::roles::ALL_ROLES
        .iter()
        .find(|r| path == format!(".gamedev-agent/{}/MEMORY.md", r.dir()))
    else {
        return Ok(false);
    };
    let repo = Repository::open(wt)?;
    let tip = repo.head()?.peel_to_commit()?;
    let owned = repo
        .find_reference(&format!(
            "refs/heads/{}",
            crate::worktree::role_branch(idea, *owner)
        ))?
        .peel_to_commit()?;
    let entry = |c: &Commit| -> Result<_> {
        let e = c.tree()?.get_path(Path::new(path))?;
        Ok((e.id(), e.filemode()))
    };
    if entry(&tip)? != entry(&owned)? {
        return Ok(false);
    }
    let mut walk = repo.revwalk()?;
    walk.simplify_first_parent()?;
    walk.push(tip.id())?;
    walk.hide(base.parse()?)?;
    let mut inherited = false;
    for oid in walk {
        let commit = repo.find_commit(oid?)?;
        let first = commit.parent(0)?;
        if entry(&commit)? == entry(&first)? {
            continue;
        }
        if commit.parent_count() != 2 {
            return Ok(false);
        }
        let other = commit.parent(1)?;
        if entry(&commit)? == entry(&other)? {
            continue;
        }
        let mut union = read(&repo, &first, path)?;
        for (line, count) in read(&repo, &other, path)? {
            let n = union.entry(line).or_default();
            *n = (*n).max(count);
        }
        if read(&repo, &commit, path)? != union {
            return Ok(false);
        }
        inherited = true;
    }
    Ok(inherited)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::{git, role_branch};
    #[test]
    fn inherited_journal_requires_owner_tip_and_no_invented_or_lost_lines() -> Result<()> {
        let dir = crate::worktree::tests::init_repo();
        let wt = dir.path();
        let path = ".gamedev-agent/unity-systems/MEMORY.md";
        std::fs::create_dir_all(wt.join(path).parent().unwrap())?;
        let save = |s: &str, parents: &[&str]| -> Result<String> {
            std::fs::write(wt.join(path), s)?;
            git(wt, &["add", "--", path])?;
            let tree = git(wt, &["write-tree"])?;
            let mut args = vec!["commit-tree", tree.trim(), "-m", "notes"];
            for p in parents {
                args.extend(["-p", p]);
            }
            Ok(git(wt, &args)?.trim().into())
        };
        let initial = git(wt, &["rev-parse", "HEAD"])?;
        let base = save("shared\n", &[initial.trim()])?;
        let left = save("shared\nleft\n", &[&base])?;
        let right = save("shared\nright\n", &[&base])?;
        let owner = role_branch("test", crate::roles::Role::UnitySystems);
        let owner_ref = format!("refs/heads/{owner}");
        let valid = save("shared\nleft\nright\n", &[&left, &right])?;
        for (text, expected) in [
            ("shared\nleft\nright\n", true),
            ("shared\nleft\nright\nextra\n", false),
            ("left\nright\n", false),
        ] {
            let merged = save(text, &[&left, &right])?;
            git(wt, &["update-ref", "HEAD", &merged])?;
            git(wt, &["update-ref", &owner_ref, &merged])?;
            // Starting at left, only the lossless merge is inherited.
            assert_eq!(inherited(wt, &left, "test", path)?, expected);
            // Including the earlier direct foreign edit must fail.
            assert!(!inherited(wt, &base, "test", path)?);
        }
        git(wt, &["update-ref", "HEAD", &valid])?;
        git(wt, &["update-ref", &owner_ref, &right])?;
        assert!(!inherited(wt, &left, "test", path)?);
        assert!(!inherited(wt, &base, "test", "Assets/Foo.cs")?);
        Ok(())
    }
}
