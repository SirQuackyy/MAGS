//! Adaptive music: a music project (`Design/music/<name>.toml`) of cues made of stem layers,
//! music states the game switches between, transition rules, stingers and parameters.
//!
//! * [`MusicProject`] is the committed source of truth; the Music tab and the audio-sound agent
//!   (`music_project`) edit it, `music_build` turns it into the `adaptive-music` starter kit's
//!   ScriptableObjects (MusicSet + one MusicCue per cue) through the Unity bridge.
//! * [`validate`] explains every problem in plain words with a fix hint ([`Issue`]).
//! * [`timing`]: beat/bar/phrase math (when a transition or stinger lands) — the C# runtime
//!   (`MusicTiming.cs`) uses the same formulas.
//! * [`mix`]: intensity → per-layer gain curves, mute/solo, the studio's preview mix.
//! * [`view`]: pure view-model helpers for the Music tab (grid, lanes, graph, labels).
//! * [`hooks`]: the gameplay calls (`MusicDirector.Instance.SetState("combat")` …).

mod asset_path;
pub use asset_path::{audio_binding, audio_path};
pub mod hooks;
pub mod mix;
pub mod studio;
pub mod timing;
pub mod view;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Music projects live here (committed with the game).
pub const MUSIC_DIR: &str = "Design/music";
/// Stems the studio generates/imports and the built assets go under `<AUDIO_ROOT>/<project>/`.
pub const AUDIO_ROOT: &str = "Assets/_Project/Audio/Music";
/// The built-in parameter every layer follows unless it names another one.
pub const INTENSITY: &str = "intensity";
/// `from`/`to` value matching every state in a transition rule.
pub const ANY: &str = "*";
pub const STARTER_KIT: &str = "adaptive-music";
pub const RUNTIME_NAMESPACE: &str = "Game.Starter.Music";

fn one() -> u32 {
    1
}
fn four() -> u32 {
    4
}
fn default_smoothing() -> f32 {
    1.5
}
fn default_fade() -> f32 {
    0.1
}
fn default_max() -> f32 {
    1.0
}
fn default_param() -> String {
    INTENSITY.into()
}
fn default_crossfade() -> f32 {
    1.0
}
fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

/// How a layer fades in/out around its intensity range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Curve {
    Linear,
    /// Smoothstep — gentle start and end (default).
    #[default]
    Smooth,
    /// Constant-power (sine) — keeps the overall loudness steady while layers trade places.
    EqualPower,
}

impl Curve {
    pub const ALL: [Curve; 3] = [Curve::Linear, Curve::Smooth, Curve::EqualPower];
    pub fn label(self) -> &'static str {
        match self {
            Curve::Linear => "Linear",
            Curve::Smooth => "Smooth",
            Curve::EqualPower => "Equal power",
        }
    }
    /// Value the C# runtime (`MusicCurve`) uses.
    pub fn index(self) -> u8 {
        match self {
            Curve::Linear => 0,
            Curve::Smooth => 1,
            Curve::EqualPower => 2,
        }
    }
}

/// When a transition or stinger happens relative to the music's grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Sync {
    /// Right away (crossfade only).
    Immediate,
    NextBeat,
    /// On the next downbeat (default — musical and still quick).
    #[default]
    NextBar,
    /// At the end of the current phrase (`phrase_bars` bars).
    EndOfPhrase,
}

impl Sync {
    pub const ALL: [Sync; 4] = [Sync::Immediate, Sync::NextBeat, Sync::NextBar, Sync::EndOfPhrase];
    pub fn label(self) -> &'static str {
        match self {
            Sync::Immediate => "Immediately",
            Sync::NextBeat => "Next beat",
            Sync::NextBar => "Next bar",
            Sync::EndOfPhrase => "End of phrase",
        }
    }
    pub fn index(self) -> u8 {
        match self {
            Sync::Immediate => 0,
            Sync::NextBeat => 1,
            Sync::NextBar => 2,
            Sync::EndOfPhrase => 3,
        }
    }
}

/// Instrument family of a stem (drives the lane colour and the generation prompt).
pub const ROLES: &[&str] = &["drums", "percussion", "bass", "pads", "chords", "melody", "lead", "fx", "other"];

/// One stem of a cue, audible over an intensity range.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layer {
    pub id: String,
    #[serde(default)]
    pub role: String,
    /// Project-relative path (`Assets/_Project/Audio/Music/<project>/<cue>_<layer>.wav`); empty = not made yet.
    #[serde(default)]
    pub file: String,
    #[serde(default, skip_serializing_if = "is_default")]
    pub volume_db: f32,
    /// Fully audible from `min` to `max` of its parameter (0–1).
    #[serde(default)]
    pub min: f32,
    #[serde(default = "default_max")]
    pub max: f32,
    /// Width of the fade below `min` and above `max`.
    #[serde(default = "default_fade")]
    pub fade: f32,
    #[serde(default)]
    pub curve: Curve,
    /// Parameter that drives this layer (default `intensity`).
    #[serde(default = "default_param")]
    pub param: String,
    /// Prompt used to generate this stem (kept for regenerating).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt: String,
}

impl Layer {
    pub fn new(id: &str, role: &str, min: f32, max: f32) -> Self {
        Self { id: id.into(), role: role.into(), file: String::new(), volume_db: 0.0, min, max, fade: default_fade(), curve: Curve::Smooth, param: INTENSITY.into(), prompt: String::new() }
    }
}

/// A piece of music (a loop of `bars` bars) made of layered stems.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cue {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    pub bpm: f32,
    #[serde(default = "four")]
    pub beats_per_bar: u32,
    pub bars: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
    /// Words for the generator ("tense, low strings, heartbeat drums").
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mood: String,
    /// Seconds before the first downbeat in the stem files.
    #[serde(default, skip_serializing_if = "is_default")]
    pub offset_s: f32,
    /// `false` = play once (transition segments, victory jingles).
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub looped: bool,
    #[serde(default, rename = "layer")]
    pub layers: Vec<Layer>,
}

