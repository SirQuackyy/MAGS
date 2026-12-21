//! A pre-plan card can already assign every submission to its specialist.
//! Confirm those assignments explicitly without rewriting the card or
//! granting approval to any individual asset. Never used by auto-recovery.
use super::*;

pub(in crate::engine) const REVIEW: &str =
    "Confirm the existing asset owners in the desktop workflow before production can resume.";

fn assignments(
    c: &Connection,
    id: &str,
    raw: &str,
    bp: &FeatureBlueprint,
) -> Result<(String, String)> {
    // verify_origin also permits unmarked quick edits. Require positive
    // provenance here and only the unmodified, original approved card.
    let pin: String = c
        .query_row(
            "SELECT value FROM meta WHERE key='legacy-card-v1:'||?1",
            [id],
            |r| r.get(0),
        )
        .optional()?
        .context(HOLD)?;
    ensure!(
        approval(c, id)? == Some(crate::phone_assets::digest(raw)),
        HOLD
    );
    let mut normalized = bp.clone();
    normalized.resolve_staged_reviews()?;
    ensure!(
        serde_json::to_value(&normalized)? == serde_json::to_value(bp)?,
        HOLD
    );
    // Rebuild the graph, including its unique specialist and dependency checks.
    archive::check_tasks(c, id, raw)?;
    let mut rows = Vec::new();
    for task in bp.tasks.iter().filter(|t| !t.produces_assets.is_empty()) {
        ensure!(task.detail.contains("submit_for_review"), HOLD);
        rows.push(format!(
            "{} → {} ({})",
            task.produces_assets.join(", "),
            task.id,
            task.role.dir()
        ));
    }
    ensure!(!rows.is_empty(), HOLD);
    Ok((pin, rows.join(" · ")))
}

// Called only after legacy() has checked the incarnation, approval, task
// contracts and absence of any evidence of a modern execution plan.
pub(super) fn verify(c: &Connection, id: &str, raw: &str, bp: &FeatureBlueprint) -> Result<()> {
    let (pin, _) = assignments(c, id, raw, bp).context(HOLD)?;
    let decision: Option<(String, String)> = c
        .query_row(
            "SELECT revision,evidence FROM decision_v2 WHERE idea=?1 AND task='plan'
         AND reference='asset-owners-v1'",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((revision, evidence)) = decision else {
        ensure!(reviewable_card(c, id)?.is_some(), HOLD);
        anyhow::bail!(REVIEW);
    };
    ensure!(
        revision == pin && evidence == crate::phone_assets::digest(raw),
        HOLD
    );
    Ok(())
}

fn reviewable_card(c: &Connection, id: &str) -> Result<Option<String>> {
    Ok(c.query_row(
        "SELECT blueprint FROM ideas WHERE id=?1 AND gate='approved'
         AND EXISTS(SELECT 1 FROM meta WHERE key='legacy-card-v1:'||?1)
         AND EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND status IN ('pending','failed'))
         AND NOT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND status NOT IN ('pending','done','failed','cancelled'))
         AND NOT EXISTS(SELECT 1 FROM decision_v2 WHERE idea=?1 AND task='plan'
            AND reference IN ('staged-review','asset-owners-v1'))
         AND NOT EXISTS(SELECT 1 FROM review_items WHERE idea_id=?1)
         AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('main-merge:'||?1,'mags-deleted:'||?1,
            'mags-pause:'||?1,'discarded:'||?1,'mags-cancelled:'||?1,'service-drain-v2')
            OR instr(key,'effect-v1:'||?1||':')=1 OR instr(key,'mags-pause:'||?1||'/')=1
            OR instr(key,'mags-drain:'||?1||'/')=1)",
        [id], |r| r.get(0),
    ).optional()?)
}

fn proposal(c: &Connection, id: &str) -> Result<Option<(String, String)>> {
    let Some(raw) = reviewable_card(c, id)? else {
        return Ok(None);
    };
    if !can_reconcile(c, id)? {
        return Ok(None);
    }
    let bp: FeatureBlueprint = serde_json::from_str(&raw)?;
    Ok(assignments(c, id, &raw, &bp).ok())
}

impl crate::db::Db {
    pub fn legacy_asset_owners(&self, id: &str) -> Result<Option<(String, String)>> {
        self.with(|c| {
            let tx = c.unchecked_transaction()?;
            Ok(proposal(&tx, id))
        })?
    }

