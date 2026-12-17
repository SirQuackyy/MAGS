//! Fair admission across workflow loops. No worker holds a permit while waiting for a second resource.
use super::*;
use crate::roles::Role;
use parking_lot::Mutex;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::sync::{Arc, LazyLock};
type Key = (String, String);
#[derive(Default)]
pub struct Queue {
    waiting: BTreeMap<Key, Bid>,
    active: BTreeMap<Key, Bid>,
    last: HashMap<String, u64>,
    serial: u64,
    ceiling: usize,
    limits: BTreeMap<&'static str, usize>,
    recover_at: i64,
}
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
pub struct Lease {
    key: Key,
    queue: Arc<Mutex<Queue>>,
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.queue.lock().active.remove(&self.key);
    }
}
impl Queue {
    // AIMD only limits future claims, never interrupts existing workers.
    pub fn pressure(&mut self, now: i64, max: usize) {
        if now >= self.recover_at {
            self.ceiling = (if self.ceiling == 0 { max } else { self.ceiling } / 2).max(1);
        }
        self.recover_at = now.saturating_add(30_000);
    }
    pub fn ceiling(&mut self, now: i64, max: usize) -> usize {
        if self.ceiling == 0 {
            self.ceiling = max;
        }
        if self.ceiling < max && now >= self.recover_at {
            self.ceiling += 1;
            self.recover_at = now.saturating_add(30_000);
        }
        self.ceiling.min(max).max(1)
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
    pub fn withdraw(&mut self, idea: &str) {
        self.waiting.retain(|(i, _), _| i != idea);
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
        for id in eligible {
            let Some(n) = dag.get(id) else { continue };
            let key = (idea.to_owned(), id.clone());
            if self.active.contains_key(&key) {
                continue;
            }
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
        for (key, b) in &self.waiting {
            if now.saturating_sub(b.seen) > 7500 {
                continue;
            }
            let score = b.score + now.saturating_sub(b.first).max(0) / 2000
                - count.get(&key.0).copied().unwrap_or_default() * 80
                - pools.get(b.pool).copied().unwrap_or_default() * 12;
            heap.push((
                score,
                Reverse(*self.last.get(&key.0).unwrap_or(&0)),
                Reverse(key.clone()),
            ));
        }
        let mut deferred = std::collections::VecDeque::new();
        let mut round = HashSet::new();
        let mut winners = vec![];
        loop {
            if !explain && winners.len() + self.active.len() >= cap {
                break;
            }
            let key = if let Some((_, _, Reverse(k))) = heap.pop() {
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
            if winners.len() + self.active.len() >= cap {
                waits.insert(
                    key,
                    format!(
                        "Ready · waiting for an agent · {} slots{}",
                        cap,
                        if cap < max {
                            " under reduced capacity"
                        } else {
                            ""
                        }
                    ),
                );
                continue;
            }
            for f in &bid.files {
                busy.insert(f.clone(), key.clone());
            }
            *pools.entry(bid.pool).or_insert(0) += 1;
            round.insert(key.0.clone());
            winners.push(key);
        }
        (winners, waits)
    }
    pub fn reserve(queue: &Arc<Mutex<Self>>, idea: &str, id: &str, max: usize) -> Option<Lease> {
        let key = (idea.to_owned(), id.to_owned());
        let mut q = queue.lock();
        if !q.select(age_ms(), max, false).0.contains(&key) {
            return None;
        }
        let bid = q.waiting.remove(&key)?;
        q.serial = q.serial.saturating_add(1);
        let clock = q.serial;
        q.last.insert(idea.to_string(), clock);
        q.active.insert(key.clone(), bid);
        Some(Lease {
            key,
            queue: queue.clone(),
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
