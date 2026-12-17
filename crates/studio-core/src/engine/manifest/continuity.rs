//! A missing execution plan must never relax the approved task contract.
//! Keep the original v1 plan for old readers and a separately checksummed
//! copy tied to this exact idea incarnation and approved card. This local
//! checksum detects incomplete restores, not a malicious database writer.
use super::*;
use rusqlite::{Connection, OptionalExtension, params};

pub(in crate::engine) const HOLD: &str = "Cannot verify the approved execution plan. Restore the matching project journal and blueprint. Completed tasks are preserved.";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanCopy {
    plan: Plan,
    checksum: String,
}

fn keys(id: &str) -> (String, String) {
    (format!("plan-v1:{id}"), format!("plan-copy-v2:{id}"))
}

// Keep a witness outside meta as well. If the entire metadata table was
// lost, even an otherwise indistinguishable quick edit must stay bound.
fn witness(c: &Connection, id: &str) -> rusqlite::Result<Option<String>> {
    c.query_row(
        "SELECT evidence FROM decision_v2 WHERE idea=?1 AND task='plan'
        AND revision='execution-v1' AND reference='bound-plan'",
        [id],
        |r| r.get(0),
    )
    .optional()
}

fn record(c: &Connection, id: &str, checksum: &str) -> Result<()> {
    c.execute(
        "INSERT INTO decision_v2 VALUES(?1,'plan','execution-v1','bound-plan',?2,?3)
         ON CONFLICT(idea,task,revision,reference) DO UPDATE SET evidence=excluded.evidence,
         at_ms=excluded.at_ms WHERE evidence<>excluded.evidence",
        params![id, checksum, crate::db::now_ms()],
    )?;
    Ok(())
}

fn fingerprint(c: &Connection, id: &str, plan: &Plan, restoring: bool) -> Result<String> {
    let (seq, created, gate, raw): (i64, i64, String, String) = c
        .query_row(
            "SELECT seq,created_ms,gate,blueprint FROM ideas WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .context(HOLD)?;
    ensure!(
        seq > 0 && created > 0 && (!restoring || gate == "approved"),
        HOLD
    );
    ensure!(
        plan.base.len() == 40 && Oid::from_str(&plan.base).is_ok_and(|o| !o.is_zero()),
        HOLD
    );
    // The normal serializer stores exactly the bytes hashed at approval.
    // Legacy cards may use a different property order or omit default fields.
    ensure!(
        crate::phone_assets::digest(&raw) == plan.revision
            || planning::digest(&serde_json::from_str::<FeatureBlueprint>(&raw).context(HOLD)?)?
                == plan.revision,
        HOLD
    );
    planning::digest(&("plan-copy-v2", id, seq, created, plan))
}

pub(super) fn bind(studio: &Studio, id: &str, plan: Plan) -> Result<()> {
    let (primary, backup) = keys(id);
    studio.db.with(|c| {
        let tx = c.unchecked_transaction()?;
        let result = (|| -> Result<()> {
            let checksum = fingerprint(&tx, id, &plan, false)?;
            if tx.query_row("SELECT gate='approved' FROM ideas WHERE id=?1", [id], |r| {
                r.get::<_, bool>(0)
            })? {
                ensure!(
                    witness(&tx, id)?.is_none_or(|prior| prior == checksum),
                    HOLD
                );
            }
            record(&tx, id, &checksum)?;
            let raw = serde_json::to_string(&plan)?;
            let copy = serde_json::to_string(&PlanCopy { plan, checksum })?;
            tx.execute(
                "INSERT INTO meta(key,value) VALUES(?1,?2),(?3,?4)
                ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![primary, raw, backup, copy],
            )?;
            Ok(())
        })();
        if result.is_ok() {
            tx.commit()?;
        }
        Ok(result)
    })?
}

// Rows from before execution plans have no input/output receipts or typed
// handoff guarantees. An explicit legacy owner reconciliation can record an
// asset producer. It cannot authorize a typed file or mandatory method.
fn legacy(c: &Connection, id: &str, reviewing_owners: bool) -> Result<()> {
    ensure!(witness(c, id)?.is_none(), HOLD);
    let modern: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM meta WHERE
          (key>='inputs-v1:'||?1||':' AND key<'inputs-v1:'||?1||';') OR
          (key>='output-v1:'||?1||':' AND key<'output-v1:'||?1||';') OR
          (key>='autopilot-approved:'||?1||':' AND key<'autopilot-approved:'||?1||';') OR
          (key>='desktop-approved:'||?1||':' AND key<'desktop-approved:'||?1||';') OR
          key IN ('preflight-v1:'||?1,'prepared-input:'||?1))",
        [id],
        |r| r.get(0),
    )?;
    ensure!(!modern, HOLD);
    let row: Option<(String, Option<String>)> = c
        .query_row(
            "SELECT prompt,blueprint FROM ideas WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((prompt, raw)) = row else {
        return Ok(());
    };
    ensure!(!prompt.contains(crate::module_path::MANIFEST), HOLD);
    let Some(raw) = raw else { return Ok(()) };
    let bp: FeatureBlueprint = serde_json::from_str(&raw).context(HOLD)?;
    for task in &bp.tasks {
        let mut contract = task.contract.clone();
        // These checks are independently enforced by required_runs and
        // acceptance on the final candidate, including older QA-only cards.
        contract.checks.retain(|kind| {
            !matches!(
                kind.as_str(),
                "console"
                    | "rendering"
                    | "independent-peers"
                    | "owner-review"
                    | "compile"
                    | "edit-mode"
                    | "play-mode"
            )
        });
        ensure!(contract == blueprint::TaskContract::default(), HOLD);
    }
    if !reviewing_owners && bp.tasks.iter().any(|t| !t.produces_assets.is_empty()) {
        ensure!(
            c.query_row(
                "SELECT EXISTS(SELECT 1 FROM decision_v2 WHERE idea=?1
            AND task='plan' AND reference='staged-review' AND evidence=?2)",
                params![id, crate::phone_assets::digest(&raw)],
                |r| r.get::<_, bool>(0)
            )?,
            HOLD
        );
    }
    Ok(())
}

