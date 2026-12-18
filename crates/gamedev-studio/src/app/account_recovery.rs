//! Read account jobs separately from sign-in. Only allow a server-offered
//! cleanup or delivery repair after a second, scope-bound read.
use anyhow::{ensure, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashSet;
use uuid::Uuid;

#[path = "account_comparison.rs"]
pub mod comparison;
#[path = "account_offer.rs"]
mod offers;
pub use offers::{Desktop, Offer};

#[derive(Clone, Default, Deserialize, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    scope: String,
    state: String,
    action: String,
    reason: String,
    attempts: u64,
    updated_at: Option<i64>,
    next_check: Option<i64>,
    // Desktop advice is display-only. It can never grant a server repair.
    #[serde(skip)]
    notice: Option<&'static str>,
}

impl Issue {
    pub fn detail(&self) -> String {
        let what = match self.scope.as_str() {
            "job" => "Cleanup",
            "outbox" => "Delivery",
            "effect" => "Provider receipt",
            _ => "Recovery",
        };
        let why = match self.reason.as_str() {
            "unexpected-definition" => "Worker ownership needs verification",
            "throttled" => "Service rate limit reached",
            "access-denied" => "Access denied",
            "service-unavailable" => "Service unavailable",
            "invalid-record" => "Saved record could not be verified",
            "cleanup-failed" => "Worker cleanup failed",
            "delivery-failed" => "Queue delivery failed",
            "verification-failed" => "Result verification failed",
            "awaiting-cleanup" => "Waiting for worker cleanup",
            "awaiting-receipt" => "Waiting for the saved receipt",
            "verifying-receipt" => "Checking saved work",
            "awaiting-compatible-worker" => "Waiting for a compatible worker",
            "authorization-changed" => "Authorization changed",
            "checkpoint-required" => "A verified checkpoint is required",
            "operator-required" => "Operator review required",
            "uncertain-charge" => "The provider may have accepted the request",
            _ => "Check the current record",
        };
        let next = match self.action.as_str() {
            "retry-cleanup" => "Retry cleanup without running the job again.",
            "retry-delivery" => "Resend this queued request with its original ID.",
            "wait" => "The service will check again.",
            "check-authorization" => "Check the project connection and permission.",
            "review-provider" => "Check provider history before approving any new charge.",
            "contact-operator" => "Ask the service operator to review this job ID.",
            _ => "Refresh to check progress.",
        };
        let mut message = match self.notice {
            Some(text) => text.to_owned(),
            None => format!("{what} · {why}. {next}"),
        };
        if self.attempts > 0 {
            message.push_str(&format!(" Checks so far · {}", self.attempts));
        }
        if let Some(at) = self
            .updated_at
            .and_then(|s| jiff::Timestamp::from_second(s).ok())
        {
            message.push_str(&format!(
                " · Updated {}",
                at.to_zoned_datetime(jiff::tz::TimeZone::system())
                    .strftime("%b %d %H:%M")
            ));
        }
        if let Some(at) = self
            .next_check
            .and_then(|s| jiff::Timestamp::from_second(s).ok())
        {
            message.push_str(&format!(
                " · Next check {}",
                at.to_zoned_datetime(jiff::tz::TimeZone::system())
                    .strftime("%b %d %H:%M")
            ));
        }
        message
    }
}

#[derive(Clone, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub job_id: String,
    project_id: String,
    generation: u64,
    kind: String,
    mode: String,
    status: String,
    device: Option<String>,
    wait_reason: Option<String>,
    pickup_protocol: Option<u64>,
    retry_after_generation: Option<u64>,
    editor_state: Option<String>,
    editor_recovery: Option<String>,
    editor_recovery_at: Option<i64>,
    editor_recovery_reason: Option<String>,
    editor_recovery_attempts: Option<u64>,
    provider_failure: Option<String>,
    effect_state: Option<String>,
    cleanup_state: Option<String>,
    outbox_state: Option<String>,
    #[serde(default)]
    repair_scopes: Vec<String>,
    #[serde(default)]
    pub recovery_issues: Vec<Issue>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Repair {
    Cleanup,
    Delivery,
}
impl Repair {
    fn scope(self) -> &'static str {
        match self {
            Self::Cleanup => "job",
            Self::Delivery => "outbox",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Cleanup => "Retry cleanup",
            Self::Delivery => "Retry delivery",
        }
    }
}
fn uuid(value: &str) -> bool {
    Uuid::parse_str(value).is_ok_and(|v| v.to_string() == value)
}

