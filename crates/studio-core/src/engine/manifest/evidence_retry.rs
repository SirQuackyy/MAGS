//! An asset role may own a JSON-only evidence task. A separate repair card
//! cannot write another idea's staging area. Keep the original checkout,
//! review and output history, and never reopen an asset-producing task.
use super::*;
use crate::db::Db;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::json;

fn check_seal(
    repo: &Repository,
    id: &str,
    producer: &str,
    old: &Delivery,
    review: &Input,
) -> Result<()> {
    let input = &old.input;
    let scope = &input.scope;
    let target = format!("_Staging/{id}/audio/evidence/{producer}/");
    ensure!(
        input.role == Role::AudioSound
            && review.role == input.role
            && !scope.required_files.is_empty()
            && scope.targets == [target.clone()]
            && *scope
                == (blueprint::TaskContract {
                    targets: scope.targets.clone(),
                    required_files: scope.required_files.clone(),
                    checks: vec!["changed-files".into()],
                    ..Default::default()
                })
            && review.scope.read_only
            && review.predecessors.len() == 1
            && review.predecessors.get(producer) == Some(&old.commit)
            && old.assets.is_empty()
            && [input, review]
                .iter()
                .all(|i| i.outputs.is_empty() && i.assets.is_empty() && i.retained.is_none()),
        "Expected a read-only review of a JSON-only audio evidence task"
    );
    let tip = repo.find_commit(old.commit.parse()?)?;
    let start = repo.find_commit(input.snapshot.parse()?)?;
    let tree = tip.tree()?;
    ensure!(
        repo.refname_to_id(&output_reference(id, producer, &old.commit)?)? == tip.id()
            && tree.id().to_string() == old.tree
            && repo.graph_descendant_of(tip.id(), start.id())?
            && repo.find_commit(review.snapshot.parse()?)?.tree_id() == tree.id(),
        "Review snapshot or original producer pin changed"
    );
    let diff = repo.diff_tree_to_tree(Some(&start.tree()?), Some(&tree), None)?;
    ensure!(
        diff.deltas().len() == old.changes.len() && old.changes.len() == scope.required_files.len(),
        "Expected only declared evidence changes"
    );
    let mut files = BTreeSet::new();
    for d in diff.deltas() {
        let e = d.new_file();
        let path = e
            .path()
            .and_then(Path::to_str)
            .context("Invalid evidence path")?;
        ensure!(
            path.strip_prefix(&target)
                .is_some_and(|p| !p.contains('/') && !p.contains('\\') && p.ends_with(".json"))
                && matches!(e.mode(), git2::FileMode::Blob)
                && old.changes.get(path) == Some(&Some(e.id().to_string()))
                && scope.required_files.iter().any(|p| p == path)
                && files.insert(path.to_string()),
            "Undeclared evidence change"
        );
        serde_json::from_slice::<Value>(repo.find_blob(e.id())?.content())?;
    }
    for (item, oid) in [(input, tip.id()), (review, review.snapshot.parse()?)] {
        let name = worktree::WorktreeManager::task_name(id, item.role, &item.task);
        let dir = repo
            .workdir()
            .context("Missing project")?
            .join("worktrees")
            .join(&name);
        let local = Repository::open(&dir)?;
        ensure!(
            local.is_worktree()
                && local.commondir().canonicalize()? == repo.commondir().canonicalize()?
                && local.head()?.shorthand()? == format!("studio/{id}/{name}")
                && local.head()?.target() == Some(oid)
                && local.state() == git2::RepositoryState::Clean
                && git(&dir, &["status", "--porcelain", "--untracked-files=all"])?.is_empty(),
            "Preserve changes in the original {} checkout first",
            item.task
        );
    }
    Ok(())
}

