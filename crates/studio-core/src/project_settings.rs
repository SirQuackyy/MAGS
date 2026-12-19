//! Per-project ship settings in `.gamedev-agent/project.toml` (next to `[capabilities]`):
//!
//! ```toml
//! [publish]
//! version = ""                 # empty = PlayerSettings bundleVersion
//! [publish.itch]
//! user = "you"                 # itch.io user/game → butler push <dir> you/my-game:<channel>
//! game = "my-game"
//! channels = { windows64 = "windows", macos = "mac", webgl = "html5" }
//! [publish.steam]
//! appid = 480
//! depots = { windows64 = 481 }  # build target → depot id
//! branch = "beta"              # set live after upload ("default" can only be set live on the partner site)
//!
//! [github]
//! repo = "owner/name"
//! sync_issues = false          # opt-in: import labelled issues, comment progress, close on merge
//! label = "studio"
//! # optional Projects v2 status updates (gh project item-edit)
//! # project = { owner = "owner", number = 1, project_id = "PVT_…", status_field_id = "PVTSSF_…",
//! #             status_options = { approved = "…", pr_opened = "…", merged = "…" } }
//!
//! [build.android]
//! app_bundle = false           # .aab instead of .apk
//! keystore = ""                # optional; passwords come from the secret store
//! key_alias = ""
//! ```
//!
//! **No secrets live here.** The itch.io API key (`BUTLER_API_KEY`), Steam user name
//! (`STEAM_USERNAME`) and Android keystore passwords are read from the OS secret store
//! (Credential Manager / Keychain); the Steam password and Steam Guard code are typed at
//! publish time and never stored.