impl Record {
    fn check(&self, project: &str) -> Result<()> {
        ensure!(self.project_id == project && uuid(&self.job_id) && self.generation > 0);
        ensure!(self.device.as_deref().is_none_or(uuid));
        ensure!(
            self.recovery_issues
                .iter()
                .filter(|issue| issue.notice.is_none())
                .count()
                <= 8
                && self.repair_scopes.len() <= 8
        );
        Ok(())
    }
    fn parked(&self) -> bool {
        self.status == "QUEUED" && self.wait_reason.as_deref() == Some("project-hold")
    }

    fn quarantined(&self) -> bool {
        self.editor_state.as_deref() == Some("quarantined")
    }

    fn checking_editor(&self) -> bool {
        self.editor_recovery.is_some()
            || self.editor_recovery_reason.is_some()
            || self.editor_recovery_attempts.is_some()
            || self.editor_recovery_at.is_some()
    }

    // Add one read-only status row to the existing job card. A handoff or
    // editor check can arrive with stale repair advice from an older service.
    fn for_display(mut self) -> Self {
        let message = if self.quarantined() {
            "The operator confirmed Unity stopped. No result could be recovered. MAGS will not retry this run automatically."
        } else if self.checking_editor() {
            match self.editor_recovery_reason.as_deref() {
                Some("awaiting-expiry") => "Waiting for the current Unity reservation to expire. Do not start another run.",
                Some("live") => "Unity recently reported activity. Wait for this run to finish.",
                Some("awaiting-result") => "Waiting for the result of the existing Unity run. Do not start another run.",
                Some("interrupted") => "Unity stopped reporting and may still be running. Check the editor before starting another run.",
                Some("legacy-unverified") => "An older Unity run has no verified result. Ask the operator to check it before retrying.",
                Some("invalid-evidence") => "MAGS could not verify the Unity result. Ask the operator to check the saved evidence before retrying.",
                Some("transfer-unavailable") => "Unity result storage is unavailable. Wait for MAGS to check again.",
                Some("not-assigned") => "No Unity editor is assigned to this account. Ask the operator to check the assignment.",
                _ => "MAGS is checking the existing Unity run. Do not start another run.",
            }
        } else if self.local_wait() {
            self.pickup_notice()
        } else if self.parked() {
            "MAGS is holding this request during the project handoff. Wait for delivery to resume. Do not submit it again."
        } else {
            return self;
        };
        self.recovery_issues.retain(|issue| {
            issue.notice.is_none()
                && (!matches!(issue.action.as_str(), "retry-delivery" | "retry-cleanup")
                    || self.mode == "local")
        });
        self.recovery_issues.push(Issue {
            attempts: self.editor_recovery_attempts.unwrap_or_default(),
            updated_at: self.editor_recovery_at.filter(|&at| at > 0),
            notice: Some(message),
            ..Issue::default()
        });
        self
    }

