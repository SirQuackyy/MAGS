//! A workflow hold and each of its task holds are independent. Only a hold
//! created here can release a parked row. Budget and cloud holds have other owners.
use super::*;
use sha2::{Digest, Sha256};

fn key(idea: &str, task: Option<&str>) -> String {
    task.map_or_else(
        || format!("mags-pause:{idea}"),
        |id| format!("mags-pause:{idea}/{id}"),
    )
}

fn has(c: &Connection, k: &str) -> rusqlite::Result<bool> {
    c.query_row("SELECT EXISTS(SELECT 1 FROM meta WHERE key=?)", [k], |r| {
        r.get(0)
    })
}
fn held(c: &Connection, idea: &str, id: &str) -> rusqlite::Result<bool> {
    Ok(has(c, &key(idea, None))? || has(c, &key(idea, Some(id)))?)
}
fn revision(c: &Connection, idea: &str) -> rusqlite::Result<String> {
    let state:String=c.query_row(
        "SELECT COALESCE(group_concat(s,'|'),'') FROM (SELECT task_id||'.'||status||'.'||attempts||'.'||updated_ms AS s FROM tasks WHERE idea_id=? ORDER BY task_id)",
        [idea],|r|r.get(0))?;
    let stamp: String = c.query_row(
        "SELECT COALESCE((SELECT value FROM meta WHERE key=?),'')",
        [format!("mags-control:{idea}")],
        |r| r.get(0),
    )?;
    let version: String = c
        .query_row(
            "SELECT gate||'.'||updated_ms FROM ideas WHERE id=?",
            [idea],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or_default();
    Ok(
        Sha256::digest(format!("{state}\n{stamp}\n{version}").as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}
fn park(c: &Connection, idea: &str, id: &str) -> rusqlite::Result<()> {
    let n=c.execute("UPDATE tasks SET status='paused',updated_ms=?3 WHERE idea_id=?1 AND task_id=?2 AND status IN ('ready','pending','running')",params![idea,id,now_ms()])?;
    if n > 0 {
        c.execute(
            "INSERT OR REPLACE INTO meta VALUES(?,'1')",
            [format!("mags-parked:{idea}/{id}")],
        )?;
    }
    Ok(())
}

impl Db {
    pub fn manually_paused(&self, idea: &str, task: Option<&str>) -> Result<bool> {
        self.with(|c| has(c, &key(idea, task)))
    }
    // Commit the request, all pending reservations, and its phone receipt together.
    pub(crate) fn change_pause(
        &self,
        idea: &str,
        task: Option<&str>,
        pause: bool,
        request: Option<(&str, &str)>,
    ) -> Result<Option<Vec<String>>> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let flag = key(idea, task);
        if let Some((ticket, digest)) = request {
            if has(&tx, ticket)? || revision(&tx, idea)? != digest {
                return Ok(None);
            }
        }
        if has(&tx, &flag)? == pause
            || !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM ideas WHERE id=? AND gate='approved' AND NOT EXISTS(SELECT 1 FROM meta WHERE key='mags-deleted:'||ideas.id))",
                [idea],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Ok(None);
        }
        let rows = {
            let mut st = tx.prepare(
                "SELECT task_id,status FROM tasks WHERE idea_id=?1 AND (?2 IS NULL OR task_id=?2)",
            )?;
            let result = st
                .query_map(params![idea, task], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            result
        };
        let mut eligible = false;
        for (id, state) in &rows {
            if matches!(state.as_str(), "pending" | "ready" | "running")
                || task.is_none() && matches!(state.as_str(), "paused" | "awaiting-review")
                || state == "paused" && has(&tx, &format!("mags-parked:{idea}/{id}"))?
            {
                eligible = true;
                break;
            }
        }
        if rows.is_empty() || pause && !eligible {
            return Ok(None);
        }
        if pause {
            tx.execute("INSERT INTO meta VALUES(?,'1')", [&flag])?;
        } else {
            tx.execute("DELETE FROM meta WHERE key=?", [&flag])?;
        }
        let mut drain = vec![];
        for (id, state) in rows {
            let mine = format!("mags-parked:{idea}/{id}");
            if pause {
                if state == "running" {
                    tx.execute(
                        "INSERT OR REPLACE INTO meta VALUES(?,'1')",
                        [format!("mags-drain:{idea}/{id}")],
                    )?;
                    drain.push(id);
                } else if matches!(state.as_str(), "pending" | "ready") {
                    park(&tx, idea, &id)?;
                }
            } else if state == "paused" && has(&tx, &mine)? && !held(&tx, idea, &id)? {
                tx.execute("UPDATE tasks SET status='pending',updated_ms=?3 WHERE idea_id=?1 AND task_id=?2 AND status='paused'",params![idea,id,now_ms()])?;
                tx.execute("DELETE FROM meta WHERE key=?", [mine])?;
            }
        }
        let stamp = uuid::Uuid::new_v4().to_string();
        tx.execute(
            "INSERT OR REPLACE INTO meta VALUES(?,?)",
            params![format!("mags-control:{idea}"), stamp],
        )?;
        tx.execute(
            "UPDATE ideas SET updated_ms=? WHERE id=?",
            params![now_ms(), idea],
        )?;
        if let Some((ticket, _)) = request {
            tx.execute("INSERT INTO meta VALUES(?,'started')", [ticket])?;
        }
        tx.commit()?;
        Ok(Some(drain))
    }

    /// Claim and manual pause serialize even if a stale DAG was read a moment ago.
    pub(crate) fn reserve_task(&self, idea: &str, id: &str) -> Result<bool> {
        self.with(|c|c.execute("UPDATE tasks SET status='running',updated_ms=?3 WHERE idea_id=?1 AND task_id=?2 AND status IN ('pending','ready')
            AND NOT EXISTS (SELECT 1 FROM meta WHERE key IN (?4,?5,'mags-cancelled:'||?1,'mags-deleted:'||?1))
            AND (thread_id IS NULL OR EXISTS (SELECT 1 FROM meta WHERE key='task-tree:'||?1||':'||?2)
                OR NOT EXISTS (SELECT 1 FROM tasks peer WHERE peer.idea_id=?1 AND peer.status='running' AND peer.role=tasks.role AND peer.thread_id IS NOT NULL
                AND NOT EXISTS (SELECT 1 FROM meta WHERE key='task-tree:'||?1||':'||peer.task_id)))",
            params![idea,id,now_ms(),key(idea,None),key(idea,Some(id))]).map(|n|n==1))
    }

    /// Settle an interrupted worker once, including a quit during Pause or
    /// a rapid Pause then Resume. A committed result always wins this race.
    pub(crate) fn settle_pause(&self, idea: &str, id: &str, restart: bool) -> Result<bool> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let drain = format!("mags-drain:{idea}/{id}");
        let requested = has(&tx, &drain)?;
        let status: String = tx.query_row(
            "SELECT status FROM tasks WHERE idea_id=? AND task_id=?",
            params![idea, id],
            |r| r.get(0),
        )?;
        if status == "running" && (requested || restart) {
            if held(&tx, idea, id)? {
                park(&tx, idea, id)?;
            } else {
                tx.execute("UPDATE tasks SET status='pending',updated_ms=?3 WHERE idea_id=?1 AND task_id=?2 AND status='running'",params![idea,id,now_ms()])?;
            }
            tx.execute(
                "INSERT OR REPLACE INTO meta VALUES(?,'1')",
                [format!("mags-continue:{idea}/{id}")],
            )?;
        }
        if status == "done" || status == "awaiting-review" {
            tx.execute(
                "DELETE FROM meta WHERE key IN (?,?)",
                params![key(idea, Some(id)), format!("mags-continue:{idea}/{id}")],
            )?;
        }
        tx.execute("DELETE FROM meta WHERE key=?", [drain])?;
        tx.commit()?;
        Ok(requested || status != "running")
    }
}

