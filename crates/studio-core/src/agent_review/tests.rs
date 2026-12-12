use super::proposals::*;
use super::*;

const DAY: i64 = 86_400_000;

fn task(role: Role, status: &str, n: usize, at: i64) -> TaskRow {
    TaskRow { idea: format!("idea-{n}"), task: format!("t{n}"), role, status: status.into(), attempts: 1, retries: i64::from(status == "failed"), updated_ms: at }
}

fn data(now: i64) -> ReviewData {
    let mut d = ReviewData::default();
    for n in 0..9 {
        d.tasks.push(task(Role::UnitySystems, "done", n, now - DAY));
        d.usage.push(UsageRow { idea: Some(format!("idea-{n}")), task: Some(format!("t{n}")), role: Role::UnitySystems, tokens: 300_000 });
    }
    d.tasks.push(task(Role::UnitySystems, "failed", 9, now - DAY));
    for n in 10..16 {
        d.tasks.push(task(Role::Modeling3d, if n < 12 { "done" } else { "failed" }, n, now - 3 * DAY));
        d.usage.push(UsageRow { idea: Some(format!("idea-{n}")), task: Some(format!("t{n}")), role: Role::Modeling3d, tokens: 50_000 });
    }
    d.tasks.push(task(Role::QaTelemetry, "done", 20, now - 2 * DAY));
    d.tasks.push(task(Role::QaTelemetry, "running", 21, now - 2 * DAY));
    d.usage.push(UsageRow { idea: Some("idea-20".into()), task: Some("t20".into()), role: Role::QaTelemetry, tokens: 40_000 });
    d.threads.push(ThreadRow { idea: Some("idea-1".into()), task: Some("t1".into()), role: Role::UnitySystems, started_ms: now - DAY, last_ms: now - DAY + 30 * 60_000 });
    d.reviews.push(ReviewRow { idea: "idea-10".into(), role: Role::Modeling3d, status: "rejected".into(), feedback: Some("too many triangles for a prop, over the 3k tris budget".into()), at_ms: now - 3 * DAY });
    d.reviews.push(ReviewRow { idea: "idea-11".into(), role: Role::Modeling3d, status: "sent-back".into(), feedback: Some("triangles budget exceeded again; decimate the mesh".into()), at_ms: now - 3 * DAY });
    d.reviews.push(ReviewRow { idea: "idea-12".into(), role: Role::Modeling3d, status: "accepted".into(), feedback: None, at_ms: now - 3 * DAY });
    d.gates.push(GateFailure { idea: Some("idea-1".into()), kind: GateKind::CodeHealth, role: Some(Role::UnitySystems), message: "code-health [getcomponent-in-update] A.cs:3 GetComponent in Update".into(), at_ms: now - DAY });
    d.tier1.push(Tier1Row { idea: "idea-30".into(), decision: "reject".into(), text: "scope too big".into(), at_ms: now - DAY });
    d.tier1_rejected_ideas = 1;
    d.ab.push(AbOutcome { winner: "gpt-a · high".into(), loser: "gpt-b · low".into() });
    d
}

#[test]
fn aggregates_per_role() {
    let now = 100 * DAY;
    let stats = aggregate(&data(now), now, 0);
    let sys = stats.iter().find(|s| s.role == Some(Role::UnitySystems)).unwrap();
    assert_eq!((sys.tasks, sys.done, sys.failed), (10, 9, 1));
    assert_eq!(sys.success_rate, Some(0.9));
    assert_eq!(sys.retries, 1);
    assert_eq!(sys.tokens, 2_700_000);
    assert_eq!(sys.tokens_per_task, Some(270_000.0));
    assert_eq!(sys.minutes_per_task, Some(3.0));
    assert_eq!(sys.gate_failures.get(&GateKind::CodeHealth), Some(&1));
    assert_eq!(sys.weekly_success.len(), 8);
    assert_eq!(sys.weekly_success[7], Some(0.9), "this week");
    let m3 = stats.iter().find(|s| s.role == Some(Role::Modeling3d)).unwrap();
    assert_eq!((m3.tier2_total, m3.tier2_rejected), (3, 2));
    assert!((m3.success_rate.unwrap() - 2.0 / 6.0).abs() < 1e-9);
    let qa = stats.iter().find(|s| s.role == Some(Role::QaTelemetry)).unwrap();
    assert_eq!((qa.tasks, qa.success_rate), (2, Some(1.0)), "running tasks don't count as finished");
    let orch = stats.iter().find(|s| s.role == Some(Role::Orchestrator)).unwrap();
    assert_eq!(orch.tier1_rejected, 2, "telemetry + older rejected ideas");
    assert!(stats.iter().all(|s| s.role != Some(Role::AudioSound)), "roles without activity are skipped");
    // since filter: only newer rows
    let recent = aggregate(&data(now), now, now - 2 * DAY);
    assert!(recent.iter().all(|s| s.role != Some(Role::Modeling3d)));
    assert_eq!(recent.iter().find(|s| s.role == Some(Role::Orchestrator)).unwrap().tier1_rejected, 1, "the old-ideas count only applies to the all-time view");
}

