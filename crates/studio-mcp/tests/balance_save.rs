//! Drives `balance_simulate`, `data_table`, `save_schema_snapshot` and `save_migration_scaffold`
//! through the real `gamedev-studio-mcp` binary (Unity bridge offline → static reads).

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

struct Mcp {
    child: std::process::Child,
    out: BufReader<std::process::ChildStdout>,
    id: i64,
}

impl Mcp {
    fn start(project: &std::path::Path, role: &str, idea: &str) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_gamedev-studio-mcp"))
            .args(["--project", project.to_str().unwrap(), "--role", role, "--idea", idea])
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
        let init = m.rpc("initialize", json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}));
        assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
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
        self.rpc("tools/call", json!({"name": name, "arguments": args}))["result"].clone()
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

fn text(r: &Value) -> String {
    r["content"][0]["text"].as_str().unwrap_or_default().to_owned()
}

#[test]
fn balance_simulate_and_role_limits() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("Design/balance")).unwrap();
    std::fs::write(root.join("Design/balance/core.toml"), studio_core::balance::STARTER_MODEL).unwrap();
    let mut idea = Mcp::start(root, "ideation-generalist", "idea-0001-econ");
    let names = idea.names();
    assert!(names.contains(&"balance_simulate".to_string()) && names.contains(&"data_table".to_string()));
    assert!(!names.contains(&"save_migration_scaffold".to_string()));

    let r = idea.tool("balance_simulate", json!({"players": 100, "sessions": 40, "seed": 7, "maxPoints": 8}));
    assert_eq!(r["isError"], false, "{}", text(&r));
    let rep = &r["structuredContent"]["report"];
    assert_eq!(r["structuredContent"]["model"], "Design/balance/core.toml");
    assert_eq!(rep["level_by_session"].as_array().unwrap().len(), 8, "downsampled");
    assert_eq!(rep["level_by_session"][7]["session"], 40);
    assert_eq!(rep["players"], 100);
    // same seed → same numbers; overrides change them
    let again = idea.tool("balance_simulate", json!({"players": 100, "sessions": 40, "seed": 7, "maxPoints": 8}));
    assert_eq!(again["structuredContent"]["report"], *rep);
    let tuned = idea.tool("balance_simulate", json!({"players": 100, "sessions": 40, "seed": 7, "maxPoints": 8, "overrides": {"vars.growth": 2.2}}));
    assert_ne!(tuned["structuredContent"]["report"]["level_by_session"], rep["level_by_session"]);
    // errors are tool errors, not crashes
    let bad = idea.tool("balance_simulate", json!({"toml": "[progression]\nxp_to_next = \"level +\"\nxp_per_minute = 1\n"}));
    assert_eq!(bad["isError"], true);
    assert!(text(&bad).contains("xp_to_next"), "{}", text(&bad));
    assert_eq!(idea.tool("balance_simulate", json!({"model": "../outside.toml"}))["isError"], true);
    // ideation may export but never import
    let imp = idea.tool("data_table", json!({"action": "import", "path": "Design/balance/tables/A.csv"}));
    assert_eq!(imp["isError"], true);
    assert!(text(&imp).contains("unity-systems"), "{}", text(&imp));
    // a CSV export target outside the role's folders is refused before Unity is involved
    let out = idea.tool("data_table", json!({"action": "export", "type": "WeaponData", "path": "Assets/_Project/Data/W.csv"}));
    assert_eq!(out["isError"], true);
    // modelling agents don't see balance tools at all
    let mut m = Mcp::start(root, "3d-modeling", "idea-0001-econ");
    assert!(!m.names().iter().any(|n| n == "balance_simulate" || n == "data_table"));
}

