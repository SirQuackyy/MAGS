//! Fair admission across workflow loops. No worker holds a permit while waiting for a second resource.
use super::*;
use crate::roles::Role;
use parking_lot::Mutex;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::{Arc, LazyLock};
type Key = (String, String);

// Priority, critical path and age decide normal admissions. After three
// successful starts elsewhere, use the oldest outstanding workflow turn
// first. A newly arriving high-score workflow cannot inherit an old turn.
const FAIR_AFTER: u64 = 3;
const FRESH_MS: i64 = 7_500;

struct Turn {
    since: u64,
    last: u64,
    seen: i64,
}

#[derive(Default)]
pub struct Queue {
    waiting: BTreeMap<Key, Bid>,
    active: BTreeMap<Key, Bid>,
    turns: HashMap<String, Turn>,
    workflow_limit: Option<usize>,
    yielding: Option<String>,
    serial: u64,
    reduction: Option<Reduction>,
    limits: BTreeMap<&'static str, usize>,
}

struct Reduction {
    slots: usize,
    recover_at: i64,
    cause: &'static str,
}
const RECOVERY_MS: i64 = 30_000;
#[derive(Clone)]
struct Bid {
    first: i64,
    seen: i64,
    score: i64,
    files: BTreeSet<String>,
    pool: &'static str,
}
pub fn claims(n: &TaskNode) -> BTreeSet<String> {
    static PATH: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)\b(?:assets|docs|packages|projectsettings|design|tests)/[a-z0-9_./-]+\.[a-z0-9_]+").unwrap()
    });
    let text = format!("{} {}", n.title, n.detail);
    let mut set = BTreeSet::new();
    static GUID: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?i)\bguid\s*[:=]\s*([a-f0-9]{32})\b").unwrap());
    for g in GUID.captures_iter(&text).take(64) {
        set.insert(format!("guid:{}", g[1].to_ascii_lowercase()));
    }
    for quoted in text.split(['`', '"']).skip(1).step_by(2).take(64) {
        let path = quoted.trim().replace('\\', "/").to_ascii_lowercase();
        if path.starts_with("assets/")
            && path.len() <= 512
            && !path.contains("..")
            && !path.contains('\n')
        {
            set.insert(path.trim_end_matches(".meta").to_owned());
        }
    }
    for m in PATH.find_iter(&text).take(64) {
        let before = text[..m.start()]
            .split(['.', '\n', ';'])
            .next_back()
            .unwrap_or("")
            .to_lowercase();
        if [
            "read-only",
            "do not modify",
            "do not change",
            "inspect only",
            "frozen",
            "read only",
        ]
        .iter()
        .any(|s| before.contains(s))
        {
            continue;
        }
        let path = m.as_str().to_ascii_lowercase();
        set.insert(path.trim_end_matches(".meta").to_owned());
    }
    set
}
pub(crate) fn approved_doc_checkout(n: &TaskNode, contract: &crate::blueprint::TaskContract) -> bool {
    n.role == Role::Orchestrator && !contract.read_only
        && contract.targets.iter().any(|path| {
            path.starts_with("Docs/") && crate::guard::WriteGuard::new(n.role, None)
                .check_rel(path.trim_end_matches('/')).is_allowed()
        })
}

pub fn needs_doc_checkout(n: &TaskNode) -> bool {
    n.role == Role::Orchestrator
        && claims(n).iter().any(|v| v.starts_with("docs/"))
        && [
            "write ",
            "create ",
            "save ",
            "update ",
            "publish ",
            "author ",
            "document ",
            "edit ",
            "revise ",
            "record ",
        ]
        .iter()
        .any(|v| {
            format!("{} {}", n.title, n.detail)
                .to_lowercase()
                .contains(v)
        })
}
pub fn pool(n: &TaskNode) -> &'static str {
    match n.role {
        Role::QaTelemetry => "Verification",
        Role::Modeling3d | Role::AnimationRigging => "3D",
        Role::AudioSound => "Audio",
        Role::UiDesign2d => "Art and UI",
        Role::UnitySystems => "Implementation",
        _ => "Planning",
    }
}
pub fn age_ms() -> i64 {
    crate::db::now_ms()
}
/// A pending network request owns no capacity, paths, or queue position.
/// Keep the original nomination score for a fresh, conditional reservation.
pub(crate) struct Suspended(Vec<(Key, Bid)>);

