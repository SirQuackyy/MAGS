use super::sim::{simulate, Script};
use super::validate::validate;
use super::*;

fn flat(body: &str) -> TreeDef {
    parse(body, false).unwrap()
}

fn kinds(r: &validate::TreeReport) -> Vec<String> {
    r.findings.iter().map(|f| format!("{}:{}", f.kind, f.subject)).collect()
}

#[test]
fn templates_parse_validate_and_compile_cleanly() {
    for (id, _, body) in TEMPLATES {
        let t = parse(&body.replace("{{NAME}}", "Grunt"), false).unwrap_or_else(|e| panic!("{id}: {e:#}"));
        let r = validate(&t);
        assert_eq!(r.errors(), 0, "{id}: {:?}", kinds(&r));
        assert_eq!(r.warnings(), 0, "{id}: {:?}", kinds(&r));
        let c = compile(&t, &format!("Design/ai/{id}.toml"), "abc").unwrap();
        assert_eq!(c["nodes"].as_array().unwrap().len(), t.nodes.len());
        assert_eq!(c["treeName"], "Grunt");
        // children are indices into nodes
        for n in c["nodes"].as_array().unwrap() {
            for ch in n["children"].as_array().unwrap() {
                assert!((ch.as_u64().unwrap() as usize) < t.nodes.len());
            }
        }
    }
}

#[test]
fn nested_json_flattens_with_generated_ids() {
    let t = parse(
        r#"{"name":"Bat","root":{"type":"selector","children":[
            {"type":"sequence","name":"Fight","children":[{"type":"condition","name":"CanSeeTarget"},{"type":"action","name":"Chase"}]},
            {"type":"action","name":"Patrol"},
            {"type":"action","name":"Patrol"}]}}"#,
        true,
    )
    .unwrap();
    assert_eq!(t.root, "selector");
    let ids: Vec<&str> = t.nodes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids, ["selector", "fight", "canseetarget", "chase", "patrol", "patrol_2"]);
    assert_eq!(t.node("selector").unwrap().children, ["fight", "patrol", "patrol_2"]);
    // a second Patrol after a Patrol that can't fail… Patrol can fail (no waypoints), so no warning
    let r = validate(&t);
    assert_eq!(r.errors(), 0, "{:?}", kinds(&r));
}

#[test]
fn structural_errors_are_reported() {
    let t = flat(
        r#"
name = "Broken"
root = "root"
[[node]]
id = "root"
type = "selector"
children = ["a", "ghost", "inv"]
[[node]]
id = "a"
type = "action"
name = "Teleport"
[[node]]
id = "inv"
type = "inverter"
children = []
[[node]]
id = "lonely"
type = "condition"
name = "CanSeeTarget"
[[node]]
id = "loop"
type = "sequence"
children = ["loop2"]
[[node]]
id = "loop2"
type = "sequence"
children = ["loop"]
"#,
    );
    let r = validate(&t);
    let k = kinds(&r);
    for want in ["unknown-action:a", "missing-child:root", "decorator-children:inv", "orphan:lonely", "orphan:loop"] {
        assert!(k.iter().any(|x| x == want), "missing {want} in {k:?}");
    }
    assert!(compile(&t, "x", "y").is_err(), "compile refuses trees with errors");
}

#[test]
fn blackboard_keys_and_types_are_checked() {
    let t = flat(
        r#"
name = "Keys"
root = "root"
[blackboard]
alert = "bool"
dest = "vector3"
target = "float"
[[node]]
id = "root"
type = "sequence"
children = ["c1", "c2", "m", "s"]
[[node]]
id = "c1"
type = "condition"
name = "IsTrue"
args = { key = "alert" }
[[node]]
id = "c2"
type = "condition"
name = "IsTrue"
args = { key = "nope" }
[[node]]
id = "m"
type = "action"
name = "MoveTo"
args = { key = "dest", speed = 4 }
[[node]]
id = "s"
type = "action"
name = "SetBool"
args = { key = "dest" }
"#,
    );
    let r = validate(&t);
    let k = kinds(&r);
    assert!(k.contains(&"missing-key:c2".into()), "{k:?}");
    assert!(k.contains(&"key-type:s".into()), "SetBool on a vector3: {k:?}");
    assert!(k.contains(&"reserved-key:key:target".into()), "{k:?}");
    assert!(!k.iter().any(|x| x.ends_with(":m")), "MoveTo on a vector3 is fine: {k:?}");
    assert_eq!(r.keys_used.get("alert").map(String::as_str), Some("bool"));
}

