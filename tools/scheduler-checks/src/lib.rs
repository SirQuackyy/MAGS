#![cfg(test)]
use loom::sync::atomic as gate_atomic;
#[path = "../../../crates/studio-core/src/engine/admission_gate.rs"]
mod gate;
#[path = "../../../crates/studio-core/src/coordination/cycles.rs"]
mod graph;
use gate::AdmissionGate;
use loom::sync::{Arc, atomic::{AtomicBool, Ordering}};
use proptest::prelude::*;

#[test]
fn handoff_cannot_pass_an_unregistered_or_late_owner() {
    loom::model(|| {
        let gate = Arc::new(AdmissionGate::default());
        let published = Arc::new(AtomicBool::new(false));
        let worker = {
            let gate = gate.clone();
            let published = published.clone();
            loom::thread::spawn(move || {
                let Some(_claim) = gate.enter() else { return false };
                loom::thread::yield_now();
                published.store(true, Ordering::Relaxed);
                true
            })
        };
        assert!(gate.close());
        assert!(gate.closed());
        assert!(gate.enter().is_none());
        let reported_idle = gate.settled() && !published.load(Ordering::Relaxed);
        let accepted = worker.join().unwrap();
        assert!(!reported_idle || !accepted);
        assert!(gate.settled());
        assert!(!gate.close());
        gate.reopen();
        assert!(gate.enter().is_some());
    });
}

#[test]
fn abort_and_reclose_keep_every_inflight_reservation() {
    loom::model(|| {
        let gate = Arc::new(AdmissionGate::default());
        let guard = gate.enter().unwrap();
        let other = gate.clone();
        let closer = loom::thread::spawn(move || {
            assert!(other.close());
            other.reopen();
            assert!(other.close());
        });
        closer.join().unwrap();
        assert!(!gate.settled());
        drop(guard);
        assert!(gate.settled());
    })
}

// Floyd-Warshall is deliberately independent from the production SCC pass.
proptest! {
    #[test]
    fn cycles_are_exact(rows in prop::collection::vec(any::<u16>(), 0..=16)) {
        let n = rows.len();
        let mut reach = vec![vec![false; n]; n];
        let mut edges = graph::Edges::new();
        for (i, mask) in rows.iter().enumerate() {
            let mut deps = Vec::new();
            for j in 0..n {
                if mask & (1 << j) != 0 {
                    reach[i][j] = true;
                    deps.push(j.to_string());
                }
            }
            edges.insert(i.to_string(), deps);
        }
        for k in 0..n {
            for i in 0..n {
                for j in 0..n {
                    reach[i][j] = reach[i][j] || (reach[i][k] && reach[k][j]);
                }
            }
        }
        let mut expected = Vec::new();
        for i in 0..n {
            if reach[i][i] {
                let mut group = (0..n).filter(|&j| reach[i][j] && reach[j][i])
                    .map(|j| j.to_string()).collect::<Vec<_>>();
                group.sort();
                expected.push(group);
            }
        }
        expected.sort();
        expected.dedup();
        prop_assert_eq!(graph::cycles(&edges), expected);
    }
}