pub struct Lease {
    key: Key,
    queue: Arc<Mutex<Queue>>,
    counted: bool,
}
impl Lease {
    /// Count a turn only after the durable task claim has succeeded. A
    /// nomination, a failed budget/owner fence or a dropped permit costs none.
    pub(crate) fn admitted(&mut self) {
        if self.counted {
            return;
        }
        self.counted = true;
        let mut queue = self.queue.lock();
        queue.serial = queue.serial.saturating_add(1);
        let serial = queue.serial;
        if let Some(turn) = queue.turns.get_mut(&self.key.0) {
            turn.since = serial;
            turn.last = serial;
        }
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.queue.lock().active.remove(&self.key);
    }
}
impl Queue {
    // AIMD only limits future claims, never interrupts existing workers.
    pub fn pressure(&mut self, now: i64, max: usize) {
        self.pressure_from(now, max, "local resource pressure");
    }

    pub(crate) fn pressure_from(&mut self, now: i64, max: usize, cause: &'static str) {
        let cooling = self.reduction.as_ref().is_some_and(|r| now < r.recover_at);
        let current = self.ceiling(now, max);
        self.reduction = Some(Reduction {
            slots: if cooling { current } else { (current / 2).max(1) },
            recover_at: now.saturating_add(RECOVERY_MS),
            cause,
        });
    }

    pub fn ceiling(&mut self, now: i64, max: usize) -> usize {
        let max = max.max(1);
        // A configured limit is not a pressure sample. A healthy queue follows
        // configuration immediately, including after a previous low setting.
        let Some(reduction) = &mut self.reduction else { return max };
        if now >= reduction.recover_at {
            // The meter runs even when there are no bidders. Credit every
            // elapsed interval since its last sustained high reading.
            let periods = now.saturating_sub(reduction.recover_at) / RECOVERY_MS + 1;
            reduction.slots = reduction.slots.saturating_add(
                usize::try_from(periods).unwrap_or(usize::MAX),
            );
            if reduction.slots >= max {
                self.reduction = None;
                return max;
            }
            reduction.recover_at = reduction.recover_at
                .saturating_add(periods.saturating_mul(RECOVERY_MS));
        }
        reduction.slots.min(max)
    }
    pub fn set_pool_limits(&mut self, limits: &BTreeMap<String, usize>) {
        self.limits.clear();
        for (id, label) in [
            ("3d", "3D"),
            ("art", "Art and UI"),
            ("audio", "Audio"),
            ("implementation", "Implementation"),
            ("verification", "Verification"),
            ("planning", "Planning"),
        ] {
            if let Some(limit) = limits.get(id).copied().filter(|v| *v > 0) {
                self.limits.insert(label, limit);
            }
        }
    }
    pub(crate) fn set_workflow_limit(&mut self, limit: Option<usize>) {
        self.workflow_limit = limit.map(|v| v.max(1));
    }

    pub fn withdraw(&mut self, idea: &str) {
        self.defer(idea);
        self.turns.remove(idea);
    }

    pub(crate) fn defer(&mut self, idea: &str) {
        // A feature-limit race needs a new offer, not a lost queue position.
        self.waiting.retain(|(i, _), _| i != idea);
    }

    pub(crate) fn suspend(&mut self, idea: &str, task: &str) -> Option<Suspended> {
        if !self.waiting.contains_key(&(idea.to_owned(), task.to_owned())) {
            return None;
        }
        // Only one scheduling loop owns this workflow. None of its other
        // bids can be taken until the pending request has returned.
        Some(Suspended(self.waiting.extract_if(.., |(i, _), _| i == idea).collect()))
    }

