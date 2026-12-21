use super::*;
use serde_json::json;
use studio_core::{
    timeline::{describe_item, EventKind, TimelineEvent},
    Role,
};

fn local(data: Value) -> Document {
    let encoded = data.to_string();
    Document::local(encoded.as_bytes(), encoded.len() as u64).unwrap()
}

fn act(doc: &mut Document, a: Action) -> bool {
    doc.apply(&doc.request(a))
}

#[test]
fn readiness_summary_is_scoped_to_managed_doctor_results() {
    let value = json!({"checks": [
        {"check": "project", "status": "pass"},
        {"check": "unity bridge", "status": "warn"},
        {"check": "git", "status": "pass"},
        {"check": "disk", "status": "skip"}
    ]});
    let encoded = value.to_string();
    assert!(local(value).readiness.is_none());
    assert!(Document::history(&encoded, None).unwrap().readiness.is_none());
    assert!(Document::history(&encoded, Some("doctor_quick"))
        .unwrap()
        .readiness
        .is_some());
}

#[test]
fn starter_kit_summary_is_scoped_to_managed_catalog_results() {
    let value = json!({"kits": studio_core::system_kits::list(None)});
    let encoded = value.to_string();
    assert!(local(value).system_kits.is_none());
    assert!(Document::history(&encoded, Some("doctor_quick"))
        .unwrap()
        .system_kits
        .is_none());
    assert!(Document::history(&encoded, Some("system_kits_list"))
        .unwrap()
        .system_kits
        .is_some());
}

#[test]
fn jam_schedule_is_scoped_to_the_recorded_jam_tool() {
    let value = json!({"active": false});
    let encoded = value.to_string();
    assert!(local(value).jam_schedule.is_none());
    assert!(Document::history(&encoded, Some("studio_status"))
        .unwrap()
        .jam_schedule
        .is_none());
    assert!(Document::history(&encoded, Some("jam_status"))
        .unwrap()
        .jam_schedule
        .is_some());
}

#[test]
fn minified_and_nested_results_allow_reaching_the_final_partial_page_and_return() {
    let entries: Vec<_> = (0..43).map(|i| json!({"score":i,"active":i==42})).collect();
    let mut doc = local(json!({"entries":entries}));
    assert!(doc.tree.to_string().len() > 500);
    assert!(act(&mut doc, Action::Open(0)));
    assert_eq!(doc.pages(), 8);
    let before = doc.request(Action::Next);
    assert!(doc.apply(&before));
    assert!(!doc.apply(&before));
    assert!(!act(&mut doc, Action::Open(42)));
    assert!(act(&mut doc, Action::Last));
    assert!(!act(&mut doc, Action::Next));
    assert!(act(&mut doc, Action::Open(42)));
    let (value, path) = doc.current();
    assert_eq!(value["score"], 42);
    assert_eq!(path, "Root › entries › [42]");
    assert!(act(&mut doc, Action::Json));
    assert!(doc.json.as_ref().unwrap().concat().contains("\"score\":42"));
    assert!(act(&mut doc, Action::Json));
    assert!(act(&mut doc, Action::Up));
    assert_eq!(doc.page, 7);
    assert!(act(&mut doc, Action::Json));
    assert_eq!(doc.page, 0);
    assert!(act(&mut doc, Action::Next));
    assert!(act(&mut doc, Action::Json));
    assert_eq!(doc.page, 7);
    assert!(act(&mut doc, Action::Prev));
    assert!(act(&mut doc, Action::First));
    assert!(!act(&mut doc, Action::Prev));
    assert!(act(&mut doc, Action::Root));
    assert!(!act(&mut doc, Action::Up));
}

#[test]
fn exact_characters_and_snapshot_identity_survive_page_boundaries() {
    let text = "lantern 💡 歩 ".repeat(120);
    let mut old = local(json!([text]));
    let stale = old.request(Action::Open(0));
    let mut fresh = local(json!([text]));
    assert!(!fresh.apply(&stale));
    assert!(old.apply(&stale));
    assert!(old.pages() > 1);
    assert!(old
        .json
        .as_ref()
        .unwrap()
        .iter()
        .all(|s| s.chars().count() <= CHARS));
    assert_eq!(old.json.as_ref().unwrap().concat(), json!(text).to_string());
    assert!(act(&mut old, Action::Last));
    assert!(act(&mut old, Action::Up));
    assert_eq!(old.page, 0);
    assert!(!act(&mut old, Action::Open(1)));
}