    pub fn can_repair(&self, op: Repair) -> bool {
        if self.parked()
            || self.quarantined()
            || self.checking_editor()
            || !matches!(self.mode.as_str(), "api" | "subscription" | "cloud")
            || !self.repair_scopes.iter().any(|s| s == op.scope())
            || (!self.recovery_issues.is_empty()
                && self
                    .recovery_issues
                    .iter()
                    .filter(|v| v.scope == op.scope())
                    .count()
                    != 1)
        {
            return false;
        }
        if let Some(issue) = self.recovery_issues.iter().find(|v| v.scope == op.scope()) {
            if issue.state != "NEEDS_REPAIR"
                || issue.action
                    != match op {
                        Repair::Cleanup => "retry-cleanup",
                        Repair::Delivery => "retry-delivery",
                    }
            {
                return false;
            }
        }
        match op {
            Repair::Cleanup => {
                self.cleanup_state.as_deref() == Some("NEEDS_REPAIR")
                    && matches!(self.status.as_str(), "EXPIRED" | "FAILED" | "COMPLETE")
            }
            Repair::Delivery => {
                self.outbox_state.as_deref() == Some("NEEDS_REPAIR")
                    && self.status == "QUEUED"
                    && self.effect_state.is_none()
                    && self.editor_state.is_none()
                    && self.mode != "local"
                    && !self.recovery_issues.iter().any(|v| v.scope == "effect")
            }
        }
    }
    pub fn summary(&self) -> String {
        let title = match self.kind.as_str() {
            "codex" if self.mode == "local" => "Desktop coding",
            "codex" => "Cloud coding",
            "companion-native" => "Project worker",
            "companion-preview" => "Preview",
            "speech" => "Speech",
            "mesh" => "3D generation",
            "check" => "Service check",
            _ => "Account job",
        };
        if self.quarantined() {
            return format!(
                "{title} · Unity run quarantined · No verified result · {}",
                self.job_id
            );
        }
        let status = match (
            self.status.as_str(),
            self.effect_state.as_deref(),
            self.provider_failure.as_deref(),
        ) {
            ("UNCERTAIN", _, _) | (_, Some("UNCERTAIN"), _) => {
                "Check provider history before any new charge"
            }
            (_, _, Some("unity-compile")) => "Unity compilation failed",
            (_, _, Some("unity-tests")) => "Unity tests failed",
            (_, _, Some("unity-evidence")) => "Unity test evidence incomplete",
            (_, _, Some("unity-execution")) => "Unity verification unavailable",
            (_, _, Some("unity-interrupted")) => "Unity stopped reporting progress",
            (_, _, Some("openai-authentication" | "openai-permission")) => "Check provider access",
            (_, _, Some("openai-billing" | "openai-rate")) => "Check billing and rate limits",
            (_, _, Some("openai-model")) => "Check model availability",
            ("WAITING", _, _) => match self.wait_reason.as_deref() {
                Some("execution-unconfirmed") => "Previous run unconfirmed",
                Some("declined") => "Desktop declined · waiting for another offer",
                Some("offer-timeout") => "Desktop did not accept · offer expired",
                Some("lease-lost" | "interrupted") if self.pickup_protocol == Some(1) => {
                    "Desktop disconnected before starting"
                }
                Some("lease-lost" | "interrupted") => "Desktop disconnected · check saved progress",
                _ => "Waiting for a desktop",
            },
            ("RUNNING", _, _) => match self.editor_state.as_deref() {
                Some("queued") => "Waiting for Unity",
                Some("running") => "Unity checks in progress",
                Some("interrupted") => "Unity worker interrupted",
                _ => "Running",
            },
            ("LOCAL", _, _) => "Waiting for desktop consent",
            ("QUEUED", _, _) if self.parked() => "Queued · Project handoff on hold",
            ("QUEUED", _, _) => "Queued",
            ("LAUNCHED" | "STARTING", _, _) => "Starting",
            ("COMPLETE", _, _) => "Complete",
            ("CANCELLED", _, _) => "Cancelled",
            ("FAILED", _, _) => "Failed",
            ("EXPIRED", _, _) if self.editor_state.is_some() || self.checking_editor() => {
                "Worker expired"
            }
            ("EXPIRED", _, _) => "Worker disconnected",
            _ => "Status unavailable",
        };
        // A saved editor result is independent of the enclosing job outcome.
        // In particular a late result does not turn an expired job into a pass.
        let editor = if self.checking_editor() {
            match self.editor_recovery.as_deref() {
                Some("PENDING") => " · Unity recovery pending",
                _ => " · Unity recovery status unverified",
            }
        } else if matches!(
            self.status.as_str(),
            "COMPLETE" | "EXPIRED" | "FAILED" | "CANCELLED"
        ) {
            match self.editor_state.as_deref() {
                Some("finished") => " · Unity finished · Result saved",
                Some("closed") => " · Unity reservation closed before execution",
                _ => "",
            }
        } else {
            ""
        };
        format!("{title} · {status}{editor} · {}", self.job_id)
    }
}

#[derive(Deserialize)]
pub struct Page {
    pub jobs: Vec<Record>,
    pub next: Option<String>,
    #[serde(skip)]
    targets: Vec<Desktop>,
    #[serde(skip)]
    comparison_session: Option<comparison::Session>,
}

