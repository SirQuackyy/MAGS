//! User-local, per-installation keyboard profile. The project cannot supply
//! key bindings. Map default chords to their replacements, never to shell
//! commands, tool names, Git operations or agent actions.
use super::shortcuts::REGISTRY;
use gpui::Keystroke;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::OnceLock,
};

type Remaps = BTreeMap<String, String>;

fn parse(bytes: &[u8]) -> Option<Remaps> {
    if bytes.len() > 16384 {
        return None;
    }
    let remaps: Remaps = serde_json::from_slice(bytes).ok()?;
    // Keep primary history aliases, Escape and panel traversal available
    // even if an input profile is incomplete or from another platform.
    let fixed = [
        "ctrl-z",
        "ctrl-shift-z",
        "ctrl-y",
        "ctrl-tab",
        "ctrl-shift-tab",
        "escape",
        "ctrl-k",
        "ctrl-shift-p",
        "ctrl-shift-s",
    ];
    for (before, after) in &remaps {
        if before.is_empty()
            || !REGISTRY.iter().any(|e| e.2 == before)
            || fixed.contains(&before.as_str())
            || fixed.contains(&after.as_str())
            || after.is_empty()
        {
            return None;
        }
        let os = if cfg!(target_os = "macos") {
            gpui::OperatingSystem::Mac
        } else if cfg!(target_os = "windows") {
            gpui::OperatingSystem::Windows
        } else {
            gpui::OperatingSystem::Linux
        };
        let key = Keystroke::parse_with_os(after, os).ok()?;
        let m = key.modifiers;
        let canonical = format!(
            "{}{}{}{}",
            if m.control { "ctrl-" } else { "" },
            if m.shift { "shift-" } else { "" },
            if m.alt { "alt-" } else { "" },
            key.key
        );
        if m.function
            || m.platform
            || &canonical != after
            || after != &after.to_ascii_lowercase()
            || matches!(key.key.as_str(), "tab" | "enter" | "escape")
        {
            return None;
        }
    }
    let mut chords = BTreeSet::new();
    for &(_, _, chord) in REGISTRY {
        if !chord.is_empty() && !chords.insert(remaps.get(chord).map_or(chord, String::as_str)) {
            return None;
        }
    }
    Some(remaps)
}

fn read() -> Remaps {
    let Some(dir) = studio_core::config::studio_config_dir() else {
        return Remaps::new();
    };
    let path = dir.join("editor-shortcuts.json");
    if !path.is_file() {
        return Remaps::new();
    }
    let remaps = std::fs::metadata(&path)
        .ok()
        .filter(|m| m.len() <= 16384)
        .and_then(|_| std::fs::read(path).ok())
        .and_then(|s| parse(&s));
    if remaps.is_none() {
        tracing::warn!("Invalid editor shortcut profile, using defaults");
    }
    remaps.unwrap_or_default()
}

pub(super) fn binding(chord: &'static str) -> &'static str {
    static PROFILE: OnceLock<Remaps> = OnceLock::new();
    if cfg!(test) {
        return chord;
    }
    PROFILE
        .get_or_init(read)
        .get(chord)
        .map_or(chord, String::as_str)
}

#[test]
fn reject_ambiguous_or_unsafe_profile() {
    assert!(parse(br#"{"w":"e","e":"w"}"#).is_some());
    for data in [
        r#"{"w":"e"}"#,
        r#"{"w":"ctrl-y"}"#,
        r#"{"ctrl-z":"i"}"#,
        r#"{"f":"enter"}"#,
        r#"{"arbitrary":"g"}"#,
        r#"{"f":"cmd-k"}"#,
        r#"{"w":"escape"}"#,
    ] {
        assert!(parse(data.as_bytes()).is_none(), "{data}");
    }
}
