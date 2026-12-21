//! Select a device for this audition without changing the system route.
use super::*;
use studio_media::player::timeline::{output_devices, OutputDevice};

#[derive(Default)]
enum Picker {
    #[default]
    Closed,
    Loading(Arc<()>),
    Ready(Arc<[OutputDevice]>),
    Failed(String),
}

#[derive(Default)]
pub(super) struct Route {
    selected: Option<OutputDevice>,
    picker: Picker,
}

impl Route {
    pub(super) fn selected(&self) -> Option<&OutputDevice> {
        self.selected.as_ref()
    }

    pub(super) fn dismiss(&mut self) {
        self.picker = Picker::Closed;
    }
}

fn available(app: &StudioApp, w: &gpui::Window) -> bool {
    let mix = &app.cutscene_ui.transport.mix;
    mix.open
        && !mix.silent
        && w.is_window_active()
        && app.tab == crate::app::Tab::Cutscenes
        && !app.palette_open
        && app.editor_visible()
        && app.cutscene_ui.loaded_root == app.output_root()
}

impl Monitor {
    pub(in super::super::super) fn output_button(
        &self,
        cx: &mut Context<StudioApp>,
    ) -> Option<impl IntoElement> {
        if !self.open || self.silent {
            return None;
        }
        let label = if !cfg!(any(windows, target_os = "macos")) {
            "Output unavailable".to_owned()
        } else {
            format!(
                "Output · {}",
                self.output
                    .selected()
                    .map_or("System default", OutputDevice::name)
            )
        };
        Some(button("story-output", label, ACCENT).on_click(cx.listener(|s, _, w, cx| {
            if !available(s, w) || !cfg!(any(windows, target_os = "macos")) {
                return;
            }
            w.focus(&s.focus, cx);
            let output = &mut s.cutscene_ui.transport.mix.output;
            if !matches!(output.picker, Picker::Closed) {
                output.dismiss();
                cx.notify();
                return;
            }
            let request = Arc::new(());
            output.picker = Picker::Loading(request.clone());
            cx.spawn(async move |owner, cx| {
                let result = cx.background_executor().spawn(async { output_devices() }).await;
                let _ = owner.update(cx, |s, cx| {
                    let output = &mut s.cutscene_ui.transport.mix.output;
                    if !matches!(&output.picker, Picker::Loading(token) if Arc::ptr_eq(token, &request)) {
                        return;
                    }
                    output.picker = match result {
                        Ok(devices) => Picker::Ready(devices.into()),
                        Err(e) => Picker::Failed(e.to_string()),
                    };
                    cx.notify();
                });
            }).detach();
            cx.notify();
        })))
    }

    pub(in super::super::super) fn output_options(
        &self,
        cx: &mut Context<StudioApp>,
    ) -> Option<Div> {
        let row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .text_xs()
            .text_color(rgb(MUTED));
        let options = match &self.output.picker {
            Picker::Closed => return None,
            Picker::Loading(_) => return Some(row.child("Finding local audio outputs…")),
            Picker::Failed(reason) => return Some(row.text_color(rgb(WARN)).child(reason.clone())),
            Picker::Ready(options) => options,
        };
        let mut row = row.child("Audition output");
        for (index, device) in std::iter::once(None)
            .chain(options.iter().map(Some))
            .enumerate()
        {
            let selected = device == self.output.selected();
            let label = device
                .map_or("System default", OutputDevice::name)
                .to_owned();
            let shown = options.clone();
            row = row.child(button(
                ("story-output-device", index),
                label,
                if selected { ACCENT } else { MUTED },
            ).on_click(cx.listener(move |s, _, w, cx| {
                if !available(s, w) {
                    return;
                }
                let t = &mut s.cutscene_ui.transport;
                if !matches!(&t.mix.output.picker, Picker::Ready(current) if Arc::ptr_eq(current, &shown)) {
                    return;
                }
                let next = index.checked_sub(1).map(|index| shown[index].clone());
                if t.mix.output.selected != next {
                    t.pause_voice();
                    t.mix.output.selected = next;
                }
                t.mix.output.dismiss();
                w.focus(&s.focus, cx);
                cx.notify();
            })));
        }
        if options.is_empty() {
            row = row.child("No additional outputs available");
        }
        Some(row)
    }
}