    pub(crate) fn restore(&mut self, Suspended(bids): Suspended) {
        let now = age_ms();
        for (key, mut bid) in bids {
            bid.first = bid.first.min(now);
            bid.seen = now;
            self.waiting.insert(key, bid);
        }
    }

    /// A resource or checkpoint can change while a nominated worker is
    /// waiting on the semaphore. Do not let that stale bid hold the next slot.
    pub(crate) fn withdraw_task(&mut self, idea: &str, task: &str) -> bool {
        let key = (idea.to_owned(), task.to_owned());
        if self.waiting.remove(&key).is_none() {
            return false;
        }
        if self
            .waiting
            .range((key.0, String::new())..)
            .next()
            .is_none_or(|((i, _), _)| i != idea)
        {
            self.turns.remove(idea);
        }
        true
    }
    pub fn offer(
        &mut self,
        idea: &str,
        dag: &Dag,
        eligible: &[String],
        estimate: &Estimate,
        priority: i64,
        now: i64,
    ) {
        let offered: std::collections::HashSet<&str> =
            eligible.iter().map(String::as_str).collect();
        self.waiting.retain(|(i, t), b| {
            // Rebase the wait on a backward clock step. Future timestamps
            // must not keep stale offers in the queue indefinitely.
            if now < b.seen {
                b.first = now.saturating_sub(b.seen.saturating_sub(b.first));
                b.seen = now;
            }
            now.saturating_sub(b.seen) < 10_000 && (i != idea || offered.contains(t.as_str()))
        });
        self.turns.retain(|_, turn| {
            turn.seen = turn.seen.min(now);
            now.saturating_sub(turn.seen) <= FRESH_MS
        });
        let mut waiting = false;
        for id in eligible {
            let Some(n) = dag.get(id) else { continue };
            let key = (idea.to_owned(), id.clone());
            if self.active.contains_key(&key) {
                continue;
            }
            waiting = true;
            let score = (5 - priority.clamp(1, 5)) * 25
                + (estimate.remaining.get(id).copied().unwrap_or(0) / 60_000).min(60) as i64
                + estimate.impacted.get(id).copied().unwrap_or(0).min(30) as i64
                + if n.attempts > 0 { 10 } else { 0 };
            let bid = self.waiting.entry(key).or_insert_with(|| Bid {
                first: now,
                seen: now,
                score,
                files: BTreeSet::new(),
                pool: pool(n),
            });
            bid.seen = now;
            bid.score = score;
            bid.files = claims(n);
            bid.pool = pool(n);
        }
        if waiting {
            self.turns
                .entry(idea.to_owned())
                .or_insert(Turn {
                    since: self.serial,
                    last: 0,
                    seen: now,
                })
                .seen = now;
        } else {
            self.turns.remove(idea);
        }
    }
    /// Greedy independent set over declared paths. Aging eventually outranks fresh work.
    pub fn order(&mut self, now: i64, max: usize) -> (Vec<Key>, BTreeMap<Key, String>) {
        self.select(now, max, true)
    }
    fn select(&mut self, now: i64, max: usize, explain: bool) -> (Vec<Key>, BTreeMap<Key, String>) {
        let cap = self.ceiling(now, max);
        if !explain && self.active.len() >= cap {
            return Default::default();
        }
        let mut heap = BinaryHeap::new();
        let mut waits = BTreeMap::new();
        let mut busy = BTreeMap::new();
        let mut count = BTreeMap::new();
        let mut pools = BTreeMap::new();
        for (key, b) in &self.active {
            for path in &b.files {
                busy.insert(path.clone(), key.clone());
            }
            *count.entry(key.0.clone()).or_insert(0i64) += 1;
            *pools.entry(b.pool).or_insert(0i64) += 1;
        }
        let feature_cap = self.workflow_limit.unwrap_or(usize::MAX);
        let mut rotate = false;
        for (key, b) in &self.waiting {
            if now.saturating_sub(b.seen) > FRESH_MS {
                continue;
            }
            let score = b.score + now.saturating_sub(b.first).max(0) / 2000
                - count.get(&key.0).copied().unwrap_or_default() * 80
                - pools.get(b.pool).copied().unwrap_or_default() * 12;
            let turn = self.turns.get(&key.0);
            let missed = turn.map_or(0, |t| self.serial.saturating_sub(t.since));
            let overdue = if missed >= FAIR_AFTER { missed } else { 0 };
            // An external workflow may need a whole feature slot. A stale
            // offer, a shared file or an exhausted license cannot request it.
            if !rotate
                && overdue > 0
                && count.len() >= feature_cap
                && !count.contains_key(&key.0)
                && b.files.iter().all(|file| !busy.contains_key(file))
                && self.limits.get(b.pool).is_none_or(|&limit| {
                    (pools.get(b.pool).copied().unwrap_or_default() as usize) < limit
                })
            {
                rotate = true;
            }
            heap.push((
                overdue,
                score,
                Reverse(turn.map_or(0, |t| t.last)),
                Reverse(key.clone()),
            ));
        }
        // Let one incumbent finish naturally before replacing its workers.
        // Pick the fewest active leases, then the most recently served owner.
        // This affects only new nominations. Other workflows may keep filling
        // capacity, and the final owner count remains guarded in the engine.
        // Keep the same owner until its last lease settles. Re-electing on
        // every completion lets two rolling workflows alternate yielding
        // while neither ever gives up its final slot.
        if !rotate {
            self.yielding = None;
        } else if self
            .yielding
            .as_ref()
            .is_none_or(|id| !count.contains_key(id))
        {
            self.yielding = count
                .iter()
                .min_by_key(|(idea, n)| (**n, Reverse(self.turns.get(*idea).map_or(0, |t| t.last))))
                .map(|(idea, _)| idea.clone());
        }
        let mut owners: HashSet<_> = count.keys().cloned().collect();
        let mut deferred = std::collections::VecDeque::new();
        let mut round = HashSet::new();
        let mut winners = vec![];
        loop {
            if !explain && winners.len() + self.active.len() >= cap {
                break;
            }
            let key = if let Some((_, _, _, Reverse(k))) = heap.pop() {
                // A blocked task must not spend its workflow's fair turn.
                if round.contains(&k.0) {
                    deferred.push_back(k);
                    continue;
                }
                k
            } else if let Some(k) = deferred.pop_front() {
                k
            } else {
                break;
            };
            let bid = &self.waiting[&key];
            if let Some(owner) = bid.files.iter().find_map(|f| busy.get(f)) {
                if !explain {
                    continue;
                }
                waits.insert(
                    key,
                    format!("Waiting for shared file access held by {}", owner.1),
                );
                continue;
            }
            if let Some(&limit) = self.limits.get(bid.pool) {
                if pools.get(bid.pool).copied().unwrap_or_default() as usize >= limit {
                    if !explain {
                        continue;
                    }
                    waits.insert(
                        key,
                        format!(
                            "Ready · waiting for {} capacity · limit {}",
                            bid.pool, limit
                        ),
                    );
                    continue;
                }
            }
            if self.yielding.as_ref() == Some(&key.0) {
                if explain {
                    waits.insert(
                        key,
                        "Ready · next workflow turn reserved when current tasks finish".into(),
                    );
                }
                continue;
            }
            if owners.len() >= feature_cap && !owners.contains(&key.0) {
                if explain {
                    waits.insert(
                        key,
                        format!("Ready · waiting for a workflow slot · limit {feature_cap}"),
                    );
                }
                continue;
            }
            if winners.len() + self.active.len() >= cap {
                waits.insert(
                    key,
                    match &self.reduction {
                        Some(r) if cap < max => format!(
                            "Ready · waiting for an agent · {cap} of {max} slots after {} · recovery every 30s while healthy",
                            r.cause,
                        ),
                        _ => format!("Ready · waiting for an agent · {cap} slots"),
                    },
                );
                continue;
            }
            for f in &bid.files {
                busy.insert(f.clone(), key.clone());
            }
            *pools.entry(bid.pool).or_insert(0) += 1;
            owners.insert(key.0.clone());
            round.insert(key.0.clone());
            winners.push(key);
        }
        (winners, waits)
    }
    pub fn reserve(queue: &Arc<Mutex<Self>>, idea: &str, id: &str, max: usize) -> Option<Lease> {
        Self::reserve_when(queue, idea, id, max, age_ms)
    }
    fn reserve_when(
        queue: &Arc<Mutex<Self>>,
        idea: &str,
        id: &str,
        max: usize,
        now: impl FnOnce() -> i64,
    ) -> Option<Lease> {
        let key = (idea.to_owned(), id.to_owned());
        let mut q = queue.lock();
        if !q.select(now(), max, false).0.contains(&key) {
            return None;
        }
        let bid = q.waiting.remove(&key)?;
        q.active.insert(key.clone(), bid);
        Some(Lease {
            key,
            queue: queue.clone(),
            counted: false,
        })
    }
}

