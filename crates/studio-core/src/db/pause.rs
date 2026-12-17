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
    Ok(activity_digest(&state,&stamp,&version))
}
fn activity_digest(state:&str, stamp:&str, version:&str) -> String {
    Sha256::digest(format!("{state}\n{stamp}\n{version}").as_bytes()).iter().map(|v|format!("{v:02x}")).collect()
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
    #[cfg(test)]
    pub(crate) fn reserve_task(&self, idea: &str, id: &str) -> Result<bool> {
        let view=self.scheduler_view(idea)?;
        self.claim_checked(idea,id,&view.version,false)
    }

    pub(crate) fn reserve_version(&self, idea: &str, id: &str, version: &scheduler::Version) -> Result<bool> {
        self.claim_checked(idea,id,version,true)
    }

    fn claim_checked(&self, idea: &str, id: &str, version: &scheduler::Version, approved: bool) -> Result<bool> {
        // Admission is optional work. Back off immediately if the writer is
        // busy rather than delaying a cancellation or checkpoint behind it.
        let Some(c)=self.conn.try_lock() else { return Ok(false) };
        c.busy_timeout(std::time::Duration::ZERO)?;
        let result=c.execute("UPDATE tasks SET status='running',updated_ms=?3 WHERE idea_id=?1 AND task_id=?2 AND status IN ('pending','ready')
            AND EXISTS (SELECT 1 FROM scheduler_versions WHERE idea=?1 AND shape=?6 AND cursor=?7)
            AND (SELECT policy FROM scheduler_epoch WHERE singleton=1)=?8
            AND (SELECT schema_version FROM pragma_schema_version)=?9
            AND (?10=0 OR EXISTS(SELECT 1 FROM ideas WHERE id=?1 AND gate='approved'))
            AND NOT EXISTS (SELECT 1 FROM meta WHERE key IN (?4,?5,'mags-cancelled:'||?1,'mags-deleted:'||?1,
                'mags-drain:'||?1||'/'||?2,'discarded:'||?1,'service-drain-v2'))
            AND NOT EXISTS (SELECT 1 FROM resource_wait WHERE idea_id=?1 AND task_id=?2 AND ready_ms>?3)
            AND NOT EXISTS (SELECT 1 FROM task_links l LEFT JOIN tasks p ON p.idea_id=l.idea AND p.task_id=l.producer WHERE l.idea=?1 AND l.consumer=?2 AND COALESCE(p.status,'missing')<>'done')
            AND (thread_id IS NULL OR EXISTS (SELECT 1 FROM meta WHERE key='task-tree:'||?1||':'||?2)
                OR NOT EXISTS (SELECT 1 FROM tasks peer WHERE peer.idea_id=?1 AND peer.status='running' AND peer.role=tasks.role AND peer.thread_id IS NOT NULL
                AND NOT EXISTS (SELECT 1 FROM meta WHERE key='task-tree:'||?1||':'||peer.task_id)))",
            params![idea,id,now_ms(),key(idea,None),key(idea,Some(id)),version.shape,version.cursor,version.policy,version.schema,approved]);
        c.busy_timeout(std::time::Duration::from_secs(10))?;
        match result {
            Err(e) if matches!(e.sqlite_error_code(), Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)) => Ok(false),
            r => Ok(r? == 1),
        }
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
    fn account_activity_retains_oldest_running_and_exact_pause_digests() {
        let (_dir,db,id)=fixture();
        db.with(|c| {
            c.execute("UPDATE tasks SET status='running' WHERE idea_id=? AND task_id='t1'",[&id])?;
            c.execute("WITH RECURSIVE ids(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM ids WHERE n<1001)
                INSERT INTO ideas(id,seq,title,prompt,kind,gate,created_ms,updated_ms)
                SELECT 'other-'||n,n,'Archived','','feature','approved',0,9223372036854775000 FROM ids",[])?;
            c.execute("INSERT INTO meta VALUES('mags-deleted:other-1001','yes')",[])?;
            Ok(())
        }).unwrap();
        let rows=db.account_activity().unwrap();
        assert_eq!(rows.len(),1001);
        assert_eq!(rows[0]["idea"],id);
        assert_eq!(rows.iter().filter(|r|r["running"]==1).count(),1);
        for row in [&rows[0],&rows[999]] {
            let digest=db.with(|c|revision(c,row["idea"].as_str().unwrap())).unwrap();
            assert_eq!(row["stamp"],digest);
        }
        let receipt="test:auto:received";
        assert_eq!(db.account_auto_request(receipt,true).unwrap(),"started");
        assert_eq!(db.account_auto_request("test:auto:resume",false).unwrap(),"started");
        assert_eq!(db.account_auto_request(receipt,true).unwrap(),"started");
        assert_eq!(db.meta_get("account-auto-hold").unwrap().as_deref(),Some("no"));
    }
    #[test]
    fn account_pause_receipts_only_apply_at_the_displayed_revision() {
        let (_dir,db,id)=fixture();
        let before=db.account_activity().unwrap();
        assert_eq!(before[0]["total"],3);
        assert_eq!(before[0]["done"],1);
        assert_eq!(before[0]["controllable"],true);
        assert!(before[0].get("prompt").is_none());
        let stamp=before[0]["stamp"].as_str().unwrap();
        assert!(db.change_pause(&id,None,true,Some(("phone-1",stamp))).unwrap().is_some());
        assert!(db.change_pause(&id,None,false,Some(("phone-2",stamp))).unwrap().is_none());
        let paused=db.account_activity().unwrap();
        assert_eq!(paused[0]["paused"],true);
        assert_eq!(paused[0]["running"],0);
        let now=paused[0]["stamp"].as_str().unwrap();
        assert_ne!(stamp,now);
        assert!(db.change_pause(&id,None,false,Some(("phone-1",now))).unwrap().is_none());
        assert!(db.change_pause(&id,None,false,Some(("phone-2",now))).unwrap().is_some());
        assert_eq!(db.account_activity().unwrap()[0]["done"],1);
    }
    #[test]
    #[ignore="requires an isolated paused cutover snapshot"]
    fn build_68_frozen_migration(){
        let path=std::env::var_os("MAGS_68_OFFLINE_COPY").unwrap();
        let path=std::path::Path::new(&path);
        assert_eq!(path.file_name().unwrap(),"disposable-68.db");
        let db=Db::open(path).unwrap();
        let before=db.account_activity().unwrap();
        let held:Vec<_>=before.iter().filter(|r|r["paused"]==true).collect();
        assert_eq!(held.len(),2);
        assert!(before.iter().all(|r|r["running"]==0));
        let done=|db:&Db|db.with(|c|c.query_row("SELECT group_concat(idea_id||'/'||task_id||'/'||updated_ms,';') FROM (SELECT * FROM tasks WHERE status='done' ORDER BY idea_id,task_id)",[],|r|r.get::<_,String>(0))).unwrap();
        let initial=done(&db);
        for row in held {
            let id=row["idea"].as_str().unwrap();
            assert!(db.change_pause(id,None,false,Some((&format!("disposable-{id}"),row["stamp"].as_str().unwrap()))).unwrap().is_some());
        }
        assert_eq!(done(&db),initial);
        assert_eq!(db.with(|c|c.query_row("SELECT count(*) FROM tasks WHERE status='pending'",[],|r|r.get::<_,i64>(0))).unwrap(),25);
        assert_eq!(db.with(|c|c.query_row("SELECT count(*) FROM tasks WHERE status='running'",[],|r|r.get::<_,i64>(0))).unwrap(),0);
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

impl Db {
    /// Produce all visible workflow counters and pause digests in one SQLite
    /// snapshot. Pages are a transport boundary, never a limit on the work set.
    pub fn account_activity(&self) -> Result<Vec<serde_json::Value>> {
        self.with(|c| {
            let mut q = c.prepare_cached(
                "SELECT i.id,i.title,i.gate,COUNT(t.task_id),
                  COALESCE(SUM(t.status='done'),0),COALESCE(SUM(t.status='running'),0),
                  COALESCE(SUM(t.status IN ('ready','pending','running')),0),
                  EXISTS(SELECT 1 FROM meta WHERE key='mags-pause:'||i.id),
                  COALESCE(group_concat(t.task_id||'.'||t.status||'.'||t.attempts||'.'||t.updated_ms,
                                        '|' ORDER BY t.task_id),''),
                  COALESCE((SELECT value FROM meta WHERE key='mags-control:'||i.id),''),
                  i.gate||'.'||i.updated_ms
                 FROM ideas i LEFT JOIN tasks t ON t.idea_id=i.id
                 WHERE NOT EXISTS (SELECT 1 FROM meta WHERE key='mags-deleted:'||i.id)
                 GROUP BY i.id ORDER BY (COALESCE(SUM(t.status='running'),0)>0) DESC,i.id")?;
            let rows = q.query_map([], |row| {
                let idea:String = row.get(0)?;
                let title:String = row.get(1)?;
                let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
                let title:String = title.chars().filter(|c| !c.is_control() && !matches!(*c,'\u{200b}'..='\u{200f}'|'\u{feff}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}')).take(120).collect();
                let paused:bool = row.get(7)?;
                let available = row.get::<_,String>(2)?=="approved" && (paused || row.get::<_,i64>(6)?>0);
                let state:String=row.get(8)?;
                let stamp:String=row.get(9)?;
                let version:String=row.get(10)?;
                Ok(serde_json::json!({
                    "title": if title.trim().is_empty() { &idea } else { &title },
                    "stamp":activity_digest(&state,&stamp,&version),"idea":idea,"paused":paused,"controllable":available,
                    "total":row.get::<_,i64>(3)?,"done":row.get::<_,i64>(4)?,"running":row.get::<_,i64>(5)?
                }))
            })?;
            rows.collect()
        })
    }

    /// Apply the desired state and its idempotency receipt together. A retry
    /// must never undo a subsequent change made on this desktop.
    pub fn account_auto_request(&self, ticket: &str, pause: bool) -> Result<String> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(saved) = tx.query_row("SELECT value FROM meta WHERE key=?", [ticket], |r| r.get::<_,String>(0)).optional()? {
            return Ok(saved);
        }
        let held=tx.query_row("SELECT EXISTS(SELECT 1 FROM meta WHERE key='account-auto-hold' AND value='yes')", [], |r|r.get::<_,bool>(0))?;
        let state = if held==pause { "stale" } else { "started" };
        if held!=pause {
            tx.execute("INSERT OR REPLACE INTO meta VALUES('account-auto-hold',?)", [if pause {"yes"} else {"no"}])?;
        }
        tx.execute("INSERT INTO meta VALUES(?,?)",params![ticket,state])?;
        tx.commit()?;
        Ok(state.to_owned())
    }
}
