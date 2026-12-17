//! Separate read-only displays borrow the latest decoded picture. They do not
//! subscribe to Unity again, change main hit regions or take Game input.
use super::*;
use gpui::{AnyElement, Div, ObjectFit};

fn describe_scene(connected: bool, captured: u64, stamp: u64, seq: u64) -> (&'static str, String) {
    match stamp.checked_sub(captured) {
        _ if !connected => ("Scene · offline", format!("Last frame · #{seq}")),
        None => ("Scene · waiting", "Frame time unavailable".into()),
        Some(age) if age >= 1000 => (
            "Scene · stalled",
            format!("Last frame · {:.1} s old", age as f64 / 1000.),
        ),
        Some(age) => ("Scene · camera preview", format!("Frame #{seq} · {age} ms")),
    }
}

fn pixels(frame: &Arc<RenderImage>) -> AnyElement {
    img(frame.clone())
        .size_full()
        .object_fit(ObjectFit::Contain)
        .into_any_element()
}

fn view(group: Group, e: &Editor, stamp: u64) -> (&'static str, String, Option<AnyElement>) {
    if group == GamePreview {
        let status = e.game_status(stamp);
        // Do not repeat the interactive pane's capture hint in a monitor.
        let detail = match status.frame {
            Some(f) if status.title == "Game · final frame" => format!(
                "Frame #{} · {} ms · Input in Playtest",
                f.seq,
                stamp.saturating_sub(f.capture)
            ),
            _ => status.detail,
        };
        return (status.title, detail, status.frame.map(|f| pixels(&f.image)));
    }
    if let Some(path) = &e.still {
        return (
            "Scene · camera still",
            "Single capture".into(),
            Some(
                img(path.clone())
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element(),
            ),
        );
    }
    if let Some(still) = &e.cached {
        return (
            "Scene · saved still",
            still.label(e.connected),
            Some(pixels(&still.image)),
        );
    }
    if let Some(f) = &e.picture {
        let (title, detail) = describe_scene(e.connected, f.capture, stamp, f.seq);
        return (title, detail, Some(pixels(&f.image)));
    }
    (
        "Scene · waiting",
        "Open Unity or choose a saved still in Studio".into(),
        None,
    )
}

pub(super) fn monitor(group: Group, e: &Editor, focus: FocusHandle) -> Div {
    let (title, detail, image) = view(group, e, now());
    #[cfg(all(debug_assertions, target_os = "macos"))]
    let stamp = e.preview_probe(group, title, &detail, image.is_some());
    let body = match image {
        Some(image) => image,
        None => div()
            .max_w_full()
            .px_3()
            .text_color(rgb(0xaeb9c8))
            .child(detail.clone())
            .into_any_element(),
    };
    let pane = div().size_full().child(
        div()
            .id("preview-window")
            .track_focus(&focus)
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .text_xs()
            .bg(rgb(0x12151a))
            .text_color(rgb(0xe4e9f3))
            .child(
                shell::row()
                    .flex_none()
                    .px_2()
                    .h(px(32.))
                    .bg(rgb(0x242930))
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .child(
                        div()
                            .id("close-preview")
                            .cursor_pointer()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .hover(|s| s.bg(rgb(0x3156a0)))
                            .child("Close  Esc")
                            .on_click(|_, w, _| w.remove_window()),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .min_h_0()
                    .items_center()
                    .justify_center()
                    .child(body),
            )
            .child(
                shell::row()
                    .flex_none()
                    .px_2()
                    .gap_2()
                    .h(px(25.))
                    .bg(rgb(0x202329))
                    .child(div().text_color(rgb(0x92baff)).child("View only"))
                    .child(div().min_w_0().flex_1().truncate().child(detail)),
            )
            .on_key_down(|ev: &KeyDownEvent, w, cx| {
                cx.stop_propagation();
                if !ev.prefer_character_input
                    && !ev.is_held
                    && ev.keystroke.key == "escape"
                    && ev.keystroke.modifiers == gpui::Modifiers::default()
                    && w.is_window_active()
                {
                    w.remove_window();
                }
            }),
    );
    #[cfg(all(debug_assertions, target_os = "macos"))]
    let pane = pane.when_some(stamp, |d, marker| d.relative().child(marker));
    pane
}

#[test]
fn camera_monitor_never_calls_disconnected_stale_or_future_pixels_live() {
    assert_eq!(
        describe_scene(true, 5, 1004, 17).0,
        "Scene · camera preview"
    );
    assert_eq!(describe_scene(true, 5, 1005, 17).0, "Scene · stalled");
    assert_eq!(describe_scene(true, 1006, 1005, 17).0, "Scene · waiting");
    assert_eq!(describe_scene(false, 1004, 1005, 17).0, "Scene · offline");
}