#[test]
fn missing_args_and_bad_values() {
    let t = flat(
        r#"
name = "Args"
root = "root"
[[node]]
id = "root"
type = "sequence"
children = ["w", "c", "cmp"]
[[node]]
id = "w"
type = "action"
name = "Wait"
[[node]]
id = "c"
type = "condition"
name = "HealthBelow"
args = { value = "lots" }
[[node]]
id = "cmp"
type = "condition"
name = "CompareFloat"
args = { key = "health", op = "~", value = 0.5 }
"#,
    );
    let k = kinds(&validate(&t));
    assert!(k.contains(&"missing-arg:w".into()), "{k:?}");
    assert!(k.contains(&"bad-arg:c".into()), "{k:?}");
    assert!(k.contains(&"bad-arg:cmp".into()), "{k:?}");
}

#[test]
fn unreachable_children_after_never_failing_or_never_succeeding_nodes() {
    let t = flat(
        r#"
name = "Flow"
root = "root"
[[node]]
id = "root"
type = "selector"
children = ["idle", "never"]
[[node]]
id = "idle"
type = "sequence"
children = ["patrol", "after"]
[[node]]
id = "patrol"
type = "action"
name = "Patrol"
[[node]]
id = "after"
type = "action"
name = "Wait"
args = { seconds = 1 }
[[node]]
id = "never"
type = "action"
name = "Log"
args = { message = "x" }
"#,
    );
    let k = kinds(&validate(&t));
    assert!(k.contains(&"unreachable-child:after".into()), "Patrol never succeeds: {k:?}");
    // the sequence (idle) can't succeed but can fail (Patrol fails without waypoints) → `never` stays reachable
    assert!(!k.contains(&"unreachable-child:never".into()), "{k:?}");

    let t2 = flat(
        r#"
name = "Flow2"
root = "root"
[[node]]
id = "root"
type = "selector"
children = ["safe", "dead"]
[[node]]
id = "safe"
type = "succeeder"
children = ["c"]
[[node]]
id = "c"
type = "condition"
name = "CanSeeTarget"
[[node]]
id = "dead"
type = "action"
name = "Patrol"
"#,
    );
    let k2 = kinds(&validate(&t2));
    assert!(k2.contains(&"unreachable-child:dead".into()), "succeeder never fails: {k2:?}");
}

#[test]
fn repeater_without_exit_under_parallel_is_flagged() {
    let t = flat(
        r#"
name = "Par"
root = "root"
[[node]]
id = "root"
type = "parallel"
policy = "all"
children = ["loop", "look"]
[[node]]
id = "loop"
type = "repeater"
children = ["w"]
[[node]]
id = "w"
type = "action"
name = "Wait"
args = { seconds = 1 }
[[node]]
id = "look"
type = "action"
name = "LookAt"
args = { key = "target" }
"#,
    );
    let r = validate(&t);
    let k = kinds(&r);
    assert!(k.contains(&"parallel-forever:loop".into()), "{k:?}");
    let f = r.findings.iter().find(|f| f.kind == "parallel-forever").unwrap();
    assert_eq!(f.severity, Severity::Warning);
}

// --------------------------------------------------------------- tick semantics

fn script(ticks: usize) -> Script {
    Script { ticks, dt: Some(0.1), ..Script::default() }
}

