//! Optional continuation of the fully disconnected QA lab. The event frame
//! sources exist only in an unmounted model. The running editor remains offline.
use super::*;
use crate::app::editor::shortcuts::{Command, EditorAction};
use gpui::{
    AnyWindowHandle, AppContext, AsyncApp, Keystroke, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PlatformInput, WeakEntity,
};
use std::path::Path;
use studio_core::golden::sha256_hex;

pub(in crate::app::editor::playtest) fn enabled() -> bool {
    qa::replay::enabled() && std::env::var("MAGS_QA_RELOAD").as_deref() == Ok("1")
}

fn packet(game: bool, at: u64) -> Picture {
    // 6:1 blocks in GPUI byte order. The checker independently computes
    // every retained byte, including the row order and both source identities.
    let pixels = image::RgbaImage::from_fn(960, 540, |x, y| {
        let ink = if game { [22, 146, 238] } else { [215, 124, 59] };
        let base = if game { [28, 34, 48] } else { [56, 42, 28] };
        let x = x / 6;
        let y = y / 6;
        let lit = if game {
            (6..11).contains(&y) && (9..89).contains(&x)
                || (55..74).contains(&y) && (25..135).contains(&x)
        } else {
            x == 80 || y == 45 || (x / 20 + y / 15) % 2 == 0 && (10..80).contains(&y)
        };
        let [b, g, r] = if lit { ink } else { base };
        image::Rgba([b, g, r, 255])
    });
    Picture {
        size: PreviewSize::Compact,
        image: Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])),
        stream: 7,
        seq: if game { 71 } else { 105 },
        capture: at - if game { 35 } else { 53 },
        input: false,
        camera_ack: None,
        transform_preview: false,
        axes: None,
        drops: 0,
    }
}

pub(in crate::app::editor::playtest) fn seed(j: &mut Journal, root: &Path) -> Option<()> {
    let at = now();
    let (g, game) = async_channel::bounded(1);
    let (s, frames) = async_channel::bounded(1);
    let mut source = Editor {
        connected: true,
        state: json!({"activeScene":"Assets/Fixture.unity","playing":true,"paused":false}),
        game: Some(packet(true, at)),
        picture: Some(packet(false, at)),
        link: Some(Connection {
            root: root.to_owned(),
            send: async_channel::bounded(1).0,
            updates: async_channel::bounded(1).1,
            game,
            frames,
        }),
        ..Default::default()
    };
    source.journal.connected(at - 100);
    source.observe_play_origin(at - 90);
    let pair = Frames::observe(&source, at, true);
    drop((g, s));
    let lost = Frames::observe(&source, at + 1, true);
    if !pair.queued() || lost.queued() || j.entries.len() != 6 || j.frames.active.is_some() {
        return None;
    }
    j.entries
        .iter_mut()
        .find(|r| r.0 == 3 && r.2 == Event::Input(1, true))?
        .3 = pair;
    j.entries
        .iter_mut()
        .find(|r| r.0 == 4 && matches!(r.2, Event::Reply("exit", true, _)))?
        .3 = lost;
    j.frames = source.journal.frames;
    // A second synthetic source has no pictures. It cannot fill a missed slot.
    j.connected(at + 2);
    Some(())
}

fn inspect(e: &Editor, id: u64) -> Option<Value> {
    let j = &e.journal;
    let frames = &j.entries.iter().find(|r| r.0 == id)?.3;
    let mut packets = Vec::new();
    for slot in &frames.slots {
        packets.push(match (&slot.image, &slot.stamp) {
            (Image::Ready(bits), Some(stamp)) => {
                let data = bits.as_bytes(0)?;
                if data.len() != (W * H * 4) as usize {
                    return None;
                }
                json!({"stream":stamp.stream, "seq":stamp.seq, "age":frames.observed.checked_sub(stamp.capture)?,
                    "sha256":sha256_hex(data)})
            }
            (Image::Missing(why), None) => json!({"unavailable":why}),
            _ => return None,
        });
    }
    Some(
        json!({"id":id,"connection":frames.session,"current":j.frames.session,
        "label":frames.label(e),"at":frames.observed,"packets":packets}),
    )
}

