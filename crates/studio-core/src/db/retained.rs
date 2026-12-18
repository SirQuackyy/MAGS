//! An operator may project already sealed, source-only deltas onto a different
//! revision explicitly named in the approved plan. No prompt or advisory
//! evidence can opt in. Keep the original checkout, plan and deliveries.
use super::*;
use anyhow::ensure;
use git2::{Oid, Repository};
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Layer {
    pub task: String,
    pub output: String,
    pub projected: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RetainedSource {
    pub idea: String,
    pub root: String,
    pub revision: String,
    pub base: String,
    pub prior: String,
    pub source: String,
    pub tree: String,
    pub layers: Vec<Layer>,
    pub tasks: BTreeSet<String>,
}

impl RetainedSource {
    pub(crate) fn key(idea: &str) -> String {
        format!("retained-source-v1:{idea}")
    }

    pub(crate) fn read(c: &Connection, id: &str, task: &str) -> Result<Option<Self>> {
        let value: Option<String> = c
            .query_row("SELECT value FROM meta WHERE key=?", [Self::key(id)], |r| {
                r.get(0)
            })
            .optional()?;
        let Some(value) = value else { return Ok(None) };
        let spec: Self = serde_json::from_str(&value)?;
        ensure!(spec.idea == id, "Retained source belongs to another plan");
        Ok(spec.tasks.contains(task).then_some(spec))
    }

    pub(crate) fn checkout(&self, task: &str) -> String {
        format!("{task}\0retained@{}", self.source)
    }

    pub(crate) fn verify(&self, c: &Connection, r: &Repository) -> Result<()> {
        let get = |key: String| -> Result<Value> {
            let raw: String = c.query_row("SELECT value FROM meta WHERE key=?", [key], |row| {
                row.get(0)
            })?;
            Ok(serde_json::from_str(&raw)?)
        };
        let id = &self.idea;
        let plan = get(format!("plan-v1:{id}"))?;
        ensure!(
            plan["base"] == self.base
                && plan["revision"] == self.revision
                && plan["fallbacks"] == serde_json::json!({}),
            "Retained source plan changed"
        );
        let card: String = c.query_row(
            "SELECT blueprint FROM ideas WHERE id=? AND gate='approved'",
            [id],
            |row| row.get(0),
        )?;
        let bp: crate::blueprint::FeatureBlueprint = serde_json::from_str(&card)?;
        let first = self.layers.first().context("Missing source producer")?;
        ensure!(
            self.source.parse::<Oid>()?.to_string() == self.source
                && self.prior.parse::<Oid>()?.to_string() == self.prior
                && bp.assets.is_empty()
                && self.tasks.contains(&self.root)
                && bp
                    .tasks
                    .iter()
                    .any(|t| t.id == first.task && t.detail.contains(&self.source))
                && self.source != self.base
                && r.find_commit(self.source.parse()?)?.tree_id().to_string() == self.tree,
            "Missing approved source or unexpected asset work"
        );
        let mut parent: Oid = self.source.parse()?;
        let mut seen = BTreeSet::new();
        for layer in &self.layers {
            let task = &layer.task;
            ensure!(
                seen.insert(task.clone())
                    && !self.tasks.contains(task)
                    && c.query_row(
                        "SELECT status='done' FROM tasks WHERE idea_id=? AND task_id=?",
                        params![id, task],
                        |row| row.get::<_, bool>(0)
                    )?,
                "Invalid retained producer"
            );
            let out = get(format!("output-v1:{id}:{task}"))?;
            let input = get(format!("inputs-v1:{id}:{task}"))?;
            ensure!(
                input == out["input"]
                    && input["plan"] == plan
                    && input["task"] == *task
                    && out["commit"] == layer.output
                    && out["assets"] == serde_json::json!({}),
                "Retained delivery changed"
            );
            let old = r.find_commit(layer.output.parse()?)?;
            let new = r.find_commit(layer.projected.parse()?)?;
            ensure!(
                old.id().to_string() == layer.output
                    && new.id().to_string() == layer.projected
                    && r.refname_to_id(&crate::engine::manifest::output_reference(
                        id,
                        task,
                        &layer.output
                    )?)? == old.id()
                    && old.tree_id().to_string() == out["tree"].as_str().unwrap_or_default()
                    && new.parent_count() == 1
                    && new.parent_id(0)? == parent,
                "Retained history changed"
            );
            let before = r.find_commit(
                input["snapshot"]
                    .as_str()
                    .context("Missing input")?
                    .parse()?,
            )?;
            let original = delta(r, before.id(), old.id())?;
            ensure!(
                !original.is_empty()
                    && original == delta(r, parent, new.id())?
                    && out["changes"].as_object().is_some_and(|files| files.len()
                        == original.len()
                        && original
                            .iter()
                            .all(|(path, _, after)| files.get(path).and_then(Value::as_str)
                                == Some(after.as_str()))),
                "Projected files, input bytes or modes differ from the sealed output"
            );
            parent = new.id();
        }
        for task in &self.tasks {
            let n = bp
                .tasks
                .iter()
                .find(|n| n.id == *task)
                .context("Unknown retained consumer")?;
            ensure!(
                !n.role.produces_assets()
                    && n.produces_assets.is_empty()
                    && n.consumes_assets.is_empty()
                    && n.deps.contains(&first.task)
                    && n.deps
                        .iter()
                        .all(|d| seen.contains(d) || self.tasks.contains(d))
                    && self
                        .layers
                        .iter()
                        .skip_while(|l| n.deps.contains(&l.task))
                        .all(|l| !n.deps.contains(&l.task)),
                "Consumer requires a different set of sealed inputs"
            );
        }
        ensure!(
            bp.tasks
                .iter()
                .all(|t| seen.contains(&t.id) || self.tasks.contains(&t.id)),
            "Only a complete source-only repair can be isolated"
        );
        Ok(())
    }
}

fn delta(r: &Repository, base: Oid, tip: Oid) -> Result<Vec<(String, String, String)>> {
    let a = r.find_commit(base)?.tree()?;
    let b = r.find_commit(tip)?.tree()?;
    r.diff_tree_to_tree(Some(&a), Some(&b), None)?
        .deltas()
        .map(|d| {
            let f = d.new_file();
            let old = d.old_file();
            let path = f
                .path()
                .and_then(std::path::Path::to_str)
                .context("Invalid overlay path")?;
            ensure!(
                matches!(
                    old.mode(),
                    git2::FileMode::Unreadable | git2::FileMode::Blob
                ) && f.mode() == git2::FileMode::Blob
                    && (path.starts_with("Assets/") || path.starts_with("Docs/"))
                    && (path.ends_with(".cs") || path.ends_with(".json") || path.ends_with(".md")),
                "Unsupported overlay file"
            );
            Ok((path.to_owned(), old.id().to_string(), f.id().to_string()))
        })
        .collect()
}
