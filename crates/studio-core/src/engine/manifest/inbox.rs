//! Receipts for approved design work delivered entirely in the project journal.
use super::*;
use rusqlite::{params, Connection};

#[derive(Debug, Serialize, Deserialize, PartialEq)]
pub(super) struct Proof {
    message: i64,
    digest: String,
}

pub(in crate::engine) fn requested(spec: &blueprint::BlueprintTask) -> bool {
    candidate(spec.role, &spec.detail)
        && !spec.deps.is_empty()
        && spec.persona.is_none()
        && spec.contract == blueprint::TaskContract::default()
        && spec.produces_assets.is_empty()
        && spec.consumes_assets.is_empty()
}

pub(super) fn candidate(role: Role, detail: &str) -> bool {
    let detail = detail.to_ascii_lowercase();
    matches!(
        role,
        Role::Modeling3d | Role::UiDesign2d | Role::AnimationRigging | Role::AudioSound
    ) && (detail.contains("through the summary and peer inbox")
        || detail.contains("through the task summary and peer inbox"))
        && detail.split('.').any(|s| {
            s.trim_start().starts_with("no ")
                && s.contains("production files")
                && s.contains("paid requests")
        })
}

fn pinned(text: &str, snapshot: &str) -> bool {
    text.split(|c: char| !c.is_ascii_hexdigit())
        .any(|word| word == snapshot)
        && text.split_whitespace().any(|w| {
            w.chars()
                .any(|c| c.is_alphabetic() && !c.is_ascii_hexdigit())
        })
}

fn proof(
    c: &Connection,
    id: &str,
    input: &Input,
    summary: &str,
    sealed: Option<i64>,
) -> Result<Proof> {
    let task = &input.task;
    let card: String = c.query_row(
        "SELECT blueprint FROM ideas WHERE id=? AND gate='approved'",
        params![id],
        |r| r.get(0),
    )?;
    let bp: FeatureBlueprint = serde_json::from_str(&card)?;
    let spec = bp
        .tasks
        .iter()
        .find(|t| &t.id == task)
        .context("Missing handoff task")?;
    ensure!(
        requested(spec)
            && spec.role == input.role
            && spec.contract == input.scope
            && input.assets.is_empty()
            && input.outputs.is_empty()
            && input.retained.is_none()
            && spec
                .deps
                .iter()
                .all(|dep| input.predecessors.contains_key(dep)),
        "Expected an approved summary and peer inbox task"
    );
    let status = summary.lines().rev().find_map(|line| {
        let line = line
            .trim()
            .trim_start_matches(['-', '*', '#', ' ', '`'])
            .replace("**", "");
        let (key, value) = line.split_once(':')?;
        key.trim()
            .eq_ignore_ascii_case("status")
            .then(|| value.trim().trim_matches('`').to_owned())
    });
    ensure!(
        status.is_some_and(|s| s.eq_ignore_ascii_case("done")) && pinned(summary, &input.snapshot),
        "A completed design handoff needs STATUS: DONE and the full input revision in its summary"
    );
    let mut query = c.prepare("SELECT id,kind,body FROM team_messages WHERE sender=?1 AND target=?1 AND task=?2
       AND kind IN ('note','contract','handoff') AND (?3 IS NULL OR id=?3) AND instr(body,?4)>0 ORDER BY id DESC")?;
    let mut rows = query.query(params![id, task, sealed, input.snapshot])?;
    while let Some(row) = rows.next()? {
        let (message, kind, body): (i64, String, String) = (row.get(0)?, row.get(1)?, row.get(2)?);
        if pinned(&body, &input.snapshot) {
            let digest =
                planning::digest(&(id, task, &input.snapshot, message, kind, body, summary))?;
            return Ok(Proof { message, digest });
        }
    }
    anyhow::bail!(
        "Missing peer inbox handoff for {task} on input {}",
        input.snapshot
    )
}

pub(super) fn capture(c: &Connection, id: &str, input: &Input, summary: &str) -> Result<Proof> {
    proof(c, id, input, summary, None)
}

pub(super) fn verify(c: &Connection, id: &str, d: &Delivery) -> Result<()> {
    let Some(saved) = &d.handoff else {
        if d.changes.is_empty()
            && d.assets.is_empty()
            && d.input.scope == blueprint::TaskContract::default()
            && matches!(
                d.input.role,
                Role::Modeling3d | Role::UiDesign2d | Role::AnimationRigging | Role::AudioSound
            )
        {
            let card: String = c.query_row(
                "SELECT blueprint FROM ideas WHERE id=? AND gate='approved'",
                params![id],
                |r| r.get(0),
            )?;
            let bp: FeatureBlueprint = serde_json::from_str(&card)?;
            ensure!(
                !bp.tasks
                    .iter()
                    .any(|t| t.id == d.input.task && requested(t)),
                "Missing design handoff receipt"
            );
        }
        return Ok(());
    };
    let summary: String = c.query_row(
        "SELECT summary FROM tasks WHERE idea_id=? AND task_id=? AND status='done'",
        params![id, d.input.task],
        |r| r.get(0),
    )?;
    ensure!(
        d.commit == d.input.snapshot
            && d.changes.is_empty()
            && d.assets.is_empty()
            && d.result == planning::digest(&summary)?
            && &proof(c, id, &d.input, &summary, Some(saved.message))? == saved,
        "The saved design handoff or peer inbox message changed"
    );
    Ok(())
}
