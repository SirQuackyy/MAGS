//! Typed, versioned file handoffs. Artifact names are scoped to one producer.
//! No string in a worker response can repair an invalid plan or grant access.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub(super) const TYPES: [&str; 9] = [
    "text",
    "json",
    "csharp",
    "unity-scene",
    "prefab",
    "image",
    "audio",
    "model",
    "binary",
];
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Output {
    pub id: String,
    pub path: String,
    pub media: String,
    pub version: u32,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Input {
    pub producer: String,
    pub output: String,
    pub media: String,
    pub version: u32,
    /// A non-required input carries no dependency and no permission to import.
    pub optional: bool,
}
impl TaskContract {
    /// Paths are relative to the project root. Only supported media types are
    /// accepted at plan validation, then checked against actual Git blobs.
    pub fn typed_outputs(&self) -> Vec<(&str, &str)> {
        self.outputs
            .iter()
            .map(|o| (o.path.as_str(), o.media.as_str()))
            .collect()
    }
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}
impl FeatureBlueprint {
    pub(super) fn bind_inputs(&self, nodes: &mut [TaskNode]) -> Result<(), DagError> {
        let mut known = BTreeMap::new();
        let mut files = BTreeMap::new();
        for t in &self.tasks {
            let mut methods = BTreeSet::new();
            if t.contract.methods.len() > 32
                || t.contract.methods.iter().any(|m| {
                    !methods.insert(m)
                        || !t.role.may_call(m)
                        || !crate::capability_catalog::tools().any(|name| name == m)
                })
            {
                return Err(DagError::Asset(format!(
                    "{} uses an unknown, repeated or unauthorized required tool",
                    t.id
                )));
            }
            if t.contract.outputs.len() > 128 || t.contract.inputs.len() > 256 {
                return Err(DagError::Asset(format!(
                    "Split oversized file handoff on {}",
                    t.id
                )));
            }
            for v in &t.contract.outputs {
                if !valid_id(&v.id)
                    || v.version == 0
                    || !TYPES.contains(&v.media.as_str())
                    || !t.contract.required_files.contains(&v.path)
                    || !t.contract.allows(&v.path)
                    || t.contract.read_only
                {
                    return Err(DagError::Asset(format!("{} output {} must have a version, supported media type and a writable path in requiredFiles",t.id,v.id)));
                }
                if known.insert((&t.id, &v.id), v).is_some() {
                    return Err(DagError::Asset(format!(
                        "Duplicate producer output {}/{}",
                        t.id, v.id
                    )));
                }
                if let Some(prior) = files.insert(v.path.to_lowercase(), &t.id) {
                    return Err(DagError::Asset(format!(
                        "Both {prior} and {} own {}. Assign one final producer.",
                        t.id, v.path
                    )));
                }
            }
        }
        for (node, t) in nodes.iter_mut().zip(&self.tasks) {
            if !t.contract.methods.is_empty() {
                node.detail.push_str(&format!("\nRequired methods on this input, checked against real tool receipts: {}. Never repeat a paid operation to repair a missing receipt.",t.contract.methods.join(", ")));
            }
            let mut seen = BTreeSet::new();
            for input in &t.contract.inputs {
                let key = (&input.producer, &input.output);
                if !valid_id(&input.producer)
                    || !valid_id(&input.output)
                    || input.producer == t.id
                    || input.version == 0
                    || !TYPES.contains(&input.media.as_str())
                    || !seen.insert(key)
                {
                    return Err(DagError::Asset(format!(
                        "Invalid or duplicate file input on {}",
                        t.id
                    )));
                }
                let Some(output) = known.get(&key) else {
                    if input.optional {
                        continue;
                    }
                    return Err(DagError::Asset(format!(
                        "{} requires missing producer output {}/{} v{}",
                        t.id, input.producer, input.output, input.version
                    )));
                };
                if output.version != input.version || output.media != input.media {
                    return Err(DagError::Asset(format!(
                        "{} requires {} v{} from {}/{} but producer supplies {} v{}",
                        t.id,
                        input.media,
                        input.version,
                        input.producer,
                        input.output,
                        output.media,
                        output.version
                    )));
                }
                if !input.optional && !node.deps.contains(&input.producer) {
                    node.deps.push(input.producer.clone());
                }
                node.detail.push_str(&format!("\n{} file input {}/{} v{} ({}) at {}. Verify its receipt and exact revision before use.",if input.optional{"Optional, only if independently available"}else{"Required"},input.producer,input.output,input.version,input.media,output.path));
            }
            for v in &t.contract.outputs {
                node.detail.push_str(&format!("\nProduce {} v{} ({}) at {}. A description alone does not satisfy the required file.",v.id,v.version,v.media,v.path));
            }
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn plan() -> FeatureBlueprint {
        let mut b = quick_edit_blueprint("request");
        b.tasks[0].id = "layout".into();
        let mut sibling = b.tasks[0].clone();
        sibling.id = "sound".into();
        let mut child = sibling.clone();
        child.id = "dress".into();
        let path = "Assets/Warehouse.json".to_owned();
        b.tasks[0].contract.required_files.push(path.clone());
        b.tasks[0].contract.outputs.push(Output {
            id: "floor".into(),
            path,
            media: "json".into(),
            version: 2,
        });
        child.contract.inputs.push(Input {
            producer: "layout".into(),
            output: "floor".into(),
            media: "json".into(),
            version: 2,
            optional: false,
        });
        b.tasks.extend([sibling, child]);
        b
    }
    #[test]
    fn required_input_binds_only_its_producer_and_review() {
        let mut b = plan();
        b.tasks[0].contract.handoff_review = true;
        b.expand_reviews().unwrap();
        let g = b.to_dag().unwrap();
        assert!(g.get("sound").unwrap().deps.is_empty());
        for id in ["layout", "review-layout"] {
            assert!(g.get("dress").unwrap().deps.contains(&id.to_owned()));
        }
    }
    #[test]
    fn unbound_optional_input_remains_parallel_but_version_mismatch_is_explicit() {
        let mut b = plan();
        b.tasks[2].contract.inputs[0].version = 1;
        assert!(b
            .to_dag()
            .err()
            .unwrap()
            .to_string()
            .contains("producer supplies"));
        b.tasks[0].contract.outputs.clear();
        assert!(b
            .to_dag()
            .err()
            .unwrap()
            .to_string()
            .contains("missing producer"));
        b.tasks[2].contract.inputs[0].optional = true;
        assert!(b.to_dag().unwrap().get("dress").unwrap().deps.is_empty());
    }
    #[test]
    fn reject_shadow_producers_unknown_scope_and_cycles() {
        let mut b = plan();
        let orig = b.tasks[0].contract.clone();
        b.tasks[1].contract = orig.clone();
        assert!(b.to_dag().is_err());
        b.tasks[1].contract = Default::default();
        b.tasks[0].contract.required_files.clear();
        assert!(b.to_dag().is_err());
        b.tasks[0].contract = orig;
        b.tasks[0].deps.push("dress".into());
        assert!(matches!(b.to_dag(), Err(DagError::Cycle(_))));
    }
}