#[test]
fn reactive_selector_preempts_a_running_lower_priority_child() {
    let t = flat(
        r#"
name = "S"
root = "root"
[[node]]
id = "root"
type = "selector"
children = ["fight", "patrol"]
[[node]]
id = "fight"
type = "sequence"
children = ["sees", "chase"]
[[node]]
id = "sees"
type = "condition"
name = "CanSeeTarget"
[[node]]
id = "chase"
type = "action"
name = "Chase"
[[node]]
id = "patrol"
type = "action"
name = "Patrol"
"#,
    );
    let mut s = script(4);
    s.conditions.insert("sees".into(), vec![false, false, true, false]);
    s.actions.insert("chase".into(), vec![Status::Running]);
    s.actions.insert("patrol".into(), vec![Status::Running]);
    let tr = simulate(&t, s).unwrap();
    assert_eq!(tr[0].running_path, ["root", "patrol"]);
    assert_eq!(tr[1].running_path, ["root", "patrol"]);
    // sees the target: fight wins, patrol is aborted
    assert_eq!(tr[2].running_path, ["root", "fight", "chase"]);
    assert!(tr[2].aborted.contains(&"patrol".to_string()));
    // loses it: the sequence fails at `sees`, chase is aborted, patrol resumes
    assert_eq!(tr[3].running_path, ["root", "patrol"]);
    // the guard condition fails → the sequence fails (normally) and its running Chase is aborted
    assert_eq!(tr[3].aborted, ["chase"]);
    assert!(tr[3].ticked.iter().any(|(id, st)| id == "fight" && *st == Status::Failure));
}

#[test]
fn sequence_resumes_at_running_child_and_fails_fast() {
    let t = flat(
        r#"
name = "Q"
root = "seq"
[[node]]
id = "seq"
type = "sequence"
children = ["a", "b", "c"]
[[node]]
id = "a"
type = "action"
name = "Wait"
args = { seconds = 1 }
[[node]]
id = "b"
type = "action"
name = "MoveTo"
args = { key = "home" }
[[node]]
id = "c"
type = "action"
name = "Log"
args = { message = "done" }
"#,
    );
    let mut s = script(4);
    s.actions.insert("a".into(), vec![Status::Success]);
    s.actions.insert("b".into(), vec![Status::Running, Status::Running, Status::Success]);
    let tr = simulate(&t, s.clone()).unwrap();
    assert_eq!(tr[0].root, Status::Running);
    // tick 1 resumes at b: a is not ticked again
    assert!(!tr[1].ticked.iter().any(|(id, _)| id == "a"), "{:?}", tr[1].ticked);
    assert_eq!(tr[2].root, Status::Success);
    assert!(tr[2].ticked.iter().any(|(id, st)| id == "c" && *st == Status::Success));

    s.actions.insert("b".into(), vec![Status::Failure]);
    let tr = simulate(&t, s).unwrap();
    assert_eq!(tr[0].root, Status::Failure);
    assert!(!tr[0].ticked.iter().any(|(id, _)| id == "c"));
}

#[test]
fn parallel_policies() {
    let body = |policy: &str| {
        format!(
            r#"
name = "P"
root = "p"
[[node]]
id = "p"
type = "parallel"
policy = "{policy}"
children = ["x", "y"]
[[node]]
id = "x"
type = "action"
name = "Wait"
args = {{ seconds = 1 }}
[[node]]
id = "y"
type = "action"
name = "Wait"
args = {{ seconds = 1 }}
"#
        )
    };
    let mut s = script(3);
    s.actions.insert("x".into(), vec![Status::Running, Status::Success]);
    s.actions.insert("y".into(), vec![Status::Running, Status::Running, Status::Success]);
    let all = flat(&body("all"));
    let tr = simulate(&all, s.clone()).unwrap();
    assert_eq!([tr[0].root, tr[1].root, tr[2].root], [Status::Running, Status::Running, Status::Success]);
    // x finished at tick 1 and is not ticked again at tick 2
    assert!(!tr[2].ticked.iter().any(|(id, _)| id == "x"));
    let one = flat(&body("one"));
    let tr = simulate(&one, s.clone()).unwrap();
    assert_eq!(tr[1].root, Status::Success);
    assert!(tr[1].aborted.contains(&"y".to_string()), "the still-running sibling is aborted");
    s.actions.insert("x".into(), vec![Status::Failure]);
    let tr = simulate(&all, s).unwrap();
    assert_eq!(tr[0].root, Status::Failure);
}

