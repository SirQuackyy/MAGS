//! Owner-initiated QA follow-up. Original outcomes and completed task rows
//! remain immutable. A scope only allows the private candidate to be tested.
//! Every executable gate still runs and publication requires the exact tree.
use super::*;
use anyhow::ensure;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub(super) struct Followup {
    pub idea: String,
    pub base: String,
    pub head: String,
    pub findings: BTreeMap<String, String>,
    pub files: BTreeMap<String, String>,
    pub bindings: BTreeMap<String, Vec<String>>,
    pub deferred: Vec<String>,
}
impl Studio {
    pub(super) fn checked_followup(&self, id: &str) -> Result<Option<Followup>> {
        let tasks = self.db.tasks(id)?;
        if qa_hold::require_clear(&tasks).is_ok() {
            return Ok(None);
        }
        let Some(raw) = self.db.meta_get(&format!("qa-followup-v1:{id}"))? else {
            qa_hold::require_clear(&tasks)?;
            return Ok(None);
        };
        let f: Followup = serde_json::from_str(&raw)?;
        self.validate_followup(id, &f)?;
        Ok(Some(f))
    }
    fn validate_followup(&self, id: &str, f: &Followup) -> Result<()> {
        let repo = git2::Repository::open(&self.paths.root)?;
        let base = repo.head()?.peel_to_commit()?.id();
        let head = repo.find_commit(f.head.parse()?)?;
        let integ =
            repo.refname_to_id(&format!("refs/heads/{}", worktree::integration_branch(id)))?;
        ensure!(
            f.idea == id
                && base.to_string() == f.base
                && repo.graph_descendant_of(head.id(), base)?
                && (head.id() == integ || repo.graph_descendant_of(head.id(), integ)?),
            "QA follow-up changed. Review the updated base and candidate."
        );
        let mut findings = BTreeMap::new();
        for (t, _, s) in self.db.tasks(id)? {
            ensure!(t.status == TaskStatus::Done, "Unfinished task");
            if let Some(summary) =
                s.filter(|text| t.role == Role::QaTelemetry && qa_hold::rejects_integration(text))
            {
                findings.insert(t.id, crate::phone_assets::digest(&summary));
            }
        }
        ensure!(
            !findings.is_empty() && f.findings == findings,
            "QA findings changed"
        );
        ensure!(
            !f.files.is_empty() && !f.bindings.is_empty(),
            "Missing follow-up evidence"
        );
        let tree = head.tree()?;
        for (path, digest) in &f.files {
            let entry = tree.get_path(std::path::Path::new(path))?;
            ensure!(
                entry.filemode() == 0o100644
                    && crate::phone_assets::digest(std::str::from_utf8(
                        repo.find_blob(entry.id())?.content()
                    )?) == *digest,
                "QA input differs from the reviewed file: {path}"
            );
        }
        let bp = self
            .db
            .idea(id)?
            .context("Missing workflow")?
            .blueprint
            .context("Missing plan")?;
        let mut required = std::collections::BTreeSet::new();
        for t in bp.test_plan {
            if matches!(t.kind.as_str(), "edit-mode" | "play-mode") {
                let names = f
                    .bindings
                    .get(&t.name)
                    .context("Missing scenario evidence")?;
                ensure!(
                    !names.is_empty()
                        && names.iter().all(|n| !n.is_empty()
                            && n.len() <= 512
                            && n.bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"._".contains(&b))),
                    "Missing executable test binding"
                );
                required.insert(t.name);
            }
        }
        ensure!(
            required.len() == f.bindings.len() && f.deferred.iter().all(|s| required.contains(s)),
            "Unexpected QA binding"
        );
        Ok(())
    }
    pub fn stage_qa_followup(&self, id: &str, raw: &str) -> Result<()> {
        let _guard = self.write_guard(&format!("queue-{id}"))?;
        // The prior merge hold is the only state a follow-up may reopen.
        for key in [
            "mags-pause",
            "mags-deleted",
            "mags-cancelled",
            "discarded",
            "main-merge-undone",
            "merge-done",
        ] {
            ensure!(
                self.db.meta_get(&format!("{key}:{id}"))?.is_none(),
                "Workflow held ({key})"
            );
        }
        ensure!(
            self.db
                .idea(id)?
                .is_some_and(|r| r.gate == GateState::Approved),
            "Workflow is not approved"
        );
        ensure!(
            !self.db.manually_paused(id, None)? && self.main_merge_commit(id).is_none(),
            "Workflow unavailable"
        );
        let f: Followup = serde_json::from_str(raw)?;
        self.validate_followup(id, &f)?;
        let c = self.worktrees.candidate(id)?;
        self.prepare_private(id, &c)?;
        let old = worktree::git(&c.path, &["rev-parse", "HEAD"])?
            .trim()
            .to_owned();
        if old != f.head {
            evidence::advance(&c.path, &c.branch, &old, &f.head)?;
        }
        self.remember_private(id, &c)?;
        self.db.meta_set(&format!("qa-followup-v1:{id}"), raw)?;
        Ok(())
    }
}