#[test]
fn classifies_gate_violations() {
    assert_eq!(classify_violation("code-health [find-in-update] A.cs:3 FindObjectOfType"), (GateKind::CodeHealth, None));
    assert_eq!(classify_violation("architecture [layer-dependency] UI/X.cs:9 uses Gameplay"), (GateKind::Architecture, None));
    assert_eq!(classify_violation("coverage: new public type(s) without a test: Foo"), (GateKind::Coverage, None));
    assert_eq!(classify_violation("save-data: no ISaveMigration upgrades v1 → v2"), (GateKind::SaveData, None));
    assert_eq!(classify_violation("3d-modeling: Assets/_Project/Scripts/Evil.cs"), (GateKind::WriteScope, Some(Role::Modeling3d)));
    assert_eq!(classify_violation("unity-systems: code-health [x] y"), (GateKind::Other, Some(Role::UnitySystems)));
    assert_eq!(classify_violation("golden: 2 view(s) differ"), (GateKind::Golden, None));
    assert_eq!(classify_violation("something odd"), (GateKind::Other, None));
}

#[test]
fn clusters_feedback_by_shared_terms() {
    let texts = vec![
        (Some(Role::Modeling3d), "too many triangles for a prop, over the budget".to_string()),
        (Some(Role::Modeling3d), "triangles budget exceeded again".to_string()),
        (Some(Role::Modeling3d), "Triangles: 12k, budget 3k".to_string()),
        (Some(Role::UnitySystems), "GetComponent called every frame in Update".to_string()),
        (Some(Role::UnitySystems), "cache the GetComponent result instead of calling it in Update".to_string()),
        (Some(Role::AudioSound), "loudness too low".to_string()),
    ];
    let c = cluster(&texts, 5);
    assert_eq!(c.len(), 2, "{c:#?}");
    assert_eq!(c[0].count, 3);
    assert!(c[0].label.contains("triangles") || c[0].label.contains("budget"), "{}", c[0].label);
    assert_eq!(c[0].roles, vec![Role::Modeling3d]);
    assert!(c[1].label.contains("getcomponent") || c[1].label.contains("update"), "{}", c[1].label);
    assert!(c[0].examples.len() <= 3 && c[0].examples[0].len() <= c[0].examples.last().unwrap().len());
    assert!(cluster(&[], 5).is_empty());
    assert_eq!(cluster(&texts, 1).len(), 1);
    assert_eq!(super::cluster::tokens("The GetComponent() in Update, line 42!"), vec!["getcomponent", "update"]);
}

