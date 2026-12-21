//! Inverse of snapshot()'s ordered merge construction, without creating Git objects.
use anyhow::{ensure, Context, Result};
use git2::{Oid, Repository};

pub(super) fn exact(value: &str) -> Result<Oid> {
    let id = Oid::from_str(value).context("Invalid commit in the saved receipt.")?;
    ensure!(
        !id.is_zero() && id.to_string() == value,
        "Expected a full commit identity."
    );
    Ok(id)
}

pub(super) fn includes(repo: &Repository, tip: Oid, source: Oid) -> Result<bool> {
    repo.find_commit(source)
        .context("Recorded dependency commit is missing.")?;
    Ok(tip == source || repo.graph_descendant_of(tip, source)?)
}

pub(super) fn composition(
    repo: &Repository,
    base: &str,
    snapshot: &str,
    parents: &[(&str, &str)],
) -> Result<Vec<String>> {
    let base = exact(base)?;
    let snapshot = exact(snapshot)?;
    repo.find_commit(base)
        .context("Plan base is missing from this repository.")?;
    // A merge combines the previous snapshot with one declared predecessor.
    // Already-included inputs add no commit. Bound walking by the real edge count.
    let mut chain = vec![];
    let mut cursor = snapshot;
    while cursor != base {
        ensure!(
            chain.len() < parents.len(),
            "The snapshot has unexpected history."
        );
        let next = repo
            .find_commit(cursor)
            .context("A snapshot commit is missing.")?;
        ensure!(
            next.parent_count() == 2,
            "An input merge has unexpected parents."
        );
        chain.push((cursor, next.parent_id(1)?));
        cursor = next.parent_id(0)?;
    }
    let mut lines = vec![];
    for &(task, pin) in parents {
        let source = exact(pin)?;
        if includes(repo, cursor, source)? {
            lines.push(format!("{task} · {source} already included in {cursor}"));
        } else {
            let (merge, incoming) = chain.pop().context("A required input was never merged.")?;
            ensure!(incoming == source, "Wrong input or merge order for {task}.");
            lines.push(format!("{task} · {source} merged as {merge}"));
            cursor = merge;
        }
    }
    ensure!(
        chain.is_empty() && cursor == snapshot,
        "The snapshot includes an undeclared merge."
    );
    if parents.is_empty() {
        lines.push("No task dependencies · uses the plan base directly".into());
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create(repo: &Repository, label: &str, parents: &[Oid]) -> Oid {
        let sig = git2::Signature::now("Test", "fixture@localhost").unwrap();
        let tree = repo.treebuilder(None).unwrap().write().unwrap();
        let commits = parents
            .iter()
            .map(|id| repo.find_commit(*id).unwrap())
            .collect::<Vec<_>>();
        repo.commit(
            None,
            &sig,
            &sig,
            label,
            &repo.find_tree(tree).unwrap(),
            &commits.iter().collect::<Vec<_>>(),
        )
        .unwrap()
    }

    #[test]
    fn actual_parent_pairs_distinguish_redundant_and_merged_inputs_without_writes() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = Repository::init_bare(tmp.path()).unwrap();
        let base = create(&repo, "base", &[]);
        let core = create(&repo, "core", &[base]);
        let props = create(&repo, "props", &[core]);
        let lights = create(&repo, "lighting", &[base]);
        let first = create(&repo, "bring in props", &[base, props]);
        let last = create(&repo, "bring in lights", &[first, lights]);
        let count = || {
            let mut n = 0;
            repo.odb()
                .unwrap()
                .foreach(|_| {
                    n += 1;
                    true
                })
                .unwrap();
            n
        };
        let before = count();
        let pins = [
            ("props", props.to_string()),
            ("core", core.to_string()),
            ("lighting", lights.to_string()),
        ];
        let inputs = pins.each_ref().map(|(k, v)| (*k, v.as_str()));
        let lines = composition(&repo, &base.to_string(), &last.to_string(), &inputs).unwrap();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].ends_with(&format!("merged as {first}")));
        assert!(lines[1].ends_with(&format!("already included in {first}")));
        assert!(lines[2].ends_with(&format!("merged as {last}")));
        let check = |id: Oid, inputs: &[(&str, &str)]| {
            composition(&repo, &base.to_string(), &id.to_string(), inputs)
        };
        assert!(check(base, &[]).is_ok());
        assert!(check(last, &inputs[..2]).is_err());
        assert!(check(first, &inputs).is_err());
        assert!(check(last, &[inputs[2], inputs[0], inputs[1]]).is_err());
        assert!(check(core, &inputs).is_err());
        assert!(check(base, &inputs).is_err());
        assert!(check(last, &[]).is_err());
        assert!(repo.references().unwrap().next().is_none());
        assert_eq!(count(), before);
    }

    #[test]
    fn shortened_zero_or_noncanonical_ids_cannot_support_a_positive_result() {
        let id = "123abc".repeat(6) + "1234";
        assert!(exact(&id).is_ok());
        assert!(exact(&id[..9]).is_err());
        assert!(exact(&id.to_uppercase()).is_err());
        assert!(exact(&"0".repeat(40)).is_err());
    }
}