// Reconstruct historical requests only from the last message on the
// failed attempt. Never infer permission from a diagnosis or title.
fn retry(
    c: &Connection,
    repo: &Repository,
    id: &str,
    review: &str,
    apply: Option<(&str, &str)>,
) -> Result<Value> {
    let branch = crate::db::retry_branch::plan(c, id, review)?
        .context("Review branch is not idle and retryable")?;
    let raw: String = c.query_row(
        "SELECT blueprint FROM ideas WHERE id=? AND gate='approved'",
        [id],
        |r| r.get(0),
    )?;
    let card: FeatureBlueprint = serde_json::from_str(&raw)?;
    let producer =
        super::super::recovery::review_producer(&card, review).context("Not a handoff review")?;
    let meta = |key: &str| {
        c.query_row("SELECT value FROM meta WHERE key=?", [key], |r| {
            r.get::<_, String>(0)
        })
        .optional()
    };
    let output = format!("output-v1:{id}:{producer}");
    let raw = meta(&output)?.context("Missing producer receipt")?;
    let old: Delivery = serde_json::from_str(&raw)?;
    let previous = meta(&format!("inputs-v1:{id}:{review}"))?.context("Missing review receipt")?;
    let before: Input = serde_json::from_str(&previous)?;
    let plan = continuity::resolve(c, id, false)?.context("Missing execution plan")?;
    ensure!(
        old.input.plan == plan && before.plan == plan,
        "Execution plan changed"
    );
    continuity::check_input(c, id, producer, &old.input)?;
    continuity::check_input(c, id, review, &before)?;
    check_seal(repo, id, producer, &old, &before)?;
    let (summary,message,failed):(String,String,i64)=c.query_row(
        "SELECT t.summary,(SELECT body FROM thread_events WHERE thread_id=t.thread_id AND kind='agent-message' ORDER BY ts_ms DESC, rowid DESC LIMIT 1),
        (SELECT max(seq) FROM workflow_events WHERE idea=?1 AND task=?2 AND kind='task' AND state='failed')
        FROM tasks t WHERE idea_id=?1 AND task_id=?2 AND status='failed' AND deps=json_array(?3)",
        params![id,review,producer],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    let stop = super::super::recovery::blocked_reason(&message).context("No final blocker")?;
    let reason = stop.reason();
    ensure!(
        !reason.is_empty()
            && summary.contains(reason)
            && super::super::recovery::requests_producer_repair(&message, producer),
        "No matching explicit producer repair finding"
    );
    let finding = super::super::recovery::repair_finding(&message, reason);
    let request = format!("review-repair-v1:{id}:{review}:{}", old.commit);
    let history = format!("evidence-repair-history-v1:{id}:{producer}:{}", old.commit);
    let existing = meta(&request)?;
    let record = json!({"producer":producer,"review":review,"commit":old.commit,"tree":old.tree,
        "plan":plan.revision,"finding":finding,"reviewFailureSequence":failed});
    if let Some(s) = existing.as_deref() {
        let saved: Value = serde_json::from_str(s)?;
        ensure!(
            record
                .as_object()
                .unwrap()
                .iter()
                .all(|(k, v)| &saved[k] == v),
            "Existing repair request changed"
        );
    }
    let mut pending = BTreeSet::new();
    let mut held = BTreeMap::new();
    for task in &card.tasks {
        let t = &task.id;
        if task.deps.iter().any(|dep| dep == producer) && t != review {
            ensure!(
                task.deps.iter().any(|dep| dep == review),
                "A consumer bypasses this review"
            );
        }
        if t == producer || t == review {
            ensure!(
                task.produces_assets.is_empty()
                    && task.consumes_assets.is_empty()
                    && meta(&format!("saved-verification-v1:{id}:{t}"))?.is_none(),
                "Task has assets or pending verification"
            );
        }
        if t == producer {
            continue;
        }
        if branch.tasks.contains(t) {
            ensure!(
                meta(&format!("output-v1:{id}:{t}"))?.is_none(),
                "Dependent already delivered"
            );
            if t != review {
                let seq:i64=c.query_row("SELECT coalesce(max(seq),0) FROM workflow_events WHERE idea=?1 AND task=?2 AND kind='task' AND state='cancelled'
                    AND EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND task_id=?2 AND attempts=0 AND status='cancelled' AND thread_id IS NULL AND summary IS NULL)",
                    params![id,t],|r|r.get(0))?;
                ensure!(
                    seq > failed && meta(&format!("inputs-v1:{id}:{t}"))?.is_none(),
                    "Unrelated cancellation"
                );
                held.insert(t.clone(), seq);
            }
            pending.insert(t.clone());
        } else {
            ensure!(
                !task
                    .deps
                    .iter()
                    .any(|dep| dep == producer || branch.tasks.contains(dep)),
                "Another consumer has used this producer"
            );
        }
    }
    ensure!(pending.len()==branch.tasks.len() && pending.contains(review)
        && meta(&history)?.is_none() && meta(&format!("repair-draft-queued-v1:{request}"))?.is_none()
        && !c.query_row("SELECT EXISTS(SELECT 1 FROM meta WHERE key LIKE 'repair-draft-link:%' AND json_extract(value,'$.request')=?1)",[&request],|r|r.get::<_,bool>(0))?,
        "Repair has already been handled or is linked to a separate workflow");
    let prior: String = c.query_row(
        "SELECT summary FROM tasks WHERE idea_id=?1 AND task_id=?2 AND status='done'",
        params![id, producer],
        |r| r.get(0),
    )?;
    pending.insert(producer.to_string());
    let digest = planning::digest(&(
        &branch.revision,
        &raw,
        &previous,
        &existing,
        &record,
        &held,
        &prior,
        &pending,
    ))?;
    let plan = json!({"revision":digest,"tasks":pending,"request":record});
    let Some((ticket, expected)) = apply else {
        return Ok(plan);
    };
    ensure!(
        digest == expected && !ticket.trim().is_empty(),
        "Review has changed since preview"
    );
    ensure!(
        meta(&format!("mags-desktop-retry:{ticket}"))?.is_none(),
        "Retry ticket was already used"
    );
    let mut record = record;
    record["heldDependents"] = json!(held);
    if existing.is_none() {
        c.execute(
            "INSERT INTO meta(key,value) VALUES(?,?)",
            params![request, record.to_string()],
        )?;
    }
    c.execute(
        "INSERT INTO meta(key,value) VALUES(?,?)",
        params![
            history,
            json!({"output":raw,"summary":prior,
        "review":summary,"revision":digest,"ticket":ticket,"request":record})
            .to_string()
        ],
    )?;
    ensure!(
        c.execute(
            "DELETE FROM meta WHERE key=? AND value=?",
            params![output, raw]
        )? == 1,
        "Missing original output"
    );
    let advisory=format!("Correct only the declared JSON evidence, starting at {}. Preserve owner holds. No assets, purchases, generation or submissions. Verify the following reviewer finding independently.\n{}",old.commit,finding);
    let count = c.execute(
        "UPDATE tasks SET status='pending',retries=0,updated_ms=?2,
        summary=CASE WHEN task_id=?3 THEN ?4 ELSE summary END
        WHERE idea_id=?1 AND task_id IN (SELECT value FROM json_each(?5))
        AND ((task_id=?3 AND status='done') OR (task_id<>?3 AND status IN ('failed','cancelled')))",
        params![
            id,
            crate::db::now_ms(),
            producer,
            advisory,
            serde_json::to_string(&pending)?
        ],
    )?;
    ensure!(count == pending.len(), "Review branch changed");
    Db::record_retry(c, id, Some((ticket, &digest)), count)?;
    Ok(plan)
}

impl Db {
    /// Local operator only. A preview is bound to the producer and reviewer
    /// receipts, the exact finding and every downstream cancellation.
    pub fn retry_evidence_review(
        &self,
        repo: &Repository,
        id: &str,
        review: &str,
        apply: Option<(&str, &str)>,
    ) -> Result<Value> {
        if apply.is_some() {
            self.with_durable_transaction(|tx| retry(tx, repo, id, review, apply))
        } else {
            self.with(|c| {
                let tx = c.unchecked_transaction()?;
                Ok(retry(&tx, repo, id, review, None))
            })?
        }
    }
}
