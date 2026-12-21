//! Per-installation keymap. Profiles contain only canonical registry chords.
//! A draft never participates in dispatch before a successful atomic save.
use super::shortcuts::{Command, REGISTRY};
use gpui::Keystroke;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{OnceLock, RwLock},
};
mod import;
mod panel;
pub(super) use panel::Panel;
#[cfg(debug_assertions)]
mod acceptance;
#[cfg(debug_assertions)]
mod guards;
#[cfg(debug_assertions)]
mod replay;

#[cfg(debug_assertions)]
pub(super) fn replay_ownership() -> bool {
    std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("shortcut-profile")
        && std::env::var("MAGS_KEY_PHASE").as_deref() == Ok("ownership")
}

type Remaps = BTreeMap<String, String>;
type Result<T> = std::result::Result<T, &'static str>;

const MAX_LOCAL: usize = 16 * 1024;
const FIXED: &[&str] = &[
    "ctrl-z",
    "ctrl-shift-z",
    "ctrl-y",
    "tab",
    "shift-tab",
    "ctrl-tab",
    "ctrl-shift-tab",
    "escape",
    "enter",
    "ctrl-k",
    "ctrl-shift-p",
    "ctrl-shift-s",
];
fn fixed(chord: &str) -> bool {
    chord.is_empty() || FIXED.contains(&chord)
}

fn name(before: &str) -> Option<&'static str> {
    REGISTRY.iter().find(|e| e.2 == before).map(|e| e.1)
}

fn binding<'a>(map: &'a Remaps, before: &'a str) -> &'a str {
    // A new default must yield to a pre-existing explicit assignment.
    if matches!(before, "ctrl-a" | "shift-f" | "z" | "x" | "ctrl-shift-f" | "ctrl-n" | "ctrl-o" | "shift-up" | "shift-down"
        | "shift-left" | "shift-right" | "alt-left" | "alt-right" | "k" | "shift-k"
        | "v" | "shift-v" | "ctrl-shift-alt-j" | "ctrl-shift-alt-left" | "ctrl-shift-alt-right" | "ctrl-pageup" | "ctrl-pagedown")
        && !map.contains_key(before)
        && map.values().any(|key| key == before)
    {
        return "";
    }
    map.get(before).map_or(before, String::as_str)
}

fn owner<'a>(map: &'a Remaps, chord: &str) -> Option<&'static str> {
    REGISTRY
        .iter()
        .find(|e| !e.2.is_empty() && binding(map, e.2) == chord)
        .map(|e| e.2)
}

fn normalize(key: &Keystroke) -> Option<String> {
    let m = key.modifiers;
    if m.function || (m.platform && (m.control || key.key == "tab" || !cfg!(target_os = "macos"))) {
        return None;
    }
    Some(format!(
        "{}{}{}{}",
        if m.control || m.platform { "ctrl-" } else { "" },
        if m.shift { "shift-" } else { "" },
        if m.alt { "alt-" } else { "" },
        key.key.to_ascii_lowercase()
    ))
}

// A parsed GPUI key can still be an arbitrary string or a chord that can
// never arrive here. Keep the writable language portable and one stroke.
fn check_target(chord: &str, voice: &str) -> Result<()> {
    if fixed(chord) {
        return Err("Reserved for history, navigation or editor controls");
    }
    if chord.len() > 36 || !chord.is_ascii() {
        return Err("Use a letter, digit, arrow, Space, F1–F12 or Ctrl+Page Up/Down");
    }
    let os = if cfg!(target_os = "macos") {
        gpui::OperatingSystem::Mac
    } else if cfg!(windows) {
        gpui::OperatingSystem::Windows
    } else {
        gpui::OperatingSystem::Linux
    };
    let mut key = Keystroke::parse_with_os(chord, os).map_err(|_| "Unsupported shortcut")?;
    let k = key.key.as_str();
    if key.modifiers.platform
        || normalize(&key).as_deref() != Some(chord)
        || !(k.len() == 1 && k.as_bytes()[0].is_ascii_alphanumeric()
            || matches!(k, "space" | "left" | "right" | "up" | "down")
            || matches!(chord, "ctrl-pageup" | "ctrl-pagedown")
            || matches!(
                k,
                "f1" | "f2"
                    | "f3"
                    | "f4"
                    | "f5"
                    | "f6"
                    | "f7"
                    | "f8"
                    | "f9"
                    | "f10"
                    | "f11"
                    | "f12"
            ))
    {
        return Err("Use a letter, digit, arrow, Space, F1–F12 or Ctrl+Page Up/Down");
    }
    if matches!(chord, "ctrl-shift-space" | "alt-f4" | "ctrl-alt-delete")
        || (cfg!(target_os = "macos")
            && matches!(
                chord,
                "ctrl-q" | "ctrl-h" | "ctrl-m" | "ctrl-w" | "ctrl-space"
            ))
    {
        return Err("Reserved for the system or push-to-talk");
    }
    if !voice.is_empty() {
        if crate::app::voice::ptt_matches(voice, &key) {
            return Err("Already used by push-to-talk");
        }
        if cfg!(target_os = "macos") && key.modifiers.control {
            key.modifiers.control = false;
            key.modifiers.platform = true;
            if crate::app::voice::ptt_matches(voice, &key) {
                return Err("Already used by push-to-talk");
            }
        }
    }
    Ok(())
}

