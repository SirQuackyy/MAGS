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

pub(in crate::app) fn scene_path(path: &str) -> Option<String> {
    relative_asset(Path::new(path)).filter(|path| path.ends_with(".unity"))
}

fn clean_scene_snapshot(state: &Value) -> Option<String> {
    if state["dirty"].as_bool() != Some(false) || state["playing"].as_bool() != Some(false) {
        return None;
    }
    scene_path(state["activeScene"].as_str()?)
}

fn scene_pin(state: &Value, tree: &Value) -> Option<Value> {
    let scene = scene_path(state["activeScene"].as_str()?)?;
    if state["treeRevision"] != *tree || state["playing"] != false {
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

// A delayed click must still target what the user saw. Snapshot only
// in-memory identity during paint, then verify the file on click.
pub(super) struct PaintedPin {
    sender: Option<async_channel::WeakSender<(Operation, Instant)>>,
    epoch: Value,
    reference: Option<Value>,
}

impl PaintedPin {
    pub(super) fn capture(editor: &Editor, cmd: Command) -> Self {
        Self {
            sender: editor.link.as_ref().map(|l| l.send.downgrade()),
            epoch: editor.state["epoch"].clone(),
            reference: editor.shown_reference(cmd),
        }
    }

    pub(super) fn current(&self, editor: &Editor, cmd: Command) -> bool {
        self.sender
            .as_ref()
            .and_then(|s| s.upgrade())
            .is_some_and(|tx| {
                !tx.is_closed()
                    && editor
                        .link
                        .as_ref()
                        .is_some_and(|l| tx.same_channel(&l.send))
            })
            && self.epoch == editor.state["epoch"]
            && self.reference == editor.shown_reference(cmd)
    }
}

impl Editor {
    pub(super) fn shown_reference(&self, cmd: Command) -> Option<Value> {
        match cmd {
            Command::PinAsset => {
                let (path, guid) = self.project.shown_asset()?;
                Some(
                    json!({"asset":relative_asset(path)?,"guid":guid,"importRevision":self.state["assetRevision"].as_u64()?}),
                )
            }
            Command::PinScene => scene_pin(&self.state, &self.tree_revision),
            Command::PinDiagnostics => {
                let current = self.console_sample.as_ref()?;
                (self.state["epoch"] == current.epoch).then(|| current.summary.clone())
            }
            _ => None,
        }
    }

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
        if cmd == Command::PinAsset {
            self.project
                .draft_asset(&link.root, epoch, self.state["assetRevision"].as_u64()?)?;
        }
        self.shown_reference(cmd)
    }

    pub(super) fn observed_scene(&self) -> Option<String> {
        self.connected
            .then(|| self.state["activeScene"].as_str())
            .flatten()
            .and_then(scene_path)
    }

    pub(in crate::app) fn saved_scene_observation(&self, root: &Path) -> Option<String> {
        let epoch = self.state["epoch"].as_str()?;
        let link = self.link.as_ref()?;
        if !self.connected
            || !self.modern
            || epoch.is_empty()
            || link.root != root
            || !self.peer.as_ref().is_some_and(|peer| {
                peer.project == root && peer.epoch.as_deref() == Some(epoch)
            })
        {
            return None;
        }
        clean_scene_snapshot(&self.state)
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
    fn delayed_pin_rejects_a_replaced_channel_epoch_or_selected_object() {
        let make_link = || {
            let (send, receiver) = async_channel::bounded(1);
            (
                Connection {
                    root: PathBuf::from("offline"),
                    send,
                    updates: async_channel::bounded(1).1,
                    frames: async_channel::bounded(1).1,
                    game: async_channel::bounded(1).1,
                },
                receiver,
            )
        };
        let (first, _first_receiver) = make_link();
        let mut e = Editor {
            link: Some(first),
            tree_revision: json!(4),
            state: json!({"epoch":"initial","activeScene":"Assets/Pier.unity","treeRevision":4,
                "revision":7,"playing":false,"selection":{"scene":"Assets/Pier.unity","id":"GlobalObjectId_V1-1-12-1-0"}}),
            ..Default::default()
        };
        let ticket = PaintedPin::capture(&e, Command::PinScene);
        assert!(ticket.current(&e, Command::PinScene));
        e.state["selection"]["id"] = json!("GlobalObjectId_V1-1-12-2-0");
        assert!(!ticket.current(&e, Command::PinScene));
        e.state["selection"]["id"] = json!("GlobalObjectId_V1-1-12-1-0");
        e.state["epoch"] = json!("other");
        assert!(!ticket.current(&e, Command::PinScene));
        e.state["epoch"] = json!("initial");
        let (second, _second_receiver) = make_link();
        e.link = Some(second);
        assert!(!ticket.current(&e, Command::PinScene));
    }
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
    fn only_clean_saved_scenes_from_edit_mode_can_be_remembered() {
        let mut state = json!({"activeScene":"Assets/Pier.unity","dirty":false,"playing":false});
        assert_eq!(clean_scene_snapshot(&state).as_deref(), Some("Assets/Pier.unity"));
        state["dirty"] = json!(true);
        assert!(clean_scene_snapshot(&state).is_none());
        state["dirty"] = Value::Null;
        assert!(clean_scene_snapshot(&state).is_none());
        state["dirty"] = json!(false);
        state["playing"] = json!(true);
        assert!(clean_scene_snapshot(&state).is_none());
        state["playing"] = json!(false);
        state["activeScene"] = json!("Assets/Pier.prefab");
        assert!(clean_scene_snapshot(&state).is_none());
    }

    #[test]
    fn saved_scene_requires_the_currently_attached_project_and_epoch() {
        let root = PathBuf::from("Pier");
        let (send, _operations) = async_channel::bounded(1);
        let mut editor = Editor {
            connected: true,
            modern: true,
            link: Some(Connection {
                root: root.clone(),
                send,
                updates: async_channel::bounded(1).1,
                frames: async_channel::bounded(1).1,
                game: async_channel::bounded(1).1,
            }),
            peer: Some(Peer {
                project: root.clone(),
                version: "fixture".into(),
                pid: 1,
                epoch: Some("current".into()),
                screenshot: false,
                shader_preview: false,
                shader_scene_mesh: false,
            }),
            state: json!({"epoch":"current","activeScene":"Assets/Pier.unity","dirty":false,"playing":false}),
            ..Default::default()
        };
        assert_eq!(editor.saved_scene_observation(&root).as_deref(), Some("Assets/Pier.unity"));
        assert!(editor.saved_scene_observation(Path::new("Foundry")).is_none());
        editor.state["epoch"] = json!("old");
        assert!(editor.saved_scene_observation(&root).is_none());
        editor.state["epoch"] = json!("current");
        editor.connected = false;
        assert!(editor.saved_scene_observation(&root).is_none());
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
