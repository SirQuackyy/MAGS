//! Local-only description of the audited native candidate parked for an Editor.
use super::*;
use std::io::Write;

mod receipt;
pub(in crate::engine) use receipt::{workflow_job, HostedProof};

impl Studio {
    fn hosted_handoff_path(&self, id: &str) -> Result<PathBuf> {
        ensure!(
            id.starts_with("idea-")
                && id.len() <= 64
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'),
            "Invalid workflow ID"
        );
        let repository = Repository::open(&self.paths.root)?;
        Ok(repository
            .commondir()
            .join("mags-verification")
            .join(format!("{id}.json")))
    }

    pub(in crate::engine) fn clear_hosted_handoff(&self, id: &str) -> Result<()> {
        match fs::remove_file(self.hosted_handoff_path(id)?) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    fn hosted_handoff_input_digest(
        &self,
        inputs: &crate::engine::evidence::Inputs,
        required: &super::Required,
    ) -> Result<String> {
        planning::digest(&(POLICY, inputs, &required.stages, &required.names, &required.external))
    }

    pub(in crate::engine) fn check_hosted_handoff_inputs(
        &self, id: &str, plan: &Value, inputs: &crate::engine::evidence::Inputs, head: &str,
    ) -> Result<()> {
        let required = self.required_runs(id, None, &inputs.base, head)?;
        let expected = self.hosted_handoff_input_digest(inputs, &required)?;
        ensure!(plan["inputDigest"] == expected, "Failed verification inputs changed");
        Ok(())
    }

    pub(in crate::engine) fn save_hosted_handoff(
        &self,
        id: &str,
        candidate: &crate::worktree::WorktreeInfo,
        inputs: &crate::engine::evidence::Inputs,
        head: &str,
    ) -> Result<()> {
        let Some(wait) = self.executable_wait(id)? else {
            return Ok(());
        };
        ensure!(
            wait.base == inputs.base
                && wait.head == head
                && wait.workflow_pin == self.phone_pin(id)?,
            "Editor wait belongs to another workflow revision"
        );
        ensure!(
            self.execution_plan(id)?.is_some()
                && self.inspect_candidate(id, candidate, inputs)? == head,
            "Hosted verification requires a current approved workflow candidate"
        );
        self.verify_outputs_in_tree(id, head)?;
        let required = self.required_runs(id, None, &inputs.base, head)?;
        if !required.attested.is_empty() || !required.external.is_empty()
            || super::context::required_for_hosted(&self.paths.root, &inputs.base, head)?
        {
            return Ok(());
        }
        let repository = Repository::open(&self.paths.root)?;
        let commit = repository.find_commit(head.parse()?)?;
        let mut document = serde_json::json!({
            "version": 1,
            "workflow": id,
            "source": format!("refs/heads/{}", candidate.branch),
            "destination": { "ref": format!("refs/heads/{}", inputs.branch), "commit": inputs.base },
            "commit": head,
            "tree": commit.tree_id().to_string(),
            "inputDigest": self.hosted_handoff_input_digest(inputs, &required)?,
            "stages": required.stages,
            "namedTests": required.names,
            "externalChecks": required.external,
        });
        // The worker can isolate a failing check even when applying a repair
        // requires review. The handoff does not authorize edits or merges.
        if !self.pending_hosted_repair(id)? {
            match self.isolation_handoff(id) {
                Ok(Some(plan)) => document["isolation"] = plan,
                Ok(None) => (),
                Err(error) => self.log(Level::Warn, "verification", format!("{id} · Isolation plan unavailable: {error}")),
            }
        }
        let mut encoded = serde_json::to_vec(&document)?;
        if encoded.len() >= 65536 && document.as_object_mut().and_then(|plan| plan.remove("isolation")).is_some() {
            // A large repair manifest must not displace the original run.
            encoded = serde_json::to_vec(&document)?;
        }
        let file = self.hosted_handoff_path(id)?;
        let directory = file.parent().context("Missing handoff directory")?;
        fs::create_dir_all(directory)?;
        ensure!(
            directory.symlink_metadata()?.is_dir(),
            "Invalid handoff directory"
        );
        let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
        temporary.as_file_mut().write_all(&encoded)?;
        temporary.as_file_mut().write_all(b"\n")?;
        temporary.as_file().sync_all()?;
        temporary.persist(file)?;
        Ok(())
    }
}
