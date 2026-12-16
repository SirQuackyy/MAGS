//! A paid request is an external effect. Reserve a stable identity in SQLite
//! before dispatch. A transport error, process exit or missing response cannot
//! authorize a second charge. This is local deduplication, not exactly-once RPC.
use crate::db::{now_ms, Db};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
#[derive(Serialize, Deserialize)]
struct Record {
    op: String,
    provider: String,
    started: i64,
    units: usize,
    state: String,
    provider_id: Option<String>,
    files: BTreeMap<PathBuf, String>,
    finished: Option<i64>,
}
pub struct Intent {
    key: String,
    original: String,
    record: Record,
}
fn hash(value: &Value) -> Result<String> {
    Ok(Sha256::digest(serde_json::to_vec(value)?)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}
impl Db {
    /// Only store a digest of the provider body. Never record the prompt,
    /// credentials, or a guessed price. Units count requested provider outputs.
    pub fn reserve_effect(
        &self,
        idea: Option<&str>,
        role: &str,
        worktree: &Path,
        provider: &str,
        body: &Value,
        units: usize,
    ) -> Result<Intent> {
        ensure!(units > 0, "An operation needs a positive quantity");
        let scope = worktree
            .file_name()
            .and_then(|p| p.to_str())
            .context("No operation scope")?;
        let op = hash(&serde_json::json!([idea, role, scope, provider, body]))?;
        let key = format!("effect-v1:{}:{op}", idea.unwrap_or("direct"));
        let record = Record {
            op: op.clone(),
            provider: provider.into(),
            started: now_ms(),
            units,
            state: "unknown".into(),
            provider_id: None,
            files: BTreeMap::new(),
            finished: None,
        };
        let original = serde_json::to_string(&record)?;
        let inserted = self.with(|c| {
            c.execute(
                "INSERT INTO meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO NOTHING",
                rusqlite::params![key, original],
            )
        })?;
        if inserted == 0 {
            let saved = self
                .meta_get(&key)?
                .context("Operation changed while reserving")?;
            let previous: Record = serde_json::from_str(&saved)?;
            let paths = previous
                .files
                .keys()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            if previous.state == "confirmed" {
                for (p, h) in &previous.files {
                    ensure!(crate::review::sha256_file(&worktree.join(p)).is_ok_and(|v|&v==h),
                        "Operation {op} already succeeded but its output changed. Restore the recorded artifact before continuing. No second request sent.");
                }
                anyhow::bail!("Operation {op} already succeeded. Reuse the saved output at {paths}. No second request sent.");
            }
            anyhow::bail!("Operation {op} may still be running or the reply was lost. Check {provider} history before retrying. No second request sent.");
        }
        Ok(Intent {
            key,
            original,
            record,
        })
    }
    pub fn confirm_effect(
        &self,
        mut intent: Intent,
        worktree: &Path,
        files: &[PathBuf],
        request: Option<&str>,
    ) -> Result<()> {
        ensure!(!files.is_empty(), "Missing generated files");
        for file in files {
            let rel = file.strip_prefix(worktree)?;
            ensure!(
                rel.components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
                    && file.symlink_metadata()?.is_file()
                    && file.metadata()?.len() > 0,
                "Unverified generated file"
            );
            intent
                .record
                .files
                .insert(rel.into(), crate::review::sha256_file(file)?);
        }
        intent.record.provider_id = request.map(|v| v.chars().take(256).collect());
        intent.record.state = "confirmed".into();
        intent.record.finished = Some(now_ms());
        let value = serde_json::to_string(&intent.record)?;
        let n = self.with(|c| {
            c.execute(
                "UPDATE meta SET value=?1 WHERE key=?2 AND value=?3",
                rusqlite::params![value, intent.key, intent.original],
            )
        })?;
        ensure!(n == 1, "Operation changed while confirming its receipt");
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lost_reply_survives_reopen_and_does_not_resubmit() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let file = root.join("test.db");
        let first = Db::open(&file)?;
        let body = serde_json::json!({"text":"private line"});
        let claim =
            |db: &Db| db.reserve_effect(Some("workflow"), "audio", root, "example", &body, 1);
        let reservation = claim(&first)?;
        assert!(claim(&Db::open(&file)?).is_err());
        drop(first);
        let next = Db::open(&file)?;
        assert!(claim(&next).err().unwrap().to_string().contains("lost"));
        let output = root.join("output.wav");
        std::fs::write(&output, b"one")?;
        next.confirm_effect(
            reservation,
            root,
            std::slice::from_ref(&output),
            Some("receipt-1"),
        )?;
        assert!(claim(&next)
            .err()
            .unwrap()
            .to_string()
            .contains("output.wav"));
        std::fs::write(&output, b"two")?;
        assert!(claim(&next).err().unwrap().to_string().contains("changed"));
        let all = next.meta_prefixed("effect-v1:")?;
        assert_eq!(all.len(), 1);
        assert!(!all[0].1.contains("private line"));
        Ok(())
    }
}
