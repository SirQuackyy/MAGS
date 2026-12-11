//! The Doctor's MCP check against the real `gamedev-studio-mcp` binary.

use studio_core::doctor::{check_mcp, Status};

#[tokio::test]
async fn doctor_mcp_check_passes_against_the_real_binary() {
    let cfg = tempfile::tempdir().unwrap();
    // isolate the global config / log dirs the server reads and writes
    let env: Vec<(String, String)> = [
        ("HOME", cfg.path().to_path_buf()),
        ("XDG_CONFIG_HOME", cfg.path().join(".cfg")),
        ("XDG_DATA_HOME", cfg.path().join(".data")),
        ("APPDATA", cfg.path().join(".cfg")),
        ("LOCALAPPDATA", cfg.path().join(".data")),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_string_lossy().into_owned()))
    .collect();
    let exe = std::path::Path::new(env!("CARGO_BIN_EXE_gamedev-studio-mcp"));
    let out = check_mcp(exe, &env).await;
    assert_eq!(out.status, Status::Pass, "{out:?}");
    assert!(out.detail.contains(env!("CARGO_PKG_VERSION")) && out.detail.contains("QA tools"), "{}", out.detail);
}

#[cfg(unix)]
#[tokio::test]
async fn doctor_mcp_check_fails_for_a_non_mcp_binary() {
    // an executable that is not an MCP server (prints its args and exits): fail, don't hang
    let out = tokio::time::timeout(std::time::Duration::from_secs(20), check_mcp(std::path::Path::new("/bin/echo"), &[])).await.expect("no hang");
    assert_eq!(out.status, Status::Fail, "{out:?}");
}
