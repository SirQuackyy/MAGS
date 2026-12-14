//! Install the same upstream JS + WASM runtime on all desktops. Launch the
//! managed entry points with absolute Node paths, including on Windows where
//! npm's .cmd shims cannot be used as ordinary stdio executables.
use crate::{Command, InstallRecipe, InstallStep, ScanEnv};
use std::path::{Path, PathBuf};

pub(crate) const SOURCE: &str = "https://github.com/wrong-nebula/sculta";
const REV: &str = "ad920b892b0e4db71b7876c4367418a1d02ffeca";
const HASH: &str = "1aaa7e0e3688a60483e808d12e9f68effbcbc015e4629430c38b4b8394e443ad";
const FILES: &[&str] = &[
    "LICENSE", "package.json", "wasm/sculta.wasm", "grammar/sculta_pipe.gbnf",
    "bin/sculta.mjs", "bin/sculta-mcp.mjs", "bin/blend-bridge.mjs",
    "lib/index.mjs", "lib/edge.mjs", "lib/workerd.mjs", "lib/index.d.ts", "lib/wasm.d.ts",
];

fn root(env: &ScanEnv) -> Option<PathBuf> {
    Some(env.studio_home.as_ref()?.join("tools/sculta").join(REV))
}

pub(crate) fn recipe(env: &ScanEnv) -> Option<InstallRecipe> {
    let node = env.which(&["node"])?;
    let dest = root(env)?;
    Some(InstallRecipe {
        tool_id: "sculta".into(),
        title: "Sculta 0.4.6 (CLI and MCP)".into(),
        steps: vec![
            InstallStep::Run {
                description: "Check Node.js 18 or newer".into(),
                command: Command::new(crate::display_path(&node), [
                    "-e", "if (Number(process.versions.node.split('.')[0]) < 18) throw Error('Node.js 18+ required')",
                ]),
            },
            InstallStep::FetchVerifiedTree {
                url: format!("https://codeload.github.com/wrong-nebula/sculta/zip/{REV}"),
                subdir: String::new(),
                include: FILES.iter().map(|s| s.to_string()).collect(),
                tree_sha256: HASH.into(),
                dest_dir: dest.clone(),
            },
            InstallStep::Run {
                description: "Check Sculta CLI and WASM engine".into(),
                command: Command::new(crate::display_path(&node), [
                    crate::display_path(&dest.join("bin/sculta.mjs")), "spec".into(),
                ]),
            },
        ],
        requires_confirmation: true,
        unverified: false,
        post_install_manual_steps: vec!["Rescan tools and regenerate project MCP configuration for the 3D roles.".into()],
    })
}

pub(crate) fn managed_cli(env: &ScanEnv) -> Option<PathBuf> {
    let dir = root(env)?;
    let mut files = Vec::new();
    for &name in FILES {
        let file = dir.join(name);
        let meta = file.symlink_metadata().ok()?;
        if !meta.is_file() || meta.len() > 4 * 1024 * 1024 { return None; }
        files.push((name.to_owned(), std::fs::read(file).ok()?));
    }
    (crate::tree_hash(&files) == HASH).then(|| dir.join("bin/sculta.mjs"))
}

pub(crate) fn managed_server(cli: &Path) -> Option<PathBuf> {
    cli.ends_with(Path::new(REV).join("bin/sculta.mjs")).then(|| cli.with_file_name("sculta-mcp.mjs"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{recipe_for_env, Platform, ToolchainConfig};

    #[test]
    fn pinned_on_all_platforms_without_npm_or_shell_scripts() {
        let dir = tempfile::tempdir().unwrap();
        let mut env = crate::detect::mac_test_env(dir.path());
        let node = dir.path().join(if cfg!(windows) { "node.exe" } else { "node" });
        std::fs::write(&node, b"").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        env.extra_dirs.push(dir.path().into());
        for platform in [Platform::Windows, Platform::MacOS, Platform::Linux] {
            env.platform = platform;
            let r = recipe_for_env("sculta", &ToolchainConfig::default(), &env).unwrap();
            assert!(!r.unverified && r.requires_confirmation);
            let InstallStep::FetchVerifiedTree { url, tree_sha256, dest_dir, .. } = &r.steps[1] else { panic!() };
            assert!(url.starts_with("https://codeload.github.com/wrong-nebula/sculta/zip/"));
            assert!(url.ends_with(REV));
            assert_eq!(tree_sha256, HASH);
            for name in FILES {
                let path = dest_dir.join(name);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, b"modified").unwrap();
            }
            assert_eq!(managed_cli(&env), None);
            assert_eq!(managed_server(&dest_dir.join("bin/sculta.mjs")), Some(dest_dir.join("bin/sculta-mcp.mjs")));
        }
    }
}
