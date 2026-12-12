//! Install recipes for per-project capabilities (see `studio_core::capabilities`).
//! Pure data like every other recipe: the UI shows the steps once (the capability's
//! consent dialog) and [`crate::install`] runs them.

use crate::install::{Command, InstallRecipe, InstallStep};
use crate::platform::Platform;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn recipe(tool_id: &str, title: &str, steps: Vec<InstallStep>, manual: Vec<String>) -> InstallRecipe {
    InstallRecipe { tool_id: tool_id.into(), title: title.into(), steps, requires_confirmation: true, unverified: false, post_install_manual_steps: manual }
}

/// `winget install` for a capability tool.
pub fn winget_tool_recipe(tool_id: &str, title: &str, winget_id: &str) -> InstallRecipe {
    recipe(
        tool_id,
        title,
        vec![InstallStep::Run {
            description: format!("Install {winget_id} silently with winget"),
            command: Command::new(
                "winget",
                ["install", "-e", "--id", winget_id, "--silent", "--accept-source-agreements", "--accept-package-agreements"],
            ),
        }],
        vec![],
    )
}

/// Download a release zip (SHA-256 pinned) and install one member (e.g. `gltfpack.exe`) into `bin_dir`.
pub fn pinned_zip_tool_recipe(tool_id: &str, title: &str, url: &str, sha256: &str, member: &str, downloads: &Path, bin_dir: &Path) -> InstallRecipe {
    let file_name = format!("{tool_id}.zip");
    recipe(
        tool_id,
        title,
        vec![
            InstallStep::DownloadVerified { url: url.into(), sha256: sha256.into(), file_name: file_name.clone(), dest_dir: downloads.to_path_buf() },
            InstallStep::ExtractZip { archive: downloads.join(file_name), include: vec![member.into()], strip_root: false, dest_dir: bin_dir.to_path_buf() },
        ],
        vec![],
    )
}

/// Download a multi-file tool archive (SHA-256 pinned) and install the `include`d members
/// (files, or folders ending in `/`) into `dest_dir`, replacing an older copy atomically.
pub fn pinned_bundle_recipe(tool_id: &str, title: &str, url: &str, sha256: &str, include: &[&str], downloads: &Path, dest_dir: &Path) -> InstallRecipe {
    let file_name = format!("{tool_id}.zip");
    recipe(
        tool_id,
        title,
        vec![
            InstallStep::DownloadVerified { url: url.into(), sha256: sha256.into(), file_name: file_name.clone(), dest_dir: downloads.to_path_buf() },
            InstallStep::ExtractZip { archive: downloads.join(file_name), include: include.iter().map(|s| s.to_string()).collect(), strip_root: false, dest_dir: dest_dir.to_path_buf() },
        ],
        vec![],
    )
}

/// Fetch a repository folder at a pinned commit, verified by content hash.
pub fn verified_tree_recipe(tool_id: &str, title: &str, archive_url: &str, subdir: &str, include: &[&str], tree_sha256: &str, dest: &Path) -> InstallRecipe {
    recipe(
        tool_id,
        title,
        vec![InstallStep::FetchVerifiedTree {
            url: archive_url.into(),
            subdir: subdir.into(),
            include: if include.is_empty() { vec![String::new()] } else { include.iter().map(|s| s.to_string()).collect() },
            tree_sha256: tree_sha256.into(),
            dest_dir: dest.to_path_buf(),
        }],
        vec![],
    )
}

/// Run a skill's own setup script: PowerShell for `.ps1` (e.g. effekseer-vfx
/// `scripts/setup.ps1`), `/bin/bash` for `.sh` (macOS/Linux counterparts).
pub fn skill_setup_recipe(tool_id: &str, title: &str, script: &Path, cwd_hint: &Path) -> InstallRecipe {
    let command = if script.extension().is_some_and(|e| e == "sh") {
        Command::new("/bin/bash", [crate::display_path(script)])
    } else {
        Command::new(
            "powershell",
            ["-NoProfile".to_string(), "-ExecutionPolicy".into(), "Bypass".into(), "-File".into(), crate::display_path(script)],
        )
    };
    recipe(
        tool_id,
        title,
        vec![InstallStep::Run { description: format!("Run the skill's setup ({})", script.display()), command }],
        vec![format!("The skill keeps its toolchain outside the project; your project stays at {}.", cwd_hint.display())],
    )
}

