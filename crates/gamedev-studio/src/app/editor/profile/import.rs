//! Unity is a read-only source. Map known identifiers, never menu paths.
//! Reject a conflicting group together, including chains which now end at
//! a still-occupied key. Independent rows and complete swaps remain usable.
use super::*;
use serde_json::Value;
const MAX_IMPORT: usize = 512 * 1024;

#[derive(Clone, Default)]
pub(super) struct Report {
    pub(super) accepted: Vec<String>,
    pub(super) skipped: Vec<String>,
    pub(super) error: Option<&'static str>,
}

pub(super) fn read(path: &Path) -> Result<Vec<u8>> {
    if !path.is_absolute() || path.extension().is_none_or(|e| e != "shortcut") {
        return Err("Choose a Unity .shortcut file");
    }
    read_file(path, MAX_IMPORT)?.ok_or("Unity profile is unavailable")
}

fn entry(row: &Value) -> Result<(&'static str, String)> {
    let path = row["identifier"]["path"]
        .as_str()
        .ok_or("Missing command identifier")?;
    let from = match path.strip_prefix("Main Menu/").unwrap_or(path) {
        "File/New Scene" | "File/New Scene..." => "ctrl-n",
        "File/Open Scene" | "File/Open Scene..." => "ctrl-o",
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
        _ => return Err("No matching MAGS command"),
    };
    let Some([k]) = row["combinations"].as_array().map(Vec::as_slice) else {
        return Err("Expected a single key combination");
    };
    let code = k["m_KeyCode"].as_u64().ok_or("Missing key code")?;
    let mask = k["m_Modifiers"].as_u64().ok_or("Missing modifier mask")?;
    if mask & !7 != 0 {
        return Err("Physical Control or unsupported modifier");
    }
    let key = match code {
        48..=57 | 97..=122 => (code as u8 as char).to_string(),
        282..=293 => format!("f{}", code - 281),
        _ => return Err("Unsupported Unity key code"),
    };
    Ok((
        from,
        format!(
            "{}{}{}{}",
            if mask & 2 != 0 { "ctrl-" } else { "" },
            if mask & 4 != 0 { "shift-" } else { "" },
            if mask & 1 != 0 { "alt-" } else { "" },
            key
        ),
    ))
}

pub(super) fn apply(
    bytes: &[u8],
    draft: &mut Remaps,
    keep_local: bool,
    voice: &str,
) -> Result<Report> {
    if bytes.len() > MAX_IMPORT {
        return Err("Unity file exceeds 512 KiB");
    }
    let root: Value = serde_json::from_slice(bytes).map_err(|_| "Invalid Unity shortcut JSON")?;
    let rows = root["m_Entries"]
        .as_array()
        .ok_or("Missing Unity shortcut entries")?;
    if rows.len() > 4096 {
        return Err("More than 4,096 Unity shortcuts");
    }
    let mut report = Report::default();
    let mut pending = Vec::new();
    let mut sources = BTreeMap::new();
    let mut targets = BTreeMap::new();
    for (i, row) in rows.iter().enumerate() {
        let label = row["identifier"]["path"]
            .as_str()
            .unwrap_or("Unknown")
            .chars()
            .filter(|c| !c.is_control())
            .take(48)
            .collect::<String>();
        let label = format!("{} · {label}", i + 1);
        match entry(row) {
            Err(why) => report.skipped.push(format!("{label} · {why}")),
            Ok((from, to)) => {
                *sources.entry(from).or_insert(0) += 1;
                if keep_local && draft.contains_key(from) {
                    report.skipped.push(format!("{label} · Local override"));
                } else if let Err(why) = check_target(&to, voice) {
                    report.skipped.push(format!("{label} · {why}"));
                } else {
                    *targets.entry(to.clone()).or_insert(0) += 1;
                    pending.push((label, from, to));
                }
            }
        }
    }
    pending.retain(|(label, from, to)| {
        if sources[from] > 1 || targets[to] > 1 {
            report
                .skipped
                .push(format!("{label} · Duplicate command or shortcut"));
            return false;
        }
        true
    });
    loop {
        let attempted: BTreeSet<_> = pending.iter().map(|e| e.1).collect();
        pending.retain(|(label, _, to)| {
            if let Some(existing) = owner(draft, to).filter(|key| !attempted.contains(key)) {
                // Preserve startup assignments that predate new Scene, Project and camera defaults.
                // Interactive imports still report every conflict for review.
                if keep_local && matches!(existing, "ctrl-a" | "shift-f" | "z" | "x" | "ctrl-shift-f" | "ctrl-n" | "ctrl-o" | "k" | "shift-k") && !draft.contains_key(existing) {
                    return true;
                }
                report.skipped.push(format!(
                    "{label} · Already used by {}",
                    name(existing).unwrap_or(existing)
                ));
                return false;
            }
            true
        });
        if attempted.len() == pending.len() {
            break;
        }
    }
    let mut next = draft.clone();
    for (label, from, to) in pending {
        let cmd = REGISTRY
            .iter()
            .find(|e| e.2 == from)
            .ok_or("Unknown shortcut")?
            .0;
        let key = |raw| crate::app::editor::shortcuts::format_key(cmd, raw);
        report.accepted.push(format!(
            "{label} · {} → {}",
            key(binding(draft, from)),
            key(&to)
        ));
        next.insert(from.to_owned(), to);
    }
    if !valid(&next) {
        return Err("Unresolved shortcut conflict");
    }
    *draft = next;
    Ok(report)
}
