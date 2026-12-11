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

/// Apps started from Finder/Dock get a minimal PATH (/usr/bin:/bin:/usr/sbin:/sbin), so tools
/// from Homebrew (codex, git, node, unity CLI…), cargo and pipx/uv would not be found by any
/// child process. Prepend the standard locations once, before any thread starts.
#[cfg(target_os = "macos")]
fn extend_macos_path() {
    let mut dirs: Vec<std::path::PathBuf> = ["/opt/homebrew/bin", "/opt/homebrew/sbin", "/usr/local/bin"].iter().map(Into::into).collect();
    if let Some(h) = std::env::var_os("HOME").map(std::path::PathBuf::from) {
        dirs.push(h.join(".cargo/bin"));
        dirs.push(h.join(".local/bin"));
    }
    let current = std::env::var_os("PATH").unwrap_or_default();
    let existing: Vec<std::path::PathBuf> = std::env::split_paths(&current).collect();
    let add: Vec<_> = dirs.into_iter().filter(|d| d.is_dir() && !existing.contains(d)).collect();
    if let Ok(joined) = std::env::join_paths(add.into_iter().chain(existing)) {
        // SAFETY-equivalent: called first thing in main(), before any other thread exists.
        std::env::set_var("PATH", joined);
    }
}

fn main() -> anyhow::Result<()> {
    #[cfg(target_os = "macos")]
    extend_macos_path();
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
    let backend = backend::Backend::new()?;
    backend.updates_on_startup();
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
