//! Native Windows toast notifications (only for pending approvals and stalls).

/// Show a toast. Best effort; never fails the caller.
pub fn toast(title: &str, body: &str) {
    #[cfg(windows)]
    {
        use tauri_winrt_notification::{Duration, Toast};
        if let Err(e) = Toast::new(Toast::POWERSHELL_APP_ID).title(title).text1(body).duration(Duration::Short).show() {
            tracing::warn!("toast failed: {e:?}");
        }
    }
    #[cfg(not(windows))]
    {
        tracing::info!(target: "toast", "{title}: {body}");
    }
}