/// Aseprite's prebuilt Skia m124 (`aseprite/skia` release `m124-08a5439a6b`) for a
/// platform + CPU arch (`x86_64`/`x64` or `arm64`/`aarch64`): `(url, sha256)`.
/// SHA-256s and the zip layout (`out/Release-<arch>/{skia.lib,libskia.a}` at the
/// root) were checked against the downloaded release assets (Dec 2026).
pub fn skia_prebuilt(platform: Platform, arch: &str) -> Option<(&'static str, &'static str)> {
    let arm = matches!(arch, "arm64" | "aarch64");
    match (platform, arm) {
        (Platform::Windows, false) => Some((
            "https://github.com/aseprite/skia/releases/download/m124-08a5439a6b/Skia-Windows-Release-x64.zip",
            "5a371a4b2819bb4eb96e36cd75fa623585e1d5477e253a970302b6f2471b6934",
        )),
        (Platform::MacOS, true) => Some((
            "https://github.com/aseprite/skia/releases/download/m124-08a5439a6b/Skia-macOS-Release-arm64.zip",
            "22663000967fc2c3f1a78190082228474955de02ffd13a352b39a48b204dac9a",
        )),
        (Platform::MacOS, false) => Some((
            "https://github.com/aseprite/skia/releases/download/m124-08a5439a6b/Skia-macOS-Release-x64.zip",
            "c11c5fbfa3f8cdefa2255d37cdd1eca823d195ff61929f457a4714f1b6db500a",
        )),
        _ => None,
    }
}

/// Everything needed to compile a tool from source on this machine.
pub struct SourceBuildSpec<'a> {
    pub tool_id: &'a str,
    pub title: &'a str,
    pub git_url: &'a str,
    pub tag: &'a str,
    pub commit: &'a str,
    pub dep_url: &'a str,
    pub dep_sha256: &'a str,
    /// `%LOCALAPPDATA%\gamedev-studio\build` (macOS: `~/Library/Application Support/gamedev-studio/build`).
    pub build_root: &'a Path,
    pub downloads: &'a Path,
    /// Windows: `…\Common7\Tools\VsDevCmd.bat` from vswhere. macOS: the SDK path
    /// (`xcrun --show-sdk-path`); `None` there means "probe it" ([`find_build_toolchain`]).
    pub vs_dev_cmd: Option<&'a Path>,
    /// cmake / ninja already on PATH.
    pub have_cmake: bool,
    pub have_ninja: bool,
}

/// Aseprite from source for this OS ([`aseprite_build_recipe_for`] with
/// [`Platform::current`]; Linux dev hosts get the Windows recipe as before).
/// Returns the recipe and the exe path it produces.
pub fn aseprite_build_recipe(s: &SourceBuildSpec) -> (InstallRecipe, PathBuf) {
    let platform = if Platform::current().is_macos() { Platform::MacOS } else { Platform::Windows };
    aseprite_build_recipe_for(platform, s)
}

/// Aseprite from source for `platform`. macOS builds for this binary's arch
/// ([`crate::mac_arch`]); a `dep_url` that is not a macOS Skia is replaced by the
/// pinned [`skia_prebuilt`] for that arch.
pub fn aseprite_build_recipe_for(platform: Platform, s: &SourceBuildSpec) -> (InstallRecipe, PathBuf) {
    match platform {
        Platform::MacOS => {
            let sdk = s.vs_dev_cmd.map(Path::to_path_buf).or_else(find_macos_sdk);
            mac_aseprite_recipe(s, crate::mac_arch(), sdk.as_deref())
        }
        _ => windows_aseprite_recipe(s),
    }
}

