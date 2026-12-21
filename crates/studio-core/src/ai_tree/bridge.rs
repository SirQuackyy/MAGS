//! Studio ↔ Unity for enemy AI: build a tree asset (`ai_tree_build`) and the live debugger
//! (`ai_debug list | watch | stop`) that reads the runtime's snapshots of running agents.

use super::{compile, default_asset_path, load, source_hash, Status, TreeDef};
use crate::engine::Studio;
use crate::unity::{CallOptions, UnityBridge};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::Duration;

/// A running enemy (`EnemyBrain`) in Play Mode.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AgentInfo {
    pub id: String,
    pub name: String,
    pub tree: String,
    pub source_path: String,
    pub source_hash: String,
    pub position: [f64; 3],
    pub watching: bool,
}

impl Default for AgentInfo {
    fn default() -> Self {
        Self { id: String::new(), name: String::new(), tree: String::new(), source_path: String::new(), source_hash: String::new(), position: [0.0; 3], watching: false }
    }
}

/// One recorded tick of an agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Snapshot {
    pub frame: u64,
    pub time: f64,
    pub source_path: String,
    pub source_hash: String,
    /// Running node ids, root → leaf.
    pub path: Vec<String>,
    /// Result of every node ticked in that tick (`success` / `failure` / `running`).
    pub statuses: BTreeMap<String, String>,
    pub blackboard: BTreeMap<String, Value>,
}

impl Snapshot {
    pub fn matches_source(&self, path: &str, hash: &str) -> bool {
        !hash.is_empty() && !path.is_empty() && self.source_path == path && self.source_hash == hash
    }

    pub fn status_map(&self) -> BTreeMap<String, Status> {
        self.statuses.iter().filter_map(|(k, v)| Status::parse(v).map(|s| (k.clone(), s))).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct WatchResult {
    pub agent: String,
    pub playing: bool,
    /// Pass back as `since` to get only newer snapshots.
    pub cursor: u64,
    pub snapshots: Vec<Snapshot>,
    pub error: Option<String>,
}

fn opts(secs: u64) -> CallOptions {
    CallOptions { timeout: Duration::from_secs(secs), role: "studio".into(), allow_batch: false }
}

/// `ai_tree_build` arguments for a tree (validated + compiled).
pub fn build_request(t: &TreeDef, source_rel: &str, source_text: &str, asset: Option<&str>) -> Result<Value> {
    let path = asset.map(str::to_owned).unwrap_or_else(|| default_asset_path(t));
    if !path.starts_with("Assets/") || !path.ends_with(".asset") || path.contains("..") {
        bail!("asset path must be Assets/….asset (got `{path}`)");
    }
    Ok(json!({ "tree": compile(t, source_rel, &source_hash(source_text))?, "path": path }))
}

impl Studio {
    fn enemy_ai_bridge(&self) -> Result<UnityBridge> {
        let cfg = self.config();
        let mut b = UnityBridge::new(&self.paths.root, cfg.unity.editor_path.clone());
        b.eval_cli = cfg.unity.eval_cli.clone();
        if !b.is_online() {
            bail!("open the project in Unity — the Enemy AI tab talks to the running Editor");
        }
        Ok(b)
    }

    /// Compile `Design/ai/<file>` and write its BehaviourTreeAsset.
    pub async fn ai_tree_build(&self, source_rel: &str, asset: Option<&str>) -> Result<Value> {
        let (t, text) = load(&self.paths.root, source_rel)?;
        self.ai_tree_submit(source_rel, &t, &text, asset).await
    }

    /// Build the exact saved source the desktop tree preview was based on.
    pub async fn ai_tree_build_selected(&self, source_rel: &str, text: &str) -> Result<Value> {
        super::require_selected(&self.paths.root, source_rel, text)?;
        let tree = super::parse(text, source_rel.to_ascii_lowercase().ends_with(".json"))?;
        self.ai_tree_submit(source_rel, &tree, text, None).await
    }

    async fn ai_tree_submit(&self, source_rel: &str, tree: &TreeDef, text: &str, asset: Option<&str>) -> Result<Value> {
        let req = build_request(tree, source_rel, text, asset)?;
        self.enemy_ai_bridge()?.call("ai_tree_build", req, &opts(60)).await?.into_result()
    }

    pub async fn ai_debug_list(&self) -> Result<(bool, Vec<AgentInfo>)> {
        let v = self.enemy_ai_bridge()?.call("ai_debug", json!({ "action": "list" }), &opts(10)).await?.into_result()?;
        let agents = serde_json::from_value(v["agents"].clone()).context("unexpected ai_debug list result")?;
        Ok((v["playing"].as_bool().unwrap_or(false), agents))
    }

    pub async fn ai_debug_watch(&self, agent: &str, since: u64) -> Result<WatchResult> {
        let v = self.enemy_ai_bridge()?.call("ai_debug", json!({ "action": "watch", "agent": agent, "since": since }), &opts(10)).await?.into_result()?;
        serde_json::from_value(v).context("unexpected ai_debug watch result")
    }

    pub async fn ai_debug_stop(&self, agent: &str) -> Result<()> {
        self.enemy_ai_bridge()?.call("ai_debug", json!({ "action": "stop", "agent": agent }), &opts(10)).await?.into_result()?;
        Ok(())
    }
}