/// Only the explicit reconciliation of an old, failed staged review may
/// inspect a legacy asset producer before the owner records their decision.
pub(crate) fn can_reconcile(c: &Connection, id: &str) -> rusqlite::Result<bool> {
    let (primary, copy) = keys(id);
    let unbound = c.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM meta WHERE key IN (?1,?2))",
        params![primary, copy],
        |r| r.get::<_, bool>(0),
    )?;
    Ok(unbound && legacy(c, id, true).is_ok())
}

/// Always run under the caller's snapshot. Only the ordinary owner read may
/// repair a missing copy. A conflicting record is never overwritten.
pub(super) fn resolve(c: &Connection, id: &str, repair: bool) -> Result<Option<Plan>> {
    let (primary, backup) = keys(id);
    let (raw, copy): (Option<String>, Option<String>) = c.query_row(
        "SELECT (SELECT value FROM meta WHERE key=?1),(SELECT value FROM meta WHERE key=?2)",
        params![primary, backup],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let copy: Option<PlanCopy> = copy
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .context(HOLD)?;
    let plan: Plan = match (&raw, &copy) {
        (Some(raw), _) => serde_json::from_str(raw).context(HOLD)?,
        (None, Some(p)) => p.plan.clone(),
        (None, None) => {
            legacy(c, id, false)?;
            return Ok(None);
        }
    };
    let checksum = fingerprint(c, id, &plan, raw.is_none())?;
    if let Some(existing) = &copy {
        ensure!(existing.checksum == checksum && existing.plan == plan, HOLD);
    }
    match witness(c, id)? {
        Some(expected) => ensure!(expected == checksum, HOLD),
        None if repair => record(c, id, &checksum)?,
        None => {}
    }
    if repair && raw.is_none() {
        c.execute(
            "INSERT INTO meta(key,value) VALUES(?1,?2)",
            params![primary, serde_json::to_string(&plan)?],
        )?;
    }
    if repair && copy.is_none() {
        // First verified read of a pre-upgrade v1 plan.
        c.execute(
            "INSERT INTO meta(key,value) VALUES(?1,?2)",
            params![
                backup,
                serde_json::to_string(&PlanCopy {
                    plan: plan.clone(),
                    checksum
                })?
            ],
        )?;
    }
    Ok(Some(plan))
}

pub(super) fn read(studio: &Studio, id: &str) -> Result<Option<Plan>> {
    studio.db.with(|c| {
        let tx = c.unchecked_transaction()?;
        let result = resolve(&tx, id, true);
        if result.is_ok() {
            tx.commit()?;
        }
        Ok(result)
    })?
}

pub(crate) fn is_bound(c: &Connection, id: &str) -> Result<bool> {
    Ok(resolve(c, id, false)?.is_some())
}

pub(super) fn check_input(c: &Connection, id: &str, task: &str, input: &Input) -> Result<()> {
    let stored: String = c
        .query_row(
            "SELECT value FROM meta WHERE key=?1",
            [format!("inputs-v1:{id}:{task}")],
            |r| r.get(0),
        )
        .context(HOLD)?;
    ensure!(
        input.task == task && serde_json::from_str::<Input>(&stored).context(HOLD)? == *input,
        HOLD
    );
    let card: String = c
        .query_row(
            "SELECT blueprint FROM ideas WHERE id=?1 AND gate='approved'",
            [id],
            |r| r.get(0),
        )
        .context(HOLD)?;
    let bp: FeatureBlueprint = serde_json::from_str(&card).context(HOLD)?;
    let spec = bp.tasks.iter().find(|t| t.id == task).context(HOLD)?;
    ensure!(
        input.scope == spec.contract
            && input.role == spec.role
            && input.outputs == spec.produces_assets,
        HOLD
    );
    Ok(())
}

/// Gate the same transaction that stores Done and the optional cloud receipt.
/// A disappearing plan after verification must also roll back asset claims.
pub(crate) fn check_completion(
    c: &Connection,
    id: &str,
    task: &str,
    receipt: Option<&str>,
) -> Result<()> {
    let Some(plan) = resolve(c, id, false)? else {
        ensure!(
            !receipt.is_some_and(|r| serde_json::from_str::<Delivery>(r).is_ok()),
            HOLD
        );
        return Ok(());
    };
    let delivery: Delivery = serde_json::from_str(receipt.context(HOLD)?).context(HOLD)?;
    ensure!(delivery.input.plan == plan, HOLD);
    check_input(c, id, task, &delivery.input)
}

#[cfg(test)]
mod tests;