/// `git clone --recursive …` at the pinned tag (skipped when already cloned) + commit check.
fn clone_steps(s: &SourceBuildSpec, src: &Path) -> Vec<InstallStep> {
    let mut steps = vec![InstallStep::CreateDir { path: s.build_root.to_path_buf() }];
    if !src.join(".git").exists() {
        steps.push(InstallStep::Run {
            description: format!("Clone Aseprite {} with its submodules", s.tag),
            command: Command::new(
                "git",
                [
                    "clone".to_string(),
                    "--recursive".into(),
                    "--shallow-submodules".into(),
                    "--depth".into(),
                    "1".into(),
                    "--branch".into(),
                    s.tag.into(),
                    s.git_url.into(),
                    crate::display_path(src),
                ],
            ),
        });
    }
    steps.push(InstallStep::VerifyGitCommit { dir: src.to_path_buf(), commit: s.commit.into() });
    steps
}

/// POSIX single-quoted shell word.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// macOS (INSTALL.md v1.3.18.6 "macOS details"): Homebrew cmake + ninja, Xcode
/// Command Line Tools SDK, prebuilt Skia `Release-arm64` / `Release-x64`.
fn mac_aseprite_recipe(s: &SourceBuildSpec, arch: &str, sdk: Option<&Path>) -> (InstallRecipe, PathBuf) {
    let arm = matches!(arch, "arm64" | "aarch64");
    let (cmake_arch, skia_arch, deployment) = if arm { ("arm64", "arm64", "11.0") } else { ("x86_64", "x64", "10.14") };
    let src = s.build_root.join(format!("aseprite-{}", s.tag));
    let skia = s.build_root.join("skia-m124");
    let exe = src.join("build").join("bin").join("aseprite");
    let skia_lib_dir = skia.join("out").join(format!("Release-{skia_arch}"));
    let (dep_url, dep_sha) = if s.dep_url.contains("-macOS-") {
        (s.dep_url, s.dep_sha256)
    } else {
        skia_prebuilt(Platform::MacOS, arch).unwrap_or((s.dep_url, s.dep_sha256))
    };
    let brew = crate::platform::brew_program_in(&crate::platform::homebrew_bin_dirs());
    let mut steps = vec![];
    if !s.have_cmake {
        steps.push(crate::platform::brew_install_step(&brew, "cmake", false));
    }
    if !s.have_ninja {
        steps.push(crate::platform::brew_install_step(&brew, "ninja", false));
    }
    if !skia_lib_dir.join("libskia.a").is_file() {
        let zip = format!("skia-m124-{skia_arch}.zip");
        steps.push(InstallStep::DownloadVerified { url: dep_url.into(), sha256: dep_sha.into(), file_name: zip.clone(), dest_dir: s.downloads.to_path_buf() });
        steps.push(InstallStep::ExtractZip { archive: s.downloads.join(zip), include: vec![String::new()], strip_root: false, dest_dir: skia.clone() });
    }
    steps.extend(clone_steps(s, &src));
    let skia_s = crate::display_path(&skia);
    let lib_dir_s = crate::display_path(&skia_lib_dir);
    let neon = if arm { " \\\n  -DPNG_ARM_NEON:STRING=on" } else { "" };
    let script = format!(
        "#!/bin/bash\n\
         # Generated by GameDev Agent Studio — builds Aseprite {tag} for personal use (Aseprite EULA).\n\
         set -euo pipefail\n\
         export PATH=\"/opt/homebrew/bin:/usr/local/bin:$PATH\"\n\
         if ! SDK=\"$(xcrun --show-sdk-path)\"; then\n\
         \x20 echo 'The Xcode Command Line Tools are missing: run xcode-select --install, then try again.' >&2\n\
         \x20 exit 1\n\
         fi\n\
         cd {src}\n\
         cmake -S . -B build -G Ninja \\\n\
         \x20 -DCMAKE_BUILD_TYPE=RelWithDebInfo \\\n\
         \x20 -DCMAKE_OSX_ARCHITECTURES={cmake_arch} \\\n\
         \x20 -DCMAKE_OSX_DEPLOYMENT_TARGET={deployment} \\\n\
         \x20 -DCMAKE_OSX_SYSROOT=\"$SDK\" \\\n\
         \x20 -DLAF_BACKEND=skia \\\n\
         \x20 -DSKIA_DIR={skia} \\\n\
         \x20 -DSKIA_LIBRARY_DIR={lib_dir} \\\n\
         \x20 -DSKIA_LIBRARY={lib}{neon}\n\
         ninja -C build aseprite\n",
        tag = s.tag,
        src = sh_quote(&crate::display_path(&src)),
        skia = sh_quote(&skia_s),
        lib_dir = sh_quote(&lib_dir_s),
        lib = sh_quote(&crate::display_path(&skia_lib_dir.join("libskia.a"))),
    );
    let script_path = s.build_root.join(format!("build-aseprite-{}.sh", s.tag));
    steps.push(InstallStep::WriteFile { path: script_path.clone(), contents: script });
    steps.push(InstallStep::Run {
        description: "Compile Aseprite (CMake + Ninja, about 15–30 minutes)".into(),
        command: Command::new("/bin/bash", [crate::display_path(&script_path)]),
    });
    let mut manual = vec!["Aseprite EULA: this build is for your own personal use; don't redistribute the binary.".to_string()];
    if sdk.is_none() {
        manual.push(
            "The Xcode Command Line Tools were not found (`xcrun --show-sdk-path` failed) — run `xcode-select --install` in Terminal and run this again. (Aseprite's INSTALL.md targets Xcode 16.3 / macOS 15.4 SDK; older ones might work.)".into(),
        );
    }
    (recipe(s.tool_id, s.title, steps, manual), exe)
}