#[cfg(test)]
mod scheduler_selection {
    use super::*;

    fn bid(score: i64, file: &str, pool: &'static str) -> Bid {
        Bid {
            first: 100,
            seen: 100,
            score,
            files: BTreeSet::from([file.to_string()]),
            pool,
        }
    }

    fn node(id: &str, role: Role, detail: &str) -> TaskNode {
        TaskNode {
            id: id.into(),
            title: id.into(),
            role,
            detail: detail.into(),
            deps: vec![],
            consumes_assets: vec![],
            attempts: 0,
            status: TaskStatus::Pending,
        }
    }

    fn grant(q: &Arc<Mutex<Queue>>, now: i64, cap: usize, owner: &str, task: &str) -> Lease {
        let mut lease = Queue::reserve_when(q, owner, task, cap, || now).expect("eligible turn");
        lease.admitted();
        lease
    }

    #[test]
    fn sustained_backlog_cannot_starve_a_small_low_priority_workflow() {
        let q = Arc::new(Mutex::new(Queue::default()));
        let graph = Dag::from_nodes(
            (0..192)
                .map(|i| node(&format!("item-{i:03}"), Role::UnitySystems, ""))
                .collect(),
        )
        .unwrap();
        let tasks = graph.ready(&BTreeSet::new());
        let mut high = Estimate::default();
        for t in &tasks {
            high.remaining.insert(t.clone(), 3_600_000);
            high.impacted.insert(t.clone(), 30);
        }
        let (mut large, mut small) = (0usize, 0usize);
        let mut skips = 0;
        let mut longest = 0;
        for tick in 0..128 {
            // Both queues stay full and age equally. One slot goes free at a
            // time and the high priority scheduler is always polled first.
            let now = 1000 + tick;
            let (owner, task) = {
                let mut queue = q.lock();
                queue.offer("large", &graph, &tasks[large..], &high, 1, now);
                queue.offer(
                    "small",
                    &graph,
                    &tasks[small..=small],
                    &Estimate::default(),
                    5,
                    now,
                );
                let (predicted, _) = queue.order(now, 1);
                assert_eq!(predicted, queue.select(now, 1, false).0);
                assert_eq!(predicted.len(), 1);
                predicted[0].clone()
            };
            if owner == "small" {
                assert!(Queue::reserve_when(&q, "large", &tasks[large], 1, || now).is_none());
                assert_eq!(task, tasks[small]);
                small += 1;
                skips = 0;
            } else {
                assert_eq!(task, tasks[large]);
                large += 1;
                skips += 1;
                longest = longest.max(skips);
            }
            drop(grant(&q, now, 1, &owner, &task));
        }
        assert_eq!(longest, FAIR_AFTER);
        assert_eq!((large, small), (96, 32));
        assert_eq!(q.lock().serial, 128);
        eprintln!("fairness single-slot starts=128 high={large} small={small} max_skips={longest}");
    }

