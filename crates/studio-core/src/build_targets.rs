//! Player build targets (desktop, Android, iOS, WebGL): output layout, the bridge
//! `build_player` target ids, Unity module ids and module detection from an Editor install.
//!
//! Every build goes into its own folder under the project's build directory
//! (`Builds/Windows/<Game>.exe`, `Builds/macOS/<Game>.app`, `Builds/Android/<Game>.apk|.aab`,
//! `Builds/iOS/` (Xcode project), `Builds/WebGL/` (index.html + Build/)), so a target's folder
//! is exactly what gets published for it.
//!
//! Module detection reads the Editor's `PlaybackEngines` folders:
//! * Windows: `<…>/Editor/Unity.exe` → `<…>/Editor/Data/PlaybackEngines/<Module>`
//! * macOS (Hub layout): `<…>/<version>/Unity.app/Contents/MacOS/Unity` →
//!   `<…>/<version>/PlaybackEngines/<Module>` (installed modules) and
//!   `Unity.app/Contents/PlaybackEngines/<Module>` (built-in Mac standalone support).
//!
//! Module folder names: `AndroidPlayer`, `iOSSupport`, `WebGLSupport`,
//! `WindowsStandaloneSupport`, `MacStandaloneSupport`, `LinuxStandaloneSupport`.
//! Unity CLI module ids (`unity install-modules --editor-version <v> -m <id> --cm`, verified in
//! docs.unity.com/en-us/unity-cli/reference/editor-project-commands): `android` (with child
//! modules: SDK/NDK tools + OpenJDK), `ios`, `webgl`; desktop cross-builds `windows-mono`,
//! `mac-mono`, `linux-mono`.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BuildTarget {
    Windows64,
    Macos,
    Linux64,
    Android,
    Ios,
    Webgl,
}

impl BuildTarget {
    pub const ALL: [BuildTarget; 6] =
        [BuildTarget::Windows64, BuildTarget::Macos, BuildTarget::Linux64, BuildTarget::Android, BuildTarget::Ios, BuildTarget::Webgl];

    /// Id used by the bridge (`build_player` `target`), project.toml keys and the db.
    pub fn id(self) -> &'static str {
        match self {
            BuildTarget::Windows64 => "windows64",
            BuildTarget::Macos => "macos",
            BuildTarget::Linux64 => "linux64",
            BuildTarget::Android => "android",
            BuildTarget::Ios => "ios",
            BuildTarget::Webgl => "webgl",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|t| t.id() == s).or(match s.as_str() {
            "windows" | "win64" | "win" => Some(BuildTarget::Windows64),
            "mac" | "osx" => Some(BuildTarget::Macos),
            "linux" => Some(BuildTarget::Linux64),
            "html5" | "web" => Some(BuildTarget::Webgl),
            _ => None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            BuildTarget::Windows64 => "Windows",
            BuildTarget::Macos => "macOS",
            BuildTarget::Linux64 => "Linux",
            BuildTarget::Android => "Android",
            BuildTarget::Ios => "iOS",
            BuildTarget::Webgl => "WebGL",
        }
    }

    /// The desktop target of the machine the studio runs on.
    pub fn host() -> Self {
        if cfg!(target_os = "macos") {
            BuildTarget::Macos
        } else if cfg!(target_os = "linux") {
            BuildTarget::Linux64
        } else {
            BuildTarget::Windows64
        }
    }

