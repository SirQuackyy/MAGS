//! One project checkout, one durable publication in flight. No live approval
//! can be reused by recovery. The only terminal actions are recording a
//! publication that already happened, or invalidating the old ticket.
use super::*;
use crate::phone_assets::digest;
use anyhow::ensure;
use rusqlite::TransactionBehavior;
use sha2::{Digest, Sha256};

pub(crate) const KEY: &str = "phone-publication-v1";

#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(deny_unknown_fields)]
pub(crate) struct Intent {
    pub project: String,
    pub idea: String,
    pub title: String,
    pub branch: String,
    pub reflog: Option<String>,
    pub base: String,
    pub head: String,
    pub tree: String,
    pub commit: String,
    pub checked: i64,
    pub proof: String,
    pub offer: String,
    pub ticket: String,
    pub at: i64,
    // Only the live approver carries this comparison. Never deserialize a
    // publication capability from the recovery journal (including old ones).
    #[serde(skip)]
    pub live: Option<Comparison>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Comparison(Vec<u8>);

impl Comparison {
    // Compare exactly the reviewed workflow and its named producers. A
    // database-wide change counter would veto unrelated jobs progressing in
    // parallel. Stream ordered, framed records, never log or store their data.
    fn read(c: &Connection, idea: &str) -> Result<Self> {
        let mut hash = Sha256::new();
        let mut sources = c.prepare(
            "SELECT ?1 UNION
             SELECT json_extract(pin.value,'$[0]') FROM json_each(
               (SELECT value FROM meta WHERE key='blueprint-inputs:'||?1)) pin UNION
             SELECT json_extract(edge.value,'$.producer') FROM json_each(
               (SELECT value FROM meta WHERE key='task-links-v1:'||?1)) link,
               json_each(link.value) edge ORDER BY 1",
        )?;
        let mut ids = sources.query([idea])?;
        while let Some(source) = ids.next()? {
            let id: String = source.get(0)?;
            for sql in [
                "SELECT json_array('idea',id,seq,title,prompt,kind,gate,blueprint,constraints,source,created_ms,updated_ms)
                   FROM ideas WHERE id=?1",
                "SELECT json_array('task',idea_id,task_id,role,title,detail,deps,consumes,status,attempts,retries,thread_id,last_turn_id,summary,updated_ms)
                   FROM tasks WHERE idea_id=?1 ORDER BY task_id",
                "SELECT json_array('review',id,idea_id,asset_id,kind,role,worktree,path,status,auto_report,auto_pass,notes,feedback,previews,sha256,destination,revision,created_ms,decided_ms)
                   FROM review_items WHERE idea_id=?1 ORDER BY id",
                "SELECT json_array('decision',idea,task,revision,reference,evidence,at_ms)
                   FROM decision_v2 WHERE idea=?1 ORDER BY task,revision,reference",
                "SELECT json_array('owner',idea,task,revision,reference,document,owner,consumed)
                   FROM owner_documents_v2 WHERE idea=?1 ORDER BY task,revision,reference",
                "SELECT json_array('producer',id,idea_id,status) FROM backlog WHERE idea_id=?1 ORDER BY id",
                "SELECT json_array('checkpoint',id,idea_id,task_id,step,label,ref_name,commit_oid,state)
                   FROM checkpoints WHERE idea_id=?1 AND NOT EXISTS(
                     SELECT 1 FROM meta WHERE key='plan-v1:'||?1) ORDER BY id",
                "SELECT json_array('meta',key,value) FROM meta WHERE key IN (
                     'plan-v1:'||?1,'plan-copy-v2:'||?1,'legacy-card-v1:'||?1,
                     'preflight-v1:'||?1,'prepared-input:'||?1,'blueprint-inputs:'||?1,
                     'task-links-v1:'||?1,'team-pr:'||?1,'quick-edit:'||?1,'upgrade-editor:'||?1,
                     'merge-evidence:'||?1,'verified-v1:'||?1,'merge-done:'||?1,'phone-merge-pin:'||?1,
                     'main-merge:'||?1,'main-merge-undone:'||?1,'merge-blocked:'||?1,
                     'mags-control:'||?1,'discarded:'||?1,'mags-pause:'||?1,
                     'mags-deleted:'||?1,'mags-cancelled:'||?1) ORDER BY key",
                // Keep these as separate ordered range seeks. Combining
                // them with OR makes SQLite scan the entire metadata table.
                "SELECT json_array('meta',key,value) FROM meta WHERE key>='inputs-v1:'||?1||':' AND key<'inputs-v1:'||?1||';' ORDER BY key",
                "SELECT json_array('meta',key,value) FROM meta WHERE key>='output-v1:'||?1||':' AND key<'output-v1:'||?1||';' ORDER BY key",
                "SELECT json_array('meta',key,value) FROM meta WHERE key>='task-tree:'||?1||':' AND key<'task-tree:'||?1||';' ORDER BY key",
                "SELECT json_array('meta',key,value) FROM meta WHERE key>='autopilot-approved:'||?1||':' AND key<'autopilot-approved:'||?1||';' ORDER BY key",
                "SELECT json_array('meta',key,value) FROM meta WHERE key>='desktop-approved:'||?1||':' AND key<'desktop-approved:'||?1||';' ORDER BY key",
                "SELECT json_array('meta',key,value) FROM meta WHERE key>='prior-card-v2:'||?1||':' AND key<'prior-card-v2:'||?1||';' ORDER BY key",
                "SELECT json_array('meta',key,value) FROM meta WHERE key>='cross-input-v1:'||?1||'/' AND key<'cross-input-v1:'||?1||'0' ORDER BY key",
                "SELECT json_array('meta',key,value) FROM meta WHERE key>='mags-pause:'||?1||'/' AND key<'mags-pause:'||?1||'0' ORDER BY key",
            ] {
                let mut query = c.prepare_cached(sql)?;
                let mut rows = query.query([&id])?;
                while let Some(row) = rows.next()? {
                    let record: String = row.get(0)?;
                    hash.update((record.len() as u64).to_be_bytes());
                    hash.update(record.as_bytes());
                }
            }
        }
        Ok(Self(hash.finalize().to_vec()))
    }
}