fn yes() -> bool {
    true
}
fn is_true(b: &bool) -> bool {
    *b
}

impl Cue {
    pub fn new(id: &str, bpm: f32, bars: u32) -> Self {
        Self { id: id.into(), title: String::new(), bpm, beats_per_bar: 4, bars, key: String::new(), mood: String::new(), offset_s: 0.0, looped: true, layers: vec![] }
    }
    pub fn display(&self) -> &str {
        if self.title.is_empty() {
            &self.id
        } else {
            &self.title
        }
    }
    /// Exact length of `bars` bars, seconds.
    pub fn length_s(&self) -> f64 {
        timing::bar_len(self.bpm as f64, self.beats_per_bar) * self.bars as f64
    }
}

/// A situation in the game (explore, combat, boss…) → which cue plays and how intense.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MusicState {
    pub id: String,
    pub cue: String,
    /// Intensity applied when the state starts (keeps the current value when unset).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intensity: Option<f32>,
    /// `SetIntensity` is clamped into this range while the state is active.
    #[serde(default)]
    pub min: f32,
    #[serde(default = "default_max")]
    pub max: f32,
}

/// How to get from one state to another.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transition {
    /// State id or `*` (any).
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub sync: Sync,
    #[serde(default = "four")]
    pub phrase_bars: u32,
    #[serde(default = "default_crossfade")]
    pub crossfade_s: f32,
    /// Play this stinger on the switch point.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via_stinger: Option<String>,
    /// Play this (one-shot) cue first, then the target state's cue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via_segment: Option<String>,
}

impl Transition {
    pub fn new(from: &str, to: &str, sync: Sync, crossfade_s: f32) -> Self {
        Self { from: from.into(), to: to.into(), sync, phrase_bars: 4, crossfade_s, via_stinger: None, via_segment: None }
    }
}

/// A one-shot accent ("alert", "level up") synced to the beat.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stinger {
    pub id: String,
    #[serde(default)]
    pub file: String,
    #[serde(default = "next_beat")]
    pub sync: Sync,
    #[serde(default, skip_serializing_if = "is_default")]
    pub volume_db: f32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt: String,
}

fn next_beat() -> Sync {
    Sync::NextBeat
}

/// A custom 0–1 control besides `intensity` (e.g. `danger`, `underwater`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parameter {
    pub id: String,
    #[serde(default)]
    pub default: f32,
    #[serde(default = "default_smoothing")]
    pub smoothing_s: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MusicProject {
    #[serde(default = "one")]
    pub version: u32,
    pub name: String,
    #[serde(default)]
    pub default_state: String,
    /// Seconds `SetIntensity` takes to settle (exponential smoothing time constant).
    #[serde(default = "default_smoothing")]
    pub smoothing_s: f32,
    #[serde(default, rename = "cue")]
    pub cues: Vec<Cue>,
    #[serde(default, rename = "state")]
    pub states: Vec<MusicState>,
    #[serde(default, rename = "transition")]
    pub transitions: Vec<Transition>,
    #[serde(default, rename = "stinger")]
    pub stingers: Vec<Stinger>,
    #[serde(default, rename = "parameter")]
    pub parameters: Vec<Parameter>,
}

impl MusicProject {
    pub fn new(name: &str) -> Self {
        Self { version: 1, name: name.into(), default_state: String::new(), smoothing_s: default_smoothing(), cues: vec![], states: vec![], transitions: vec![], stingers: vec![], parameters: vec![] }
    }
    pub fn cue(&self, id: &str) -> Option<&Cue> {
        self.cues.iter().find(|c| c.id == id)
    }
    pub fn cue_mut(&mut self, id: &str) -> Option<&mut Cue> {
        self.cues.iter_mut().find(|c| c.id == id)
    }
    pub fn state(&self, id: &str) -> Option<&MusicState> {
        self.states.iter().find(|s| s.id == id)
    }
    pub fn stinger(&self, id: &str) -> Option<&Stinger> {
        self.stingers.iter().find(|s| s.id == id)
    }
    /// Parameter ids a layer may follow (`intensity` + custom ones).
    pub fn parameter_ids(&self) -> Vec<String> {
        std::iter::once(INTENSITY.to_owned()).chain(self.parameters.iter().map(|p| p.id.clone())).collect()
    }
    /// The rule used for `from → to`: exact pair, then `* → to`, then `from → *`, then `* → *`.
    pub fn rule_for(&self, from: &str, to: &str) -> Option<&Transition> {
        let pick = |f: &str, t: &str| self.transitions.iter().find(|r| r.from == f && r.to == t);
        pick(from, to).or_else(|| pick(ANY, to)).or_else(|| pick(from, ANY)).or_else(|| pick(ANY, ANY))
    }
    /// Every referenced audio file (stems + stingers), project-relative.
    pub fn files(&self) -> Vec<String> {
        self.cues.iter().flat_map(|c| c.layers.iter().map(|l| l.file.clone())).chain(self.stingers.iter().map(|s| s.file.clone())).filter(|f| !f.is_empty()).collect()
    }
    /// Where this project's stems and built assets go.
    pub fn audio_dir(&self) -> String {
        format!("{AUDIO_ROOT}/{}", self.name)
    }
    /// Suggested file for a stem the studio creates.
    pub fn stem_path(&self, cue: &str, layer: &str, ext: &str) -> String {
        format!("{}/{}_{}.{ext}", self.audio_dir(), cue, layer)
    }
}

// ------------------------------------------------------------------ files

/// Project names are file names: letters, digits, `-`, `_` (1–48 chars).
pub fn sanitize_name(name: &str) -> Result<String> {
    let n = name.trim();
    if n.is_empty() || n.len() > 48 || !n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        bail!("music project names use letters, digits, - and _ (1–48 characters), e.g. `Main` or `boss-fight` — got `{name}`");
    }
    Ok(n.to_owned())
}

