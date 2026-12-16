//! Typed, bounded evidence for the paired phone. The local merge message may
//! contain plugin output, machine paths and private code. Never forward it.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) enum Gate {
    Tasks,
    Plugins,
    Integration,
    Conflicts,
    Rules,
    CodeHealth,
    Licenses,
    Visuals,
    Architecture,
    Coverage,
    Revisions,
    Recording,
    Queue,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
enum Outcome {
    Passed,
    Blocked,
    Warning,
    Unavailable,
    Skipped,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Check {
    gate: Gate,
    state: Outcome,
    count: usize,
}
pub(super) fn complete(checks:&[Check])->bool {
    [Gate::Tasks,Gate::Conflicts,Gate::Rules,Gate::CodeHealth,Gate::Coverage,Gate::Revisions]
        .iter().all(|g|checks.iter().any(|c|c.gate==*g&&matches!(c.state,Outcome::Passed|Outcome::Warning)))
        && !checks.iter().any(|c|c.state==Outcome::Blocked)
}
impl Check {
    pub(super) fn measured(gate: Gate, findings: Option<usize>, blocked: usize) -> Self {
        let count = blocked.max(findings.unwrap_or_default()).min(1_000_000);
        let state = match (blocked, findings) {
            (1.., _) => Outcome::Blocked,
            (_, Some(0)) => Outcome::Passed,
            (_, Some(_)) => Outcome::Warning,
            (_, None) => Outcome::Unavailable,
        };
        Self { gate, state, count }
    }
    pub(super) fn blocked(gate: Gate) -> Self {
        Self::measured(gate, None, 1)
    }
    pub(super) fn passed(gate: Gate) -> Self {
        Self::measured(gate, Some(0), 0)
    }
    pub(super) fn skipped(gate: Gate) -> Self {
        Self {
            gate,
            state: Outcome::Skipped,
            count: 0,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Evidence {
    binding: String,
    checked: i64,
    pin: Option<String>,
    rows: Vec<Check>,
}
impl Studio {
    pub(super) fn remember_checks(
        &self,
        idea: &str,
        checked: i64,
        pin: Option<String>,
        failure: Option<&str>,
        rows: Vec<Check>,
    ) {
        let binding = match failure {
            Some(reason) => crate::phone_assets::digest(reason),
            None => checked.to_string(),
        };
        let record = Evidence {
            binding,
            checked,
            pin,
            rows,
        };
        if serde_json::to_string(&record)
            .ok()
            .and_then(|body| {
                self.db
                    .meta_set(&format!("merge-evidence:{idea}"), &body)
                    .ok()
            })
            .is_none()
        {
            self.log(
                Level::Warn,
                "merge",
                "Detailed merge checks could not be saved.",
            );
        }
    }

    pub(super) fn blocked_checks(
        &self,
        idea: &str,
        message: String,
        rows: Vec<Check>,
        pin: Option<String>,
    ) {
        self.remember_checks(idea, crate::db::now_ms(), pin, Some(&message), rows);
        self.emit(StudioEvent::MergeQueue {
            idea: idea.into(),
            message,
            ok: false,
        });
    }

    fn read_checks(&self, idea: &str, binding: &str) -> Option<Evidence> {
        let raw = self.db.meta_get(&format!("merge-evidence:{idea}")).ok()??;
        let e: Evidence = serde_json::from_str(&raw).ok()?;
        (e.binding == binding && e.checked > 0 && (1..=16).contains(&e.rows.len())).then_some(e)
    }

    pub(super) fn checks_for_offer(
        &self,
        idea: &str,
        checked: &str,
        pin: &str,
    ) -> Option<Vec<Check>> {
        let e = self.read_checks(idea, checked)?;
        (e.checked.to_string() == checked
            && e.pin.as_deref() == Some(pin)
            && !e.rows.iter().any(|r| r.state == Outcome::Blocked))
        .then_some(e.rows)
    }

    // Historical failures retain a category only. No inferred timestamp or
    // revision, and never infer that a missing check passed.
    pub(super) fn companion_merge_checks(&self) -> Vec<Value> {
        let ids=self.db.with(|c|{
            let mut q=c.prepare("SELECT i.id FROM ideas i WHERE i.gate='approved'
                AND EXISTS (SELECT 1 FROM meta WHERE key IN ('merge-blocked:'||i.id,'merge-done:'||i.id))
                AND NOT EXISTS (SELECT 1 FROM meta WHERE key IN ('main-merge:'||i.id,'discarded:'||i.id,
                    'main-merge-undone:'||i.id,'mags-cancelled:'||i.id,'mags-deleted:'||i.id))
                AND EXISTS(SELECT 1 FROM tasks WHERE idea_id=i.id)
                AND NOT EXISTS (SELECT 1 FROM tasks WHERE idea_id=i.id AND status!='done')
                ORDER BY i.seq DESC LIMIT 40")?;
            let ids=q.query_map([],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(ids)
        }).unwrap_or_default();
        ids.into_iter()
            .filter_map(|id| {
                if !(1..=128).contains(&id.len())
                    || !id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                {
                    return None;
                }
                let fail = self.db.meta_get(&format!("merge-blocked:{id}")).ok()?;
                let (mut state, checked, pin, rows) = if let Some(reason) = fail {
                    let binding = crate::phone_assets::digest(&reason);
                    if let Some(e) = self
                        .read_checks(&id, &binding)
                        .filter(|e| e.rows.iter().any(|r| r.state == Outcome::Blocked))
                    {
                        ("blocked", Some(e.checked), e.pin, e.rows)
                    } else {
                        let gate = if reason.starts_with("Task integration paused.") {
                            Gate::Tasks
                        } else if reason.starts_with("plugin gate(s) failed") {
                            Gate::Plugins
                        } else if reason.contains("; conflicts:") {
                            Gate::Conflicts
                        } else if reason.contains("; merge-gate violations:") {
                            Gate::Rules
                        } else {
                            Gate::Queue
                        };
                        ("blocked", None, None, vec![Check::blocked(gate)])
                    }
                } else {
                    let time = self.db.meta_get(&format!("merge-done:{id}")).ok()??;
                    let raw = self.db.meta_get(&format!("phone-merge-pin:{id}")).ok()??;
                    let pin = raw.strip_prefix(&format!("{time}:"))?.to_string();
                    let rows = self
                        .checks_for_offer(&id, &time, &pin)
                        .unwrap_or_else(|| vec![Check::passed(Gate::Queue)]);
                    ("ready", Some(time.parse::<i64>().ok()?), Some(pin), rows)
                };
                let mut result = json!({"id":id,"checked":checked,"rows":rows});
                if let Some(pin) = pin {
                    let (_, base, head): (String, String, String) =
                        serde_json::from_str(&pin).ok()?;
                    if ![&base, &head]
                        .iter()
                        .all(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                    {
                        return None;
                    }
                    if self.phone_pin(&id).ok().as_ref() != Some(&pin) {
                        state = "stale";
                    }
                    result["base"] = json!(base);
                    result["head"] = json!(head);
                }
                if state=="ready" && self.verified(&id).is_err(){state="stale";}
                if state == "ready" {
                    if let Some(reason) = self.merge_restriction(&id) {
                        result["restriction"] = json!(reason);
                    }
                }
                result["state"] = json!(state);
                Some(result)
            })
            .collect()
    }
}