pub enum Request {
    List {
        attention: bool,
        cursor: Option<String>,
    },
    Status(Record),
    Offer(Offer),
    Repair(Record, Repair),
}
pub enum Reply {
    Page(Page),
    Checked(Record, Outcome),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Refreshed,
    Changed,
    Scheduled,
    Offered,
    OfferUnconfirmed,
    DesktopUnavailable,
    Unconfirmed,
}
#[derive(Default)]
pub struct View {
    pub all: bool,
    pub rows: Vec<Record>,
    pub next: Option<String>,
    pub pending: Option<Uuid>,
    pub checked: bool,
    pub message: Option<&'static str>,
    pub confirm: Option<(String, Repair)>,
    pub targets: Vec<Desktop>,
    pub offer: Option<Offer>,
    pub(crate) unconfirmed_offers: HashSet<String>,
    pub(crate) comparison_session: Option<comparison::Session>,
    pub comparison: Option<comparison::Panel>,
}
impl View {
    pub fn accept(&mut self, ticket: Uuid, more: bool, reply: Result<Reply>) {
        if self.pending != Some(ticket) {
            return;
        }
        self.pending = None;
        self.comparison = None;
        self.confirm = None;
        self.message = None;
        let pending_offer = self.offer.take();
        self.checked = reply.is_ok() || pending_offer.is_some();
        match reply {
            Err(_) if pending_offer.is_some() => {
                if let Some(offer) = pending_offer {
                    self.unconfirmed_offers.insert(offer.row.job_id);
                }
                self.message=Some("The offer could not be verified. Check this job before sending it again. Other jobs are available.");
            }
            Err(_) => {
                self.message=Some("Couldn’t verify these jobs. Refresh to check the current status and service connection.");
            }
            Ok(Reply::Page(page)) => {
                self.comparison_session = page.comparison_session;
                self.targets = page.targets;
                if !more {
                    self.unconfirmed_offers.clear();
                }
                for row in &page.jobs {
                    self.unconfirmed_offers.remove(&row.job_id);
                }
                let rows = page
                    .jobs
                    .into_iter()
                    .map(Record::for_display)
                    .collect::<Vec<_>>();
                if more {
                    let ids: HashSet<_> = rows.iter().map(|v| v.job_id.as_str()).collect();
                    self.rows.retain(|v| !ids.contains(v.job_id.as_str()));
                    self.rows.extend(rows);
                } else {
                    self.rows = rows;
                }
                self.next = page.next;
            }
            Ok(Reply::Checked(fresh, outcome)) => {
                if outcome == Outcome::OfferUnconfirmed {
                    self.unconfirmed_offers.insert(fresh.job_id.clone());
                } else {
                    self.unconfirmed_offers.remove(&fresh.job_id);
                }
                if outcome == Outcome::DesktopUnavailable {
                    if let Some(offer) = pending_offer {
                        self.targets.retain(|target| target != &offer.target);
                    }
                }
                if let Some(row) = self.rows.iter_mut().find(|v| v.job_id == fresh.job_id) {
                    *row = fresh.for_display();
                }
                self.checked = outcome != Outcome::Unconfirmed;
                self.message = Some(match outcome {
                    Outcome::Refreshed=>"Job status updated.",
                    Outcome::Changed=>"The job changed. Review its latest status before acting.",
                    Outcome::Scheduled=>"Recovery scheduled. Refresh to check progress.",
                    Outcome::Offered=>"Desktop offer confirmed. Check the job for acceptance and progress.",
                    Outcome::OfferUnconfirmed=>"The offer was not confirmed. Check this job before deciding what to do next.",
                    Outcome::DesktopUnavailable=>"That desktop is no longer available for this project. Refresh to see who is waiting.",
                    Outcome::Unconfirmed=>"The service didn’t confirm the request. The latest status is shown. Refresh before deciding whether to retry.",
                });
            }
        }
    }
}

