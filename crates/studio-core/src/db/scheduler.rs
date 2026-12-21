//! Project-local, bounded advisory projection. Every publication still goes
//! through the canonical conditional UPDATE, including its owner and plan fence.
use super::*;
use crate::coordination::Estimate;
use crate::dag::Dag;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Version {
    pub shape: String,
    pub cursor: i64,
    pub schema: i64,
    pub policy: i64,
}
const MAX_GRAPHS: usize = 16;
type Graph = Arc<Mutex<Option<Entry>>>;
type Checkout = (Graph, Option<Graph>, Option<Arc<Mutex<()>>>);

#[derive(Default)]
pub(crate) struct Cache {
    tick: u64,
    graphs: BTreeMap<String, (u64, Graph)>,
    overflow: Arc<Mutex<()>>,
    samples: Option<i64>,
    medians: Arc<BTreeMap<String, u64>>,
}

impl Cache {
    /// Return a handle, never wait for an idea under the project lock. Keep
    /// active handles pinned so two readers of one idea cannot publish out of
    /// order. Return the retired graph for destruction outside the lock.
    fn acquire(&mut self, idea: &str) -> Checkout {
        self.tick = self.tick.wrapping_add(1);
        if let Some((seen, graph)) = self.graphs.get_mut(idea) {
            *seen = self.tick;
            return (graph.clone(), None, None);
        }
        let graph = Graph::default();
        let retired = if self.graphs.len() >= MAX_GRAPHS {
            let Some(old) = self
                .graphs
                .iter()
                .filter(|(_, (_, graph))| Arc::strong_count(graph) == 1)
                .min_by_key(|(_, (seen, _))| *seen)
                .map(|(key, _)| key.clone())
            else {
                // All 16 are in flight. This read uses a private projection
                // without displacing a live slot or publishing to the cache.
                // Serialize overflow builds so a surge cannot allocate an
                // unbounded number of full graphs. Cached hits bypass this.
                return (graph, None, Some(self.overflow.clone()));
            };
            self.graphs.remove(&old).map(|(_, graph)| graph)
        } else {
            None
        };
        self.graphs
            .insert(idea.to_owned(), (self.tick, graph.clone()));
        (graph, retired, None)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ColdPhase {
    Reading,
    Building,
}

struct Entry {
    version: Version,
    held: BTreeSet<String>,
    dag: Arc<Dag>,
    // Aligned with DAG insertion indices, private to this graph generation.
    costs: Vec<u64>,
    weights: Arc<Estimate>,
    medians: BTreeMap<String, u64>,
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
    ) -> Result<Self> {
        let dag = Dag::from_nodes(nodes)?;
        let order = dag.topological_indices();
        let mut costs = vec![0; order.len()];
        let mut weights = Estimate::default();
        // Admission caps the fanout score at 30. If a child already reaches
        // 29 distinct descendants, it and its descendants saturate the parent
        // even when other branches overlap. Smaller cones share a dense mark
        // array and stack, so diamonds count each reachable task exactly once.
        const CAP: usize = 30;
        let mut counts = vec![0usize; order.len()];
        let mut marks = vec![usize::MAX; order.len()];
        let mut stack = Vec::new();
        for &index in order.iter().rev() {
            stack.clear();
            stack.push(index);
            let mut count = 0;
            'walk: while let Some(current) = stack.pop() {
                for &next in dag.children_at(current) {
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
            let id = &dag.node_at(index).id;
            weights.impacted.insert(id.clone(), count);
            // Cold starts already visit each node after its children. Avoid
            // building a second all-node dirty set and enqueueing every edge.
            costs[index] = Self::cost(&dag, index, medians, &costs);
            weights.remaining.insert(id.clone(), costs[index]);
        }
        Ok(Self {
            version,
            held,
            dag: Arc::new(dag),
            costs,
            weights: Arc::new(weights),
            medians: medians.clone(),
        })
    }

    fn cost(dag: &Dag, index: usize, medians: &BTreeMap<String, u64>, costs: &[u64]) -> u64 {
        let node = dag.node_at(index);
        let own = if node.status == TaskStatus::Done {
            0
        } else {
            medians.get(node.role.dir()).copied().unwrap_or(60_000)
        };
        let downstream = dag
            .children_at(index)
            .iter()
            .map(|&child| costs[child])
            .max()
            .unwrap_or(0);
        own.saturating_add(downstream)
    }

    fn update_weights(&mut self, medians: &BTreeMap<String, u64>, affected: HashSet<String>) {
        let samples_changed = &self.medians != medians;
        if !samples_changed && affected.is_empty() {
            return;
        }
        let dag = &self.dag;
        let order = dag.topological_indices();
        let mut pending = affected
            .iter()
            .map(|id| dag.topological_rank(id))
            .collect::<BTreeSet<_>>();
        if samples_changed {
            pending.extend(order.iter().enumerate().filter_map(|(rank, &index)| {
                let role = dag.node_at(index).role.dir();
                (self.medians.get(role) != medians.get(role)).then_some(rank)
            }));
        }
        // Reverse topological priority ensures that a shared ancestor is
        // recomputed once, after every dirty descendant has settled.
        while let Some(rank) = pending.pop_last() {
            let index = order[rank];
            let cost = Self::cost(dag, index, medians, &self.costs);
            if self.costs[index] == cost {
                continue;
            }
            self.costs[index] = cost;
            let node = dag.node_at(index);
            let weights = Arc::make_mut(&mut self.weights);
            *weights
                .remaining
                .get_mut(&node.id)
                .expect("validated task estimate") = cost;
            pending.extend(node.deps.iter().map(|dep| dag.topological_rank(dep)));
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
        self.snapshot_with(idea, shadow, |_| {})
    }

    fn snapshot_with(
        &self,
        idea: &str,
        shadow: bool,
        mut observe: impl FnMut(ColdPhase),
    ) -> Result<View> {
        let (graph, retired, overflow) = self.scheduler.lock().acquire(idea);
        drop(retired);
        let _overflow = overflow.as_ref().map(|gate| gate.lock());
        // Serialize only readers of this idea. No project-wide lock survives
        // SQL work, graph validation, shadow comparison or weight propagation.
        let mut slot = graph.lock();
        let mut conn = match self.snapshot_reader.as_deref() {
            Some(lane) => lane
                .try_lock()
                .unwrap_or_else(|| self.snapshot_spare.as_deref().unwrap_or(lane).lock()),
            None => self.conn.lock(),
        };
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
        let cached = {
            let cache = self.scheduler.lock();
            (cache.samples == Some(samples)).then(|| cache.medians.clone())
        };
        let medians = if let Some(cached) = cached {
            cached
        } else {
            let mut medians = BTreeMap::new();
            for (role, mut times) in crate::coordination::store::history(&tx)? {
                times.sort_unstable();
                medians.insert(role, times[times.len() / 2]);
            }
            let medians = Arc::new(medians);
            let mut cache = self.scheduler.lock();
            // Independent WAL snapshots may finish in reverse order. Always
            // use this transaction's history, never regress the shared sample.
            if cache.samples.is_none_or(|epoch| samples > epoch) {
                cache.medians = medians.clone();
                cache.samples = Some(samples);
            }
            medians
        };
        let mut deltas = Vec::new();
        let mut reuse = slot.as_ref().is_some_and(|e| {
            !version.shape.is_empty()
                && e.version.schema == schema
                && e.version.shape == version.shape
                && e.held == holds
                && e.version.cursor >= 0
                && cursor
                    .checked_sub(e.version.cursor)
                    .is_some_and(|delta| (0..=2048).contains(&delta))
        });
        if reuse {
            let entry = slot.as_ref().unwrap();
            let prior = entry.version.cursor;
            if prior != cursor {
                // A copied or damaged journal may contain unrelated future
                // rows. Only consume the committed window for this snapshot.
                let mut q = tx.prepare_cached(
                    "SELECT cursor,task,status,attempts FROM scheduler_delta
                    WHERE idea=?1 AND cursor>?2 AND cursor<=?3 ORDER BY cursor LIMIT 2048",
                )?;
                let mut rows = q.query(params![idea, prior, cursor])?;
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
                    if prior.checked_add(deltas.len() as i64 + 1) != Some(seq)
                        || entry.dag.get(&id).is_none()
                    {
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
                reuse &= prior.checked_add(deltas.len() as i64) == Some(cursor);
            }
        }
        // The SQL shadow is optional at runtime. A mismatch always switches
        // back to canonical task rows, including attempt counters and holds.
        if !reuse {
            observe(ColdPhase::Reading);
        }
        let canonical = if !reuse || shadow {
            Some(nodes(&tx, idea, &holds)?)
        } else {
            None
        };
        tx.commit()?;
        drop(conn);
        let mut affected = HashSet::new();
        if reuse {
            let entry = slot.as_mut().unwrap();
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
            observe(ColdPhase::Building);
            let fresh = Entry::new(version.clone(), holds, nodes, &medians)?;
            // A fallback can replace task identities. Never apply dirty IDs
            // from the discarded projection to the freshly rebuilt graph.
            affected.clear();
            *slot = Some(fresh);
        }
        let entry = slot.as_mut().unwrap();
        entry.version = version.clone();
        entry.update_weights(&medians, affected);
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
    fn replay_ignores_future_rows_and_rebuilds_on_invalid_cursor_ranges() -> Result<()> {
        let db = Db::open_in_memory()?;
        let id = workflow(&db)?;
        let initial = db.snapshot(&id, false)?;
        db.with(|c| c.execute("UPDATE tasks SET attempts=1 WHERE task_id='a'", []))?;
        db.with(|c| {
            c.execute(
                "INSERT INTO scheduler_delta VALUES(?1,99999,'b','cancelled',7)",
                [&id],
            )
        })?;
        let replay = db.snapshot(&id, false)?;
        assert!(Arc::ptr_eq(&initial.weights, &replay.weights));
        assert_eq!(replay.dag.get("a").unwrap().attempts, 1);
        assert_eq!(replay.dag.get("b").unwrap().status, TaskStatus::Pending);
        let mut previous = replay;
        for cursor in [i64::MIN, i64::MAX, 0] {
            db.with(|c| {
                c.execute(
                    "UPDATE scheduler_versions SET cursor=?1 WHERE idea=?2",
                    params![cursor, id],
                )
            })?;
            let fresh = db.snapshot(&id, false)?;
            assert!(!Arc::ptr_eq(&previous.dag, &fresh.dag));
            assert!(previous.dag.same_scheduler_state(&fresh.dag));
            previous = fresh;
        }
        Ok(())
    }

    #[test]
    fn rollback_journal_keeps_scheduler_on_the_writer_lane() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("fallback.sqlite");
        // Exercise the same final reader selection as Db::open on a real
        // disk file when SQLite reports a different mode than requested.
        let setup = Db::open(&file)?;
        let id = workflow(&setup)?;
        drop(setup);
        let conn = Connection::open(&file)?;
        conn.pragma_update(None, "journal_mode", "DELETE")?;
        let db = Db::with_scheduler_readers(conn, &file)?;
        assert!(db.journal_mode()?.eq_ignore_ascii_case("delete"));
        assert!(db.snapshot_reader.is_none() && db.snapshot_spare.is_none());
        let before = db.scheduler_view(&id)?;
        db.set_task_status(&id, "a", TaskStatus::Done)?;
        assert!(!db.reserve_version(&id, "b", &before.version)?);
        let after = shadow(&db, &id)?;
        assert_eq!(after.dag.ready(&BTreeSet::new()), vec!["b"]);
        assert!(db.reserve_version(&id, "b", &after.version)?);
        Ok(())
    }

    #[test]
    fn marked_copy_repairs_missing_versions_without_resetting_healthy_history() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let file = temp.path().join("copy.sqlite");
        let source = Db::open_in_memory()?;
        let missing = workflow(&source)?;
        let healthy = workflow(&source)?;
        let rewound = workflow(&source)?;
        source.set_task_status(&rewound, "a", TaskStatus::Done)?;
        let prior = source.scheduler_view(&rewound)?.version;
        source.with(|c| {
            c.execute(
                "UPDATE scheduler_versions SET cursor=0 WHERE idea=?1",
                [&rewound],
            )
        })?;
        source.set_task_status(&missing, "a", TaskStatus::Done)?;
        source.set_task_status(&healthy, "b", TaskStatus::Done)?;
        let old = source.scheduler_view(&missing)?.version;
        let kept = source.scheduler_view(&healthy)?.version;
        assert!(old.cursor > 0 && kept.cursor > 0);
        source.with(|c| c.execute("DELETE FROM scheduler_versions WHERE idea=?1", [&missing]))?;
        source.with(|c| {
            c.execute(
                "INSERT INTO scheduler_delta VALUES('ghost',1,'gone','done',1)",
                [],
            )
        })?;
        assert_eq!(source.meta_get("scheduler-v1")?.as_deref(), Some("1"));
        source.with(|c| c.execute("VACUUM INTO ?1", [file.to_str().unwrap()]))?;

        let db = Db::open(&file)?;
        let good = shadow(&db, &healthy)?;
        assert_eq!(good.version.shape, kept.shape);
        assert_eq!(good.version.cursor, kept.cursor);
        let fresh = shadow(&db, &missing)?;
        assert!(!fresh.version.shape.is_empty());
        assert_ne!(fresh.version.shape, old.shape);
        assert_eq!(fresh.version.cursor, 0);
        assert_eq!(fresh.dag.get("a").unwrap().status, TaskStatus::Done);
        assert_eq!(fresh.dag.ready(&BTreeSet::new()), vec!["b"]);
        let rows: Vec<(String, i64, String, String)> = db.with(|c| {
            let mut stmt = c.prepare("SELECT idea,cursor,task,status FROM scheduler_delta")?;
            let items = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            items.collect()
        })?;
        assert_eq!(
            rows,
            vec![(healthy.clone(), kept.cursor, "b".into(), "done".into())]
        );
        let repaired = shadow(&db, &rewound)?;
        assert_ne!(repaired.version.shape, prior.shape);
        assert_eq!(repaired.version.cursor, 0);
        assert_eq!(repaired.dag.get("a").unwrap().status, TaskStatus::Done);
        assert!(db.reserve_version(&rewound, "b", &repaired.version)?);
        assert!(!db.reserve_version(&missing, "b", &old)?);
        assert!(db.reserve_version(&missing, "b", &fresh.version)?);
        let claimed = shadow(&db, &missing)?;
        assert_eq!(claimed.version.cursor, 1);
        drop(db);
        let reopened = Db::open(&file)?;
        let again = shadow(&reopened, &missing)?;
        assert_eq!(again.version.shape, claimed.version.shape);
        assert_eq!(again.version.cursor, claimed.version.cursor);
        assert_eq!(again.dag.get("a").unwrap().status, TaskStatus::Done);
        assert_eq!(again.dag.get("b").unwrap().status, TaskStatus::Running);
        Ok(())
    }

    #[test]
    fn hot_idea_replays_while_another_reads_and_builds_a_cold_graph() -> Result<()> {
        use std::sync::{mpsc, Barrier};
        use std::time::Duration;
        for phase in [ColdPhase::Reading, ColdPhase::Building] {
            let dir = tempfile::tempdir()?;
            let db = Db::open(&dir.path().join("scheduler.sqlite"))?;
            let cold = workflow(&db)?;
            let hot = workflow(&db)?;
            let initial = db.snapshot(&hot, false)?;
            let barrier = Arc::new(Barrier::new(2));
            let (entered, waiting) = mpsc::sync_channel(1);
            let slow = {
                let db = db.clone();
                let cold = cold.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    db.snapshot_with(&cold, true, |at| {
                        if at == phase {
                            entered.send(()).unwrap();
                            barrier.wait();
                        }
                    })
                })
            };
            waiting.recv_timeout(Duration::from_secs(15))?;
            let (sent, done) = mpsc::sync_channel(1);
            let fast = {
                let db = db.clone();
                let hot = hot.clone();
                let cold = cold.clone();
                std::thread::spawn(move || {
                    let advance = || -> Result<View> {
                        db.set_task_status(&cold, "a", TaskStatus::Done)?;
                        db.set_task_status(&hot, "b", TaskStatus::Done)?;
                        db.with(|c| {
                            c.execute(
                                "INSERT INTO worker_samples VALUES(1,'unity-systems',45000)",
                                [],
                            )
                        })?;
                        let result = db.snapshot(&hot, false)?;
                        let baseline = shadow(&db, &hot)?;
                        assert!(baseline.dag.same_scheduler_state(&result.dag));
                        assert_eq!(baseline.weights.remaining, result.weights.remaining);
                        Ok(result)
                    };
                    let _ = sent.send(advance());
                })
            };
            // The barrier, rather than a timing comparison, proves overlap.
            // Always unblock the cold thread before reporting a failure.
            let progress = done.recv_timeout(Duration::from_secs(15));
            barrier.wait();
            let old = slow.join().unwrap()?;
            fast.join().unwrap();
            let current = progress.context("another workflow blocked a hot replay")??;
            assert_eq!(initial.dag.get("b").unwrap().status, TaskStatus::Pending);
            assert_eq!(current.dag.get("b").unwrap().status, TaskStatus::Done);
            assert_eq!(current.weights.remaining["a"], 3 * 45_000);
            assert_eq!(old.dag.get("a").unwrap().status, TaskStatus::Pending);
            assert_eq!(old.weights.remaining["b"], 3 * 60_000);
            assert!(!db.reserve_version(&cold, "b", &old.version)?);
            let next = shadow(&db, &cold)?;
            assert_eq!(next.dag.get("a").unwrap().status, TaskStatus::Done);
            assert_eq!(next.weights.remaining["b"], 3 * 45_000);
            assert_eq!(next.dag.ready(&BTreeSet::new()), vec!["b"]);
        }
        Ok(())
    }

    #[test]
    fn bounded_slots_pin_active_graphs_and_evict_the_idle_lru() {
        let mut cache = Cache::default();
        let held = (0..MAX_GRAPHS)
            .map(|i| cache.acquire(&i.to_string()).0)
            .collect::<Vec<_>>();
        let (transient, retired, gate) = cache.acquire("overflow");
        let gate = gate.unwrap();
        let busy = gate.lock();
        let (_, _, other) = cache.acquire("another");
        assert!(other.unwrap().try_lock().is_none());
        assert!(cache.acquire("0").2.is_none());
        drop(busy);
        assert!(retired.is_none());
        assert_eq!(cache.graphs.len(), MAX_GRAPHS);
        assert!(!cache.graphs.contains_key("overflow"));
        assert!(Arc::ptr_eq(&held[0], &cache.acquire("0").0));
        drop(held);
        let (inserted, retired, gate) = cache.acquire("overflow");
        assert!(gate.is_none());
        assert!(retired.is_some());
        assert!(!Arc::ptr_eq(&transient, &inserted));
        assert_eq!(cache.graphs.len(), MAX_GRAPHS);
        assert!(cache.graphs.contains_key("0"));
        assert!(!cache.graphs.contains_key("1"));
        assert!(Arc::ptr_eq(&inserted, &cache.acquire("overflow").0));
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
    fn transfer_explains_held_slots_without_reissuing_them() -> Result<()> {
        let db = Db::open_in_memory()?;
        let id = workflow(&db)?;
        let reasons = BTreeMap::from([
            ("a".into(), "Ready · waiting for an agent · 8 slots under reduced capacity".into()),
            ("join".into(), "Waiting for a, b".into()),
        ]);
        db.explain_dispatch(&id, &reasons)?;
        db.meta_set("service-drain-v2", "1")?;
        let held = db.decisions(&id)?;
        assert!(held["a"].contains("handoff"));
        assert_eq!(held["join"], reasons["join"]);
        db.with(|c| c.execute_batch("UPDATE dispatch_heartbeat SET at_ms=0; UPDATE tasks SET updated_ms=0; UPDATE dispatch_status SET at_ms=1"))?;
        let held = db.decisions(&id)?;
        assert_eq!(held.len(), 1);
        assert!(held["a"].contains("handoff"));
        db.meta_delete("service-drain-v2")?;
        assert!(db.decisions(&id)?.is_empty());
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
    fn late_completion_with_retained_view_propagates_and_retracts_once() -> Result<()> {
        // The root-only stress case has no estimates upstream. Here a late
        // critical change propagates through 900 ancestors while a reader
        // still owns the preceding snapshot. No timing assertion on a busy CI host.
        let db = Db::open_in_memory()?;
        let id = db.create_idea("retained", "synthetic", "Full-Feature", None)?;
        let mut nodes: Vec<_> = (0..1000usize)
            .map(|i| {
                let mut n = task(&format!("t{i}"), &[]);
                n.deps = (i.saturating_sub(5)..i).map(|j| format!("t{j}")).collect();
                if i < 900 {
                    n.status = TaskStatus::Done;
                }
                n
            })
            .collect();
        nodes.reverse();
        db.upsert_tasks(&id, &nodes)?;
        let mut before = db.snapshot(&id, false)?;
        let mut completion_times = Vec::new();
        for step in 0..60 {
            let complete = step % 2 == 0;
            let status = if complete {
                TaskStatus::Done
            } else {
                TaskStatus::Pending
            };
            let (prior, next) = if complete {
                ("t900", "t901")
            } else {
                ("t901", "t900")
            };
            db.set_task_status(&id, "t900", status)?;
            let start = Instant::now();
            let after = db.snapshot(&id, false)?;
            let ready = after.dag.ready_workers(&BTreeSet::new(), &HashSet::new());
            if complete {
                completion_times.push(start.elapsed());
            }
            assert_eq!(ready, [next]);
            assert_eq!(before.dag.ready(&BTreeSet::new()), [prior]);
            assert_eq!(
                after.weights.remaining["t0"],
                (if complete { 99 } else { 100 }) * 60_000
            );
            assert_eq!(
                before.weights.remaining["t0"],
                (if complete { 100 } else { 99 }) * 60_000
            );
            assert_ne!(before.version.cursor, after.version.cursor);
            assert_eq!(before.version.shape, after.version.shape);
            assert_eq!(after.dag.get("t900").unwrap().attempts, 0);
            before = after;
        }
        completion_times.sort_unstable();
        eprintln!("scheduler retained nodes=1000 edges=4985 observed={} late_change_median={:?} late_change_p95={:?} late_change_max={:?}",
            completion_times.len(), completion_times[14], completion_times[28], completion_times[29]);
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
