use super::*;
use serde_json::json;

/// Opt-in, offline measurement only. Read one consistent snapshot and print
/// aggregates. A literal mention is a proxy label, never an inferred dependency.
#[test]
#[ignore = "requires an explicitly selected local project database"]
fn project_literal_reference_replay() -> Result<()> {
    let path = std::env::var_os("MAGS_REFERENCE_REPLAY_DB")
        .ok_or_else(|| anyhow::anyhow!("select a local database"))?;
    let db = Db::open_read_only(std::path::Path::new(&path))?;
    let projects = db.with(|c| {
        c.execute_batch("BEGIN DEFERRED")?;
        let mut stmt = c.prepare(
            "SELECT i.id,i.created_ms FROM ideas i WHERE i.gate='approved'
              AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-deleted:'||i.id,
                  'mags-cancelled:'||i.id,'discarded:'||i.id))
              ORDER BY i.created_ms,i.id",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
    })?;
    let token = regex::Regex::new(r"(?i)\b[a-z_][a-z0-9_]*(?:[.-][a-z0-9_]+)*\b")?;
    let mut counts = ReplayCounts::default();
    let mut scanned = 0;
    let mut covered = 0;
    let mut ambiguous = 0;
    for (idea, cutoff) in &projects {
        let docs = documents(&db, idea, *cutoff)?;
        // Label from eligible prior work across the whole history, not
        // from the ranker's potentially truncated candidate set.
        let eligible = db.with(|c| {
                let mut stmt = c.prepare(
                    "SELECT t.task_id,t.idea_id FROM tasks t JOIN ideas i ON i.id=t.idea_id
                     WHERE t.idea_id<>?1 AND i.gate='approved' AND t.status='done' AND t.updated_ms<?2
                     AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-deleted:'||i.id,
                         'mags-cancelled:'||i.id,'discarded:'||i.id))"
                )?;
                let rows = stmt.query_map(params![idea,cutoff], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?;
                rows.collect::<rusqlite::Result<Vec<_>>>()
            })?;
        let mut found = false;
        for (n, _, _) in db.tasks(idea)? {
            if n.status == TaskStatus::Cancelled {
                continue;
            }
            scanned += 1;
            let text = format!("{} {}", n.title, n.detail);
            let mentions: BTreeSet<_> = token
                .find_iter(&text)
                .map(|m| m.as_str().to_ascii_lowercase())
                .filter(|s| s.contains('-'))
                .collect();
            if mentions.is_empty() {
                continue;
            }
            let mut labels = BTreeSet::new();
            for term in mentions {
                let mut matches = eligible
                    .iter()
                    .filter(|(t, _)| t.eq_ignore_ascii_case(&term));
                if let Some(target) = matches.next() {
                    if matches.next().is_some() {
                        ambiguous += 1;
                    } else {
                        labels.insert(target);
                    }
                }
            }
            if labels.is_empty() {
                continue;
            }
            found = true;
            let mut extra = Vec::new();
            let selected = ranked_history(&db, idea, &n, *cutoff, &docs, &mut extra)?;
            let hits = selected
                .iter()
                .filter(|d| labels.contains(&(d.task.clone(), d.idea.clone())))
                .count();
            counts.queries += 1;
            counts.required += labels.len();
            counts.recovered += hits;
            counts.complete += usize::from(hits == labels.len());
            counts.emitted += selected.len();
            counts.stale += selected
                .iter()
                .filter(|d| d.updated > *cutoff || d.idea == *idea)
                .count();
        }
        covered += usize::from(found);
    }
    db.with(|c| c.execute_batch("ROLLBACK"))?;
    anyhow::ensure!(
        counts.queries > 0,
        "no qualifying cross-workflow references"
    );
    println!(
        "{}",
        json!({"scanned":scanned,"workflows":projects.len(),"withReferences":covered,
        "queries":counts.queries,"explicitReferences":counts.required,"recoveredAtFive":counts.recovered,
        "completeQueries":counts.complete,"excludedAmbiguous":ambiguous,"emitted":counts.emitted,
        "futureOrSelf":counts.stale})
    );
    assert_eq!(counts.stale, 0);
    Ok(())
}

#[derive(Default)]
struct ReplayCounts {
    queries: usize,
    required: usize,
    recovered: usize,
    complete: usize,
    emitted: usize,
    stale: usize,
}
