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
    let imported = import().unwrap_or_default();
    let Some(dir) = studio_core::config::studio_config_dir() else {
        return imported;
    };
    let path = dir.join("editor-shortcuts.json");
    if !path.is_file() {
        return imported;
    }
    let remaps = std::fs::metadata(&path)
        .ok()
        .filter(|m| m.len() <= 16384)
        .and_then(|_| std::fs::read(path).ok())
        .and_then(|s| parse(&s));
    if remaps.is_none() {
        tracing::warn!("Invalid editor shortcut profile, using defaults");
    }
    if let Some(local) = remaps {
        let mut combined = imported;
        combined.extend(local.clone());
        return serde_json::to_vec(&combined)
            .ok()
            .and_then(|b| parse(&b))
            .unwrap_or(local);
    }
    imported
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
// Only opt in through an explicit, absolute local file. Unity's identifier
// strings are data. Never dispatch a menu path from a profile.
fn unity(bytes: &[u8]) -> Option<Remaps> {
    if bytes.len() > 512 * 1024 {
        return None;
    }
    let root: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let mut remaps = Remaps::new();
    for entry in root["m_Entries"].as_array()? {
        let Some(path) = entry["identifier"]["path"].as_str() else {
            continue;
        };
        let from = match path.strip_prefix("Main Menu/").unwrap_or(path) {
            "Tools/View" => "q",
            "Tools/Move" => "w",
            "Tools/Rotate" => "e",
            "Tools/Scale" => "r",
            "Tools/Rect" => "t",
            "Tools/Transform" => "y",
            "Window/General/Scene" => "ctrl-1",
            "Window/General/Game" => "ctrl-2",
            "Window/General/Inspector" => "ctrl-3",
            "Window/General/Hierarchy" => "ctrl-4",
            "Window/General/Project" => "ctrl-5",
            "Window/General/Console" => "ctrl-shift-c",
            _ => continue,
        };
        let Some([key]) = entry["combinations"].as_array().map(Vec::as_slice) else {
            continue;
        };
        let Some(code) = key["m_KeyCode"].as_u64() else {
            continue;
        };
        let Some(mask) = key["m_Modifiers"].as_u64() else {
            continue;
        };
        // Unity 6000.5 CoreModule. Physical Control (8) is distinct from
        // portable Action (2) on Mac. Skip unrepresentable combinations.
        if mask & !7 != 0 {
            continue;
        }
        let key = match code {
            48..=57 | 97..=122 => (code as u8 as char).to_string(),
            282..=293 => format!("f{}", code - 281),
            _ => continue,
        };
        let chord = format!(
            "{}{}{}{}",
            if mask & 2 != 0 { "ctrl-" } else { "" },
            if mask & 4 != 0 { "shift-" } else { "" },
            if mask & 1 != 0 { "alt-" } else { "" },
            key
        );
        if remaps.insert(from.into(), chord).is_some() {
            return None;
        }
    }
    parse(&serde_json::to_vec(&remaps).ok()?)
}
fn import() -> Option<Remaps> {
    let path = std::path::PathBuf::from(std::env::var_os("MAGS_UNITY_SHORTCUT_PROFILE")?);
    let metadata = path.symlink_metadata().ok()?;
    if !path.is_absolute()
        || path.extension()? != "shortcut"
        || !metadata.is_file()
        || metadata.len() > 512 * 1024
    {
        return None;
    }
    unity(&std::fs::read(&path).ok()?)
}

#[test]
fn unity_import_is_partial_and_preserves_required_commands() {
    use serde_json::json;
    let entry = |path: &str, code: u32, modifiers: u32| json!({"identifier":{"path":path},"combinations":[{"m_KeyCode":code,"m_Modifiers":modifiers}]});
    let input = |entries: Vec<serde_json::Value>| {
        serde_json::to_vec(&json!({"m_Entries":entries})).unwrap()
    };
    let got = unity(&input(vec![
        entry("Tools/Move", 105, 0),
        entry("Tools/Rotate", 106, 6),
        entry("Tools/Scale", 105, 8),
        entry("Custom/Run", 122, 2),
        json!({"identifier":{"path":"Tools/Rect"},"combinations":[]}),
    ]))
    .unwrap();
    assert_eq!(
        got,
        Remaps::from([
            ("w".into(), "i".into()),
            ("e".into(), "ctrl-shift-j".into())
        ])
    );
    for (key, mask) in [(122, 2), (121, 2), (101, 0), (107, 2), (112, 6)] {
        assert!(unity(&input(vec![entry("Tools/Move", key, mask)])).is_none())
    }
}