fn exchange<F>(project: &str, request: Request, mut send: F) -> Result<Reply>
where
    F: FnMut(&str, Option<Value>) -> Result<Value>,
{
    ensure!(uuid(project));
    let base = format!("projects/{project}/jobs");
    match request {
        Request::List {
            attention,
            mut cursor,
        } => {
            let mut seen = HashSet::new();
            // Filtering is performed after each bounded storage query.
            // Keep an explicit continuation even after four empty slices.
            for pass in 0..4 {
                let mut body = json!({"needsAttention":attention,"limit":40});
                if let Some(c) = cursor {
                    ensure!(!c.is_empty() && c.len() <= 8192 && seen.insert(c.clone()));
                    body["cursor"] = Value::String(c);
                }
                let page: Page =
                    serde_json::from_value(send(&format!("{base}/page"), Some(body))?)?;
                let mut ids = HashSet::new();
                ensure!(page.jobs.len() <= 40);
                for row in &page.jobs {
                    row.check(project)?;
                    ensure!(ids.insert(&row.job_id));
                }
                if let Some(c) = &page.next {
                    ensure!(!c.is_empty() && c.len() <= 8192 && !seen.contains(c));
                }
                if !page.jobs.is_empty() || page.next.is_none() || pass == 3 {
                    return Ok(Reply::Page(page));
                }
                cursor = page.next;
            }
            unreachable!()
        }
        Request::Status(original) => {
            original.check(project)?;
            let path = format!("{base}/{}/status", original.job_id);
            let fresh: Record = serde_json::from_value(send(&path, None)?)?;
            fresh.check(project)?;
            ensure!(fresh.job_id == original.job_id && fresh.generation >= original.generation);
            Ok(Reply::Checked(fresh, Outcome::Refreshed))
        }
        Request::Offer(offer) => offers::send_offer(project, offer, send),
        Request::Repair(original, scope) => {
            original.check(project)?;
            ensure!(original.can_repair(scope));
            let path = format!("{base}/{}", original.job_id);
            let decode = |v| -> Result<Record> {
                let row: Record = serde_json::from_value(v)?;
                row.check(project)?;
                ensure!(row.job_id == original.job_id && row.generation >= original.generation);
                Ok(row)
            };
            let status = format!("{path}/status");
            let before = decode(send(&status, None)?)?;
            if before != original || !before.can_repair(scope) {
                return Ok(Reply::Checked(before, Outcome::Changed));
            }
            let body = json!({"generation":original.generation,"scope":scope.scope()});
            // Never repeat a mutation when an acknowledgement disappears.
            let answer = send(&format!("{path}/repair"), Some(body));
            let after = decode(send(&status, None)?)?;
            let scheduled = after.generation == original.generation
                && answer.is_ok_and(|v| {
                    v["scheduled"] == true
                        && v["scope"] == scope.scope()
                        && v.get("generation").is_none_or(|n| n == original.generation)
                        && v.get("jobId").is_none_or(|s| s == &original.job_id)
                        && v.get("projectId").is_none_or(|s| s == project)
                });
            Ok(Reply::Checked(
                after,
                if scheduled {
                    Outcome::Scheduled
                } else {
                    Outcome::Unconfirmed
                },
            ))
        }
    }
}

#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn read_session(owner: &str, project: &str, epoch: u64) -> Result<(super::AccessGrant, Value)> {
    use super::{authorize, call, GUARD};
    ensure!(uuid(owner) && uuid(project) && super::epoch() == epoch);
    let access = {
        let _guard = GUARD.lock().map_err(|_| anyhow::anyhow!("Account busy"))?;
        ensure!(super::epoch() == epoch);
        authorize(None, false)?.0
    };
    let me = call(&access, "me", None)?;
    ensure!(me["accountId"] == owner && super::epoch() == epoch);
    Ok((access, me))
}
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
pub fn run(owner: &str, project: &str, epoch: u64, request: Request) -> Result<Reply> {
    let (access, me) = read_session(owner, project, epoch)?;
    if let Request::Offer(offer) = &request {
        ensure!(offer.belongs_to(owner, project));
    }
    let mut reply = exchange(project, request, |path, body| {
        ensure!(super::epoch() == epoch);
        let result = super::call(&access, path, body)?;
        ensure!(super::epoch() == epoch);
        Ok(result)
    })?;
    if let Reply::Page(page) = &mut reply {
        page.targets = offers::targets(&me, owner, project);
        page.comparison_session = comparison::Session::from_me(&me, owner, project, epoch);
    }
    Ok(reply)
}
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub fn run(_: &str, _: &str, _: u64, _: Request) -> Result<Reply> {
    anyhow::bail!("Account unavailable")
}

#[cfg(test)]
mod tests {
    use super::*;
    const PROJECT: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    const JOB: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";

    fn raw() -> Value {
        json!({"jobId":JOB,"projectId":PROJECT,"generation":3,"kind":"codex","mode":"api",
            "status":"QUEUED","outboxState":"NEEDS_REPAIR","repairScopes":["outbox"],
            "recoveryIssues":[{"scope":"outbox","state":"NEEDS_REPAIR","reason":"throttled",
            "attempts":6,"action":"retry-delivery","updatedAt":1700000000}]})
    }
    fn row(v: Value) -> Record {
        serde_json::from_value(v).unwrap()
    }
    fn attention() -> Request {
        Request::List {
            attention: true,
            cursor: None,
        }
    }