use crate::build_targets::BuildTarget;
use crate::capabilities::ProjectCapabilities;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShipSettings {
    pub publish: PublishSettings,
    pub github: GithubSettings,
    pub build: BuildSettings,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PublishSettings {
    pub version: String,
    pub itch: ItchSettings,
    pub steam: SteamSettings,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ItchSettings {
    pub user: String,
    pub game: String,
    /// build target id → channel; missing targets use [`BuildTarget::default_itch_channel`].
    pub channels: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SteamSettings {
    pub appid: u32,
    /// build target id → depot id.
    pub depots: BTreeMap<String, u32>,
    pub branch: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GithubSettings {
    pub repo: String,
    pub sync_issues: bool,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<GithubProject>,
}

impl Default for GithubSettings {
    fn default() -> Self {
        Self { repo: String::new(), sync_issues: false, label: "studio".into(), project: None }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GithubProject {
    pub owner: String,
    pub number: u64,
    pub project_id: String,
    pub status_field_id: String,
    /// stage (`approved`, `pr_opened`, `merged`) → single-select option id.
    pub status_options: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BuildSettings {
    pub android: AndroidSettings,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AndroidSettings {
    pub app_bundle: bool,
    pub keystore: String,
    pub key_alias: String,
}

impl AndroidSettings {
    pub fn load(root: &Path) -> Result<Self> {
        Self::from_capabilities(&ProjectCapabilities::load(root)?)
    }

    fn from_capabilities(caps: &ProjectCapabilities) -> Result<Self> {
        caps.other
            .get("build")
            .cloned()
            .map(|value| value.try_into().context("reading saved build settings"))
            .transpose()
            .map(|build: Option<BuildSettings>| build.unwrap_or_default().android)
    }

    /// Save only Android's known fields, keeping unrelated settings and
    /// fields written by newer versions of the app.
    pub fn save_draft(&self, root: &Path, expected: &Self) -> Result<()> {
        let mut caps = ProjectCapabilities::load(root)?;
        if &Self::from_capabilities(&caps)? != expected {
            bail!("Android settings changed on disk. Reload the saved settings before editing.");
        }
        let build = caps.other.entry("build").or_insert_with(|| {
            toml::Value::Table(toml::Table::new())
        });
        let android = build.as_table_mut().context("build settings must be a table")?
            .entry("android").or_insert_with(|| toml::Value::Table(toml::Table::new()));
        let fields = android.as_table_mut().context("Android settings must be a table")?;
        let values = toml::Value::try_from(self)?;
        fields.extend(values.as_table().context("serializing Android settings")?.clone());
        caps.save(root)
    }
}

impl ItchSettings {
    pub fn channel(&self, t: BuildTarget) -> String {
        self.channels.get(t.id()).map(|c| c.trim().to_owned()).filter(|c| !c.is_empty()).unwrap_or_else(|| t.default_itch_channel().to_owned())
    }
    pub fn configured(&self) -> bool {
        !self.user.trim().is_empty() && !self.game.trim().is_empty()
    }
}

impl SteamSettings {
    pub fn depot(&self, t: BuildTarget) -> Option<u32> {
        self.depots.get(t.id()).copied().filter(|d| *d > 0)
    }
    pub fn configured(&self) -> bool {
        self.appid > 0 && !self.depots.is_empty()
    }
}

fn slug_ok(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

impl ShipSettings {
    pub fn load(root: &Path) -> Result<Self> {
        let caps = ProjectCapabilities::load(root)?;
        Self::from_table(&caps.other)
    }

    pub fn from_table(t: &toml::Table) -> Result<Self> {
        let mut sub = toml::Table::new();
        for k in ["publish", "github", "build"] {
            if let Some(v) = t.get(k) {
                sub.insert(k.into(), v.clone());
            }
        }
        toml::Value::Table(sub).try_into().context("parsing [publish]/[github]/[build] in .gamedev-agent/project.toml")
    }

    /// Write the sections into `project.toml`, keeping capabilities and any other tables.
    pub fn save(&self, root: &Path) -> Result<()> {
        self.save_sections(root, true)
    }

    /// Store publishing and issue settings without touching the build profile.
    pub fn save_without_build(&self, root: &Path) -> Result<()> {
        self.save_sections(root, false)
    }

    fn save_sections(&self, root: &Path, include_build: bool) -> Result<()> {
        self.validate()?;
        let mut caps = ProjectCapabilities::load(root)?;
        let toml::Value::Table(t) = toml::Value::try_from(self)? else { bail!("ship settings did not serialize to a table") };
        for (k, v) in t {
            if include_build || k != "build" {
                caps.other.insert(k, v);
            }
        }
        caps.save(root)
    }

    pub fn validate(&self) -> Result<()> {
        let it = &self.publish.itch;
        for (what, v) in [("itch user", &it.user), ("itch game", &it.game)] {
            if !v.is_empty() && !slug_ok(v) {
                bail!("{what} `{v}` may only contain letters, digits, '-', '_' and '.' (as in the itch.io URL)");
            }
        }
        for (t, c) in &it.channels {
            if BuildTarget::parse(t).is_none() {
                bail!("[publish.itch.channels]: unknown build target `{t}`");
            }
            if !c.is_empty() && !slug_ok(c) {
                bail!("itch channel `{c}` may only contain letters, digits, '-', '_' and '.'");
            }
        }
        for t in self.publish.steam.depots.keys() {
            if BuildTarget::parse(t).is_none() {
                bail!("[publish.steam.depots]: unknown build target `{t}`");
            }
        }
        let b = &self.publish.steam.branch;
        if !b.is_empty() && !slug_ok(b) {
            bail!("steam branch `{b}` may only contain letters, digits, '-', '_' and '.'");
        }
        let r = &self.github.repo;
        if !r.is_empty() && !r.split_once('/').is_some_and(|(o, n)| slug_ok(o) && slug_ok(n)) {
            bail!("github repo must look like owner/name (got `{r}`)");
        }
        if self.github.sync_issues && r.is_empty() {
            bail!("set [github] repo before enabling sync_issues");
        }
        if !self.github.label.is_empty() && self.github.label.contains(',') {
            bail!("github label must be a single label");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn android_draft_preserves_other_settings_and_refuses_stale_saved_fields() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let path = ProjectCapabilities::path(root);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "[publish.itch]\nuser = 'existing'\n[build]\nfuture_route = 'local'\n[build.android]\nfuture_flag = true\n").unwrap();
        let before = AndroidSettings::load(root).unwrap();
        let draft = AndroidSettings { app_bundle: true, ..before.clone() };
        draft.save_draft(root, &before).unwrap();
        assert_eq!(AndroidSettings::load(root).unwrap(), draft);
        let bytes = std::fs::read_to_string(&path).unwrap();
        let settings = bytes.parse::<toml::Table>().unwrap();
        assert_eq!(settings["publish"]["itch"]["user"].as_str(), Some("existing"));
        assert_eq!(settings["build"]["future_route"].as_str(), Some("local"));
        assert_eq!(settings["build"]["android"]["future_flag"].as_bool(), Some(true));
        assert!(before.save_draft(root, &before).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), bytes);

        let mut ship = ShipSettings::load(root).unwrap();
        ship.publish.itch.user = "edited".into();
        ship.build.android = before;
        ship.save_without_build(root).unwrap();
        let saved = ProjectCapabilities::load(root).unwrap();
        assert_eq!(saved.other["build"], settings["build"]);
        assert_eq!(saved.other["publish"]["itch"]["user"].as_str(), Some("edited"));
    }

    #[test]
    fn android_draft_can_be_saved_when_unrelated_publishing_fields_fail_to_decode() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let path = ProjectCapabilities::path(root);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "[publish.steam]\nappid = 'invalid'\n").unwrap();
        assert!(ShipSettings::load(root).is_err());
        let expected = AndroidSettings::load(root).unwrap();
        let draft = AndroidSettings { app_bundle: true, ..expected.clone() };
        draft.save_draft(root, &expected).unwrap();
        assert_eq!(AndroidSettings::load(root).unwrap(), draft);
        let caps = ProjectCapabilities::load(root).unwrap();
        assert_eq!(caps.other["publish"]["steam"]["appid"].as_str(), Some("invalid"));
    }

    #[test]
    fn roundtrip_keeps_capabilities_and_unknown_tables() {
        let t = tempfile::tempdir().unwrap();
        let p = ProjectCapabilities::path(t.path());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "[capabilities.unitask]\nenabled = true\n\n[custom]\nkeep = 1\n").unwrap();
        let mut s = ShipSettings::load(t.path()).unwrap();
        assert_eq!(s, ShipSettings::default());
        assert_eq!(s.github.label, "studio");
        s.publish.itch.user = "me".into();
        s.publish.itch.game = "my-game".into();
        s.publish.itch.channels.insert("webgl".into(), "web".into());
        s.publish.steam.appid = 480;
        s.publish.steam.depots.insert("windows64".into(), 481);
        s.github.repo = "o/r".into();
        s.github.sync_issues = true;
        s.build.android.app_bundle = true;
        s.save(t.path()).unwrap();

        let again = ShipSettings::load(t.path()).unwrap();
        assert_eq!(again, s);
        assert_eq!(again.publish.itch.channel(BuildTarget::Webgl), "web");
        assert_eq!(again.publish.itch.channel(BuildTarget::Macos), "mac");
        assert_eq!(again.publish.steam.depot(BuildTarget::Windows64), Some(481));
        assert_eq!(again.publish.steam.depot(BuildTarget::Macos), None);

        // capabilities still there, and saving capabilities keeps [publish]/[github]/[custom]
        let mut caps = ProjectCapabilities::load(t.path()).unwrap();
        assert!(caps.is_enabled("unitask"));
        assert_eq!(caps.other["custom"]["keep"].as_integer(), Some(1));
        caps.set_enabled("graphy", true);
        caps.save(t.path()).unwrap();
        assert_eq!(ShipSettings::load(t.path()).unwrap(), s);
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains("[publish.itch]") && text.contains("[github]") && text.contains("[custom]"), "{text}");
        assert!(ProjectCapabilities::load(t.path()).unwrap().is_enabled("graphy"));
    }

    #[test]
    fn validation() {
        let mut s = ShipSettings::default();
        s.publish.itch.user = "me/../x".into();
        assert!(s.validate().is_err());
        s.publish.itch.user = "me".into();
        s.github.sync_issues = true;
        assert!(s.validate().is_err(), "sync needs a repo");
        s.github.repo = "owner/name".into();
        s.validate().unwrap();
        s.github.repo = "nope".into();
        assert!(s.validate().is_err());
        s.github.repo = "o/r".into();
        s.publish.steam.depots.insert("ps5".into(), 1);
        assert!(s.validate().is_err());
    }
}
