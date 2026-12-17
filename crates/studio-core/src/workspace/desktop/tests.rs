use super::*;
use crate::roles::Role;

fn delta(value: &str) -> StudioEvent {
    StudioEvent::AgentText {
        role: Role::UnitySystems,
        idea: Some("same-id".into()),
        thread_id: "same-thread".into(),
        delta: value.to_owned(),
    }
}

fn merge() -> StudioEvent {
    StudioEvent::MainMerge {
        idea: "same-id".into(),
        ok: true,
        message: "Applied in Pier".into(),
        commit: Some("7".repeat(40)),
        undone: false,
    }
}

#[tokio::test]
async fn stale_merged_and_approval_notices_become_background_only_and_global_events_survive() {
    let (engines, tx, rx) = Engines::for_desktop();
    let inbox = Inbox::new(engines.wake.as_ref().unwrap());
    let active = AtomicBool::new(true);
    for event in [
        delta("A"),
        merge(),
        StudioEvent::Gate {
            idea: "same-id".into(),
            state: GateState::AwaitingApproval,
        },
        StudioEvent::Toast {
            title: "Check".into(),
            body: "A".into(),
        },
        StudioEvent::log(Level::Warn, "asset", "needs review"),
    ] {
        assert!(inbox.route(&active, "Pier", event).is_none());
    }
    // Even a GPUI wake already in flight cannot include unscoped project data.
    assert!(rx.next_batch().await.unwrap().is_empty());
    inbox.leave(&active, "Pier", &tx);
    tx.send(StudioEvent::SetupChanged).await.unwrap();
    assert!(inbox.route(&active, "Pier", delta("late")).is_none());
    assert!(inbox.drain().is_empty());
    let notices = rx.next_batch().await.unwrap();
    assert!(matches!(&notices[..],[
        StudioEvent::Log{source:merge,..},
        StudioEvent::Log{source:gate,..},
        StudioEvent::Toast{title,..},
        StudioEvent::Log{source:warn,..},
        StudioEvent::SetupChanged
    ] if merge=="Pier/merge" && gate=="Pier/gate" && title=="[Pier] Check" && warn=="Pier/asset"));
}

#[tokio::test]
async fn coalesced_wake_preserves_order_and_wakes_again_for_next_batch() {
    let (engines, _tx, rx) = Engines::for_desktop();
    let inbox = Inbox::new(engines.wake.as_ref().unwrap());
    let active = AtomicBool::new(true);
    for i in 0..(BATCH + 2) {
        let _ = inbox.route(&active, "Pier", delta(&i.to_string()));
    }
    assert_eq!(rx.wake.len(), 1);
    let mut index = 0;
    for size in [BATCH, 2] {
        assert!(rx.next_batch().await.unwrap().is_empty());
        let events = inbox.drain();
        assert_eq!(events.len(), size);
        for event in events {
            assert!(matches!(event,StudioEvent::AgentText{delta,..} if delta==index.to_string()));
            index += 1;
        }
    }
    assert!(rx.wake.is_empty());
}

#[test]
fn active_background_and_reactivated_slots_do_not_replay_old_bodies() {
    let (engines, tx, _rx) = Engines::for_desktop();
    let a = Inbox::new(engines.wake.as_ref().unwrap());
    let b = Inbox::new(engines.wake.as_ref().unwrap());
    let active = AtomicBool::new(true);
    assert!(a.route(&active, "Pier", delta("old")).is_none());
    a.leave(&active, "Pier", &tx);
    assert!(
        matches!(a.route(&active,"Pier",merge()),Some(StudioEvent::Log{source,..}) if source=="Pier/merge")
    );
    assert!(a.route(&active, "Pier", delta("late")).is_none());
    active.store(true, Ordering::SeqCst);
    assert!(b.route(&active, "Pier", delta("B")).is_none());
    assert!(a.route(&active, "Pier", delta("fresh")).is_none());
    assert!(matches!(&a.drain()[..],[StudioEvent::AgentText{delta,..}] if delta=="fresh"));
    assert!(matches!(&b.drain()[..],[StudioEvent::AgentText{delta,..}] if delta=="B"));
}

#[tokio::test]
async fn desktop_pump_requires_published_instance_and_preserves_durable_gate_on_return() {
    use crate::config::StudioConfig;
    let (engines, _tx, rx) = Engines::for_desktop();
    let tmp = tempfile::tempdir().unwrap();
    let [a, b] = ["Alpha", "Beta"].map(|p| tmp.path().join(p).join("Pier"));
    let open = |path: PathBuf| {
        move |tx| async move {
            std::fs::create_dir_all(path.join("Assets"))?;
            let mut cfg = StudioConfig::default();
            cfg.blender.host.clear();
            cfg.harness.notifications = false;
            Studio::open(&path, cfg, tx).await
        }
    };
    let (sa, _) = engines
        .activate(&a, BackgroundPolicy::KeepRunning, 1, open(a.clone()))
        .await
        .unwrap();
    let id = sa
        .db
        .create_idea("Pier", "Pending", "Full-Feature", None)
        .unwrap();
    sa.db.set_gate(&id, GateState::AwaitingApproval).unwrap();
    sa.emit(delta("A"));
    sa.emit(merge());
    // Observe the same pre-consumption boundary where the old UI could leak a merge.
    tokio::time::timeout(std::time::Duration::from_secs(4), async {
        loop {
            if engines.slots.lock()[&a]
                .inbox
                .as_ref()
                .unwrap()
                .events
                .lock()
                .iter()
                .any(|e| matches!(e, StudioEvent::MainMerge { .. }))
            {
                break;
            }
            let _ = rx.next_batch().await.unwrap();
        }
    })
    .await
    .unwrap();
    let (sb, _) = engines
        .activate(&b, BackgroundPolicy::KeepRunning, 1, open(b.clone()))
        .await
        .unwrap();
    assert!(engines.desktop_events(&sa).is_empty());
    sb.emit(delta("B"));
    let mut got_b = false;
    let mut attributed = false;
    tokio::time::timeout(std::time::Duration::from_secs(4), async {
        while !got_b || !attributed {
            for notice in rx.next_batch().await.unwrap() {
                assert!(!matches!(
                    notice,
                    StudioEvent::AgentText { .. } | StudioEvent::MainMerge { .. }
                ));
                attributed |= matches!(notice,StudioEvent::Log{source,..} if source=="Pier/merge");
            }
            assert!(engines.desktop_events(&sa).is_empty());
            for event in engines.desktop_events(&sb) {
                assert!(!matches!(event, StudioEvent::MainMerge { .. }));
                if let StudioEvent::AgentText { delta, .. } = event {
                    assert_eq!(delta, "B");
                    got_b = true;
                }
            }
        }
    })
    .await
    .unwrap();
    let (restored, sw) = engines
        .activate(&a, BackgroundPolicy::KeepRunning, 1, open(a.clone()))
        .await
        .unwrap();
    assert!(sw.reused && Arc::ptr_eq(&sa, &restored));
    assert_eq!(
        restored.db.idea(&id).unwrap().unwrap().gate,
        GateState::AwaitingApproval
    );
    assert!(!engines.desktop_events(&restored).iter().any(|e| matches!(
        e,
        StudioEvent::AgentText { .. } | StudioEvent::MainMerge { .. }
    )));
    engines.shutdown_all().await;
}