    #[test]
    fn editor_checks_show_safe_progress_without_replaying_the_run() {
        for (reason, expected) in [
            ("awaiting-expiry", "reservation to expire"),
            ("live", "recently reported activity"),
            ("awaiting-result", "Waiting for the result"),
            ("interrupted", "may still be running"),
            ("legacy-unverified", "older Unity run"),
            ("invalid-evidence", "could not verify"),
            ("transfer-unavailable", "storage is unavailable"),
            ("not-assigned", "No Unity editor"),
            ("private diagnostic", "existing Unity run"),
        ] {
            let data = json!({
                "jobId": JOB, "projectId": PROJECT, "generation": 3,
                "mode": "cloud", "kind": "companion-native", "status": "EXPIRED",
                "editorRecovery":"PENDING", "editorRecoveryReason":reason,
                "editorRecoveryAt":1700000000, "editorRecoveryAttempts":4,
                "cleanupState":"NEEDS_REPAIR", "repairScopes":["job"],
            });
            let item = row(data).for_display();
            assert!(item
                .summary()
                .contains("Worker expired · Unity recovery pending"));
            let detail = item.recovery_issues[0].detail();
            assert!(detail.contains(expected), "{detail}");
            assert!(detail.contains("Checks so far · 4") && detail.contains("Updated "));
            assert!(!detail.contains("private diagnostic"));
            for op in [Repair::Delivery, Repair::Cleanup] {
                assert!(!item.can_repair(op));
                assert!(
                    exchange(PROJECT, Request::Repair(item.clone(), op), |_, _| panic!()).is_err()
                );
            }
        }
    }

    #[test]
    fn a_new_hold_blocks_even_an_already_confirmed_delivery_and_allows_status_only() {
        let mut parked = raw();
        parked["waitReason"] = json!("project-hold");
        let reply = exchange(
            PROJECT,
            Request::Repair(row(raw()), Repair::Delivery),
            |path, body| {
                assert!(path.ends_with("/status") && body.is_none());
                Ok(parked.clone())
            },
        )
        .unwrap();
        let Reply::Checked(fresh, Outcome::Changed) = reply else {
            panic!()
        };
        assert!(!fresh.can_repair(Repair::Delivery));
        let ticket = Uuid::new_v4();
        let mut view = View {
            pending: Some(ticket),
            ..Default::default()
        };
        view.accept(
            ticket,
            false,
            Ok(Reply::Page(Page {
                jobs: vec![fresh],
                next: None,
                targets: vec![],
                comparison_session: None,
            })),
        );
        let card = &view.rows[0];
        assert!(card.summary().contains("Queued · Project handoff"));
        assert_eq!(card.recovery_issues.len(), 1);
        let text = card.recovery_issues[0].detail();
        assert!(text.contains("Do not submit it again") && !text.contains("Resend"));
        let checked = exchange(PROJECT, Request::Status(card.clone()), |path, body| {
            assert!(path.ends_with("/status") && body.is_none());
            Ok(raw())
        })
        .unwrap();
        view.pending = Some(ticket);
        view.accept(ticket, false, Ok(checked));
        assert_eq!(view.rows[0], row(raw()));
    }

    #[test]
    fn quarantined_editor_has_no_success_or_retry_even_with_stale_permissions() {
        let item = row(json!({
            "jobId":JOB, "projectId":PROJECT, "generation":1, "mode":"cloud",
            "kind":"companion-native", "status":"COMPLETE", "editorState":"quarantined",
            "cleanupState":"NEEDS_REPAIR","repairScopes":["job","outbox"],
            "recoveryIssues":[{"scope":"job","state":"NEEDS_REPAIR","action":"retry-cleanup",
            "reason":"cleanup-failed","attempts":1}]
        }))
        .for_display();
        let title = item.summary();
        assert!(title.contains("quarantined") && !title.contains("Complete"));
        assert_eq!(item.recovery_issues.len(), 1);
        let text = item.recovery_issues[0].detail();
        assert!(
            text.contains("confirmed Unity stopped")
                && text.contains("No result could be recovered")
        );
        assert!(text.contains("will not retry") && !text.contains("Retry cleanup"));
        assert!(!item.can_repair(Repair::Cleanup) && !item.can_repair(Repair::Delivery));
    }