fn valid(map: &Remaps) -> bool {
    let mut seen = BTreeSet::new();
    map.iter().all(|(before, after)| {
        name(before).is_some() && !fixed(before) && check_target(after, "").is_ok()
    }) && REGISTRY
        .iter()
        .filter(|e| !e.2.is_empty())
        .map(|e| binding(map, e.2))
        .filter(|key| !key.is_empty())
        .all(|key| seen.insert(key))
}

fn parse(bytes: &[u8]) -> Option<Remaps> {
    if bytes.len() > MAX_LOCAL {
        return None;
    }
    let map = serde_json::from_slice(bytes).ok()?;
    valid(&map).then_some(map)
}

fn read_file(path: &Path, limit: usize) -> Result<Option<Vec<u8>>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("Unable to inspect the profile"),
    };
    if !path.is_absolute() || !metadata.is_file() || metadata.len() > limit as u64 {
        return Err("Choose a small regular file. Links and oversized files are unsupported.");
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(limit as u64 + 1).read_to_end(&mut bytes))
        .map_err(|_| "Unable to read the profile")?;
    if bytes.len() > limit {
        return Err("Profile exceeds the size limit");
    }
    Ok(Some(bytes))
}

#[derive(Clone, Default)]
struct Profile {
    effective: Remaps,
    raw: Option<Vec<u8>>,
    report: import::Report,
    blocked: Option<&'static str>,
}

fn path() -> Result<PathBuf> {
    studio_core::config::studio_config_dir()
        .filter(|p| p.is_absolute())
        .map(|p| p.join("editor-shortcuts.json"))
        .ok_or("Local preferences are unavailable")
}

// Unlock on every return path. On Unix a concurrently forking process
// can briefly hold a duplicate descriptor past the original file's drop.
struct PreferenceLock(fs::File);
impl Drop for PreferenceLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

impl Profile {
    fn read() -> Self {
        if cfg!(test) {
            return Self::default();
        }
        let mut value = Self::default();
        match path().and_then(|path| read_file(&path, MAX_LOCAL)) {
            Err(why) => value.blocked = Some(why),
            Ok(Some(bytes)) => {
                if let Some(map) = parse(&bytes) {
                    value.effective = map;
                    value.raw = Some(bytes);
                } else {
                    value.blocked = Some("Fix or move the invalid local profile and restart MAGS");
                }
            }
            Ok(None) => (),
        }
        if let Some(src) = std::env::var_os("MAGS_UNITY_SHORTCUT_PROFILE") {
            match import::read(Path::new(&src))
                .and_then(|bytes| import::apply(&bytes, &mut value.effective, true, ""))
            {
                Ok(report) => value.report = report,
                Err(reason) => value.report.error = Some(reason),
            }
        }
        value
    }
    fn persist(&self, path: &Path, draft: &Remaps) -> Result<Vec<u8>> {
        if let Some(why) = self.blocked {
            return Err(why);
        }
        if !valid(draft) {
            return Err("Resolve shortcut conflicts before saving");
        }
        let dir = path
            .parent()
            .filter(|p| p.is_absolute())
            .ok_or("Preferences folder unavailable")?;
        fs::create_dir_all(dir).map_err(|_| "Unable to open preferences folder")?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join("editor-shortcuts.lock"))
            .map_err(|_| "Unable to open preferences lock")?;
        lock.try_lock()
            .map_err(|_| "Another editor is saving shortcuts. Try again.")?;
        let _guard = PreferenceLock(lock);
        if read_file(path, MAX_LOCAL)? != self.raw {
            return Err("Shortcuts changed in another editor. Restart MAGS before saving.");
        }
        let bytes = serde_json::to_vec_pretty(draft).map_err(|_| "Invalid shortcut profile")?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)
            .map_err(|_| "Unable to create preferences file")?;
        temp.write_all(&bytes)
            .and_then(|_| temp.as_file().sync_all())
            .map_err(|_| "Unable to write shortcuts")?;
        temp.persist(path)
            .map_err(|_| "Unable to replace shortcuts file")?;
        Ok(bytes)
    }
}

fn active() -> &'static RwLock<Profile> {
    static PROFILE: OnceLock<RwLock<Profile>> = OnceLock::new();
    PROFILE.get_or_init(|| RwLock::new(Profile::read()))
}
fn snapshot() -> Profile {
    active().read().unwrap_or_else(|e| e.into_inner()).clone()
}

pub(super) fn current(chord: &str) -> String {
    let map = active().read().unwrap_or_else(|e| e.into_inner());
    binding(&map.effective, chord).to_owned()
}

fn command_chord(k: &Keystroke) -> Option<String> {
    let mut chord = normalize(k)?;
    // The key labeled Delete on Mac keyboards reports Backspace. Respect a
    // remap by translating the physical key before looking up the profile.
    if cfg!(target_os = "macos") && k.modifiers.platform && chord == "ctrl-backspace" {
        chord = "ctrl-delete".to_owned();
    }
    Some(chord)
}

pub(super) fn resolve(k: &Keystroke) -> Option<Command> {
    let chord = command_chord(k)?;
    if !cfg!(target_os = "macos") && chord == "ctrl-y" {
        return Some(Command::Redo);
    }
    let map = active().read().unwrap_or_else(|e| e.into_inner());
    REGISTRY
        .iter()
        .find(|e| !e.2.is_empty() && binding(&map.effective, e.2) == chord)
        .map(|e| e.0)
}

#[cfg(test)]
mod tests;
