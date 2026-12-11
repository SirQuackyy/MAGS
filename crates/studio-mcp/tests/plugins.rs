//! Plugin tools through the real `gamedev-studio-mcp` binary: listing per role/persona,
//! a real child-process round trip, and consent gating. The plugin command is this test
//! binary itself (re-run with a marker argument), so the test works on Windows CI too.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

const CHILD: &str = "GDS_MCP_PLUGIN_CHILD_MARKER";

/// With the marker this process is the plugin command: echo the JSON arguments back.
#[test]
fn plugin_child() {
    if !std::env::args().any(|a| a == CHILD) {
        return;
    }
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    let v = json!({"echo": serde_json::from_str::<Value>(&input).unwrap_or(Value::Null), "role": std::env::var("STUDIO_AGENT_ROLE").ok(), "persona": std::env::var("STUDIO_PERSONA").ok()});
    let mut o = std::io::stdout();
    let _ = writeln!(o, "\n{v}");
    let _ = o.flush();
    std::process::exit(0);
}

struct Mcp {
    child: std::process::Child,
    out: BufReader<std::process::ChildStdout>,
    id: i64,
}

impl Mcp {
    fn start(project: &Path, role: &str, persona: Option<&str>) -> Self {
        let mut args = vec!["--project".to_string(), project.to_string_lossy().into_owned(), "--role".into(), role.into(), "--idea".into(), "idea-0001-x".into()];
        if let Some(p) = persona {
            args.push("--persona".into());
            args.push(p.into());
        }
        let mut child = Command::new(env!("CARGO_BIN_EXE_gamedev-studio-mcp"))
            .args(&args)
            .env("HOME", project)
            .env("XDG_CONFIG_HOME", project.join(".cfg"))
            .env("XDG_DATA_HOME", project.join(".data"))
            .env("APPDATA", project.join(".cfg"))
            .env("LOCALAPPDATA", project.join(".data"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let mut m = Self { child, out, id: 0 };
        m.rpc("initialize", json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}));
        m
    }
    fn rpc(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let msg = json!({"jsonrpc":"2.0","id":self.id,"method":method,"params":params});
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
        loop {
            let mut line = String::new();
            self.out.read_line(&mut line).unwrap();
            let v: Value = serde_json::from_str(&line).unwrap();
            if v["id"] == self.id {
                return v;
            }
        }
    }
    fn tool_names(&mut self) -> Vec<String> {
        self.rpc("tools/list", json!({}))["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_owned()).collect()
    }
    fn tool(&mut self, name: &str, args: Value) -> Value {
        self.rpc("tools/call", json!({"name": name, "arguments": args}))["result"].clone()
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

fn argv_toml() -> String {
    let exe = std::env::current_exe().unwrap().to_string_lossy().into_owned();
    let v = [exe, "plugin_child".into(), "--exact".into(), "--nocapture".into(), "--test-threads=1".into(), CHILD.into()];
    format!("[{}]", v.iter().map(|a| toml::Value::String(a.clone()).to_string()).collect::<Vec<_>>().join(", "))
}

fn setup(root: &Path, consent: bool) {
    let dir = root.join(".gamedev-agent/plugins/echo-tools");
    std::fs::create_dir_all(dir.join("roles")).unwrap();
    std::fs::write(dir.join("roles/reviewer.md"), "Review the diff.").unwrap();
    std::fs::write(
        dir.join("plugin.toml"),
        format!(
            r#"name = "echo-tools"
[[tool]]
name = "echo_args"
description = "Echo the arguments"
command = {}
roles = ["unity-systems"]

[[role]]
id = "reviewer"
title = "Reviewer"
base = "qa-telemetry"
agent_md = "roles/reviewer.md"
tools = ["echo_args", "unity_console"]
worktree = false
"#,
            argv_toml()
        ),
    )
    .unwrap();
    std::fs::write(root.join(".gamedev-agent/project.toml"), "[plugins]\nenabled = [\"echo-tools\"]\n").unwrap();
    let hash = studio_core::plugins::content_hash(&dir).unwrap();
    let cfg_dir = root.join(".cfg/gamedev-studio");
    std::fs::create_dir_all(&cfg_dir).unwrap();
    let value = if consent { hash } else { "0".repeat(64) };
    std::fs::write(cfg_dir.join("config.toml"), format!("[plugin_consent]\n\"echo-tools\" = \"{value}\"\n")).unwrap();
}

#[test]
fn plugin_tool_listed_called_and_scoped() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    setup(root, true);

    let mut m = Mcp::start(root, "unity-systems", None);
    let names = m.tool_names();
    assert!(names.contains(&"echo_args".to_string()), "{names:?}");
    assert!(names.contains(&"unity_run_tests".to_string()));
    let r = m.tool("echo_args", json!({"paths": ["Assets/_Project/Scripts/A.cs"]}));
    assert_eq!(r["isError"], false, "{r}");
    assert_eq!(r["structuredContent"]["echo"]["paths"][0], "Assets/_Project/Scripts/A.cs");
    assert_eq!(r["structuredContent"]["role"], "unity-systems");
    drop(m);

    // other roles don't see it
    let mut m = Mcp::start(root, "audio-sound", None);
    assert!(!m.tool_names().contains(&"echo_args".to_string()));
    assert_eq!(m.tool("echo_args", json!({}))["isError"], true);
    drop(m);

    // the persona sees its listed tools only (built-ins narrowed, common tools kept)
    let mut m = Mcp::start(root, "qa-telemetry", Some("echo-tools/reviewer"));
    let names = m.tool_names();
    assert!(names.contains(&"echo_args".to_string()), "{names:?}");
    assert!(names.contains(&"unity_console".to_string()));
    assert!(names.contains(&"memory_append".to_string()));
    assert!(!names.contains(&"unity_run_tests".to_string()), "{names:?}");
    let denied = m.tool("unity_run_tests", json!({"mode": "EditMode"}));
    assert_eq!(denied["isError"], true);
    assert!(denied["content"][0]["text"].as_str().unwrap().contains("plugin role"));
    let r = m.tool("echo_args", json!({}));
    assert_eq!(r["structuredContent"]["persona"], "echo-tools/reviewer", "{r}");
}

#[test]
fn plugin_without_matching_consent_is_inactive() {
    let d = tempfile::tempdir().unwrap();
    setup(d.path(), false);
    let mut m = Mcp::start(d.path(), "unity-systems", None);
    assert!(!m.tool_names().contains(&"echo_args".to_string()));
    let r = m.tool("echo_args", json!({}));
    assert_eq!(r["isError"], true);
}
