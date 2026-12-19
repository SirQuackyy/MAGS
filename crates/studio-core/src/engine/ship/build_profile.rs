//! Read-only build facts shared by the profile review and player dispatch.
//! Never open a keystore, request a password or contact a runner here.
use crate::{
    build_targets::BuildTarget,
    project_settings::AndroidSettings,
    remote::{RemoteOs, RunnersConfig},
};
use sha2::{Digest, Sha256};
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Android {
    pub bundle: bool,
    pub keystore: bool,
    pub alias: bool,
    fields: [u8; 32],
}

impl Android {
    pub fn preview(bundle: bool, keystore: &str, alias: &str) -> Self {
        let (key, alias) = (keystore.trim(), alias.trim());
        let mut digest = Sha256::new();
        for part in [key, alias] {
            digest.update((part.len() as u64).to_le_bytes());
            digest.update(part.as_bytes());
        }
        Self {
            bundle,
            keystore: !key.is_empty(),
            alias: !alias.is_empty(),
            fields: digest.finalize().into(),
        }
    }

    pub fn blocker(self, remote: bool) -> Option<&'static str> {
        if self.keystore && remote {
            Some("Signed Android builds require local Unity. Check Settings → Runners.")
        } else if self.keystore && !self.alias {
            Some("Add a key alias and save the Android settings before building.")
        } else {
            None
        }
    }
}

impl From<&AndroidSettings> for Android {
    fn from(a: &AndroidSettings) -> Self {
        Self::preview(a.app_bundle, &a.keystore, &a.key_alias)
    }
}

pub const UNREADABLE: &str =
    "Cannot read saved Android settings. Check .gamedev-agent/project.toml before building.";

fn saved_android(root: &Path) -> anyhow::Result<AndroidSettings> {
    AndroidSettings::load(root).map_err(|_| anyhow::anyhow!(UNREADABLE))
}

pub(super) fn android_for_build(root: &Path, remote: bool) -> anyhow::Result<AndroidSettings> {
    // An invalid profile must never silently select the unsigned runner path
    // or replace the user's configured bundle with a debug APK.
    let settings = saved_android(root)?;
    if let Some(message) = Android::from(&settings).blocker(remote) {
        anyhow::bail!(message);
    }
    Ok(settings)
}

pub struct Saved {
    pub android: Option<Android>,
    pub project_version: Option<String>,
}

impl Saved {
    pub fn read(root: &Path) -> Self {
        Self {
            android: saved_android(root).as_ref().ok().map(Android::from),
            project_version: project_version(root).filter(|s| display_version(s)),
        }
    }
}

pub(crate) fn project_version(root: &Path) -> Option<String> {
    std::fs::read_to_string(root.join("ProjectSettings/ProjectVersion.txt"))
        .ok()
        .and_then(|s| {
            s.lines().find_map(|l| {
                l.strip_prefix("m_EditorVersion:")
                    .map(|v| v.trim().to_owned())
            })
        })
}

fn display_version(s: &str) -> bool {
    s.len() <= 48
        && s.as_bytes().first().is_some_and(u8::is_ascii_digit)
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.')
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Local,
    Missing,
    Disabled,
    Unprobed,
    UnsupportedHost,
    NoEditor,
    UnverifiedVersion,
    Exact,
    Fallback,
}

#[derive(Debug, PartialEq, Eq)]
pub struct RunnerCheck {
    pub route: Route,
    pub os: Option<RemoteOs>,
    pub editor: Option<String>,
}

impl RunnerCheck {
    pub fn inspect(cfg: &RunnersConfig, target: BuildTarget, saved: Option<&Saved>) -> Self {
        let local = |route| Self {
            route,
            os: None,
            editor: None,
        };
        let Some(name) = cfg.policy.builds.as_deref() else {
            return local(Route::Local);
        };
        let Some(runner) = cfg.get(name) else {
            return local(Route::Missing);
        };
        if !runner.enabled {
            return local(Route::Disabled);
        }
        if runner.probed_ms.is_none() {
            return Self {
                route: Route::Unprobed,
                os: None,
                editor: None,
            };
        }
        let version = saved.and_then(|s| s.project_version.as_deref());
        let selected = runner.editor_for(version);
        let editor = selected
            .filter(|_| saved.is_some())
            .map(|e| e.version.clone())
            .filter(|v| display_version(v));
        let route = if target
            .host_restriction(runner.os == RemoteOs::Macos)
            .is_some()
        {
            Route::UnsupportedHost
        } else if selected.is_none() {
            Route::NoEditor
        } else if version.is_none() || editor.is_none() {
            Route::UnverifiedVersion
        } else if version == editor.as_deref() {
            Route::Exact
        } else {
            Route::Fallback
        };
        Self {
            route,
            os: Some(runner.os),
            editor,
        }
    }

    pub fn remote(&self) -> bool {
        !matches!(self.route, Route::Local | Route::Missing | Route::Disabled)
    }