    pub fn confirm_legacy_asset_owners(&self, id: &str, revision: &str) -> Result<()> {
        self.with_durable_transaction(|tx| {
            let (pin, _) = proposal(tx, id)?.context("This owner review is no longer available")?;
            ensure!(
                pin == revision,
                "The approved card changed. Review it again."
            );
            tx.execute(
                "INSERT INTO decision_v2 VALUES(?1,'plan',?2,'asset-owners-v1',?3,?4)",
                params![
                    id,
                    pin,
                    approval(tx, id)?.context(HOLD)?,
                    crate::db::now_ms()
                ],
            )?;
            ensure!(resolve(tx, id, false)?.is_none(), HOLD);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    #[test]
    fn existing_owners_require_explicit_confirmation_of_the_unchanged_card() -> Result<()> {
        let db = Db::open_in_memory()?;
        let id = db.create_idea("Direct submission", "Legacy", "Full-Feature", None)?;
        let mut bp = crate::blueprint::tests::sample();
        bp.tasks[1].produces_assets.push("hook-model".into());
        bp.tasks[1].detail = "Use submit_for_review for hook-model".into();
        db.set_blueprint(&id, &bp)?;
        db.set_gate(&id, GateState::Approved)?;
        let tasks = bp.to_dag()?.nodes().cloned().collect::<Vec<_>>();
        db.upsert_tasks(&id, &tasks)?;
        // Simulate a completed task imported from the old journal. New
        // completions are guarded until the owner confirms this card.
        assert!(db
            .set_task_status(&id, "core", crate::dag::TaskStatus::Done)
            .is_err());
        db.with(|c| {
            c.execute(
                "UPDATE tasks SET status='done' WHERE idea_id=?1 AND task_id='core'",
                [&id],
            )
        })?;
        let (seq, created, raw): (i64, i64, String) = db.with(|c| {
            c.query_row(
                "SELECT seq,created_ms,blueprint FROM ideas WHERE id=?1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
        })?;
        let approved = crate::phone_assets::digest(&raw);
        db.meta_set(&format!("autopilot-approved:{id}:{approved}"), "started")?;
        assert!(db.legacy_asset_owners(&id)?.is_none());
        let pin = planning::digest(&("legacy-card-v1", &id, seq, created, &approved))?;
        db.meta_set(&format!("legacy-card-v1:{id}"), &pin)?;
        let read = || db.with(|c| Ok(is_bound(c, &id)))?;
        assert_eq!(read().unwrap_err().to_string(), REVIEW);
        let (revision, owners) = db.legacy_asset_owners(&id)?.context("missing review")?;
        assert_eq!(owners, "hook-model → hook (3d-modeling)");
        assert!(db.propose_reconciliation(&id)?.is_none());
        assert!(db.confirm_legacy_asset_owners(&id, "stale").is_err());
        for key in [
            format!("mags-pause:{id}"),
            format!("plan-copy-v2:{id}"),
            format!("inputs-v1:{id}:hook"),
        ] {
            db.meta_set(&key, "partial")?;
            assert!(db.legacy_asset_owners(&id)?.is_none());
            assert!(db.confirm_legacy_asset_owners(&id, &revision).is_err());
            db.meta_delete(&key)?;
        }
        db.set_task_status(&id, "hook", crate::dag::TaskStatus::Running)?;
        assert_eq!(read().unwrap_err().to_string(), HOLD);
        assert!(db.confirm_legacy_asset_owners(&id, &revision).is_err());
        db.set_task_status(&id, "hook", crate::dag::TaskStatus::Pending)?;
        db.with(|c| c.execute("UPDATE tasks SET title='Changed' WHERE task_id='hook'", []))?;
        assert!(db.confirm_legacy_asset_owners(&id, &revision).is_err());
        db.with(|c| {
            c.execute(
                "UPDATE tasks SET title='Hook model' WHERE task_id='hook'",
                [],
            )
        })?;
        db.confirm_legacy_asset_owners(&id, &revision)?;
        assert!(!read()?);
        db.with(|c| c.execute("UPDATE decision_v2 SET evidence='stale' WHERE idea=?1 AND reference='asset-owners-v1'", [&id]))?;
        assert!(read().is_err());
        db.with(|c| {
            c.execute(
                "UPDATE decision_v2 SET evidence=?2 WHERE idea=?1 AND reference='asset-owners-v1'",
                params![id, approved],
            )
        })?;
        assert!(!read()?);
        assert!(db.confirm_legacy_asset_owners(&id, &revision).is_err());
        assert!(db.legacy_asset_owners(&id)?.is_none());
        assert!(db.review_items(None)?.is_empty());
        assert!(db.with(|c| c.query_row("SELECT blueprint=?2 AND EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND task_id='core' AND status='done') FROM ideas WHERE id=?1",params![id,raw],|r| r.get::<_,bool>(0)))?);
        db.with(|c| {
            c.execute(
                "UPDATE ideas SET blueprint=blueprint||' ' WHERE id=?1",
                [&id],
            )
        })?;
        assert!(read().is_err());
        Ok(())
    }
}
