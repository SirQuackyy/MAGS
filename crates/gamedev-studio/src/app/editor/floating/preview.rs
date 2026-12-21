//! Separate read-only displays borrow the latest decoded picture. They do not
//! subscribe to Unity again, change main hit regions or take Game input.
use super::*;
use gpui::{AnyElement, Div, ObjectFit};

pub(super) const HEADER: f32 = 32.;
const FOOTER: f32 = 25.;

fn window(focus: &FocusHandle) -> gpui::Stateful<Div> {
    div()
        .id("preview-window")
        .track_focus(focus)
        .flex()
        .flex_col()
        .size_full()
        .overflow_hidden()
        .text_xs()
        .bg(rgb(0x12151a))
        .text_color(rgb(0xe4e9f3))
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
        })
}

fn close() -> gpui::Stateful<Div> {
    div()
        .id("close-preview")
        .cursor_pointer()
        .px_2()
        .py_1()
        .rounded_md()
        .hover(|s| s.bg(rgb(0x3156a0)))
        .child("Close  Esc")
        .on_click(|_, w, _| {
            if w.is_window_active() {
                w.remove_window();
            }
        })
}

pub(super) fn waiting(group: Group, _editor: &Editor, focus: &FocusHandle) -> Div {
    let title = if group == GamePreview { "Game preview" } else { "Scene preview" };
    let detail = "Waiting for the active project…";
    let pane = div().size_full().child(
        window(focus)
            .child(
                shell::row()
                    .flex_none()
                    .px_2()
                    .h(px(HEADER))
                    .bg(rgb(0x242930))
                    .child(div().flex_1().child(title))
                    .child(close()),
            )
            .child(
                div()
                    .p_3()
                    .text_color(rgb(0xaeb9c8))
                    .child(detail),
            ),
    );
    #[cfg(all(debug_assertions, target_os = "macos"))]
    let pane = pane.when_some(
        _editor.preview_probe(group, title, detail, false, 1., [0.; 2]),
        |d, marker| d.relative().child(marker),
    );
    pane
}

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
        let status = e.game_monitor(stamp);
        return (
            status.title,
            status.detail,
            status.frame.map(|f| pixels(&f.image)),
        );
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

pub(super) fn monitor(
    group: Group,
    e: &Editor,
    focus: FocusHandle,
    lens: &mut lens::Lens,
    w: &Window,
) -> Div {
    let time = now();
    let (title, detail, image) = view(group, e, time);
    let geometry = |stream, image: &Arc<RenderImage>| {
        let size = image.size(0);
        (stream, [size.width.0 as f32, size.height.0 as f32])
    };
    let key = if group == GamePreview {
        e.game_monitor(time)
            .frame
            .map(|f| geometry(f.stream, &f.image))
    } else if e.still.is_some() {
        None
    } else if let Some(still) = &e.cached {
        Some(geometry(u64::MAX, &still.image))
    } else {
        e.picture.as_ref().map(|f| geometry(f.stream, &f.image))
    };
    let size = w.viewport_size();
    lens.bind(
        &e.keys,
        key,
        [size.width.into(), f32::from(size.height) - HEADER - FOOTER],
    );
    #[cfg(all(debug_assertions, target_os = "macos"))]
    let stamp = e.preview_probe(
        group,
        title,
        &detail,
        image.is_some(),
        lens.value().zoom,
        lens.value().offset,
    );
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
        window(&focus)
            .child(
                lens.controls(
                    shell::row()
                        .flex_none()
                        .px_2()
                        .h(px(HEADER))
                        .bg(rgb(0x242930))
                        .child(div().flex_1().min_w_0().truncate().child(title)),
                )
                .child(close()),
            )
            .child(
                lens.viewport(
                    div()
                        .flex_1()
                        .flex()
                        .min_h_0()
                        .items_center()
                        .justify_center(),
                    body,
                ),
            )
            .child(
                shell::row()
                    .flex_none()
                    .px_2()
                    .gap_2()
                    .h(px(FOOTER))
                    .bg(rgb(0x202329))
                    .child(
                        div()
                            .text_color(rgb(0x92baff))
                            .child(if lens.value().zoom > 1. {
                                "View only · Drag to pan"
                            } else if key.is_some() {
                                "View only · Scroll to zoom"
                            } else {
                                "View only"
                            }),
                    )
                    .child(div().min_w_0().flex_1().truncate().child(detail)),
            ),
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
