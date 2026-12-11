//! GameDev Agent Studio — Windows desktop app (gpui on DirectX 11).
//!
//! Hosts the multi-agent harness (`studio-core`) on a tokio runtime and
//! renders the 3-pane studio UI with gpui.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod backend;
mod preview;
mod state;
mod tray;
mod widgets;

use gpui::{prelude::*, px, size, App, Bounds, SharedString, TitlebarOptions, WindowBounds, WindowOptions};

fn main() -> anyhow::Result<()> {
    // Log to %LOCALAPPDATA%\gamedev-studio\logs\studio.log (release builds have no console).
    let filter = tracing_subscriber::EnvFilter::try_from_env("STUDIO_LOG").unwrap_or_else(|_| "info".into());
    let log_file = studio_core::config::logs_dir().and_then(|d| {
        std::fs::create_dir_all(&d).ok()?;
        std::fs::OpenOptions::new().create(true).append(true).open(d.join("studio.log")).ok()
    });
    match log_file {
        Some(f) => tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false).with_writer(std::sync::Mutex::new(f)).init(),
        None => tracing_subscriber::fmt().with_env_filter(filter).init(),
    }
    let backend = backend::Backend::new()?;
    let b2 = backend.clone();
    gpui_platform::application().run(move |cx: &mut App| {
        app::palette::bind_keys(cx);
        let bounds = Bounds::centered(None, size(px(1680.), px(1000.)), cx);
        let backend = b2.clone();
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions { title: Some(SharedString::from("GameDev Agent Studio")), ..Default::default() }),
                ..Default::default()
            },
            move |window, cx| {
                let view = cx.new(|cx| app::StudioApp::new(backend, cx));
                // root focus so global shortcuts (Ctrl+K, F5, Ctrl+B…) work before anything is clicked
                let focus = view.read(cx).focus.clone();
                window.focus(&focus, cx);
                view
            },
        )
        .detach_and_log_err(cx);
        tray::install(b2.clone(), cx);
        cx.activate(true);
    });
    backend.shutdown();
    Ok(())
}
