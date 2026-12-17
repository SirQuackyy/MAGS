//! MAGS — Multi Agent Game Studio.
//!
//! Hosts the multi-agent harness (`studio-core`) on a tokio runtime and
//! renders the studio workspace with gpui.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod backend;
mod preview;
mod state;
mod tray;
mod widgets;
mod icons;

use gpui::{prelude::*, px, size, App, Bounds, SharedString, TitlebarOptions, WindowBounds, WindowOptions};

fn main() -> anyhow::Result<()> {
    #[cfg(target_os = "macos")]
    studio_proc::extend_macos_path();
    // Log to the studio data dir's logs/studio.log (release builds have no console).
    let filter = tracing_subscriber::EnvFilter::try_from_env("STUDIO_LOG").unwrap_or_else(|_| "info".into());
    let log_file = studio_core::config::logs_dir().and_then(|d| {
        std::fs::create_dir_all(&d).ok()?;
        std::fs::OpenOptions::new().create(true).append(true).open(d.join("studio.log")).ok()
    });
    match log_file {
        Some(f) => tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false).with_writer(std::sync::Mutex::new(f)).init(),
        None => tracing_subscriber::fmt().with_env_filter(filter).init(),
    }
    let check = std::env::args_os().any(|arg| arg == "--check-ui");
    let small = check && std::env::var_os("MAGS_CHECK_COMPACT").is_some();
    let backend = backend::Backend::new()?;
    if !check && app::editor::lab().is_none() { backend.updates_on_startup(); }
    let b2 = backend.clone();
    gpui_platform::application().run(move |cx: &mut App| {
        // macOS can terminate directly from the native quit callback. Let
        // Tokio finish background reads while GPUI is dropping the windows.
        let polls = b2.editor_polls.clone();
        cx.on_app_quit(move |cx| {
            let closing = polls.retire();
            let grace = gpui::SHUTDOWN_TIMEOUT.saturating_sub(std::time::Duration::from_millis(30));
            let timer = cx.background_executor().timer(grace.min(closing.remaining()));
            closing.finish(timer)
        }).detach();
        app::palette::bind_keys(cx);
        let dimensions = if small { size(px(820.), px(620.)) } else if check && std::env::var_os("MAGS_CHECK_WIDE").is_some() { size(px(1360.), px(900.)) } else { size(px(1180.), px(740.)) };
        let bounds = Bounds::centered(None, dimensions, cx);
        let backend = b2.clone();
        let mut options = WindowOptions::default();
        if app::editor::enabled() {
            // A hard 33 ms cap loses a whole display interval whenever the
            // incoming camera frame narrowly misses a paint. Allow headroom
            // for the foreground editor only, keeping thermal and idle caps.
            options.low_power_frame_interval = Some(std::time::Duration::from_millis(16));
        }
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions { title: Some(SharedString::from("MAGS — Multi Agent Game Studio")), ..Default::default() }),
                ..options
            },
            move |window, cx| {
                let view = cx.new(|cx| app::StudioApp::new(backend, check, cx));
                // root focus so global shortcuts (Ctrl+K, F5, Ctrl+B…) work before anything is clicked
                let focus = view.read(cx).focus.clone();
                window.focus(&focus, cx);
                view
            },
        )
        .detach_and_log_err(cx);
        if !check { tray::install(b2.clone(), cx); }
        cx.activate(true);
    });
    backend.shutdown();
    Ok(())
}
