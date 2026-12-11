//! Pinned installers for the publishing tools: **butler** (itch.io) and **steamcmd** (Steam).
//!
//! butler 15.32.0 — itch.io's broth channel URL is
//! `https://broth.itch.zone/butler/<channel>/<version>/archive/default` (307-redirects to a
//! short-lived signed mirror URL, so its bytes cannot be pinned by URL); the same release is
//! published as GitHub release assets with SHA-256 digests, which we pin. Verified Dec 2026 by
//! downloading every archive and hashing it (digests match the release metadata). Archive
//! layout: `<channel>/butler[.exe]` + 7-Zip libraries (`7z.dll`/`c7zip.dll` on Windows,
//! `7z.so`/`libc7zip.dylib` on macOS) that butler loads from its own folder.
//!
//! steamcmd — Valve's bootstrapper archives on `steamcdn-a.akamaihd.net/client/installer/`
//! (Windows `steamcmd.zip`, last modified 2013-12-06; macOS `steamcmd_osx.tar.gz`, last modified
//! 2020-04-02), pinned by SHA-256. steamcmd updates itself into its folder on first run. If
//! Valve replaces an archive the pin fails safely; get it from
//! <https://developer.valvesoftware.com/wiki/SteamCMD> and set its path instead.

use crate::install::{Command, InstallRecipe, InstallStep};
use crate::platform::Platform;
use std::path::{Path, PathBuf};

pub const BUTLER_VERSION: &str = "15.32.0";

/// (channel, archive SHA-256, files in the archive's `<channel>/` folder; the first is the executable).
const BUTLER: &[(&str, &str, &[&str])] = &[
    ("windows-amd64", "3b5b0ecbdc881fb5394a9094bce13dfcfc602e9c586224b44adc9f859eaf1222", &["butler.exe", "7z.dll", "c7zip.dll"]),
    ("darwin-arm64", "b1983cd1d0460cd39f8e6f1d6858c14f49ea0352ae34f0d40a56ffc30007399e", &["butler", "7z.so", "libc7zip.dylib"]),
    ("darwin-amd64", "fe7607c6227cd735231e4a7376b8148666d84fba63b9e9e6a5e313c5da70466c", &["butler", "7z.so", "libc7zip.dylib"]),
    ("linux-amd64", "5db7b053fc9b578b86ffaf3520a12b952eb95c9225171cc5720dfbc9fe4574b3", &["butler", "7z.so", "libc7zip.so"]),
];

const STEAMCMD_WINDOWS: (&str, &str) = ("https://steamcdn-a.akamaihd.net/client/installer/steamcmd.zip", "7669b170dee42db8ee2273775ed7dfb2d173bdba1b849f70d2c7b379290bce13");
const STEAMCMD_MACOS: (&str, &str) = ("https://steamcdn-a.akamaihd.net/client/installer/steamcmd_osx.tar.gz", "8ecc17c8988e5acadcc78e631c48490f76150f2dfaa6cf8d7b4b67b097bd753b");
const STEAMCMD_LINUX: (&str, &str) = ("https://steamcdn-a.akamaihd.net/client/installer/steamcmd_linux.tar.gz", "cebf0046bfd08cf45da6bc094ae47aa39ebf4155e5ede41373b579b8f1071e7c");

/// SHA-256 of the pinned butler archive for a channel (`linux-amd64` is what CI downloads).
pub fn butler_archive_sha256(channel: &str) -> Option<&'static str> {
    BUTLER.iter().find(|(c, ..)| *c == channel).map(|(_, sha, _)| *sha)
}

pub fn butler_channel(platform: Platform, arm64: bool) -> &'static str {
    match platform {
        Platform::Windows => "windows-amd64",
        Platform::MacOS if arm64 => "darwin-arm64",
        Platform::MacOS => "darwin-amd64",
        Platform::Linux => "linux-amd64",
    }
}

/// Where the installed butler lives: `<bin>/butler/butler[.exe]`.
pub fn butler_path(bin_dir: &Path, platform: Platform) -> PathBuf {
    bin_dir.join("butler").join(if platform == Platform::Windows { "butler.exe" } else { "butler" })
}

/// Where the installed steamcmd lives: `<bin>/steamcmd/steamcmd.exe` or `steamcmd.sh`.
pub fn steamcmd_path(bin_dir: &Path, platform: Platform) -> PathBuf {
    bin_dir.join("steamcmd").join(if platform == Platform::Windows { "steamcmd.exe" } else { "steamcmd.sh" })
}

