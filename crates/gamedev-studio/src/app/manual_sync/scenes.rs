//! Read-only gate for one explicit desktop Sync once. A successful check
//! describes the loaded scenes at dispatch, not an adapter or device receipt.
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    io::ErrorKind,
    path::Path,
    time::{Duration, Instant},
};
use studio_core::{
    editor_session::EditorSession,
    unity::{Heartbeat, HEARTBEAT_FRESH_MS},
};

const MAX_ROOTS: usize = 2048;
const FRESH: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Block {
    Dirty,
    Unknown,
    Changed,
    Reconnect,
}

impl Block {
    pub(super) fn message(self) -> &'static str {
        match self {
            Self::Dirty => "Sync paused. Save or resolve unsaved changes in every loaded Unity scene.",
            Self::Unknown => "Sync paused. Unity could not verify every loaded scene. Check for untitled scenes or update AgentBridge.",
            Self::Changed => "Sync paused. The Unity session or scene set changed. Check again before syncing.",
            Self::Reconnect => "Sync paused. Unity appears open for this project. Reconnect or close the Editor first.",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Evidence {
    pub(super) checked: Instant,
    loaded: Option<(usize, u64)>,
}

impl Evidence {
    pub(super) fn label(self) -> String {
        match self.loaded {
            Some((n, revision)) => format!(
                "Unity before sync · {n} loaded scene{} clean · revision {revision}",
                if n == 1 { "" } else { "s" }
            ),
            None => "Before sync · no attached Unity Editor detected".into(),
        }
    }
}

fn scene_path(value: &Value) -> Result<&str, Block> {
    value
        .as_str()
        .filter(|s| {
            s.len() <= 1024
                && (s.starts_with("Assets/") || s.starts_with("Packages/"))
                && s.ends_with(".unity")
                && !s.chars().any(|c| c.is_control() || "\\:".contains(c))
                && s.split('/').all(|p| !matches!(p, "" | "." | ".."))
        })
        .ok_or(Block::Unknown)
}

#[derive(Clone, Eq, PartialEq)]
struct Stamp {
    epoch: String,
    set: String,
    active: String,
    revision: u64,
    selected: BTreeSet<String>,
}

impl Stamp {
    fn read(state: &Value) -> Result<Self, Block> {
        if state["dirty"] == true || state["selection"]["dirty"] == true {
            return Err(Block::Dirty);
        }
        if state["sceneDocuments"] != 1
            || state["playing"] != false
            || state["paused"] != false
            || state["dirty"] != false
        {
            return Err(Block::Unknown);
        }
        let key = |name: &str| {
            state[name]
                .as_str()
                .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                .map(str::to_owned)
                .ok_or(Block::Unknown)
        };
        let mut selected = BTreeSet::new();
        let group = &state["selectionGroup"];
        let members: &[Value] = if group.is_null() {
            &[]
        } else {
            group["members"]
                .as_array()
                .filter(|s| s.len() <= 16)
                .ok_or(Block::Unknown)?
        };
        for obj in members
            .iter()
            .chain(state.get("selection").filter(|s| !s.is_null()))
        {
            if obj["dirty"] == true {
                return Err(Block::Dirty);
            }
            if obj["dirty"] != false {
                return Err(Block::Unknown);
            }
            selected.insert(scene_path(&obj["scene"])?.to_owned());
        }
        Ok(Self {
            epoch: key("epoch")?,
            set: key("sceneSet")?,
            active: scene_path(&state["activeScene"])?.to_owned(),
            revision: state["revision"]
                .as_u64()
                .filter(|v| *v > 0)
                .ok_or(Block::Unknown)?,
            selected,
        })
    }

    fn matches(&self, status: &Value) -> Result<(), Block> {
        if &Self::read(status)? != self {
            return Err(Block::Changed);
        }
        Ok(())
    }

    fn inspect(&self, graph: &Value) -> Result<usize, Block> {
        let scenes = graph["scenes"]
            .as_array()
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .ok_or(Block::Unknown)?;
        if graph["source"] != "loadedScenes"
            || graph["truncated"] != false
            || graph
                .get("sceneCount")
                .is_some_and(|n| n.as_u64() != Some(scenes.len() as u64))
        {
            return Err(Block::Unknown);
        }
        let mut listed = BTreeSet::new();
        for scene in scenes {
            if scene["isDirty"] == true {
                return Err(Block::Dirty);
            }
            let path = scene_path(&scene["path"])?;
            if scene["isDirty"] != false
                || scene["isActive"] != (path == self.active)
                || !listed.insert(path)
            {
                return Err(Block::Unknown);
            }
        }
        // scene_graph enumerates loaded scenes independently of hierarchy depth.
        // Empty additive scenes are valid. Every root and selected object must
        // nevertheless belong to one of the returned scene entries.
        let roots = graph["roots"]
            .as_array()
            .filter(|v| v.len() < MAX_ROOTS)
            .ok_or(Block::Unknown)?;
        if !listed.contains(self.active.as_str())
            || self.selected.iter().any(|s| !listed.contains(s.as_str()))
            || roots
                .iter()
                .any(|r| !r["scene"].as_str().is_some_and(|s| listed.contains(s)))
        {
            return Err(Block::Unknown);
        }
        Ok(scenes.len())
    }

    async fn verify(&self, root: &Path) -> Result<Evidence, Block> {
        let editor = EditorSession::attach(root)
            .await
            .map_err(|_| Block::Unknown)?;
        if editor.epoch.as_ref() != Some(&self.epoch) {
            return Err(Block::Changed);
        }
        if !editor.supports("scene_graph") || !editor.supports("editor_objects") {
            return Err(Block::Unknown);
        }
        let status = || editor.request("editor_objects", json!({"action":"status"}));
        self.matches(&status().await.map_err(|_| Block::Unknown)?)?;
        let checked = Instant::now();
        // No scenePath, prefabPath, fields, component data or child traversal.
        let graph = editor.request("scene_graph", json!({
            "includeComponents":false, "includeFields":false, "maxDepth":0, "maxNodes":MAX_ROOTS
        })).await.map_err(|_| Block::Unknown)?;
        let count = self.inspect(&graph)?;
        self.matches(&status().await.map_err(|_| Block::Changed)?)?;
        if editor.validate().map_err(|_| Block::Changed)?.is_playing {
            return Err(Block::Changed);
        }
        Ok(Evidence {
            checked,
            loaded: Some((count, self.revision)),
        })
    }
}

// A disconnected UI is not by itself evidence that Unity is closed. Never
// probe a stale heartbeat with a command or launch a batch Editor for sync.
fn offline(root: &Path) -> Result<Evidence, Block> {
    let checked = Instant::now();
    let beat = root.join("Library/AgentBridge/heartbeat.json");
    match beat.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Ok(info) if info.is_file() && info.len() <= 16 * 1024 => {
            let data = std::fs::read(beat).map_err(|_| Block::Reconnect)?;
            let h: Heartbeat = serde_json::from_slice(&data).map_err(|_| Block::Reconnect)?;
            if studio_core::db::now_ms().saturating_sub(h.utc_ms) < HEARTBEAT_FRESH_MS {
                return Err(Block::Reconnect);
            }
        }
        _ => return Err(Block::Reconnect),
    }
    if !root
        .join("Temp/UnityLockfile")
        .symlink_metadata()
        .is_err_and(|e| e.kind() == ErrorKind::NotFound)
    {
        return Err(Block::Reconnect);
    }
    Ok(Evidence {
        checked,
        loaded: None,
    })
}

#[derive(Clone, Eq, PartialEq)]
pub(in crate::app::settings) struct Gate(Option<Result<Stamp, Block>>);

impl Gate {
    pub(in crate::app::settings) fn capture(attached: Option<&Value>) -> Self {
        Self(attached.map(Stamp::read))
    }

    pub(super) async fn verify(self, root: &Path) -> Result<Evidence, Block> {
        match self.0 {
            None => offline(root),
            Some(Err(issue)) => Err(issue),
            Some(Ok(stamp)) => stamp.verify(root).await,
        }
    }
}

pub(super) fn fresh(result: &mut Result<Evidence, Block>) -> bool {
    if result.as_ref().is_ok_and(|v| v.checked.elapsed() > FRESH) {
        *result = Err(Block::Changed);
    }
    result.is_ok()
}

#[cfg(test)]
#[path = "scenes/tests.rs"]
mod tests;