#[test]
fn invalid_truncated_ambiguous_or_oversized_sources_never_become_results() {
    for data in [
        br#"{"a":1,"a":2}"#.as_slice(),
        b"{",
        b"null",
        b"[]true",
        &[0xff],
        b"{} {}",
    ] {
        assert!(Document::local(data, data.len() as u64).is_err());
    }
    assert!(Document::local(b"{}", 3).is_err());
    let huge = json!(["x".repeat(BYTES)]).to_string();
    assert!(Document::local(huge.as_bytes(), huge.len() as u64).is_err());
    let many = json!({"a":vec![1;MAX_NODES-2],"secret":2}).to_string();
    assert!(Document::local(many.as_bytes(), many.len() as u64).is_err());
    let deep = format!(
        "{}0{}",
        "[".repeat(MAX_DEPTH + 1),
        "]".repeat(MAX_DEPTH + 1)
    );
    assert!(Document::history(&deep, None).is_err());
}

#[test]
fn protected_subtrees_free_text_and_arbitrary_locations_are_not_expanded_or_revealed() {
    let source = json!({"message":"private account notes","arguments":{"count":789},"sourceUrl":"https://invalid.local/?token=VALUE",
        "secretCode":21,"name":"Lantern","status":"warning","count":4,"access_token":"hidden-token","files":[{"path":"/Users/hidden/work.png"}],
        "headers":{"Authorization":"do-not-show"},"passphrase":"an example password","comments":"Bearer ANYTHING","input":"NEVER SHOW ME"});
    let file = local(source.clone());
    assert_eq!(file.tree["name"], "Lantern");
    let doc = Document::history(&source.to_string(), None).unwrap();
    assert_eq!(doc.tree["status"], "warning");
    assert_eq!(doc.tree["count"], 4);
    assert_eq!(doc.tree["name"], HIDDEN);
    assert!(doc.hidden > 5);
    for d in [&doc, &file] {
        let preview = d.json_pages().concat();
        for private in [
            "789",
            "https://",
            "hidden-token",
            "/Users/",
            "do-not-show",
            "Bearer",
            "ANYTHING",
            "NEVER SHOW ME",
            "secretCode",
            "passphrase",
        ] {
            assert!(!preview.contains(private));
        }
    }
    assert!(!doc.json_pages().concat().contains("private account notes"));
}

#[test]
fn all_191_installed_tools_are_checked_against_all_roles_and_the_actual_timeline_envelope() {
    let mut total = 0;
    let mut granted = 0;
    for tool in studio_core::capability_catalog::tools() {
        let (kind, title, body, status, _) = describe_item(&json!({
            "type":"mcpToolCall", "server":"gamedev-studio", "tool":tool, "status":"completed",
            "arguments":{"prompt":"input stays private\n\nresult:\n{}"},
            "result":{"content":[{"type":"text","text":"{\"ok\":true,\"count\":27}"}]}
        }));
        assert_eq!(kind, EventKind::ToolCall);
        for role in studio_core::roles::ALL_ROLES {
            total += 1;
            let result = recorded_result(
                &title,
                &body,
                false,
                status.as_deref() == Some("completed"),
                role,
            );
            assert_eq!(result.is_ok(), role.may_call(tool));
            if let Ok(result) = result {
                granted += 1;
                assert!(!result.contains("input stays private"));
                assert_eq!(Document::history(result, None).unwrap().tree["count"], 27);
            }
        }
    }
    assert_eq!((total, granted), (1528, 444));
}

#[test]
fn every_permitted_history_route_hides_echoed_inputs_and_free_text_even_when_enum_shaped() {
    let mut covered = 0;
    for tool in studio_core::capability_catalog::tools() {
        let echo = json!({
            "count": 34, "status": "passed", "kind": "image", "severity": "warning",
            "parameters": {"status":"failed"}, "name":"blocked", "message":"pending",
            "errors": ["ok", {"id":"complete", "status":"private-marker"}],
            "files":[{"path":"private-marker", "name":"png", "result":{"auth":"private-marker"}}],
            "prompt":"private-marker", "arguments":{"count": 11337},
            "private-marker":"private-marker", "input":"private-marker",
            "results":{"status":"private-marker","level":"private-marker","preview":"ready"}
        });
        let (_, title, body, status, _) = describe_item(&json!({
            "type":"mcpToolCall", "server":"gamedev-studio", "tool":tool, "status":"completed",
            "arguments":{"prompt":"private-marker"},
            "result":{"content":[{"type":"text","text":serde_json::to_string_pretty(&echo).unwrap()}]}
        }));
        for role in studio_core::roles::ALL_ROLES {
            let result = recorded_result(
                &title,
                &body,
                false,
                status.as_deref() == Some("completed"),
                role,
            );
            if !role.may_call(tool) {
                assert!(result.is_err());
                continue;
            }
            covered += 1;
            let report = Document::history(result.unwrap(), None).unwrap();
            let shown = report.json_pages().concat();
            assert_eq!(report.tree["count"], 34);
            assert_eq!(report.tree["kind"], "image");
            assert_eq!(report.tree["status"], "passed");
            assert_eq!(report.tree["severity"], "warning");
            for secret in [
                "11337",
                "private-marker",
                "failed",
                "blocked",
                "pending",
                "complete",
                "ready",
                "png",
                "ok",
            ] {
                assert!(!shown.contains(secret), "{tool} exposed {secret}");
            }
        }
    }
    assert_eq!(covered, 444);
}