    #[test]
    fn simultaneous_small_workflows_keep_their_place_ahead_of_newcomers() {
        let q = Arc::new(Mutex::new(Queue::default()));
        let d = Dag::from_nodes(vec![node("one", Role::UnitySystems, "")]).unwrap();
        let jobs = vec!["one".into()];
        let stats = Estimate::default();
        let mut small = BTreeSet::from(["small-c", "small-a", "small-b"]);
        let mut starts = Vec::new();
        for tick in 0..12 {
            let now = 4000 - tick; // backwards clocks cannot erase a fair turn
            let newcomer = format!("expedited-{tick}");
            let first = {
                let mut queue = q.lock();
                for id in &small {
                    queue.offer(id, &d, &jobs, &stats, 5, now);
                }
                queue.offer(&newcomer, &d, &jobs, &stats, 1, now);
                queue.order(now, 1).0[0].clone()
            };
            let lease = grant(&q, now, 1, &first.0, &first.1);
            if small.remove(first.0.as_str()) {
                starts.push(first.0);
            }
            drop(lease);
            q.lock().withdraw(&newcomer);
            if tick == 5 {
                assert!(small.is_empty());
            }
        }
        assert_eq!(starts, ["small-a", "small-b", "small-c"]);
        assert!(q.lock().turns.len() <= 3);
    }

