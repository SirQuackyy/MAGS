//! Read one controller through the same attached, epoch-bound Editor session as
//! Scene. This operation never launches Unity, edits the graph or builds a shot.
use super::{valid_token, Studio};
use crate::editor_session::EditorSession;
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnimatorInspection {
    pub epoch: String,
    pub target: String,
    pub scene_path: String,
    pub controller: String,
    /// Session-bound. Never persist these keys in a cue or a build plan.
    #[serde(default)]
    pub actor_key: String,
    /// Ordered runtime controller through any overrides to the inspected base.
    #[serde(default)]
    pub controller_chain: Vec<String>,
    pub triggers: Vec<AnimatorTriggerOption>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AnimatorTriggerOption {
    pub name: String,
    pub transitions: Vec<String>,
    /// Aligned with the route labels. An older peer supplies names only.
    #[serde(default, rename = "transitionRules")]
    pub transition_rules: Option<Vec<String>>,
}

fn label(value: &str, max: usize) -> bool {
    value.len() <= max && !value.trim().is_empty() && !value.chars().any(char::is_control)
}

fn segments(value: &str, max: usize) -> bool {
    label(value, max)
        && !value.contains('\\')
        && value
            .split('/')
            .all(|s| !matches!(s, "" | "." | "..") && s.trim() == s)
}

fn scene_path(value: &str) -> bool {
    value.is_empty()
        || (segments(value, 512)
            && value.starts_with("Assets/")
            && value.ends_with(".unity")
            && !value.contains([':', '#']))
}

fn arguments(target: &str, scene: Option<&str>) -> Result<Value> {
    ensure!(
        segments(target, 256),
        "Enter an exact hierarchy path such as Actors/Gate."
    );
    let mut args = json!({"target":target});
    if let Some(path) = scene.filter(|p| !p.is_empty()) {
        ensure!(scene_path(path), "Use a saved Unity scene under Assets.");
        args["scenePath"] = json!(path);
    }
    Ok(args)
}

impl AnimatorInspection {
    pub fn has_identity(&self) -> bool {
        let token = |v: &str| {
            v.len() == 64
                && v.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        let mut seen = BTreeSet::new();
        token(&self.actor_key)
            && (1..=9).contains(&self.controller_chain.len())
            && self
                .controller_chain
                .iter()
                .all(|key| token(key) && key != &self.actor_key && seen.insert(key))
    }

    fn checked(self, epoch: &str, target: &str, scene: Option<&str>) -> Result<Self> {
        ensure!(
            !epoch.is_empty()
                && self.epoch == epoch
                && self.target == target
                && scene_path(&self.scene_path)
                && scene
                    .filter(|s| !s.is_empty())
                    .is_none_or(|s| self.scene_path == s),
            "Unity's scene, target or session changed. Check the controller again."
        );
        ensure!(
            self.has_identity(),
            "Update AgentBridge to verify this Animator and controller, or enter the Trigger manually."
        );
        ensure!(
            label(&self.controller, 128)
                && !self.controller.contains(['/', '\\'])
                && self.triggers.len() <= 64,
            "Invalid Animator controller response."
        );
        let mut names = BTreeSet::new();
        let mut total = 0;
        for option in &self.triggers {
            total += option.transitions.len();
            ensure!(
                valid_token(&option.name)
                    && names.insert(&option.name)
                    && option.transitions.len() <= 8
                    && total <= 128
                    && option.transitions.iter().all(|s| label(s, 192))
                    && option.transition_rules.as_ref().is_none_or(|rules| {
                        rules.len() == option.transitions.len()
                            && rules
                                .iter()
                                .all(|s| label(s, 320) && !s.contains(['/', '\\']))
                    }),
                "Invalid or ambiguous Animator parameter response."
            );
        }
        Ok(self)
    }
}

async fn inspect(project: &Path, target: &str, scene: Option<&str>) -> Result<AnimatorInspection> {
    let args = arguments(target, scene)?;
    let editor = EditorSession::attach(project)
        .await
        .context("Check in Unity needs the project's attached Editor.")?;
    ensure!(editor.supports("cutscene_animator"), "This Unity bridge cannot inspect Animator triggers. Enter a parameter manually or update AgentBridge.");
    let epoch = editor
        .epoch
        .as_deref()
        .filter(|s| !s.is_empty())
        .context("Reconnect to Unity to inspect the Animator.")?;
    ensure!(
        !editor.validate()?.is_playing,
        "Stop Play Mode before checking Animator triggers."
    );
    let result = editor.request("cutscene_animator", args).await?;
    ensure!(
        !editor.validate()?.is_playing,
        "Play Mode changed. Check the controller again."
    );
    let snapshot: AnimatorInspection = serde_json::from_value(result)
        .context("Unity returned an incomplete controller response.")?;
    snapshot.checked(epoch, target, scene)
}

impl Studio {
    pub async fn cutscene_animator(
        &self,
        target: &str,
        scene_path: Option<&str>,
    ) -> Result<AnimatorInspection> {
        inspect(&self.paths.root, target, scene_path).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCENE: &str = "Assets/Stages/Pier.unity";
    const TARGET: &str = "Props/Pier Lamp";

    fn response() -> Value {
        json!({"controller":"Lantern", "scenePath":SCENE, "target":TARGET, "epoch":"a",
               "actorKey":"1".repeat(64), "controllerChain":["2".repeat(64)],
               "triggers":[{"name":"Dim","transitions":["Idle → Dimmed"]},{"name":"Rise","transitions":[]}],
               "truncated":false})
    }

    #[test]
    fn rejects_unsafe_requests_before_connecting() {
        assert_eq!(arguments(TARGET, None).unwrap(), json!({"target":TARGET}));
        assert_eq!(arguments(TARGET, Some(SCENE)).unwrap()["scenePath"], SCENE);
        for target in [
            "",
            "/Root",
            "Root/ Child",
            "Root/..",
            "Root//Child",
            "Root/.",
            "Root\\Target",
            "Root\nTarget",
        ] {
            assert!(arguments(target, None).is_err());
        }
        for path in [
            "Assets/../Target.unity",
            "Assets/./A.unity",
            "A.unity",
            "Assets/T.unity#A",
            "Assets//A.unity",
            "Assets/C.controller",
        ] {
            assert!(arguments(TARGET, Some(path)).is_err());
        }
    }

    #[test]
    fn rejects_wrong_identity_and_unsafe_or_ambiguous_controller_responses() {
        let check = |v| {
            serde_json::from_value::<AnimatorInspection>(v)
                .unwrap()
                .checked("a", TARGET, Some(SCENE))
        };
        let good = check(response()).unwrap();
        assert_eq!(good.triggers[0].transitions, ["Idle → Dimmed"]);
        for (field, incorrect) in [
            ("/actorKey", json!("x".repeat(64))),
            ("/actorKey", json!("A".repeat(64))),
            ("/actorKey", json!("a".repeat(63))),
            ("/controllerChain", json!([])),
            ("/controllerChain", json!(["1".repeat(64)])),
            ("/controllerChain", json!(["2".repeat(64), "2".repeat(64)])),
            ("/controllerChain", json!(["2".repeat(64), "C".repeat(64)])),
            ("/controllerChain", json!(["2".repeat(64), "private path"])),
            ("/controller", json!("/local/secret")),
            ("/controller", json!("X".repeat(129))),
            ("/target", json!("Props/Other Lamp")),
            ("/scenePath", json!("Assets/Elsewhere.unity")),
            ("/epoch", json!("b")),
            ("/triggers/0/name", json!("bad name")),
            ("/triggers/1/name", json!("Dim")),
            ("/triggers/0/transitions", json!(vec!["x"; 9])),
            ("/triggers/0/transitions/0", json!("X".repeat(193))),
            ("/triggers/0/transitions/0", json!("A\nB")),
        ] {
            let mut row = response();
            *row.pointer_mut(field).unwrap() = incorrect;
            assert!(check(row).is_err(), "{field}");
        }
    }

    #[test]
    fn transition_rules_require_one_bounded_label_per_route_but_older_names_only_peers_work() {
        let check = |v| {
            serde_json::from_value::<AnimatorInspection>(v)
                .unwrap()
                .checked("a", TARGET, Some(SCENE))
        };
        assert!(check(response()).unwrap().triggers[0]
            .transition_rules
            .is_none());
        let mut row = response();
        row["triggers"][0]["transitionRules"] =
            json!(["Exit at 0.75 cycles · Blend 0.2 s · Also requires Speed > 2"]);
        assert!(check(row.clone()).is_ok());
        for bad in [
            json!([]),
            json!(["one", "too many"]),
            json!([""]),
            json!(["A\nB"]),
            json!(["/home/actor"]),
            json!(["a".repeat(321)]),
        ] {
            row["triggers"][0]["transitionRules"] = bad;
            assert!(check(row.clone()).is_err());
        }
    }

    #[test]
    fn older_packages_require_manual_entry_and_override_chain_is_bounded() {
        let check = |v| {
            serde_json::from_value::<AnimatorInspection>(v)
                .unwrap()
                .checked("a", TARGET, Some(SCENE))
        };
        for omitted in ["actorKey", "controllerChain"] {
            let mut legacy = response();
            legacy.as_object_mut().unwrap().remove(omitted);
            let message = check(legacy).unwrap_err().to_string();
            assert!(message.contains("Update AgentBridge") && message.contains("manually"));
        }
        let mut row = response();
        let tokens = (0..10).map(|i| format!("{i:064x}")).collect::<Vec<_>>();
        row["controllerChain"] = json!(&tokens[..9]);
        assert_eq!(check(row.clone()).unwrap().controller_chain.len(), 9);
        row["controllerChain"] = json!(tokens);
        assert!(check(row).is_err());
    }

    #[tokio::test]
    async fn offline_inspection_creates_no_mailbox_or_batch_job() {
        let project = tempfile::tempdir().unwrap();
        assert!(inspect(project.path(), TARGET, None).await.is_err());
        assert_eq!(std::fs::read_dir(project.path()).unwrap().count(), 0);
    }
}