    #[test]
    fn a_late_unity_result_does_not_change_the_worker_outcome() {
        for (status, expected) in [
            ("COMPLETE", "Complete"),
            ("FAILED", "Failed"),
            ("EXPIRED", "Worker expired"),
        ] {
            for (state, description) in [
                ("finished", "Unity finished · Result saved"),
                ("closed", "closed before execution"),
            ] {
                let record = row(json!({
                    "jobId":JOB, "projectId":PROJECT, "generation":1, "mode":"cloud",
                    "kind":"companion-native", "status":status, "editorState":state
                }))
                .for_display();
                assert!(
                    record.summary().contains(expected) && record.summary().contains(description)
                );
                assert!(record.recovery_issues.is_empty() && !record.can_repair(Repair::Delivery));
            }
        }
    }

    #[test]
    fn sparse_pages_keep_continuation_and_reject_loops_and_foreign_rows() {
        let mut n = 0;
        let reply = exchange(PROJECT, attention(), |path, body| {
            assert!(path.ends_with("/jobs/page"));
            let body = body.unwrap();
            assert_eq!(body["needsAttention"], true);
            if n > 0 {
                assert_eq!(body["cursor"], format!("page{n}"))
            }
            n += 1;
            Ok(json!({"jobs":[],"next":format!("page{n}")}))
        })
        .unwrap();
        let Reply::Page(page) = reply else { panic!() };
        assert!(page.jobs.is_empty());
        assert_eq!(page.next.as_deref(), Some("page4"));
        assert!(exchange(PROJECT, attention(), |_, _| Ok(
            json!({"jobs":[],"next":"stuck"})
        ))
        .is_err());
        let mut other = raw();
        other["projectId"] = json!(JOB);
        for bad in [json!([other]), json!([raw(), raw()]), json!([{}])] {
            assert!(exchange(PROJECT, attention(), |_, _| Ok(json!({"jobs":bad}))).is_err());
        }
    }
    #[test]
    fn status_is_read_only_and_scoped_to_this_job_or_a_newer_generation() {
        let mut current = raw();
        current["recoveryIssues"] = json!([{"scope":"effect","state":"BLOCKED","reason":"uncertain-charge","action":"review-provider","attempts":2}]);
        let item = row(current.clone());
        assert!(!item.can_repair(Repair::Delivery));
        assert!(item.recovery_issues[0]
            .detail()
            .contains("provider history"));
        assert!(exchange(
            PROJECT,
            Request::Repair(item.clone(), Repair::Delivery),
            |_, _| panic!()
        )
        .is_err());
        for (key, bad) in [
            ("projectId", json!(JOB)),
            ("jobId", json!(PROJECT)),
            ("generation", json!(2)),
        ] {
            let mut stale = current.clone();
            stale[key] = bad;
            assert!(exchange(PROJECT, Request::Status(item.clone()), |_, _| Ok(
                stale.clone()
            ))
            .is_err());
        }
        current["generation"] = json!(4);
        let reply = exchange(PROJECT, Request::Status(item), |path, body| {
            assert_eq!(path, format!("projects/{PROJECT}/jobs/{JOB}/status"));
            assert!(body.is_none());
            Ok(current.clone())
        })
        .unwrap();
        assert!(matches!(reply,Reply::Checked(r,Outcome::Refreshed) if r.generation==4));
    }
    #[test]
    fn stale_preflight_cannot_trigger_a_repair() {
        let mut newer = raw();
        newer["generation"] = json!(4);
        let result = exchange(
            PROJECT,
            Request::Repair(row(raw()), Repair::Delivery),
            |_, body| {
                assert!(body.is_none());
                Ok(newer.clone())
            },
        )
        .unwrap();
        assert!(matches!(result, Reply::Checked(_, Outcome::Changed)));
    }
    #[test]
    fn one_post_and_one_readback_even_when_response_disappears() {
        for (response, outcome) in [
            (None, Outcome::Unconfirmed),
            (
                Some(json!({"scheduled":true,"scope":"job"})),
                Outcome::Unconfirmed,
            ),
            (
                Some(json!({"scheduled":true,"scope":"outbox","generation":1})),
                Outcome::Unconfirmed,
            ),
            (
                Some(json!({"scheduled":true,"scope":"outbox"})),
                Outcome::Scheduled,
            ),
        ] {
            let mut calls = Vec::new();
            let reply = exchange(
                PROJECT,
                Request::Repair(row(raw()), Repair::Delivery),
                |path, body| {
                    calls.push(path.rsplit('/').next().unwrap().to_owned());
                    if let Some(b) = body {
                        assert_eq!(b, json!({"generation":3,"scope":"outbox"}));
                        return response
                            .clone()
                            .ok_or_else(|| anyhow::anyhow!("connection closed"));
                    }
                    Ok(raw())
                },
            )
            .unwrap();
            assert_eq!(calls, ["status", "repair", "status"]);
            let ticket = Uuid::new_v4();
            let mut view = View {
                rows: vec![row(raw())],
                pending: Some(ticket),
                checked: true,
                ..Default::default()
            };
            view.accept(Uuid::new_v4(), false, Err(anyhow::anyhow!("obsolete")));
            assert_eq!(view.pending, Some(ticket));
            assert!(matches!(&reply,Reply::Checked(_,actual) if *actual==outcome));
            view.accept(ticket, false, Ok(reply));
            assert_eq!(view.checked, outcome == Outcome::Scheduled);
        }
    }
    #[test]
    fn legacy_cleanup_is_specific_and_unknown_reasons_are_never_rendered() {
        let mut data = raw();
        data["cleanupState"] = json!("NEEDS_REPAIR");
        data["status"] = json!("COMPLETE");
        data["repairScopes"] = json!(["job"]);
        data.as_object_mut().unwrap().remove("recoveryIssues");
        assert!(row(data.clone()).can_repair(Repair::Cleanup));
        data["mode"] = json!("local");
        assert!(!row(data).can_repair(Repair::Cleanup));
        let mut unknown = raw();
        for key in ["reason", "action", "state"] {
            unknown["recoveryIssues"][0][key] = json!("secret server diagnostic")
        }
        let item = row(unknown);
        assert!(!item.can_repair(Repair::Delivery));
        assert!(!item.recovery_issues[0].detail().contains("secret"));
    }