pub(in crate::app::editor::playtest) async fn run(
    this: &WeakEntity<StudioApp>,
    cx: &mut AsyncApp,
    root: &Path,
    window: AnyWindowHandle,
    owner: Arc<AtomicU8>,
) -> Result<()> {
    let history = this.update(cx, |app, _| app.editor.journal.identity.clone())?;
    let mut replacement = None;
    for (stage, action, id, enlarged, reloaded) in [
        ("lost", "left", 4, None, false),
        ("recorded", "left", 3, None, false),
        ("game", "enlarge", 3, Some(0), false),
        ("reload", "retry", 3, Some(0), true),
        ("still-lost", "right", 4, None, true),
        ("retained", "left", 3, None, true),
    ] {
        let button = this.update(cx, |app, _| -> Result<_> {
            let e = &app.editor;
            ensure!(
                qa::replay::offline(app, root)
                    && e.windows.main == Some(window)
                    && e.mode == Mode::Playtest
                    && e.panel == Panel::Game
                    && e.journal.identity.matches(&history)
                    && e.journal.entries.len() == 6
                    && Arc::ptr_eq(&e.keys, replacement.as_ref().unwrap_or(&owner))
            );
            let mut hits = e.lab_targets.borrow_mut();
            let button = hits.get(replay::NAMES[0]).copied();
            hits.clear();
            Ok(button)
        })??;
        cx.update_window(window, |_, w, cx| -> Result<()> {
            ensure!(w.is_window_active());
            match action {
                "retry" => w.dispatch_action(Box::new(EditorAction(Command::Retry)), cx),
                "enlarge" => {
                    let position = button
                        .ok_or_else(|| anyhow::anyhow!("missing Game target"))?
                        .center();
                    let button = MouseButton::Left;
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
                            button,
                            click_count: 1,
                            first_mouse: false,
                            modifiers: Default::default(),
                        }),
                        cx,
                    );
                    w.dispatch_event(
                        PlatformInput::MouseUp(MouseUpEvent {
                            position,
                            button,
                            click_count: 1,
                            modifiers: Default::default(),
                        }),
                        cx,
                    );
                }
                key => {
                    w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                }
            }
            Ok(())
        })??;
        let started = Instant::now();
        loop {
            ensure!(started.elapsed() < Duration::from_secs(5), "reload guard");
            cx.background_executor()
                .timer(Duration::from_millis(120))
                .await;
            ensure!(cx.update_window(window, |_, w, _| w.is_window_active())?);
            let sample = this.update(cx, |app, _| {
                let e = &app.editor;
                let j = &e.journal;
                if !qa::replay::offline(app, root)
                    || e.windows.main != Some(window)
                    || e.mode != Mode::Playtest
                    || e.panel != Panel::Game
                    || e.picture.is_some()
                    || e.game.is_some()
                    || j.entries.len() != 6
                    || j.selected != Some(id)
                    || j.enlarged != enlarged
                    || !j.identity.matches(&history)
                    || j.counterpart(3)?.0 != 5
                    || j.counterpart(5)?.0 != 3
                    || j.counterpart(6).is_some()
                    || reloaded == Arc::ptr_eq(&owner, &e.keys)
                    || replacement
                        .as_ref()
                        .is_some_and(|r| !Arc::ptr_eq(r, &e.keys))
                {
                    return None;
                }
                let hits = e.lab_targets.borrow();
                let cards = replay::NAMES.map(|k| hits.get(k).copied());
                for (side, card) in cards.iter().enumerate() {
                    if card.is_some() != enlarged.is_none_or(|s| s == side)
                        || card.is_some_and(|r| r.size.width < px(30.) || r.size.height < px(15.))
                    {
                        return None;
                    }
                }
                let widths = cards.map(|c| c.map(|b| f32::from(b.size.width)));
                let proof = json!({"stage":stage,"action":action,"reloaded":reloaded,
                    "selected":inspect(e,id)?,"enlarged":enlarged,"widths":widths,
                    "related":j.counterpart(id).map(|r|r.0),"events":j.entries.len(),
                    "connected":e.connected,"game":e.game.is_some(),"camera":e.picture.is_some()});
                Some((e.keys.clone(), proof))
            })?;
            if let Some((keys, proof)) = sample {
                if reloaded && replacement.is_none() {
                    this.update(cx, |app, cx| {
                        app.editor.message =
                            "Offline QA fixture · synthetic frames and test results".into();
                        cx.notify();
                    })?;
                    replacement = Some(keys);
                }
                println!("MAGS_HISTORY_RELOAD {proof}");
                if stage == "retained" {
                    cx.background_executor().timer(Duration::from_secs(3)).await;
                }
                break;
            }
        }
    }
    Ok(())
}
