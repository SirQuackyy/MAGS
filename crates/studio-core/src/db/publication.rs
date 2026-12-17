//! One project checkout, one durable publication in flight. No live approval
//! can be reused by recovery. The only terminal actions are recording a
//! publication that already happened, or invalidating the old ticket.
use super::*;
use crate::phone_assets::digest;
use anyhow::ensure;
use rusqlite::TransactionBehavior;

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

    pub(crate) fn stage_phone_publication(&self, intent: &Intent) -> Result<bool> {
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
        let published = (recovery || intent.current(&tx)?) && git()?;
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