#[test]
fn routing_advice_rules() {
    let now = 100 * DAY;
    let stats = aggregate(&data(now), now, 0);
    let mut routes = BTreeMap::new();
    routes.insert(Role::UnitySystems, ModelChoice::new(Some("gpt-big"), Some("high")));
    routes.insert(Role::Modeling3d, ModelChoice::new(Some("gpt-big"), Some("low")));
    let adv = routing_advice(&stats, &routes);
    let sys = adv.iter().find(|a| a.role == Role::UnitySystems).expect("cheaper advice for the heavy, reliable role");
    assert_eq!((sys.kind, sys.suggested.effort.as_deref()), (AdviceKind::Cheaper, Some("medium")));
    let m3 = adv.iter().find(|a| a.role == Role::Modeling3d).expect("stronger advice for the failing role");
    assert_eq!((m3.kind, m3.suggested.effort.as_deref()), (AdviceKind::Stronger, Some("medium")));
    assert!(adv.iter().all(|a| a.role != Role::QaTelemetry), "too few tasks");

    // a failing local route goes back to the cloud
    routes.insert(Role::Modeling3d, ModelChoice::new(Some("qwen"), None).with_provider(Some("local")));
    let adv = routing_advice(&stats, &routes);
    let m3 = adv.iter().find(|a| a.role == Role::Modeling3d).unwrap();
    assert_eq!(m3.suggested.provider.as_deref(), Some("cloud"));
    // medium effort + heavy: no cheaper advice (only high/xhigh are lowered)
    routes.insert(Role::UnitySystems, ModelChoice::new(Some("gpt-big"), Some("medium")));
    assert!(routing_advice(&stats, &routes).iter().all(|a| a.role != Role::UnitySystems));
    assert_eq!(effort_step(Some("xhigh"), true), None);
    assert_eq!(effort_step(None, false).as_deref(), Some("low"));
}

#[test]
fn stats_json_and_ab_scores() {
    let now = 100 * DAY;
    let d = data(now);
    let stats = aggregate(&d, now, 0);
    let ab = ab_scores(&d);
    assert_eq!(ab.get("gpt-a · high"), Some(&(1, 0)));
    let j = stats_json(&stats, &cluster(&failure_texts(&d), 5), &[], &ab);
    assert!(j["roles"].as_array().unwrap().iter().any(|r| r["role"] == "unity-systems" && r["successRate"] == 90.0));
    assert_eq!(j["abOutcomes"][0]["wins"], 1);
    assert!(!failure_texts(&d).is_empty());
}

const AGENT: &str = "# 3D Modeling\n\n## Rules\n\n- Keep props under 3k tris.\n- Use the style bible.\n";

#[test]
fn proposal_edits_diff_and_accept_flow() {
    let edits = vec![Edit { find: "- Keep props under 3k tris.".into(), replace: "- Keep props under 3k tris: run mesh_budget_and_rig_auditor before submitting and decimate if over.".into() }];
    let new = apply_edits(AGENT, &edits).unwrap();
    assert!(new.contains("run mesh_budget_and_rig_auditor"));
    assert!(apply_edits(AGENT, &[Edit { find: "- ".into(), replace: "* ".into() }]).unwrap_err().to_string().contains("occurs 2 times"));
    assert!(apply_edits(AGENT, &[Edit { find: "missing".into(), replace: "x".into() }]).is_err());
    assert!(apply_edits(AGENT, &[]).is_err());
    let appended = apply_edits(AGENT, &[Edit { find: String::new(), replace: "## Budget\n\nCheck triangles first.".into() }]).unwrap();
    assert!(appended.ends_with("## Budget\n\nCheck triangles first.\n"));
    let diff = line_diff(AGENT, &new);
    assert_eq!(diff.iter().filter(|(o, _)| *o == DiffOp::Del).count(), 1);
    assert_eq!(diff.iter().filter(|(o, _)| *o == DiffOp::Add).count(), 1);
    assert_eq!(diff.iter().filter(|(o, _)| *o == DiffOp::Same).count(), AGENT.lines().count() - 1);

    // answer validation: wrong file, missing file and bad edit are dropped
    let stats = RoleStats { role: Some(Role::Modeling3d), tasks: 6, done: 2, failed: 4, success_rate: Some(1.0 / 3.0), ..Default::default() };
    let answer = json!({"proposals": [
        {"file": ".gamedev-agent/3d-modeling/AGENT.md", "title": "Check the budget", "rationale": "2 of 3 rejections were over budget", "expectedEffect": "fewer Tier-2 rejections", "edits": edits},
        {"file": ".gamedev-agent/unity-systems/AGENT.md", "title": "Wrong role", "rationale": "", "expectedEffect": "", "edits": [{"find": "", "replace": "x"}]},
        {"file": ".gamedev-agent/GLOBAL_RULES.md", "title": "No such file", "rationale": "", "expectedEffect": "", "edits": [{"find": "", "replace": "x"}]},
        {"file": "./.gamedev-agent/3d-modeling/AGENT.md", "title": "Bad edit", "rationale": "", "expectedEffect": "", "edits": [{"find": "nope", "replace": "x"}]}
    ]});
    let files = |f: &str| (f == ".gamedev-agent/3d-modeling/AGENT.md").then(|| AGENT.to_string());
    let (props, dropped) = from_answer(Role::Modeling3d, &answer, &files, &stats, 42);
    assert_eq!(props.len(), 1, "{dropped:?}");
    assert_eq!(dropped.len(), 3);
    assert_eq!(props[0].baseline.as_ref().unwrap().tasks, 6);
    assert!(prompt(Role::Modeling3d, &stats, &["too many tris".into()], AGENT, "# Rules").contains("too many tris"));
    assert_eq!(schema()["properties"]["proposals"]["maxItems"], 3);

    // accept writes + commits only that file; a stale proposal is refused
    let repo = crate::worktree::tests::init_repo();
    let root = repo.path();
    std::fs::create_dir_all(root.join(".gamedev-agent/3d-modeling")).unwrap();
    std::fs::write(root.join(".gamedev-agent/3d-modeling/AGENT.md"), AGENT).unwrap();
    crate::worktree::commit_all(root, "bundle").unwrap();
    std::fs::write(root.join("other.txt"), "unrelated").unwrap();
    let mut p = props[0].clone();
    let commit = accept(root, &mut p, 50).unwrap();
    assert!(commit.is_some());
    assert_eq!(p.status, ProposalStatus::Accepted);
    assert!(std::fs::read_to_string(root.join(".gamedev-agent/3d-modeling/AGENT.md")).unwrap().contains("mesh_budget_and_rig_auditor"));
    let committed = crate::worktree::git(root, &["show", "--name-only", "--format=", "HEAD"]).unwrap();
    assert_eq!(committed.trim(), ".gamedev-agent/3d-modeling/AGENT.md", "only the bundle file is committed");
    assert!(accept(root, &mut p, 51).is_err(), "already accepted");
    let mut stale = props[0].clone();
    assert!(accept(root, &mut stale, 52).unwrap_err().to_string().contains("changed since"));
    reject(&mut stale, 53);
    assert_eq!((stale.status, stale.decided_ms), (ProposalStatus::Rejected, Some(53)));
}

