//! Multiplayer (Netcode for GameObjects) support: Editor-matched package versions for the
//! `netcode` capability and the "Launch N instances" plan for local multi-instance tests.
//!
//! Versions were read from packages.unity.com and the Editors' bundled packages (Dec 2026):
//! NGO 1.15.x supports 2022.3, 2.x needs Unity 6000.0, 3.x needs 6000.7 (which bundles 3.2.1,
//! Unity Transport 6.7.0 and Multiplayer Play Mode 3.0.0). Multiplayer Play Mode 1.6 needs
//! 6000.0.48f1, 2.0 needs 6000.3; there is none for 2022.3. The Network Simulator lives in
//! com.unity.multiplayer.tools (1.1.x on 2022.3 with Unity Transport 2.x, 2.2.x on Unity 6).
//!
//! Every launched instance connects to / listens on 127.0.0.1 — the plan never widens the
//! listen address (that is only the game's own "Allow remote connections" setting).

use crate::capabilities::{CapabilitySettings, PackageReq};
use anyhow::{bail, Context, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const NGO: &str = "com.unity.netcode.gameobjects";
pub const TRANSPORT: &str = "com.unity.transport";
pub const MP_TOOLS: &str = "com.unity.multiplayer.tools";
pub const MP_PLAY_MODE: &str = "com.unity.multiplayer.playmode";
pub const DEFAULT_PORT: u16 = 7777;
pub const LOOPBACK: &str = "127.0.0.1";

/// `(major, minor, patch)` of `6000.0.48f1` / `2022.3.62f3`; `None` when unparseable.
pub fn editor_triplet(v: &str) -> Option<(u32, u32, u32)> {
    let mut it = v.split('.');
    let major = it.next()?.parse().ok()?;
    let minor = it.next()?.parse().ok()?;
    let patch = it.next().map(|p| p.chars().take_while(|c| c.is_ascii_digit()).collect::<String>()).and_then(|p| p.parse().ok()).unwrap_or(0);
    Some((major, minor, patch))
}

/// Unity packages for `[capabilities.netcode]` on this Editor. `bundled` (versions shipped
/// inside the Editor) wins. Options: `network_simulator` (adds Multiplayer Tools), `play_mode`
/// (adds Multiplayer Play Mode where the Editor supports it).
pub fn package_requirements(s: &CapabilitySettings, editor_version: Option<&str>, bundled: &BTreeMap<String, String>) -> Vec<PackageReq> {
    // Unknown editor: assume a current Unity 6 (same default as the other capabilities).
    let v = editor_version.and_then(editor_triplet).unwrap_or((6000, 0, 48));
    let unity6 = v.0 >= 6000;
    let mut out = vec![];
    let ngo = bundled.get(NGO).cloned().unwrap_or_else(|| {
        if v >= (6000, 7, 0) {
            "3.2.1"
        } else if unity6 {
            "2.14.0"
        } else {
            "1.15.1"
        }
        .to_owned()
    });
    out.push(PackageReq { name: NGO.into(), spec: ngo, why: "Netcode for GameObjects".into() });
    if s.bool_opt("network_simulator").unwrap_or(false) {
        if !unity6 {
            // the Network Simulator needs Unity Transport 2.x (NGO 1.15 defaults to 1.5)
            out.push(PackageReq { name: TRANSPORT.into(), spec: bundled.get(TRANSPORT).cloned().unwrap_or_else(|| "2.6.0".into()), why: "Unity Transport 2.x (needed by the Network Simulator)".into() });
        }
        let tools = bundled.get(MP_TOOLS).cloned().unwrap_or_else(|| if unity6 { "2.2.13" } else { "1.1.1" }.into());
        out.push(PackageReq { name: MP_TOOLS.into(), spec: tools, why: "Multiplayer Tools (Network Simulator: latency/jitter/loss presets)".into() });
    }
    if s.bool_opt("play_mode").unwrap_or(true) {
        let mppm = bundled.get(MP_PLAY_MODE).cloned().or_else(|| {
            if v >= (6000, 3, 0) {
                Some("2.0.2".into())
            } else if v >= (6000, 0, 48) {
                Some("1.6.3".into())
            } else if v >= (6000, 0, 22) {
                Some("1.3.3".into())
            } else {
                None
            }
        });
        if let Some(m) = mppm {
            out.push(PackageReq { name: MP_PLAY_MODE.into(), spec: m, why: "Multiplayer Play Mode (virtual players in the Editor)".into() });
        }
    }
    out
}

// ------------------------------------------------------------------ launch N instances

/// One process of a local multiplayer test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceSpec {
    pub index: usize,
    /// `host` for index 0, otherwise `client`.
    pub role: &'static str,
    pub args: Vec<String>,
    pub log: PathBuf,
}

/// Tiled window rect `(x, y, w, h)` for instance `i` of `n` (two columns, 960×540 each).
pub fn tile(i: usize, n: usize) -> (i32, i32, i32, i32) {
    let cols = if n <= 1 { 1 } else { 2 };
    let (w, h) = (960, 540);
    let (c, r) = ((i % cols) as i32, (i / cols) as i32);
    (c * w, r * (h + 32), w, h)
}