impl Db {
    /// Terminal history lives outside the active list. Preserve task evidence,
    /// the idea sequence, usage accounting, Git worktrees and committed files.
    pub(crate) fn end_workflow(
        &self,
        idea: &str,
        remove: bool,
        request: Option<(&str, &str)>,
    ) -> Result<Option<Vec<String>>> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some((ticket, digest)) = request {
            if has(&tx, ticket)? || revision(&tx, idea)? != digest {
                return Ok(None);
            }
        }
        let deleted = format!("mags-deleted:{idea}");
        let cancelled = format!("mags-cancelled:{idea}");
        if has(&tx, &deleted)? {
            return Ok(None);
        }
        let gate: Option<String> = tx
            .query_row("SELECT gate FROM ideas WHERE id=?", [idea], |r| r.get(0))
            .optional()?;
        let Some(gate) = gate else { return Ok(None) };
        let active:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM tasks WHERE idea_id=? AND status NOT IN ('done','failed','cancelled'))",[idea],|r|r.get(0))?;
        if remove {
            let finished = matches!(gate.as_str(), "rejected" | "approved")
                || has(&tx, &format!("mags-plan-error:{idea}"))?;
            if active || !finished {
                return Ok(None);
            }
        } else if !(gate == "approved" && active || gate == "awaiting-approval") {
            return Ok(None);
        }
        let mut workers = vec![];
        if !remove {
            let mut st =
                tx.prepare("SELECT task_id FROM tasks WHERE idea_id=? AND status='running'")?;
            workers = st
                .query_map([idea], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            tx.execute("UPDATE tasks SET status='cancelled',updated_ms=? WHERE idea_id=? AND status NOT IN ('done','failed','cancelled')",params![now_ms(),idea])?;
            tx.execute(
                "UPDATE ideas SET gate='rejected',updated_ms=? WHERE id=?",
                params![now_ms(), idea],
            )?;
            for prefix in [
                "mags-pause:",
                "mags-parked:",
                "mags-drain:",
                "mags-continue:",
                "budget-paused:",
            ] {
                let k = format!("{prefix}{idea}");
                tx.execute(
                    "DELETE FROM meta WHERE key=?1 OR substr(key,1,length(?1)+1)=?1||'/'",
                    [k],
                )?;
            }
        }
        tx.execute("UPDATE review_items SET status='superseded',decided_ms=? WHERE idea_id=? AND status IN ('pending','sent-back')",params![now_ms(),idea])?;
        tx.execute(
            "INSERT INTO meta VALUES(?,'1')",
            [if remove { deleted } else { cancelled }],
        )?;
        if let Some((ticket, _)) = request {
            tx.execute("INSERT INTO meta VALUES(?,'started')", [ticket])?;
        }
        tx.commit()?;
        Ok(Some(workers))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dag::Dag;
    fn fixture() -> (tempfile::TempDir, Db, String) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("studio.db")).unwrap();
        let idea = db.create_idea("Game", "test", "Feature", None).unwrap();
        db.set_gate(&idea, GateState::Approved).unwrap();
        let mut tasks = crate::blueprint::tests::sample()
            .to_dag()
            .unwrap()
            .nodes()
            .cloned()
            .collect::<Vec<_>>();
        tasks.truncate(3);
        for (i, node) in tasks.iter_mut().enumerate() {
            node.id = format!("t{i}");
            node.deps = if i == 0 { vec![] } else { vec!["t0".into()] };
            node.consumes_assets.clear();
            node.status = if i == 0 {
                TaskStatus::Done
            } else {
                TaskStatus::Pending
            };
        }
        assert_eq!(tasks.len(), 3);
        db.upsert_tasks(&idea, &tasks).unwrap();
        (dir, db, idea)
    }
    fn status(db: &Db, id: &str, t: &str) -> TaskStatus {
        db.tasks(id)
            .unwrap()
            .into_iter()
            .find(|(n, _, _)| n.id == t)
            .unwrap()
            .0
            .status
    }
    #[test]
    fn review_completion_is_scoped_once_and_keeps_manual_holds() {
        let (dir, db, id) = fixture();
        let role = db
            .tasks(&id)
            .unwrap()
            .into_iter()
            .find(|(n, _, _)| n.id == "t0")
            .unwrap()
            .0
            .role;
        db.set_task_status(&id, "t0", TaskStatus::AwaitingReview)
            .unwrap();
        let peer = Db::open(&dir.path().join("studio.db")).unwrap();
        let other = dir.path().join("other");
        std::fs::create_dir(&other).unwrap();
        let add = |root: &Path, name: &str| {
            peer.insert_review_item(
                &id,
                None,
                AssetKind::Model,
                role,
                root,
                name,
                &serde_json::json!({}),
                true,
                "",
                &[],
                "digest",
            )
            .unwrap()
        };
        let own = add(dir.path(), "a.glb");
        add(&other, "b.glb");
        let finish = || {
            db.finish_reviewed_task(&id, "t0", role, Some(dir.path()))
                .unwrap()
        };
        assert!(!finish());
        peer.decide_review(own, ReviewStatus::SentBack, Some("change"), None)
            .unwrap();
        assert!(!finish());
        peer.decide_review(own, ReviewStatus::Pending, None, None)
            .unwrap();
        peer.decide_review(own, ReviewStatus::Imported, None, Some("Assets/a.glb"))
            .unwrap();
        assert!(!db.finish_reviewed_task(&id, "t0", role, None).unwrap());
        db.change_pause(&id, None, true, None).unwrap().unwrap();
        assert!(finish());
        assert!(!peer
            .finish_reviewed_task(&id, "t0", role, Some(dir.path()))
            .unwrap());
        assert_eq!(status(&peer, &id, "t0"), TaskStatus::Done);
        assert!(!peer.reserve_task(&id, "t1").unwrap());
        db.change_pause(&id, None, false, None).unwrap().unwrap();
        let dag = Dag::from_nodes(
            peer.tasks(&id)
                .unwrap()
                .into_iter()
                .map(|(n, _, _)| n)
                .collect(),
        )
        .unwrap();
        assert!(dag.ready(&Default::default()).contains(&"t1".to_owned()));
        assert!(peer.reserve_task(&id, "t1").unwrap());
    }

    #[test]
    fn old_decision_cannot_finish_a_cancelled_workflow() {
        let (_dir, db, id) = fixture();
        let role = db
            .tasks(&id)
            .unwrap()
            .into_iter()
            .find(|(n, _, _)| n.id == "t0")
            .unwrap()
            .0
            .role;
        db.set_task_status(&id, "t0", TaskStatus::AwaitingReview)
            .unwrap();
        db.end_workflow(&id, false, None).unwrap().unwrap();
        assert!(!db.finish_reviewed_task(&id, "t0", role, None).unwrap());
        assert_eq!(status(&db, &id, "t0"), TaskStatus::Cancelled);
    }

    #[test]
    fn upgrade_reloads_graph_and_resumes_independent_tasks_only() {
        let (dir, db, id) = fixture();
        assert!(db.reserve_task(&id, "t1").unwrap());
        db.change_pause(&id, None, true, None).unwrap().unwrap();
        assert!(!db.reserve_task(&id, "t2").unwrap());
        drop(db);
        let db = Db::open(&dir.path().join("studio.db")).unwrap();
        db.settle_pause(&id, "t1", true).unwrap();
        assert_eq!(status(&db, &id, "t1"), TaskStatus::Paused);
        db.change_pause(&id, Some("t2"), true, None)
            .unwrap()
            .unwrap();
        db.change_pause(&id, None, false, None).unwrap().unwrap();
        assert_eq!(status(&db, &id, "t2"), TaskStatus::Paused);
        db.change_pause(&id, Some("t2"), false, None)
            .unwrap()
            .unwrap();
        let dag = Dag::from_nodes(
            db.tasks(&id)
                .unwrap()
                .into_iter()
                .map(|(n, _, _)| n)
                .collect(),
        )
        .unwrap();
        assert_eq!(
            dag.ready_workers(&Default::default(), &Default::default()),
            vec!["t1", "t2"]
        );
        assert_eq!(status(&db, &id, "t0"), TaskStatus::Done);
    }
    #[test]
    fn duplicate_phone_requests_completion_races_and_other_owners() {
        let (_dir, db, id) = fixture();
        db.set_task_status(&id, "t2", TaskStatus::Paused).unwrap();
        db.reserve_task(&id, "t1").unwrap();
        let digest = revision(&db.conn.lock(), &id).unwrap();
        let req = Some(("receipt", digest.as_str()));
        assert!(db.change_pause(&id, None, true, req).unwrap().is_some());
        assert!(db.change_pause(&id, None, true, req).unwrap().is_none());
        assert!(db
            .change_pause(&id, None, false, Some(("other", &digest)))
            .unwrap()
            .is_none());
        db.finish_task(&id, "t1", TaskStatus::Done, "saved")
            .unwrap();
        db.settle_pause(&id, "t1", false).unwrap();
        db.change_pause(&id, None, false, None).unwrap().unwrap();
        assert_eq!(status(&db, &id, "t1"), TaskStatus::Done);
        assert_eq!(status(&db, &id, "t2"), TaskStatus::Paused);
    }
    #[test]
    fn fast_resume_cancel_and_remove_preserve_results() {
        let (_dir, db, id) = fixture();
        db.reserve_task(&id, "t1").unwrap();
        db.change_pause(&id, Some("t1"), true, None)
            .unwrap()
            .unwrap();
        db.change_pause(&id, Some("t1"), false, None)
            .unwrap()
            .unwrap();
        db.settle_pause(&id, "t1", false).unwrap();
        assert!(db.reserve_task(&id, "t1").unwrap());
        assert!(db.end_workflow(&id, true, None).unwrap().is_none());
        assert_eq!(
            db.end_workflow(&id, false, None).unwrap().unwrap(),
            vec!["t1"]
        );
        assert!(!db.reserve_task(&id, "t2").unwrap());
        assert!(db.finish_task(&id, "t1", TaskStatus::Done, "late").is_err());
        assert!(db.end_workflow(&id, true, None).unwrap().is_some());
        assert!(db.ideas().unwrap().is_empty());
        assert_eq!(status(&db, &id, "t0"), TaskStatus::Done);
    }
    #[test]
    fn deleting_failed_history_rejects_late_retry_and_duplicate_receipts() {
        let (_dir, db, id) = fixture();
        db.set_task_status(&id, "t1", TaskStatus::Failed).unwrap();
        db.set_task_status(&id, "t2", TaskStatus::Cancelled)
            .unwrap();
        let digest = revision(&db.conn.lock(), &id).unwrap();
        let ticket = Some(("remove", &*digest));
        assert!(db.end_workflow(&id, true, ticket).unwrap().is_some());
        assert!(db.end_workflow(&id, true, ticket).unwrap().is_none());
        assert_eq!(db.retry_failed_tasks(&id).unwrap(), 0);
        assert!(!db.reserve_task(&id, "t1").unwrap());
        assert_eq!(status(&db, &id, "t1"), TaskStatus::Failed);
    }
}
