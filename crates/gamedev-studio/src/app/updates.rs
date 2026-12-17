//! Settings → Updates: version, channel, "Check now", "Install update" (explicit click; asks
//! first while agents are running). Backend: `crate::backend::update`.

use super::StudioApp;
use crate::backend::update::{self as bu, UpdateUi};
use crate::widgets::{button, primary, section, theme::*};
use gpui::{div, prelude::*, rgb, Context, SharedString};
use toolchain_manager::update::{AvailableUpdate, CheckOutcome};

/// "just now" / "5 min ago" / "3 h ago" / "2 days ago".
pub fn ago(now_ms: u64, then_ms: u64) -> String {
    if then_ms == 0 {
        return "never".into();
    }
    let s = now_ms.saturating_sub(then_ms) / 1000;
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", s / 60),
        3600..=86_399 => format!("{} h ago", s / 3600),
        _ => format!("{} day(s) ago", s / 86_400),
    }
}

/// When the anonymous GitHub limit resets, in local time.
pub fn reset_label(reset_epoch_secs: Option<u64>) -> String {
    reset_epoch_secs
        .and_then(|s| jiff::Timestamp::from_second(s as i64).ok())
        .map(|t| format!("after {}", t.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%H:%M")))
        .unwrap_or_else(|| "in an hour".into())
}

/// First lines of the release notes for the inline preview.
pub fn notes_preview(notes: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = notes.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).collect();
    let mut out = lines.iter().take(max_lines).copied().collect::<Vec<_>>().join("\n");
    if lines.len() > max_lines {
        out.push_str("\n…");
    }
    out
}

impl StudioApp {
    fn start_install(&mut self, update: AvailableUpdate, force: bool, cx: &mut Context<Self>) {
        let rx = self.backend.install_update(update, force);
        cx.spawn(async move |this, cx| {
            let quit = rx.await.unwrap_or(false);
            if quit {
                // the relaunch step starts the new build once this process has exited
                cx.update(|cx| cx.quit());
            } else {
                let _ = this.update(cx, |_, cx| cx.notify());
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn updates_section(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let st: UpdateUi = bu::state();
        let d = &self.settings.draft.updates;
        let now = toolchain_manager::update::now_ms();
        let muted = |t: String| div().text_xs().text_color(rgb(MUTED)).child(t);
        let mut col = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section("UPDATES"))
            .child(muted(format!(
                "Installed: v{} · channel: stable (latest non-prerelease release on GitHub) · last check {}",
                env!("CARGO_PKG_VERSION"),
                ago(now, st.last_check_ms)
            )))
            .child(
                button("s-upd-auto", format!("{}Check for updates at startup (at most once a day)", if d.check_on_startup { "● " } else { "○ " }), if d.check_on_startup { ACCENT } else { MUTED })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings.draft.updates.check_on_startup = !this.settings.draft.updates.check_on_startup;
                        cx.notify();
                    })),
            )
            .child(self.settings.update_repo.clone());

        if self.backend.studio().is_some() && self.backend.engines.loaded().len()==1 && st.installing.is_none() {
            col=col.child(button("s-worker","Continue in background",ACCENT).on_click(cx.listener(|this,_,_,cx|{
                let backend=this.backend.clone();
                let rx=crate::worker::handoff(backend);
                cx.spawn(async move |_,cx|{
                    if rx.await.unwrap_or(false){cx.update(|cx|cx.quit());}
                }).detach();
            }))).child(muted("Run this session in the background. Reopen Workspace to monitor it or take control at a safe checkpoint.".to_owned()));
        }
        let busy = st.checking || st.installing.is_some();
        let check_label = if st.checking { "Checking…" } else { "Check now" };
        let mut row = div().flex().items_center().gap_1().child(button("s-upd-check", check_label, if busy { MUTED } else { ACCENT }).on_click(cx.listener(|this, _, _, cx| {
            let repo = this.settings.update_repo.read(cx).text.trim().to_owned();
            this.backend.check_updates(if repo.is_empty() { this.settings.draft.updates.repo.clone() } else { repo });
            cx.notify();
        })));
        if let Some(p) = &st.installing {
            row = row.child(div().text_xs().text_color(rgb(WARN)).child(p.clone()));
        }
        col = col.child(row);

        match st.outcome.clone() {
            None => {}
            Some(CheckOutcome::UpToDate { latest }) => col = col.child(div().text_xs().text_color(rgb(OK)).child(format!("You're on the latest version (latest release: {latest}).")) ),
            Some(CheckOutcome::NoRelease) => col = col.child(muted(format!("{} has no published release yet (or it is private).", st.checked_repo))),
            Some(CheckOutcome::RateLimited { reset_epoch_secs }) => {
                col = col.child(div().text_xs().text_color(rgb(WARN)).child(format!(
                    "GitHub's hourly limit for anonymous checks is used up on this network — try again {}.",
                    reset_label(reset_epoch_secs)
                )))
            }
            Some(CheckOutcome::NotInstallable { version, release_url, reason }) => {
                col = col.child(div().text_xs().text_color(rgb(WARN)).child(format!("{version}: {reason}"))).child(
                    button("s-upd-page", "Open release page", ACCENT).on_click(cx.listener(move |_, _, _, cx| cx.open_url(&release_url))),
                )
            }
            Some(CheckOutcome::Available(u)) => {
                let notes = notes_preview(&u.notes, 8);
                let (u1, u2, url) = (u.clone(), u.clone(), u.release_url.clone());
                let mut actions = div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().text_sm().text_color(rgb(OK)).child(format!("Version {} is available.", u.version)))
                    .child(button("s-upd-notes", "Release notes", ACCENT).on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url))));
                if !busy && st.confirm_running.is_none() {
                    actions = actions.child(primary("s-upd-install", "Install update", OK).on_click(cx.listener(move |this, _, _, cx| {
                        let running = this.backend.agents_running();
                        if running > 0 {
                            bu::set_confirm(Some(running));
                            cx.notify();
                        } else {
                            this.start_install(u1.clone(), false, cx);
                        }
                    })));
                }
                col = col.child(actions).child(muted(format!(
                    "Downloads {} ({:.1} MB), verifies it against the release's SHA256SUMS, swaps it in and restarts the studio.",
                    u.asset.name,
                    u.asset.size as f64 / 1_048_576.0
                )));
                if !notes.is_empty() {
                    col = col.child(div().text_xs().font_family(MONO).text_color(rgb(TEXT)).child(notes));
                }
                if let Some(n) = st.confirm_running {
                    col = col.child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(div().text_xs().text_color(rgb(WARN)).child(format!(
                                "{n} agent turn(s) are running. The update will wait for a safe checkpoint before restarting."
                            )))
                            .child(button("s-upd-force", "Update when safe", WARN).on_click(cx.listener(move |this, _, _, cx| this.start_install(u2.clone(), true, cx))))
                            .child(button("s-upd-cancel", "Cancel", MUTED).on_click(cx.listener(|_, _, _, cx| {
                                bu::set_confirm(None);
                                cx.notify();
                            }))),
                    );
                }
            }
        }
        if let Some(e) = st.error {
            col = col.child(div().text_xs().text_color(rgb(ERR)).child(SharedString::from(e)));
        }
        col
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(ago(10_000, 0), "never");
        assert_eq!(ago(70_000, 10_000), "1 min ago");
        assert_eq!(ago(10_000, 9_000), "just now");
        assert_eq!(ago(3 * 3_600_000 + 5, 5), "3 h ago");
        assert_eq!(ago(2 * 86_400_000, 1), "1 day(s) ago");
        assert_eq!(reset_label(None), "in an hour");
        assert!(reset_label(Some(1_765_400_000)).starts_with("after "));
        assert_eq!(notes_preview("a\n\nb\nc", 2), "a\nb\n…");
        assert_eq!(notes_preview("", 3), "");
    }
}
