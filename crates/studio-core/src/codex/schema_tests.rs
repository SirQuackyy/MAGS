//! Conformance of our mirrored wire types against the **official** app-server
//! JSON Schema published in openai/codex at tag `rust-v0.177.0`
//! (`codex-rs/app-server-protocol/schema/json/*`, vendored under
//! `tests/fixtures/codex-schema-0.177.0/`).
//!
//! Every request the client can send is captured off the wire (through the
//! scripted fake server) and validated as a whole `ClientRequest` envelope; every
//! reply we give to a server→client request is validated against that request's
//! official `*Response` definition.

use super::agent::{AgentSpec, McpBinding};
use super::client::fake::{pair, FakeServer};
use super::protocol::*;
use crate::roles::Role;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/codex-schema-0.177.0");

fn load(name: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(Path::new(DIR).join(name)).unwrap()).unwrap()
}

fn check(validator: &jsonschema::Validator, what: &str, v: &Value) {
    let errs: Vec<String> = validator.iter_errors(v).map(|e| format!("{} at {}", e, e.instance_path())).collect();
    assert!(errs.is_empty(), "{what} does not match the official schema:\n{}\n{}", errs.join("\n"), serde_json::to_string_pretty(v).unwrap());
}

/// Validator for `#/definitions/<name>` (top-level or `v2`) of the bundled schema file.
fn definition_validator(bundle: &Value, name: &str) -> jsonschema::Validator {
    let defs = &bundle["definitions"];
    let pointer = if defs.get(name).is_some() {
        format!("#/definitions/{name}")
    } else if defs["v2"].get(name).is_some() {
        format!("#/definitions/v2/{name}")
    } else {
        panic!("official schema has no definition {name}")
    };
    let schema = json!({ "$schema": "http://json-schema.org/draft-07/schema#", "definitions": defs, "$ref": pointer });
    jsonschema::validator_for(&schema).unwrap()
}

type C = std::sync::Arc<super::CodexAppServer>;

fn spec(cwd: &Path) -> AgentSpec {
    AgentSpec {
        role: Role::Modeling3d,
        idea: Some("idea-0001-grapple".into()),
        task: Some("hook".into()),
        cwd: cwd.to_path_buf(),
        sandbox: SandboxMode::WorkspaceWrite,
        approval: AskForApproval::OnRequest,
        model: Some("gpt-5.5-codex".into()),
        effort: Some("high".into()),
        developer_instructions: "rules".into(),
        mcp: Some(McpBinding { exe: PathBuf::from("C:/Users/me/AppData/Local/gamedev-studio/app/gamedev-studio-mcp.exe"), project_root: cwd.to_path_buf(), persona: None }),
        extra_mcp: vec![("sculta".into(), json!({"command": "C:/tools/sculta.exe", "args": ["mcp"], "env_vars": ["SCULTA_KEY"]}))],
        local: None,
    }
}

/// Answer the next request with `result`, returning the request we received.
async fn take(fake: &mut FakeServer, result: Value) -> Value {
    let req = fake.recv().await;
    fake.reply(&req, result).await;
    req
}

