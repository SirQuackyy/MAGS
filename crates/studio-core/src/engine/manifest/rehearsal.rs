//! Private, disposable integration of verified task outputs. This ref never
//! feeds a task, approval, QA receipt or publication. Git's real merge remains
//! authoritative (attributes and custom drivers can produce different results).
use super::*;
use std::collections::BTreeSet;
fn simulate(
    repo: &Repository,
    base: Oid,
    tips: &[(String, Oid)],
) -> Result<(Oid, BTreeMap<String, BTreeSet<String>>)> {
    let mut cur = repo.find_commit(base)?;
    let mut conflicts = BTreeMap::new();
    let sig = git2::Signature::new("MAGS", "studio@localhost", &git2::Time::new(0, 0))?;
    for (task, id) in tips {
        if cur.id() == *id || repo.graph_descendant_of(cur.id(), *id)? {
            continue;
        }
        let next = repo.find_commit(*id)?;
        if repo.graph_descendant_of(*id, cur.id())? {
            cur = next;
            continue;
        }
        let mut merged = repo.merge_commits(&cur, &next, None)?;
        if merged.has_conflicts() {
            let set = conflicts.entry(task.clone()).or_insert_with(BTreeSet::new);
            for row in merged.conflicts()? {
                let row = row?;
                for file in [row.ancestor, row.our, row.their].into_iter().flatten() {
                    set.insert(String::from_utf8_lossy(&file.path).into_owned());
                }
            }
            continue;
        }
        let tree = repo.find_tree(merged.write_tree_to(repo)?)?;
        let oid = repo.commit(
            None,
            &sig,
            &sig,
            "Private task integration preview",
            &tree,
            &[&cur, &next],
        )?;
        cur = repo.find_commit(oid)?;
    }
    Ok((cur.id(), conflicts))
}
impl Studio {
    pub(super) fn rehearse(&self, id: &str) -> Result<()> {
        let key = planning::digest(&id)?;
        let dir = self.paths.studio_dir().join("preflight");
        std::fs::create_dir_all(&dir)?;
        let guard = std::fs::OpenOptions::new()
            .write(true)
            .read(true)
            .create(true)
            .truncate(false)
            .open(dir.join(format!("{key}.lock")))?;
        guard.lock()?;
        let Some(plan) = self.execution_plan(id)? else {
            return Ok(());
        };
        let repo = Repository::open(&self.paths.root)?;
        let name = format!("refs/mags/preflight/{key}");
        let old = match repo.refname_to_id(&name) {
            Ok(v) => Some(v),
            Err(e) if e.code() == git2::ErrorCode::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        let nodes = self.db.tasks(id)?.into_iter().map(|t| t.0).collect();
        let dag = Dag::from_nodes(nodes)?;
        let mut tips = vec![];
        let mut footprints = vec![];
        for task in dag.topo_order() {
            if dag.get(&task).is_some_and(|n| n.status == TaskStatus::Done) {
                if let Some(d) = self.delivery(id, &task)? {
                    footprints.push((task.clone(), self.overlap_footprint(&repo,&d)?));
                    tips.push((task, d.commit.parse()?))
                }
            }
        }
        let (head, conflicts) = simulate(&repo, plan.base.parse()?, &tips)?;
        ensure!(
            self.execution_plan(id)?.as_ref() == Some(&plan),
            "Plan changed during preview"
        );
        let mut pins = BTreeMap::new();
        for (t, oid) in &tips {
            ensure!(
                self.delivery(id, t)?
                    .is_some_and(|d| d.commit == oid.to_string()),
                "Changed output during preview"
            );
            pins.insert(t, oid.to_string());
        }
        let issues = project_graph::check(&self.paths.root, &plan.base, &head.to_string())
            .err()
            .map(|e| e.to_string());
        if let Some(before) = old {
            repo.reference_matching(&name, head, true, before, "refresh integration preview")?;
        } else {
            repo.reference(&name, head, false, "first integration preview")?;
        }
        let groups=overlap::groups(&footprints);
        let ordered=tips.iter().map(|(task,id)|(task,id.to_string())).collect::<Vec<_>>();
        let fingerprint=planning::digest(&("comparison-v1",&plan,&ordered,&conflicts,&groups,self.validation_version()?,self.config().unity))?;
        let status = json!({"fingerprint":fingerprint,"groups":groups,"preview":head.to_string(),"base":plan.base,"inputs":pins,"conflicts":conflicts,"validation":issues});
        self.db
            .meta_set(&format!("preflight-v1:{id}"), &status.to_string())?;
        if !conflicts.is_empty() || issues.is_some() {
            self.log(Level::Warn,"preflight",format!("{id} integration preview. Conflicts {conflicts:?}. Reference checks {issues:?}. Completed work is preserved."));
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dry_merge_keeps_dirty_checkout_and_reports_paths() -> Result<()> {
        let d = worktree::tests::init_repo();
        let root = d.path();
        let repo = Repository::open(root)?;
        let base = repo.head()?.target().unwrap();
        let mut tips = vec![];
        for (id, path) in [("first", "same"), ("second", "same"), ("third", "other")] {
            worktree::git(root, &["checkout", "-qb", id, &base.to_string()])?;
            std::fs::write(root.join(path), id)?;
            worktree::commit_all(root, id)?;
            tips.push((id.to_owned(), repo.head()?.target().unwrap()));
        }
        std::fs::write(root.join("other"), "unsaved")?;
        let (head, bad) = simulate(&repo, base, &tips)?;
        assert!(bad["second"].contains("same"));
        assert_eq!(bad.len(), 1);
        assert!(
            repo.graph_descendant_of(head, tips[0].1)?
                && repo.graph_descendant_of(head, tips[2].1)?
        );
        assert_eq!(repo.head()?.target(), Some(tips[2].1));
        assert_eq!(std::fs::read_to_string(root.join("other"))?, "unsaved");
        assert_eq!(simulate(&repo, base, &tips)?.0, head);
        Ok(())
    }
}
