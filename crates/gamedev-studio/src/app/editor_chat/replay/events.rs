//! Route synthetic fixture events through the real per-project forwarders and
//! desktop pump. Backend publication is deliberately held one handoff behind.
//! Opening a new project, provider startup and the live job scheduler stay out.
use super::*;
pub(super) mod picker;
use crate::backend::Backend;
use studio_core::{
    blueprint::GateState,
    events::{EventTx, StudioEvent},
    workspace::BackgroundPolicy,
    Role,
};

const IDEA: &str = "event-fixture";

pub(super) fn enabled() -> bool {
    super::enabled() && std::env::var("MAGS_THREAD_EVENTS").as_deref() == Ok("1")
}

pub(super) async fn cleanup(backend: &Backend, a: &Fixture, b: &Fixture) {
    let loaded = backend.engines.loaded();
    let registered = |f: &Fixture| loaded.iter().any(|(_, s, _, _)| Arc::ptr_eq(s, &f.owner));
    if !loaded
        .iter()
        .all(|(_, s, _, _)| Arc::ptr_eq(s, &a.owner) || Arc::ptr_eq(s, &b.owner))
    {
        eprintln!("MAGS_THREAD_FAILED unexpected slot");
        return;
    }
    backend.engines.shutdown_all().await;
    if !registered(a) {
        a.owner.shutdown().await;
    }
    if !registered(b) {
        b.owner.shutdown().await;
    }
}

// These are the same two disposable Studios used by the native Chat fixture.
// The senders below are the channels Engines normally supplies to Studio::open.
pub(super) async fn activate(backend: &Arc<Backend>, f: &Fixture, new: bool) -> Result<Option<EventTx>> {
    check_root(&f.owner.paths.root, false)?;
    ensure!(backend.config().projects.is_empty());
    let b = backend.clone();
    let target = f.owner.clone();
    backend
        .rt
        .spawn(async move {
            let (send, receive) = tokio::sync::oneshot::channel();
            let ready = target.clone();
            let (actual, sw) = b
                .engines
                .activate(
                    &target.paths.root,
                    BackgroundPolicy::KeepRunning,
                    1,
                    move |tx| async move {
                        ensure!(new && send.send(tx).is_ok());
                        Ok(ready)
                    },
                )
                .await?;
            ensure!(
                sw.reused != new
                    && Arc::ptr_eq(&actual, &target)
                    && sw.closed.is_empty()
                    && sw.paused.is_empty()
                    && b.engines
                        .active()
                        .is_some_and(|active| Arc::ptr_eq(&active, &target))
            );
            Ok(if new { Some(receive.await?) } else { None })
        })
        .await?
}

fn delta(value: &str) -> StudioEvent {
    StudioEvent::AgentText {
        role: Role::UnitySystems,
        idea: Some(IDEA.into()),
        thread_id: "same-thread".into(),
        delta: value.into(),
    }
}

fn send(tx: &EventTx, event: StudioEvent) -> Result<()> {
    ensure!(tx.try_send(event).is_ok(), "Closed test sender");
    Ok(())
}

async fn observe(
    lab: &Lab<'_>,
    cx: &mut AsyncApp,
    ui: &Fixture,
    slot: &Fixture,
    expected: &str,
    step: &str,
    background: bool,
) -> Result<()> {
    let start = Instant::now();
    let mut seen = false;
    loop {
        ensure!(
            start.elapsed() < Duration::from_secs(5),
            "No scoped delivery at {step}"
        );
        let ready = lab.this.update(cx, |s, _| -> Result<bool> {
            ensure!(
                s.offline_lab_window(lab.hub) == Some(lab.window)
                    && owns(s, ui)
                    && s.backend
                        .engines
                        .active()
                        .is_some_and(|v| Arc::ptr_eq(&v, &slot.owner))
            );
            let actual = s
                .model
                .lanes
                .get(&Role::UnitySystems)
                .map_or("", |v| v.transcript.as_str());
            ensure!(
                expected.starts_with(actual) && !s.model.ideas.contains_key(IDEA),
                "Unscoped delta, gate or merge at {step}"
            );
            let count = |source: &str, message: &str| {
                s.model
                    .rows
                    .iter()
                    .filter(|r| r.source == source && r.text == message)
                    .count()
            };
            let gate = count(
                "Pier/gate",
                "event-fixture: blueprint waiting for your approval",
            );
            let merge = count("Pier/merge", "event-fixture: background result");
            let global = count("fixture", step);
            ensure!(
                global <= 1 && gate <= usize::from(background) && merge <= usize::from(background)
            );
            Ok(actual == expected
                && global == 1
                && gate == usize::from(background)
                && merge == usize::from(background))
        })??;
        if ready && seen {
            break;
        }
        seen = ready;
        wait(cx, 150).await;
    }
    println!(
        "MAGS_SLOT {}",
        json!({"step":step,"visible":ui.label,"active":slot.label,"lane":expected,
        "background":background,"global":1,"foreignIdeas":0})
    );
    Ok(())
}

pub(super) async fn run(lab: &Lab<'_>, cx: &mut AsyncApp, a: &Fixture, b: &Fixture) -> Result<()> {
    let backend = lab.this.update(cx, |s, _| -> Result<_> {
        ensure!(
            owns(s, b)
                && s.offline_lab_window(lab.hub) == Some(lab.window)
                && s.backend.engines.loaded().is_empty()
                && s.backend.engines.active_root().is_none()
        );
        Ok(s.backend.clone())
    })??;
    let blue = activate(&backend, b, true)
        .await?
        .context("Missing Beta channel")?;
    let global = |step: &str| send(&backend.tx, StudioEvent::log(Level::Info, "fixture", step));
    send(&blue, delta("B"))?;
    global("initial")?;
    observe(lab, cx, b, b, "B", "initial", false).await?;
    let amber = activate(&backend, a, true)
        .await?
        .context("Missing Alpha channel")?;
    for (from, to, old, next, previous, expected, delay, published) in [
        (b, a, &blue, &amber, "B", "A+", "before-alpha", "alpha"),
        (a, b, &amber, &blue, "A+", "B+", "before-beta", "beta"),
    ] {
        if Arc::ptr_eq(&to.owner, &b.owner) {
            ensure!(activate(&backend, b, false).await?.is_none());
        }
        // Neither the next Studio's early output nor the old Studio's late
        // output may land in the other project's transcript at this boundary.
        send(next, delta(&expected[..1]))?;
        send(next, delta("+"))?;
        send(old, delta("stale"))?;
        send(
            old,
            StudioEvent::Gate {
                idea: IDEA.into(),
                state: GateState::AwaitingApproval,
            },
        )?;
        send(
            old,
            StudioEvent::MainMerge {
                idea: IDEA.into(),
                message: "background result".into(),
                ok: true,
                commit: Some("7".repeat(40)),
                undone: false,
            },
        )?;
        global(delay)?;
        observe(lab, cx, from, to, previous, delay, true).await?;
        lab.switch(cx, Some(from), to, false).await?;
        // Use one global notice to wake the same pump after publication,
        // without issuing SetupChanged and its toolchain probe in the lab.
        global(published)?;
        observe(lab, cx, to, to, expected, published, false).await?;
        let (step, draft) = if to.label == "Alpha" {
            ("alpha-active", "First unsent")
        } else {
            ("beta-active", "Second unsent")
        };
        lab.observe(cx, to, step, "primary", draft, false)?;
    }
    if picker::enabled() {
        picker::run(lab, cx, a, b, &amber, &blue).await?;
    }
    Ok(())
}
