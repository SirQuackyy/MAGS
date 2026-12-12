//! Windows system-tray icon (Pause all / Resume / Quit). Toast notifications
//! for pending approvals and stalls are raised by `studio_core::notify`.

use crate::backend::Backend;
use std::sync::Arc;

#[cfg(windows)]
pub fn install(backend: Arc<Backend>, cx: &mut gpui::App) {
    use tray_icon::menu::{Menu, MenuEvent, MenuItem};
    use tray_icon::{Icon, TrayIconBuilder};

    let menu = Menu::new();
    let pause = MenuItem::new("Pause all agents", true, None);
    let resume = MenuItem::new("Resume agents", true, None);
    let quit = MenuItem::new("Quit", true, None);
    let _ = menu.append(&pause);
    let _ = menu.append(&resume);
    let _ = menu.append(&quit);
    // 32×32 accent-coloured square icon generated in code (no asset files).
    let mut rgba = Vec::with_capacity(32 * 32 * 4);
    for y in 0..32 {
        for x in 0..32 {
            let edge = x < 3 || y < 3 || x > 28 || y > 28;
            rgba.extend_from_slice(if edge { &[0x14, 0x16, 0x1b, 0xff] } else { &[0x82, 0xaa, 0xff, 0xff] });
        }
    }
    let icon = Icon::from_rgba(rgba, 32, 32).ok();
    let mut b = TrayIconBuilder::new().with_menu(Box::new(menu)).with_tooltip("MAGS — Multi Agent Game Studio");
    if let Some(i) = icon {
        b = b.with_icon(i);
    }
    let tray = match b.build() {
        Ok(t) => t,
        Err(e) => {
            tracing::warn!("tray icon unavailable: {e}");
            return;
        }
    };
    let (pause_id, resume_id, quit_id) = (pause.id().clone(), resume.id().clone(), quit.id().clone());
    cx.spawn(async move |cx| {
        let _tray = tray; // keep alive for the app lifetime
        loop {
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            while let Ok(ev) = MenuEvent::receiver().try_recv() {
                if ev.id == pause_id {
                    if let Some(s) = backend.studio() {
                        s.pause_all();
                    }
                } else if ev.id == resume_id {
                    if let Some(s) = backend.studio() {
                        s.resume_all();
                    }
                } else if ev.id == quit_id {
                    let _ = cx.update(|cx| cx.quit());
                    return;
                }
            }
        }
    })
    .detach();
}

#[cfg(not(windows))]
pub fn install(_backend: Arc<Backend>, _cx: &mut gpui::App) {}