/// Ids (cues, layers, states, stingers, parameters): lowercase letters, digits, `_`, `-`.
pub fn id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// `"Boss Fight!"` → `boss_fight`.
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('_') && !out.is_empty() {
            out.push('_');
        }
    }
    let out = out.trim_end_matches('_').chars().take(40).collect::<String>();
    if out.is_empty() {
        "item".into()
    } else {
        out
    }
}

/// A fresh id based on `base` that is not in `taken`.
pub fn unique_id(base: &str, taken: &[&str]) -> String {
    let base = slug(base);
    if !taken.contains(&base.as_str()) {
        return base;
    }
    (2..).map(|i| format!("{base}_{i}")).find(|c| !taken.contains(&c.as_str())).unwrap()
}

pub fn project_path(root: &Path, name: &str) -> Result<PathBuf> {
    Ok(root.join(MUSIC_DIR).join(format!("{}.toml", sanitize_name(name)?)))
}

pub fn from_toml(text: &str) -> Result<MusicProject> {
    toml::from_str(text).map_err(|e| anyhow::anyhow!("music project is not valid TOML: {e}"))
}

pub fn to_toml(p: &MusicProject) -> Result<String> {
    let body = toml::to_string_pretty(p).context("serialising the music project")?;
    Ok(format!("# Adaptive music project — edit in the studio's Music tab or by hand.\n# Docs: docs/adaptive-music.md\n{body}"))
}

pub fn load(root: &Path, name: &str) -> Result<MusicProject> {
    let path = project_path(root, name)?;
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    from_toml(&text).with_context(|| format!("{MUSIC_DIR}/{name}.toml"))
}

/// Write the project (atomically); `name` becomes the file name.
pub fn save(root: &Path, p: &MusicProject) -> Result<PathBuf> {
    let path = project_path(root, &p.name)?;
    let text = to_toml(p)?;
    from_toml(&text).context("round-trip check of the saved file")?;
    std::fs::create_dir_all(path.parent().unwrap())?;
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &path)?;
    Ok(path)
}

pub fn list_projects(root: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(root.join(MUSIC_DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            (p.extension().is_some_and(|x| x == "toml")).then(|| p.file_stem()?.to_str().map(str::to_owned)).flatten()
        })
        .filter(|n| sanitize_name(n).is_ok())
        .collect();
    v.sort();
    v
}

/// Stems that moved (e.g. after Accept & Import in the review queue) are found again by file
/// name under `Assets/`. Returns `(old, new)` for every path it updated.
pub fn relink(root: &Path, p: &mut MusicProject) -> Vec<(String, String)> {
    let missing: BTreeSet<String> = p.files().into_iter().filter(|f| audio_path(root, f, false).is_err()).collect();
    if missing.is_empty() {
        return vec![];
    }
    let basename = |f: &str| f.rsplit(['/', '\\']).next().unwrap_or_default().to_ascii_lowercase();
    let wanted: BTreeSet<_> = missing.iter().map(|f| basename(f)).collect();
    let mut by_name: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let entries = walkdir::WalkDir::new(root.join("Assets")).follow_root_links(false).follow_links(false).into_iter();
    #[cfg(windows)]
    let entries = entries.filter_entry(|e| {
        use std::os::windows::fs::MetadataExt;
        e.path().symlink_metadata().is_ok_and(|m| m.file_attributes() & 0x400 == 0)
    });
    for entry in entries {
        // An incomplete search cannot establish a unique match.
        let Ok(e) = entry else { return vec![] };
        if !e.file_type().is_file() { continue; }
        let Some(name) = e.file_name().to_str().map(str::to_ascii_lowercase) else { continue };
        if !wanted.contains(&name) { continue; }
        let Some(rel) = e.path().strip_prefix(root).ok().and_then(Path::to_str) else { continue };
        let rel = rel.replace(std::path::MAIN_SEPARATOR, "/");
        if audio_path(root, &rel, false).is_ok() {
            by_name.entry(name).or_default().push(rel);
        }
    }
    let mut changes = vec![];
    let mut fix = |f: &mut String| {
        if !missing.contains(f.as_str()) {
            return;
        }
        if let Some([only]) = by_name.get(&basename(f)).map(Vec::as_slice) {
            if audio_path(root, only, false).is_err() || audio_path(root, f, false).is_ok() { return; }
            changes.push((f.clone(), only.clone()));
            *f = only.clone();
        }
    };
    for c in &mut p.cues {
        for l in &mut c.layers {
            fix(&mut l.file);
        }
    }
    for s in &mut p.stingers {
        fix(&mut s.file);
    }
    changes
}

pub fn is_audio(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [".wav", ".ogg", ".mp3", ".flac", ".aif", ".aiff"].iter().any(|e| n.ends_with(e))
}

// ------------------------------------------------------------------ validation

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Error,
    Warning,
    Info,
}