    #[test]
    fn failed_claims_and_previews_cannot_spend_or_manufacture_a_turn() -> anyhow::Result<()> {
        let db = crate::db::Db::open_in_memory()?;
        let owner = db.create_idea("fairness", "synthetic", "Full-Feature", None)?;
        db.set_gate(&owner, crate::blueprint::GateState::Approved)?;
        db.upsert_tasks(&owner, &[node("run", Role::UnitySystems, "")])?;
        let q = Arc::new(Mutex::new(Queue::default()));
        let now = 1000;
        let plan = db.scheduler_view(&owner)?;
        let key = format!("mags-pause:{owner}/run");
        for _ in 0..20 {
            let mut queue = q.lock();
            queue.offer(&owner, &plan.dag, &["run".into()], &plan.weights, 1, now);
            assert!(!queue.order(now, 1).0.is_empty());
            drop(queue);
            drop(Queue::reserve_when(&q, &owner, "run", 1, || now).unwrap());
        }
        q.lock()
            .offer(&owner, &plan.dag, &["run".into()], &plan.weights, 1, now);
        let vetoed = Queue::reserve_when(&q, &owner, "run", 1, || now).unwrap();
        db.meta_set(&key, "1")?;
        assert!(!db.reserve_version(&owner, "run", &plan.version)?);
        drop(vetoed);
        assert_eq!(q.lock().serial, 0);
        assert_eq!(
            db.scheduler_view(&owner)?.dag.get("run").unwrap().attempts,
            0
        );
        db.meta_delete(&key)?;
        let fresh = db.scheduler_view(&owner)?;
        q.lock()
            .offer(&owner, &fresh.dag, &["run".into()], &fresh.weights, 1, now);
        let mut lease = Queue::reserve_when(&q, &owner, "run", 1, || now).unwrap();
        assert!(db.reserve_version(&owner, "run", &fresh.version)?);
        lease.admitted();
        lease.admitted();
        assert_eq!(q.lock().serial, 1);
        assert_eq!(
            db.scheduler_view(&owner)?.dag.get("run").unwrap().status,
            TaskStatus::Running
        );
        assert!(!db.reserve_version(&owner, "run", &fresh.version)?);
        Ok(())
    }

