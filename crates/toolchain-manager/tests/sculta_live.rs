//! Opt-in installer check using the pinned upstream source. It never writes
//! into an existing installation or starts a user's project.
use toolchain_manager::*;

#[tokio::test]
#[ignore = "requires network, curl and Node.js 18+"]
async fn install_detect_and_start_the_verified_mcp_pair() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::Stdio;
    let temp = tempfile::tempdir().unwrap();
    let mut env = ScanEnv::from_process();
    env.studio_home = Some(temp.path().join("studio home"));
    let cfg = ToolchainConfig::default();
    let recipe = recipe_for_env("sculta", &cfg, &env).unwrap();
    let log = install(&recipe, &ProgressSink::noop()).await.unwrap();
    assert!(log.success, "{log:?}");
    let status = scan_with(None, &cfg, &env);
    let ctx = ConfigContext::from_status(temp.path(), temp.path().join("studio"), &status, &cfg);
    let server = ctx.sculta.unwrap();
    assert_eq!(server.command, status.path_of("node").unwrap());
    assert_eq!(server.args.len(), 1);
    assert!(server.args[0].ends_with("sculta-mcp.mjs"));
    let mut child = studio_proc::std_command(server.command)
        .args(server.args).current_dir(temp.path())
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(input, "{}", r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"mags","version":"1"}}}"#).unwrap();
    writeln!(input, "{}", r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).unwrap();
    writeln!(input, "{}", r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#).unwrap();
    drop(input);
    let replies = BufReader::new(child.stdout.take().unwrap()).lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(&line.unwrap()).unwrap())
        .collect::<Vec<_>>();
    assert!(child.wait().unwrap().success());
    let tools = replies.iter().find(|r| r["id"] == 2).unwrap()["result"]["tools"].as_array().unwrap();
    for name in ["eval", "inspect", "tx", "export"] {
        assert!(tools.iter().any(|t| t["name"] == name));
    }
}