/// What an issue is about (the UI shows it next to that item).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", content = "id")]
pub enum Target {
    Project,
    Cue(String),
    Layer(String, String),
    State(String),
    Transition(usize),
    Stinger(String),
    Parameter(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Issue {
    pub level: Level,
    pub target: Target,
    pub message: String,
    /// What to do about it.
    pub hint: String,
}

fn issue(level: Level, target: Target, message: impl Into<String>, hint: impl Into<String>) -> Issue {
    Issue { level, target, message: message.into(), hint: hint.into() }
}

fn dupes<'a>(ids: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut seen = BTreeSet::new();
    let mut d = vec![];
    for i in ids {
        if !seen.insert(i) && !d.contains(&i) {
            d.push(i);
        }
    }
    d
}

/// Check the project; with `root`, also that every file exists and is a Unity asset.
pub fn validate(p: &MusicProject, root: Option<&Path>) -> Vec<Issue> {
    use Level::*;
    let mut v = vec![];
    if p.version != 1 {
        v.push(issue(Error, Target::Project, format!("Unknown project version {}", p.version), "Set version = 1."));
    }
    if sanitize_name(&p.name).is_err() {
        v.push(issue(Error, Target::Project, format!("The project name “{}” can't be used as a file name", p.name), "Use letters, digits, - and _ only."));
    }
    if !(0.0..=20.0).contains(&p.smoothing_s) {
        v.push(issue(Warning, Target::Project, format!("Intensity smoothing is {:.1} s", p.smoothing_s), "Use 0–20 s (1–2 s feels natural)."));
    }
    if p.cues.is_empty() {
        v.push(issue(Warning, Target::Project, "No music yet", "Add a cue: Generate with AI, Import files or Start from template."));
    }
    for d in dupes(p.cues.iter().map(|c| c.id.as_str())) {
        v.push(issue(Error, Target::Cue(d.into()), format!("Two cues are called “{d}”"), "Rename one of them."));
    }
    let params = p.parameter_ids();
    for c in &p.cues {
        let t = || Target::Cue(c.id.clone());
        let name = c.display();
        if !id_ok(&c.id) {
            v.push(issue(Error, t(), format!("Cue id “{}” has unsupported characters", c.id), "Use lowercase letters, digits, _ and - (e.g. combat_loop)."));
        }
        if !(20.0..=400.0).contains(&c.bpm) {
            v.push(issue(Error, t(), format!("Cue “{name}” has a tempo of {} BPM", c.bpm), "Set a tempo between 20 and 400 BPM, or press Analyze to detect it from the stems."));
        }
        if !(1..=16).contains(&c.beats_per_bar) {
            v.push(issue(Error, t(), format!("Cue “{name}” has {} beats per bar", c.beats_per_bar), "Use 1–16 (4 for 4/4, 3 for 3/4)."));
        }
        if !(1..=512).contains(&c.bars) {
            v.push(issue(Error, t(), format!("Cue “{name}” is {} bars long", c.bars), "Use 1–512 bars (8 or 16 is typical for a loop)."));
        }
        if c.offset_s < 0.0 || c.offset_s > 10.0 {
            v.push(issue(Warning, t(), format!("The first downbeat of “{name}” is at {:.2} s", c.offset_s), "Use 0–10 s (0 when the stems start on the beat)."));
        }
        if c.layers.is_empty() {
            v.push(issue(Warning, t(), format!("Cue “{name}” has no layers"), "Add a layer (drums, bass, pads…) and generate or import its stem."));
        }
        for d in dupes(c.layers.iter().map(|l| l.id.as_str())) {
            v.push(issue(Error, Target::Layer(c.id.clone(), d.into()), format!("Two layers in “{name}” are called “{d}”"), "Rename one of them."));
        }
        for l in &c.layers {
            let lt = || Target::Layer(c.id.clone(), l.id.clone());
            if !id_ok(&l.id) {
                v.push(issue(Error, lt(), format!("Layer id “{}” has unsupported characters", l.id), "Use lowercase letters, digits, _ and -."));
            }
            if !(0.0..=1.0).contains(&l.min) || !(0.0..=1.0).contains(&l.max) || l.min > l.max {
                v.push(issue(Error, lt(), format!("Layer “{}” plays from {:.2} to {:.2}", l.id, l.min, l.max), "Both ends must be between 0 and 1, start ≤ end."));
            }
            if !(0.0..=1.0).contains(&l.fade) {
                v.push(issue(Warning, lt(), format!("Layer “{}” fades over {:.2}", l.id, l.fade), "Use a fade width of 0–1 (0.1 is a soft blend)."));
            }
            if !(-60.0..=12.0).contains(&l.volume_db) {
                v.push(issue(Warning, lt(), format!("Layer “{}” is set to {:+.1} dB", l.id, l.volume_db), "Keep layer volume between −60 and +12 dB."));
            }
            if !params.contains(&l.param) {
                v.push(issue(Error, lt(), format!("Layer “{}” follows “{}”, which is not a parameter", l.id, l.param), "Pick intensity or add that parameter."));
            }
            if l.file.is_empty() {
                v.push(issue(Warning, lt(), format!("Layer “{}” has no audio yet", l.id), "Generate it with AI or import a file."));
            } else {
                check_file(&mut v, lt(), &l.file, root);
            }
        }
        if !c.layers.is_empty() && c.layers.iter().all(|l| l.min > 0.0) {
            let low = c.layers.iter().map(|l| l.min).fold(f32::MAX, f32::min);
            v.push(issue(Info, t(), format!("“{name}” is silent below intensity {low:.2}"), "Let one layer (pads/ambience) start at 0 so the cue is never silent."));
        }
    }
    for d in dupes(p.states.iter().map(|s| s.id.as_str())) {
        v.push(issue(Error, Target::State(d.into()), format!("Two states are called “{d}”"), "Rename one of them."));
    }
    if !p.cues.is_empty() && p.states.is_empty() {
        v.push(issue(Warning, Target::Project, "No music states yet", "Add states such as explore and combat — the game switches between them with SetState."));
    }
    for s in &p.states {
        let t = || Target::State(s.id.clone());
        if !id_ok(&s.id) {
            v.push(issue(Error, t(), format!("State id “{}” has unsupported characters", s.id), "Use lowercase letters, digits, _ and -."));
        }
        if p.cue(&s.cue).is_none() {
            v.push(issue(Error, t(), format!("State “{}” plays cue “{}”, which doesn't exist", s.id, s.cue), "Pick one of the cues."));
        }
        if !(0.0..=1.0).contains(&s.min) || !(0.0..=1.0).contains(&s.max) || s.min > s.max {
            v.push(issue(Error, t(), format!("State “{}” allows intensity {:.2}–{:.2}", s.id, s.min, s.max), "Both ends must be between 0 and 1, start ≤ end."));
        }
        if let Some(i) = s.intensity {
            if i < s.min || i > s.max {
                v.push(issue(Warning, t(), format!("State “{}” starts at intensity {i:.2}, outside its range {:.2}–{:.2}", s.id, s.min, s.max), "Move the start value into the range."));
            }
        }
    }
    if !p.states.is_empty() {
        if p.default_state.is_empty() {
            v.push(issue(Warning, Target::Project, "No starting state", format!("Pick the state the music starts in (e.g. {}).", p.states[0].id)));
        } else if p.state(&p.default_state).is_none() {
            v.push(issue(Error, Target::Project, format!("The starting state “{}” doesn't exist", p.default_state), "Pick one of the states."));
        }
    }
    let state_ok = |id: &str| id == ANY || p.state(id).is_some();
    let mut pairs = BTreeSet::new();
    for (i, r) in p.transitions.iter().enumerate() {
        let t = || Target::Transition(i);
        if !state_ok(&r.from) {
            v.push(issue(Error, t(), format!("A transition starts from “{}”, which is not a state", r.from), "Pick a state or * (any)."));
        }
        if !state_ok(&r.to) {
            v.push(issue(Error, t(), format!("A transition goes to “{}”, which is not a state", r.to), "Pick a state or * (any)."));
        }
        if r.from == r.to && r.from != ANY {
            v.push(issue(Warning, t(), format!("Transition “{0} → {0}” never happens", r.from), "Pick a different target state."));
        }
        if !pairs.insert((r.from.clone(), r.to.clone())) {
            v.push(issue(Warning, t(), format!("There are two rules for {} → {}", r.from, r.to), "Only the first one is used — delete the other."));
        }
        if !(0.0..=30.0).contains(&r.crossfade_s) {
            v.push(issue(Warning, t(), format!("Crossfade of {:.1} s", r.crossfade_s), "Use 0–30 s (0.5–2 s is typical)."));
        }
        if r.sync == Sync::EndOfPhrase && !(1..=64).contains(&r.phrase_bars) {
            v.push(issue(Error, t(), format!("A phrase of {} bars", r.phrase_bars), "Use 1–64 bars (4 or 8 is typical)."));
        }
        if let Some(st) = &r.via_stinger {
            if p.stinger(st).is_none() {
                v.push(issue(Error, t(), format!("The transition plays stinger “{st}”, which doesn't exist"), "Pick one of the stingers or remove it."));
            }
        }
        if let Some(seg) = &r.via_segment {
            match p.cue(seg) {
                None => v.push(issue(Error, t(), format!("The transition plays segment “{seg}”, which is not a cue"), "Pick one of the cues or remove it.")),
                Some(c) if c.looped => v.push(issue(Info, t(), format!("Segment “{seg}” is a looping cue"), "Transition segments play once — set looped = false on that cue.")),
                _ => {}
            }
        }
    }
    // states nothing can reach
    if p.states.len() > 1 {
        let reachable: BTreeSet<&str> = p.transitions.iter().filter(|r| r.to != ANY).map(|r| r.to.as_str()).collect();
        let any_to_any = p.transitions.iter().any(|r| r.to == ANY);
        if !any_to_any {
            for s in &p.states {
                if s.id != p.default_state && !reachable.contains(s.id.as_str()) {
                    v.push(issue(Info, Target::State(s.id.clone()), format!("No transition rule leads to “{}”", s.id), "It still works with the default (next bar, 1 s crossfade) — add a rule to choose how it starts."));
                }
            }
        }
    }
    for d in dupes(p.stingers.iter().map(|s| s.id.as_str())) {
        v.push(issue(Error, Target::Stinger(d.into()), format!("Two stingers are called “{d}”"), "Rename one of them."));
    }
    for s in &p.stingers {
        let t = || Target::Stinger(s.id.clone());
        if !id_ok(&s.id) {
            v.push(issue(Error, t(), format!("Stinger id “{}” has unsupported characters", s.id), "Use lowercase letters, digits, _ and -."));
        }
        if s.file.is_empty() {
            v.push(issue(Warning, t(), format!("Stinger “{}” has no audio yet", s.id), "Generate it with AI or import a file."));
        } else {
            check_file(&mut v, t(), &s.file, root);
        }
    }
    for d in dupes(p.parameters.iter().map(|s| s.id.as_str())) {
        v.push(issue(Error, Target::Parameter(d.into()), format!("Two parameters are called “{d}”"), "Rename one of them."));
    }
    for q in &p.parameters {
        let t = || Target::Parameter(q.id.clone());
        if q.id == INTENSITY {
            v.push(issue(Error, t(), "“intensity” is built in", "Name the custom parameter something else (e.g. danger)."));
        } else if !id_ok(&q.id) {
            v.push(issue(Error, t(), format!("Parameter id “{}” has unsupported characters", q.id), "Use lowercase letters, digits, _ and -."));
        }
        if !(0.0..=1.0).contains(&q.default) {
            v.push(issue(Warning, t(), format!("Parameter “{}” starts at {:.2}", q.id, q.default), "Parameters run from 0 to 1."));
        }
    }
    v.sort_by_key(|i| i.level);
    v
}

fn check_file(v: &mut Vec<Issue>, t: Target, file: &str, root: Option<&Path>) {
    if !file.starts_with("Assets/") {
        v.push(issue(Level::Error, t, format!("{file} is outside Assets/"), "Unity can only use imported files: accept it in the Review queue (it moves into Assets/_Project/Audio/…), then press Relink."));
        return;
    }
    if !is_audio(file) {
        v.push(issue(Level::Error, t, format!("{file} is not an audio file"), "Use .wav, .ogg, .mp3, .flac or .aif."));
        return;
    }
    if !audio_binding(file) {
        v.push(issue(Level::Error, t, format!("Invalid audio path {file}"), "Select a project-relative file under Assets/."));
        return;
    }
    if let Some(root) = root {
        if audio_path(root, file, false).is_err() {
            v.push(issue(Level::Error, t, format!("{file} is missing or not a direct project file"), "Press Relink if it moved, or generate/import it again."));
        }
    }
}

pub fn errors(issues: &[Issue]) -> usize {
    issues.iter().filter(|i| i.level == Level::Error).count()
}

// ------------------------------------------------------------------ templates

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Template {
    /// explore → tension → combat (+ victory jingle, alert stinger).
    Action,
    /// one calm cue with a day/night state and a danger parameter.
    Ambient,
    Blank,
}

impl Template {
    pub const ALL: [Template; 3] = [Template::Action, Template::Ambient, Template::Blank];
    pub fn label(self) -> &'static str {
        match self {
            Template::Action => "Action game (explore → tension → combat)",
            Template::Ambient => "Calm / ambient (day & night, danger)",
            Template::Blank => "Empty project",
        }
    }
}