/// Windows (INSTALL.md: VS 2022 + Windows SDK, CMake, Ninja, prebuilt Skia m124).
fn windows_aseprite_recipe(s: &SourceBuildSpec) -> (InstallRecipe, PathBuf) {
    let src = s.build_root.join(format!("aseprite-{}", s.tag));
    let skia = s.build_root.join("skia-m124");
    let exe = src.join("build").join("bin").join("aseprite.exe");
    let mut steps = vec![];
    if !s.have_cmake {
        steps.extend(winget_tool_recipe("cmake", "CMake", "Kitware.CMake").steps);
    }
    if !s.have_ninja {
        steps.extend(winget_tool_recipe("ninja", "Ninja", "Ninja-build.Ninja").steps);
    }
    if !skia.join("out/Release-x64/skia.lib").is_file() {
        steps.push(InstallStep::DownloadVerified { url: s.dep_url.into(), sha256: s.dep_sha256.into(), file_name: "skia-m124.zip".into(), dest_dir: s.downloads.to_path_buf() });
        steps.push(InstallStep::ExtractZip { archive: s.downloads.join("skia-m124.zip"), include: vec![String::new()], strip_root: false, dest_dir: skia.clone() });
    }
    steps.extend(clone_steps(s, &src));
    let dev = s.vs_dev_cmd.map(crate::display_path).unwrap_or_else(|| "VsDevCmd.bat".into());
    let skia_s = crate::display_path(&skia);
    let script = format!(
        "@echo off\r\n\
         rem Generated by GameDev Agent Studio — builds Aseprite {tag} for personal use (Aseprite EULA).\r\n\
         call \"{dev}\" -arch=x64 -host_arch=x64 || exit /b 1\r\n\
         cd /d \"{src}\" || exit /b 1\r\n\
         cmake -S . -B build -G Ninja -DCMAKE_BUILD_TYPE=RelWithDebInfo -DLAF_BACKEND=skia \
         -DSKIA_DIR=\"{skia}\" -DSKIA_LIBRARY_DIR=\"{skia}\\out\\Release-x64\" -DSKIA_LIBRARY=\"{skia}\\out\\Release-x64\\skia.lib\" || exit /b 1\r\n\
         ninja -C build aseprite || exit /b 1\r\n",
        tag = s.tag,
        src = crate::display_path(&src),
        skia = skia_s,
    );
    let script_path = s.build_root.join(format!("build-aseprite-{}.cmd", s.tag));
    steps.push(InstallStep::WriteFile { path: script_path.clone(), contents: script });
    steps.push(InstallStep::Run {
        description: "Compile Aseprite (CMake + Ninja, about 20–40 minutes)".into(),
        command: Command::new("cmd.exe", ["/d".to_string(), "/c".into(), crate::display_path(&script_path)]),
    });
    let mut manual = vec!["Aseprite EULA: this build is for your own personal use; don't redistribute the binary.".to_string()];
    if s.vs_dev_cmd.is_none() {
        manual.push("Visual Studio 2022 C++ Build Tools were not found — install them (tools\\install.ps1 does) and run this again.".into());
    }
    (recipe(s.tool_id, s.title, steps, manual), exe)
}

