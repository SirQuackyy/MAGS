//! Project-local, bounded advisory projection. Every publication still goes
//! through the canonical conditional UPDATE, including its owner and plan fence.
use super::*;
use crate::coordination::Estimate;
use crate::dag::Dag;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Version {
    pub shape: String,
    pub cursor: i64,
    pub schema: i64,
    pub policy: i64,
}
#[derive(Default)]
pub(crate) struct Cache {
    tick: u64,
    graphs: BTreeMap<String, Entry>,
    samples: Option<i64>,
    medians: BTreeMap<String, u64>,
}
struct Entry {
    version: Version,
    held: BTreeSet<String>,
    dag: Arc<Dag>,
    order: Vec<String>,
    position: HashMap<String, usize>,
    weights: Arc<Estimate>,
    medians: BTreeMap<String, u64>,
    seen: u64,
}
pub(crate) struct View {
    pub version: Version,
    pub dag: Arc<Dag>,
    pub weights: Arc<Estimate>,
    pub waits: BTreeMap<String, (String, i64)>,
    deadlines: std::collections::BinaryHeap<std::cmp::Reverse<i64>>,
    pub verdicts: BTreeMap<String, ReviewStatus>,
    pub priority: i64,
    pub held: bool,
    pub approved: bool,
    pub cancelled: bool,
    pub has_links: bool,
    pub pinned: BTreeSet<String>,
}

/// Busy and transient I/O failures do not change eligibility. Keep ownership,
/// offer no work, and re-read from storage after a bounded backoff. Structural
/// and decoding errors need repair and must never fall through to integration.
pub(crate) fn retry_after(error: &anyhow::Error, failures: u32) -> Option<std::time::Duration> {
    use rusqlite::ErrorCode::*;
    match error
        .downcast_ref::<rusqlite::Error>()?
        .sqlite_error_code()?
    {
        DatabaseBusy
        | DatabaseLocked
        | SchemaChanged
        | FileLockingProtocolFailed
        | SystemIoFailure
        | CannotOpen
        | DiskFull => Some(std::time::Duration::from_millis(
            (100_u64 << failures.min(6)).min(3000),
        )),
        _ => None,
    }
}

impl View {
    pub(crate) fn reconcile_after(&self, now: i64) -> std::time::Duration {
        // Never wait indefinitely for a lost notification or a clock step.
        let millis = self
            .deadlines
            .peek()
            .map_or(3000, |d| d.0.saturating_sub(now).clamp(15, 3000));
        std::time::Duration::from_millis(millis as u64)
    }
}

fn names(tx: &Connection, prefix: &str) -> rusqlite::Result<BTreeSet<String>> {
    // A trailing slash precedes '0'. Use an indexed literal range so a
    // workflow ID containing underscores never matches a different workflow.
    let mut q = tx.prepare_cached("SELECT key FROM meta WHERE key>=?1 AND key<?2")?;
    let end = format!("{}0", &prefix[..prefix.len() - 1]);
    let rows = q.query_map(params![prefix, end], |r| r.get::<_, String>(0))?;
    rows.map(|r| r.map(|id| id[prefix.len()..].to_owned()))
        .collect()
}