#[test]
fn decorators_inverter_repeater_cooldown() {
    let t = flat(
        r#"
name = "D"
root = "rep"
[[node]]
id = "rep"
type = "repeater"
count = 3
children = ["cd"]
[[node]]
id = "cd"
type = "cooldown"
seconds = 0.25
children = ["inv"]
[[node]]
id = "inv"
type = "inverter"
children = ["c"]
[[node]]
id = "c"
type = "condition"
name = "CanSeeTarget"
"#,
    );
    let mut s = script(8);
    s.conditions.insert("c".into(), vec![false]); // inverter → success every time it runs
    let tr = simulate(&t, s).unwrap();
    // tick0 success (1), ticks 1-2 cooldown → Failure (2, 3 completions) → repeater done at tick 2
    let roots: Vec<Status> = tr.iter().map(|x| x.root).collect();
    assert_eq!(&roots[..3], &[Status::Running, Status::Running, Status::Success], "{roots:?}");
    let cd: Vec<Status> = tr.iter().map(|x| x.ticked.iter().find(|(id, _)| id == "cd").unwrap().1).collect();
    assert_eq!(&cd[..4], &[Status::Success, Status::Failure, Status::Failure, Status::Success], "cooldown 0.25s at 0.1s/tick: {cd:?}");
}

#[test]
fn utility_picks_best_score_with_hysteresis() {
    let t = parse(&TEMPLATES[2].2.replace("{{NAME}}", "C"), false).unwrap();
    let mut s = script(4);
    s.values.insert("can_see".into(), vec![0.0, 1.0, 1.0, 1.0]);
    s.values.insert("health".into(), vec![1.0, 0.25, 0.25, 0.95]);
    s.actions.insert("flee".into(), vec![Status::Running]);
    s.actions.insert("rest".into(), vec![Status::Running]);
    s.actions.insert("wander".into(), vec![Status::Running]);
    let tr = simulate(&t, s).unwrap();
    assert_eq!(tr[0].running_path, ["root", "wander"]); // healthy, nothing seen
    assert_eq!(tr[1].running_path, ["root", "flee"]); // sees threat at low health
    assert_eq!(tr[2].running_path, ["root", "flee"]);
    // back to health 0.95: flee still scores 1 × inverse(0.2..1 at 0.95) ≈ 0.06 < wander 0.3 → switches
    assert_eq!(tr[3].running_path, ["root", "wander"]);
}

#[test]
fn consideration_curves() {
    let c = |curve: &str| Consideration { key: "k".into(), curve: curve.into(), min: 0.0, max: 10.0, threshold: 5.0, weight: 1.0 };
    assert!((c("linear").evaluate(2.5) - 0.25).abs() < 1e-9);
    assert!((c("inverse").evaluate(2.5) - 0.75).abs() < 1e-9);
    assert_eq!(c("step").evaluate(4.9), 0.0);
    assert_eq!(c("step").evaluate(5.0), 1.0);
    assert_eq!(c("bool").evaluate(1.0), 1.0);
    assert_eq!(c("linear").evaluate(99.0), 1.0);
}

#[test]
fn toml_round_trip_and_graph_with_live_status() {
    let t = parse(&TEMPLATES[0].2.replace("{{NAME}}", "Grunt"), false).unwrap();
    let text = t.to_toml().unwrap();
    let back = parse(&text, false).unwrap();
    assert_eq!(back, t);
    let mut live = BTreeMap::new();
    live.insert("patrol".to_string(), Status::Running);
    let g = to_graph(&t, &[], Some(&live));
    assert_eq!(g.nodes[0].id, "root");
    assert_eq!(g.nodes.iter().find(|n| n.id == "patrol").unwrap().kind, "action · running");
    assert_eq!(g.edges.len(), t.nodes.len() - 1);
}