/// The native build toolchain for [`SourceBuildSpec::vs_dev_cmd`]: VsDevCmd.bat on
/// Windows ([`find_vs_dev_cmd`]), the SDK path on macOS ([`find_macos_sdk`]).
pub fn find_build_toolchain() -> Option<PathBuf> {
    match Platform::current() {
        Platform::Windows => find_vs_dev_cmd(),
        Platform::MacOS => find_macos_sdk(),
        Platform::Linux => None,
    }
}

/// macOS SDK from the Xcode Command Line Tools (`xcrun --show-sdk-path`); `None`
/// when they are missing or on other OSes.
pub fn find_macos_sdk() -> Option<PathBuf> {
    if !Platform::current().is_macos() {
        return None;
    }
    let (ok, out) = crate::detect::run_with_timeout(Path::new("/usr/bin/xcrun"), &["--show-sdk-path"], Duration::from_secs(20))?;
    let p = PathBuf::from(out.lines().next()?.trim());
    (ok && p.is_dir()).then_some(p)
}

/// `…\Common7\Tools\VsDevCmd.bat` of the newest VS install with the x64 C++ tools (via vswhere).
pub fn find_vs_dev_cmd() -> Option<PathBuf> {
    let pf86 = std::env::var_os("ProgramFiles(x86)").map(PathBuf::from)?;
    let vswhere = pf86.join("Microsoft Visual Studio").join("Installer").join("vswhere.exe");
    if !vswhere.is_file() {
        return None;
    }
    let out = studio_proc::std_command(&vswhere)
        .args(["-latest", "-products", "*", "-requires", "Microsoft.VisualStudio.Component.VC.Tools.x86.x64", "-property", "installationPath"])
        .output()
        .ok()?;
    let path = String::from_utf8_lossy(&out.stdout).lines().next()?.trim().to_owned();
    let p = PathBuf::from(path).join("Common7").join("Tools").join("VsDevCmd.bat");
    p.is_file().then_some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_recipe_downloads_verifies_and_installs_the_selection() {
        let t = tempfile::tempdir().unwrap();
        let r = pinned_bundle_recipe("realesrgan", "Real-ESRGAN", "https://example.invalid/r.zip", &"b".repeat(64), &["tool.exe", "models/"], t.path(), &t.path().join("tools/r"));
        assert!(matches!(&r.steps[0], InstallStep::DownloadVerified { sha256, .. } if sha256.len() == 64));
        assert!(matches!(&r.steps[1], InstallStep::ExtractZip { include, strip_root: false, dest_dir, .. } if include == &vec!["tool.exe".to_string(), "models/".to_string()] && dest_dir.ends_with("tools/r")));
    }

    #[test]
    fn recipes_are_pinned_and_confirmable() {
        let t = tempfile::tempdir().unwrap();
        let r = pinned_zip_tool_recipe("gltfpack", "gltfpack", "https://github.com/zeux/meshoptimizer/releases/download/v1.3/gltfpack-windows.zip", &"a".repeat(64), "gltfpack.exe", t.path(), &t.path().join("bin"));
        assert!(r.requires_confirmation);
        assert!(matches!(&r.steps[0], InstallStep::DownloadVerified { sha256, .. } if sha256.len() == 64));
        assert!(matches!(&r.steps[1], InstallStep::ExtractZip { include, .. } if include == &vec!["gltfpack.exe".to_string()]));
        let v = verified_tree_recipe("s", "s", "https://codeload.github.com/o/r/zip/abc", "skills/x", &[], &"b".repeat(64), t.path());
        assert!(matches!(&v.steps[0], InstallStep::FetchVerifiedTree { include, .. } if include == &vec![String::new()]));
        let vs = t.path().join("VsDevCmd.bat");
        let spec = SourceBuildSpec {
            tool_id: "aseprite",
            title: "Aseprite",
            git_url: "https://github.com/aseprite/aseprite.git",
            tag: "v1.3.18.6",
            commit: "331e898ef405d919539c03fd1675691cfa16c3a3",
            dep_url: "https://github.com/aseprite/skia/releases/download/m124-08a5439a6b/Skia-Windows-Release-x64.zip",
            dep_sha256: "5a371a4b2819bb4eb96e36cd75fa623585e1d5477e253a970302b6f2471b6934",
            build_root: &t.path().join("build"),
            downloads: t.path(),
            vs_dev_cmd: Some(&vs),
            have_cmake: false,
            have_ninja: true,
        };
        let (r, exe) = aseprite_build_recipe_for(Platform::Windows, &spec);
        if !Platform::current().is_macos() {
            assert_eq!(aseprite_build_recipe(&spec).0, r, "Windows/Linux keep the Windows recipe");
        }
        assert!(exe.ends_with("aseprite-v1.3.18.6/build/bin/aseprite.exe") || exe.ends_with(r"aseprite-v1.3.18.6\build\bin\aseprite.exe"));
        let d: Vec<String> = r.steps.iter().map(|s| s.description()).collect();
        assert!(d.iter().any(|s| s.contains("Kitware.CMake")) && !d.iter().any(|s| s.contains("Ninja-build")));
        assert!(d.iter().any(|s| s.contains("verify SHA-256 5a371a4b")));
        assert!(d.iter().any(|s| s.contains("at commit 331e898ef405")));
        let script = r.steps.iter().find_map(|s| if let InstallStep::WriteFile { contents, .. } = s { Some(contents.clone()) } else { None }).unwrap();
        assert!(script.contains("-DLAF_BACKEND=skia") && script.contains("ninja -C build aseprite") && script.contains("VsDevCmd.bat"));
        assert!(r.post_install_manual_steps[0].contains("personal use"));
        let ps = skill_setup_recipe("fx", "fx", Path::new("/s/setup.ps1"), t.path());
        assert!(matches!(&ps.steps[0], InstallStep::Run { command, .. } if command.program == "powershell"));
        let sh = skill_setup_recipe("fx", "fx", Path::new("/s/setup.sh"), t.path());
        assert!(matches!(&sh.steps[0], InstallStep::Run { command, .. } if command.program == "/bin/bash" && command.args == ["/s/setup.sh"]));
    }

    #[test]
    fn skia_pins_per_platform() {
        let (w, ws) = skia_prebuilt(Platform::Windows, "x86_64").unwrap();
        assert!(w.ends_with("Skia-Windows-Release-x64.zip") && ws.starts_with("5a371a4b"));
        let (a, sa) = skia_prebuilt(Platform::MacOS, "arm64").unwrap();
        assert!(a.ends_with("Skia-macOS-Release-arm64.zip") && sa == "22663000967fc2c3f1a78190082228474955de02ffd13a352b39a48b204dac9a");
        assert_eq!(skia_prebuilt(Platform::MacOS, "aarch64").unwrap().0, a);
        let (x, sx) = skia_prebuilt(Platform::MacOS, "x86_64").unwrap();
        assert!(x.ends_with("Skia-macOS-Release-x64.zip") && sx == "c11c5fbfa3f8cdefa2255d37cdd1eca823d195ff61929f457a4714f1b6db500a");
        assert!(skia_prebuilt(Platform::Linux, "x86_64").is_none() && skia_prebuilt(Platform::Windows, "arm64").is_none());
    }

    #[test]
    #[cfg_attr(windows, ignore = "simulates macOS paths; on a Windows host Path::join inserts backslashes")]
    fn macos_aseprite_build() {
        let t = tempfile::tempdir().unwrap();
        // Spaces and a quote in the path must survive the shell script.
        let build_root = t.path().join("Library/Application Support/it's/build");
        let spec = SourceBuildSpec {
            tool_id: "aseprite",
            title: "Aseprite",
            git_url: "https://github.com/aseprite/aseprite.git",
            tag: "v1.3.18.6",
            commit: "331e898ef405d919539c03fd1675691cfa16c3a3",
            // The catalog's Windows Skia: replaced by the macOS pin for the arch.
            dep_url: "https://github.com/aseprite/skia/releases/download/m124-08a5439a6b/Skia-Windows-Release-x64.zip",
            dep_sha256: "5a371a4b2819bb4eb96e36cd75fa623585e1d5477e253a970302b6f2471b6934",
            build_root: &build_root,
            downloads: t.path(),
            vs_dev_cmd: None,
            have_cmake: false,
            have_ninja: false,
        };
        for (arch, skia_arch, target, sha) in [("arm64", "arm64", "11.0", "22663000"), ("x86_64", "x64", "10.14", "c11c5fbf")] {
            let (r, exe) = mac_aseprite_recipe(&spec, arch, None);
            assert!(exe.ends_with("aseprite-v1.3.18.6/build/bin/aseprite"));
            let d: Vec<String> = r.steps.iter().map(|s| s.description()).collect();
            assert!(d[0].contains("Install cmake with Homebrew") && d[1].contains("Install ninja with Homebrew"), "{d:?}");
            assert!(d.iter().any(|s| s.contains(&format!("verify SHA-256 {sha}"))), "{d:?}");
            assert!(d.iter().any(|s| s.contains("at commit 331e898ef405")));
            assert!(!d.iter().any(|s| s.contains("winget") || s.contains("Kitware")));
            let script = r.steps.iter().find_map(|s| if let InstallStep::WriteFile { path, contents } = s { Some((path.clone(), contents.clone())) } else { None }).unwrap();
            assert!(script.0.ends_with("build-aseprite-v1.3.18.6.sh"));
            let sh = &script.1;
            for want in [
                "-G Ninja".to_string(),
                "-DLAF_BACKEND=skia".into(),
                format!("-DCMAKE_OSX_ARCHITECTURES={arch}"),
                format!("-DCMAKE_OSX_DEPLOYMENT_TARGET={target}"),
                "-DCMAKE_OSX_SYSROOT=\"$SDK\"".into(),
                "xcrun --show-sdk-path".into(),
                format!("out/Release-{skia_arch}/libskia.a'"),
                "ninja -C build aseprite".into(),
                "/opt/homebrew/bin:/usr/local/bin".into(),
            ] {
                assert!(sh.contains(&want), "{want}\n{sh}");
            }
            assert_eq!(sh.contains("-DPNG_ARM_NEON:STRING=on"), arch == "arm64");
            assert!(matches!(r.steps.last().unwrap(), InstallStep::Run { command, .. } if command.program == "/bin/bash" && command.args[0].ends_with(".sh")));
            assert!(r.post_install_manual_steps.iter().any(|m| m.contains("xcode-select --install")));
            // Syntax-check the generated script (parse only, nothing runs).
            if let Ok(bash) = which::which("bash") {
                let f = t.path().join(format!("check-{arch}.sh"));
                std::fs::write(&f, sh).unwrap();
                let out = studio_proc::std_command(&bash).arg("-n").arg(&f).output().unwrap();
                assert!(out.status.success(), "{}\n{sh}", String::from_utf8_lossy(&out.stderr));
            }
        }
        let sdk = t.path().join("MacOSX.sdk");
        let (r, _) = mac_aseprite_recipe(&SourceBuildSpec { have_cmake: true, have_ninja: true, ..spec }, "arm64", Some(&sdk));
        assert!(!r.post_install_manual_steps.iter().any(|m| m.contains("xcode-select")));
        assert!(!r.steps.iter().any(|s| s.description().contains("Homebrew")));
    }
}
