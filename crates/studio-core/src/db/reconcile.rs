//! Legacy recovery is a compare-and-set against the exact card and task rows.
//! Never migrate a live attempt or silently rebind a sealed delivery.
use super::*;
use anyhow::ensure;
use sha2::{Digest, Sha256};

fn hash(raw: &str) -> String {
    Sha256::digest(raw.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn same_project_root(root: &Path, canonical: &Path) -> bool {
    if root == canonical {
        return true;
    }
    #[cfg(windows)]
    if matches!(canonical.components().next(), Some(std::path::Component::Prefix(prefix))
        if matches!(prefix.kind(), std::path::Prefix::VerbatimDisk(_)))
    {
        return canonical.as_os_str().as_encoded_bytes().strip_prefix(br"\\?\")
            == Some(root.as_os_str().as_encoded_bytes());
    }
    false
}

#[derive(Debug)]
pub struct Reconciliation {
    pub revision: String,
    pub changed: Vec<String>,
    pub explanation: String,
    before: String,
    after: String,
    updates: Vec<(String, String, String, String)>,
}
impl Db {
    pub fn propose_reconciliation(&self, id: &str) -> Result<Option<Reconciliation>> {
        let Some(raw)=self.with(|c|c.query_row("SELECT blueprint FROM ideas WHERE id=?1 AND gate='approved'
            AND EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND status='failed')
            AND NOT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND status NOT IN ('done','failed','cancelled'))
            AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('plan-v1:'||?1,'main-merge:'||?1,'mags-deleted:'||?1,'mags-pause:'||?1,'discarded:'||?1,'mags-cancelled:'||?1)
              OR instr(key,'output-v1:'||?1||':')=1 OR instr(key,'effect-v1:'||?1||':')=1 OR instr(key,'mags-pause:'||?1||'/')=1)",
            [id],|r|r.get::<_,String>(0)).optional())? else{return Ok(None)};
        if !self.with(|c|crate::engine::manifest::can_reconcile(c,id))? {
            return Ok(None);
        }
        let mut bp: FeatureBlueprint = serde_json::from_str(&raw)?;
        let old = bp.clone();
        bp.resolve_staged_reviews()?;
        if serde_json::to_value(&old)? == serde_json::to_value(&bp)? {
            return Ok(None);
        }
        let dag = bp.to_dag()?;
        let tasks = self.tasks(id)?;
        ensure!(tasks.len() == bp.tasks.len(), "Task set differs from approved card");
        let mut changed = Vec::new();
        let mut updates = Vec::new();
        let mut moved = Vec::new();
        for (original, new) in old.tasks.iter().zip(&bp.tasks) {
            let (task, _, _) = tasks.iter().find(|(n, _, _)| n.id == new.id).context("Missing task")?;
            let node = dag.get(&new.id).context("Missing dependency")?;
            ensure!(original.id == new.id && task.role == new.role, "Task identity changed");
            if task.status == TaskStatus::Done {
                ensure!(
                    serde_json::to_value(original)? == serde_json::to_value(new)?
                        && task.deps == node.deps
                        && task.consumes_assets == node.consumes_assets,
                    "Completed task would change"
                );
                continue;
            }
            if serde_json::to_value(original)? != serde_json::to_value(new)?
                || task.deps != node.deps
                || task.consumes_assets != node.consumes_assets
            {
                changed.push(new.id.clone());
                for a in &new.produces_assets {
                    if !original.produces_assets.contains(a) {
                        moved.push(format!("{a} → {}", new.id));
                    }
                }
                updates.push((
                    new.id.clone(),
                    new.detail.clone(),
                    serde_json::to_string(&node.deps)?,
                    serde_json::to_string(&node.consumes_assets)?,
                ));
            }
        }
        ensure!(!moved.is_empty(), "No unambiguous submission owner");
        let after = serde_json::to_string(&bp)?;
        let revision = hash(&format!("{id}\n{raw}\n{after}"));
        let explanation = format!(
            "Review draft files before submission. Move {}. Keep completed work and final QA.",
            moved.join(", ")
        );
        Ok(Some(Reconciliation {
            revision,
            changed,
            explanation,
            before: raw,
            after,
            updates,
        }))
    }

    pub fn accept_reconciliation(&self, id: &str, revision: &str) -> Result<()> {
        let plan = self.propose_reconciliation(id)?.context("No eligible legacy plan")?;
        ensure!(revision == plan.revision, "Review changed. Refresh the proposal.");
        let mut c = self.conn.lock();
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        ensure!(crate::engine::manifest::can_reconcile(&tx,id)?, "A bound plan cannot be reassigned as legacy");
        ensure!(tx.execute("UPDATE ideas SET blueprint=?3,updated_ms=?4 WHERE id=?1 AND blueprint=?2 AND gate='approved'
           AND EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND status='failed')
           AND NOT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND status NOT IN ('done','cancelled','failed'))
           AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('plan-v1:'||?1,'main-merge:'||?1,'mags-deleted:'||?1,'mags-pause:'||?1,'discarded:'||?1,'mags-cancelled:'||?1)
             OR instr(key,'output-v1:'||?1||':')=1 OR instr(key,'effect-v1:'||?1||':')=1 OR instr(key,'mags-pause:'||?1||'/')=1)",
            params![id,plan.before,plan.after,now_ms()])?==1,"Workflow changed or held");
        for (task, detail, deps, assets) in plan.updates {
            ensure!(
                tx.execute(
                    "UPDATE tasks SET detail=?3,deps=?4,consumes=?5,updated_ms=?6
                WHERE idea_id=?1 AND task_id=?2 AND status IN ('failed','cancelled')",
                    params![id, task, detail, deps, assets, now_ms()]
                )? == 1,
                "Task changed"
            );
        }
        tx.execute(
            "INSERT INTO meta VALUES(?1,?2)",
            params![format!("prior-card-v2:{id}:{revision}"), plan.before],
        )?;
        tx.execute(
            "INSERT INTO decision_v2 VALUES(?1,'plan',?2,'staged-review',?3,?4)",
            params![id, revision, hash(&plan.after), now_ms()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Admission and automatic recovery must verify the same local document.
    /// Compare canonical paths in OS form, including Windows' verbatim prefix.
    /// The engine may remove that prefix for drive paths only, never for UNC.
    pub fn read_owner_document(root: &Path, document: &str) -> Result<String> {
        use std::io::Read;
        use std::path::Component;

        const LIMIT: u64 = 1_048_576;
        let canonical_root = root.canonicalize()?;
        ensure!(root.is_absolute() && same_project_root(root, &canonical_root), "Project path changed");
        let relative = Path::new(document);
        ensure!(
            document.len() < 512
                && !document.chars().any(char::is_control)
                && relative.extension().is_some_and(|s| s == "md")
                && (!cfg!(windows) || !document.contains(':')),
            "Provide a relative Markdown decision record"
        );
        let mut path = canonical_root;
        for part in relative.components() {
            let Component::Normal(name) = part else {
                anyhow::bail!("Provide a relative Markdown decision record");
            };
            path.push(name);
            ensure!(!path.symlink_metadata()?.is_symlink(), "Linked owner document");
        }
        ensure!(path.canonicalize()? == path && path.symlink_metadata()?.is_file(), "Invalid owner document");
        let mut text = String::new();
        std::fs::File::open(&path)?.take(LIMIT + 1).read_to_string(&mut text)?;
        ensure!((text.len() as u64) <= LIMIT, "Oversized owner document");
        Ok(text)
    }

    /// Used by the trusted owner tool. Imported evidence is scoped to the
    /// current card, and does not itself complete a task or grant a tool.
    pub fn record_document(
        &self,
        id: &str,
        task: &str,
        revision: &str,
        reference: &str,
        document: &str,
        evidence: &str,
    ) -> Result<()> {
        ensure!(
            document.len() < 512
                && !document.chars().any(char::is_control)
                && document.ends_with(".md")
                && Path::new(document)
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_))),
            "Invalid record path"
        );
        ensure!(
            reference.len() <= 128
                && !reference.is_empty()
                && reference
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                && evidence.len() == 64
                && evidence.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid decision reference"
        );
        let mut c = self.conn.lock();
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let raw:String=tx.query_row("SELECT blueprint FROM ideas WHERE id=?1 AND gate='approved' AND EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND task_id=?2 AND status='failed')
          AND NOT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND status='running')",[id,task],|r|r.get(0))?;
        ensure!(hash(&raw) == revision, "Card changed. Review scope again.");
        tx.execute(
            "INSERT OR IGNORE INTO decision_v2 VALUES(?1,?2,?3,?4,?5,?6)",
            params![id, task, revision, reference, evidence, now_ms()],
        )?;
        let actual: String = tx.query_row(
            "SELECT evidence FROM decision_v2 WHERE idea=? AND task=? AND revision=? AND reference=?",
            params![id, task, revision, reference],
            |r| r.get(0),
        )?;
        ensure!(actual == evidence, "Existing decision differs");
        tx.execute(
            "INSERT OR IGNORE INTO owner_documents_v2 VALUES(?1,?2,?3,?4,?5,'registered-project-owner',NULL)",
            params![id, task, revision, reference, document],
        )?;
        ensure!(
            tx.query_row(
                "SELECT document FROM owner_documents_v2 WHERE idea=? AND task=? AND revision=? AND reference=?",
                params![id, task, revision, reference],
                |r| r.get::<_, String>(0)
            )? == document,
            "Existing document differs"
        );
        tx.commit()?;
        Ok(())
    }
    /// Only release the named failed task. Other failed tasks and cancelled
    /// descendants wait for their own prerequisites and an eligible recovery.
    pub(crate) fn release_document(&self, root: &Path, id: &str, queue: i64) -> Result<bool> {
        let pending=self.with(|c|c.query_row("SELECT o.task,o.revision,o.reference,o.document,d.evidence,i.blueprint FROM owner_documents_v2 o
            JOIN decision_v2 d USING (idea,task,revision,reference) JOIN ideas i ON i.id=o.idea JOIN tasks t ON t.idea_id=i.id AND t.task_id=o.task
            WHERE i.id=? AND o.consumed IS NULL AND t.status='failed' AND i.gate='approved' ORDER BY d.at_ms LIMIT 1",[id],
            |r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?))).optional())?;
        let Some((task, revision, reference, doc, sha, card)) = pending else {
            return Ok(false);
        };
        if hash(&card) != revision {
            return Ok(false);
        }
        let Ok(text) = Self::read_owner_document(root, &doc) else {
            return Ok(false);
        };
        if hash(&text) != sha || !text.contains(&reference) {
            return Ok(false);
        }
        let mut c = self.conn.lock();
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if tx.execute("UPDATE tasks SET status='pending',updated_ms=?3 WHERE idea_id=?1 AND task_id=?2 AND status='failed'
            AND EXISTS(SELECT 1 FROM ideas WHERE id=?1 AND gate='approved' AND blueprint=?4)
            AND EXISTS(SELECT 1 FROM backlog WHERE id=?5 AND idea_id=?1 AND status='failed')
            AND NOT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND status NOT IN ('done','failed','cancelled'))
            AND NOT EXISTS(SELECT 1 FROM json_each(tasks.deps) p WHERE NOT EXISTS(SELECT 1 FROM tasks a WHERE a.idea_id=?1 AND a.task_id=p.value AND a.status='done'))
            AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-deleted:'||?1,'mags-pause:'||?1,'discarded:'||?1,'mags-cancelled:'||?1,'main-merge:'||?1,'output-v1:'||?1||':'||?2)
            OR instr(key,'mags-pause:'||?1||'/')=1 OR instr(key,'mags-drain:'||?1||'/')=1 OR instr(key,'effect-v1:'||?1||':'||?2)=1)",
            params![id,task,now_ms(),card,queue])?!=1{return Ok(false)}
        if tx.execute("UPDATE owner_documents_v2 SET consumed=?5 WHERE idea=?1 AND task=?2 AND revision=?3 AND reference=?4 AND consumed IS NULL",params![id,task,revision,reference,now_ms()])?!=1{return Ok(false)}
        tx.execute("UPDATE backlog SET status='running',finished_ms=NULL,note='Verifying owner evidence on the affected task' WHERE id=?",[queue])?;
        tx.commit()?;
        Ok(true)
    }
    /// A previously rejected owner decision cancels its entire dependent
    /// chain. When the rechecked task finishes, wake only untouched descendants
    /// whose own prerequisites are now complete. Never reset a failed sibling.
    pub(crate) fn release_document_dependents(&self, root: &Path, id: &str, queue: i64) -> Result<bool> {
        let mut c = self.conn.lock();
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let decisions = {
            let mut q = tx.prepare("SELECT o.task,o.revision,o.reference,o.document,d.evidence,o.consumed,i.blueprint
                FROM owner_documents_v2 o JOIN decision_v2 d USING(idea,task,revision,reference)
                JOIN ideas i ON i.id=o.idea JOIN tasks t ON t.idea_id=i.id AND t.task_id=o.task
                JOIN backlog b ON b.idea_id=i.id
                WHERE i.id=?1 AND b.id=?2 AND b.status='failed' AND i.gate='approved'
                AND i.blueprint IS NOT NULL AND o.consumed IS NOT NULL
                AND t.status='done' AND t.updated_ms>=o.consumed
                AND NOT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND status NOT IN ('done','failed','cancelled'))
                AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-deleted:'||?1,'discarded:'||?1,'mags-cancelled:'||?1,
                  'mags-pause:'||?1,'mags-drain:'||?1,'main-merge:'||?1,'main-merge-undone:'||?1,'merge-done:'||?1,
                  'merge-blocked:'||?1,'merge-recheck:'||?1,'merge-repair:'||?1,'service-drain-v2')
                  OR instr(key,'mags-pause:'||?1||'/')=1 OR instr(key,'mags-drain:'||?1||'/')=1)
                ORDER BY o.consumed")?;
            let rows=q.query_map(params![id,queue],|r|Ok((r.get::<_,String>(0)?, r.get::<_,String>(1)?,
                r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,i64>(5)?,r.get::<_,String>(6)?)))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (owner,revision,reference,doc,digest,consumed,card) in decisions {
            let path=root.join(&doc);
            if hash(&card)!=revision || !path.starts_with(root)
                || path.canonicalize().ok().as_ref()!=Some(&path)
                || !path.metadata().is_ok_and(|m|m.is_file() && m.len()<=1_048_576) {continue;}
            let Ok(text)=std::fs::read_to_string(&path) else {continue};
            if hash(&text)!=digest || !text.contains(&reference) {continue;}
            let n=tx.execute("WITH RECURSIVE affected(task) AS (
                SELECT ?2 UNION SELECT t.task_id FROM tasks t,json_each(t.deps) d
                JOIN affected a ON a.task=d.value WHERE t.idea_id=?1 AND t.status IN ('done','cancelled'))
                UPDATE tasks SET status='pending',updated_ms=?4
                WHERE idea_id=?1 AND task_id IN (SELECT task FROM affected) AND status='cancelled'
                  AND updated_ms<?3 AND attempts=0 AND retries=0 AND thread_id IS NULL AND last_turn_id IS NULL
                  AND summary IS NULL AND NOT EXISTS(SELECT 1 FROM json_each(tasks.deps) d
                  WHERE NOT EXISTS (SELECT 1 FROM tasks p WHERE p.idea_id=?1 AND p.task_id=d.value AND p.status='done'))
                  AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('output-v1:'||?1||':'||tasks.task_id,
                      'incident:'||?1||'/'||tasks.task_id,'task-tree:'||?1||':'||tasks.task_id)
                      OR instr(key,'effect-v1:'||?1||':'||tasks.task_id)=1)",
                params![id,owner,consumed,now_ms()])?;
            if n>0 {
                tx.execute("UPDATE backlog SET status='running',finished_ms=NULL,note='Continuing tasks released by the verified owner decision' WHERE id=?",[queue])?;
                tx.commit()?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn owner_evidence(&self, id: &str, task: &str) -> Result<Vec<(String, String)>> {
        let Some(raw) = self.with(|c| {
            c.query_row("SELECT blueprint FROM ideas WHERE id=?", [id], |r| {
                r.get::<_, Option<String>>(0)
            })
        })?
        else {
            return Ok(vec![]);
        };
        self.with(|c|{
            let mut q=c.prepare("SELECT d.reference||' in '||o.document,d.evidence FROM decision_v2 d JOIN owner_documents_v2 o USING(idea,task,revision,reference) WHERE idea=? AND task=? AND revision=? ORDER BY at_ms DESC LIMIT 16")?;
            let rows=q.query_map(params![id,task,hash(&raw)],|r|Ok((r.get(0)?,r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn verbatim_drive_matches_only_its_engine_root_and_unc_stays_exact() {
        let canonical = Path::new(r"\\?\D:\game A");
        assert!(same_project_root(Path::new(r"D:\game A"), canonical));
        assert!(!same_project_root(Path::new(r"E:\game A"), canonical));
        let share = Path::new(r"\\?\UNC\server\share\game A");
        assert!(same_project_root(share, share));
        assert!(!same_project_root(Path::new(r"UNC\server\share\game A"), share));
        assert!(!same_project_root(Path::new(r"\\?\UNC\other\share\game A"), share));
    }

    #[test]
    fn owner_decision_uses_one_checked_path_for_import_and_release() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = crate::config::ProjectPaths::new(tmp.path()).root;
        std::fs::create_dir(root.join("Docs"))?;
        let doc = "Docs/owner decision.md";
        let text = "Approve fixture scope RR-12\r\n";
        std::fs::write(root.join(doc), text)?;
        assert_eq!(Db::read_owner_document(&root, doc)?, text);
        assert!(Db::read_owner_document(&root, "Docs/../Docs/owner decision.md").is_err());
        assert!(Db::read_owner_document(&root, root.join(doc).to_str().unwrap()).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("Docs"), root.join("Shortcut"))?;
            assert!(Db::read_owner_document(&root, "Shortcut/owner decision.md").is_err());
            std::os::unix::fs::symlink(root.join(doc), root.join("alias.md"))?;
            assert!(Db::read_owner_document(&root, "alias.md").is_err());
        }
        #[cfg(windows)]
        {
            junction::create(root.join("Docs"), root.join("Shortcut"))?;
            assert!(Db::read_owner_document(&root, "Shortcut/owner decision.md").is_err());
            junction::delete(root.join("Shortcut"))?;
        }
        let db = Db::open_in_memory()?;
        db.with(|c| c.execute_batch("
            INSERT INTO ideas(id,seq,title,prompt,kind,gate,blueprint,created_ms,updated_ms)
                VALUES('idea',1,'Fixture','','feature','approved','{}',1,1);
            INSERT INTO tasks(idea_id,task_id,role,title,detail,deps,consumes,status,attempts,updated_ms)
                VALUES('idea','done','programmer','Done','','[]','[]','done',1,1),
                      ('idea','owner','programmer','Owner','','[\"done\"]','[]','failed',2,1);
            INSERT INTO backlog(id,position,prompt,status,idea_id,created_ms)
                VALUES(1,1,'','failed','idea',1);
        "))?;
        db.record_document("idea", "owner", &hash("{}"), "RR-12", doc, &hash(text))?;
        std::fs::write(root.join(doc), "RR-12 edited")?;
        assert!(!db.release_document(&root, "idea", 1)?);
        std::fs::write(root.join(doc), text)?;
        assert!(db.release_document(&root, "idea", 1)?);
        assert!(!db.release_document(&root, "idea", 1)?);
        let state = db.with(|c| c.query_row(
            "SELECT status,attempts FROM tasks WHERE idea_id='idea' AND task_id='done'", [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        ))?;
        assert_eq!(state, ("done".into(), 1));
        Ok(())
    }

    #[test]
    fn owner_recovery_only_releases_unstarted_ready_descendants() -> Result<()> {
        let db=Db::open_in_memory()?;
        let root=tempfile::tempdir()?;
        let canonical=root.path().canonicalize()?;
        let path=canonical.join("approval.md");
        let text="owner confirmation 222";
        let revision=hash("card");
        db.with(|c|{
            c.execute_batch(r#"INSERT INTO ideas(id,seq,title,prompt,kind,gate,blueprint,created_ms,updated_ms)
              VALUES('i',1,'x','x','x','approved','card',1,1);
              INSERT INTO backlog(id,position,prompt,status,idea_id,created_ms) VALUES(3,1,'x','failed','i',1);
              INSERT INTO tasks(idea_id,task_id,role,title,detail,deps,consumes,status,updated_ms)
              VALUES('i','owner','programmer','x','','[]','[]','done',12),
              ('i','sibling','programmer','x','','[]','[]','failed',2),
              ('i','ready','programmer','x','','["owner"]','[]','cancelled',4),
              ('i','blocked','programmer','x','','["owner","sibling"]','[]','cancelled',4),
              ('i','unrelated','programmer','x','','[]','[]','cancelled',4),
              ('i','recent','programmer','x','','["owner"]','[]','cancelled',11),
              ('i','effect','programmer','x','','["owner"]','[]','cancelled',4),
              ('i','qa','programmer','x','','["ready"]','[]','cancelled',4);
              INSERT INTO meta VALUES('effect-v1:i:effect:1','unknown');"#)?;
            c.execute("INSERT INTO decision_v2 VALUES('i','owner',?,'222',?,5)",params![revision,hash(text)])?;
            c.execute("INSERT INTO owner_documents_v2 VALUES('i','owner',?,'222','approval.md','user',10)",[revision])?;
            Ok(())
        })?;
        std::fs::write(&path,"changed")?;
        assert!(!db.release_document_dependents(&canonical,"i",3)?);
        std::fs::write(&path,text)?;
        db.meta_set("mags-pause:i","1")?;
        assert!(!db.release_document_dependents(&canonical,"i",3)?);
        db.meta_delete("mags-pause:i")?;
        assert!(db.release_document_dependents(&canonical,"i",3)?);
        assert!(!db.release_document_dependents(&canonical,"i",3)?);
        let status=|id:&str|db.with(|c|c.query_row("SELECT status FROM tasks WHERE task_id=?",[id],|row|row.get::<_,String>(0)));
        assert_eq!(status("owner")?,"done");
        assert_eq!(status("ready")?,"pending");
        assert_eq!(status("sibling")?,"failed");
        for id in ["effect","blocked","recent","unrelated","qa"] {assert_eq!(status(id)?,"cancelled");}
        Ok(())
    }

    #[test]
    fn asset_claim_and_delivery_are_atomic() -> Result<()> {
        let db = Db::open_in_memory()?;
        db.with(|c|c.execute_batch("INSERT INTO tasks(idea_id,task_id,role,title,detail,deps,consumes,status,updated_ms)
            VALUES('a','one','programmer','one','','[]','[]','running',1),('b','two','programmer','two','','[]','[]','running',1);"))?;
        let seal = |idea, task, assets: &[(String, String)]| {
            db.finish_with_assets(
                idea,
                task,
                TaskStatus::Running,
                "ready",
                Some("sealed"),
                "same-base",
                assets,
            )
        };
        let asset = |path: &str, n: usize| (format!("Assets/{path}.meta"), format!("{n:032x}"));
        seal("a", "one", &[asset("A", 1)])?;
        for collision in [asset("A", 2), asset("B", 1), asset("a", 1)] {
            assert!(seal("b", "two", &[asset("Other", 4), collision]).is_err());
            assert!(db.meta_get("output-v1:b:two")?.is_none());
            assert_eq!(
                db.with(|c| c.query_row("SELECT count(*) FROM unity_identity_v2", [], |r| r.get::<_, i64>(0)))?,
                1
            );
        }
        seal("b", "two", &[asset("A", 1), asset("B", 2)])?;
        assert!(seal("a", "one", &[asset("New", 3)]).is_err());
        assert_eq!(
            db.with(|c| c.query_row("SELECT count(*) FROM unity_identity_v2", [], |r| r.get::<_, i64>(0)))?,
            2
        );
        Ok(())
    }
    #[test]
    #[ignore = "requires a protected, offline copy of the migration fixture"]
    fn previous_release_card_and_owner_recovery() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().canonicalize()?;
        let path = dir.join("copy.db");
        std::fs::copy(std::env::var("MAGS_65_COPY")?, &path)?;
        let db = Db::open(&path)?;
        let completed = || {
            db.with(|c|{
            let mut q=c.prepare("SELECT idea_id,task_id,attempts,updated_ms,coalesce(summary,'') FROM tasks WHERE status='done' ORDER BY 1,2")?;
            let all=q.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,i64>(2)?,r.get::<_,i64>(3)?,r.get::<_,String>(4)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(all)
        })
        };
        let protected = completed()?;
        let find = |tag: &str| {
            db.with(|c|c.query_row("SELECT i.id,b.id,i.blueprint FROM ideas i JOIN backlog b ON b.idea_id=i.id WHERE i.title LIKE ? AND b.status='failed'",[format!("{tag}%")],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?,r.get::<_,String>(2)?))))
        };
        let (id, _, _) = find("HJB-17")?;
        let plan = db
            .propose_reconciliation(&id)?
            .context("missing staged review migration")?;
        assert!(plan.changed.iter().any(|s| s == "draw-crew"));
        assert!(db.accept_reconciliation(&id, "invalid").is_err());
        db.accept_reconciliation(&id, &plan.revision)?;
        assert!(db.accept_reconciliation(&id, &plan.revision).is_err());
        let (id, queue, raw) = find("HJB-27")?;
        let reference = "HJB-27-RR-10-2026-12-16";
        let doc = "record.md";
        let text = std::fs::read_to_string(std::env::var("MAGS_65_DECISION")?)?;
        assert!(text.contains(reference) && text.contains("SP01") && text.contains("SP03"));
        let rev = hash(&raw);
        assert!(rev.starts_with("acab38273be7"));
        assert!(db
            .record_document(&id, "rr-10", "stale", reference, doc, &hash(&text))
            .is_err());
        db.record_document(&id, "rr-10", &rev, reference, doc, &hash(&text))?;
        std::fs::write(dir.join(doc), "changed")?;
        assert!(!db.release_document(&dir, &id, queue)?);
        std::fs::write(dir.join(doc), text)?;
        assert!(db.release_document(&dir, &id, queue)?);
        assert!(!db.release_document(&dir, &id, queue)?);
        assert_eq!(
            db.with(|c| c.query_row(
                "SELECT count(*) FROM tasks WHERE idea_id=? AND status='failed'",
                [&id],
                |r| r.get::<_, i64>(0)
            ))?,
            3
        );
        assert_eq!(protected, completed()?);
        Ok(())
    }
}