#[tokio::test]
async fn every_client_request_matches_official_schema() {
    let client_schema = load("ClientRequest.json");
    let validator = jsonschema::validator_for(&client_schema).unwrap();
    let (client, mut fake) = pair();
    let tmp = tempfile::tempdir().unwrap();
    let s = spec(tmp.path());

    let mut seen = vec![];
    macro_rules! capture {
        ($call:expr, $result:expr) => {{
            let (c, s2) = (client.clone(), s.clone());
            let f = $call;
            let h = tokio::spawn(async move {
                let _ = f(c, s2).await;
            });
            let req = take(&mut fake, $result).await;
            h.await.unwrap();
            seen.push(req["method"].as_str().unwrap_or_default().to_owned());
            check(&validator, req["method"].as_str().unwrap_or("?"), &req);
            req
        }};
    }

    let init = capture!(|c: C, _s: AgentSpec| async move { c.initialize().await }, json!({"userAgent": "codex/0.177.0"}));
    assert_eq!(init["method"], "initialize");
    // `initialized` notification follows the handshake.
    let note = fake.recv().await;
    assert_eq!(note["method"], "initialized");
    assert!(note.get("id").is_none());

    let ts = capture!(
        |c: C, s: AgentSpec| async move { c.thread_start(&s.thread_params()).await },
        json!({"thread": {"id": "t1"}, "model": "gpt-5.5-codex", "modelProvider": "openai", "cwd": "/x", "approvalPolicy": "on-request", "sandbox": {"type": "workspaceWrite"}})
    );
    assert!(ts["params"]["config"].as_object().unwrap().keys().any(|k| k.starts_with("mcp_servers.gamedev-studio.")));
    assert!(ts["params"].get("modelProvider").is_none(), "cloud threads leave the provider to Codex");
    // a thread routed to the local model server: custom provider + per-thread provider config
    let local = capture!(
        |c: C, s: AgentSpec| async move {
            let mut s = s;
            s.model = Some("gpt-oss:20b".into());
            s.local = Some(crate::local_models::LocalBinding { base_url: "http://127.0.0.1:11434/v1".into(), kind: crate::local_models::LocalKind::Ollama, stream_idle_timeout_ms: 600_000 });
            c.thread_start(&s.thread_params()).await
        },
        json!({"thread": {"id": "t9"}, "model": "gpt-oss:20b", "modelProvider": "studio-local", "cwd": "/x", "approvalPolicy": "on-request", "sandbox": {"type": "workspaceWrite"}})
    );
    assert_eq!(local["params"]["modelProvider"], "studio-local");
    assert_eq!(local["params"]["config"]["model_providers.studio-local.wire_api"], "responses");
    assert_eq!(local["params"]["config"]["model_providers.studio-local.base_url"], "http://127.0.0.1:11434/v1");
    capture!(|c: C, _s: AgentSpec| async move { c.thread_resume("t1").await }, json!({}));
    let resumed = capture!(|c: C, s: AgentSpec| async move {
        super::agent::AgentSession::resume(c, s, "t1").await
    }, json!({}));
    assert_eq!(resumed["params"]["config"], ts["params"]["config"]);
    capture!(|c: C, _s: AgentSpec| async move { c.thread_revert("t1", "turn-2").await }, json!({}));
    capture!(|c: C, _s: AgentSpec| async move { c.thread_compact("t1").await }, json!({}));
    capture!(
        |c: C, s: AgentSpec| async move {
            let p = TurnStartParams {
                thread_id: "t1".into(),
                input: vec![
                    UserInput::text("Make the hook"),
                    UserInput::LocalImage { path: PathBuf::from("C:/proj/.gamedev-studio/refs/1/concept.png") },
                    UserInput::Skill { name: "meshoptimizer-gltfpack".into(), path: PathBuf::from("C:/proj/.agents/skills/meshoptimizer-gltfpack/SKILL.md") },
                ],
                cwd: Some(s.cwd.clone()),
                approval_policy: Some(s.approval),
                model: s.model.clone(),
                effort: s.effort.clone(),
                output_schema: Some(crate::blueprint::blueprint_schema()),
            };
            c.turn_start(&p).await
        },
        json!({"turn": {"id": "u1", "items": [], "status": "inProgress"}})
    );
    capture!(|c: C, _s: AgentSpec| async move { c.turn_steer("t1", "u1", "compile errors: fix CS0246 first").await }, json!({"turnId": "u1"}));
    capture!(|c: C, _s: AgentSpec| async move { c.turn_interrupt("t1", "u1").await }, json!({}));
    capture!(|c: C, _s: AgentSpec| async move { c.account().await }, json!({"account": null, "requiresOpenaiAuth": true}));
    capture!(|c: C, _s: AgentSpec| async move { c.rate_limits().await }, json!({}));
    capture!(|c: C, _s: AgentSpec| async move { c.login_chatgpt().await }, json!({"type": "chatgpt", "loginId": "l1", "authUrl": "https://auth.openai.com/x"}));
    capture!(|c: C, _s: AgentSpec| async move { c.login_cancel("l1").await }, json!({}));
    capture!(|c: C, _s: AgentSpec| async move { c.windows_sandbox_readiness().await }, json!({"status": "notConfigured"}));
    for mode in [WindowsSandboxSetupMode::Elevated, WindowsSandboxSetupMode::Unelevated] {
        capture!(
            move |c: C, s: AgentSpec| async move { c.windows_sandbox_setup(mode, Some(&s.cwd)).await },
            json!({"started": true})
        );
    }
    capture!(|c: C, _s: AgentSpec| async move { c.models().await }, json!({"data": []}));
    capture!(
        |c: C, s: AgentSpec| async move { c.skills_extra_roots_set(&[s.cwd.join(".agents").join("skills")]).await },
        json!({})
    );
    capture!(
        |c: C, s: AgentSpec| async move { c.skills_list(&s.cwd).await },
        json!({"data": [{"cwd": "/x", "errors": [], "skills": [{"name": "recast-navigation", "description": "d", "enabled": true, "path": "/x/SKILL.md", "scope": "repo"}]}]})
    );

    for m in [
        method::INITIALIZE, method::THREAD_START, method::THREAD_RESUME, method::THREAD_REVERT, method::THREAD_COMPACT_START,
        method::TURN_START, method::TURN_STEER, method::TURN_INTERRUPT, method::ACCOUNT_READ, method::ACCOUNT_RATE_LIMITS_READ,
        method::ACCOUNT_LOGIN_START, method::ACCOUNT_LOGIN_CANCEL, method::WINDOWS_SANDBOX_READINESS, method::WINDOWS_SANDBOX_SETUP_START,
        method::MODEL_LIST, method::SKILLS_LIST, method::SKILLS_EXTRA_ROOTS_SET,
    ] {
        assert!(seen.iter().any(|s| s == m), "{m} not exercised");
    }
}