    /// Folder (below the build directory) that holds this target's build — and is what gets published.
    pub fn folder_name(self) -> &'static str {
        match self {
            BuildTarget::Windows64 => "Windows",
            BuildTarget::Macos => "macOS",
            BuildTarget::Linux64 => "Linux",
            BuildTarget::Android => "Android",
            BuildTarget::Ios => "iOS",
            BuildTarget::Webgl => "WebGL",
        }
    }

    pub fn folder(self, build_dir: &Path) -> PathBuf {
        build_dir.join(self.folder_name())
    }

    /// `locationPathName` for the build: a file for desktop/Android, a folder for iOS (Xcode
    /// project) and WebGL (index.html + Build/).
    pub fn output_path(self, build_dir: &Path, name: &str, android_app_bundle: bool) -> PathBuf {
        let dir = self.folder(build_dir);
        let name = sanitize_file_name(name);
        match self {
            BuildTarget::Windows64 => dir.join(format!("{name}.exe")),
            BuildTarget::Macos => dir.join(format!("{name}.app")),
            BuildTarget::Linux64 => dir.join(format!("{name}.x86_64")),
            BuildTarget::Android => dir.join(format!("{name}.{}", if android_app_bundle { "aab" } else { "apk" })),
            BuildTarget::Ios | BuildTarget::Webgl => dir,
        }
    }

    pub fn is_folder_output(self) -> bool {
        matches!(self, BuildTarget::Ios | BuildTarget::Webgl)
    }

    /// Unity `-buildTarget` name (batch mode switches the platform before the build).
    pub fn unity_build_target(self) -> &'static str {
        match self {
            BuildTarget::Windows64 => "Win64",
            BuildTarget::Macos => "OSXUniversal",
            BuildTarget::Linux64 => "Linux64",
            BuildTarget::Android => "Android",
            BuildTarget::Ios => "iOS",
            BuildTarget::Webgl => "WebGL",
        }
    }

    /// `PlaybackEngines/<folder>` of the module that builds this target.
    pub fn module_folder(self) -> &'static str {
        match self {
            BuildTarget::Windows64 => "WindowsStandaloneSupport",
            BuildTarget::Macos => "MacStandaloneSupport",
            BuildTarget::Linux64 => "LinuxStandaloneSupport",
            BuildTarget::Android => "AndroidPlayer",
            BuildTarget::Ios => "iOSSupport",
            BuildTarget::Webgl => "WebGLSupport",
        }
    }

    /// Unity CLI / Hub module id to install for this target.
    pub fn module_id(self) -> &'static str {
        match self {
            BuildTarget::Windows64 => "windows-mono",
            BuildTarget::Macos => "mac-mono",
            BuildTarget::Linux64 => "linux-mono",
            BuildTarget::Android => "android",
            BuildTarget::Ios => "ios",
            BuildTarget::Webgl => "webgl",
        }
    }

    /// Why this target cannot be built on `host_is_mac`'s machine (iOS needs a Mac + Xcode).
    pub fn host_restriction(self, host_is_mac: bool) -> Option<&'static str> {
        match self {
            BuildTarget::Ios if !host_is_mac => Some("iOS builds need a Mac (Unity writes an Xcode project; Xcode signs and builds it)"),
            _ => None,
        }
    }

    /// Publishable to itch.io / Steam (iOS goes through Xcode / App Store Connect instead).
    pub fn publishable(self) -> bool {
        !matches!(self, BuildTarget::Ios)
    }

    /// Default itch.io channel (names containing win/mac/linux/android are auto-tagged by itch;
    /// HTML5 is marked "played in the browser" on the game's edit page).
    pub fn default_itch_channel(self) -> &'static str {
        match self {
            BuildTarget::Windows64 => "windows",
            BuildTarget::Macos => "mac",
            BuildTarget::Linux64 => "linux",
            BuildTarget::Android => "android",
            BuildTarget::Ios => "ios",
            BuildTarget::Webgl => "html5",
        }
    }
}

impl std::fmt::Display for BuildTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

pub fn sanitize_file_name(name: &str) -> String {
    let s: String = name.trim().chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c }).collect();
    let s = s.trim_matches(['.', ' ']).to_owned();
    if s.is_empty() { "Game".into() } else { s }
}

/// `PlaybackEngines` folders of an Editor, given its executable (or `Unity.app`) path.
pub fn playback_engine_dirs(editor: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    // macOS: find the Unity.app ancestor (or the path itself)
    if let Some(app) = editor.ancestors().find(|a| a.extension().is_some_and(|e| e.eq_ignore_ascii_case("app"))) {
        if let Some(ver) = app.parent() {
            out.push(ver.join("PlaybackEngines"));
        }
        out.push(app.join("Contents").join("PlaybackEngines"));
        return out;
    }
    // Windows / Linux: <Editor>/Unity(.exe) → <Editor>/Data/PlaybackEngines
    let dir = if editor.is_dir() { editor.to_path_buf() } else { editor.parent().map(Path::to_path_buf).unwrap_or_default() };
    out.push(dir.join("Data").join("PlaybackEngines"));
    out
}

fn has_child_dir_ci(dir: &Path, name: &str) -> bool {
    std::fs::read_dir(dir)
        .map(|rd| rd.flatten().any(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name) && e.path().is_dir()))
        .unwrap_or(false)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModuleStatus {
    pub target: BuildTarget,
    pub installed: bool,
    /// Unity CLI module id to install it (`unity install-modules … -m <id> --cm`).
    pub module_id: &'static str,
    /// Set when the target cannot be built on this machine at all.
    pub restriction: Option<&'static str>,
}

/// Which build-target modules an Editor has. The Editor's own desktop platform is built in.
pub fn detect_modules(editor: &Path, host_is_mac: bool) -> Vec<ModuleStatus> {
    let dirs = playback_engine_dirs(editor);
    let mac_layout = editor.ancestors().any(|a| a.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")));
    let builtin = if mac_layout { BuildTarget::Macos } else if editor.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) { BuildTarget::Windows64 } else { BuildTarget::host() };
    BuildTarget::ALL
        .into_iter()
        .map(|t| ModuleStatus {
            target: t,
            installed: t == builtin || dirs.iter().any(|d| has_child_dir_ci(d, t.module_folder())),
            module_id: t.module_id(),
            restriction: t.host_restriction(host_is_mac),
        })
        .collect()
}

