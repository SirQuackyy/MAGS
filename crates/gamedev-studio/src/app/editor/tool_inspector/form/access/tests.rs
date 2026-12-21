use super::*;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use studio_core::{capability_catalog, roles::COMMON_TOOLS};

const PANEL_MAP: &str = include_str!("../../../tool-map.tsv");
const SCHEMAS: &str = include_str!("../../../tool-inputs.tsv");
const INVENTORY: &str = include_str!("../../../../../../../../docs/editor/role-inventory.json");
const FORMS: &str = include_str!("../../forms.json");

fn setup() -> Facts {
    Facts {
        project: true,
        setup: Some(true),
        ..Default::default()
    }
}

fn check(id: &str, role: Role, args: Value, facts: Facts) -> Report {
    let grants = SCHEMAS
        .lines()
        .find_map(|line| {
            let mut fields = line.split('\t');
            (fields.next()? == id).then(|| fields.next().unwrap())
        })
        .unwrap();
    inspect(id, grants, role, &args, facts)
}

// A compact export for tools/editor-lab/tool_access.py. A normal test run
// creates no files and never inspects machine configuration or a live project.
#[test]
fn built_in_tool_access_sweep() {
    let forms: Value = serde_json::from_str(FORMS).unwrap();
    let inventory: Value = serde_json::from_str(INVENTORY).unwrap();
    let mut panels = BTreeMap::new();
    let mut targets = BTreeMap::new();
    for line in PANEL_MAP.lines().skip(1) {
        let fields: Vec<_> = line.split('\t').collect();
        let id = fields[0];
        let list: Vec<_> = fields
            .get(6)
            .unwrap_or(&"")
            .split_ascii_whitespace()
            .collect();
        for &tool in &list {
            assert!(
                targets.insert(tool, id).is_none(),
                "duplicate destination for {tool}"
            );
        }
        assert!(panels.insert(id, list.len()).is_none());
    }
    let registry: BTreeSet<_> = capability_catalog::tools().collect();
    assert_eq!(registry.len(), 191);
    assert_eq!(targets.keys().copied().collect::<BTreeSet<_>>(), registry);
    assert_eq!(panels.len(), 66);
    assert_eq!(
        panels.keys().copied().collect::<BTreeSet<_>>(),
        inventory["panels"]
            .as_object()
            .unwrap()
            .values()
            .map(|v| v.as_str().unwrap())
            .collect()
    );
    assert_eq!(forms.as_object().unwrap().len(), registry.len());
    assert_eq!(
        inventory["tools"].as_object().unwrap().len(),
        registry.len()
    );
    let mut rows = Vec::new();
    let mut tools = BTreeSet::new();
    let mut grants = 0;
    for line in SCHEMAS.lines().skip(1) {
        let cells: Vec<_> = line.split('\t').collect();
        let id = cells[0];
        assert!(tools.insert(id));
        assert!(forms[id].is_object());
        let expected = inventory["tools"][id].as_object().unwrap();
        assert_eq!(
            cells[1].split_ascii_whitespace().collect::<BTreeSet<_>>(),
            expected.keys().map(String::as_str).collect()
        );
        for role in ALL_ROLES {
            let offline = inspect(id, cells[1], role, &Value::Null, Facts::default());
            let review = inspect(id, cells[1], role, &Value::Null, setup());
            assert_eq!(
                offline.grant,
                expected.contains_key(role.dir()),
                "{id} {role}"
            );
            assert_eq!(offline.grant, review.grant);
            assert_ne!(review.need, Need::Unknown, "{id}");
            assert_ne!(review.status, Status::Mismatch, "{id} {role}");
            assert_eq!(
                offline.status,
                if offline.grant {
                    Status::NoProject
                } else {
                    Status::NoGrant
                },
                "{id} {role}"
            );
            assert!(!review.reason.is_empty() && !offline.reason.is_empty());
            grants += usize::from(review.grant);
            rows.push(json!({
                "tool":id,"panel":targets[id],"role":role.dir(),"granted":review.grant,
                "scope":if role.needs_worktree(){"role-worktree"}else{"project"},
                "source":if COMMON_TOOLS.contains(&id){"common"}else if review.grant{"role"}else{"none"},
                "requires":review.need.label(),"offline":offline.status.label(),"offlineReason":offline.reason,
                "fixture":review.status.label(),"fixtureReason":review.reason,
                "qaSession":review.grant && (role!=Role::QaTelemetry || ai_playtest::allowed_during_session(id)),
            }));
        }
    }
    assert_eq!(registry, tools);
    assert_eq!((rows.len(), grants), (1528, 444));
    if std::env::var("MAGS_TOOL_ACCESS_SWEEP").as_deref() == Ok("1") {
        println!(
            "MAGS_TOOL_ACCESS {}",
            json!({
                "scope":"Built-in grants only. No dispatch or provider checks.",
                "offline":"No project",
                "fixture":"Synthetic project and core setup. No Editor, online library, batch, budget stop or active QA session. No input selections.",
                "panels":panels,"rows":rows
            })
        );
    }
}

