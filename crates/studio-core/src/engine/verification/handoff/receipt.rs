//! Import verified coordinator receipts through the authenticated Companion pipe.
use super::*;
use std::io::Read;

const PREFIX: &str = "native-";
const LEGACY_PREFIX: &str = "native-auto-";

pub(in crate::engine) fn workflow_job(job: &str) -> Option<&str> {
    job.strip_prefix(LEGACY_PREFIX).or_else(|| job.strip_prefix(PREFIX))
}

/// Reference to a confirmed receipt saved by the originating desktop.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(in crate::engine) struct HostedProof {
    receipt: String,
    previous_integration: String,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Receipt {
    job: String,
    generation: u64,
    candidate: String,
    commit: String,
    base: String,
    tree: String,
    input_digest: String,
    evidence: String,
    attempt: String,
    source: String,
    checks: BTreeMap<String, Check>,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Check {
    kind: String,
    environment: String,
    candidate: String,
    commit: String,
    artifact: String,
    passed: bool,
    case_digest: Option<String>,
}

fn hash(text: &str, width: usize) -> bool {
    text.len() == width
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn receipt_key(id: &str) -> String {
    format!("hosted-verification-receipt:{id}")
}

impl Studio {
    pub(in crate::engine) fn current_handoff(&self, id: &str) -> Result<serde_json::Value> {
        let path = self.hosted_handoff_path(id)?;
        ensure!(path.symlink_metadata()?.is_file(), "Invalid handoff file");
        let mut raw = Vec::new();
        fs::File::open(path)?.take(65_537).read_to_end(&mut raw)?;
        ensure!(raw.len() <= 65_536, "Oversized handoff");
        let plan: serde_json::Value = serde_json::from_slice(&raw)?;
        let wait = self
            .executable_wait(id)?
            .context("Workflow no longer awaits verification")?;
        ensure!(
            plan["workflow"] == id
                && plan["version"] == 1
                && plan["commit"] == wait.head
                && plan["destination"]["commit"] == wait.base
                && wait.workflow_pin == self.phone_pin(id)?,
            "Hosted verification inputs have changed"
        );
        let row = self.db.idea(id)?.context("Missing workflow")?;
        let tasks = self.db.tasks(id)?;
        ensure!(
            row.gate == GateState::Approved
                && !tasks.is_empty()
                && tasks
                    .iter()
                    .all(|(task, _, _)| task.status == TaskStatus::Done)
                && !self.db.manually_paused(id, None)?
                && !self.draining(),
            "Workflow no longer accepts verification results"
        );
        for flag in [
            "mags-cancelled",
            "mags-deleted",
            "discarded",
            "main-merge",
            "merge-done",
        ] {
            ensure!(
                self.db.meta_get(&format!("{flag}:{id}"))?.is_none(),
                "Workflow is closed"
            );
        }
        Ok(plan)
    }

    /// Bounded read-only requests. The adapter polls even without an Editor.
    pub fn hosted_verification_requests(&self) -> Result<Vec<serde_json::Value>> {
        let repository = Repository::open(&self.paths.root)?;
        let directory = repository.commondir().join("mags-verification");
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
            Err(error) => return Err(error.into()),
        };
        let mut ids: Vec<_> = entries
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                (path.extension()?.to_str()? == "json")
                    .then(|| path.file_stem()?.to_str().map(str::to_owned))
                    .flatten()
            })
            .collect();
        ids.sort();
        let mut requests = Vec::new();
        for id in ids {
            let Ok(plan) = self.current_handoff(&id) else {
                continue;
            };
            let (Some(commit), Some(input)) =
                (plan["commit"].as_str(), plan["inputDigest"].as_str())
            else {
                continue;
            };
            if !hash(commit, 40) || !hash(input, 64) {
                continue;
            }
            if self
                .db
                .meta_get(&receipt_key(&id))?
                .and_then(|value| serde_json::from_str::<Receipt>(&value).ok())
                .is_some_and(|receipt| receipt.commit == commit && receipt.input_digest == input)
            {
                continue;
            }
            requests.push(serde_json::json!({"job": format!("{PREFIX}{id}"), "commit": commit, "inputDigest": input}));
            if requests.len() >= 64 {
                break;
            }
        }
        Ok(requests)
    }

    fn validate_hosted_checks(
        &self,
        id: &str,
        receipt: &Receipt,
        inputs: &crate::engine::evidence::Inputs,
    ) -> Result<()> {
        let required = self.required_runs(id, None, &receipt.base, &receipt.commit)?;
        ensure!(
            required.attested.is_empty(),
            "Required QA evidence missing. Independent signatures need their own verified archives."
        );
        ensure!(
            !super::super::context::required_for_hosted(
                &self.paths.root,
                &receipt.base,
                &receipt.commit,
            )?,
            "Required QA evidence missing. The architecture gate needs the Unity compiler graph."
        );
        let current_input = planning::digest(&(
            POLICY,
            &inputs,
            &required.stages,
            &required.names,
            &required.external,
        ))?;
        ensure!(
            current_input == receipt.input_digest
                && required.external.is_empty()
                && required.stages.len() == receipt.checks.len()
                && required.stages.contains("compile"),
            "Hosted receipt does not cover the current verification requirements"
        );
        for stage in &required.stages {
            let kind = if stage == "compile" {
                "unity-compile"
            } else {
                stage.as_str()
            };
            let check = receipt
                .checks
                .get(stage)
                .context("Missing hosted verification check")?;
            let cases = required.names.get(stage).and_then(hosted::case_digest);
            ensure!(
                check.kind == kind
                    && check.passed
                    && check.candidate == receipt.candidate
                    && check.commit == receipt.commit
                    && hash(&check.environment, 64)
                    && hash(&check.artifact, 64)
                    && check.case_digest == cases,
                "Hosted verification check differs from the workflow requirements"
            );
        }

        Ok(())
    }

    fn read_hosted_receipt(&self, id: &str) -> Result<Option<Receipt>> {
        self.db
            .meta_get(&receipt_key(id))?
            .map(|value| serde_json::from_str(&value).map_err(Into::into))
            .transpose()
    }

    pub(in crate::engine) fn hosted_proof_for_candidate(
        &self,
        id: &str,
        inputs: &crate::engine::evidence::Inputs,
        head: &str,
    ) -> Result<Option<HostedProof>> {
        let Some(receipt) = self.read_hosted_receipt(id)? else {
            return Ok(None);
        };
        if workflow_job(&receipt.job) != Some(id)
            || receipt.commit != head
            || receipt.base != inputs.base
        {
            return Ok(None);
        }
        let required = self.required_runs(id, None, &inputs.base, head)?;
        let current_input = planning::digest(&(
            POLICY,
            inputs,
            &required.stages,
            &required.names,
            &required.external,
        ))?;
        if receipt.input_digest != current_input {
            return Ok(None);
        }
        let proof = HostedProof {
            receipt: planning::digest(&receipt)?,
            previous_integration: inputs.green.clone(),
        };
        self.verify_hosted_proof(id, inputs, head, &proof)?;
        Ok(Some(proof))
    }

    pub(in crate::engine) fn verify_hosted_proof(
        &self,
        id: &str,
        inputs: &crate::engine::evidence::Inputs,
        head: &str,
        proof: &HostedProof,
    ) -> Result<()> {
        let receipt = self
            .read_hosted_receipt(id)?
            .context("Missing hosted verification receipt")?;
        let repo = Repository::open(&self.paths.root)?;
        let commit = repo.find_commit(head.parse()?)?;
        ensure!(
            workflow_job(&receipt.job) == Some(id)
                && receipt.commit == head
                && receipt.base == inputs.base
                && receipt.tree == commit.tree_id().to_string()
                && proof.receipt == planning::digest(&receipt)?
                && (inputs.green == proof.previous_integration || inputs.green == head),
            "Hosted evidence no longer matches this candidate"
        );
        // Publication advances the integration ref. Recreate the exact input
        // binding the worker was assigned while still checking today's policy.
        let mut original = inputs.clone();
        original.green.clone_from(&proof.previous_integration);
        self.validate_hosted_checks(id, &receipt, &original)
    }

    pub(in crate::engine) fn can_resume_hosted_wait(&self, id: &str) -> Result<bool> {
        let Ok(plan) = self.current_handoff(id) else {
            return Ok(false);
        };
        let Some(head) = plan["commit"].as_str() else {
            return Ok(false);
        };
        let Ok(inputs) = self.checked_inputs_at_head(id) else {
            return Ok(false);
        };
        Ok(self
            .hosted_proof_for_candidate(id, &inputs, head)?
            .is_some())
    }

    pub(in crate::engine) async fn resume_recorded_hosted_verification(
        self: &Arc<Self>,
    ) -> Result<bool> {
        if self.draining()
            || self
                .shutting_down
                .load(std::sync::atomic::Ordering::Acquire)
            || crate::config::account_migration_held(&self.paths.root)
        {
            return Ok(false);
        }
        let ids = self.db.with(|db| {
            let mut query = db.prepare(
                "SELECT i.id FROM ideas i
                 JOIN meta w ON w.key='unity-editor-wait:'||i.id
                 JOIN meta r ON r.key='hosted-verification-receipt:'||i.id
                 JOIN meta b ON b.key='merge-blocked:'||i.id
                 WHERE i.gate='approved'
                 AND instr(b.value,'Required executable checks: ')>0
                 AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('merge-done:'||i.id,
                     'mags-pause:'||i.id,'mags-cancelled:'||i.id,'mags-deleted:'||i.id,'discarded:'||i.id,
                     'main-merge:'||i.id))
                 ORDER BY i.seq"
            )?;
            let ids = query.query_map([], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(ids)
        })?;
        for id in ids {
            if self.executing.lock().contains(&id) || self.budget.blocks_idea(&id) {
                continue;
            }
            if !self.can_resume_hosted_wait(&id).unwrap_or(false) {
                continue;
            }
            if let Err(error) = self.clone().check_finished_merge(&id).await {
                self.log(
                    Level::Warn,
                    "verification",
                    format!("{id} · Could not resume hosted verification: {error}"),
                );
            }
            return Ok(true);
        }
        Ok(false)
    }

    /// Call only for a coordinator response on the authenticated account adapter pipe.
    pub fn record_hosted_verification(&self, wire: &str) -> Result<bool> {
        self.record_hosted_verification_if(wire, || true)
    }

    pub fn record_hosted_verification_if(&self, wire: &str, current: impl Fn() -> bool) -> Result<bool> {
        ensure!(wire.len() <= 8192 && current(), "Hosted receipt scope changed");

        let receipt: Receipt = serde_json::from_str(wire)?;
        let id = workflow_job(&receipt.job).context("Invalid hosted workflow job")?;
        // Serialize acceptance with native merge checks and scope the action to
        // an already parked, locally audited candidate.
        self.hosted_handoff_path(id)?;
        let _guard = self.write_guard(&format!("queue-{id}"))?;
        let plan = self.current_handoff(id)?;
        ensure!(
            receipt.generation > 0
                && hash(&receipt.commit, 40)
                && hash(&receipt.base, 40)
                && hash(&receipt.tree, 40)
                && hash(&receipt.candidate, 64)
                && hash(&receipt.input_digest, 64)
                && hash(&receipt.evidence, 64)
                && hash(&receipt.attempt, 64)
                && matches!(
                    receipt.source.as_str(),
                    "unity-native-attestation-v1" | "unity-native-archive-v1"
                )
                && plan["commit"] == receipt.commit
                && plan["tree"] == receipt.tree
                && plan["destination"]["commit"] == receipt.base
                && plan["inputDigest"] == receipt.input_digest,
            "Hosted receipt is for different workflow inputs"
        );
        let candidate = self.worktrees.candidate(id)?;
        let inputs = self.checked_inputs_at_head(id)?;
        ensure!(
            self.inspect_candidate(id, &candidate, &inputs)? == receipt.commit,
            "Hosted receipt target is no longer the audited candidate"
        );
        self.verify_outputs_in_tree(id, &receipt.commit)?;
        self.validate_hosted_checks(id, &receipt, &inputs)?;

        let key = receipt_key(id);
        if let Some(raw) = self.db.meta_get(&key)? {
            let prior: Receipt = serde_json::from_str(&raw)?;
            if prior == receipt {
                return Ok(false);
            }
            ensure!(
                prior.generation < receipt.generation,
                "Stale hosted verification generation"
            );
        }
        ensure!(current(), "Hosted receipt scope changed");
        self.db.meta_set(&key, &serde_json::to_string(&receipt)?)?;
        self.wake.notify_waiters();
        Ok(true)
    }
}