    /// Feed this test the handler export from infra/accounts/tests/test_recovery_wire.py.
    /// The ordinary offline suite still covers the same exchange with small inline replies.
    #[test]
    fn service_export_when_supplied() {
        let Some(path) = std::env::var_os("MAGS_RECOVERY_WIRE_OUT") else {
            return;
        };
        let data: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(data["schema"], 1);
        let project = data["projectId"].as_str().unwrap();
        for (key, attention, total) in [("pages", false, 5), ("attentionPages", true, 4)] {
            let pages = data[key].as_array().unwrap();
            let mut cursor = None;
            let mut count = 0;
            let mut iter = pages.iter();
            loop {
                let request = Request::List { attention, cursor };
                let reply = exchange(project, request, |_, body| {
                    assert_eq!(body.unwrap()["needsAttention"], attention);
                    Ok(iter.next().unwrap().clone())
                })
                .unwrap();
                let Reply::Page(page) = reply else { panic!() };
                for record in &page.jobs {
                    let fresh = &data["statusById"][&record.job_id];
                    let status = exchange(project, Request::Status(record.clone()), |_, body| {
                        assert!(body.is_none());
                        Ok(fresh.clone())
                    })
                    .unwrap();
                    assert!(matches!(status,Reply::Checked(r,Outcome::Refreshed) if &r==record));
                    if data["ids"]["uncertain"] == record.job_id {
                        assert!(!record.can_repair(Repair::Delivery));
                        assert!(!record.can_repair(Repair::Cleanup));
                    }
                }
                count += page.jobs.len();
                cursor = page.next;
                if cursor.is_none() {
                    break;
                }
            }
            assert_eq!(count, total);
            assert!(iter.next().is_none());
        }
        for (i, op) in [Repair::Delivery, Repair::Cleanup].into_iter().enumerate() {
            let pair = &data["repairs"][i];
            let mut keys = ["before", "ack", "after"].into_iter();
            let result = exchange(
                project,
                Request::Repair(row(pair["before"].clone()), op),
                |_, body| {
                    let k = keys.next().unwrap();
                    if k == "ack" {
                        assert_eq!(body.unwrap(), pair["request"]);
                    } else {
                        assert!(body.is_none())
                    }
                    Ok(pair[k].clone())
                },
            )
            .unwrap();
            assert!(matches!(result,Reply::Checked(r,Outcome::Scheduled) if !r.can_repair(op)));
            assert!(keys.next().is_none());
        }
    }
}