fn meta(c: &Connection, key: &str) -> Result<Option<String>> {
    Ok(
        c.query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get(0))
            .optional()?,
    )
}

impl Intent {
    fn encode(&self) -> Result<String> {
        let body = serde_json::to_string(self)?;
        Ok(serde_json::to_string(&("publish-v1", digest(&body), self))?)
    }

    fn current(&self, c: &Connection) -> Result<bool> {
        let idea = &self.idea;
        let pin = serde_json::to_string(&(&self.branch, &self.base, &self.head))?;
        let checked = self.checked.to_string();
        if meta(c, &format!("merge-done:{idea}"))?.as_deref() != Some(checked.as_str())
            || meta(c, &format!("phone-merge-pin:{idea}"))? != Some(format!("{checked}:{pin}"))
            || !meta(c, &format!("verified-v1:{idea}"))?.is_some_and(|v| digest(&v) == self.proof)
        {
            return Ok(false);
        }
        for prefix in [
            "merge-blocked",
            "mags-pause",
            "mags-cancelled",
            "mags-deleted",
            "main-merge",
            "main-merge-undone",
            "discarded",
        ] {
            if meta(c, &format!("{prefix}:{idea}"))?.is_some() {
                return Ok(false);
            }
        }
        Ok(c.query_row("SELECT EXISTS(SELECT 1 FROM ideas WHERE id=?1 AND gate='approved')
            AND EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1)
            AND NOT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND status!='done')
            AND NOT EXISTS(SELECT 1 FROM review_items WHERE idea_id=?1 AND status IN ('pending','sent-back'))",
            [idea], |r|r.get(0))?)
    }
}

fn sync(c: &Connection) -> Result<()> {
    if c.pragma_query_value(None, "synchronous", |r| r.get::<_, i64>(0))? < 2 {
        c.pragma_update(None, "synchronous", "FULL")?;
    }
    Ok(())
}