pub fn template(kind: Template, name: &str) -> MusicProject {
    let mut p = MusicProject::new(name);
    match kind {
        Template::Blank => {}
        Template::Action => {
            let mut explore = Cue::new("explore", 100.0, 16);
            explore.title = "Exploration".into();
            explore.mood = "adventurous, light, curious".into();
            explore.layers = vec![Layer::new("pads", "pads", 0.0, 1.0), Layer::new("melody", "melody", 0.25, 1.0), Layer::new("percussion", "percussion", 0.5, 1.0)];
            let mut combat = Cue::new("combat", 140.0, 8);
            combat.title = "Combat".into();
            combat.mood = "intense, driving, heroic".into();
            combat.layers = vec![Layer::new("bass", "bass", 0.0, 1.0), Layer::new("drums", "drums", 0.3, 1.0), Layer::new("lead", "lead", 0.6, 1.0)];
            let mut victory = Cue::new("victory", 140.0, 2);
            victory.title = "Victory".into();
            victory.mood = "triumphant fanfare, short".into();
            victory.looped = false;
            victory.layers = vec![Layer::new("full", "other", 0.0, 1.0)];
            p.cues = vec![explore, combat, victory];
            p.states = vec![
                MusicState { id: "explore".into(), cue: "explore".into(), intensity: Some(0.2), min: 0.0, max: 0.6 },
                MusicState { id: "tension".into(), cue: "explore".into(), intensity: Some(0.8), min: 0.6, max: 1.0 },
                MusicState { id: "combat".into(), cue: "combat".into(), intensity: Some(0.5), min: 0.0, max: 1.0 },
                MusicState { id: "victory".into(), cue: "victory".into(), intensity: None, min: 0.0, max: 1.0 },
            ];
            p.default_state = "explore".into();
            let mut to_combat = Transition::new(ANY, "combat", Sync::NextBar, 0.5);
            to_combat.via_stinger = Some("alert".into());
            p.transitions = vec![to_combat, Transition::new("combat", "explore", Sync::EndOfPhrase, 2.0), Transition::new(ANY, "victory", Sync::NextBeat, 0.25), Transition::new("explore", "tension", Sync::NextBar, 4.0)];
            p.stingers = vec![Stinger { id: "alert".into(), file: String::new(), sync: Sync::NextBeat, volume_db: -3.0, prompt: "short orchestral alert hit with a cymbal swell".into() }];
        }
        Template::Ambient => {
            let mut day = Cue::new("ambient", 72.0, 16);
            day.title = "Ambient".into();
            day.mood = "calm, warm, gentle".into();
            let mut dark = Layer::new("dark_drone", "pads", 0.0, 1.0);
            dark.param = "danger".into();
            dark.min = 0.4;
            day.layers = vec![Layer::new("pads", "pads", 0.0, 1.0), Layer::new("piano", "melody", 0.3, 1.0), dark];
            p.cues = vec![day];
            p.parameters = vec![Parameter { id: "danger".into(), default: 0.0, smoothing_s: 3.0 }];
            p.states = vec![
                MusicState { id: "day".into(), cue: "ambient".into(), intensity: Some(0.6), min: 0.0, max: 1.0 },
                MusicState { id: "night".into(), cue: "ambient".into(), intensity: Some(0.1), min: 0.0, max: 0.4 },
            ];
            p.default_state = "day".into();
            p.transitions = vec![Transition::new(ANY, ANY, Sync::NextBar, 4.0)];
        }
    }
    p
}

