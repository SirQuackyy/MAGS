//! Studio ↔ Unity for adaptive music: `music_build` (TOML → MusicSet/MusicCue assets) and
//! `music_live` (drive / watch the MusicDirector in Play Mode). File work (analysis, generation,
//! mastering) lives in studio-media and the app/MCP glue.

use super::{build_request, errors, load, validate, MusicProject};
use crate::engine::Studio;
use crate::unity::{CallOptions, UnityBridge};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

fn opts(secs: u64) -> CallOptions {
    CallOptions { timeout: Duration::from_secs(secs), role: "studio".into(), allow_batch: false }
}

/// What `music_live status` reports while playing.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LiveStatus {
    pub playing: bool,
    /// A MusicDirector exists in the playing scene.
    pub director: bool,
    pub set: String,
    pub state: String,
    pub cue: String,
    pub pending_state: String,
    pub switch_in: f64,
    pub intensity: f32,
    pub target_intensity: f32,
    pub bar: i32,
    pub beat: i32,
    pub bpm: f32,
    pub layers: Vec<LiveLayer>,
    pub hint: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LiveLayer {
    pub id: String,
    pub volume: f32,
}

/// Validate, then the bridge request — errors block the build with their messages.
pub fn checked_build_request(root: &std::path::Path, p: &MusicProject, force: bool) -> Result<Value> {
    let issues = validate(p, Some(root));
    if errors(&issues) > 0 {
        let list: Vec<String> = issues.iter().filter(|i| i.level == super::Level::Error).take(6).map(|i| format!("• {} — {}", i.message, i.hint)).collect();
        bail!("fix these before building:\n{}", list.join("\n"));
    }
    Ok(build_request(p, force))
}

impl Studio {
    fn music_bridge(&self) -> Result<UnityBridge> {
        let cfg = self.config();
        let mut b = UnityBridge::new(&self.paths.root, cfg.unity.editor_path.clone());
        b.eval_cli = cfg.unity.eval_cli.clone();
        if !b.is_online() {
            bail!("open the project in Unity first — building and live control talk to the running Editor");
        }
        Ok(b)
    }

    /// Create/update the MusicSet + MusicCue assets. `force` overwrites assets edited by hand.
    pub async fn music_build(&self, name: &str, force: bool) -> Result<Value> {
        let p = load(&self.paths.root, name)?;
        let req = checked_build_request(&self.paths.root, &p, force)?;
        let r = self.music_bridge()?.call("music_build", req, &opts(180)).await?.into_result()?;
        let n = r["updated"].as_array().map(Vec::len).unwrap_or(0) + r["created"].as_array().map(Vec::len).unwrap_or(0);
        self.log(crate::events::Level::Info, "music", format!("built {name}: {n} asset(s) in {}", p.audio_dir()));
        Ok(r)
    }

    /// `status` / `set_state {state}` / `set_intensity {value, smoothing?}` / `set_parameter {id, value}` / `stinger {id}`.
    pub async fn music_live(&self, action: &str, args: Value) -> Result<LiveStatus> {
        let mut a = args;
        if !a.is_object() {
            a = json!({});
        }
        a["action"] = json!(action);
        let v = self.music_bridge()?.call("music_live", a, &opts(10)).await?.into_result()?;
        serde_json::from_value(v).context("unexpected music_live result")
    }
}

#[cfg(test)]
mod tests {
    use super::super::{template, Template};
    use super::*;

    #[test]
    fn build_is_blocked_by_errors_with_readable_messages() {
        let t = tempfile::tempdir().unwrap();
        let mut p = template(Template::Ambient, "Calm");
        p.cues[0].bpm = 0.0;
        let e = checked_build_request(t.path(), &p, false).unwrap_err().to_string();
        assert!(e.contains("tempo of 0 BPM") && e.contains("Analyze"), "{e}");
        p.cues[0].bpm = 72.0;
        // layers without files are warnings → still builds (clips stay empty)
        let r = checked_build_request(t.path(), &p, true).unwrap();
        assert_eq!(r["force"], true);
    }

    #[test]
    fn live_status_parses_partial_results() {
        let s: LiveStatus = serde_json::from_value(json!({"playing": true, "director": true, "state": "combat", "intensity": 0.5, "layers": [{"id": "drums", "volume": 0.8}]})).unwrap();
        assert_eq!(s.state, "combat");
        assert_eq!(s.layers[0].volume, 0.8);
        let off: LiveStatus = serde_json::from_value(json!({"playing": false})).unwrap();
        assert!(!off.director);
    }
}
