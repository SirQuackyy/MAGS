//! Pure receipt checks. No file path from Unity is ever opened by this panel.
use super::*;
use anyhow::ensure;

const UNKNOWN: &str = "Bake output unconfirmed. Inspect the scene in Unity.";

fn hex(value: &Value, size: usize) -> bool {
    value
        .as_str()
        .is_some_and(|s| s.len() == size && s.as_bytes().iter().all(u8::is_ascii_hexdigit))
}

fn asset(path: &str) -> bool {
    path.starts_with("Assets/")
        && path.len() <= 800
        && !path.contains(['\\', ':'])
        && !path.chars().any(char::is_control)
        && path
            .split('/')
            .all(|p| !p.is_empty() && !p.starts_with('.') && !p.ends_with('.') && p.trim() == p)
}

#[derive(Debug)]
pub(super) struct Review {
    pub(super) raw: Value,
    pub(super) scene: String,
    pub(super) ticket: String,
    pub(super) blocker: String,
    pub(super) changed: u64,
    pub(super) meshes: u64,
    pub(super) copy: bool,
    pub(super) mode: BakeMode,
    pub(super) quality: BakeQuality,
}

impl Review {
    pub(super) fn parse(
        v: Value,
        epoch: &str,
        mode: BakeMode,
        quality: BakeQuality,
    ) -> Result<Self> {
        let scene = v["scene"].as_str().context(UNKNOWN)?;
        let parent = scene.rsplit_once('/').context(UNKNOWN)?.0;
        let ticket = v["ticket"].as_str().context(UNKNOWN)?;
        let blocker = v["blocker"].as_str().context(UNKNOWN)?;
        let meshes = v["giStatic"].as_u64().context(UNKNOWN)?;
        let changed = v["lightsChanged"].as_u64().context(UNKNOWN)?;
        let copy = v["copiesSettings"].as_bool().context(UNKNOWN)?;
        ensure!(
            mode != BakeMode::Realtime
                && hex(&v["epoch"], 32)
                && v["epoch"] == epoch
                && v["plan"] == lighting::bake_settings(mode, quality)
                && asset(scene)
                && v["output"].as_str() == scene.strip_suffix(".unity")
                && scene.ends_with(".unity")
                && v["settings"] == format!("{parent}/MAGS-{ticket}.lighting")
                && ["scope", "guid", "ticket", "dependency"]
                    .iter()
                    .all(|k| hex(&v[*k], 32))
                && hex(&v["file"], 64)
                && blocker.len() <= 256
                && !blocker.chars().any(char::is_control)
                && (meshes > 0 || !blocker.is_empty())
                && meshes <= 1_000_000
                && changed <= 1_000_000,
            "Bake review does not match the requested scene or settings."
        );
        Ok(Self {
            scene: scene.into(),
            ticket: ticket.into(),
            blocker: blocker.into(),
            changed,
            meshes,
            copy,
            mode,
            quality,
            raw: v,
        })
    }

    pub(super) fn impact(&self) -> String {
        let meshes = if self.meshes == 1 { "mesh" } else { "meshes" };
        let changes = if self.changed == 1 {
            "change"
        } else {
            "changes"
        };
        format!(
            "{} · {} GI {meshes} · {} light mode {changes}",
            self.scene, self.meshes, self.changed
        )
    }

    pub(super) fn ready(&self, mode: BakeMode, quality: BakeQuality, ticket: &str) -> bool {
        self.blocker.is_empty()
            && self.mode == mode
            && self.quality == quality
            && self.ticket == ticket
    }

    pub(super) fn progress(&self, status: &Value) -> Option<f32> {
        let p = status["progress"].as_f64()?;
        (status["running"] == true
            && status["ticket"] == self.ticket
            && status["epoch"] == self.raw["epoch"]
            && (0.0..=1.0).contains(&p))
        .then_some(p as f32)
    }

    pub(super) fn outcome(&self, value: Value) -> Result<String> {
        let seconds = value["seconds"].as_f64().context(UNKNOWN)?;
        let maps = value["lightmaps"].as_u64().context(UNKNOWN)?;
        let dirty = value["dirty"].as_bool().context(UNKNOWN)?;
        let path = value["data"].as_str().context(UNKNOWN)?;
        let output = self.raw["output"].as_str().context(UNKNOWN)?;
        ensure!(
            self.blocker.is_empty()
                && value["review"] == self.raw
                && value["completed"] == true
                && value["setupSaved"] == true
                && (1..=65536).contains(&maps)
                && (0.0..=3600.).contains(&seconds)
                && asset(path)
                && path.ends_with(".asset")
                && path.starts_with(&format!("{output}/")),
            UNKNOWN
        );
        let tail = if dirty {
            "Review unsaved results in Unity."
        } else {
            "Scene clean at completion."
        };
        let unit = if maps == 1 { "lightmap" } else { "lightmaps" };
        Ok(format!(
            "{} · {maps} {unit} in {seconds:.1} s · {tail}",
            self.scene
        ))
    }
}
