//! Unity owns the center, basis and opaque projection stamp. A mode request
//! has no speculative UI state and does not edit or dirty the selected object.
use super::*;

impl Editor {
    fn checked_modes(&self) -> Option<&Value> {
        let modes = self.state.get("handleModes")?;
        let id = self.state["selection"]["id"].as_str()?;
        (self.modern
            && modes["version"] == 1
            && !id.is_empty()
            && modes["target"] == id
            && modes["revision"] == self.state["revision"].as_u64()?
            && modes["projection"].as_u64()? > 0
            && modes["center"].is_boolean()
            && modes["global"].is_boolean()
            && modes["blocked"].is_string()
            && modes["centerIssue"].is_string()
            && modes["rotationIssue"].is_string()
            && !(modes["center"] == true && modes["centerIssue"] != ""))
            .then_some(modes)
    }

    pub(in crate::app::editor) fn handle_projection(&self) -> Option<u64> {
        if self.state.get("handleModes").is_none() {
            return self.state["revision"].as_u64();
        }
        let modes = self.checked_modes()?;
        (modes["blocked"] == "")
            .then(|| modes["projection"].as_u64())
            .flatten()
    }

    pub(in crate::app::editor) fn handle_active(&self, cmd: Command) -> bool {
        self.checked_modes().is_some_and(|modes| match cmd {
            Command::HandleCenter => modes["center"] == true,
            Command::HandleGlobal => self.tool != 3 && modes["global"] == true,
            _ => false,
        })
    }

    pub(in crate::app::editor) fn rotation_needs_local(&self) -> bool {
        self.tool == 2
            && self
                .checked_modes()
                .is_some_and(|modes| modes["global"] == true && modes["rotationIssue"] != "")
    }

    pub(in crate::app::editor) fn handle_issue(&self, cmd: Command) -> Option<&'static str> {
        if !(1..=3).contains(&self.tool) {
            return Some("Choose Move, Rotate or Scale in Scene.");
        }
        if self.state.get("handleModes").is_none() {
            return Some("Handle modes need a compatible Unity bridge and live Scene preview.");
        }
        if !self.state["selection"]["id"].is_string() {
            return Some("Select a scene object first.");
        }
        let Some(modes) = self.checked_modes() else {
            return Some("Wait for Unity to confirm the selected object and handle modes.");
        };
        if self.busy
            || self.camera_drag.is_some()
            || !self
                .picture
                .as_ref()
                .is_some_and(|p| self.navigable(p.stream))
        {
            return Some("Wait for a live Scene image and finish any active gesture.");
        }
        match modes["blocked"].as_str() {
            Some("") => {}
            Some("readonly") => return Some("This object is read-only or open in Prefab Mode."),
            Some("singular") => {
                return Some("Check for a zero or invalid scale on the object or its parents.")
            }
            _ => return Some("Select an editable scene object first."),
        }
        match cmd {
            Command::HandleCenter => match modes["centerIssue"].as_str() {
                Some("") => None,
                Some("bounds") => Some("Center needs a visible mesh. This object can use Pivot."),
                Some("complex") => {
                    Some("Center supports up to 128 renderers. Select a smaller group.")
                }
                Some("dynamic") => {
                    Some("Center needs static mesh geometry without LOD or batching.")
                }
                _ => Some("Unity could not determine a stable center. Use Pivot."),
            },
            Command::HandleGlobal if self.tool == 3 => Some("Scale always uses local axes."),
            Command::HandleGlobal
                if self.tool == 2 && modes["global"] == false && modes["rotationIssue"] != "" =>
            {
                Some("Uneven or mirrored parent scale can cause shear. Rotate in Local mode.")
            }
            Command::HandleGlobal => None,
            _ => Some("Choose a handle mode."),
        }
    }

    pub(in crate::app::editor) fn toggle_handle(&mut self, cmd: Command) {
        if let Some(issue) = self.handle_issue(cmd) {
            self.message = issue.into();
            return;
        }
        let Some(frame) = &self.picture else { return };
        self.object(
            "handleMode",
            json!({
                "mode": if cmd == Command::HandleCenter { "center" } else { "global" },
                "enabled": !self.handle_active(cmd),
                "tool": self.tool,
                "projection": self.state["handleModes"]["projection"],
                "stream": frame.stream,
            }),
        );
    }
}
