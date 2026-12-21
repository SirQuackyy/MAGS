//! Retry one failed branch without rescheduling its failed siblings or a
//! join that still needs one of them. Plan and apply use the same snapshot.
use super::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[derive(Debug, Serialize)]
pub struct BranchRetry {
    pub revision: String,
    pub tasks: Vec<String>,
}

pub(crate) fn plan(c: &Connection, idea: &str, root: &str) -> Result<Option<BranchRetry>> {
    if !c.query_row(
        "SELECT EXISTS(SELECT 1 FROM ideas WHERE id=?1 AND gate='approved')
       AND NOT EXISTS(SELECT 1 FROM backlog WHERE idea_id=?1 AND status!='failed')
       AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-deleted:'||?1,'mags-cancelled:'||?1,
          'mags-pause:'||?1,'discarded:'||?1,'merge-blocked:'||?1,'mags-drain:'||?1,
          'main-merge-undone:'||?1,'merge-done:'||?1,'merge-recheck:'||?1)
          OR instr(key,'mags-pause:'||?1||'/')=1)",
        [idea],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(None);
    }
    let mut stmt=c.prepare("SELECT task_id,role,title,detail,deps,consumes,status,attempts,thread_id,summary,updated_ms,retries
        FROM tasks WHERE idea_id=? ORDER BY task_id")?;
    let rows = stmt
        .query_map([idea], |r| {
            Ok((
                task_from_row(r)?,
                r.get::<_, Option<String>>(8)?,
                r.get::<_, Option<String>>(9)?,
                r.get::<_, i64>(10)?,
                r.get::<_, i64>(11)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let nodes = || rows.iter().map(|r| &r.0);
    if nodes().any(|n| {
        !matches!(
            n.status,
            TaskStatus::Done | TaskStatus::Failed | TaskStatus::Cancelled
        )
    }) {
        return Ok(None);
    }
    let done: BTreeSet<_> = nodes()
        .filter(|n| n.status == TaskStatus::Done)
        .map(|n| n.id.as_str())
        .collect();
    if !nodes().any(|n| {
        n.id == root
            && n.status == TaskStatus::Failed
            && n.deps.iter().all(|d| done.contains(d.as_str()))
    }) {
        return Ok(None);
    }
    let mut selected = BTreeSet::from([root]);
    loop {
        let before = selected.len();
        for n in nodes().filter(|n| n.status == TaskStatus::Cancelled) {
            if n.deps.iter().any(|d| selected.contains(d.as_str()))
                && n.deps
                    .iter()
                    .all(|d| done.contains(d.as_str()) || selected.contains(d.as_str()))
            {
                selected.insert(&n.id);
            }
        }
        if before == selected.len() {
            break;
        }
    }
    let digest = Sha256::digest(serde_json::to_vec(&(
        idea,
        root,
        pause::revision(c, idea)?,
        &rows,
    ))?);
    Ok(Some(BranchRetry {
        revision: digest.iter().map(|v| format!("{v:02x}")).collect(),
        tasks: selected.into_iter().map(str::to_owned).collect(),
    }))
}
fn evidence_key(idea: &str, task: &str) -> String {
    format!("retry-evidence-v1:{idea}:{task}")
}
fn digest_id(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

impl Db {
    pub fn branch_retry_plan(&self, idea: &str, root: &str) -> Result<Option<BranchRetry>> {
        let mut c = self.conn.lock();
        let tx = c.transaction()?;
        let result = plan(&tx, idea, root)?;
        tx.commit()?;
        Ok(result)
    }
    pub fn retry_failed_branch(
        &self,
        idea: &str,
        task: &str,
        ticket: &str,
        revision: &str,
        evidence: Option<&str>,
    ) -> Result<usize> {
        self.retry_branch_impl(idea, task, ticket, revision, evidence, None)
    }

    /// Local operator command only. Advisory evidence never chooses a checkout.
    pub fn retry_retained(
        &self,
        repo: &git2::Repository,
        spec: &retained::RetainedSource,
        ticket: &str,
        revision: &str,
    ) -> Result<usize> {
        self.retry_branch_impl(
            &spec.idea,
            &spec.root,
            ticket,
            revision,
            None,
            Some((repo, spec)),
        )
    }

    fn retry_branch_impl(
        &self,
        idea: &str,
        task: &str,
        ticket: &str,
        revision: &str,
        evidence: Option<&str>,
        source: Option<(&git2::Repository, &retained::RetainedSource)>,
    ) -> Result<usize> {
        anyhow::ensure!(
            !ticket.is_empty() && evidence.is_none_or(digest_id),
            "Invalid retry ticket or evidence digest"
        );
        let mut c = self.conn.lock();
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let Some(p) = plan(&tx, idea, task)? else {
            return Ok(0);
        };
        if p.revision != revision
            || tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM meta WHERE key=?1)",
                [format!("mags-desktop-retry:{ticket}")],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Ok(0);
        }
        if let Some((repo, spec)) = source {
            anyhow::ensure!(
                p.tasks.iter().cloned().collect::<BTreeSet<_>>() == spec.tasks,
                "Retained source no longer matches the retry"
            );
            spec.verify(&tx, repo)?;
            for t in &spec.tasks {
                let raw: Option<String> = tx
                    .query_row(
                        "SELECT value FROM meta WHERE key=?",
                        [format!("inputs-v1:{idea}:{t}")],
                        |row| row.get(0),
                    )
                    .optional()?;
                let input = raw
                    .map(|s| serde_json::from_str::<serde_json::Value>(&s))
                    .transpose()?;
                anyhow::ensure!(
                    if t == task {
                        input.is_some_and(|v| {
                            v["snapshot"] == spec.prior && v.get("retained").is_none()
                        })
                    } else {
                        input.is_none()
                    },
                    "Previous task checkout changed"
                );
                anyhow::ensure!(
                    !tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM meta WHERE key=?)",
                        [format!("output-v1:{idea}:{t}")],
                        |row| row.get::<_, bool>(0)
                    )?,
                    "Task already sealed"
                );
            }
            tx.execute(
                "INSERT INTO meta(key,value) VALUES(?,?)",
                params![
                    retained::RetainedSource::key(idea),
                    serde_json::to_string(spec)?
                ],
            )?;
        }
        let changes=tx.execute("UPDATE tasks SET status='pending',retries=0,updated_ms=?2
          WHERE idea_id=?1 AND status IN ('failed','cancelled') AND task_id IN (SELECT value FROM json_each(?3))",
          params![idea,now_ms(),serde_json::to_string(&p.tasks)?])?;
        anyhow::ensure!(changes == p.tasks.len(), "Retry set changed");
        // Only an explicit, digest-bound reference can be handed to the next
        // attempt. It is advisory. Keep the original failure report intact.
        if let Some(hash) = evidence {
            tx.execute(
                "INSERT OR REPLACE INTO meta(key,value)
              SELECT ?1,json_object('digest',?2,'attempts',attempts,'report',summary)
              FROM tasks WHERE idea_id=?3 AND task_id=?4",
                params![evidence_key(idea, task), hash, idea, task],
            )?;
        } else {
            tx.execute("DELETE FROM meta WHERE key=?", [evidence_key(idea, task)])?;
        }
        Self::record_retry(&tx, idea, Some((ticket, revision)), changes)?;
        tx.commit()?;
        Ok(changes)
    }

    pub(crate) fn retry_evidence(&self, idea: &str, task: &str) -> Result<Option<String>> {
        let digest:Option<String>=self.with(|c|c.query_row(
          "SELECT json_extract(m.value,'$.digest') FROM tasks t JOIN meta m ON m.key=?1
           WHERE t.idea_id=?2 AND t.task_id=?3 AND t.status='running'
             AND t.attempts=json_extract(m.value,'$.attempts') AND t.summary IS json_extract(m.value,'$.report')",
          params![evidence_key(idea,task),idea,task],|r|r.get(0)).optional())?;
        Ok(digest.filter(|s| digest_id(s)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use TaskStatus::*;

    fn fixture() -> Result<(Db, String)> {
        let db = Db::open_in_memory()?;
        let idea = db.create_idea("Test", "retry", "full-feature", None)?;
        let sample = crate::blueprint::tests::sample().to_dag().unwrap();
        let nodes = [
            ("d", Done, vec![]),
            ("a", Failed, vec!["d"]),
            ("b", Failed, vec![]),
            ("child", Cancelled, vec!["a", "d"]),
            ("join", Cancelled, vec!["child", "b"]),
            ("leaf", Cancelled, vec!["join"]),
            ("other", Cancelled, vec![]),
        ]
        .into_iter()
        .map(|(id, status, deps)| {
            let mut node = sample.nodes().next().unwrap().clone();
            node.id = id.into();
            node.status = status;
            node.deps = deps.into_iter().map(str::to_owned).collect();
            node.consumes_assets.clear();
            node
        })
        .collect::<Vec<_>>();
        db.seed_fixture_tasks(&idea, &nodes)?;
        db.set_gate(&idea, GateState::Approved)?;
        db.set_task_summary(&idea, "a", "Existing failure")?;
        Ok((db, idea))
    }

    #[test]
    fn siblings_and_join_wait_for_every_input() -> Result<()> {
        let (db, id) = fixture()?;
        let p = db.branch_retry_plan(&id, "a")?.unwrap();
        assert_eq!(p.tasks, ["a", "child"]);
        assert_eq!(
            db.retry_failed_branch(&id, "a", "one", &p.revision, None)?,
            2
        );
        assert_eq!(db.pending_direct_retries()?, [id.clone()]);
        for (n, _, _) in db.tasks(&id)? {
            assert_eq!(
                n.status,
                match n.id.as_str() {
                    "d" => Done,
                    "b" => Failed,
                    "a" | "child" => Pending,
                    _ => Cancelled,
                }
            );
        }
        assert!(db.branch_retry_plan(&id, "b")?.is_none());
        db.with(|c| c.execute("UPDATE tasks SET status='done' WHERE status='pending'", []))?;
        let next = db.branch_retry_plan(&id, "b")?.unwrap();
        assert_eq!(next.tasks, ["b", "join", "leaf"]);
        assert_eq!(
            db.retry_failed_branch(&id, "b", "one", &next.revision, None)?,
            0
        );
        assert_eq!(
            db.retry_failed_branch(&id, "b", "two", &next.revision, None)?,
            3
        );
        Ok(())
    }

    #[test]
    fn stale_report_pause_and_incomplete_parent_are_ineligible() -> Result<()> {
        let (db, id) = fixture()?;
        let p = db.branch_retry_plan(&id, "a")?.unwrap();
        db.set_task_summary(&id, "a", "new report")?;
        assert_eq!(
            db.retry_failed_branch(&id, "a", "one", &p.revision, None)?,
            0
        );
        let key = format!("mags-pause:{id}/child");
        db.meta_set(&key, "1")?;
        assert!(db.branch_retry_plan(&id, "a")?.is_none());
        db.meta_delete(&key)?;
        db.set_task_status(&id, "d", Failed)?;
        assert!(db.branch_retry_plan(&id, "a")?.is_none());
        assert!(db.pending_direct_retries()?.is_empty());
        Ok(())
    }

    #[test]
    fn evidence_is_scoped_to_the_report_and_attempt() -> Result<()> {
        let (db, id) = fixture()?;
        let p = db.branch_retry_plan(&id, "a")?.unwrap();
        let hash = "c".repeat(64);
        assert!(db
            .retry_failed_branch(&id, "a", "one", &p.revision, Some("../bad"))
            .is_err());
        assert_eq!(
            db.retry_failed_branch(&id, "a", "one", &p.revision, Some(&hash))?,
            2
        );
        assert!(db.retry_evidence(&id, "a")?.is_none());
        db.set_task_status(&id, "a", Running)?;
        assert_eq!(db.retry_evidence(&id, "a")?, Some(hash));
        assert!(db.retry_evidence(&id, "child")?.is_none());
        db.set_task_summary(&id, "a", "new")?;
        assert!(db.retry_evidence(&id, "a")?.is_none());
        db.set_task_summary(&id, "a", "Existing failure")?;
        db.bump_retry(&id, "a")?;
        assert!(db.retry_evidence(&id, "a")?.is_none());
        Ok(())
    }
}
