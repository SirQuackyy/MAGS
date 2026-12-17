//! Pins are visible, editable references in the existing draft. They never
//! dispatch a task or carry console text, private paths, or session tokens.
use super::*;
use sha2::{Digest, Sha256};
use std::path::{Component, Path};

fn relative_asset(path: &Path) -> Option<String> {
    let raw = path.to_str()?;
    if !path.starts_with("Assets")
        || path.components().count() < 2
        || raw.len() > 400
        || raw.chars().any(|c| {
            c.is_control() || matches!(c, ':'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
        || path
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return None;
    }
    let clean = raw.replace(std::path::MAIN_SEPARATOR, "/");
    if clean.contains('\\') || clean.split('/').any(|x| matches!(x, "" | "." | "..")) {
        return None;
    }
    Some(clean)
}

fn scene_pin(state: &Value, tree: &Value) -> Option<Value> {
    let scene = relative_asset(Path::new(state["activeScene"].as_str()?))?;
    if !scene.ends_with(".unity") || state["treeRevision"] != *tree || state["playing"] != false {
        return None;
    }
    let mut pin =
        json!({"scene":scene,"revision":state["revision"].as_u64()?,"tree":tree.as_u64()?});
    let selection = &state["selection"];
    // Never imply that an object in a different additive scene belongs here.
    if selection["scene"].as_str() == Some(scene.as_str()) && !state["selectionGroup"].is_object() {
        if let Some(id) = selection["id"].as_str().filter(|v| {
            v.starts_with("GlobalObjectId_V1-")
                && v.len() < 150
                && v.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        }) {
            pin["object"] = json!(id);
        }
    }
    Some(pin)
}

#[derive(Clone)]
pub(super) struct Diagnostics {
    epoch: String,
    summary: Value,
}

impl Diagnostics {
    pub(super) fn snapshot(epoch: &Value, lines: &[String]) -> Option<Self> {
        let epoch = epoch.as_str()?.to_owned();
        if epoch.is_empty() || lines.is_empty() {
            return None;
        }
        let mut sha = Sha256::new();
        let (mut warnings, mut errors) = (0, 0);
        for line in lines {
            sha.update((line.len() as u64).to_le_bytes());
            sha.update(line.as_bytes());
            match line
                .split_ascii_whitespace()
                .next()?
                .to_ascii_lowercase()
                .as_str()
            {
                "error" | "assert" | "exception" => errors += 1,
                "warning" | "warn" => warnings += 1,
                _ => {}
            }
        }
        let revision: String = sha
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Some(Self {
            epoch,
            summary: json!({"consoleSample":lines.len(),"errors":errors,"warnings":warnings,"revision":revision}),
        })
    }
}

impl Editor {
    fn pin_reference(&self, cmd: Command) -> Option<Value> {
        let link = self.link.as_ref()?;
        let epoch = self.state["epoch"].as_str()?;
        if !self.connected
            || !self.modern
            || epoch.is_empty()
            || self.busy
            || self.drag.is_some()
            || !self
                .peer
                .as_ref()
                .is_some_and(|p| p.epoch.as_deref() == Some(epoch) && p.project == link.root)
        {
            return None;
        }
        match cmd {
            Command::PinScene => scene_pin(&self.state, &self.tree_revision),
            Command::PinAsset => {
                let rev = self.state["assetRevision"].as_u64()?;
                let (path, guid) = self.project.draft_asset(&link.root, epoch, rev)?;
                Some(json!({"asset":relative_asset(path)?,"guid":guid,"importRevision":rev}))
            }
            Command::PinDiagnostics => {
                let current = self.console_sample.as_ref()?;
                (current.epoch == epoch).then(|| current.summary.clone())
            }
            _ => None,
        }
    }

    pub(super) fn observed_scene(&self) -> Option<String> {
        self.connected
            .then(|| self.state["activeScene"].as_str())
            .flatten()
            .and_then(|path| relative_asset(Path::new(path)))
            .filter(|path| path.ends_with(".unity"))
    }
}

impl StudioApp {
    pub(super) fn add_draft_pin(&mut self, cmd: Command, cx: &mut Context<Self>) {
        let owner = self.backend.studio();
        let allowed = self.editor_visible()
            && self.editor_unobstructed()
            && match &owner {
                Some(s) => {
                    self.workspace_ui.owns_draft(s)
                        && self
                            .editor
                            .link
                            .as_ref()
                            .is_some_and(|link| link.root == s.paths.root)
                }
                None => self.editor.lab.is_some(),
            };
        let reference = allowed.then(|| self.editor.pin_reference(cmd)).flatten();
        self.editor.message = if let Some(value) = reference {
            let line = format!("MAGS snapshot · {value}");
            self.prompt
                .update(cx, |field, cx| {
                    let added = field.insert_snapshot(&line);
                    if added {
                        cx.notify();
                    }
                    if added {
                        "Reference added to draft · Review before sending"
                    } else {
                        "Start a request first, finish typing or check for an existing pin"
                    }
                })
                .into()
        } else {
            match cmd {
                Command::PinAsset => {
                    "Preview one imported asset and wait for Unity to finish refreshing"
                }
                Command::PinDiagnostics => {
                    "Open Console and refresh a nonempty report from the attached Editor"
                }
                _ => "Connect Unity and select a saved scene in Edit Mode before pinning",
            }
            .into()
        };
        cx.notify();
    }

    pub(in crate::app) fn project_scene_label(&self) -> Option<String> {
        let owner = self.backend.studio()?;
        (self.workspace_ui.owns_draft(&owner)
            && self
                .editor
                .link
                .as_ref()
                .is_some_and(|l| l.root == owner.paths.root))
        .then(|| self.editor.observed_scene())
        .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_local_project_paths_can_be_references() {
        for name in [
            "Assets",
            "Packages/p",
            "/Assets/Foo",
            "Assets/../key",
            "Assets/./file",
            "Assets//foo",
            "Assets/C:/secret",
            "Assets/f\nx",
            "Assets/a\u{202e}txt",
        ] {
            assert!(relative_asset(Path::new(name)).is_none(), "{name}");
        }
        assert_eq!(
            relative_asset(Path::new("Assets/Props/Pier bell.fbx")).unwrap(),
            "Assets/Props/Pier bell.fbx"
        );
    }
    #[test]
    fn a_scene_reference_belongs_to_one_observed_revision() {
        let mut state = json!({"treeRevision":11,"revision":37,"playing":false,"activeScene":"Assets/Pier.unity","selection":{"id":"GlobalObjectId_V1-1-12-1-0","scene":"Assets/Pier.unity"}});
        assert!(scene_pin(&state, &json!(10)).is_none());
        assert_eq!(
            scene_pin(&state, &json!(11)).unwrap()["object"],
            state["selection"]["id"]
        );
        state["selection"]["scene"] = json!("Assets/Other.unity");
        let record = scene_pin(&state, &json!(11)).unwrap();
        assert!(record.get("object").is_none());
        assert_eq!(record["revision"], 37);
        state["activeScene"] = json!("");
        assert!(scene_pin(&state, &json!(11)).is_none());
    }
    #[test]
    fn console_pin_only_exposes_counts_and_revision() {
        let lines = [
            "Error   private message".into(),
            "warning   secret path".into(),
            "log   normal".into(),
        ];
        let d = Diagnostics::snapshot(&json!("hidden"), &lines).unwrap();
        assert_eq!(d.summary["errors"], 1);
        assert_eq!(d.summary["revision"].as_str().unwrap().len(), 64);
        assert_eq!(d.summary["warnings"], 1);
        let text = d.summary.to_string();
        for s in ["private", "secret", "hidden", "normal"] {
            assert!(!text.contains(s))
        }
        assert_ne!(
            Diagnostics::snapshot(&json!("hidden"), &lines[1..])
                .unwrap()
                .summary["revision"],
            d.summary["revision"]
        );
        assert!(Diagnostics::snapshot(&json!("hidden"), &[]).is_none());
    }
}
