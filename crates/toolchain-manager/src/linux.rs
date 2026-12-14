//! Linux desktop dependencies. Only fixed package names and absolute system
//! executables can enter the privileged step. Never use a project's PATH,
//! configuration or a shell to construct an administrator command.
use crate::install::{Command, InstallRecipe, InstallStep};
use std::path::Path;

#[derive(Clone, Copy)]
enum Manager {
    Apt,
    Dnf,
    Pacman,
}

impl Manager {
    fn program(self) -> &'static str {
        match self {
            Self::Apt => "/usr/bin/apt-get",
            Self::Dnf => "/usr/bin/dnf",
            Self::Pacman => "/usr/bin/pacman",
        }
    }

    fn packages(self, tool: &str) -> Option<&'static [&'static str]> {
        Some(match (tool, self) {
            ("git", _) => &["git"],
            ("git-lfs", _) => &["git-lfs"],
            ("node", _) => &["nodejs"],
            ("blender", _) => &["blender"],
            ("ffmpeg", Self::Dnf) => &["ffmpeg-free"],
            ("ffmpeg", _) => &["ffmpeg"],
            ("py", Self::Apt) => &["python3", "python3-venv"],
            ("py", Self::Dnf) => &["python3", "python3-pip"],
            ("py", Self::Pacman) => &["python", "python-pip"],
            ("gh", Self::Pacman) => &["github-cli"],
            ("gh", _) => &["gh"],
            ("imagemagick", Self::Dnf) => &["ImageMagick"],
            ("imagemagick", _) => &["imagemagick"],
            ("cmake", _) => &["cmake"],
            ("ninja", Self::Pacman) => &["ninja"],
            ("ninja", _) => &["ninja-build"],
            _ => return None,
        })
    }

    fn install(self, tool: &str, title: &str) -> Option<InstallRecipe> {
        let packages = self.packages(tool)?;
        let mut args = vec![self.program()];
        args.extend_from_slice(match self {
            Self::Apt => &["-y", "--no-remove", "install"],
            Self::Dnf => &["-y", "install"],
            Self::Pacman => &["-S", "--needed", "--noconfirm"],
        });
        args.extend_from_slice(packages);
        let mut steps = vec![InstallStep::Run {
            description: format!("Install {} with system authorization", packages.join(", ")),
            command: Command::new("/usr/bin/pkexec", args),
        }];
        if tool == "git-lfs" {
            steps.push(InstallStep::Run {
                description: "Enable Git LFS for your user".into(),
                command: Command::new("/usr/bin/git", ["lfs", "install", "--skip-repo"]),
            });
        }
        Some(InstallRecipe {
            tool_id: tool.into(),
            title: title.into(),
            steps,
            requires_confirmation: true,
            unverified: false,
            post_install_manual_steps: vec![],
        })
    }
}

fn detect(available: impl Fn(&str) -> bool) -> Option<Manager> {
    if !available("/usr/bin/pkexec") {
        return None;
    }
    let mut managers = [Manager::Apt, Manager::Dnf, Manager::Pacman]
        .into_iter()
        .filter(|m| available(m.program()));
    let manager = managers.next()?;
    // A foreign package manager may be present on development machines.
    managers.next().is_none().then_some(manager)
}

pub(crate) fn recipe(tool: &str, title: &str) -> Option<InstallRecipe> {
    detect(|p| Path::new(p).is_file())?.install(tool, title)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_or_ambiguous_system_does_not_guess() {
        assert!(detect(|_| false).is_none());
        assert!(detect(|p| p.ends_with("apt-get")).is_none());
        assert!(detect(|_| true).is_none());
        assert!(detect(|p| p.ends_with("pkexec") || p.ends_with("dnf")).is_some());
    }

    #[test]
    fn packages_are_fixed_and_privilege_is_limited_to_installation() {
        for manager in [Manager::Apt, Manager::Dnf, Manager::Pacman] {
            for invalid in ["--help", "git; true", "unity-hub", "unknown", "codex"] {
                assert!(manager.install(invalid, invalid).is_none());
            }
            for tool in ["py", "git", "git-lfs", "ffmpeg", "blender", "gh"] {
                let plan = manager.install(tool, "arbitrary label").unwrap();
                assert!(plan.requires_confirmation);
                let InstallStep::Run { command, .. } = &plan.steps[0] else {
                    panic!()
                };
                assert_eq!(command.program, "/usr/bin/pkexec");
                assert_eq!(command.args[0], manager.program());
                assert!(!command.args.iter().any(|s| s.contains("label")));
                if tool == "git-lfs" {
                    let InstallStep::Run { command, .. } = &plan.steps[1] else {
                        panic!()
                    };
                    assert_eq!(command.program, "/usr/bin/git");
                    assert_eq!(command.args, ["lfs", "install", "--skip-repo"]);
                }
            }
        }
    }
}