/// `unity install-modules --editor-version <v> -m <id> --cm` (child modules: Android SDK/NDK + OpenJDK).
pub fn install_module_args(editor_version: &str, target: BuildTarget) -> Vec<String> {
    vec!["install-modules".into(), "--editor-version".into(), editor_version.into(), "-m".into(), target.module_id().into(), "--cm".into()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_roundtrip_and_aliases() {
        for t in BuildTarget::ALL {
            assert_eq!(BuildTarget::parse(t.id()), Some(t));
            assert_eq!(serde_json::to_value(t).unwrap(), serde_json::json!(t.id()));
        }
        assert_eq!(BuildTarget::parse("HTML5"), Some(BuildTarget::Webgl));
        assert_eq!(BuildTarget::parse("mac"), Some(BuildTarget::Macos));
        assert_eq!(BuildTarget::parse("ps5"), None);
    }

    #[test]
    fn output_layout_per_target() {
        let b = Path::new("/p/Builds");
        assert_eq!(BuildTarget::Windows64.output_path(b, "My Game", false), b.join("Windows/My Game.exe"));
        assert_eq!(BuildTarget::Macos.output_path(b, "My Game", false), b.join("macOS/My Game.app"));
        assert_eq!(BuildTarget::Linux64.output_path(b, "x", false), b.join("Linux/x.x86_64"));
        assert_eq!(BuildTarget::Android.output_path(b, "x", false), b.join("Android/x.apk"));
        assert_eq!(BuildTarget::Android.output_path(b, "x", true), b.join("Android/x.aab"));
        assert_eq!(BuildTarget::Ios.output_path(b, "x", false), b.join("iOS"));
        assert_eq!(BuildTarget::Webgl.output_path(b, "x", false), b.join("WebGL"));
        assert_eq!(BuildTarget::Windows64.output_path(b, "a/b:c", false), b.join("Windows/a_b_c.exe"));
        assert!(BuildTarget::Webgl.is_folder_output() && BuildTarget::Ios.is_folder_output() && !BuildTarget::Android.is_folder_output());
        assert_eq!(BuildTarget::Webgl.unity_build_target(), "WebGL");
        assert_eq!(BuildTarget::Ios.host_restriction(false).is_some(), true);
        assert_eq!(BuildTarget::Ios.host_restriction(true), None);
        assert!(!BuildTarget::Ios.publishable() && BuildTarget::Webgl.publishable());
        assert_eq!(BuildTarget::Webgl.default_itch_channel(), "html5");
    }

    #[test]
    fn detects_modules_on_windows_layout() {
        let t = tempfile::tempdir().unwrap();
        let editor = t.path().join("Hub/Editor/6000.3.30f1/Editor");
        let pe = editor.join("Data/PlaybackEngines");
        std::fs::create_dir_all(pe.join("windowsstandalonesupport")).unwrap();
        std::fs::create_dir_all(pe.join("AndroidPlayer")).unwrap();
        std::fs::create_dir_all(pe.join("WebGLSupport")).unwrap();
        std::fs::write(editor.join("Unity.exe"), b"").unwrap();
        let m = detect_modules(&editor.join("Unity.exe"), false);
        let get = |t: BuildTarget| m.iter().find(|s| s.target == t).unwrap().clone();
        assert!(get(BuildTarget::Windows64).installed);
        assert!(get(BuildTarget::Android).installed);
        assert!(get(BuildTarget::Webgl).installed);
        assert!(!get(BuildTarget::Ios).installed);
        assert!(get(BuildTarget::Ios).restriction.is_some());
        assert!(!get(BuildTarget::Macos).installed);
        assert_eq!(get(BuildTarget::Android).module_id, "android");
    }

    #[test]
    fn detects_modules_on_macos_hub_layout() {
        let t = tempfile::tempdir().unwrap();
        let ver = t.path().join("Applications/Unity/Hub/Editor/6000.3.30f1");
        let exe = ver.join("Unity.app/Contents/MacOS/Unity");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"").unwrap();
        std::fs::create_dir_all(ver.join("Unity.app/Contents/PlaybackEngines/MacStandaloneSupport")).unwrap();
        std::fs::create_dir_all(ver.join("PlaybackEngines/iOSSupport")).unwrap();
        std::fs::create_dir_all(ver.join("PlaybackEngines/WindowsStandaloneSupport")).unwrap();
        for editor in [exe.clone(), ver.join("Unity.app")] {
            let m = detect_modules(&editor, true);
            let on: Vec<BuildTarget> = m.iter().filter(|s| s.installed).map(|s| s.target).collect();
            assert_eq!(on, vec![BuildTarget::Windows64, BuildTarget::Macos, BuildTarget::Ios], "{}", editor.display());
            assert!(m.iter().all(|s| s.restriction.is_none()));
        }
        assert_eq!(
            install_module_args("6000.3.30f1", BuildTarget::Android),
            ["install-modules", "--editor-version", "6000.3.30f1", "-m", "android", "--cm"]
        );
    }
}