#[test]
fn ambiguous_incomplete_and_foreign_events_cannot_present_a_result() {
    let title = "⚙ gamedev-studio.unity_scene_graph";
    let body = "arguments:\n{}\n\nresult:\n{\"count\":1}\n";
    let role = Role::UnitySystems;
    assert!(recorded_result(title, body, false, true, role).is_ok());
    for invalid in [
        "arguments:\n{}\n\nerror: result:\n{}\n\nresult:\n{}",
        "arguments:\n{}\n\nresult:\n{}\n\nresult:\n{}",
        "arguments:\n{\"count\":1234}",
        "arguments:\nnull\n\nresult:\n{}",
        "arguments:\n{\"id\":0,\"id\":1}\n\nresult:\n{}",
    ] {
        assert!(recorded_result(title, invalid, false, true, role).is_err());
    }
    for gate in [
        ("⚙ custom.unity_scene_graph", false, true),
        ("⚙ gamedev-studio.unknown", false, true),
        (title, true, true),
        (title, false, false),
    ] {
        assert!(recorded_result(gate.0, body, gate.1, gate.2, role).is_err());
    }
}

#[test]
fn changing_the_saved_result_item_or_thread_drops_the_old_cursor() {
    let event = TimelineEvent {
        id: 11,
        thread_id: "t".into(),
        turn_id: Some("u".into()),
        item_id: Some("x".into()),
        ts_ms: 10,
        kind: EventKind::ToolCall,
        title: "studio".into(),
        body: "result A".into(),
        status: Some("completed".into()),
        duration_ms: None,
        tokens: None,
        truncated: false,
    };
    let original = std::slice::from_ref(&event);
    assert!(retained(original, original, 11, "t"));
    assert!(!retained(original, &[], 11, "t"));
    assert!(!retained(original, original, 11, "alternate"));
    for next in [
        TimelineEvent {
            body: "result B".into(),
            ..event.clone()
        },
        TimelineEvent {
            item_id: Some("other".into()),
            ..event.clone()
        },
        TimelineEvent {
            thread_id: "t2".into(),
            ..event.clone()
        },
        TimelineEvent {
            truncated: true,
            ..event.clone()
        },
    ] {
        assert!(!retained(original, &[next], 11, "t"));
    }
}

#[test]
fn cached_document_remembers_its_place_but_an_earlier_visit_cannot_navigate_it() {
    let mut report = local(json!({"rows": [1,2,3,4,5,6,7,8]}));
    assert!(act(&mut report, Action::Open(0)));
    assert!(act(&mut report, Action::Next));
    let old = Arc::new(());
    let previous = report.painted(Action::Open(6), &old);
    let back = report.painted(Action::Up, &old);
    assert!(previous.current(&old).is_some());
    let returned = Arc::new(());
    assert!(previous.current(&returned).is_none() && back.current(&returned).is_none());
    assert_eq!(report.page, 1);
    assert_eq!(report.current().1, "Root › rows");
    let fresh = report.painted(Action::Open(6), &returned);
    assert!(report.apply(fresh.current(&returned).unwrap()));
    assert_eq!(report.current().0, &json!(7));
    assert!(!report.apply(fresh.current(&returned).unwrap()));
}

#[test]
fn every_recorded_studio_tool_resolves_to_its_role_scoped_editor_home() {
    use crate::app::editor::routes;
    let server = studio_core::codex::agent::STUDIO_MCP_SERVER;
    let mut tools = 0;
    let mut grants = 0;
    for id in studio_core::capability_catalog::tools() {
        tools += 1;
        let title = format!("⚙ {server}.{id}");
        for role in studio_core::roles::ALL_ROLES {
            let result = recorded_tool(&title, role).and_then(routes::lookup);
            if role.may_call(id) {
                assert_eq!(result.map(|(_, found)| found), Some(id));
                grants += 1;
            } else {
                assert!(result.is_none(), "{role:?} must not open {id} from history");
            }
        }
    }
    assert_eq!((tools, grants), (191, 444));
    let title = format!("⚙ other-server.{}", "unity_console");
    assert!(studio_core::roles::ALL_ROLES.iter().all(|role| recorded_tool(&title, *role).is_none()));
}
