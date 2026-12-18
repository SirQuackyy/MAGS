//! Start the staged renderer without initializing Studio, account sessions or workflows.

use gpui::{canvas, div, prelude::*, App, Bounds, Pixels, TitlebarOptions, WindowOptions};
use std::io::Write;
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

struct ProbeView {
    painted: Arc<AtomicBool>,
}

impl Render for ProbeView {
    fn render(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> impl IntoElement {
        let painted = self.painted.clone();
        div().size_full().child("MAGS").child(
            canvas(|_, _, _| (), move |bounds: Bounds<Pixels>, _, _, _| {
                if f32::from(bounds.size.width) > 0. && f32::from(bounds.size.height) > 0. {
                    painted.store(true, Ordering::Release);
                }
            }).absolute().size_full(),
        )
    }
}

pub fn run() -> anyhow::Result<()> {
    let ready = Arc::new(AtomicBool::new(false));
    let outcome = ready.clone();
    gpui_platform::application().run(move |cx: &mut App| {
        let painted = Arc::new(AtomicBool::new(false));
        let checked = painted.clone();
        let opening = cx.open_window(
            WindowOptions {
                show: false,
                focus: false,
                titlebar: Some(TitlebarOptions { title: Some("MAGS".into()), ..Default::default() }),
                ..Default::default()
            },
            move |_, cx| cx.new(|_| ProbeView { painted }),
        );
        cx.spawn(async move |cx| {
            let result = async {
                let window = opening.await?;
                // A hidden window has no compositor callback. Explicit drawing
                // still exercises the native window and GPUI layout and paint.
                gpui::AppContext::update_window(cx, window.into(), |_, window, app| {
                    window.refresh();
                    window.draw(app).clear(app);
                })?;
                anyhow::ensure!(checked.load(Ordering::Acquire), "The staged window did not paint");
                // Some native event loops terminate the process on quit.
                let mut output = std::io::stdout().lock();
                writeln!(output, "{}", toolchain_manager::update::WINDOW_PROBE_READY)?;
                output.flush()?;
                Ok::<(), anyhow::Error>(())
            }.await;
            outcome.store(result.is_ok(), Ordering::Release);
            cx.update(|app| app.quit());
        }).detach();
    });
    anyhow::ensure!(ready.load(Ordering::Acquire), "The staged desktop window did not initialize");
    Ok(())
}
