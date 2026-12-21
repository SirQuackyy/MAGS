//! Every child process spawned by MAGS goes through this crate.
//!
//! On Windows each command gets `CREATE_NO_WINDOW` (`0x08000000`) so console
//! windows never flash when the studio launches `codex.exe`, `Unity.exe`,
//! `sculta.exe`, `py.exe`, `gh.exe`, `glab.exe` or `ffmpeg.exe`.
//!
//! Do not call `std::process::Command::new` / `tokio::process::Command::new`
//! directly anywhere else in the workspace; use [`std_command`] or
//! [`tokio_command`].

use std::ffi::OsStr;
use std::path::PathBuf;

/// Apps started from Finder/Dock get a minimal PATH (/usr/bin:/bin:/usr/sbin:/sbin), so tools
/// from Homebrew (codex, git, node, unity CLI…), cargo and pipx/uv would not be found by any
/// child process. Prepend the standard locations once, before any thread starts.
#[cfg(target_os = "macos")]
pub fn extend_macos_path() {
    let mut dirs: Vec<std::path::PathBuf> = ["/opt/homebrew/bin", "/opt/homebrew/sbin", "/usr/local/bin"].iter().map(Into::into).collect();
    if let Some(h) = std::env::var_os("HOME").map(std::path::PathBuf::from) {
        dirs.push(h.join(".cargo/bin"));
        dirs.push(h.join(".local/bin"));
    }
    let current = std::env::var_os("PATH").unwrap_or_default();
    let existing: Vec<std::path::PathBuf> = std::env::split_paths(&current).collect();
    let add: Vec<_> = dirs.into_iter().filter(|d| d.is_dir() && !existing.contains(d)).collect();
    if let Ok(joined) = std::env::join_paths(add.into_iter().chain(existing)) {
        // SAFETY-equivalent: called first thing in main(), before any other thread exists.
        std::env::set_var("PATH", joined);
    }
}

/// `CREATE_NO_WINDOW` from `winbase.h`.
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Well-known external tools the studio drives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tool {
    Codex,
    Unity,
    Sculta,
    Python,
    Gh,
    Glab,
    Ffmpeg,
    Git,
    GitLfs,
}

impl Tool {
    /// Default executable name for the tool on the current platform.
    pub fn default_program(self) -> &'static str {
        #[cfg(windows)]
        {
            match self {
                Tool::Codex => "codex.exe",
                Tool::Unity => "Unity.exe",
                Tool::Sculta => "sculta.exe",
                Tool::Python => "py.exe",
                Tool::Gh => "gh.exe",
                Tool::Glab => "glab.exe",
                Tool::Ffmpeg => "ffmpeg.exe",
                Tool::Git => "git.exe",
                Tool::GitLfs => "git-lfs.exe",
            }
        }
        #[cfg(not(windows))]
        {
            match self {
                Tool::Codex => "codex",
                Tool::Unity => "Unity",
                Tool::Sculta => "sculta",
                Tool::Python => "python3",
                Tool::Gh => "gh",
                Tool::Glab => "glab",
                Tool::Ffmpeg => "ffmpeg",
                Tool::Git => "git",
                Tool::GitLfs => "git-lfs",
            }
        }
    }

    /// Resolve the tool: explicit override path first, then `PATH`.
    pub fn resolve(self, override_path: Option<&std::path::Path>) -> Option<PathBuf> {
        if let Some(p) = override_path {
            if p.is_file() {
                return Some(p.to_path_buf());
            }
            if let Ok(found) = which::which(p) {
                return Some(found);
            }
            return None;
        }
        let found = which::which(self.default_program()).ok()?;
        #[cfg(target_os = "macos")]
        if self == Self::Unity {
            // "Unity" and "unity" resolve to the same name on default APFS.
            let exe = found.canonicalize().ok()?;
            return exe.ends_with("Contents/MacOS/Unity").then_some(exe);
        }
        Some(found)
    }
}

/// A `std::process::Command` that never opens a console window on Windows.
pub fn std_command(program: impl AsRef<OsStr>) -> std::process::Command {
    #[allow(clippy::disallowed_methods)]
    let mut cmd = std::process::Command::new(program);
    hide_std(&mut cmd);
    cmd
}

/// A `tokio::process::Command` that never opens a console window on Windows,
/// and is killed when dropped so orphaned children never outlive the studio.
pub fn tokio_command(program: impl AsRef<OsStr>) -> tokio::process::Command {
    #[allow(clippy::disallowed_methods)]
    let mut cmd = tokio::process::Command::new(program);
    hide_tokio(&mut cmd);
    cmd.kill_on_drop(true);
    cmd
}

/// Apply `CREATE_NO_WINDOW` to an existing std command (no-op off Windows).
pub fn hide_std(cmd: &mut std::process::Command) -> &mut std::process::Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Apply `CREATE_NO_WINDOW` to an existing tokio command (no-op off Windows).
pub fn hide_tokio(cmd: &mut tokio::process::Command) -> &mut tokio::process::Command {
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flag_value_matches_winbase() {
        assert_eq!(CREATE_NO_WINDOW, 0x08000000);
    }

    #[test]
    fn std_command_runs() {
        let out = std_command(if cfg!(windows) { "cmd" } else { "true" })
            .args(if cfg!(windows) { vec!["/C", "exit 0"] } else { vec![] })
            .status()
            .unwrap();
        assert!(out.success());
    }
}

/// `ETXTBSY` ("Text file busy"): on Linux, exec fails while any process still has the program
/// open for writing — e.g. a tool that was just downloaded/extracted, or (in tests) a script
/// written a moment ago while another thread forked. It clears within milliseconds.
fn text_file_busy(e: &std::io::Error) -> bool {
    e.raw_os_error() == Some(26)
}

/// [`std::process::Command::spawn`] that retries a transient `ETXTBSY` (Linux) a few times.
pub fn spawn_std(cmd: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    let mut attempt = 0;
    loop {
        match cmd.spawn() {
            Err(e) if text_file_busy(&e) && attempt < 40 => {
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            r => return r,
        }
    }
}

/// [`tokio::process::Command::spawn`] that retries a transient `ETXTBSY` (Linux) a few times.
pub async fn spawn_tokio(cmd: &mut tokio::process::Command) -> std::io::Result<tokio::process::Child> {
    let mut attempt = 0;
    loop {
        match cmd.spawn() {
            Err(e) if text_file_busy(&e) && attempt < 40 => {
                attempt += 1;
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
            r => return r,
        }
    }
}