/// Arguments for a host (instance 0) and `clients` clients, all on 127.0.0.1:`port`, logging to
/// `<log_dir>/instance-<i>.log`. Read by the multiplayer starter kit's `MultiplayerArgs`.
pub fn launch_plan(clients: usize, port: u16, log_dir: &Path) -> Vec<InstanceSpec> {
    let n = clients + 1;
    (0..n)
        .map(|i| {
            let (x, y, w, h) = tile(i, n);
            let log = log_dir.join(format!("instance-{i}.log"));
            let mut args: Vec<String> = if i == 0 { vec!["-mpHost".into()] } else { vec!["-mpClient".into(), i.to_string()] };
            args.extend([
                "-mpAddress".into(),
                LOOPBACK.into(),
                "-mpPort".into(),
                port.to_string(),
                "-mpWindow".into(),
                format!("{x},{y},{w},{h}"),
                "-screen-fullscreen".into(),
                "0".into(),
                "-screen-width".into(),
                w.to_string(),
                "-screen-height".into(),
                h.to_string(),
                "-logFile".into(),
                log.to_string_lossy().into_owned(),
            ]);
            InstanceSpec { index: i, role: if i == 0 { "host" } else { "client" }, args, log }
        })
        .collect()
}

/// Where launched instances write their logs (import them on the Crashes tab).
pub fn instance_log_dir(project_root: &Path) -> PathBuf {
    project_root.join("Logs").join("Multiplayer")
}

/// Start the plan: the first instance hosts, the rest join it. macOS `.app` bundles are started
/// with `open -n` (a new instance each time). Returns the plan that was launched.
pub fn launch_instances(player: &Path, clients: usize, project_root: &Path) -> Result<Vec<InstanceSpec>> {
    if !(1..=7).contains(&clients) {
        bail!("launch 1 to 7 clients next to the host");
    }
    if !player.exists() {
        bail!("{} not found — build the game first", player.display());
    }
    let dir = instance_log_dir(project_root);
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let plan = launch_plan(clients, DEFAULT_PORT, &dir);
    for (k, spec) in plan.iter().enumerate() {
        let mut cmd = if player.extension().is_some_and(|e| e == "app") {
            let mut c = studio_proc::std_command("/usr/bin/open");
            c.arg("-n").arg(player).arg("--args").args(&spec.args);
            c
        } else {
            let mut c = studio_proc::std_command(player);
            c.args(&spec.args).current_dir(player.parent().unwrap_or(Path::new(".")));
            c
        };
        cmd.spawn().with_context(|| format!("starting instance {} ({})", spec.index, spec.role))?;
        if k == 0 {
            // give the host a head start so clients do not time out connecting
            std::thread::sleep(std::time::Duration::from_millis(1500));
        }
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(sim: bool, play: bool) -> CapabilitySettings {
        let mut s = CapabilitySettings::default();
        s.options.insert("network_simulator".into(), toml::Value::Boolean(sim));
        s.options.insert("play_mode".into(), toml::Value::Boolean(play));
        s
    }

    fn names(r: &[PackageReq]) -> Vec<(String, String)> {
        r.iter().map(|p| (p.name.clone(), p.spec.clone())).collect()
    }

    #[test]
    fn versions_follow_the_editor() {
        let none = BTreeMap::new();
        let r22 = names(&package_requirements(&settings(true, true), Some("2022.3.62f3"), &none));
        assert_eq!(r22, vec![(NGO.into(), "1.15.1".into()), (TRANSPORT.into(), "2.6.0".into()), (MP_TOOLS.into(), "1.1.1".into())]);
        let r60 = names(&package_requirements(&settings(false, true), Some("6000.0.30f1"), &none));
        assert_eq!(r60, vec![(NGO.into(), "2.14.0".into()), (MP_PLAY_MODE.into(), "1.3.3".into())]);
        let r63 = names(&package_requirements(&settings(true, true), Some("6000.3.30f1"), &none));
        assert_eq!(r63, vec![(NGO.into(), "2.14.0".into()), (MP_TOOLS.into(), "2.2.13".into()), (MP_PLAY_MODE.into(), "2.0.2".into())]);
        // 6000.7 bundles NGO + Multiplayer Play Mode: the Editor's versions win
        let bundled: BTreeMap<String, String> = [(NGO.to_string(), "3.2.1".to_string()), (MP_PLAY_MODE.to_string(), "3.0.0".to_string()), (TRANSPORT.to_string(), "6.7.0".to_string())].into();
        let r67 = names(&package_requirements(&settings(false, true), Some("6000.7.0f1"), &bundled));
        assert_eq!(r67, vec![(NGO.into(), "3.2.1".into()), (MP_PLAY_MODE.into(), "3.0.0".into())]);
        assert_eq!(names(&package_requirements(&settings(false, false), Some("6000.7.0f1"), &none)), vec![(NGO.into(), "3.2.1".into())]);
        assert_eq!(editor_triplet("6000.0.48f1"), Some((6000, 0, 48)));
        assert_eq!(editor_triplet("junk"), None);
    }

    #[test]
    fn launch_plan_is_loopback_host_plus_clients() {
        let plan = launch_plan(2, 7777, Path::new("/p/Logs/Multiplayer"));
        assert_eq!(plan.len(), 3);
        assert_eq!(plan[0].role, "host");
        assert_eq!(&plan[0].args[..1], &["-mpHost".to_string()]);
        assert_eq!(&plan[2].args[..2], &["-mpClient".to_string(), "2".to_string()]);
        for p in &plan {
            let i = p.args.iter().position(|a| a == "-mpAddress").unwrap();
            assert_eq!(p.args[i + 1], "127.0.0.1");
            assert!(!p.args.iter().any(|a| a.contains("0.0.0.0")));
            assert!(p.args.iter().any(|a| a.ends_with(&format!("instance-{}.log", p.index))));
        }
        assert_eq!(tile(0, 3), (0, 0, 960, 540));
        assert_eq!(tile(1, 3), (960, 0, 960, 540));
        assert_eq!(tile(2, 3), (0, 572, 960, 540));
        assert!(launch_instances(Path::new("/nope/Game.exe"), 1, Path::new("/tmp")).is_err());
        assert!(launch_instances(Path::new("/nope/Game.exe"), 0, Path::new("/tmp")).is_err());
    }
}
