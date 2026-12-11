//! Every child process spawned by GameDev Agent Studio goes through this crate.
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
        which::which(self.default_program()).ok()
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
