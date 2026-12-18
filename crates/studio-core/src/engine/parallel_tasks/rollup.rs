//! Replaying the inputs of a completed join can rediscover a conflict the
//! downstream task already resolved. Keep every input check, the ordinary
//! merge path and the final candidate validation.
use super::*;
use git2::{Oid, Repository};
use std::collections::BTreeMap;

type Delivery = (Role, String, String);

/// Legacy QA can consume both the individual tasks and their integrated result.
/// Reorder only after all checkpoints have been verified and only on an
/// untouched base. Shared role checkouts keep their original resume semantics.
pub(in crate::engine) fn prefer_integrated_input(
    wt: &Path,
    inputs: &mut [(&str, String, bool)],
) -> Result<()> {
    if inputs.len() < 3 || inputs.iter().any(|(_, _, shared)| *shared) {
        return Ok(());
    }
    let repo = Repository::open(wt)?;
    let head = repo.head()?.peel_to_commit()?.id();
    let join = Oid::from_str(&inputs.last().unwrap().1)?;
    if repo.state() != git2::RepositoryState::Clean
        || (join != head && !repo.graph_descendant_of(join, head)?)
        || !worktree::git(wt, &["status", "--porcelain", "--untracked-files=all"])?.is_empty()
    {
        return Ok(());
    }
    for (_, pin, _) in &inputs[..inputs.len() - 1] {
        let input = Oid::from_str(pin)?;
        if input != join && !repo.graph_descendant_of(join, input)? {
            return Ok(());
        }
    }
    inputs.rotate_right(1);
    Ok(())
}

pub(super) fn prefer_join(root: &Path, idea: &str, verified: &mut [Delivery]) -> Result<()> {
    if verified.len() < 3 {
        return Ok(());
    }
    let repo = Repository::open(root)?;
    let mut by_role = BTreeMap::<Role, Vec<usize>>::new();
    for (i, (role, _, _)) in verified.iter().enumerate() {
        by_role.entry(*role).or_default().push(i);
    }
    for (role, slots) in by_role {
        if slots.len() < 3 {
            continue;
        }
        let last = *slots.last().unwrap();
        let join = Oid::from_str(&verified[last].2)?;
        let mut covered = true;
        for &i in &slots[..slots.len() - 1] {
            let input = Oid::from_str(&verified[i].2)?;
            if input != join && !repo.graph_descendant_of(join, input)? {
                covered = false;
                break;
            }
        }
        if !covered {
            continue;
        }
        // An interrupted rollup may have a synthetic merge with the exact tree
        // of a verified input. Never reorder around independent role edits.
        let branch = format!("refs/heads/{}", worktree::role_branch(idea, role));
        match repo.refname_to_id(&branch) {
            Ok(head) if head != join && !repo.graph_descendant_of(join, head)? => {
                let current = repo.find_commit(head)?;
                if current.parent_count() != 2 {
                    continue;
                }
                let incoming = current.parent(1)?;
                let id = incoming.id().to_string();
                if !slots.iter().any(|&i| verified[i].2 == id)
                    || current.tree_id() != incoming.tree_id()
                {
                    continue;
                }
            }
            Ok(_) => {}
            Err(e) if e.code() == git2::ErrorCode::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        // Keep unrelated roles in their original positions. All inputs still
        // pass through the normal merge path, typically as already up to date.
        for pair in slots.windows(2).rev() {
            verified.swap(pair[0], pair[1]);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::{commit_all, git, merge_branch, MergeOutcome};

    #[test]
    fn legacy_inputs_require_coverage_and_an_untouched_consumer() -> Result<()> {
        let dir = worktree::tests::init_repo();
        let root = dir.path();
        let path = root.join("Assets/_Project/Scripts/A.cs");
        git(root, &["checkout", "-b", "producer"])?;
        let mut rows = vec![];
        for dep in ["one", "two", "integrated"] {
            fs::write(&path, dep)?;
            rows.push((dep, commit_all(root, dep)?.unwrap(), false));
        }
        git(root, &["checkout", "main"])?;
        let mut shared = rows.clone();
        shared[0].2 = true;
        prefer_integrated_input(root, &mut shared)?;
        assert_eq!(shared[0].0, "one");
        let mut uncovered = rows.clone();
        uncovered.swap(1, 2);
        prefer_integrated_input(root, &mut uncovered)?;
        assert_eq!(uncovered[0].0, "one");
        let mut fresh = rows.clone();
        prefer_integrated_input(root, &mut fresh)?;
        assert_eq!(
            fresh.iter().map(|item| item.0).collect::<Vec<_>>(),
            ["integrated", "one", "two"]
        );
        fs::write(&path, "independent QA edit")?;
        prefer_integrated_input(root, &mut rows)?;
        assert_eq!(rows[0].0, "one");
        commit_all(root, "independent")?;
        prefer_integrated_input(root, &mut rows)?;
        assert_eq!(rows[0].0, "one");
        Ok(())
    }

    #[test]
    fn audited_join_preserves_the_resolution_across_a_partial_rollup() -> Result<()> {
        let dir = worktree::tests::init_repo();
        let root = dir.path();
        git(root, &["config", "user.name", "Tests"])?;
        git(root, &["config", "user.email", "t@localhost"])?;
        let role = Role::UnitySystems;
        let name = worktree::role_branch("idea", role);
        let path = root.join("Assets/_Project/Scripts/A.cs");
        let mut rows = vec![];
        for (name, content) in [("first", "class Left {}"), ("second", "class Right {}")] {
            git(root, &["checkout", "-b", name, "main"])?;
            fs::write(&path, content)?;
            rows.push((role, name.into(), commit_all(root, name)?.unwrap()));
        }
        git(root, &["checkout", "-b", "join", "first"])?;
        assert!(git(root, &["merge", "--no-commit", "second"]).is_err());
        fs::write(&path, "class Final {}")?;
        git(root, &["add", "--", "Assets/_Project/Scripts/A.cs"])?;
        git(root, &["commit", "-m", "resolved"])?;
        let join = git(root, &["rev-parse", "HEAD"])?.trim().to_owned();
        rows.push((role, "join".into(), join.clone()));
        git(root, &["checkout", "-b", &name, "main"])?;
        merge_branch(root, "first", "partial")?;
        assert!(matches!(
            merge_branch(root, "second", "old order")?,
            MergeOutcome::Conflict(_)
        ));
        let mut independent = rows.clone();
        independent.swap(1, 2);
        let original = independent.clone();
        prefer_join(root, "idea", &mut independent)?;
        assert_eq!(independent, original);
        let mut other_role = rows.clone();
        other_role[2].0 = Role::QaTelemetry;
        prefer_join(root, "idea", &mut other_role)?;
        assert_eq!(other_role[0].1, "first");
        prefer_join(root, "idea", &mut rows)?;
        assert_eq!(rows[0].1, "join");
        for (_, task, head) in &rows {
            assert!(!matches!(
                merge_branch(root, head, task)?,
                MergeOutcome::Conflict(_)
            ));
        }
        assert_eq!(fs::read_to_string(path)?, "class Final {}");
        assert_eq!(
            git(root, &["rev-parse", "HEAD^{tree}"])?,
            git(root, &["rev-parse", "join^{tree}"])?
        );
        Ok(())
    }
}
