//! Optional extension of the single-use North Pier split replay. Interacts
//! only with the journal, using GPUI window-local keys and painted bounds.
use super::*;
use gpui::{
    AnyWindowHandle, AppContext, AsyncApp, Keystroke, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PlatformInput, WeakEntity,
};
use std::path::Path;
use studio_core::golden::sha256_hex;

type Cards = [Option<gpui::Bounds<gpui::Pixels>>; 2];
pub(super) const NAMES: [&str; 2] = ["event-game", "event-scene"];

pub(in crate::app::editor) fn enabled() -> bool {
    std::env::var_os("MAGS_PLAYTEST_FRAMES").is_some()
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("play")
}

fn small(path: &Path) -> Option<String> {
    let m = path.symlink_metadata().ok()?;
    if !m.is_file() || m.len() > 80 || path.canonicalize().ok()? != path {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

pub(in crate::app::editor) fn owner(app: &StudioApp) -> bool {
    let e = &app.editor;
    let (Some(lab), Some(peer)) = (e.lab.as_ref(), e.peer.as_ref()) else {
        return false;
    };
    let Some(nonce) = small(&lab.join("Library/split.lease")) else {
        return false;
    };
    let ticket = format!("{}:{nonce}", peer.pid);
    enabled()
        && std::env::var("MAGS_TRACE_STREAM").as_deref() == Ok("1")
        && std::env::var("MAGS_PLAYTEST_FRAMES").ok() == Some(peer.pid.to_string())
        && peer.pid > 0
        && peer.version == "6000.5.10f1"
        && app.backend.studio().is_none()
        && lab.file_name().is_some_and(|n| n == "Lab")
        && lab.is_absolute()
        && peer.project == *lab
        && e.link.as_ref().is_some_and(|l| l.root == *lab)
        && lab
            .join(".git")
            .symlink_metadata()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        && small(&lab.join(".mags-disposable")).as_deref() == Some("")
        && nonce.len() == 32
        && nonce.bytes().all(|c| c.is_ascii_hexdigit())
        && small(&lab.join("Library/split.ready")).as_ref() == Some(&ticket)
        && lab
            .parent()
            .is_some_and(|p| small(&p.join("studio-issued")).as_ref() == Some(&ticket))
        && e.state["activeScene"] == "Assets/North Pier.unity"
        && e.rows
            .get(3)
            .is_some_and(|row| row["name"] == "Pier Lantern")
        && e.connected
        && e.modern
}

pub(super) fn measure(
    body: gpui::Div,
    id: u64,
    side: usize,
    enlarged: Option<usize>,
    cx: &mut Context<StudioApp>,
) -> gpui::Div {
    if !(id == 4 && enabled() || matches!(id, 3 | 4) && reload::enabled()) {
        return body;
    }
    let weak = cx.entity().downgrade();
    body.relative().child(
        gpui::canvas(
            |_, _, _| {},
            move |bounds, _, _, cx| {
                if let Some(app) = weak.upgrade() {
                    let e = &app.read(cx).editor;
                    if e.lab.is_some()
                        && e.journal.selected == Some(id)
                        && e.journal.enlarged == enlarged
                    {
                        e.lab_targets.borrow_mut().insert(NAMES[side], bounds);
                    }
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    )
}

fn identity(f: &Frames) -> Value {
    json!({"event":4,"session":f.session,"observed":f.observed,
    "packets": f.slots.each_ref().map(|s| s.stamp.as_ref().map(|p| json!({
        "stream":p.stream,"seq":p.seq,"capture":p.capture,"age":f.observed-p.capture,"held":p.held
    })))})
}

pub(super) fn source(j: &Journal) {
    if let Some((4, _, Event::Input(1, true), frames)) = j.entries.front() {
        println!("MAGS_EVENT_SOURCE {}", identity(frames));
    }
}

fn scoped(s: &StudioApp, selected: u64, enlarged: Option<usize>, stopped: bool) -> bool {
    let e = &s.editor;
    owner(s)
        && s.tab == Tab::Home
        && s.editor_unobstructed()
        && e.mode == Mode::Playtest
        && e.panel == Panel::Game
        && !e.journal.browsing
        && !e.capture
        && !e.busy
        && e.state["playing"] == !stopped
        && e.state["paused"] == false
        && e.journal.selected == Some(selected)
        && e.journal.enlarged == enlarged
        && e.journal.entries.len() == if stopped { 10 } else { 6 }
        && (!stopped || e.game.is_none() && e.state["dirty"] == false)
}

fn snapshot(
    s: &StudioApp,
    stage: &str,
    enlarged: Option<usize>,
) -> Option<(AnyWindowHandle, Cards, Value)> {
    let e = &s.editor;
    if !scoped(s, 4, enlarged, stage == "stopped") {
        return None;
    }
    let row = e
        .journal
        .entries
        .iter()
        .find(|r| r.0 == 4 && r.2 == Event::Input(1, true))?;
    let frames = &row.3;
    let hits = e.lab_targets.borrow();
    let cards = NAMES.map(|name| hits.get(name).copied());
    let mut hashes = Vec::new();
    for (i, slot) in frames.slots.iter().enumerate() {
        let Image::Ready(image) = &slot.image else {
            return None;
        };
        let data = image.as_bytes(0)?;
        if data.len() != (W * H * 4) as usize {
            return None;
        }
        hashes.push(sha256_hex(data));
        let visible = enlarged.is_none_or(|side| side == i);
        if cards[i].is_some() != visible
            || cards[i].is_some_and(|b| b.size.width < px(40.) || b.size.height < px(20.))
        {
            return None;
        }
    }
    let boxes = cards.map(|b| {
        b.map(|b| {
            [
                f32::from(b.origin.x),
                f32::from(b.origin.y),
                f32::from(b.size.width),
                f32::from(b.size.height),
            ]
        })
    });
    Some((
        e.windows.main?,
        cards,
        json!({"stage":stage,"source":identity(frames),"hashes":hashes,
        "size":[W,H],"boxes":boxes,"enlarged":enlarged,"current":e.journal.frames.session,
        "events":e.journal.entries.len(),"playing":e.state["playing"],"capture":e.capture,
        "liveGame":e.game.as_ref().map(|p| p.seq),"at":now()}),
    ))
}

async fn painted(
    this: &WeakEntity<StudioApp>,
    cx: &mut AsyncApp,
    stage: &str,
    enlarged: Option<usize>,
) -> Result<(AnyWindowHandle, Cards)> {
    this.update(cx, |app, cx| {
        let mut hits = app.editor.lab_targets.borrow_mut();
        for name in NAMES {
            hits.remove(name);
        }
        cx.notify();
    })?;
    for _ in 0..32 {
        cx.background_executor()
            .timer(Duration::from_millis(60))
            .await;
        if let Some((window, cards, receipt)) =
            this.update(cx, |s, _| snapshot(s, stage, enlarged))?
        {
            // Stop may hand focus back to Unity. That final check is
            // read-only and requires a fresh post-stop paint, never activation.
            if stage != "stopped" {
                cx.update_window(window, |_, w, cx| -> Result<()> {
                    ensure!(w.is_window_active());
                    // Keep the tooltip out of PID-scoped evidence captures.
                    w.dispatch_event(
                        PlatformInput::MouseMove(MouseMoveEvent {
                            position: gpui::point(px(4.), px(4.)),
                            pressed_button: None,
                            modifiers: Default::default(),
                        }),
                        cx,
                    );
                    Ok(())
                })??;
            }
            println!("MAGS_EVENT_FRAME {receipt}");
            println!("MAGS_EVENT_HOLD {stage}");
            cx.background_executor()
                .timer(Duration::from_millis(1800))
                .await;
            return Ok((window, cards));
        }
    }
    anyhow::bail!("missing painted review")
}

async fn exercise(this: &WeakEntity<StudioApp>, cx: &mut AsyncApp, stopped: bool) -> Result<()> {
    if stopped {
        painted(this, cx, "stopped", None).await?;
        return Ok(());
    }
    for before in [2, 3] {
        let window = this
            .update(cx, |s, _| {
                scoped(s, before, None, false)
                    .then_some(s.editor.windows.main)
                    .flatten()
            })?
            .ok_or_else(|| anyhow::anyhow!("event selection changed"))?;
        cx.update_window(window, |_, w, cx| -> Result<()> {
            ensure!(w.is_window_active());
            w.dispatch_keystroke(Keystroke::parse("right").unwrap(), cx);
            Ok(())
        })??;
        ensure!(this.update(cx, |s, _| scoped(s, before + 1, None, false))?);
        println!("MAGS_EVENT_RIGHT {}", before + 1);
    }
    for (stage, enlarged, side) in [
        ("pair", None, 0),
        ("game", Some(0), 0),
        ("both", None, 1),
        ("scene", Some(1), 1),
    ] {
        let (window, cards) = painted(this, cx, stage, enlarged).await?;
        let position = cards[side].unwrap().center();
        // Reject movement of the panel between the measured paint and press.
        ensure!(this.update(cx, |s, _| snapshot(s, stage, enlarged)
            .is_some_and(|r| r.0 == window && r.1 == cards))?);
        let down = now();
        cx.update_window(window, |_, w, cx| -> Result<()> {
            ensure!(w.is_window_active());
            w.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position,
                    pressed_button: None,
                    modifiers: Default::default(),
                }),
                cx,
            );
            w.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    position,
                    button: MouseButton::Left,
                    click_count: 1,
                    first_mouse: false,
                    modifiers: Default::default(),
                }),
                cx,
            );
            Ok(())
        })??;
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
        ensure!(this.update(cx, |s, _| scoped(s, 4, enlarged, false))?);
        cx.update_window(window, |_, w, cx| -> Result<()> {
            ensure!(w.is_window_active());
            w.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    position,
                    button: MouseButton::Left,
                    click_count: 1,
                    modifiers: Default::default(),
                }),
                cx,
            );
            Ok(())
        })??;
        println!(
            "MAGS_EVENT_CLICK {}",
            json!({"stage":stage,"side":side,
            "x":f32::from(position.x),"y":f32::from(position.y),"down":down,"up":now()})
        );
    }
    painted(this, cx, "restored", None).await?;
    Ok(())
}