#[test]
fn save_snapshot_then_scaffold_a_migration() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("Assets")).unwrap();
    studio_core::unity_requests::install_starter_kit(root, "core").unwrap();
    let save_cs = root.join("Assets/_Project/Scripts/Starter/Core/Save/SaveData.cs");
    assert!(save_cs.is_file());
    let idea = "idea-0002-gems";
    let mut sys = Mcp::start(root, "unity-systems", idea);

    // nothing recorded yet → scaffold explains what to do first
    let early = sys.tool("save_migration_scaffold", json!({"source": "static"}));
    assert_eq!(early["isError"], true);
    assert!(text(&early).contains("save_schema_snapshot"), "{}", text(&early));

    let snap = sys.tool("save_schema_snapshot", json!({"source": "static"}));
    assert_eq!(snap["isError"], false, "{}", text(&snap));
    for f in ["Tests/Saves/schema_v1.json", "Tests/Saves/save_v1.json", "Assets/_Project/Tests/EditMode/Saves/SaveMigrationTests.cs", "Assets/_Project/Tests/EditMode/Saves/SaveFuzzTests.cs"] {
        assert!(root.join(f).is_file(), "{f}");
    }
    let asmdef = std::fs::read_to_string(root.join("Assets/_Project/Tests/EditMode/Saves/Game.Tests.Saves.asmdef")).unwrap();
    assert!(asmdef.contains("\"Game.Starter.Core\""), "{asmdef}");
    let schema: Value = serde_json::from_str(&std::fs::read_to_string(root.join("Tests/Saves/schema_v1.json")).unwrap()).unwrap();
    assert_eq!(schema["type"], "Game.Starter.SaveData");
    assert!(schema["staticFingerprint"].is_string());

    // change the shape without bumping the version: the snapshot refuses, the gate blocks
    let src = std::fs::read_to_string(&save_cs).unwrap();
    std::fs::write(&save_cs, src.replace("public int currency;", "public int currency;\n        public int gems;")).unwrap();
    let refused = sys.tool("save_schema_snapshot", json!({"source": "static"}));
    assert_eq!(refused["isError"], true);
    assert!(text(&refused).contains("added gems") && text(&refused).contains("save_migration_scaffold"), "{}", text(&refused));
    let rel = "Assets/_Project/Scripts/Starter/Core/Save/SaveData.cs".to_string();
    let v = studio_core::save_schema::merge_gate_check(root, std::slice::from_ref(&rel));
    assert!(v.iter().any(|x| x.contains("changed since the v1 snapshot")), "{v:?}");

    // dry run plans without writing
    let dry = sys.tool("save_migration_scaffold", json!({"source": "static", "dryRun": true}));
    assert_eq!(dry["isError"], false, "{}", text(&dry));
    assert!(!root.join("Tests/Saves/schema_v2.json").exists());
    assert!(dry["structuredContent"]["migrationStub"].as_str().unwrap().contains("gems (int)"));

    let sc = sys.tool("save_migration_scaffold", json!({"source": "static"}));
    assert_eq!(sc["isError"], false, "{}", text(&sc));
    assert_eq!((sc["structuredContent"]["from"].as_u64(), sc["structuredContent"]["to"].as_u64()), (Some(1), Some(2)));
    assert!(std::fs::read_to_string(&save_cs).unwrap().contains("public const int CurrentVersion = 2;"));
    let stub = root.join("Assets/_Project/Scripts/Starter/Core/Save/Migrations/SaveMigration_V1_To_V2.cs");
    assert!(stub.is_file());
    let reg = std::fs::read_to_string(root.join("Assets/_Project/Scripts/Starter/Core/Save/SaveMigrations.cs")).unwrap();
    assert!(reg.contains("new SaveMigration_V1_To_V2(),"), "{reg}");
    let fx: Value = serde_json::from_str(&std::fs::read_to_string(root.join("Tests/Saves/save_v2.json")).unwrap()).unwrap();
    assert_eq!(fx["version"], 2);
    assert!(fx["gems"].is_number());
    // the gate is satisfied now, and a second run has nothing to do
    assert!(studio_core::save_schema::merge_gate_check(root, &[rel]).is_empty());
    let again = sys.tool("save_migration_scaffold", json!({"source": "static"}));
    assert_eq!(again["structuredContent"]["planned"].as_array().unwrap().len(), 0, "{}", text(&again));
    let snap2 = sys.tool("save_schema_snapshot", json!({"source": "static"}));
    assert_eq!(snap2["isError"], false, "{}", text(&snap2));
    assert!(text(&snap2).contains("already up to date"));

    // QA may snapshot, but scaffold edits to scripts are handed back to unity-systems
    std::fs::write(&save_cs, std::fs::read_to_string(&save_cs).unwrap().replace("public int gems;", "public int gems;\n        public bool hardMode;")).unwrap();
    let mut qa = Mcp::start(root, "qa-telemetry", idea);
    let q = qa.tool("save_migration_scaffold", json!({"source": "static"}));
    assert_eq!(q["isError"], false, "{}", text(&q));
    let skipped: Vec<String> = q["structuredContent"]["skipped"].as_array().unwrap().iter().map(|s| s["path"].as_str().unwrap().to_owned()).collect();
    assert!(skipped.iter().any(|p| p.ends_with("SaveData.cs")), "{skipped:?}");
    assert!(root.join("Tests/Saves/schema_v3.json").is_file(), "QA writes the snapshot it owns");
}