/// Download butler (SHA-256 pinned) and extract it into `<bin>/butler/`.
pub fn butler_recipe(platform: Platform, arm64: bool, downloads: &Path, bin_dir: &Path) -> InstallRecipe {
    let channel = butler_channel(platform, arm64);
    let (_, sha, files) = BUTLER.iter().find(|(c, ..)| *c == channel).expect("pinned channel");
    let file_name = format!("butler-{BUTLER_VERSION}-{channel}.zip");
    let dest = bin_dir.join("butler");
    let mut steps = vec![InstallStep::DownloadVerified {
        url: format!("https://github.com/itchio/butler/releases/download/v{BUTLER_VERSION}/butler-{channel}.zip"),
        sha256: (*sha).into(),
        file_name: file_name.clone(),
        dest_dir: downloads.to_path_buf(),
    }];
    // one member per step: single files go into the folder (executable bit set on macOS/Linux)
    for f in files.iter() {
        steps.push(InstallStep::ExtractZip { archive: downloads.join(&file_name), include: vec![format!("{channel}/{f}")], strip_root: false, dest_dir: dest.clone() });
    }
    InstallRecipe {
        tool_id: "butler".into(),
        title: format!("butler {BUTLER_VERSION} (itch.io uploader)"),
        steps,
        requires_confirmation: true,
        unverified: false,
        post_install_manual_steps: vec![
            "Create an itch.io API key (itch.io → Settings → API keys) and save it as BUTLER_API_KEY in Toolchain → Secrets vault. It is only given to butler when you click Publish.".into(),
        ],
    }
}

/// Download steamcmd (SHA-256 pinned) into `<bin>/steamcmd/`.
pub fn steamcmd_recipe(platform: Platform, downloads: &Path, bin_dir: &Path) -> InstallRecipe {
    let dest = bin_dir.join("steamcmd");
    let steps = match platform {
        Platform::Windows => vec![
            InstallStep::DownloadVerified { url: STEAMCMD_WINDOWS.0.into(), sha256: STEAMCMD_WINDOWS.1.into(), file_name: "steamcmd.zip".into(), dest_dir: downloads.to_path_buf() },
            InstallStep::ExtractZip { archive: downloads.join("steamcmd.zip"), include: vec!["steamcmd.exe".into()], strip_root: false, dest_dir: dest.clone() },
        ],
        Platform::MacOS | Platform::Linux => {
            let (url, sha) = if platform == Platform::MacOS { STEAMCMD_MACOS } else { STEAMCMD_LINUX };
            let file = url.rsplit('/').next().unwrap_or("steamcmd.tar.gz").to_owned();
            vec![
                InstallStep::DownloadVerified { url: url.into(), sha256: sha.into(), file_name: file.clone(), dest_dir: downloads.to_path_buf() },
                InstallStep::CreateDir { path: dest.clone() },
                InstallStep::Run {
                    description: format!("Extract {file} into {}", crate::display_path(&dest)),
                    command: Command::new("/usr/bin/tar", ["-xzf".to_string(), crate::display_path(&downloads.join(&file)), "-C".into(), crate::display_path(&dest)]),
                },
            ]
        }
    };
    InstallRecipe {
        tool_id: "steamcmd".into(),
        title: "steamcmd (Steam uploader)".into(),
        steps,
        requires_confirmation: true,
        unverified: false,
        post_install_manual_steps: vec![
            "Save your Steam build account name as STEAM_USERNAME in Toolchain → Secrets vault. The password and Steam Guard code are asked for when you publish and are never stored.".into(),
            "steamcmd updates itself on its first run (a few minutes).".into(),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn butler_pins_every_platform() {
        for (p, arm, ch, exe) in [
            (Platform::Windows, false, "windows-amd64", "butler.exe"),
            (Platform::MacOS, true, "darwin-arm64", "butler"),
            (Platform::MacOS, false, "darwin-amd64", "butler"),
            (Platform::Linux, false, "linux-amd64", "butler"),
        ] {
            let r = butler_recipe(p, arm, Path::new("/dl"), Path::new("/bin"));
            let InstallStep::DownloadVerified { url, sha256, .. } = &r.steps[0] else { panic!() };
            assert_eq!(url, &format!("https://github.com/itchio/butler/releases/download/v15.32.0/butler-{ch}.zip"));
            assert_eq!(sha256.len(), 64);
            assert_eq!(r.steps.len(), 4, "download + executable + two 7-Zip libraries");
            let InstallStep::ExtractZip { include, dest_dir, .. } = &r.steps[1] else { panic!() };
            assert_eq!(include, &vec![format!("{ch}/{exe}")]);
            assert_eq!(dest_dir, &PathBuf::from("/bin/butler"));
            assert_eq!(butler_path(Path::new("/bin"), p), PathBuf::from("/bin/butler").join(exe));
            crate::install::validate_download(&r.steps[0]).unwrap();
        }
    }

    #[test]
    fn steamcmd_recipes() {
        let w = steamcmd_recipe(Platform::Windows, Path::new("/dl"), Path::new("/bin"));
        assert!(matches!(&w.steps[1], InstallStep::ExtractZip { include, .. } if include == &vec!["steamcmd.exe".to_string()]));
        let m = steamcmd_recipe(Platform::MacOS, Path::new("/dl"), Path::new("/bin"));
        assert!(matches!(&m.steps[0], InstallStep::DownloadVerified { url, .. } if url.ends_with("steamcmd_osx.tar.gz")));
        assert!(matches!(&m.steps[2], InstallStep::Run { command, .. } if command.program == "/usr/bin/tar" && command.args[0] == "-xzf"));
        for r in [&w, &m] {
            crate::install::validate_download(&r.steps[0]).unwrap();
        }
        assert_eq!(steamcmd_path(Path::new("/bin"), Platform::MacOS), PathBuf::from("/bin/steamcmd/steamcmd.sh"));
    }
}