pub(in crate::app::editor) async fn run(
    this: &WeakEntity<StudioApp>,
    cx: &mut AsyncApp,
    stopped: bool,
) {
    if exercise(this, cx, stopped).await.is_err() {
        // Preserve the original one-shot sequence through Stop. The verifier
        // fails closed. Never retry a failed pointer press or a Play control.
        println!("MAGS_EVENT_FAILED stopped={stopped}");
    }
}

pub(in crate::app::editor) async fn paused(this: &WeakEntity<StudioApp>, cx: &mut AsyncApp) {
    let sample = this
        .update(cx, |app, _| {
            let e = &app.editor;
            if !owner(app)
                || e.state["playing"] != true
                || e.state["paused"] != true
                || e.capture
                || e.journal.selected != Some(4)
                || e.journal.entries.len() != 8
            {
                return None;
            }
            let observed = now();
            let view = e.game_status(observed);
            let p = view.frame?;
            Some(json!({"seq":p.seq, "capture":p.capture,"observed":observed,
            "age":observed-p.capture,"title":view.title,"detail":view.detail}))
        })
        .ok()
        .flatten();
    if let Some(receipt) = sample {
        println!("MAGS_PAUSED_FRAME {receipt}");
        cx.background_executor()
            .timer(Duration::from_millis(1800))
            .await;
    } else {
        println!("MAGS_EVENT_FAILED paused");
    }
}