#[test]
fn files_templates_and_asset_paths() {
    let d = tempfile::tempdir().unwrap();
    let rel = create_from_template(d.path(), "melee", "Cave Grunt").unwrap();
    assert_eq!(rel, "Design/ai/cave_grunt.toml");
    assert!(create_from_template(d.path(), "melee", "cave grunt").is_err(), "never overwrites");
    let files = list(d.path());
    assert_eq!(files.len(), 1);
    let (t, text) = load(d.path(), &rel).unwrap();
    assert_eq!(t.name, "CaveGrunt");
    assert_eq!(default_asset_path(&t), "Assets/_Project/AI/CaveGrunt.asset");
    assert_eq!(source_hash(&text).len(), 16);
    assert!(load(d.path(), "../etc/passwd").is_err());
    let mut t2 = t.clone();
    t2.nodes[0].name = "Top".into();
    save(d.path(), &rel, &t2).unwrap();
    assert_eq!(load(d.path(), &rel).unwrap().0.nodes[0].name, "Top");
}

#[test]
fn custom_leaves_are_accepted_and_passed_through() {
    let t = flat(
        r#"
name = "Custom"
root = "root"
custom = ["Shoot"]
[[node]]
id = "root"
type = "sequence"
children = ["shoot"]
[[node]]
id = "shoot"
type = "action"
name = "Shoot"
args = { burst = 3, weapon = "rifle" }
"#,
    );
    let r = validate(&t);
    assert_eq!(r.errors(), 0, "{:?}", kinds(&r));
    let c = compile(&t, "Design/ai/custom.toml", "h").unwrap();
    let args = c["nodes"][1]["args"].as_array().unwrap();
    assert!(args.iter().any(|a| a["key"] == "burst" && a["value"] == "3"));
    assert!(args.iter().any(|a| a["key"] == "weapon" && a["value"] == "rifle"));
}

#[test]
fn editing_ops() {
    let mut t = parse(&TEMPLATES[0].2.replace("{{NAME}}", "E"), false).unwrap();
    let id = t.add_child("root", NodeType::Action, "Wait").unwrap();
    assert_eq!(id, "wait");
    assert_eq!(t.node("wait").unwrap().args.get("seconds"), Some(&serde_json::json!(0.0)), "required args get a placeholder");
    assert!(t.add_child("patrol", NodeType::Action, "Log").is_err(), "leaves have no children");
    t.set_arg("attack", "range", "3.5").unwrap();
    assert_eq!(t.node("attack").unwrap().args["range"], serde_json::json!(3.5));
    t.set_arg("attack", "range", "").unwrap();
    assert!(!t.node("attack").unwrap().args.contains_key("range"));
    assert!(t.set_arg("attack", "bad key", "1").is_err());
    t.move_node("wait", -1).unwrap();
    assert_eq!(t.node("root").unwrap().children, ["flee", "fight", "search", "wait", "patrol"]);
    let removed = t.remove_node("fight").unwrap();
    assert_eq!(removed, 4, "fight + sees_target + chase + attack");
    assert!(t.node("chase").is_none());
    assert!(!t.node("root").unwrap().children.contains(&"fight".to_string()));
    assert!(t.remove_node("root").is_err());
    t.set_key("alerted", "bool").unwrap();
    assert!(t.set_key("x", "matrix").is_err());
    let r = validate(&t);
    assert_eq!(r.errors(), 0, "{:?}", kinds(&r));
    // a decorator takes one child
    let cd = t.add_child("root", NodeType::Cooldown, "").unwrap();
    t.add_child(&cd, NodeType::Condition, "CanSeeTarget").unwrap();
    assert!(t.add_child(&cd, NodeType::Condition, "CanHearTarget").is_err());
}