#[test]
fn role_denial_and_inventory_drift_override_setup_and_auto_accept() {
    let facts = Facts {
        auto_accept: true,
        attached: true,
        ..setup()
    };
    let denied = check("unity_scene_graph", Role::AudioSound, json!({}), facts);
    assert!(!denied.grant);
    assert_eq!(denied.status, Status::NoGrant);
    for (id, grants, role) in [
        ("ability_build", "audio-sound", Role::AudioSound),
        ("ability_build", "", Role::UnitySystems),
        ("unknown", "", Role::UnitySystems),
    ] {
        assert_eq!(
            inspect(id, grants, role, &Value::Null, facts).status,
            Status::Mismatch
        );
    }
}

#[test]
fn selected_job_kind_cannot_expand_the_routers_role_grant() {
    let pending = check("studio_job", Role::Orchestrator, json!({}), setup());
    assert_eq!(pending.status, Status::Check);
    assert!(pending.reason.contains("Choose a job type"));
    for kind in JobKind::ALL {
        for role in ALL_ROLES {
            let r = check("studio_job", role, json!({"kind":kind.id()}), setup());
            assert_eq!(
                r.status == Status::Conditional,
                role.may_call("studio_job") && kind.roles().contains(&role),
                "{role} {kind:?}"
            );
        }
    }
}

#[test]
fn current_action_changes_the_answer_without_changing_the_tool_grant() {
    use Role::*;
    for (tool, role, read, write) in [
        ("ability_design", IdeationGeneralist, "template", "save"),
        ("camera_rig", IdeationGeneralist, "get", "from_preset"),
        ("ui_flow", Orchestrator, "get", "set_screen"),
        ("items_design", UiDesign2d, "get", "template"),
        ("difficulty_profile", QaTelemetry, "validate", "set"),
        ("difficulty_profile", IdeationGeneralist, "list", "apply"),
        ("data_table", IdeationGeneralist, "types", "import"),
        ("material_library", IdeationGeneralist, "search", "apply"),
        ("surface_audio_map", UnitySystems, "plan", "generate"),
        ("sprite_frames_generate", Orchestrator, "plan", "run"),
    ] {
        let a = check(tool, role, json!({"action":read}), setup());
        let b = check(tool, role, json!({"action":write}), setup());
        assert!(a.grant && b.grant, "{tool}");
        assert_ne!(a.status, Status::Restricted, "{tool}");
        assert_eq!(b.status, Status::Restricted, "{tool}");
    }
    assert_eq!(
        check(
            "ui_flow",
            Orchestrator,
            json!({"action":"starter","save":true}),
            setup()
        )
        .status,
        Status::Restricted
    );
    assert_eq!(
        check(
            "ui_flow",
            Orchestrator,
            json!({"action":"starter","save":false}),
            setup()
        )
        .status,
        Status::Conditional
    );
    assert_eq!(
        check(
            "ability_design",
            UnitySystems,
            json!({"action":"save"}),
            setup()
        )
        .status,
        Status::Conditional
    );
}

