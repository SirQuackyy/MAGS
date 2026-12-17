//! Two isolated layouts share all three tools in different orders. Replay
//! the actual saved-tab bindings with and without an existing key profile.
use super::*;

pub(super) fn enabled(phase: &str) -> bool {
    matches!(phase, "tabs-cycle" | "tabs-remap")
}

pub(super) fn order(phase: &str) -> [Tab; 3] {
    use Tab::{Lighting, Materials, Vfx};
    if phase == "tabs-remap" {
        [Lighting, Vfx, Materials]
    } else {
        [Lighting, Materials, Vfx]
    }
}

pub(super) fn chord(phase: &str, step: &str) -> Result<Option<Keystroke>> {
    let remap = phase == "tabs-remap";
    let (original, next, primary) = match step {
        "old-next" if remap => (true, true, false),
        "old-prev" if remap => (true, false, false),
        "held-right" | "ime-right" | "text-right" | "scene-right" | "next" => (false, true, false),
        "previous" => (false, false, false),
        "wrap-next" => (false, true, true),
        "wrap-prev" => (false, false, true),
        _ => return Ok(None),
    };
    let raw = match (
        remap && !original,
        next,
        primary && cfg!(target_os = "macos"),
    ) {
        (false, false, false) => "ctrl-pageup",
        (false, true, false) => "ctrl-pagedown",
        (false, false, true) => "cmd-pageup",
        (false, true, true) => "cmd-pagedown",
        (true, false, false) => "ctrl-alt-j",
        (true, true, false) => "ctrl-alt-k",
        (true, false, true) => "cmd-alt-j",
        (true, true, true) => "cmd-alt-k",
    };
    let keystroke =
        Keystroke::parse(raw).map_err(|_| anyhow::anyhow!("unavailable cycle chord"))?;
    ensure!(
        profile::resolve(&keystroke) == (!original).then_some(Command::SwitchToolTab(next)),
        "unexpected tool shortcut owner for {step}"
    );
    println!(
        "MAGS_TOOL_CYCLE_BINDING {}",
        json!({"step":step,"key":raw,"next":(!original).then_some(next)})
    );
    Ok(Some(keystroke))
}

impl Session<'_> {
    pub(super) async fn cycle_tabs(&mut self, cx: &mut AsyncApp, hold: u64) -> Result<()> {
        let [first, second, third] = order(self.phase);
        let remap = self.phase == "tabs-remap";
        let configured = if remap {
            ["ctrl-alt-j", "ctrl-alt-k"]
        } else {
            ["ctrl-pageup", "ctrl-pagedown"]
        };
        ensure!(
            profile::current("ctrl-pageup") == configured[0]
                && profile::current("ctrl-pagedown") == configured[1],
            "Unexpected saved-tab profile"
        );
        if remap {
            self.input(cx, "old-next").await?;
            self.input(cx, "old-prev").await?;
            self.gesture(cx, first, "tabs", "unbound", hold).await?;
        }
        let checks: &[(&'static str, Tab, &[&'static str])] = &[
            ("held", first, &["held-right"]),
            ("ime", first, &["ime-right"]),
            ("text", first, &["ctrl-k", "text-right", "dismiss-field"]),
            (
                "scene",
                first,
                &["focus-scene", "scene-right", "refocus-tab"],
            ),
            ("cycle-2", second, &["next"]),
            ("cycle-3", third, &["next"]),
            ("cycle-first", first, &["wrap-next"]),
            ("cycle-last", third, &["wrap-prev"]),
            ("cycle-back", second, &["previous"]),
            ("cycle-menu", first, &["menu-previous"]),
            (
                "cycle-palette",
                second,
                &["ctrl-k", "query-tab", "invoke-tab"],
            ),
        ];
        for &(action, tool, keys) in checks {
            for &key in keys {
                self.input(cx, key).await?;
            }
            self.gesture(cx, tool, "tabs", action, hold).await?;
        }
        Ok(())
    }
}