// ------------------------------------------------------------------ build

/// Arguments of the bridge's `music_build`: one MusicCue asset per cue + the MusicSet, as JSON
/// the runtime applies with `JsonUtility` (enums as numbers, clips by index into `clips`).
pub fn build_request(p: &MusicProject, force: bool) -> Value {
    let folder = p.audio_dir();
    let cues: Vec<Value> = p
        .cues
        .iter()
        .map(|c| {
            let clips: Vec<&str> = c.layers.iter().map(|l| l.file.as_str()).collect();
            json!({
                "id": c.id,
                "asset": format!("{folder}/{}_{}.asset", p.name, c.id),
                "clips": clips,
                "definition": {
                    "cueId": c.id,
                    "title": c.display(),
                    "bpm": c.bpm,
                    "beatsPerBar": c.beats_per_bar,
                    "bars": c.bars,
                    "musicalKey": c.key,
                    "offsetSeconds": c.offset_s,
                    "looped": c.looped,
                    "layers": c.layers.iter().enumerate().map(|(i, l)| json!({
                        "id": l.id, "role": l.role, "clipIndex": i, "volumeDb": l.volume_db,
                        "min": l.min, "max": l.max, "fade": l.fade, "curve": l.curve.index(), "parameter": l.param,
                    })).collect::<Vec<_>>(),
                }
            })
        })
        .collect();
    let stinger_clips: Vec<&str> = p.stingers.iter().map(|s| s.file.as_str()).collect();
    json!({
        "name": p.name,
        "folder": folder,
        "force": force,
        "cues": cues,
        "set": {
            "asset": format!("{folder}/{}.asset", p.name),
            "stingerClips": stinger_clips,
            "definition": {
                "setName": p.name,
                "defaultState": p.default_state,
                "intensitySmoothing": p.smoothing_s,
                "states": p.states.iter().map(|s| json!({
                    "id": s.id, "cue": s.cue, "hasIntensity": s.intensity.is_some(), "intensity": s.intensity.unwrap_or(0.0), "min": s.min, "max": s.max,
                })).collect::<Vec<_>>(),
                "transitions": p.transitions.iter().map(|t| json!({
                    "from": t.from, "to": t.to, "sync": t.sync.index(), "phraseBars": t.phrase_bars, "crossfade": t.crossfade_s,
                    "viaStinger": t.via_stinger.clone().unwrap_or_default(), "viaSegment": t.via_segment.clone().unwrap_or_default(),
                })).collect::<Vec<_>>(),
                "stingers": p.stingers.iter().enumerate().map(|(i, s)| json!({
                    "id": s.id, "clipIndex": i, "sync": s.sync.index(), "volumeDb": s.volume_db,
                })).collect::<Vec<_>>(),
                "parameters": p.parameters.iter().map(|q| json!({"id": q.id, "defaultValue": q.default, "smoothing": q.smoothing_s})).collect::<Vec<_>>(),
            }
        }
    })
}