    #[test]
    fn feature_limit_rotates_without_interrupting_live_leases_or_refilling_forever() {
        let q = Arc::new(Mutex::new(Queue::default()));
        let d = Dag::from_nodes(
            ["a", "b", "c", "d", "e"]
                .iter()
                .map(|id| node(id, Role::UnitySystems, ""))
                .collect(),
        )
        .unwrap();
        let jobs = d.ready(&BTreeSet::new());
        {
            let mut queue = q.lock();
            queue.set_workflow_limit(Some(1));
            queue.offer("big", &d, &jobs, &Estimate::default(), 1, 100);
            queue.offer("small", &d, &["e".into()], &Estimate::default(), 5, 100);
            let (starts, waits) = queue.order(100, 2);
            assert_eq!(starts.len(), 2);
            assert!(starts.iter().all(|(id, _)| id == "big"));
            assert!(waits[&("small".into(), "e".into())].contains("workflow slot"));
        }
        let live = grant(&q, 100, 2, "big", "a");
        drop(grant(&q, 100, 2, "big", "b"));
        drop(grant(&q, 100, 2, "big", "c"));
        let (starts, waits) = q.lock().order(100, 2);
        assert!(starts.is_empty());
        assert!(waits[&("big".into(), "d".into())].contains("next workflow"));
        assert!(Queue::reserve_when(&q, "small", "e", 2, || 100).is_none());
        assert!(Queue::reserve_when(&q, "big", "d", 2, || 100).is_none());
        assert_eq!(q.lock().active.len(), 1);
        drop(live);
        let tiny = grant(&q, 100, 2, "small", "e");
        assert!(Queue::reserve_when(&q, "big", "d", 2, || 100).is_none());
        drop(tiny);
        drop(grant(&q, 100, 2, "big", "d"));
        assert_eq!(q.lock().serial, 5);
    }

    #[test]
    fn full_feature_limit_rotates_one_owner_and_keeps_unrelated_capacity_busy() {
        let q = Arc::new(Mutex::new(Queue::default()));
        let d = Dag::from_nodes(
            ["a", "b", "c", "d"]
                .iter()
                .map(|id| node(id, Role::UnitySystems, ""))
                .collect(),
        )
        .unwrap();
        let stats = Estimate::default();
        {
            let mut queue = q.lock();
            queue.set_workflow_limit(Some(2));
            queue.offer("other", &d, &d.ready(&BTreeSet::new()), &stats, 1, 100);
            queue.offer("leaving", &d, &["a".into(), "b".into()], &stats, 1, 100);
            queue.offer("tiny", &d, &["d".into()], &stats, 5, 100);
        }
        let leaving = grant(&q, 100, 4, "leaving", "a");
        let a = grant(&q, 100, 4, "other", "a");
        let b = grant(&q, 100, 4, "other", "b");
        let (winners, waits) = q.lock().order(100, 4);
        assert_eq!(winners, [("other".into(), "c".into())]);
        assert!(waits[&("leaving".into(), "b".into())].contains("next workflow"));
        assert!(waits[&("tiny".into(), "d".into())].contains("workflow slot"));
        // Equal active counts after an unrelated completion must not switch
        // the yielding owner and create a perpetual refill cycle.
        drop(b);
        assert!(Queue::reserve_when(&q, "leaving", "b", 4, || 100).is_none());
        let c = grant(&q, 100, 4, "other", "c");
        drop(leaving);
        let next = grant(&q, 100, 4, "tiny", "d");
        assert_eq!(q.lock().active.len(), 3);
        drop((next, a, c));
        assert!(q.lock().active.is_empty());
    }

