//! Device-local approval preference. A project checkout cannot turn this on.
//! Never persist tool arguments, credentials or an MCP server's command line.
use super::agent::{role_mcp_servers, ToolApproval};
use crate::roles::ALL_ROLES;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(Clone)]
pub(super) enum Scope {
    Studio,
    Extra(String),
    Manual,
}

fn digest(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

pub(super) fn fingerprint(name: &str, table: &Value) -> String {
    // TOML and JSON may enumerate identical tables in a different order.
    let mut normalized = table.clone();
    normalized.sort_all_objects();
    let data = serde_json::to_vec(&(name, normalized)).expect("serializable MCP configuration");
    digest(&data)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    version: u8,
    servers: BTreeSet<String>,
}

impl Grant {
    fn covers(&self, request: &ToolApproval) -> bool {
        match &request.scope {
            Scope::Studio => true,
            Scope::Extra(hash) => self.servers.contains(hash),
            Scope::Manual => false,
        }
    }
}

pub(crate) struct Approvals {
    path: Option<PathBuf>,
    grant: Option<Grant>,
    queue: Vec<ToolApproval>,
}

impl Approvals {
    pub(crate) fn load(project: &Path, config: Option<PathBuf>) -> Self {
        let path = config.and_then(|dir| {
            let root = project.canonicalize().ok()?;
            let hash = digest(root.as_os_str().as_encoded_bytes());
            Some(dir.join("tool-approvals").join(format!("{hash}.json")))
        });
        let grant = path.as_ref().and_then(|p| std::fs::read(p).ok())
            .and_then(|data| serde_json::from_slice::<Grant>(&data).ok())
            .filter(|g| g.version == 1);
        Self { path, grant, queue: vec![] }
    }

    pub(crate) fn enabled(&self) -> bool {
        self.grant.is_some()
    }

    pub(crate) fn set(&mut self, project: &Path, on: bool) -> Result<()> {
        let path = self.path.as_ref().context("No local configuration directory for this project")?;
        if !on {
            // Stop immediately, even if the OS refuses to save the change.
            self.grant = None;
            match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound =>
                    return Err(e).context("Stopped for now. Could not remove the saved preference. Check before reopening."),
                _ => return Ok(()),
            }
        }

        let servers = ALL_ROLES.into_iter().flat_map(|role| role_mcp_servers(project, role))
            .map(|(name, table)| fingerprint(&name, &table)).collect();
        let grant = Grant { version: 1, servers };
        std::fs::create_dir_all(path.parent().unwrap())?;
        crate::unity::atomic_write(path, &serde_json::to_vec(&grant)?)?;
        self.queue.retain(|request| {
            if request.pending() && grant.covers(request) {
                request.accept_automatically();
            }
            request.pending()
        });
        self.grant = Some(grant);
        Ok(())
    }

    /// Serialize the decision with mode changes, including for already running agents.
    pub(crate) fn submit(&mut self, request: ToolApproval) -> bool {
        self.queue.retain(ToolApproval::pending);
        if self.grant.as_ref().is_some_and(|g| g.covers(&request)) {
            request.accept_automatically();
            true
        } else {
            self.queue.push(request);
            false
        }
    }

    pub(crate) fn pending(&mut self) -> Option<ToolApproval> {
        self.queue.retain(ToolApproval::pending);
        self.queue.first().cloned()
    }
}