/// Prompt for one generated stem: tempo, metre, key and exact length so the layers line up.
pub fn layer_prompt(c: &Cue, l: &Layer, extra: &str) -> String {
    let role = if l.role.is_empty() { l.id.as_str() } else { l.role.as_str() };
    let mut s = format!(
        "Instrumental {role} stem only, for a looping video-game music cue{}. {} BPM, {}/4 time{}, exactly {} bars ({:.1} seconds), seamless loop: no intro, no fade-out, steady tempo, starts on the downbeat. Only the {role} part — no other instruments.",
        if c.mood.is_empty() { String::new() } else { format!(" ({})", c.mood) },
        fmt_num(c.bpm),
        c.beats_per_bar,
        if c.key.is_empty() { String::new() } else { format!(", key of {}", c.key) },
        c.bars,
        c.length_s()
    );
    if !extra.trim().is_empty() {
        s.push(' ');
        s.push_str(extra.trim());
    }
    s
}

pub fn stinger_prompt(s: &Stinger, extra: &str) -> String {
    let base = if s.prompt.is_empty() { format!("short musical stinger “{}” for a video game, one hit, under 3 seconds", s.id) } else { s.prompt.clone() };
    if extra.trim().is_empty() {
        base
    } else {
        format!("{base}. {}", extra.trim())
    }
}