    #[test]
    fn unavailable_pool_file_expired_or_withdrawn_offer_cannot_hold_capacity() {
        let q = Arc::new(Mutex::new(Queue::default()));
        let d = Dag::from_nodes(vec![
            node("a", Role::AudioSound, "Write Assets/pinned.cs"),
            node("b", Role::UnitySystems, ""),
            node("c", Role::UnitySystems, ""),
            node("d", Role::UnitySystems, ""),
            node("path", Role::UnitySystems, "Write Assets/pinned.cs.meta"),
            node("limited", Role::AudioSound, ""),
            node("free", Role::UnitySystems, ""),
        ])
        .unwrap();
        let jobs = ["a".into(), "b".into(), "c".into(), "d".into()];
        let blocked = ["path".into(), "limited".into()];
        let stats = Estimate::default();
        {
            let mut queue = q.lock();
            queue.set_workflow_limit(Some(1));
            queue.set_pool_limits(&BTreeMap::from([("audio".into(), 1)]));
            queue.offer("current", &d, &jobs, &stats, 1, 100);
            queue.offer("waiting", &d, &blocked, &stats, 5, 100);
        }
        let kept = grant(&q, 100, 2, "current", "a");
        drop(grant(&q, 100, 2, "current", "b"));
        drop(grant(&q, 100, 2, "current", "c"));
        let mut queue = q.lock();
        let (starts, waits) = queue.order(100, 2);
        assert_eq!(starts, [("current".into(), "d".into())]);
        assert!(waits[&("waiting".into(), "path".into())].contains("shared file"));
        assert!(waits[&("waiting".into(), "limited".into())].contains("Audio"));
        queue.offer(
            "waiting",
            &d,
            &["path".into(), "free".into()],
            &stats,
            5,
            100,
        );
        assert!(queue.order(100, 2).0.is_empty());
        assert!(queue.withdraw_task("waiting", "free"));
        assert!(!queue.withdraw_task("waiting", "free"));
        assert_eq!(queue.order(100, 2).0, starts);
        queue.offer("waiting", &d, &["free".into()], &stats, 5, 100);
        assert!(queue.order(100, 2).0.is_empty());
        queue.offer("current", &d, &["d".into()], &stats, 1, 100 + FRESH_MS + 1);
        assert_eq!(queue.order(100 + FRESH_MS + 1, 2).0, starts);
        assert!(!queue.turns.contains_key("waiting"));
        queue.withdraw("current");
        assert!(queue.turns.is_empty());
        assert_eq!(queue.active.len(), 1);
        drop(queue);
        drop(kept);
    }

    #[test]
    fn blocked_head_preserves_a_turn_for_an_independent_sibling() {
        let mut q = Queue::default();
        q.active
            .insert(("owner".into(), "active".into()), bid(0, "locked", "Audio"));
        q.limits.insert("Audio", 1);
        q.waiting.insert(
            ("a".into(), "conflict".into()),
            bid(100, "locked", "Verification"),
        );
        q.waiting
            .insert(("a".into(), "limited".into()), bid(90, "free", "Audio"));
        q.waiting.insert(
            ("a".into(), "ready".into()),
            bid(80, "code", "Implementation"),
        );
        q.waiting.insert(
            ("b".into(), "other".into()),
            bid(1, "scene", "Verification"),
        );
        let (winners, waits) = q.order(100, 2);
        assert_eq!(winners, vec![("a".into(), "ready".into())]);
        assert!(waits[&("a".into(), "conflict".into())].contains("shared file"));
        assert!(waits[&("a".into(), "limited".into())].contains("Audio"));
        assert_eq!(q.select(100, 2, false).0, winners);
    }

    #[test]
    fn fast_claims_match_explained_order_under_contention() {
        for cap in 1..=8 {
            let mut q = Queue::default();
            q.limits.insert("Audio", 2);
            for i in 0..64 {
                let name = format!("workflow-{}", i % 7);
                let b = bid(
                    64 - i,
                    &format!("shared-{}", i % 13),
                    if i % 3 == 0 {
                        "Audio"
                    } else {
                        "Implementation"
                    },
                );
                q.waiting.insert((name, format!("task-{i}")), b);
            }
            let (expected, waits) = q.order(100, cap);
            let (fast, skipped) = q.select(100, cap, false);
            assert_eq!(expected, fast);
            assert!(skipped.is_empty());
            assert_eq!(expected.len() + waits.len(), 64);
            let owners = expected.iter().map(|k| &k.0).collect::<BTreeSet<_>>();
            assert_eq!(owners.len(), cap.min(7));
        }
    }
}