#[test]
fn provider_trust_library_source_and_type_are_independent_of_credentials() {
    use Role::*;
    let managed = Facts {
        auto_accept: true,
        ..setup()
    };
    assert_eq!(
        check(
            "lipsync_generate",
            AnimationRigging,
            json!({"alignment":"forced"}),
            managed
        )
        .status,
        Status::Restricted
    );
    assert_eq!(
        check(
            "lipsync_generate",
            AnimationRigging,
            json!({"alignment":"forced","dryRun":true}),
            managed
        )
        .status,
        Status::Conditional
    );
    assert_eq!(
        check(
            "image_generate",
            Modeling3d,
            json!({"purpose":"icon"}),
            managed
        )
        .status,
        Status::Restricted
    );
    assert_eq!(
        check(
            "image_generate",
            Modeling3d,
            json!({"purpose":"texture"}),
            managed
        )
        .status,
        Status::Check
    );
    assert_eq!(
        check(
            "asset_library_fetch",
            AudioSound,
            json!({"source":"local","type":"model"}),
            managed
        )
        .status,
        Status::Restricted
    );
    let online = json!({"source":"ambientcg","type":"texture"});
    assert_eq!(
        check("asset_library_fetch", UiDesign2d, online.clone(), managed).status,
        Status::Restricted
    );
    assert_eq!(
        check(
            "asset_library_fetch",
            UiDesign2d,
            online,
            Facts {
                library_online: true,
                ..managed
            }
        )
        .status,
        Status::Conditional
    );
}

#[test]
fn live_only_tools_budget_stops_legacy_peers_and_qa_are_labeled_separately() {
    use Role::*;
    let f = Facts {
        batch: true,
        qa_playtest: true,
        ..setup()
    };
    assert_eq!(
        check(
            "unity_input_record",
            QaTelemetry,
            json!({"action":"list"}),
            f
        )
        .status,
        Status::Restricted
    );
    assert_eq!(
        check(
            "unity_input_record",
            QaTelemetry,
            json!({"action":"list"}),
            setup()
        )
        .need,
        Need::Project
    );
    assert_eq!(
        check("unity_play_step", QaTelemetry, Value::Null, f).need,
        Need::Attached
    );
    assert!(check("cutscene_build", AnimationRigging, Value::Null, f)
        .reason
        .contains("Batch is unavailable"));
    assert!(check("unity_compile", UnitySystems, Value::Null, f)
        .reason
        .contains("Batch is allowed"));
    assert!(check("unity_compile", UnitySystems, Value::Null, setup())
        .reason
        .contains("Batch is off"));
    let peer = Facts {
        attached: true,
        ..f
    };
    assert!(check("unity_screenshot", QaTelemetry, Value::Null, peer)
        .reason
        .contains("does not advertise"));
    assert_eq!(
        check(
            "memory_append",
            AudioSound,
            Value::Null,
            Facts {
                paused: true,
                ..peer
            }
        )
        .status,
        Status::Paused
    );
}

#[test]
fn links_follow_the_specific_prerequisite_without_offering_to_grant_a_role() {
    use Role::*;
    let ready = setup();
    let trusted = Facts {
        auto_accept: true,
        ..ready
    };
    for (tool, role, args, expected) in [
        (
            "ability_design",
            IdeationGeneralist,
            json!({"action":"save"}),
            None,
        ),
        (
            "ability_design",
            AudioSound,
            json!({"action":"template"}),
            None,
        ),
        (
            "ability_design",
            UnitySystems,
            json!({"action":"save"}),
            Some(Help::Approvals),
        ),
        (
            "image_generate",
            IdeationGeneralist,
            json!({"purpose":"texture"}),
            None,
        ),
        (
            "image_generate",
            UiDesign2d,
            json!({"purpose":"concept"}),
            Some(Help::Credentials),
        ),
        (
            "asset_library_fetch",
            AudioSound,
            json!({"type":"model","source":"ambientcg"}),
            None,
        ),
        (
            "asset_library_fetch",
            UiDesign2d,
            json!({"type":"texture","source":"ambientcg"}),
            Some(Help::Library),
        ),
        ("studio_job", Orchestrator, json!({}), None),
        ("submit_for_review", AnimationRigging, json!({}), None),
        (
            "unity_screenshot",
            QaTelemetry,
            json!({}),
            Some(Help::Limits),
        ),
        (
            "cutscene_preview",
            AnimationRigging,
            json!({}),
            Some(Help::Unity),
        ),
        ("auto_rig", AnimationRigging, json!({}), Some(Help::Runtime)),
    ] {
        let before = check(tool, role, args.clone(), ready);
        assert_eq!(before.help, expected, "{tool} {role}");
        assert_eq!(before, check(tool, role, args, trusted));
    }
    let no_project = check(
        "ability_design",
        IdeationGeneralist,
        json!({"action":"template"}),
        Facts::default(),
    );
    assert_eq!(no_project.help, Some(Help::Runtime));
    let paused = Facts {
        paused: true,
        ..ready
    };
    assert_eq!(
        check("memory_append", AudioSound, json!({}), paused).help,
        Some(Help::Usage)
    );
    assert_eq!(
        check("ability_design", AudioSound, json!({}), paused).help,
        None
    );
    assert_eq!(
        check(
            "memory_append",
            QaTelemetry,
            json!({}),
            Facts {
                qa_playtest: true,
                ..ready
            }
        )
        .help,
        None
    );
    assert_eq!(
        check(
            "image_generate",
            UiDesign2d,
            json!({}),
            Facts {
                setup: Some(false),
                ..ready
            }
        )
        .help,
        Some(Help::Runtime)
    );
    assert_eq!(
        check(
            "unity_screenshot",
            QaTelemetry,
            json!({}),
            Facts {
                attached: true,
                ..ready
            }
        )
        .help,
        Some(Help::Unity)
    );
}

