//! Live health poller for the left rail: Unity bridge heartbeat, Blender MCP
//! add-on socket (client-side connect probe to loopback only), Sculta, Codex.

use crate::unity::UnityBridge;
use serde::Serialize;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Probe {
    Online,
    Offline,
    Missing,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProbeResult {
    pub name: &'static str,
    pub state: Probe,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct HealthSnapshot {
    pub ts: i64,
    pub probes: Vec<ProbeResult>,
}

impl HealthSnapshot {
    pub fn get(&self, name: &str) -> Option<&ProbeResult> {
        self.probes.iter().find(|p| p.name == name)
    }
}

#[derive(Debug, Clone)]
pub struct HealthTargets {
    pub unity_project: PathBuf,
    pub blender_host: String,
    pub blender_port: u16,
    pub sculta: Option<PathBuf>,
    pub codex: Option<PathBuf>,
}

/// TCP connect probe. Refuses anything but loopback.
pub async fn tcp_probe(host: &str, port: u16, timeout: Duration) -> Probe {
    let ip: IpAddr = match host {
        "localhost" => IpAddr::from([127, 0, 0, 1]),
        h => match h.parse() {
            Ok(ip) => ip,
            Err(_) => return Probe::Unknown,
        },
    };
    if !ip.is_loopback() {
        return Probe::Unknown;
    }
    match tokio::time::timeout(timeout, tokio::net::TcpStream::connect(SocketAddr::new(ip, port))).await {
        Ok(Ok(_s)) => Probe::Online,
        _ => Probe::Offline,
    }
}

pub async fn snapshot(t: &HealthTargets) -> HealthSnapshot {
    let bridge = UnityBridge::new(&t.unity_project, None);
    let bundled = crate::unity_meta::bundled_bridge_version();
    let installed = crate::unity_meta::installed_bridge_version(&t.unity_project);
    let outdated = match (&bundled, &installed) {
        (Some(b), Some(i)) if b != i => format!(" · bridge {i} → update to {b} available"),
        _ => String::new(),
    };
    let unity = match (bridge.package_installed(), bridge.heartbeat()) {
        (false, _) => ProbeResult { name: "unity", state: Probe::Missing, detail: "com.studio.agentbridge not installed".into() },
        (true, Some(hb)) if bridge.is_online() => ProbeResult {
            name: "unity",
            state: Probe::Online,
            detail: format!(
                "Unity {}{}{}{outdated}",
                hb.unity_version,
                if hb.is_playing { " · playing" } else { "" },
                if hb.is_compiling { " · compiling" } else { "" }
            ),
        },
        (true, _) if bridge.is_busy() => ProbeResult { name: "unity", state: Probe::Online, detail: format!("Editor busy (compiling / importing){outdated}") },
        (true, _) => ProbeResult { name: "unity", state: Probe::Offline, detail: format!("Editor not open on this project — click Open in Unity (batch mode still works){outdated}") },
    };
    let blender_state = tcp_probe(&t.blender_host, t.blender_port, Duration::from_millis(250)).await;
    let blender = ProbeResult {
        name: "blender",
        state: blender_state,
        detail: match blender_state {
            Probe::Online => format!("MCP add-on listening on {}:{}", t.blender_host, t.blender_port),
            _ => format!("start Blender and click Connect in the MCP panel (port {})", t.blender_port),
        },
    };
    let sculta = match studio_proc::Tool::Sculta.resolve(t.sculta.as_deref()) {
        Some(p) => ProbeResult { name: "sculta", state: Probe::Online, detail: p.display().to_string() },
        None => ProbeResult { name: "sculta", state: Probe::Missing, detail: "sculta not found".into() },
    };
    let codex = match studio_proc::Tool::Codex.resolve(t.codex.as_deref()) {
        Some(p) => ProbeResult { name: "codex", state: Probe::Online, detail: p.display().to_string() },
        None => ProbeResult { name: "codex", state: Probe::Missing, detail: "install Codex CLI and run `codex login`".into() },
    };
    HealthSnapshot { ts: crate::db::now_ms(), probes: vec![unity, blender, sculta, codex] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn loopback_probe_only() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        assert_eq!(tcp_probe("127.0.0.1", port, Duration::from_millis(200)).await, Probe::Online);
        drop(l);
        assert_eq!(tcp_probe("10.0.0.1", 9876, Duration::from_millis(50)).await, Probe::Unknown);
    }
}