    pub fn issue(&self) -> Option<&'static str> {
        match self.route {
            Route::Missing => Some("Build runner missing. Current policy uses local Unity."),
            Route::Disabled => Some("Build runner disabled. Current policy uses local Unity."),
            Route::Unprobed => Some("Probe the build runner in Settings → Runners."),
            Route::UnsupportedHost => Some("Choose a macOS runner to export iOS."),
            Route::NoEditor => {
                Some("No Unity Editor on record. Install it on the runner and probe again.")
            }
            Route::Fallback => Some("Runner will use a different Unity version. Review Support."),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::{RemoteEditor, Runner};
    use std::fs;

    #[test]
    fn malformed_android_settings_never_choose_debug_signing_or_dispatch() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let folder = root.join(".gamedev-agent");
        fs::create_dir(&folder).unwrap();
        let f = folder.join("project.toml");
        assert_eq!(
            android_for_build(root, false).unwrap(),
            AndroidSettings::default()
        );
        for input in [
            "[build.android\nkeystore='private'",
            "[build.android]\napp_bundle='private'",
        ] {
            fs::write(&f, input).unwrap();
            assert!(Saved::read(root).android.is_none());
            for remote in [false, true] {
                assert_eq!(
                    android_for_build(root, remote).unwrap_err().to_string(),
                    UNREADABLE
                );
            }
            assert_eq!(fs::read_to_string(&f).unwrap(), input);
        }
    }

    #[test]
    fn preview_and_dispatch_use_the_saved_android_profile_with_unrelated_ship_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir(root.join(".gamedev-agent")).unwrap();
        let config = root.join(".gamedev-agent/project.toml");
        fs::write(&config, "[publish.steam]\nappid='invalid'\n[build.android]\napp_bundle=true\n")
            .unwrap();
        assert!(Saved::read(root).android.unwrap().bundle);
        assert!(android_for_build(root, false).unwrap().app_bundle);
    }

    #[test]
    fn saved_signing_matches_trimmed_fields_only_and_never_opens_a_keystore() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir(root.join(".gamedev-agent")).unwrap();
        let f = root.join(".gamedev-agent/project.toml");
        let draft = "[build.android]\napp_bundle=true\nkeystore='unopened.file'\n";
        fs::write(&f, draft).unwrap();
        assert!(android_for_build(root, false)
            .unwrap_err()
            .to_string()
            .contains("alias"));
        assert!(android_for_build(root, true)
            .unwrap_err()
            .to_string()
            .contains("local Unity"));
        fs::write(&f, format!("{draft}key_alias='one'\n")).unwrap();
        let saved = Saved::read(root).android.unwrap();
        assert!(saved == Android::preview(true, " unopened.file ", "one "));
        assert!(saved != Android::preview(true, "unopened.file", "two"));
        assert!(saved != Android::preview(true, "other.file", "one"));
        assert!(saved != Android::preview(false, "unopened.file", "one"));
        assert!(android_for_build(root, false).unwrap().app_bundle);
        assert!(android_for_build(root, true).is_err());
        assert!(!root.join("unopened.file").exists());
    }

    #[test]
    fn preview_follows_real_policy_and_probe_without_exposing_destinations() {
        use Route::*;
        let mut cfg = RunnersConfig::default();
        let saved = Saved {
            android: None,
            project_version: Some("6000.5.10f1".into()),
        };
        let check = |c: &RunnersConfig| RunnerCheck::inspect(c, BuildTarget::Webgl, Some(&saved));
        assert_eq!(check(&cfg).route, Local);
        cfg.policy.builds = Some("fixture".into());
        assert_eq!(check(&cfg).route, Missing);
        cfg.runners.push(Runner {
            name: "fixture".into(),
            target: "private@private".into(),
            workdir: "/private".into(),
            ..Runner::default()
        });
        assert_eq!(check(&cfg).route, Disabled);
        assert!(!check(&cfg).remote());
        cfg.runners[0].enabled = true;
        assert_eq!(check(&cfg).route, Unprobed);
        assert!(check(&cfg).remote());
        cfg.runners[0].probed_ms = Some(1);
        cfg.runners[0].os = RemoteOs::Linux;
        assert_eq!(check(&cfg).route, NoEditor);
        assert_eq!(
            RunnerCheck::inspect(&cfg, BuildTarget::Ios, None).route,
            UnsupportedHost
        );
        cfg.runners[0].unity_editors.push(RemoteEditor {
            version: "6000.5.11f1".into(),
            path: "/private".into(),
        });
        assert_eq!(check(&cfg).route, Fallback);
        assert_eq!(check(&cfg).editor.as_deref(), Some("6000.5.11f1"));
        assert!(!format!("{:?}", check(&cfg)).contains("private"));
        cfg.runners[0].unity_editors.push(RemoteEditor {
            version: "6000.5.10f1".into(),
            path: "/private".into(),
        });
        assert_eq!(check(&cfg).route, Exact);
        assert_eq!(check(&cfg).editor, saved.project_version);
        let pending = RunnerCheck::inspect(&cfg, BuildTarget::Webgl, None);
        assert_eq!(pending.route, UnverifiedVersion);
        assert!(pending.editor.is_none());
    }

    #[test]
    fn project_version_is_read_only_and_bad_labels_are_never_shown() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join("ProjectSettings")).unwrap();
        let file = root.join("ProjectSettings/ProjectVersion.txt");
        fs::write(&file, "m_EditorVersion: 6000.5.10f1\n").unwrap();
        assert_eq!(
            Saved::read(root).project_version.as_deref(),
            Some("6000.5.10f1")
        );
        fs::write(&file, "m_EditorVersion: 6000.5.10f1 /private\n").unwrap();
        assert_eq!(Saved::read(root).project_version, None);
        assert!(!root.join(".gamedev-agent").exists());
    }
}