#[test]
fn every_method_constant_exists_in_official_schema() {
    let enums = |file: &str| -> Vec<String> {
        load(file)["oneOf"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|o| o["properties"]["method"]["enum"][0].as_str().map(String::from))
            .collect()
    };
    let client = enums("ClientRequest.json");
    let notes = enums("ServerNotification.json");
    let reqs = enums("ServerRequest.json");
    for m in [
        method::INITIALIZE, method::THREAD_START, method::THREAD_RESUME, method::THREAD_FORK, method::THREAD_REVERT,
        method::THREAD_COMPACT_START, method::TURN_START, method::TURN_STEER, method::TURN_INTERRUPT, method::ACCOUNT_READ,
        method::ACCOUNT_RATE_LIMITS_READ, method::ACCOUNT_LOGIN_START, method::ACCOUNT_LOGIN_CANCEL,
        method::WINDOWS_SANDBOX_READINESS, method::WINDOWS_SANDBOX_SETUP_START, method::MODEL_LIST, method::SKILLS_LIST,
        method::SKILLS_EXTRA_ROOTS_SET,
    ] {
        assert!(client.iter().any(|c| c == m), "client request {m} is not in the official ClientRequest schema");
    }
    for m in [
        method::ERROR, method::THREAD_STARTED, method::THREAD_TOKEN_USAGE_UPDATED, method::THREAD_COMPACTED, method::TURN_STARTED,
        method::TURN_COMPLETED, method::TURN_DIFF_UPDATED, method::TURN_PLAN_UPDATED, method::ITEM_STARTED, method::ITEM_COMPLETED,
        method::AGENT_MESSAGE_DELTA, method::COMMAND_OUTPUT_DELTA, method::MCP_TOOL_CALL_PROGRESS, method::REASONING_SUMMARY_DELTA,
        method::ACCOUNT_RATE_LIMITS_UPDATED, method::ACCOUNT_LOGIN_COMPLETED, method::ACCOUNT_UPDATED,
        method::WINDOWS_SANDBOX_SETUP_COMPLETED, method::WARNING,
    ] {
        assert!(notes.iter().any(|c| c == m), "notification {m} is not in the official ServerNotification schema");
    }
    for m in [method::COMMAND_APPROVAL, method::FILE_CHANGE_APPROVAL, method::PERMISSIONS_APPROVAL, method::TOOL_REQUEST_USER_INPUT, method::MCP_ELICITATION] {
        assert!(reqs.iter().any(|c| c == m), "server request {m} is not in the official ServerRequest schema");
    }
}

#[test]
fn our_replies_to_server_requests_match_official_responses() {
    let bundle = load("codex_app_server_protocol.schemas.json");
    let cases = [
        (method::COMMAND_APPROVAL, "CommandExecutionRequestApprovalResponse"),
        (method::FILE_CHANGE_APPROVAL, "FileChangeRequestApprovalResponse"),
        (method::PERMISSIONS_APPROVAL, "PermissionsRequestApprovalResponse"),
        (method::TOOL_REQUEST_USER_INPUT, "ToolRequestUserInputResponse"),
        (method::MCP_ELICITATION, "McpServerElicitationRequestResponse"),
    ];
    for (m, def) in cases {
        let v = definition_validator(&bundle, def);
        check(&v, &format!("decline reply to {m}"), &decline_response(m));
        if m == method::MCP_ELICITATION {
            check(&v, "one-time approval", &json!({"action":"accept","content":{}}));
        }
        if matches!(m, method::COMMAND_APPROVAL | method::FILE_CHANGE_APPROVAL) {
            check(&v, &format!("accept reply to {m}"), &json!({"decision": "accept"}));
        }
    }
}

#[test]
fn validator_rejects_known_bad_shapes() {
    let validator = jsonschema::validator_for(&load("ClientRequest.json")).unwrap();
    // The pass-2 bug: turn/steer without expectedTurnId.
    let steer = json!({"id": 1, "method": "turn/steer", "params": {"threadId": "t", "input": [{"type": "text", "text": "x", "text_elements": []}]}});
    assert!(!validator.is_valid(&steer), "missing expectedTurnId must be rejected");
    let unknown = json!({"id": 2, "method": "turn/teleport", "params": {}});
    assert!(!validator.is_valid(&unknown));
    let bundle = load("codex_app_server_protocol.schemas.json");
    let approval = definition_validator(&bundle, "CommandExecutionRequestApprovalResponse");
    assert!(!approval.is_valid(&json!({"decision": "deny"})));
    let elicitation = definition_validator(&bundle, "McpServerElicitationRequestResponse");
    assert!(!elicitation.is_valid(&json!({"decision": "decline"})), "elicitations use `action`, not `decision`");
}
