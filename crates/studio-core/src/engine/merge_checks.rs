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
    #[serde(default,skip_serializing_if="Vec::is_empty")]
    pub(super) stages: Vec<Stage>,
}

#[derive(Clone,Debug,Serialize,Deserialize)]
pub(super) struct Stage {
    name:String,
    state:Outcome,
    deferred:usize,
}
impl Stage {
    pub(super) fn waiting(name:&str)->Self {
        Self {name:name.to_owned(),state:Outcome::Blocked,deferred:0}
    }
    pub(super) fn finished(run:&super::verification::Run)->Option<Self>{
        if !matches!(run.stage.as_str(),"Compile"|"EditMode"|"PlayMode") {return None}
        Some(Self {name:run.stage.clone(),state:if run.deferred>0 {Outcome::Warning}else{Outcome::Passed},
            deferred:run.deferred.min(1_000_000)})
    }
}
pub(super) fn complete(checks: &[Check]) -> bool {
    [
        Gate::Tasks,
        Gate::Conflicts,
        Gate::Rules,
        Gate::CodeHealth,
        Gate::Coverage,
        Gate::Revisions,
    ]
    .iter()
    .all(|g| {
        checks
            .iter()
            .any(|c| c.gate == *g && matches!(c.state, Outcome::Passed | Outcome::Warning))
    }) && !checks.iter().any(|c| c.state == Outcome::Blocked)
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
        Self { gate, state, count, stages:vec![] }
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
            stages:vec![],
        }
    }
}

// Classify only the broker's prefixes. Plugin output and individual rule
// findings may quote a Git error, but cannot initiate a conflict review.
pub(super) fn failure_gate(message: &str) -> Gate {
    if message.starts_with("plugin gate(s) failed") {
        Gate::Plugins
    } else if message
        .strip_prefix("Task integration paused. Conflict integrating ")
        .and_then(|line| line.split_once(" into "))
        .is_some_and(|(task, role)| !task.is_empty() && !role.is_empty())
        || (message.starts_with("merged ")
            && message
                .split("; merge-gate violations:")
                .next()
                .unwrap_or_default()
                .contains("; conflicts:"))
    {
        Gate::Conflicts
    } else if message.starts_with("Task integration paused.") {
        Gate::Tasks
    } else if let Some(cause) = message.strip_prefix("Could not publish the checked candidate. ") {
        if cause.starts_with("Required QA evidence missing") {
            Gate::Integration
        } else if cause.contains("output") || cause.contains("artifact") {
            Gate::Tasks
        } else if cause.contains("changed") || cause.contains("moved") {
            Gate::Revisions
        } else {
            Gate::Recording
        }
    } else if message.starts_with("Destination changed")
        || message.starts_with("Branches moved")
        || message.starts_with("Candidate changed")
        || message.starts_with("Project changed")
        || message.contains("; merge-gate violations: Could not verify revisions:")
    {
        Gate::Revisions
    } else if message.contains("; merge-gate violations:") {
        Gate::Rules
    } else {
        Gate::Queue
    }
}

// A later veto can follow a measured pass of the same gate. The companion
// rejects the entire feed if a gate appears twice. Project one conservative
// row per gate without editing the original proof or the approval decision.
fn report_rows(rows: Vec<Check>, failure: Option<&str>) -> Vec<Check> {
    let task_conflict = failure.is_some_and(|msg| {
        msg.starts_with("Task integration paused.") && failure_gate(msg) == Gate::Conflicts
    });
    let severity = |state| match state {
        Outcome::Passed => 0,
        Outcome::Skipped => 1,
        Outcome::Unavailable => 2,
        Outcome::Warning => 3,
        Outcome::Blocked => 4,
    };
    let mut result: Vec<Check> = Vec::new();
    for mut row in rows {
        if task_conflict && row.gate == Gate::Tasks && row.state == Outcome::Blocked {
            row.gate = Gate::Conflicts;
        }
        row.count = match row.state {
            Outcome::Blocked | Outcome::Warning => row.count.clamp(1, 1_000_000),
            _ => 0,
        };
        if let Some(previous) = result.iter_mut().find(|r| r.gate == row.gate) {
            if (severity(row.state), row.count) > (severity(previous.state), previous.count) {
                *previous = row;
            }
        } else {
            result.push(row);
        }
    }
    result
}

fn report_refs(pin: &str) -> Option<(String, String)> {
    let (_, base, head): (String, String, String) = serde_json::from_str(pin).ok()?;
    let valid = [&base, &head].iter().all(|s| {
        s.len() == 40
            && s.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    });
    valid.then_some((base, head))
}

fn valid_time(time: i64) -> bool {
    time > 0 && time <= crate::db::now_ms().saturating_add(300_000)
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
            rows: report_rows(rows, failure),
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
        (e.binding == binding && valid_time(e.checked) && (1..=16).contains(&e.rows.len()))
            .then_some(e)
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
                AND NOT EXISTS (SELECT 1 FROM meta WHERE key='repair-adopted-v1:'||i.id)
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
                let (mut state, checked, pin, mut rows) = if let Some(reason) = fail.as_deref() {
                    let binding = crate::phone_assets::digest(reason);
                    if let Some(e) = self
                        .read_checks(&id, &binding)
                        .filter(|e| e.rows.iter().any(|r| r.state == Outcome::Blocked))
                    {
                        ("blocked", Some(e.checked), e.pin, e.rows)
                    } else {
                        (
                            "blocked",
                            None,
                            None,
                            vec![Check::blocked(failure_gate(reason))],
                        )
                    }
                } else {
                    let time = self.db.meta_get(&format!("merge-done:{id}")).ok()??;
                    let checked = time.parse::<i64>().ok().filter(|t| valid_time(*t));
                    let raw = self
                        .db
                        .meta_get(&format!("phone-merge-pin:{id}"))
                        .ok()
                        .flatten();
                    let pin = raw
                        .as_deref()
                        .and_then(|raw| raw.strip_prefix(&format!("{time}:")));
                    match (checked, pin) {
                        (Some(_), Some(pin)) => {
                            let rows = self
                                .checks_for_offer(&id, &time, pin)
                                .unwrap_or_else(|| vec![Check::passed(Gate::Queue)]);
                            ("ready", checked, Some(pin.to_owned()), rows)
                        }
                        _ => (
                            "blocked",
                            checked,
                            None,
                            vec![Check::blocked(Gate::Revisions)],
                        ),
                    }
                };
                let mut result = json!({"id":id,"checked":checked});
                if let Some(pin) = pin {
                    if let Some((base, head)) = report_refs(&pin) {
                        result["base"] = json!(base);
                        result["head"] = json!(head);
                        if self.phone_pin(&id).ok().as_ref() != Some(&pin) {
                            state = "stale";
                            rows.push(Check::blocked(Gate::Revisions));
                        }
                    } else {
                        // A stale report requires both historical hashes.
                        // Never invent them from the new project checkout.
                        state = "blocked";
                        rows.retain(|r| r.state == Outcome::Blocked);
                        rows.push(Check::blocked(Gate::Revisions));
                    }
                }
                if state == "ready" && self.verified(&id).is_err() {
                    state = "stale";
                    rows.push(Check::blocked(Gate::Revisions));
                }
                if state == "ready" {
                    if let Some(reason) = self.merge_restriction(&id) {
                        result["restriction"] = json!(reason);
                    }
                }
                result["state"] = json!(state);
                result["rows"] = json!(report_rows(rows, fail.as_deref()));
                Some(result)
            })
            .collect()
    }
}
