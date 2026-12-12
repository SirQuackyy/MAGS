//! Drives `architecture_check`, `architecture_rules`, `coverage_map`, `coverage_gaps` and
//! `tests_generate` through the real `gamedev-studio-mcp` binary.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

struct Mcp {
    child: std::process::Child,
    out: BufReader<std::process::ChildStdout>,
    id: i64,
}

impl Mcp {
    fn start(project: &std::path::Path, role: &str) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_gamedev-studio-mcp"))
            .args(["--project", project.to_str().unwrap(), "--role", role])
            .env("HOME", project)
            .env("XDG_CONFIG_HOME", project.join(".cfg"))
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

    fn tool(&mut self, name: &str, args: Value) -> Value {
        let r = self.rpc("tools/call", json!({"name": name, "arguments": args}))["result"].clone();
        let t = r["content"][0]["text"].as_str().unwrap_or_default().to_owned();
        serde_json::from_str(&t).unwrap_or(json!({"error": t, "isError": r["isError"]}))
    }

    fn names(&mut self) -> Vec<String> {
        self.rpc("tools/list", json!({}))["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_owned()).collect()
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

fn write(root: &std::path::Path, rel: &str, body: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
}

#[test]
fn guardrail_and_coverage_tools() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, "Assets/_Project/Scripts/UI/Hud.cs", "namespace Game.UI { public class Hud { } }");
    write(root, "Assets/_Project/Scripts/Gameplay/Player.cs", "namespace Game.Gameplay { public class Player { Hud hud; public void Jump() { if (true) { } } } }");
    write(root, "Assets/_Project/Tests/EditMode/T.asmdef", r#"{"name":"Game.Tests.EditMode","includePlatforms":["Editor"],"defineConstraints":["UNITY_INCLUDE_TESTS"]}"#);
    write(root, "Assets/_Project/Tests/EditMode/HudTests.cs", "public class HudTests { [NUnit.Framework.Test] public void Shows() { var h = new Hud(); } }");

    let mut qa = Mcp::start(root, "qa-telemetry");
    let names = qa.names();
    for t in ["architecture_check", "architecture_rules", "coverage_map", "coverage_gaps", "tests_generate"] {
        assert!(names.contains(&t.to_string()), "{t} listed for QA");
    }
    // no rules yet: a clear message, and a suggestion is available
    assert!(qa.tool("architecture_check", json!({}))["message"].as_str().unwrap().contains("no architecture rules"));
    let sug = qa.tool("architecture_rules", json!({"action": "suggest"}));
    assert_eq!(sug["saved"], false);
    assert!(sug["toml"].as_str().unwrap().contains("[[layer]]"));

    // the user saves the clean-layers preset in the project root
    studio_core::code_health::guardrails::preset("clean-layers").unwrap().save(root).unwrap();
    let r = qa.tool("architecture_check", json!({"paths": ["Assets/_Project/Scripts/Gameplay/"]}));
    assert_eq!(r["blocking"], 1, "{r}");
    assert_eq!(r["violations"][0]["rule"], "layer-dependency");
    assert!(qa.tool("architecture_rules", json!({"action": "get"}))["summary"].as_str().unwrap().contains("ARCHITECTURE RULES"));

    let map = qa.tool("coverage_map", json!({}));
    assert_eq!(map["staticReferenceCoverage"]["types"], "1/2 (50%)", "{map}");
    let gaps = qa.tool("coverage_gaps", json!({"top": 5}));
    assert_eq!(gaps["gaps"][0]["type"], "Player");

    let q = qa.tool("tests_generate", json!({"types": ["Player"], "note": "jump edge cases"}));
    assert_eq!(q["queued"], true, "{q}");
    let db = studio_core::db::Db::open(&root.join(".gamedev-studio/studio.db")).unwrap();
    let item = db.backlog_items().unwrap().into_iter().find(|b| b.prompt.starts_with("tests-generate:")).unwrap();
    assert_eq!(studio_core::coverage::tasks::backlog_marker(&item.prompt), Some(vec!["Player".to_string()]));
    assert!(item.labels.contains(&"tests".to_string()));
    let bad = qa.tool("tests_generate", json!({"types": ["Nope"]}));
    assert!(bad["error"].as_str().unwrap_or_default().contains("not in the coverage map"), "{bad}");

    // asset roles do not get these tools
    let mut audio = Mcp::start(root, "audio-sound");
    assert!(!audio.names().contains(&"architecture_check".to_string()));
}