impl Db {
    // A competing phone poll must not overwrite a committed ticket, or
    // report failure while a recoverable publication has no receipt yet.
    pub(crate) fn fail_phone_publication(&self, ticket: &str) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(raw) = meta(&tx, KEY)? {
            let (_, _, p): (String, String, Intent) = serde_json::from_str(&raw)?;
            ensure!(p.encode()? == raw, "Damaged phone publication record");
            if p.ticket == ticket {
                return Ok(());
            }
        }
        tx.execute(
            "INSERT OR IGNORE INTO meta(key,value) VALUES(?1,'failed')",
            [ticket],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn phone_publication(&self) -> Result<Option<Intent>> {
        let Some(raw) = self.meta_get(KEY)? else {
            return Ok(None);
        };
        let (_, _, intent): (String, String, Intent) = serde_json::from_str(&raw)?;
        ensure!(
            intent.encode()? == raw,
            "Damaged phone publication record. Inspect the project before merging."
        );
        Ok(Some(intent))
    }

    pub(crate) fn stage_phone_publication(&self, intent: &mut Intent) -> Result<bool> {
        let mut conn = self.conn.lock();
        sync(&conn)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if meta(&tx, &intent.ticket)?.is_some() {
            return Ok(false);
        }
        ensure!(
            meta(&tx, KEY)?.is_none(),
            "Reconcile the previous phone merge first."
        );
        let current = intent.current(&tx)?;
        if current {
            // Validate each saved input against its sealed output once. The
            // verification proof covers outputs, but not a separately lost
            // input. Old, truly unbound cards retain their original checks.
            if crate::engine::manifest::is_bound(&tx, &intent.idea)? {
                let mut q = tx.prepare(
                    "SELECT t.task_id,m.value FROM tasks t LEFT JOIN meta m
                     ON m.key='output-v1:'||t.idea_id||':'||t.task_id WHERE t.idea_id=?1",
                )?;
                let mut rows = q.query([&intent.idea])?;
                while let Some(row) = rows.next()? {
                    let task: String = row.get(0)?;
                    let receipt: Option<String> = row.get(1)?;
                    crate::engine::manifest::check_completion(
                        &tx,
                        &intent.idea,
                        &task,
                        receipt.as_deref(),
                    )?;
                }
            }
            intent.live = Some(Comparison::read(&tx, &intent.idea)?);
            tx.execute(
                "INSERT INTO meta(key,value) VALUES(?1,?2)",
                params![KEY, intent.encode()?],
            )?;
        } else {
            tx.execute(
                "INSERT INTO meta(key,value) VALUES(?1,'stale')",
                [&intent.ticket],
            )?;
        }
        tx.commit()?;
        Ok(current)
    }

    // Publication and recovery both serialize with local review and pause
    // writers. The durable earlier transaction survives a kill inside Git.
    // Do not re-enter the DB from the Git callback.
    pub(crate) fn finish_phone_publication(
        &self,
        intent: &Intent,
        recovery: bool,
        git: impl FnOnce() -> Result<bool>,
    ) -> Result<bool> {
        let mut conn = self.conn.lock();
        sync(&conn)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row = intent.encode()?;
        ensure!(
            meta(&tx, KEY)?.as_deref() == Some(row.as_str())
                && meta(&tx, &intent.ticket)?.is_none()
                && meta(&tx, &format!("main-merge:{}", intent.idea))?.is_none()
                && meta(&tx, &format!("main-merge-undone:{}", intent.idea))?.is_none(),
            "The phone publication record changed. Inspect the project before merging."
        );
        let authorized = recovery
            || (intent.current(&tx)?
                && intent.live.as_ref() == Some(&Comparison::read(&tx, &intent.idea)?));
        let published = authorized && git()?;
        if published {
            let info =
                serde_json::json!({"commit":intent.commit,"title":intent.title,"at":intent.at});
            tx.execute(
                "INSERT INTO meta(key,value) VALUES(?1,?2)",
                params![format!("main-merge:{}", intent.idea), info.to_string()],
            )?;
        } else {
            // A lost approval is not an instruction to the next autopilot
            // tick. Only a fresh explicit desktop or phone review may apply.
            tx.execute(
                "INSERT OR IGNORE INTO meta(key,value) VALUES(?1,'phone-review-required')",
                [crate::models::no_auto_merge_key(&intent.idea)],
            )?;
        }
        tx.execute(
            "INSERT INTO meta(key,value) VALUES(?1,?2)",
            params![intent.ticket, if published { "started" } else { "stale" }],
        )?;
        ensure!(
            tx.execute(
                "DELETE FROM meta WHERE key=?1 AND value=?2",
                params![KEY, row]
            )? == 1
        );
        tx.commit()?;
        Ok(published)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publication_comparison_covers_lost_inputs_outputs_and_both_producer_kinds() -> Result<()> {
        let db = Db::open_in_memory()?;
        let id = "consumer";
        db.meta_set(
            "blueprint-inputs:consumer",
            r#"[["early","task","revision"]]"#,
        )?;
        db.meta_set(
            "task-links-v1:consumer",
            r#"{"task":[{"producer":"late","queue":7}]}"#,
        )?;
        let records = [
            "plan-v1:consumer",
            "plan-copy-v2:consumer",
            "inputs-v1:consumer:task",
            "output-v1:consumer:task",
            "main-merge:early",
            "output-v1:late:task",
            "mags-pause:late/task",
        ];
        for key in records {
            db.meta_set(key, "original")?;
        }
        db.with(|c| {
            c.execute(
                "INSERT INTO decision_v2 VALUES(?1,'plan','execution-v1','bound-plan','witness',1)",
                [id],
            )
        })?;
        let read = || Comparison::read(&db.conn.lock(), id);
        let expected = read()?;
        for key in records {
            db.meta_delete(key)?;
            assert_ne!(read()?, expected, "lost {key}");
            db.meta_set(key, "original")?;
            assert_eq!(read()?, expected);
        }
        db.meta_set("output-v1:unrelated:task", "new receipt")?;
        assert_eq!(read()?, expected);
        db.with(|c| c.execute("DELETE FROM decision_v2 WHERE idea=?1", [id]))?;
        assert_ne!(read()?, expected);
        Ok(())
    }
}