#[test]
fn loads_from_the_db_and_records_hooks() {
    let t = tempfile::tempdir().unwrap();
    let db = crate::db::Db::open(&t.path().join("studio.db")).unwrap();
    record_merge(&db, "idea-1", &[Role::UnitySystems], &["code-health [x] A.cs:1 y".into(), "3d-modeling: Assets/_Project/Scripts/B.cs".into()], &["studio/idea-1/audio-sound".into()]);
    record_merge(&db, "idea-2", &[], &[], &[]);
    record_tier1(&db, "idea-3", "constraints", "keep it under 3 screens");
    let mut p = vec![];
    save_all(&db, &p).unwrap();
    p.push(Proposal {
        id: "x".into(),
        role: Role::Modeling3d,
        file: agent_md(Role::Modeling3d),
        title: "t".into(),
        rationale: String::new(),
        expected_effect: String::new(),
        edits: vec![],
        base_hash: String::new(),
        status: ProposalStatus::Pending,
        created_ms: 1,
        decided_ms: None,
        baseline: None,
        commit: None,
    });
    save_all(&db, &p).unwrap();
    assert_eq!(load_all(&db).len(), 1);
    let d = load(&db).unwrap();
    assert_eq!(d.gates.len(), 3, "{:?}", d.gates);
    assert!(d.gates.iter().any(|g| g.kind == GateKind::CodeHealth && g.role == Some(Role::UnitySystems)), "unattributed → the single role");
    assert!(d.gates.iter().any(|g| g.kind == GateKind::WriteScope && g.role == Some(Role::Modeling3d)));
    assert!(d.gates.iter().any(|g| g.kind == GateKind::Conflict && g.role == Some(Role::AudioSound)));
    assert_eq!(d.tier1.len(), 1);
    assert_eq!(d.tier1[0].decision, "constraints");
    assert!(allowed_file(Role::Modeling3d, GLOBAL_RULES) && !allowed_file(Role::Modeling3d, ".gamedev-agent/unity-systems/AGENT.md"));
}