fn nodes(tx: &Connection, idea: &str, held: &BTreeSet<String>) -> rusqlite::Result<Vec<TaskNode>> {
    // Claims are derived from title/detail, so load them once per graph
    // shape. Summaries, threads, prompts and event bodies are never loaded.
    let mut q=tx.prepare_cached("SELECT task_id,role,title,detail,deps,consumes,status,attempts FROM tasks WHERE idea_id=? ORDER BY rowid")?;
    let rows = q.query_map([idea], |r| {
        let mut n = task_from_row(r)?;
        if held.contains(&n.id) && matches!(n.status, TaskStatus::Pending | TaskStatus::Ready) {
            n.status = TaskStatus::Paused;
        }
        Ok(n)
    })?;
    rows.collect()
}
impl Entry {
    fn new(
        version: Version,
        held: BTreeSet<String>,
        nodes: Vec<TaskNode>,
        medians: &BTreeMap<String, u64>,
        seen: u64,
    ) -> Result<Self> {
        let (dag, order) = Dag::from_nodes_with_order(nodes)?;
        let position: HashMap<_, _> = order
            .iter()
            .cloned()
            .enumerate()
            .map(|(i, k)| (k, i))
            .collect();
        let mut weights = Estimate::default();
        // Admission caps the fanout score at 30. If a child already reaches
        // 29 distinct descendants, it and its descendants saturate the parent
        // even when other branches overlap. Smaller cones share a dense mark
        // array and stack, so diamonds count each reachable task exactly once.
        const CAP: usize = 30;
        let mut counts = vec![0usize; order.len()];
        let mut marks = vec![usize::MAX; order.len()];
        let mut stack = Vec::new();
        for (index, id) in order.iter().enumerate().rev() {
            stack.clear();
            stack.push(index);
            let mut count = 0;
            'walk: while let Some(current) = stack.pop() {
                for child in dag.dependents(&order[current]) {
                    let next = position[child];
                    if marks[next] == index {
                        continue;
                    }
                    if counts[next] >= CAP - 1 || count == CAP - 1 {
                        count = CAP;
                        break 'walk;
                    }
                    marks[next] = index;
                    count += 1;
                    stack.push(next);
                }
            }
            counts[index] = count;
            weights.impacted.insert(id.clone(), count);
            // Cold starts already visit each node after its children. Avoid
            // building a second all-node dirty set and enqueueing every edge.
            let cost = Self::cost(&dag, dag.get(id).unwrap(), medians, &weights);
            weights.remaining.insert(id.clone(), cost);
        }
        Ok(Self {
            version,
            held,
            dag: Arc::new(dag),
            position,
            order,
            weights: Arc::new(weights),
            medians: medians.clone(),
            seen,
        })
    }

    fn cost(
        dag: &Dag,
        node: &TaskNode,
        medians: &BTreeMap<String, u64>,
        weights: &Estimate,
    ) -> u64 {
        let own = if node.status == TaskStatus::Done {
            0
        } else {
            medians.get(node.role.dir()).copied().unwrap_or(60_000)
        };
        let downstream = dag
            .dependents(&node.id)
            .iter()
            .map(|d| weights.remaining[d])
            .max()
            .unwrap_or(0);
        own.saturating_add(downstream)
    }

    fn update_weights(&mut self, medians: &BTreeMap<String, u64>, mut affected: HashSet<String>) {
        let samples_changed = &self.medians != medians;
        if !samples_changed && affected.is_empty() {
            return;
        }
        if samples_changed {
            affected.extend(
                self.order
                    .iter()
                    .filter(|id| {
                        let role = self.dag.get(id).unwrap().role.dir();
                        self.medians.get(role) != medians.get(role)
                    })
                    .cloned(),
            );
        }
        let mut pending = affected
            .into_iter()
            .map(|k| self.position[&k])
            .collect::<BTreeSet<_>>();
        let weights = Arc::make_mut(&mut self.weights);
        // Reverse topological priority ensures that a shared ancestor is
        // recomputed once, after every dirty descendant has settled.
        while let Some(index) = pending.pop_last() {
            let id = &self.order[index];
            let node = self.dag.get(id).unwrap();
            let cost = Self::cost(&self.dag, node, medians, weights);
            if weights.remaining.insert(id.clone(), cost) != Some(cost) {
                pending.extend(node.deps.iter().map(|k| self.position[k]));
            }
        }
        self.medians.clone_from(medians);
    }
}