/// `120` / `92.5` without trailing zeros.
pub fn fmt_num(x: f32) -> String {
    let s = format!("{x:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toml_round_trip_keeps_everything() {
        for t in Template::ALL {
            let p = template(t, "Main");
            let text = to_toml(&p).unwrap();
            let back = from_toml(&text).unwrap();
            assert_eq!(back, p, "{text}");
        }
        let text = r#"
name = "Main"
default_state = "explore"
[[cue]]
id = "explore"
bpm = 120
bars = 8
[[cue.layer]]
id = "pads"
file = "Assets/_Project/Audio/Music/Main/explore_pads.wav"
[[state]]
id = "explore"
cue = "explore"
"#;
        let p = from_toml(text).unwrap();
        assert_eq!(p.cues[0].beats_per_bar, 4);
        assert_eq!(p.cues[0].layers[0].max, 1.0);
        assert_eq!(p.cues[0].layers[0].param, INTENSITY);
        assert_eq!(p.cues[0].layers[0].curve, Curve::Smooth);
        assert!(p.cues[0].looped);
        assert_eq!(p.smoothing_s, 1.5);
        assert!(from_toml("name = \"x\"\nbogus = 1").unwrap_err().to_string().contains("not valid TOML"));
    }

    #[test]
    fn save_load_list() {
        let t = tempfile::tempdir().unwrap();
        let p = template(Template::Action, "Main");
        save(t.path(), &p).unwrap();
        save(t.path(), &MusicProject::new("boss-fight")).unwrap();
        assert_eq!(list_projects(t.path()), vec!["Main", "boss-fight"]);
        assert_eq!(load(t.path(), "Main").unwrap(), p);
        assert!(save(t.path(), &MusicProject::new("../evil")).is_err());
        assert!(!t.path().join(MUSIC_DIR).join("Main.toml.tmp").exists());
    }

    #[test]
    fn validation_explains_problems() {
        let mut p = template(Template::Action, "Main");
        let issues = validate(&p, None);
        assert_eq!(errors(&issues), 0, "{issues:#?}");
        assert!(issues.iter().any(|i| i.message.contains("has no audio yet")));

        p.cues[0].bpm = 0.0;
        p.cues[1].layers[0].min = 0.9;
        p.cues[1].layers[0].max = 0.2;
        p.states[0].cue = "nope".into();
        p.default_state = "ghost".into();
        p.transitions[0].via_stinger = Some("missing".into());
        p.transitions.push(Transition::new("combat", "explore", Sync::NextBar, 1.0));
        p.cues[0].layers[0].file = "_Staging/i1/audio/pads.wav".into();
        p.cues[0].layers[1].param = "danger".into();
        p.parameters.push(Parameter { id: INTENSITY.into(), default: 0.0, smoothing_s: 1.0 });
        let issues = validate(&p, None);
        let msgs: Vec<&str> = issues.iter().map(|i| i.message.as_str()).collect();
        for want in ["tempo of 0 BPM", "plays from 0.90 to 0.20", "plays cue “nope”", "starting state “ghost”", "stinger “missing”", "two rules for combat → explore", "outside Assets/", "follows “danger”", "“intensity” is built in"] {
            assert!(msgs.iter().any(|m| m.contains(want)), "missing {want}: {msgs:#?}");
        }
        assert_eq!(issues[0].level, Level::Error, "errors first");
        assert!(issues.iter().all(|i| !i.hint.is_empty()));
    }

    #[test]
    fn missing_files_and_relink() {
        let t = tempfile::tempdir().unwrap();
        let mut p = template(Template::Ambient, "Calm");
        p.cues[0].layers[0].file = "Assets/_Project/Audio/Music/Calm/ambient_pads.wav".into();
        let issues = validate(&p, Some(t.path()));
        let layer = Target::Layer(p.cues[0].id.clone(), p.cues[0].layers[0].id.clone());
        assert!(issues.iter().any(|i| i.target == layer && i.level == Level::Error
            && i.message.ends_with("is missing or not a direct project file")));
        let moved = t.path().join("Assets/_Project/Audio/i7");
        std::fs::create_dir_all(&moved).unwrap();
        std::fs::write(moved.join("ambient_pads.wav"), b"RIFF").unwrap();
        let ch = relink(t.path(), &mut p);
        assert_eq!(ch, vec![("Assets/_Project/Audio/Music/Calm/ambient_pads.wav".to_owned(), "Assets/_Project/Audio/i7/ambient_pads.wav".to_owned())]);
        assert!(!validate(&p, Some(t.path())).iter().any(|i| i.target == layer && i.level == Level::Error));
    }

    #[test]
    fn relink_repairs_existing_staged_files_but_never_guesses_between_matches() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        for dir in ["_Staging", "Assets/A", "Assets/B"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        for path in ["_Staging/Pad.wav", "_Staging/Alert.wav", "Assets/A/Pad.wav",
                     "Assets/A/Alert.wav", "Assets/B/Alert.wav"] {
            std::fs::write(root.join(path), b"unchanged").unwrap();
        }
        let mut p = template(Template::Action, "Lab");
        p.cues[0].layers[0].file = "_Staging/Pad.wav".into();
        p.stingers[0].file = "_Staging/Alert.wav".into();
        assert_eq!(relink(root, &mut p), vec![("_Staging/Pad.wav".to_owned(), "Assets/A/Pad.wav".to_owned())]);
        assert_eq!(p.stingers[0].file, "_Staging/Alert.wav");
        std::fs::remove_file(root.join("Assets/A/Alert.wav")).unwrap();
        assert_eq!(relink(root, &mut p), vec![("_Staging/Alert.wav".to_owned(), "Assets/B/Alert.wav".to_owned())]);
        assert!(relink(root, &mut p).is_empty());
        assert_eq!(std::fs::read(root.join("_Staging/Pad.wav")).unwrap(), b"unchanged");
    }

    #[cfg(unix)]
    #[test]
    fn relink_never_uses_a_linked_assets_tree_or_a_linked_candidate() {
        use std::os::unix::fs::symlink;
        let d = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let assets = d.path().join("Assets");
        std::fs::write(other.path().join("Bass.wav"), b"outside").unwrap();
        let mut p = template(Template::Action, "Lab");
        p.cues[0].layers[0].file = "Assets/Linked/Bass.wav".into();
        symlink(other.path(), &assets).unwrap();
        assert!(relink(d.path(), &mut p).is_empty());
        std::fs::remove_file(&assets).unwrap();
        std::fs::create_dir(&assets).unwrap();
        symlink(other.path(), assets.join("Linked")).unwrap();
        symlink(other.path().join("Bass.wav"), assets.join("Bass.wav")).unwrap();
        assert!(relink(d.path(), &mut p).is_empty());
        std::fs::create_dir(assets.join("Direct")).unwrap();
        std::fs::write(assets.join("Direct/Bass.wav"), b"project").unwrap();
        assert_eq!(relink(d.path(), &mut p), vec![("Assets/Linked/Bass.wav".to_owned(), "Assets/Direct/Bass.wav".to_owned())]);
        assert_eq!(std::fs::read(other.path().join("Bass.wav")).unwrap(), b"outside");
    }

    #[test]
    fn rules_fall_back_from_exact_to_wildcards() {
        let p = template(Template::Action, "Main");
        assert_eq!(p.rule_for("explore", "combat").unwrap().via_stinger.as_deref(), Some("alert"));
        assert_eq!(p.rule_for("combat", "explore").unwrap().sync, Sync::EndOfPhrase);
        assert!(p.rule_for("victory", "explore").is_none());
        let a = template(Template::Ambient, "A");
        assert_eq!(a.rule_for("day", "night").unwrap().crossfade_s, 4.0);
    }

    #[test]
    fn ids_and_prompts() {
        assert_eq!(slug("Boss Fight!"), "boss_fight");
        assert_eq!(unique_id("Drums", &["drums", "drums_2"]), "drums_3");
        assert!(id_ok("combat_loop") && !id_ok("Combat"));
        let p = template(Template::Action, "Main");
        let pr = layer_prompt(&p.cues[1], &p.cues[1].layers[1], "use toms");
        assert!(pr.contains("140 BPM") && pr.contains("exactly 8 bars (13.7 seconds)") && pr.contains("drums") && pr.ends_with("use toms"), "{pr}");
        assert_eq!(fmt_num(92.5), "92.5");
        let r = build_request(&p, false);
        assert_eq!(r["cues"][1]["definition"]["layers"][1]["curve"], 1);
        assert_eq!(r["set"]["definition"]["transitions"][0]["sync"], 2);
        assert_eq!(r["set"]["asset"], "Assets/_Project/Audio/Music/Main/Main.asset");
        assert_eq!(r["cues"][2]["definition"]["looped"], false);
    }
}
