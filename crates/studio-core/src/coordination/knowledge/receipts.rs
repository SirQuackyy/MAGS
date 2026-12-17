//! Only cite a receipt that still describes the approved work and the inputs
//! supplied to this consumer. The engine retains responsibility for Git object,
//! output, QA and publication verification. These lookups never open a checkout.
use super::{meta_json, Connection, Digest, OptionalExtension, Sha256, TaskNode};
use crate::blueprint::BlueprintTask;
use rusqlite::params;
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub(super) struct Approved<'a> {
    pub task: &'a BlueprintTask,
    pub revision: String,
    pub producers: Vec<(&'a TaskNode, &'a BlueprintTask)>,
}

#[derive(Default)]
pub(super) struct References {
    pub receipts: BTreeMap<String, String>,
    pub assets: BTreeMap<String, String>,
}

fn pin(value: &Value, size: usize) -> bool {
    value.as_str().is_some_and(|s| {
        s.len() == size && s.bytes().all(|c| c.is_ascii_hexdigit()) && s.bytes().any(|b| b != b'0')
    })
}

fn matches_input(input: &Value, plan: &Value, task: &BlueprintTask) -> bool {
    input["plan"] == *plan
        && input["task"] == task.id
        && input["role"] == task.role.dir()
        && input["scope"] == json!(task.contract)
        && input["outputs"] == json!(task.produces_assets)
        && input["predecessors"].is_object()
        && input["assets"].is_object()
        && pin(&input["snapshot"], 40)
}

fn reviewed(
    tx: &Connection,
    idea: &str,
    asset: &str,
    producer: &BlueprintTask,
    supplied: &Value,
    cutoff: i64,
) -> rusqlite::Result<bool> {
    // Select the latest revision *before* checking eligibility. A pending
    // replacement must not make an older accepted revision look current.
    if !pin(&supplied["sha256"], 64)
        || !pin(&supplied["object"], 40)
        || !pin(&supplied["importer"][0], 40)
        || !pin(&supplied["importer"][1], 64)
        || !supplied["companions"].is_object()
        || !pin(&supplied["recipe"], 64)
    {
        return Ok(false);
    }
    let raw: Option<String> = tx.query_row(
        "SELECT auto_report FROM review_items
          WHERE id=(SELECT id FROM review_items WHERE idea_id=?1 AND asset_id=?2 ORDER BY id DESC LIMIT 1)
            AND id=?3 AND revision=?4 AND role=?5 AND status IN ('accepted','imported')
            AND sha256=?6 AND path=?7 AND destination=?8 AND created_ms<=?9 AND decided_ms<=?9
            AND length(CAST(auto_report AS BLOB))<=262144",
        params![idea,asset,supplied["review"].as_i64(),supplied["revision"].as_i64(),
            producer.role.dir(),supplied["sha256"].as_str(),supplied["source"].as_str(),
            supplied["destination"].as_str(),cutoff], |r| r.get(0)
    ).optional()?;
    // The delivery records the canonical JSON digest, not a hash of SQLite
    // whitespace. Both an edited recipe and an unreadable recipe revoke the hint.
    Ok(raw
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .is_some_and(|v| supplied["recipe"] == sha(v.to_string().as_bytes())))
}

fn sha(raw: &[u8]) -> String {
    Sha256::digest(raw)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl Approved<'_> {
    pub fn references(
        &self,
        tx: &Connection,
        idea: &str,
        cutoff: i64,
    ) -> rusqlite::Result<References> {
        let mut out = References::default();
        let Some(plan) = meta_json(tx, &format!("plan-v1:{idea}"))? else {
            return Ok(out);
        };
        let Some(input) = meta_json(tx, &format!("inputs-v1:{idea}:{}", self.task.id))? else {
            return Ok(out);
        };
        if plan["revision"] != self.revision
            || !pin(&plan["base"], 40)
            || !plan["fallbacks"].is_object()
            || !matches_input(&input, &plan, self.task)
        {
            return Ok(out);
        }
        // One indexed lookup per selected edge. Bound both JSON values and
        // compare the current compiled producer, including resolved dependencies.
        let mut saved = tx.prepare(
            "SELECT o.value,i.value FROM tasks t
             JOIN meta o ON o.key='output-v1:'||t.idea_id||':'||t.task_id
             JOIN meta i ON i.key='inputs-v1:'||t.idea_id||':'||t.task_id
             WHERE t.idea_id=?1 AND t.task_id=?2 AND t.status='done' AND t.role=?3
               AND t.title=?4 AND t.detail=?5 AND t.deps=?6 AND t.consumes=?7 AND t.updated_ms<=?8
               AND length(CAST(o.value AS BLOB))<=262144 AND length(CAST(i.value AS BLOB))<=262144
               AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-pause:'||?1||'/'||?2,
                 'mags-drain:'||?1||'/'||?2))",
        )?;
        for &(node, producer) in &self.producers {
            let commit = &input["predecessors"][&node.id];
            if !pin(commit, 40) {
                continue;
            }
            let records = saved
                .query_row(
                    params![
                        idea,
                        node.id,
                        node.role.dir(),
                        node.title,
                        node.detail,
                        json!(node.deps).to_string(),
                        json!(node.consumes_assets).to_string(),
                        cutoff
                    ],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
                )
                .optional()?;
            let Some((raw, original)) = records else {
                continue;
            };
            let (Ok(delivery), Ok(original)) = (
                serde_json::from_str::<Value>(&raw),
                serde_json::from_str::<Value>(&original),
            ) else {
                continue;
            };
            if delivery["input"] != original
                || !matches_input(&original, &plan, producer)
                || delivery["commit"] != *commit
                || !pin(&delivery["tree"], 40)
                || !pin(&delivery["result"], 64)
                || !delivery["changes"].is_object()
                || !delivery["runs"].is_array()
                || !delivery["assets"].is_object()
            {
                continue;
            }
            // Require the same entire descriptor on both ends of each consumed
            // asset edge, including companions and importer. A fallback is not
            // a reviewed asset and never supplies an approval hint.
            let mut accepted = Vec::new();
            let mut current = true;
            for id in self
                .task
                .consumes_assets
                .iter()
                .filter(|id| producer.produces_assets.contains(id))
            {
                let asset = &input["assets"][id];
                if out.assets.len() + accepted.len() >= 12
                    || delivery["assets"][id] != *asset
                    || !reviewed(tx, idea, id, producer, asset, cutoff)?
                {
                    current = false;
                    break;
                }
                if let Some(hash) = asset["sha256"].as_str() {
                    accepted.push((id.clone(), hash.to_owned()));
                }
            }
            if current {
                out.receipts.insert(node.id.clone(), sha(raw.as_bytes()));
                out.assets.extend(accepted);
            }
        }
        Ok(out)
    }
}