#[test]
fn returning_from_settings_requires_original_form_page_and_selected_role() {
    use std::sync::Arc;
    let form = Arc::new(());
    let page = Arc::new(());
    let role = Role::IdeationGeneralist;
    let visit = Visit::new(Help::Approvals, role, &form, &page);
    assert!(visit.matches(Some(role), &form, &page));
    assert!(!visit.matches(Some(Role::UnitySystems), &form, &page));
    assert!(!visit.matches(None, &form, &page));
    assert!(!visit.matches(Some(role), &Arc::new(()), &page));
    assert!(!visit.matches(Some(role), &form, &Arc::new(())));
    drop(page);
    assert!(!visit.matches(Some(role), &form, &Arc::new(())));
}

#[test]
fn default_sweep_never_promotes_a_missing_role_or_offers_an_approval_without_a_project() {
    for record in SCHEMAS.lines().skip(1) {
        let cells: Vec<_> = record.split('\t').collect();
        for role in ALL_ROLES {
            let report = inspect(cells[0], cells[1], role, &Value::Null, Facts::default());
            assert_eq!(report.help, report.grant.then_some(Help::Runtime));
            let report = inspect(cells[0], cells[1], role, &Value::Null, setup());
            if !report.grant {
                assert_eq!(report.help, None);
            }
            if report.help == Some(Help::Approvals) {
                assert_eq!(report.status, Status::Conditional);
            }
        }
    }
}

#[test]
fn access_click_cannot_follow_a_form_across_visits_or_reopened_roles() {
    use std::sync::Arc;
    let page = Arc::new(());
    let dock = Arc::new(());
    let disclosure = Arc::new(());
    let old = AccessClick::new(&page, &dock, &disclosure);
    assert!(old.matches(&page, &dock, &disclosure));
    assert!(!old.matches(&Arc::new(()), &dock, &disclosure));
    assert!(!old.matches(&page, &Arc::new(()), &disclosure));
    drop(disclosure);
    let reopened = Arc::new(());
    assert!(!old.matches(&page, &dock, &reopened));
    assert!(AccessClick::new(&page, &dock, &reopened).matches(&page, &dock, &reopened));
}

#[test]
fn leaving_settings_outside_the_dock_expires_the_old_return_but_not_new_form_controls() {
    use std::sync::Arc;
    let form = Arc::new(());
    let dock = Arc::new(());
    let role = Role::IdeationGeneralist;
    let visit = Visit::new(Help::Runtime, role, &form, &dock);
    let first = Arc::new(());
    assert!(visit.displayed_on(&first));
    assert!(visit.displayed_on(&first));
    let returned = Arc::new(());
    assert!(visit.matches(Some(role), &form, &dock));
    assert!(!visit.displayed_on(&returned));
    let disclosure = Arc::new(());
    let live = AccessClick::new(&returned, &dock, &disclosure);
    assert!(live.matches(&returned, &dock, &disclosure));
    let fresh = Visit::new(Help::Runtime, role, &form, &dock);
    assert!(fresh.displayed_on(&returned));
}
