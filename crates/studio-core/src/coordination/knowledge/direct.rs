//! The recent similarity window must not hide an explicitly named task or
//! current checkpoint. Use the same scoped projection for direct citations.
//! Never add query-specific rows to the cached corpus.
use super::*;

const TASKS: &str = " AND t.task_id COLLATE NOCASE IN (SELECT value FROM json_each(?3))";
const CHECKPOINTS: &str = " AND (t.idea_id,t.task_id) IN (
    SELECT idea,task FROM artifacts WHERE revision COLLATE NOCASE IN (SELECT value FROM json_each(?3))
    AND stamp<=?2)
    AND current_revision COLLATE NOCASE IN (SELECT value FROM json_each(?3))";

fn lookup_sql(predicate: &str) -> String {
    format!("{PROJECTION}{predicate} ORDER BY t.updated_ms DESC,t.idea_id,t.task_id LIMIT 5")
}

pub(super) fn references(
    db: &Db,
    idea: &str,
    cutoff: i64,
    ids: &BTreeSet<String>,
) -> Result<Vec<Document>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let revisions = ids
        .iter()
        .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .collect::<Vec<_>>();
    let tasks = serde_json::to_string(ids)?;
    let hashes = (!revisions.is_empty())
        .then(|| serde_json::to_string(&revisions))
        .transpose()?;
    db.with(|c| {
        let tx = c.unchecked_transaction()?;
        let mut found = Vec::new();
        for (predicate, keys) in [(CHECKPOINTS, hashes.as_ref()), (TASKS, Some(&tasks))] {
            let Some(keys) = keys else { continue };
            let mut stmt = tx.prepare_cached(&lookup_sql(predicate))?;
            for row in stmt.query_map(params![idea, cutoff, keys], document)? {
                found.push(row?);
            }
        }
        Ok(found)
    })
}

pub(super) fn merge<'a>(
    selected: &mut Vec<&'a Document>,
    direct: &'a [Document],
    ids: &BTreeSet<String>,
) {
    // Replace a stale first read with the later projection of the same task.
    // In each class prefer the existing rank, then direct lookup order.
    for d in direct {
        if let Some(prior) = selected
            .iter_mut()
            .find(|r| r.idea == d.idea && r.task == d.task)
        {
            *prior = d;
        } else {
            selected.push(d);
        }
    }
    selected.sort_by_key(|d| {
        (
            std::cmp::Reverse(
                d.revision
                    .as_ref()
                    .is_some_and(|r| ids.contains(&r.to_ascii_lowercase())),
            ),
            std::cmp::Reverse(ids.contains(&d.task.to_ascii_lowercase())),
        )
    });
    selected.truncate(5);
}