#[test]
fn rust_catalog_matches_the_csharp_runtime() {
    let leaves = include_str!("../../../studio-templates/starter/AI/BTLeaves.cs");
    let brain = include_str!("../../../studio-templates/starter/AI/EnemyBrain.cs");
    let nodes = include_str!("../../../studio-templates/starter/AI/BTNodes.cs");
    for l in catalog::LEAVES {
        assert!(leaves.contains(&format!("[\"{}\"] =", l.name)), "{} is not registered in BTLeaves.cs", l.name);
        for a in l.args {
            assert!(leaves.contains(&format!("\"{}\"", a.name)), "{}.{} is not read in BTLeaves.cs", l.name, a.name);
        }
    }
    for (k, _, _) in catalog::RESERVED_KEYS {
        assert!(brain.contains(&format!("Board.Define(\"{k}\"")), "reserved key {k} is not defined by EnemyBrain");
    }
    for t in ["selector", "sequence", "parallel", "utility", "inverter", "succeeder", "repeater", "cooldown", "condition", "action"] {
        assert!(nodes.contains(&format!("case \"{t}\":")), "BTBuilder doesn't build `{t}`");
    }
    // every field the compiler emits exists on BehaviourTreeAsset / BTNodeData
    let asset = include_str!("../../../studio-templates/starter/AI/BehaviourTreeAsset.cs");
    let t = parse(&TEMPLATES[2].2.replace("{{NAME}}", "U"), false).unwrap();
    let c = compile(&t, "x", "y").unwrap();
    for k in c.as_object().unwrap().keys() {
        assert!(asset.contains(&format!(" {k}")), "BehaviourTreeAsset has no field `{k}`");
    }
    for k in c["nodes"][0].as_object().unwrap().keys() {
        assert!(asset.contains(&format!(" {k}")), "BTNodeData has no field `{k}`");
    }
}

#[test]
fn selected_tree_save_keeps_newer_file_and_the_other_project() {
    let pier = tempfile::tempdir().unwrap();
    let foundry = tempfile::tempdir().unwrap();
    let path = create_from_template(pier.path(), "melee", "guards").unwrap();
    create_from_template(foundry.path(), "ranged", "guards").unwrap();
    let (mut draft, baseline) = load(pier.path(), &path).unwrap();
    let (_, other) = load(foundry.path(), &path).unwrap();
    draft.name = "Pier Guards".into();
    let newer = format!("# external edit\n{baseline}");
    std::fs::write(pier.path().join(&path), &newer).unwrap();
    assert!(save_selected(pier.path(), &path, &baseline, &draft).unwrap_err()
        .to_string().contains("changed on disk"));
    assert_eq!(load(pier.path(), &path).unwrap().1, newer);
    let saved = save_selected(pier.path(), &path, &newer, &draft).unwrap();
    assert_ne!(saved, newer);
    assert_eq!(load(pier.path(), &path).unwrap().0.name, "Pier Guards");
    assert_eq!(load(pier.path(), &path).unwrap().1, saved);
    assert_eq!(load(foundry.path(), &path).unwrap().1, other);
}

#[test]
fn runtime_trace_requires_matching_source_path_and_revision() {
    use super::bridge::{Snapshot, WatchResult};

    let old: Snapshot = serde_json::from_str(r#"{"frame":42,"path":["root"]}"#).unwrap();
    assert_eq!(old.path, ["root"]);
    assert!(!old.matches_source("Design/ai/guards.toml", "original"));

    let snapshot: Snapshot = serde_json::from_str(
        r#"{"sourcePath":"Design/ai/guards.toml","sourceHash":"original","path":["root"]}"#,
    ).unwrap();
    assert!(snapshot.matches_source("Design/ai/guards.toml", "original"));
    assert!(!snapshot.matches_source("Design/ai/other.toml", "original"));
    assert!(!snapshot.matches_source("Design/ai/guards.toml", "revised"));
    let missing: WatchResult = serde_json::from_str(
        r#"{"playing":true,"error":"no running enemy with that id"}"#,
    ).unwrap();
    assert_eq!(missing.error.as_deref(), Some("no running enemy with that id"));
}
