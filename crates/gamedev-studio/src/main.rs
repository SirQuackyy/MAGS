//! MAGS — Multi Agent Game Studio.
//!
//! Hosts the multi-agent harness (`studio-core`) on a tokio runtime and
//! renders the studio workspace with gpui.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod backend;
mod worker;
mod window_probe;
#[cfg(target_os = "macos")]
mod keychain;
#[cfg(target_os = "macos")]
mod device_session;
mod preview;
mod state;
mod tray;
mod widgets;
mod icons;

use gpui::{prelude::*, px, size, App, Bounds, SharedString, TitlebarOptions, WindowBounds, WindowOptions};

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let command = args.next();
    if command.as_deref().is_some_and(|arg| arg == studio_core::engine::HOSTED_UNITY_GUARDIAN_ARG) {
        anyhow::ensure!(args.next().is_none(), "Unexpected hosted Unity guardian argument");
        return tokio::runtime::Builder::new_current_thread().enable_all().build()?
            .block_on(studio_core::engine::run_hosted_unity_guardian());
    }
    if command.as_deref().is_some_and(|arg| arg == toolchain_manager::update::recovery::COMMAND) {
        let directory = args.next().ok_or_else(|| anyhow::anyhow!("Missing update state folder"))?;
        anyhow::ensure!(args.next().is_none(), "Unexpected update watch argument");
        return toolchain_manager::update::recovery::watch(
            std::path::Path::new(&directory), std::io::stdin().lock());
    }
    if command.as_deref().is_some_and(|arg| arg == toolchain_manager::update::WINDOW_PROBE_ARG) {
        anyhow::ensure!(args.next().is_none(), "Unexpected window probe argument");
        return window_probe::run();
    }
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
    if worker::command()? { return Ok(()) }
    let check = std::env::args_os().any(|arg| arg == "--check-ui");
    let small = check && std::env::var_os("MAGS_CHECK_COMPACT").is_some();
    let pending_update = if check { None } else { backend::update::startup_plan() };
    let backend = backend::Backend::new()?;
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
        let opening = cx.open_window(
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
        );
        if check {
            opening.detach_and_log_err(cx);
        } else {
            let backend = b2.clone();
            cx.spawn(async move |_| {
                opening.await?;
                backend.updates_on_startup(pending_update);
                Ok::<(), anyhow::Error>(())
            }).detach_and_log_err(cx);
        }
        if !check { tray::install(b2.clone(), cx); }
        cx.activate(true);
    });
    if !check {worker::finish_ui(&backend);}
    backend.shutdown();
    Ok(())
}
