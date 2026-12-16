//! Disconnected fixture. Only dispatch into the development window.
use super::*;
use gpui::{
    AppContext, Keystroke, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, ScrollEvent,
};
impl StudioApp {
    pub(in crate::app::editor) fn check_asset_dock(&mut self, cx: &mut Context<Self>) {
        if self.backend.studio().is_some()
            || self
                .editor
                .lab
                .as_ref()
                .is_none_or(|root| root.join("ProjectSettings").exists())
        {
            return;
        }
        self._tasks.push(cx.spawn(async move |this, cx| {
            replay(this, cx).await;
        }));
    }
}
async fn replay(this: gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) {
    let reopen = std::env::var_os("MAGS_CHECK_FAVORITES").is_some();
    let check_bookmarks = std::env::var_os("MAGS_CHECK_BOOKMARKS");
    let steps: &[(&str, f32, f32)] = if let Some(phase) = &check_bookmarks {
        match phase.to_str() {
            Some("retry") => &[
                ("favorite", 648., 537.),
                ("restore", 0., 0.),
                ("recheck", 793., 562.),
                ("choose", 283., 581.),
                ("finish", 0., 0.),
            ],
            Some("forget") => &[
                ("favorite", 648., 537.),
                ("forget", 851., 562.),
                ("finish", 0., 0.),
            ],
            Some("open") => &[
                ("favorite", 648., 537.),
                ("choose", 283., 581.),
                ("finish", 0., 0.),
            ],
            _ => return,
        }
    } else if reopen {
        &[
            ("favorite", 648., 537.),
            ("choose", 283., 581.),
            ("unpin", 612., 563.),
            ("finish", 0., 0.),
        ]
    } else {
        &[
            ("still", 760., 53.),
            ("model", 508., 588.),
            ("orbit", 693., 624.),
            ("zoom", 723., 624.),
            ("pin", 611., 563.),
            ("open-model", 0., 0.),
            ("turn-model", 939., 311.),
            ("wire", 813., 496.),
            ("solid", 813., 496.),
            ("return-model", 0., 0.),
            ("favorite", 649., 537.),
            ("all", 262., 537.),
            ("again", 509., 588.),
            ("right", 0., 0.),
            ("play", 0., 0.),
            ("pause", 0., 0.),
            ("resume", 0., 0.),
            ("image", 273., 585.),
            ("replace", 0., 0.),
            ("changed", 0., 0.),
            ("review", 0., 0.),
            ("back", 0., 0.),
            ("close", 0., 0.),
            ("film", 280., 670.),
            ("start-film", 0., 0.),
            ("pause-film", 0., 0.),
            ("next", 742., 678.),
            ("previous", 660., 678.),
            ("scrub", 617., 659.),
            ("review-clip", 0., 0.),
            ("review-next", 0., 0.),
            ("review-seek", 0., 0.),
            ("review-return", 945., 699.),
            ("return-project", 0., 0.),
            ("play-click", 700., 678.),
            ("hide", 415., 508.),
            ("return", 260., 508.),
            ("close-film", 0., 0.),
            ("large", 790., 537.),
            ("small", 748., 537.),
            ("filters", 701., 537.),
            ("audio", 409., 561.),
            ("choose", 279., 594.),
            ("scene", 0., 0.),
            ("wrong", 0., 0.),
            ("finish", 0., 0.),
        ]
    };
    for &(step, x, y) in steps {
        let delay = match step {
            "still" | "favorite" if reopen || check_bookmarks.is_some() => 1350,
            "still" | "orbit" => 1500,
            "changed" => 3000,
            _ => 950,
        };
        cx.background_executor()
            .timer(Duration::from_millis(delay))
            .await;
        let handle = this.update(cx, |app, cx| {
            let e = &app.editor;
            let project = &e.project;
            let (kind, a, b) = project.peek.as_ref().map(|p| p.sample(cx)).unwrap_or(("none", 0., 0.));
            let frame = e.outputs.linked_frame().map_or(-1, |n| n as i32);
            let (yaw, zoom) = e.outputs.model_sample(cx);
            let wire = e.outputs.model_wireframe(cx);
            let tiles = project.tiles.values().filter(|t| matches!(t, Tile::Image(_))).count();
            println!("MAGS_GRID before={step} tab={:?} panel={:?} files={} count={} favorites={} only={} size={:?} filter={} preview={kind} a={a:.2} b={b:.2} saved={} offline={} media_tiles={tiles} review_frame={frame} yaw={yaw:.2} zoom={zoom:.2} wire={wire}",
                app.tab, e.panel, e.files.len(), e.lower_matches().len(), project.settings.count(),
                project.favorites_only, project.settings.scale, project.kind, e.cached.is_some(), !e.connected);
            if check_bookmarks.is_some() {
                println!("MAGS_BOOKMARK {}",serde_json::json!({
                    "step":step,"only":project.favorites_only,"selected":project.selected(),
                    "shown":e.lower_matches().iter().map(|&i|&e.files[i]).collect::<Vec<_>>(),
                    "count":project.settings.count(),"verified":project.settings.verified,
                    "preview":kind, "scanning":project.refreshing.is_some(),"offline":!e.connected
                }));
            }
            e.windows.main
        }).unwrap();
        if step == "finish" || handle.is_none() {
            cx.update(|app| app.quit());
            return;
        }
        cx.update_window(handle.unwrap(), |_, w, cx| {
            let key = match step {
                "review" | "review-clip" | "open-model" => Some("enter"),
                "back" | "close" | "close-film" | "return-project" | "return-model" => {
                    Some("escape")
                }
                "right" | "review-next" => Some("right"),
                "play" | "pause" | "resume" | "wrong" | "start-film" | "pause-film" => {
                    Some("space")
                }
                "scene" => Some("ctrl-1"),
                _ => None,
            };
            let at = |dx| point(px(x + dx), px(y));
            let mov = |dx, button| {
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: at(dx),
                    pressed_button: button,
                    modifiers: Default::default(),
                })
            };
            if let Some(key) = key {
                w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
            } else if step == "zoom" {
                w.dispatch_event(
                    PlatformInput::Scroll(ScrollEvent {
                        position: at(0.),
                        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(60.))),
                        ..Default::default()
                    }),
                    cx,
                );
            } else if x > 0. {
                let dx = match step {
                    "orbit" | "turn-model" => 52.,
                    "scrub" => 180.,
                    _ => 0.,
                };
                w.dispatch_event(mov(0., None), cx);
                w.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        button: MouseButton::Left,
                        position: at(0.),
                        click_count: 1,
                        first_mouse: false,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
                if dx != 0. {
                    w.dispatch_event(mov(dx, Some(MouseButton::Left)), cx);
                }
                w.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        button: MouseButton::Left,
                        position: at(dx),
                        click_count: 1,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
                w.dispatch_event(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position: point(px(950.), px(224.)),
                        pressed_button: None,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
            }
        })
        .unwrap();
    }
}
