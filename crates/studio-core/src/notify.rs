//! Native notifications (only for pending approvals and stalls): Windows toasts, macOS
//! Notification Center (via `osascript`, no signing or entitlements needed).

/// Show a notification. Best effort; never fails the caller.
pub fn toast(title: &str, body: &str) {
    #[cfg(windows)]
    {
        use tauri_winrt_notification::{Duration, Toast};
        if let Err(e) = Toast::new(Toast::POWERSHELL_APP_ID).title(title).text1(body).duration(Duration::Short).show() {
            tracing::warn!("toast failed: {e:?}");
        }
    }
    #[cfg(target_os = "macos")]
    {
        let script = format!("display notification {} with title {}", applescript_str(body), applescript_str(title));
        // Own and wait for the child off the UI thread. Dropping a raw
        // std::process::Child without waiting leaves an exited process behind.
        if let Err(e)=std::thread::Builder::new().name("mags-notification".into()).spawn(move||{
            match studio_proc::std_command("/usr/bin/osascript").args(["-e",&script]).status(){
                Ok(status) if status.success()=>(),
                Ok(status)=>tracing::warn!("notification exited: {status}"),
                Err(e)=>tracing::warn!("notification failed: {e}"),
            }
        }) { tracing::warn!("notification worker failed: {e}"); }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        tracing::info!(target: "toast", "{title}: {body}");
    }
}

/// An AppleScript string literal (quotes and backslashes escaped, control chars dropped).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn applescript_str(s: &str) -> String {
    let cleaned: String = s.chars().filter(|c| !c.is_control() || *c == ' ').take(400).collect();
    format!("\"{}\"", cleaned.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(test)]
mod tests {
    #[test]
    fn applescript_strings_are_escaped() {
        assert_eq!(super::applescript_str(r#"say "hi" \ now"#), r#""say \"hi\" \\ now""#);
        assert_eq!(super::applescript_str("a\nb"), "\"ab\"");
    }
}
