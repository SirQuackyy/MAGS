//! Narrow method receipts bind the server's observation to approved immutable
//! task inputs. Only the selected method is recorded. No tool arguments, API
//! credentials, result bodies or project paths are written to the receipt.
use super::TaskContract;
use crate::{db::Db, roles::Role};
use anyhow::{ensure, Context, Result};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

fn hash(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
}
fn key(idea: &str, task: &str, tool: &str, input: &str) -> String {
    format!(
        "method-v1:{}",
        hash(&serde_json::to_vec(&(idea, task, tool, input)).expect("string tuple"))
    )
}
#[derive(Serialize, Deserialize)]
struct Receipt {
    input: String,
    method: String,
    arguments: String,
    result: String,
    attempt: i64,
}
pub struct Invocation {
    idea: String,
    task: String,
    raw: String,
    role: Role,
    proof: Receipt,
}

impl Invocation {
    /// Bind before the call, then fence its completion against the same
    /// immutable input and attempt. A retired worker cannot publish for a new one.
    pub fn begin(
        db: &Db,
        idea: &str,
        task: &str,
        role: Role,
        tool: &str,
        args: &Value,
    ) -> Result<Option<Self>> {
        let Some(raw) = db.meta_get(&format!("inputs-v1:{idea}:{task}"))? else {
            return Ok(None);
        };
        let request: Value = serde_json::from_str(&raw)?;
        if !request["scope"]["methods"]
            .as_array()
            .is_some_and(|list| list.iter().any(|v| v == tool))
        {
            return Ok(None);
        }
        ensure!(
            request["task"] == task && request["role"] == role.dir() && role.may_call(tool),
            "Tool is outside this task's approved method scope"
        );
        let attempt=db.with(|c|c.query_row("SELECT attempts FROM tasks WHERE idea_id=? AND task_id=? AND role=? AND status='running'",
            params![idea,task,role.dir()],|r|r.get::<_,i64>(0)))?;
        Ok(Some(Self {
            idea: idea.into(),
            task: task.into(),
            role,
            proof: Receipt {
                input: hash(raw.as_bytes()),
                method: tool.into(),
                arguments: hash(&serde_json::to_vec(args)?),
                result: String::new(),
                attempt,
            },
            raw,
        }))
    }
    pub fn confirm(mut self, db: &Db, value: &Value) -> Result<()> {
        ensure!(
            !value.is_null()
                && value != false
                && value["ok"] != false
                && value["success"] != false
                && value["isError"] != true
                && (value["error"].is_null() || value["error"] == false)
                && !matches!(
                    value["status"]
                        .as_str()
                        .map(str::to_ascii_lowercase)
                        .as_deref(),
                    Some(
                        "failed"
                            | "error"
                            | "rejected"
                            | "cancelled"
                            | "blocked"
                            | "denied"
                            | "skipped"
                    )
                ),
            "The tool did not return a successful invocation"
        );
        self.proof.result = hash(&serde_json::to_vec(value)?);
        let key = key(
            &self.idea,
            &self.task,
            &self.proof.method,
            &self.proof.input,
        );
        let receipt = serde_json::to_string(&self.proof)?;
        let n=db.with(|c|c.execute("INSERT INTO meta(key,value)
            SELECT ?1,?2 FROM tasks t JOIN ideas i ON i.id=t.idea_id
            WHERE t.idea_id=?3 AND t.task_id=?4 AND t.role=?5 AND t.attempts=?6 AND t.status='running'
            AND i.gate='approved' AND EXISTS (SELECT 1 FROM meta WHERE key=?7 AND value=?8)
            AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-deleted:'||?3,'mags-cancelled:'||?3,'discarded:'||?3))
            ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key,receipt,self.idea,self.task,self.role.dir(),self.proof.attempt,
                    format!("inputs-v1:{}:{}",self.idea,self.task),self.raw]))?;
        ensure!(n == 1, "Task changed during the tool call");
        Ok(())
    }
}
impl TaskContract {
    pub(crate) fn verify_methods(&self, db: &Db, idea: &str, task: &str) -> Result<()> {
        if self.methods.is_empty() {
            return Ok(());
        }
        let raw = db
            .meta_get(&format!("inputs-v1:{idea}:{task}"))?
            .context("Missing approved method inputs")?;
        let current: Value = serde_json::from_str(&raw)?;
        ensure!(
            current["task"] == task
                && serde_json::from_value::<TaskContract>(current["scope"].clone())? == *self,
            "Method input contract changed for {task}"
        );
        let digest = hash(raw.as_bytes());
        for tool in &self.methods {
            let proof=db.meta_get(&key(idea,task,tool,&digest))?
                .with_context(||format!("Missing {tool} invocation receipt for {task}. Reconcile any existing paid result before retrying."))?;
            let r: Receipt = serde_json::from_str(&proof)?;
            ensure!(
                r.input == digest
                    && r.method == *tool
                    && [&r.arguments, &r.result]
                        .iter()
                        .all(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit())),
                "Invalid {tool} invocation receipt for {task}"
            );
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::blueprint::{quick_edit_blueprint, GateState};
    use crate::dag::TaskStatus;
    use serde_json::json;
    #[test]
    fn binds_success_to_exact_inputs_without_persisting_bodies() -> Result<()> {
        let db = Db::open_in_memory()?;
        let idea = db.create_idea("test", "fixture", "Full-Feature", None)?;
        let dag = quick_edit_blueprint("test").to_dag()?;
        let n = dag.nodes().next().unwrap();
        db.upsert_tasks(&idea, std::slice::from_ref(n))?;
        db.set_gate(&idea, GateState::Approved)?;
        db.set_task_status(&idea, &n.id, TaskStatus::Running)?;
        let tool = "gdd_and_symbol_indexer";
        let contract = TaskContract {
            methods: vec![tool.into()],
            ..Default::default()
        };
        let input = format!("inputs-v1:{idea}:{}", n.id);
        let set = |rev: &str| {
            db.meta_set(
                &input,
                &json!({"task":n.id,"role":n.role.dir(),"scope":contract,"snapshot":rev})
                    .to_string(),
            )
        };
        set("a")?;
        let call = || {
            Invocation::begin(
                &db,
                &idea,
                &n.id,
                n.role,
                tool,
                &json!({"a":"private-request"}),
            )?
            .context("Expected method")
        };
        let verify = || contract.verify_methods(&db, &idea, &n.id);
        assert!(verify().is_err());
        assert!(call()?.confirm(&db, &json!({"ok":false})).is_err());
        assert!(verify().is_err());
        let late = call()?;
        set("b")?;
        assert!(late.confirm(&db, &json!({"ok":true})).is_err());
        call()?.confirm(&db, &json!({"ok":true,"answer":"private-output"}))?;
        verify()?;
        let recorded = db.with(|c| {
            c.query_row(
                "SELECT value FROM meta WHERE key LIKE 'method-v1:%'",
                [],
                |r| r.get::<_, String>(0),
            )
        })?;
        assert!(!recorded.contains("private-"));
        set("c")?;
        assert!(verify().is_err());
        Ok(())
    }
}
