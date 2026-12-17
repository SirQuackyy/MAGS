//! Fixed synthetic cases, scored via the real SQLite projection, ranker and
//! rendered task packet. The separate contract controls are deterministic
//! assertions, not samples in the retrieval denominator.
use super::*;
use crate::blueprint::{quick_edit_blueprint, FeatureBlueprint, GateState};
use crate::roles::Role;
use serde::Deserialize;
use serde_json::{json, Value};

const SET: &str = include_str!("held_out.json");
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Set {
    schema: u8,
    projects: Vec<Project>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Project {
    name: String,
    cutoff: i64,
    history: Vec<History>,
    queries: Vec<Query>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct History {
    id: String,
    at: i64,
    title: String,
    summary: String,
    checkpoint: Option<String>,
    exclude: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Query {
    ask: String,
    need: BTreeSet<String>,
    first: Option<String>,
}
#[derive(Default)]
struct Counts {
    queries: usize,
    required: usize,
    recovered: usize,
    emitted: usize,
    stale: usize,
    complete: usize,
    first: usize,
    first_correct: usize,
}
impl Counts {
    fn report(&self, project: &str) {
        println!("{project}: evidence recall@5={}/{} ({:.2}%), full sets={}/{}, stale history rows={}/{} ({:.2}%), exact top-one={}/{}",
            self.recovered,self.required,100.0*self.recovered as f64/self.required as f64,self.complete,self.queries,
            self.stale,self.emitted,100.0*self.stale as f64/self.emitted.max(1) as f64,self.first_correct,self.first);
    }
}
fn seed(db: &Db, p: &Project) -> Result<BTreeMap<String, String>> {
    let mut retained = BTreeMap::new();
    for h in &p.history {
        let id = db.create_idea(&p.name, "Synthetic history", "Full-Feature", None)?;
        let gate = if h.exclude.as_deref() == Some("unapproved") {
            GateState::AwaitingApproval
        } else {
            GateState::Approved
        };
        db.set_gate(&id, gate)?;
        let status = if h.exclude.as_deref() == Some("failed") {
            TaskStatus::Failed
        } else {
            TaskStatus::Done
        };
        let node = TaskNode {
            id: h.id.clone(),
            role: Role::UnitySystems,
            title: h.title.clone(),
            detail: String::new(),
            status,
            attempts: 1,
            deps: vec![],
            consumes_assets: vec![],
        };
        db.upsert_tasks(&id, &[node])?;
        db.set_task_summary(&id, &h.id, &h.summary)?;
        db.with(|c| {
            c.execute(
                "UPDATE tasks SET updated_ms=? WHERE idea_id=?",
                params![h.at, id],
            )?;
            if let Some(sha) = &h.checkpoint {
                c.execute(
                    "INSERT INTO artifacts VALUES(?,?,1,?,?)",
                    params![id, h.id, sha, h.at],
                )?;
            }
            // A later checkpoint on an otherwise valid task must not appear
            // in the answer, even if it is the highest numbered artifact.
            c.execute(
                "INSERT INTO artifacts VALUES(?,?,2,?,?)",
                params![id, h.id, "f".repeat(40), p.cutoff + 10],
            )?;
            Ok(())
        })?;
        match h.exclude.as_deref() {
            Some("deleted") => db.meta_set(&format!("mags-deleted:{id}"), "yes")?,
            Some("cancelled") => db.meta_set(&format!("mags-cancelled:{id}"), "yes")?,
            Some("discarded") => db.meta_set(&format!("discarded:{id}"), "yes")?,
            Some("unapproved" | "failed") => {}
            Some("future") => assert!(h.at > p.cutoff),
            None => {
                assert!(h.at <= p.cutoff);
                assert!(retained.insert(h.id.clone(), id).is_none());
            }
            Some(reason) => panic!("unrecognized exclusion {reason}"),
        }
    }
    Ok(retained)
}

#[test]
fn held_out_packet_grounding() -> Result<()> {
    let set: Set = serde_json::from_str(SET)?;
    assert_eq!(set.schema, 1);
    let mut total = Counts::default();
    for project in &set.projects {
        let db = Db::open_in_memory()?;
        let known = seed(&db, project)?;
        let mut counts = Counts::default();
        for (i, q) in project.queries.iter().enumerate() {
            assert!(
                !q.need.is_empty()
                    && q.need.len() <= 5
                    && q.need.iter().all(|id| known.contains_key(id))
            );
            // These inputs are created after the historical cutoff. Other
            // evaluation requests cannot become training documents.
            let mut bp = quick_edit_blueprint("query");
            bp.tasks[0].title = q.ask.clone();
            bp.tasks[0].detail.clear();
            let mut node = bp.to_dag()?.get(&bp.tasks[0].id).unwrap().clone();
            node.status = TaskStatus::Running;
            let current = db.create_idea("question", &q.ask, "Quick-Edit", None)?;
            db.set_blueprint(&current, &bp)?;
            db.set_gate(&current, GateState::Approved)?;
            db.upsert_tasks(&current, std::slice::from_ref(&node))?;
            let packet = related_before(&db, &current, &node, None, project.cutoff)?;
            let rows = packet
                .lines()
                .filter(|l| l.starts_with('{'))
                .map(serde_json::from_str::<Value>)
                .collect::<std::result::Result<Vec<_>, _>>()?;
            assert!(rows.len() <= 5);
            let mut valid = BTreeSet::new();
            for row in &rows {
                let label = row["task"].as_str().unwrap();
                let expected = project
                    .history
                    .iter()
                    .find(|h| h.id == label && h.exclude.is_none());
                let grounded = expected.is_some_and(|h| {
                    row["idea"].as_str() == known.get(label).map(String::as_str)
                        && row["observedMs"] == h.at
                        && row["checkpoint"] == json!(h.checkpoint)
                        && row["title"] == h.title
                        && row["state"] == "done"
                });
                if grounded {
                    assert!(valid.insert(label.to_owned()));
                }
            }
            let hits = q.need.intersection(&valid).count();
            let first = q
                .first
                .as_ref()
                .is_some_and(|winner| rows.first().is_some_and(|r| r["task"] == winner.as_str()));
            if hits < q.need.len() || q.first.is_some() && !first {
                println!(
                    "{} q{} missing={:?}, observed={:?}",
                    project.name,
                    i + 1,
                    q.need.difference(&valid).collect::<Vec<_>>(),
                    rows.iter().map(|r| &r["task"]).collect::<Vec<_>>()
                );
            }
            for metric in [&mut counts, &mut total] {
                metric.queries += 1;
                metric.required += q.need.len();
                metric.recovered += hits;
                metric.emitted += rows.len();
                metric.stale += rows.len() - valid.len();
                metric.complete += usize::from(hits == q.need.len());
                metric.first += usize::from(q.first.is_some());
                metric.first_correct += usize::from(first);
            }
        }
        counts.report(&project.name);
    }
    total.report("all");
    assert_eq!((total.queries, total.required, total.first), (14, 18, 6));
    assert!(total.emitted >= total.recovered && total.emitted > 0);
    assert_eq!(total.stale, 0);
    assert_eq!(total.first_correct, total.first);
    // Two deliberately vocabulary-disjoint paraphrases expose the local
    // ranker's limits. Do not silently skip them when computing the metric.
    assert!(total.recovered >= 16);
    Ok(())
}

fn split_plan() -> Result<FeatureBlueprint> {
    let mut bp = quick_edit_blueprint("Build an observatory lift");
    bp.tasks.clear();
    for (id, role, kind, asset) in [
        ("bell", "audio-sound", "audio", "chime"),
        ("motor", "audio-sound", "audio", "rumble"),
        ("cage", "3d-modeling", "model", "car"),
        ("hinge", "animation-rigging", "animation", "open"),
        ("panel", "2d-ui-design", "sprite", "call-icon"),
    ] {
        bp.assets.push(serde_json::from_value(json!({"id":asset,"kind":kind,"name":asset,"description":"lift","budget":"fixture","clips":[]}))?);
        bp.tasks.push(serde_json::from_value(json!({"id":id,"title":format!("Produce {asset}"),"detail":"Lift assembly","role":role,"deps":[],
              "producesAssets":[asset],"consumesAssets":[]}))?);
    }
    let mut add = |id: &str,
                   role: &str,
                   assets: Vec<&str>,
                   deps: Vec<&str>,
                   contract: Value|
     -> Result<()> {
        bp.tasks.push(serde_json::from_value(json!({"id":id,"title":format!("Lift {id}"),"detail":"Check the lift assembly","role":role,
            "deps":deps,"consumesAssets":assets,"contract":contract}))?);
        Ok(())
    };
    add(
        "wiring",
        "unity-systems",
        vec![],
        vec![],
        json!({
        "requiredFiles":["Assets/Control/Stop.json"],"checks":["changed-files"],
        "outputs":[{"id":"limits","path":"Assets/Control/Stop.json","media":"json","version":3}]}),
    )?;
    add(
        "install",
        "unity-systems",
        vec!["chime", "car"],
        vec![],
        json!({
        "checks":["compile","console"],
        "inputs":[{"producer":"wiring","output":"limits","media":"json","version":3,"optional":false},
                  {"producer":"counterweight","output":"mass","media":"json","version":1,"optional":true}],
        "rules":[{"kind":"advisory","task":"motor","all":[],"none":[]},
                 {"kind":"conditional","task":"hinge","all":["asset/unneeded"],"none":[]}]}),
    )?;
    add(
        "display",
        "unity-systems",
        vec!["call-icon"],
        vec![],
        json!({}),
    )?;
    add(
        "qa",
        "qa-telemetry",
        vec![],
        vec![
            "wiring", "install", "display", "motor", "bell", "cage", "hinge", "panel",
        ],
        json!({"checks":["independent-peers","rendering","console","owner-review"]}),
    )?;
    Ok(bp)
}

#[test]
fn role_owners_required_edges_and_parallel_frontier() -> Result<()> {
    let bp = split_plan()?;
    let mut dag = bp.to_dag()?;
    let names = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
    let direct = |id: &str| {
        dag.get(id)
            .unwrap()
            .deps
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
    };
    assert_eq!(direct("install"), names(&["wiring", "bell", "cage"]));
    assert_eq!(direct("display"), names(&["panel"]));
    let workers = names(&["bell", "motor", "cage", "hinge", "panel", "wiring"]);
    assert_eq!(
        dag.ready(&BTreeSet::new())
            .into_iter()
            .collect::<BTreeSet<_>>(),
        workers
    );
    for (id, role) in [
        ("bell", Role::AudioSound),
        ("motor", Role::AudioSound),
        ("cage", Role::Modeling3d),
        ("hinge", Role::AnimationRigging),
        ("panel", Role::UiDesign2d),
    ] {
        assert_eq!(dag.get(id).unwrap().role, role);
        let mut bad = bp.clone();
        bad.tasks.iter_mut().find(|t| t.id == id).unwrap().role = Role::UnitySystems;
        assert!(bad.to_dag().is_err(), "accepted wrong owner for {id}");
    }
    for id in ["wiring", "bell", "cage"] {
        dag.set_status(id, TaskStatus::Done);
    }
    assert!(!dag.ready(&names(&["chime"])).contains(&"install".into()));
    assert!(dag
        .ready(&names(&["chime", "car"]))
        .contains(&"install".into()));
    assert!(!dag.ready(&names(&["chime", "car"])).contains(&"qa".into()));
    let mut mismatch = bp.clone();
    mismatch
        .tasks
        .iter_mut()
        .find(|t| t.id == "install")
        .unwrap()
        .contract
        .inputs[0]
        .version += 1;
    assert!(mismatch.to_dag().is_err());
    let mut missing = bp.clone();
    missing.tasks.retain(|t| t.id != "wiring");
    for task in &mut missing.tasks {
        task.deps.retain(|id| id != "wiring");
    }
    assert!(missing
        .to_dag()
        .unwrap_err()
        .to_string()
        .contains("missing producer output"));
    Ok(())
}

fn sha(raw: &[u8]) -> String {
    Sha256::digest(raw)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn packet_data(packet: &str) -> Result<Value> {
    let line = packet
        .lines()
        .find(|s| s.starts_with("Task evidence"))
        .expect("missing approved task evidence");
    Ok(serde_json::from_str(&line[line.find('{').unwrap()..])?)
}
// Mirror the stored engine::manifest Input, Delivery and asset descriptors.
// Keep these controls separate from the frozen relevance labels above.
pub(super) fn assignment(bp: &FeatureBlueprint, id: &str, plan: &Value) -> Value {
    let task = bp.tasks.iter().find(|t| t.id == id).unwrap();
    json!({"task":id,"role":task.role,"plan":plan,"scope":task.contract,
        "outputs":task.produces_assets,"predecessors":{},"assets":{},"snapshot":"d".repeat(40)})
}

pub(super) fn delivery(input: &Value, commit: &str, assets: Value) -> Value {
    json!({"input":input,"commit":commit,"tree":"b".repeat(40),"result":"c".repeat(64),
        "assets":assets,"runs":[],"changes":{}})
}

pub(super) fn reviewed(id: i64, name: &str, hash: &str) -> Value {
    json!({"review":id,"revision":1,"source":name,"destination":format!("Assets/{name}"),
        "sha256":hash,"object":"b".repeat(40),"importer":["c".repeat(40),"d".repeat(64)],
        "companions":{},"recipe":sha(b"{}")})
}

#[test]
fn compiled_task_grounding_is_bound_to_receipts_and_candidate() -> Result<()> {
    let db = Db::open_in_memory()?;
    let bp = split_plan()?;
    let dag = bp.to_dag()?;
    let id = db.create_idea("lift", "lift", "Full-Feature", None)?;
    db.set_blueprint(&id, &bp)?;
    db.set_gate(&id, GateState::Approved)?;
    let mut nodes = dag.nodes().cloned().collect::<Vec<_>>();
    for n in &mut nodes {
        n.status = if n.id == "install" {
            TaskStatus::Running
        } else if n.id == "qa" {
            TaskStatus::Pending
        } else {
            TaskStatus::Done
        };
    }
    db.seed_fixture_tasks(&id, &nodes)?;
    let install = nodes.iter().find(|n| n.id == "install").unwrap();
    assert_ne!(
        install.detail,
        bp.tasks.iter().find(|t| t.id == "install").unwrap().detail
    );
    let plan =
        json!({"revision":sha(&serde_json::to_vec(&bp)?),"base":"e".repeat(40),"fallbacks":{}});
    db.meta_set(&format!("plan-v1:{id}"), &plan.to_string())?;
    let mut consumer = assignment(&bp, "install", &plan);
    let mut hashes = BTreeMap::new();
    for (index, producer) in ["wiring", "bell", "cage", "motor"]
        .iter()
        .copied()
        .enumerate()
    {
        let commit = format!("{:040x}", index + 1);
        let original = assignment(&bp, producer, &plan);
        db.meta_set(&format!("inputs-v1:{id}:{producer}"), &original.to_string())?;
        let mut assets = json!({});
        for asset in bp
            .tasks
            .iter()
            .find(|t| t.id == producer)
            .unwrap()
            .produces_assets
            .iter()
        {
            let kind = bp.assets.iter().find(|a| a.id == *asset).unwrap().kind;
            let hash = sha(asset.as_bytes());
            let review = db.insert_review_item(
                &id,
                Some(asset),
                kind,
                dag.get(producer).unwrap().role,
                std::path::Path::new("."),
                asset,
                &json!({}),
                true,
                "",
                &[],
                &hash,
            )?;
            db.decide_review(
                review,
                crate::db::ReviewStatus::Accepted,
                None,
                Some(&format!("Assets/{asset}")),
            )?;
            assets[asset] = reviewed(review, asset, &hash);
            if install.consumes_assets.contains(asset) {
                consumer["assets"][asset] = assets[asset].clone();
            }
        }
        let raw = delivery(&original, &commit, assets).to_string();
        db.meta_set(&format!("output-v1:{id}:{producer}"), &raw)?;
        if producer != "motor" {
            consumer["predecessors"][producer] = json!(commit);
            hashes.insert(producer, sha(raw.as_bytes()));
        }
    }
    db.meta_set(&format!("inputs-v1:{id}:install"), &consumer.to_string())?;
    let get = || -> Result<Value> { packet_data(&related_at(&db, &id, install, None)?) };
    assert_eq!(get()?["savedProducerReceiptSha256"], json!(hashes));
    let accepted = json!({"chime":sha(b"chime"),"car":sha(b"car")});
    assert_eq!(get()?["reviewedAssetSha256"], accepted);
    // An unrelated producer must survive every failed proof. A handoff from a
    // parallel worker with the same role can never replace the required one.
    let mut remaining = hashes.clone();
    remaining.remove("bell");
    let assert_isolated = || -> Result<()> {
        let partial = get()?;
        assert_eq!(partial["savedProducerReceiptSha256"], json!(remaining));
        assert_eq!(partial["reviewedAssetSha256"], json!({"car":sha(b"car")}));
        Ok(())
    };
    for key in ["mags-pause", "mags-drain"] {
        let marker = format!("{key}:{id}/bell");
        db.meta_set(&marker, "1")?;
        assert_isolated()?;
        db.meta_delete(&marker)?;
    }
    let input_key = format!("inputs-v1:{id}:bell");
    let original = db.meta_get(&input_key)?.unwrap();
    let mut changed: Value = serde_json::from_str(&original)?;
    changed["snapshot"] = json!("9".repeat(40));
    db.meta_set(&input_key, &changed.to_string())?;
    assert_isolated()?;
    db.meta_delete(&input_key)?;
    assert_isolated()?;
    db.meta_set(&input_key, &original)?;
    let delivery_key = format!("output-v1:{id}:bell");
    let receipt = db.meta_get(&delivery_key)?.unwrap();
    for (path, replacement) in [
        ("/commit", json!("f".repeat(40))),
        ("/tree", json!("0".repeat(40))),
        ("/input/outputs", json!(["rumble"])),
        ("/assets/chime/importer/1", json!("e".repeat(64))),
        ("/assets/chime/companions", json!({"unreviewed":["a","b"]})),
    ] {
        let mut updated: Value = serde_json::from_str(&receipt)?;
        *updated.pointer_mut(path).unwrap() = replacement;
        db.meta_set(&delivery_key, &updated.to_string())?;
        assert_isolated()?;
    }
    db.meta_set(&delivery_key, &receipt)?;
    assert_eq!(get()?["savedProducerReceiptSha256"], json!(hashes));
    let consumer_key = format!("inputs-v1:{id}:install");
    let mut changed = consumer.clone();
    changed["scope"]["checks"] = json!(["changed-files"]);
    db.meta_set(&consumer_key, &changed.to_string())?;
    assert_eq!(get()?["savedProducerReceiptSha256"], json!({}));
    assert_eq!(get()?["reviewedAssetSha256"], json!({}));
    db.meta_set(&consumer_key, &consumer.to_string())?;
    assert_eq!(get()?["reviewedAssetSha256"], accepted);
    db.with(|c| {
        c.execute(
            "UPDATE tasks SET detail='new scope' WHERE idea_id=? AND task_id='bell'",
            [&id],
        )
    })?;
    assert_isolated()?;
    let mut stale = install.clone();
    stale.detail.push_str(" Add an unauthorized change.");
    db.upsert_tasks(&id, &[stale.clone()])?;
    assert!(related_at(&db, &id, &stale, None)?.is_empty());
    let mut qa = dag.get("qa").unwrap().clone();
    qa.status = TaskStatus::Running;
    db.upsert_tasks(&id, std::slice::from_ref(&qa))?;
    let data = packet_data(&related_at(&db, &id, &qa, None)?)?;
    assert_eq!(
        data["checks"],
        json!(["independent-peers", "rendering", "console", "owner-review"])
    );
    assert_eq!(data["savedProducerReceiptSha256"], json!({}));
    Ok(())
}

#[test]
fn query_expansion_preserves_original_forms_and_keeps_weak_terms_out_of_identity() -> Result<()> {
    let db = Db::open_in_memory()?;
    for (task, title) in [
        ("locks", "Checksum mismatch"),
        ("archive", "Vault ticket"),
        ("bench", "Hydraulic turbine"),
        ("room", "When are there issues with curves?"),
        ("batch", "Cameras"),
    ] {
        let current = db.create_idea("isolated", title, "Full-Feature", None)?;
        db.set_gate(&current, GateState::Approved)?;
        let n = TaskNode {
            id: task.into(),
            title: title.into(),
            detail: String::new(),
            role: Role::UnitySystems,
            consumes_assets: vec![],
            deps: vec![],
            attempts: 1,
            status: TaskStatus::Done,
        };
        db.upsert_tasks(&current, &[n])?;
    }
    let docs = documents(&db, "query", i64::MAX)?;
    let snapshot = db.retrieval.get(&docs)?;
    for (title, expected) in [
        ("Turbines", "bench"),
        ("VaultTickets", "archive"),
        ("Checksums", "locks"),
        ("Cameras", "batch"),
    ] {
        let n = TaskNode {
            id: "find".into(),
            title: title.into(),
            detail: String::new(),
            role: Role::UnitySystems,
            consumes_assets: vec![],
            deps: vec![],
            attempts: 1,
            status: TaskStatus::Running,
        };
        let rows = snapshot.rank(&docs, &n)?;
        assert_eq!(docs[rows[0]].task, expected);
    }
    assert!(query_terms("When are there which should their with?")
        .0
        .is_empty());
    assert!(query_terms("SomeAccessTickets").1.contains("ticket"));
    assert!(!identifiers("SomeAccessTickets").contains("ticket"));
    assert!(query_terms("Cameras").0.contains("cameras"));
    assert!(query_terms("Boxes").0.contains("boxes"));
    assert!(query_terms("Boxes").1.is_empty());
    // A short normalized stem can still find exact title evidence but
    // must not drive weak co-occurrence guesses through a long spelling.
    assert!(query_terms("Cameras").1.contains("camera"));
    let noisy = (0..1200)
        .map(|i| format!("MutableCode{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(query_terms(&noisy).0.len(), 600);
    Ok(())
}