impl Db {
    pub(crate) fn scheduler_view(&self, idea: &str) -> Result<View> {
        self.snapshot(
            idea,
            cfg!(test) || std::env::var_os("MAGS_SCHEDULER_SHADOW").is_some(),
        )
    }
    fn snapshot(&self, idea: &str, shadow: bool) -> Result<View> {
        let mut cache = self.scheduler.lock();
        let mut conn = self.snapshot_reader.as_ref().unwrap_or(&self.conn).lock();
        let tx = conn.transaction()?;
        let (shape,cursor,policy,samples,schema):(String,i64,i64,i64,i64)=tx.query_row(
            "SELECT coalesce(v.shape,''),coalesce(v.cursor,0),e.policy,e.samples,(SELECT schema_version FROM pragma_schema_version)
             FROM scheduler_epoch e LEFT JOIN scheduler_versions v ON v.idea=? WHERE e.singleton=1",
            [idea],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?)))?;
        let version = Version {
            shape,
            cursor,
            policy,
            schema,
        };
        let holds = names(&tx, &format!("mags-pause:{idea}/"))?;
        let pinned = names(&tx, &format!("cross-input-v1:{idea}/"))?;
        let (held, cancelled, has_links, priority, approved) = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM meta WHERE key='mags-pause:'||?1),
              EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-cancelled:'||?1,'mags-deleted:'||?1)),
              EXISTS(SELECT 1 FROM meta WHERE key='task-links-v1:'||?1),
              COALESCE((SELECT min(priority) FROM backlog WHERE idea_id=?1),3),
              EXISTS(SELECT 1 FROM ideas WHERE id=?1 AND gate='approved')",
            [idea],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?;
        let waits: BTreeMap<String, (String, i64)> = {
            let mut q = tx.prepare_cached(
                "SELECT task_id,resource,ready_ms FROM resource_wait WHERE idea_id=?",
            )?;
            let rows = q.query_map([idea], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let clock = now_ms();
        let deadlines = waits
            .values()
            .filter_map(|(_, at)| (*at > clock).then_some(std::cmp::Reverse(*at)))
            .collect();
        let verdicts = {
            let mut q=tx.prepare_cached("SELECT asset_id,status FROM review_items WHERE idea_id=? AND asset_id IS NOT NULL AND status<>'superseded' ORDER BY id")?;
            let rows = q.query_map([idea], |r| {
                Ok((r.get(0)?, enum_parse(&r.get::<_, String>(1)?)?))
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        if cache.samples != Some(samples) {
            let mut medians = BTreeMap::new();
            for (role, mut times) in crate::coordination::store::history(&tx)? {
                times.sort_unstable();
                medians.insert(role, times[times.len() / 2]);
            }
            cache.medians = medians;
            cache.samples = Some(samples);
        }
        let mut deltas = Vec::new();
        let mut reuse = cache.graphs.get(idea).is_some_and(|e| {
            !version.shape.is_empty()
                && e.version.schema == schema
                && e.version.shape == version.shape
                && e.held == holds
                && (0..=2048).contains(&(cursor - e.version.cursor))
        });
        if reuse {
            let entry = &cache.graphs[idea];
            let prior = entry.version.cursor;
            if prior != cursor {
                let mut q=tx.prepare_cached("SELECT cursor,task,status,attempts FROM scheduler_delta WHERE idea=? AND cursor>? ORDER BY cursor")?;
                let mut rows = q.query(params![idea, prior])?;
                while let Some(r) = rows.next()? {
                    let item = (
                        r.get::<_, i64>(0),
                        r.get::<_, String>(1),
                        r.get::<_, String>(2),
                        r.get::<_, u32>(3),
                    );
                    let (Ok(seq), Ok(id), Ok(status), Ok(attempts)) = item else {
                        reuse = false;
                        break;
                    };
                    let Ok(status) = enum_parse::<TaskStatus>(&status) else {
                        reuse = false;
                        break;
                    };
                    if seq != prior + deltas.len() as i64 + 1 || entry.dag.get(&id).is_none() {
                        reuse = false;
                        break;
                    }
                    let effective = if holds.contains(&id)
                        && matches!(status, TaskStatus::Pending | TaskStatus::Ready)
                    {
                        TaskStatus::Paused
                    } else {
                        status
                    };
                    deltas.push((id, effective, attempts));
                }
                reuse &= prior + deltas.len() as i64 == cursor;
            }
        }
        // The SQL shadow is optional at runtime. A mismatch always switches
        // back to canonical task rows, including attempt counters and holds.
        let canonical = if !reuse || shadow {
            Some(nodes(&tx, idea, &holds)?)
        } else {
            None
        };
        tx.commit()?;
        drop(conn);
        cache.tick = cache.tick.wrapping_add(1);
        let tick = cache.tick;
        let mut affected = HashSet::new();
        if reuse {
            let entry = cache.graphs.get_mut(idea).unwrap();
            if !deltas.is_empty() {
                let dag = Arc::make_mut(&mut entry.dag);
                for (id, status, attempts) in deltas {
                    let before = dag.get(&id).unwrap().status;
                    dag.replay(&id, status, attempts);
                    if (before == TaskStatus::Done) != (status == TaskStatus::Done) {
                        affected.insert(id);
                    }
                }
            }
            if let Some(ref baseline) = canonical {
                let full = Dag::from_nodes(baseline.clone())?;
                if !entry.dag.same_scheduler_state(&full) {
                    #[cfg(not(test))]
                    {
                        reuse = false;
                    }
                    #[cfg(test)]
                    panic!("incremental scheduler diverged from canonical state");
                }
            }
        }
        if !reuse {
            let nodes = canonical.context("Missing authoritative task snapshot")?;
            let fresh = Entry::new(version.clone(), holds, nodes, &cache.medians, tick)?;
            // A fallback can replace task identities. Never apply dirty IDs
            // from the discarded projection to the freshly rebuilt graph.
            affected.clear();
            if !cache.graphs.contains_key(idea) && cache.graphs.len() >= 16 {
                let stale = cache
                    .graphs
                    .iter()
                    .min_by_key(|(_, e)| e.seen)
                    .unwrap()
                    .0
                    .clone();
                cache.graphs.remove(&stale);
            }
            cache.graphs.insert(idea.to_owned(), fresh);
        }
        let Cache {
            graphs, medians, ..
        } = &mut *cache;
        let entry = graphs.get_mut(idea).unwrap();
        entry.seen = tick;
        entry.version = version.clone();
        entry.update_weights(medians, affected);
        Ok(View {
            version,
            dag: entry.dag.clone(),
            weights: entry.weights.clone(),
            waits,
            deadlines,
            verdicts,
            priority,
            held,
            approved,
            cancelled,
            has_links,
            pinned,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::budget::{BudgetRuntime, PausePlan};
    use crate::coordination::{admission::Queue, estimate};
    use std::time::Instant;

    fn task(id: &str, deps: &[&str]) -> TaskNode {
        TaskNode {
            id: id.into(),
            role: Role::UnitySystems,
            title: id.into(),
            detail: format!("Write Assets/{id}.cs"),
            deps: deps.iter().map(|id| id.to_string()).collect(),
            consumes_assets: vec![],
            status: TaskStatus::Pending,
            attempts: 0,
        }
    }
    fn workflow(db: &Db) -> Result<String> {
        let id = db.create_idea("parallel", "workflow", "Full-Feature", None)?;
        db.set_gate(&id, GateState::Approved)?;
        db.upsert_tasks(
            &id,
            &[
                task("a", &[]),
                task("b", &[]),
                task("join", &["a", "b"]),
                task("qa", &["join"]),
            ],
        )?;
        Ok(id)
    }
    fn shadow(db: &Db, id: &str) -> Result<View> {
        let view = db.scheduler_view(id)?;
        let nodes = db
            .tasks(id)?
            .into_iter()
            .map(|(mut n, _, _)| {
                if matches!(n.status, TaskStatus::Pending | TaskStatus::Ready)
                    && db.manually_paused(id, Some(&n.id)).unwrap()
                {
                    n.status = TaskStatus::Paused;
                }
                n
            })
            .collect();
        let baseline = Dag::from_nodes(nodes)?;
        let measured = estimate(&baseline, &db.timing_history()?);
        assert_eq!(measured.remaining, view.weights.remaining);
        for (k, n) in &measured.impacted {
            assert_eq!(view.weights.impacted[k], (*n).min(30));
        }
        let accepted = view
            .verdicts
            .iter()
            .filter_map(|(key, verdict)| {
                matches!(verdict, ReviewStatus::Accepted | ReviewStatus::Imported)
                    .then(|| key.clone())
            })
            .collect::<BTreeSet<_>>();
        let choose = |d: &Dag, stats: &Estimate| {
            let mut q = Queue::default();
            let eligible = d.ready_workers(&accepted, &HashSet::new());
            q.offer(id, d, &eligible, stats, view.priority, 1000);
            (eligible, q.order(1000, 2))
        };
        assert_eq!(
            choose(&view.dag, &view.weights),
            choose(&baseline, &measured)
        );
        assert!(baseline.same_scheduler_state(&view.dag));
        Ok(view)
    }

    #[test]
    fn cold_and_replayed_weights_match_overlapping_cones_and_cap_boundaries() -> Result<()> {
        let db = Db::open_in_memory()?;
        let id = db.create_idea("fanout", "weights", "Full-Feature", None)?;
        let mut graph = vec![
            task("source", &[]),
            task("left", &["source"]),
            task("right", &["source"]),
            task("join", &["left", "right", "left"]),
        ];
        // Two parents reach the same 26 children. Counting paths or summing
        // parent scores gives a wrong answer just below the cap.
        for i in 0..26 {
            graph.push(task(&format!("leaf{i}"), &["join"]));
        }
        // A separate saturated graph is deliberately stored out of topo order.
        for i in 0usize..40 {
            let mut n = task(&format!("chain{i}"), &[]);
            n.deps = (i.saturating_sub(5)..i)
                .map(|j| format!("chain{j}"))
                .collect();
            if i % 2 == 1 {
                n.role = Role::AudioSound;
            }
            graph.push(n);
        }
        graph.reverse();
        db.upsert_tasks(&id, &graph)?;
        let cold = shadow(&db, &id)?;
        assert_eq!(cold.weights.impacted["source"], 29);
        assert_eq!(cold.weights.impacted["chain9"], 30);
        assert_eq!(cold.weights.impacted["chain10"], 29);
        db.with(|c| c.execute_batch(
            "UPDATE tasks SET status='done',attempts=1 WHERE task_id IN ('chain0','chain1','source');
             INSERT INTO worker_samples VALUES(1,'audio-sound',32000);"))?;
        let replay = shadow(&db, &id)?;
        assert_eq!(cold.dag.get("chain1").unwrap().attempts, 0);
        assert_eq!(replay.dag.get("chain1").unwrap().attempts, 1);
        assert_ne!(
            cold.weights.remaining["chain0"],
            replay.weights.remaining["chain0"]
        );
        db.with(|c| {
            c.execute_batch(
                "UPDATE tasks SET status='pending',attempts=2 WHERE task_id='chain1';
             DELETE FROM worker_samples;",
            )
        })?;
        assert_eq!(shadow(&db, &id)?.dag.get("chain1").unwrap().attempts, 2);
        Ok(())
    }

    #[test]
    fn shadow_tracks_asset_reviews_finalizers_owner_holds_and_cancellation() -> Result<()> {
        let db = Db::open_in_memory()?;
        let id = workflow(&db)?;
        let mut consumer = task("join", &["a", "b"]);
        consumer.consumes_assets = vec!["mesh".into()];
        db.upsert_tasks(&id, &[consumer])?;
        let review = db.insert_review_item(
            &id,
            Some("mesh"),
            AssetKind::Model,
            Role::Modeling3d,
            Path::new("."),
            "Assets/Mesh.obj",
            &serde_json::json!({}),
            true,
            "fixture",
            &[],
            "fixture",
        )?;
        let _ = shadow(&db, &id)?;
        db.with(|c| {
            c.execute(
                "UPDATE tasks SET status='done' WHERE task_id IN ('a','b')",
                [],
            )
        })?;
        let pending = shadow(&db, &id)?;
        assert!(pending.dag.ready(&BTreeSet::new()).is_empty());
        db.decide_review(review, ReviewStatus::Accepted, None, None)?;
        let accepted = shadow(&db, &id)?;
        assert_eq!(accepted.verdicts["mesh"], ReviewStatus::Accepted);
        assert_ne!(accepted.version.policy, pending.version.policy);
        let assets = BTreeSet::from(["mesh".to_owned()]);
        let finalizing = HashSet::from(["b".to_owned()]);
        assert!(accepted.dag.ready_workers(&assets, &finalizing).is_empty());
        assert_eq!(
            accepted.dag.ready_workers(&assets, &HashSet::new()),
            vec!["join"]
        );
        assert!(!db.reserve_version(&id, "join", &pending.version)?);
        let hold = format!("mags-pause:{id}/join");
        db.meta_set(&hold, "1")?;
        assert!(!db.reserve_version(&id, "join", &accepted.version)?);
        assert!(shadow(&db, &id)?.dag.ready(&assets).is_empty());
        db.meta_delete(&hold)?;
        let released = shadow(&db, &id)?;
        assert_eq!(released.dag.ready(&assets), vec!["join"]);
        db.meta_set(&format!("mags-cancelled:{id}"), "1")?;
        let stopped = shadow(&db, &id)?;
        assert!(stopped.cancelled);
        assert!(!db.reserve_version(&id, "join", &released.version)?);
        assert!(!db.reserve_version(&id, "join", &stopped.version)?);
        assert_eq!(stopped.dag.get("join").unwrap().attempts, 0);
        Ok(())
    }

    #[test]
    fn shadow_replays_joins_attempts_holds_rollback_and_graph_edits() -> Result<()> {
        let db = Db::open_in_memory()?;
        let id = workflow(&db)?;
        let original = shadow(&db, &id)?;
        let quiet = shadow(&db, &id)?;
        assert!(Arc::ptr_eq(&quiet.dag, &original.dag));
        assert!(Arc::ptr_eq(&quiet.weights, &original.weights));
        db.set_task_status(&id, "a", TaskStatus::Running)?;
        db.with(|c| c.execute("UPDATE tasks SET attempts=attempts+1 WHERE task_id='a'", []))?;
        assert_eq!(shadow(&db, &id)?.dag.get("a").unwrap().attempts, 1);
        db.set_task_status(&id, "a", TaskStatus::Done)?;
        db.set_task_status(&id, "b", TaskStatus::Done)?;
        let ready = shadow(&db, &id)?;
        assert_eq!(ready.dag.ready(&BTreeSet::new()), vec!["join"]);
        assert!(ready
            .dag
            .ready_workers(&BTreeSet::new(), &HashSet::from(["a".to_string()]))
            .is_empty());
        let hold = format!("mags-pause:{id}/join");
        db.meta_set(&hold, "1")?;
        assert!(shadow(&db, &id)?.dag.ready(&BTreeSet::new()).is_empty());
        db.meta_delete(&hold)?;
        db.set_task_status(&id, "b", TaskStatus::Pending)?;
        assert_eq!(shadow(&db, &id)?.dag.ready(&BTreeSet::new()), vec!["b"]);
        db.with(|c| c.execute("UPDATE tasks SET deps='[\"a\"]' WHERE task_id='join'", []))?;
        let edit = shadow(&db, &id)?;
        assert_ne!(ready.version.shape, edit.version.shape);
        assert_eq!(edit.dag.ready(&BTreeSet::new()), vec!["b", "join"]);
        db.with(|c| {
            c.execute(
                "INSERT INTO worker_samples VALUES(2147483647,'unity-systems',45000)",
                [],
            )
        })?;
        shadow(&db, &id)?;
        db.with(|c| c.execute("DELETE FROM worker_samples", []))?;
        let prior = shadow(&db, &id)?;
        db.with(|c| c.execute_batch("BEGIN; UPDATE tasks SET status='cancelled'; ROLLBACK;"))?;
        assert_eq!(shadow(&db, &id)?.version, prior.version);
        db.with(|c| c.execute("UPDATE tasks SET status='cancelled' WHERE task_id='qa'", []))?;
        db.with(|c| c.execute("DELETE FROM scheduler_delta", []))?;
        assert_eq!(
            shadow(&db, &id)?.dag.get("qa").unwrap().status,
            TaskStatus::Cancelled
        );
        db.with(|c| c.execute("CREATE TABLE schema_change(i INTEGER)", []))?;
        assert_ne!(shadow(&db, &id)?.version.schema, prior.version.schema);
        Ok(())
    }

    #[test]
    fn veto_revocation_and_contention_win_over_a_cached_bid() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("scheduler.sqlite");
        let db = Db::open(&file)?;
        let id = workflow(&db)?;
        let peer = Db::open(&file)?;
        let early = shadow(&db, &id)?;
        peer.meta_set(&format!("mags-pause:{id}/a"), "1")?;
        assert!(!db.reserve_version(&id, "a", &early.version)?);
        let held = shadow(&db, &id)?;
        assert!(!db.reserve_version(&id, "a", &held.version)?);
        assert!(db.reserve_version(&id, "b", &held.version)?);
        peer.meta_delete(&format!("mags-pause:{id}/a"))?;
        let current = shadow(&db, &id)?;
        peer.set_gate(&id, GateState::Rejected)?;
        assert!(!db.reserve_version(&id, "a", &current.version)?);
        peer.set_gate(&id, GateState::Approved)?;
        assert!(!db.reserve_version(&id, "a", &current.version)?);
        let current = shadow(&db, &id)?;
        peer.with(|c| {
            c.execute(
                "UPDATE tasks SET detail='Write Assets/different.cs' WHERE task_id='a'",
                [],
            )
        })?;
        assert!(!db.reserve_version(&id, "a", &current.version)?);
        let replaced = shadow(&db, &id)?;
        peer.with(|c| c.execute("INSERT INTO review_items(idea_id,asset_id,kind,role,worktree,path,status,auto_report,auto_pass,sha256,created_ms) VALUES(?,'art','texture','unity-systems','test','p','pending','{}',0,'sample',0)",[&id]))?;
        assert!(!db.reserve_version(&id, "a", &replaced.version)?);
        let veto = shadow(&db, &id)?;
        assert_eq!(veto.verdicts["art"], ReviewStatus::Pending);
        let budget = BudgetRuntime::default();
        budget.apply(
            vec![],
            PausePlan {
                global: Some("budget hold".into()),
                ..Default::default()
            },
            now_ms(),
        );
        assert!(!budget.admit(&id, || panic!("blocked budget cannot claim"))?);
        peer.with(|c| c.execute_batch("BEGIN IMMEDIATE"))?;
        let now = Instant::now();
        assert!(!db.reserve_version(&id, "a", &veto.version)?);
        assert!(now.elapsed() < std::time::Duration::from_secs(2));
        peer.with(|c| c.execute_batch("ROLLBACK"))?;
        assert!(db.reserve_version(&id, "a", &veto.version)?);
        assert!(!peer.reserve_version(&id, "a", &veto.version)?);
        db.set_task_status(&id, "a", TaskStatus::Done)?;
        let done = shadow(&db, &id)?;
        assert!(!db.reserve_version(&id, "a", &done.version)?);
        assert_eq!(
            Db::open(&file)?
                .scheduler_view(&id)?
                .dag
                .get("a")
                .unwrap()
                .status,
            TaskStatus::Done
        );
        Ok(())
    }

    #[test]
    fn passive_observer_never_creates_migrates_or_mutates() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("legacy.sqlite");
        assert!(Db::open_read_only(&file).is_err());
        assert!(!file.exists());
        let writer = Connection::open(&file)?;
        writer.execute_batch("CREATE TABLE legacy (k TEXT PRIMARY KEY);")?;
        let observer = Db::open_read_only(&file)?;
        assert!(observer
            .with(|c| c.execute("INSERT INTO legacy VALUES('x')", []))
            .is_err());
        let count: i64 = writer.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table'",
            [],
            |r| r.get(0),
        )?;
        assert_eq!(count, 1);
        Ok(())
    }

    #[test]
    fn transient_reads_back_off_but_corruption_never_selects_a_merge() {
        let error = |code| {
            anyhow::Error::new(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(code),
                None,
            ))
        };
        for code in [
            rusqlite::ffi::SQLITE_BUSY,
            rusqlite::ffi::SQLITE_LOCKED,
            rusqlite::ffi::SQLITE_FULL,
            rusqlite::ffi::SQLITE_IOERR,
        ] {
            let e = error(code).context("reading eligibility");
            assert_eq!(retry_after(&e, 0).unwrap().as_millis(), 100);
            assert_eq!(retry_after(&e, u32::MAX).unwrap().as_millis(), 3000);
        }
        assert!(retry_after(&error(rusqlite::ffi::SQLITE_CORRUPT), 1).is_none());
        assert!(retry_after(&anyhow::anyhow!("unknown graph"), 1).is_none());
    }

    #[test]
    fn retry_deadline_wakes_the_next_task_and_survives_clock_steps() -> Result<()> {
        let db = Db::open_in_memory()?;
        let id = workflow(&db)?;
        let now = now_ms();
        for (task, after) in [("a", 20_000), ("b", 25_000)] {
            db.with(|c| {
                c.execute(
                    "INSERT INTO resource_wait VALUES(?1,?2,'asset',1,?3)",
                    params![id, task, now + after],
                )
            })?;
        }
        let snap = db.scheduler_view(&id)?;
        assert_eq!(snap.reconcile_after(now + 19_300).as_millis(), 700);
        assert_eq!(snap.reconcile_after(i64::MAX).as_millis(), 15);
        assert_eq!(snap.reconcile_after(i64::MIN).as_millis(), 3000);
        assert!(!db.reserve_version(&id, "a", &snap.version)?);
        Ok(())
    }

    #[test]
    fn indexes_and_heartbeats_do_not_rewrite_quiet_waits() -> Result<()> {
        let db = Db::open_in_memory()?;
        let id = workflow(&db)?;
        for (sql,index) in [
            ("SELECT * FROM checkpoints WHERE idea_id='p' AND task_id='t' ORDER BY step DESC LIMIT 1","checkpoint_history"),
            ("SELECT sum(value) FROM telemetry WHERE kind='spend' AND ts_ms>1","telemetry_by_kind_time"),
        ]{
            let plan:String=db.with(|c|c.query_row(&format!("EXPLAIN QUERY PLAN {sql}"),[],|r|r.get(3)))?;
            assert!(plan.contains(index),"{plan}");
        }
        let reasons = BTreeMap::from([("join".into(), "Waiting for a, b".into())]);
        assert!(db.explain_dispatch(&id, &reasons)?);
        db.with(|c|c.execute_batch("UPDATE dispatch_heartbeat SET at_ms=0; UPDATE tasks SET updated_ms=0; UPDATE dispatch_status SET at_ms=1"))?;
        assert!(db.decisions(&id)?.is_empty());
        assert!(!db.explain_dispatch(&id, &reasons)?);
        assert_eq!(db.decisions(&id)?, reasons);
        assert_eq!(
            db.with(
                |c| c.query_row("SELECT at_ms FROM dispatch_status", [], |r| r
                    .get::<_, i64>(0))
            )?,
            1
        );
        Ok(())
    }

    #[test]
    fn wide_and_deep_synthetic_workloads() -> Result<()> {
        for size in [1_000usize, 10_000] {
            let db = Db::open_in_memory()?;
            let id = db.create_idea("scale", "synthetic", "Full-Feature", None)?;
            let mut nodes = Vec::with_capacity(size);
            for i in 0..size {
                let mut n = task(&format!("t{i}"), &[]);
                n.deps = (i.saturating_sub(5)..i).map(|j| format!("t{j}")).collect();
                nodes.push(n);
            }
            db.upsert_tasks(&id, &nodes)?;
            let start = Instant::now();
            let first = db.snapshot(&id, false)?;
            let cold = start.elapsed();
            let start = Instant::now();
            for _ in 0..20 {
                let next = db.snapshot(&id, false)?;
                assert!(Arc::ptr_eq(&first.dag, &next.dag));
                assert!(Arc::ptr_eq(&first.weights, &next.weights));
            }
            let cached = start.elapsed() / 20;
            let start = Instant::now();
            let rebuild = Dag::from_nodes(db.tasks(&id)?.into_iter().map(|(n, _, _)| n).collect())?;
            let rebuild_time = start.elapsed();
            assert!(rebuild.nodes().eq(first.dag.nodes()));
            assert_eq!(first.weights.impacted["t0"], 30);
            assert_eq!(first.weights.remaining["t0"], size as u64 * 60_000);
            drop(first);
            db.set_task_status(&id, "t0", TaskStatus::Done)?;
            let start = Instant::now();
            let next = db.snapshot(&id, false)?;
            assert_eq!(next.dag.ready(&BTreeSet::new()), vec!["t1"]);
            let replay = start.elapsed();
            eprintln!("scheduler nodes={size} edges={} cold={cold:?} rebuild={rebuild_time:?} hot_mean={cached:?} delta={replay:?}",size*5-15);
            let wide = Dag::from_nodes(
                nodes
                    .into_iter()
                    .map(|mut n| {
                        n.deps.clear();
                        n
                    })
                    .collect(),
            )?;
            let ready = wide.ready(&BTreeSet::new());
            let mut q = Queue::default();
            for clock in [30_000, 29_000] {
                q.offer("wide", &wide, &ready, &Estimate::default(), 3, clock);
            }
            q.offer(
                "small",
                &wide,
                &["t0".into()],
                &Estimate::default(),
                1,
                29_000,
            );
            let (selected, _) = q.order(29_000, 4);
            assert_eq!(selected.len(), 4);
            assert!(selected.iter().any(|k| k.0 == "small"));
            assert_eq!(selected.iter().filter(|k| k.1 == "t0").count(), 1);
        }
        Ok(())
    }
}
