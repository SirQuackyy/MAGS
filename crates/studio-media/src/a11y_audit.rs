//! Project accessibility audit (`accessibility_audit` MCP tool + the Studio
//! "Accessibility" panel). Static checks read the Unity project on disk; live checks
//! take what the bridge returned (`ui_colors_dump`, a screenshot, a captured frame
//! sequence) as inputs, so the audit itself never talks to Unity.
//!
//! | category | source | rule |
//! |---|---|---|
//! | `contrast` | UXML/USS (cascade) + live uGUI/TMP/UI Toolkit dump + screenshot sampling | WCAG 2.2 1.4.3 AA (4.5:1, large 3:1); AAA noted |
//! | `font-size` | same | < 12 px error, < 18 px warning (1080p reference) |
//! | `input` | `*.inputactions` | every action bound for keyboard/mouse **and** gamepad |
//! | `rebinding` | C# under `Assets/` | a rebinding screen exists (`PerformInteractiveRebinding`) |
//! | `hold` | `*.inputactions` interactions | Hold / MultiTap / SlowTap actions listed (offer toggles) |
//! | `subtitles` | voice/dialogue clips vs localization keys | every voice clip has a subtitle entry |
//! | `flash` | captured frames | WCAG 2.3.1 three-flashes (general flash) |
//! | `color-vision` | screenshot | dominant colours that collapse under protan/deutan/tritan |

use crate::a11y::{self, ContrastVerdict, FlashReport};
use anyhow::{Context, Result};
use image::RgbaImage;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Severity {
    Error,
    Warning,
    Info,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub category: &'static str,
    pub severity: Severity,
    pub title: String,
    pub detail: String,
    pub fix: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AuditOptions {
    pub min_font_px_error: f32,
    pub min_font_px_warn: f32,
    /// Folder names (any path segment, case-insensitive) that hold voice / dialogue clips.
    pub voice_dirs: Vec<String>,
    /// Asset labels (in `.meta`) marking voice clips.
    pub voice_labels: Vec<String>,
}

impl Default for AuditOptions {
    fn default() -> Self {
        Self {
            min_font_px_error: 12.0,
            min_font_px_warn: 18.0,
            voice_dirs: ["voice", "voices", "vo", "dialogue", "dialog", "voiceover", "voice-over", "barks"].iter().map(|s| s.to_string()).collect(),
            voice_labels: ["voice", "vo", "dialogue", "dialog"].iter().map(|s| s.to_string()).collect(),
        }
    }
}

/// Live inputs gathered by the caller (all optional).
#[derive(Default)]
pub struct LiveInputs<'a> {
    /// `ui_colors_dump` bridge result.
    pub ui_dump: Option<&'a Value>,
    /// Screenshot of the same screen (Game view) for measured contrast + colour-vision checks.
    pub screenshot: Option<&'a RgbaImage>,
    /// Flash analysis of a captured frame sequence.
    pub flash: Option<FlashReport>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    pub errors: usize,
    pub warnings: usize,
    pub info: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditReport {
    pub findings: Vec<Finding>,
    pub counts: Counts,
    /// Checks that ran (with what they looked at).
    pub checks: BTreeMap<&'static str, String>,
    /// Checks that could not run, and why.
    pub skipped: BTreeMap<&'static str, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flash: Option<FlashReport>,
    pub color_vision: Vec<a11y::ConfusablePair>,
}

impl AuditReport {
    pub fn passed(&self) -> bool {
        self.counts.errors == 0
    }
}

fn skip_dir(name: &str) -> bool {
    matches!(name, "Library" | "Temp" | "Logs" | "obj" | "Build" | "Builds" | "UserSettings" | ".git" | ".gamedev-studio" | "node_modules")
}

fn files_with_ext(root: &Path, top: &[&str], exts: &[&str]) -> Vec<PathBuf> {
    let mut out = vec![];
    for t in top {
        let dir = root.join(t);
        if !dir.is_dir() {
            continue;
        }
        for e in walkdir::WalkDir::new(&dir).into_iter().filter_entry(|e| !(e.file_type().is_dir() && skip_dir(&e.file_name().to_string_lossy()))).flatten() {
            if e.file_type().is_file() {
                let lower = e.file_name().to_string_lossy().to_ascii_lowercase();
                if exts.iter().any(|x| lower.ends_with(x)) {
                    out.push(e.into_path());
                }
            }
        }
    }
    out.sort();
    out
}

// ---------------------------------------------------------------- UXML / USS

const TEXT_TAGS: &[&str] = &["Label", "Button", "Toggle", "TextField", "TextElement", "RadioButton", "Foldout", "DropdownField", "RepeatButton", "EnumField"];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextStyle {
    pub file: String,
    pub element: String,
    pub text: Option<String>,
    pub font_px: Option<f32>,
    pub bold: bool,
    pub fg: Option<String>,
    pub bg: Option<String>,
    /// Background is partly transparent all the way up (drawn over the game).
    pub bg_uncertain: bool,
    pub contrast: Option<ContrastVerdict>,
}

fn px(v: Option<&String>) -> Option<f32> {
    let v = v?.trim();
    v.strip_suffix("px").unwrap_or(v).trim().parse().ok()
}

/// Text elements of every `.uxml` under `Assets/` and `_Staging/` with their resolved styles.
pub fn uxml_text_styles(root: &Path) -> (Vec<TextStyle>, Vec<String>) {
    let mut out = vec![];
    let mut warnings = vec![];
    for f in files_with_ext(root, &["Assets", "_Staging"], &[".uxml"]) {
        let rel = crate::rel_path(root, &f);
        let doc = match crate::uxml::parse_document(&f) {
            Ok(d) => d,
            Err(e) => {
                warnings.push(format!("{rel}: {e:#}"));
                continue;
            }
        };
        let styles = crate::uxml::computed_styles(&doc);
        for (i, e) in doc.elements.iter().enumerate() {
            let is_text = TEXT_TAGS.contains(&e.tag.as_str()) || e.attrs.contains_key("text");
            if !is_text {
                continue;
            }
            let props = &styles[i];
            let fg = props.get("color").and_then(|c| a11y::parse_color(c));
            // nearest backgrounds, self first
            let mut chain = vec![];
            let mut cur = Some(i);
            while let Some(c) = cur {
                if let Some(bg) = styles[c].get("background-color").and_then(|v| a11y::parse_color(v)) {
                    if bg[3] > 0.01 {
                        chain.push(bg);
                        if bg[3] >= 0.999 {
                            break;
                        }
                    }
                }
                cur = doc.elements[c].parent;
            }
            let opaque = chain.last().is_some_and(|c| c[3] >= 0.999);
            let bg = if chain.is_empty() {
                None
            } else {
                // composite from the outermost (opaque, or over black when none is) inwards
                let mut base = if opaque { [chain.last().unwrap()[0], chain.last().unwrap()[1], chain.last().unwrap()[2]] } else { [0.0, 0.0, 0.0] };
                let start = if opaque { chain.len() - 1 } else { chain.len() };
                for c in chain[..start].iter().rev() {
                    base = a11y::composite(*c, base);
                }
                Some(base)
            };
            let font_px = px(props.get("font-size"));
            let bold = props.get("-unity-font-style").is_some_and(|s| s.contains("bold"));
            let contrast = match (fg, bg) {
                (Some(f), Some(b)) => {
                    let fg3 = a11y::composite(f, b);
                    Some(a11y::wcag(a11y::contrast_ratio(fg3, b), a11y::is_large_text(font_px.unwrap_or(12.0), bold)))
                }
                _ => None,
            };
            out.push(TextStyle {
                file: rel.clone(),
                element: doc.label(i),
                text: e.attrs.get("text").cloned(),
                font_px,
                bold,
                fg: fg.map(a11y::hex),
                bg: bg.map(|b| a11y::hex([b[0], b[1], b[2], 1.0])),
                bg_uncertain: bg.is_some() && !opaque,
                contrast,
            });
        }
    }
    (out, warnings)
}

fn font_finding(opts: &AuditOptions, font_px: f32, what: &str, loc: String) -> Option<Finding> {
    let sev = if font_px < opts.min_font_px_error {
        Severity::Error
    } else if font_px < opts.min_font_px_warn {
        Severity::Warning
    } else {
        return None;
    };
    Some(Finding {
        category: "font-size",
        severity: sev,
        title: format!("{what}: {font_px:.0} px text"),
        detail: format!("At the 1080p reference resolution text should be ≥ {:.0} px (≥ 28 px if the game is played on a TV / Steam Deck).", opts.min_font_px_warn),
        fix: "Raise font-size (use a USS variable such as --font-body so a text-size option can scale it) and offer a text-size setting.".into(),
        location: Some(loc),
    })
}

fn contrast_finding(v: &ContrastVerdict, what: &str, fg: &str, bg: &str, measured: bool, loc: String) -> Option<Finding> {
    if v.aa {
        return None;
    }
    Some(Finding {
        category: "contrast",
        severity: if v.ratio < 3.0 { Severity::Error } else { Severity::Warning },
        title: format!("{what}: contrast {:.2}:1 (needs {:.1}:1{})", v.ratio, v.required_aa, if v.large { ", large text" } else { "" }),
        detail: format!("{} text {fg} on {bg}{}.", if measured { "Measured" } else { "Declared" }, if measured { " (sampled from the screenshot)" } else { "" }),
        fix: "Darken/lighten the text or put it on a solid panel; add an outline/shadow for text drawn over gameplay. Aim for ≥ 4.5:1 (≥ 7:1 for AAA).".into(),
        location: Some(loc),
    })
}

// ---------------------------------------------------------------- input actions

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ActionBindings {
    pub asset: String,
    pub map: String,
    pub action: String,
    pub keyboard_mouse: bool,
    pub gamepad: bool,
    pub touch: bool,
    pub interactions: Vec<String>,
}

fn device_of(path: &str) -> Option<&str> {
    let p = path.trim();
    if let Some(rest) = p.strip_prefix('<') {
        return rest.split('>').next();
    }
    if p.starts_with("*/") {
        return Some("*");
    }
    None
}

fn classify(device: &str) -> (bool, bool, bool) {
    let d = device.to_ascii_lowercase();
    let kbm = matches!(d.as_str(), "keyboard" | "mouse" | "pointer" | "pen");
    let pad = d.contains("gamepad") || d.contains("xinput") || d.contains("dualshock") || d.contains("dualsense") || d.contains("switchpro") || d == "joystick";
    let touch = d.contains("touch");
    if d == "*" {
        return (true, true, false);
    }
    (kbm, pad, touch)
}

/// Parse every `.inputactions` asset (JSON) under `Assets/`.
pub fn input_bindings(root: &Path) -> (Vec<ActionBindings>, Vec<String>) {
    let mut out = vec![];
    let mut warnings = vec![];
    for f in files_with_ext(root, &["Assets"], &[".inputactions"]) {
        let rel = crate::rel_path(root, &f);
        let v: Value = match std::fs::read_to_string(&f).map_err(anyhow::Error::from).and_then(|s| Ok(serde_json::from_str(&s)?)) {
            Ok(v) => v,
            Err(e) => {
                warnings.push(format!("{rel}: {e:#}"));
                continue;
            }
        };
        for map in v["maps"].as_array().cloned().unwrap_or_default() {
            let map_name = map["name"].as_str().unwrap_or("?").to_string();
            let mut actions: BTreeMap<String, ActionBindings> = BTreeMap::new();
            for a in map["actions"].as_array().cloned().unwrap_or_default() {
                let name = a["name"].as_str().unwrap_or("?").to_string();
                let mut ab = ActionBindings { asset: rel.clone(), map: map_name.clone(), action: name.clone(), ..Default::default() };
                if let Some(i) = a["interactions"].as_str().filter(|s| !s.is_empty()) {
                    ab.interactions.push(i.to_string());
                }
                actions.insert(name, ab);
            }
            for b in map["bindings"].as_array().cloned().unwrap_or_default() {
                let action = b["action"].as_str().unwrap_or_default();
                let Some(ab) = actions.get_mut(action) else { continue };
                if let Some(i) = b["interactions"].as_str().filter(|s| !s.is_empty()) {
                    if !ab.interactions.iter().any(|x| x == i) {
                        ab.interactions.push(i.to_string());
                    }
                }
                if b["isComposite"].as_bool().unwrap_or(false) {
                    continue; // the parts carry the device paths
                }
                if let Some(d) = b["path"].as_str().and_then(device_of) {
                    let (k, p, t) = classify(d);
                    ab.keyboard_mouse |= k;
                    ab.gamepad |= p;
                    ab.touch |= t;
                }
            }
            out.extend(actions.into_values());
        }
    }
    (out, warnings)
}

/// Actions that are pointer-only by design in the default UI map.
fn pointer_only(map: &str, action: &str) -> bool {
    map.eq_ignore_ascii_case("ui")
        && matches!(action, "Point" | "Click" | "RightClick" | "MiddleClick" | "ScrollWheel" | "TrackedDevicePosition" | "TrackedDeviceOrientation")
}

// ---------------------------------------------------------------- subtitles

/// Keys of every localization table: CSV tables (first `Key` column) and Unity
/// Localization shared table data (`m_Key:` entries).
pub fn localization_keys(root: &Path) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    for f in files_with_ext(root, &["Assets"], &[".csv"]) {
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        let mut lines = text.lines();
        let Some(header) = lines.next() else { continue };
        let cols = split_csv_line(header);
        let Some(kc) = cols.iter().position(|c| c.trim().eq_ignore_ascii_case("key")) else { continue };
        for l in lines {
            if let Some(k) = split_csv_line(l).get(kc).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
                keys.insert(k);
            }
        }
    }
    for f in files_with_ext(root, &["Assets"], &[".asset"]) {
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        if !text.contains("m_TableCollectionName") && !text.contains("SharedTableData") {
            continue;
        }
        for l in text.lines() {
            if let Some(k) = l.trim().strip_prefix("m_Key:") {
                let k = k.trim().trim_matches('"').trim_matches('\'').to_string();
                if !k.is_empty() {
                    keys.insert(k);
                }
            }
        }
    }
    keys
}

fn split_csv_line(l: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = l.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out
}

fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect()
}

/// Voice/dialogue clips by folder convention or asset label.
pub fn voice_clips(root: &Path, opts: &AuditOptions) -> Vec<String> {
    let mut out = vec![];
    for f in files_with_ext(root, &["Assets"], &[".wav", ".ogg", ".mp3", ".aif", ".aiff", ".flac"]) {
        let rel = crate::rel_path(root, &f);
        let in_dir = rel.split('/').rev().skip(1).any(|seg| opts.voice_dirs.iter().any(|d| d.eq_ignore_ascii_case(seg)));
        let labelled = || {
            let meta = std::fs::read_to_string(format!("{}.meta", f.display())).unwrap_or_default();
            let mut in_labels = false;
            for l in meta.lines() {
                let t = l.trim();
                if t.starts_with("labels:") {
                    in_labels = true;
                    continue;
                }
                if in_labels {
                    match t.strip_prefix("- ") {
                        Some(lab) if opts.voice_labels.iter().any(|v| v.eq_ignore_ascii_case(lab.trim())) => return true,
                        Some(_) => {}
                        None => in_labels = false,
                    }
                }
            }
            false
        };
        if in_dir || labelled() {
            out.push(rel);
        }
    }
    out
}

/// True when some key names the clip: equal to the file stem, or ending with it after a
/// separator (`subtitle.<stem>`, `sub_<stem>`, `VO/<stem>`), compared case-insensitively
/// without punctuation.
pub fn has_subtitle(stem: &str, keys: &BTreeSet<String>) -> bool {
    let s = norm(stem);
    if s.is_empty() {
        return true;
    }
    let stem_l = stem.to_ascii_lowercase();
    keys.iter().any(|k| {
        let kl = k.to_ascii_lowercase();
        norm(k) == s || (kl.len() > stem_l.len() && kl.ends_with(&stem_l) && kl[..kl.len() - stem_l.len()].ends_with(['.', '_', '/', '-', ':']))
    })
}

fn has_rebinding_ui(root: &Path) -> Option<String> {
    for f in files_with_ext(root, &["Assets"], &[".cs"]) {
        if std::fs::read_to_string(&f).is_ok_and(|t| t.contains("PerformInteractiveRebinding")) {
            return Some(crate::rel_path(root, &f));
        }
    }
    None
}

// ---------------------------------------------------------------- live dump

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveText {
    pub source: String,
    pub path: String,
    pub text: String,
    pub font_px: Option<f32>,
    pub bold: bool,
    pub fg: Option<String>,
    pub bg: Option<String>,
    pub bg_source: Option<String>,
    pub declared: Option<ContrastVerdict>,
    pub measured: Option<ContrastVerdict>,
}

/// Evaluate a `ui_colors_dump` result, sampling `screenshot` where the element has a
/// screen rect (`screenRect:[x,y,w,h]`, top-left origin, in `screen:[w,h]` pixels).
pub fn live_texts(dump: &Value, screenshot: Option<&RgbaImage>) -> Vec<LiveText> {
    let mut out = vec![];
    let screen = dump["screen"].as_array().and_then(|a| Some((a.first()?.as_f64()? as f32, a.get(1)?.as_f64()? as f32)));
    for e in dump["elements"].as_array().cloned().unwrap_or_default() {
        let font_px = e["fontSize"].as_f64().map(|v| v as f32);
        let bold = e["bold"].as_bool().unwrap_or(false);
        let large = a11y::is_large_text(font_px.unwrap_or(14.0), bold);
        let fg = e["fg"].as_str().and_then(a11y::parse_color);
        let bg = e["bg"].as_str().and_then(a11y::parse_color);
        let declared = match (fg, bg) {
            (Some(f), Some(b)) => {
                let b3 = [b[0], b[1], b[2]];
                Some(a11y::wcag(a11y::contrast_ratio(a11y::composite(f, b3), b3), large))
            }
            _ => None,
        };
        let measured = (|| {
            let img = screenshot?;
            let r = e["screenRect"].as_array()?;
            let v: Vec<f32> = r.iter().filter_map(|x| x.as_f64().map(|f| f as f32)).collect();
            if v.len() != 4 {
                return None;
            }
            let (sx, sy) = match screen {
                Some((w, h)) if w > 0.0 && h > 0.0 => (img.width() as f32 / w, img.height() as f32 / h),
                _ => (1.0, 1.0),
            };
            let (x, y) = ((v[0] * sx).max(0.0) as u32, (v[1] * sy).max(0.0) as u32);
            let (w, h) = ((v[2] * sx).max(0.0) as u32, (v[3] * sy).max(0.0) as u32);
            a11y::measured_contrast(img, x, y, w, h).map(|ratio| a11y::wcag(ratio, large))
        })();
        out.push(LiveText {
            source: e["source"].as_str().unwrap_or("?").to_string(),
            path: e["path"].as_str().unwrap_or("?").to_string(),
            text: e["text"].as_str().unwrap_or_default().chars().take(60).collect(),
            font_px,
            bold,
            fg: fg.map(a11y::hex),
            bg: bg.map(a11y::hex),
            bg_source: e["bgSource"].as_str().map(str::to_string),
            declared,
            measured,
        });
    }
    out
}

// ---------------------------------------------------------------- audit

/// Run every check that has inputs. Static checks always run.
pub fn audit(root: &Path, opts: &AuditOptions, live: &LiveInputs) -> Result<AuditReport> {
    anyhow::ensure!(root.is_dir(), "{} is not a directory", root.display());
    let mut f: Vec<Finding> = vec![];
    let mut checks = BTreeMap::new();
    let mut skipped = BTreeMap::new();

    // UXML text
    let (texts, warns) = uxml_text_styles(root);
    checks.insert("uxml", format!("{} text element(s) in UI Toolkit documents", texts.len()));
    for w in warns {
        f.push(Finding { category: "uxml", severity: Severity::Info, title: "UXML could not be parsed".into(), detail: w, fix: "Fix the document or check it in the UI Builder.".into(), location: None });
    }
    let mut unset_font = 0;
    for t in &texts {
        let loc = format!("{} · {}", t.file, t.element);
        match t.font_px {
            Some(px) => f.extend(font_finding(opts, px, &t.element, loc.clone())),
            None => unset_font += 1,
        }
        if let (Some(v), Some(fg), Some(bg)) = (&t.contrast, &t.fg, &t.bg) {
            if let Some(mut x) = contrast_finding(v, &t.element, fg, bg, false, loc.clone()) {
                if t.bg_uncertain {
                    x.severity = Severity::Warning;
                    x.detail.push_str(" The panel is partly transparent, so the real contrast depends on what is behind it.");
                }
                f.push(x);
            }
        }
    }
    if unset_font > 0 {
        f.push(Finding {
            category: "font-size",
            severity: Severity::Info,
            title: format!("{unset_font} text element(s) use the theme's default font size"),
            detail: "The default UI Toolkit runtime theme uses small text (about 12 px).".into(),
            fix: "Set an explicit font-size in USS (e.g. :root { --font-body: 24px; } Label { font-size: var(--font-body); }).".into(),
            location: None,
        });
    }

    // live UI dump (uGUI / TMP / UI Toolkit at runtime)
    match live.ui_dump {
        Some(d) => {
            let lt = live_texts(d, live.screenshot);
            checks.insert("liveUi", format!("{} text element(s) from the running scene{}", lt.len(), if live.screenshot.is_some() { " (with screenshot sampling)" } else { "" }));
            for t in &lt {
                let loc = format!("{} · {}", t.source, t.path);
                if let Some(px) = t.font_px {
                    f.extend(font_finding(opts, px, &format!("\"{}\"", t.text), loc.clone()));
                }
                // measured beats declared (textured panels, gradients, outlines)
                let (v, measured) = match (&t.measured, &t.declared) {
                    (Some(m), _) => (Some(m), true),
                    (None, Some(d)) => (Some(d), false),
                    _ => (None, false),
                };
                if let Some(v) = v {
                    let fg = t.fg.clone().unwrap_or_else(|| "?".into());
                    let bg = t.bg.clone().unwrap_or_else(|| t.bg_source.clone().unwrap_or_else(|| "?".into()));
                    f.extend(contrast_finding(v, &format!("\"{}\"", t.text), &fg, &bg, measured, loc));
                }
            }
        }
        None => {
            skipped.insert("liveUi", "Unity bridge offline or not requested — uGUI/TextMeshPro colours were not checked".to_string());
        }
    }

    // input
    let (actions, iwarns) = input_bindings(root);
    for w in iwarns {
        f.push(Finding { category: "input", severity: Severity::Info, title: "Input actions asset could not be read".into(), detail: w, fix: "Re-save it from the Input Actions editor.".into(), location: None });
    }
    if actions.is_empty() {
        skipped.insert("input", "no .inputactions asset under Assets/".to_string());
    } else {
        checks.insert("input", format!("{} action(s) in {} asset(s)", actions.len(), actions.iter().map(|a| &a.asset).collect::<BTreeSet<_>>().len()));
        for a in &actions {
            let loc = format!("{} · {}/{}", a.asset, a.map, a.action);
            if !a.keyboard_mouse && !a.touch {
                f.push(Finding {
                    category: "input",
                    severity: Severity::Warning,
                    title: format!("{}/{} has no keyboard/mouse binding", a.map, a.action),
                    detail: "Players without a controller cannot perform this action.".into(),
                    fix: "Add a <Keyboard>/… or <Mouse>/… binding (Keyboard&Mouse control scheme).".into(),
                    location: Some(loc.clone()),
                });
            }
            if !a.gamepad && !pointer_only(&a.map, &a.action) {
                f.push(Finding {
                    category: "input",
                    severity: Severity::Warning,
                    title: format!("{}/{} has no gamepad binding", a.map, a.action),
                    detail: "Controller players (and Steam Deck / accessibility controllers) cannot perform this action.".into(),
                    fix: "Add a <Gamepad>/… binding (Gamepad control scheme).".into(),
                    location: Some(loc.clone()),
                });
            }
            let holds: Vec<&String> = a.interactions.iter().filter(|i| ["Hold", "MultiTap", "SlowTap"].iter().any(|h| i.contains(h))).collect();
            if !holds.is_empty() {
                f.push(Finding {
                    category: "hold",
                    severity: Severity::Info,
                    title: format!("{}/{} needs {}", a.map, a.action, holds.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")),
                    detail: "Holding or rapid tapping is hard for players with limited motor control.".into(),
                    fix: "Offer a toggle alternative (press once to start, again to stop) in the settings menu.".into(),
                    location: Some(loc),
                });
            }
        }
        match has_rebinding_ui(root) {
            Some(file) => {
                checks.insert("rebinding", format!("rebinding UI found in {file}"));
            }
            None => f.push(Finding {
                category: "rebinding",
                severity: Severity::Warning,
                title: "No control rebinding screen".into(),
                detail: "No script calls PerformInteractiveRebinding, so players cannot remap controls.".into(),
                fix: "Run input_rebind_ui_create (Unity Systems agent) to add a UI Toolkit rebinding screen that saves overrides with SaveBindingOverridesAsJson.".into(),
                location: None,
            }),
        }
    }

    // subtitles
    let clips = voice_clips(root, opts);
    if clips.is_empty() {
        skipped.insert("subtitles", "no voice/dialogue clips (folders named Voice/VO/Dialogue or the `voice` label)".to_string());
    } else {
        let keys = localization_keys(root);
        let missing: Vec<&String> = clips
            .iter()
            .filter(|c| !has_subtitle(Path::new(c.as_str()).file_stem().and_then(|s| s.to_str()).unwrap_or_default(), &keys))
            .collect();
        checks.insert("subtitles", format!("{} voice clip(s), {} localization key(s)", clips.len(), keys.len()));
        for c in missing {
            f.push(Finding {
                category: "subtitles",
                severity: Severity::Warning,
                title: format!("No subtitle for {}", Path::new(c.as_str()).file_name().and_then(|s| s.to_str()).unwrap_or(c)),
                detail: "No localization key matches this voice clip's name (e.g. key `subtitle.<clip>` or `<clip>`).".into(),
                fix: "Add the line to the subtitle string table (localization_string_extractor / Localization tables) and show it with speaker name while the clip plays.".into(),
                location: Some(c.clone()),
            });
        }
    }

    // flashes
    match &live.flash {
        Some(fl) => {
            checks.insert("flash", format!("{} frame(s) at {:.0} fps", fl.frames, fl.fps));
            if fl.fail {
                let c = &fl.cells[0];
                f.push(Finding {
                    category: "flash",
                    severity: Severity::Error,
                    title: format!("Flashing at {:.1} flashes/s (limit 3)", fl.max_flashes_per_sec),
                    detail: format!("{} screen region(s) flash more than 3 times per second over ≥ 25 % of a 10° field; worst at {:.1} s.", fl.cells.len(), c.at_sec),
                    fix: "Slow the effect below 3 Hz, reduce its luminance change or size, and add a 'reduce flashing' option plus a photosensitivity warning.".into(),
                    location: Some(format!("region row {} col {}", c.row, c.col)),
                });
            }
        }
        None => {
            skipped.insert("flash", "no frame sequence captured (needs Play Mode: capture_frames)".to_string());
        }
    }

    // colour vision
    let color_vision = match live.screenshot {
        Some(img) => {
            let pairs = a11y::confusable_pairs(img);
            checks.insert("colorVision", "dominant colours of the screenshot under protan/deutan/tritan".to_string());
            for p in pairs.iter().filter(|p| p.coverage >= 0.02) {
                f.push(Finding {
                    category: "color-vision",
                    severity: Severity::Warning,
                    title: format!("{} and {} look alike with {:?}", p.a, p.b, p.cvd),
                    detail: format!("ΔE {:.0} → {:.0}. If these colours carry meaning (teams, health/poison, rarity), add shapes, icons, patterns or labels.", p.delta_e_original, p.delta_e_simulated),
                    fix: "Never rely on colour alone; offer colour-blind palettes and check the CVD preview.".into(),
                    location: None,
                });
            }
            pairs
        }
        None => {
            skipped.insert("colorVision", "no screenshot".to_string());
            vec![]
        }
    };

    f.sort_by(|a, b| a.severity.cmp(&b.severity).then_with(|| a.category.cmp(b.category)));
    let counts = Counts {
        errors: f.iter().filter(|x| x.severity == Severity::Error).count(),
        warnings: f.iter().filter(|x| x.severity == Severity::Warning).count(),
        info: f.iter().filter(|x| x.severity == Severity::Info).count(),
    };
    Ok(AuditReport { findings: f, counts, checks, skipped, flash: live.flash.clone(), color_vision })
}

/// Load a captured frame sequence (sorted `*.png` in `dir`) for flash analysis.
pub fn load_frames(dir: &Path, max_frames: usize) -> Result<Vec<a11y::LumFrame>> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| format!("read {}", dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("png")))
        .collect();
    files.sort();
    files.truncate(max_frames);
    files.iter().map(|p| Ok(a11y::LumFrame::from_image(&image::open(p).with_context(|| format!("open {}", p.display()))?.to_rgba8()))).collect()
}

/// Today's date (UTC) as `YYYY-MM-DD` without a date crate (civil-from-days, H. Hinnant).
pub fn utc_today() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    civil_date((secs / 86_400) as i64)
}

fn civil_date(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// `Docs/ACCESSIBILITY.md` body.
pub fn to_markdown(r: &AuditReport, project: &str, date: &str) -> String {
    let mut s = format!(
        "# Accessibility report — {project}\n\n_Generated by GameDev Agent Studio on {date}. Automated checks catch a subset of issues; play the game with a controller only, with sound off, and with the colour-vision preview._\n\n**{} error(s), {} warning(s), {} note(s).**\n\n",
        r.counts.errors, r.counts.warnings, r.counts.info
    );
    s.push_str("## Checks\n\n| check | covered |\n|---|---|\n");
    for (k, v) in &r.checks {
        s.push_str(&format!("| {k} | {v} |\n"));
    }
    for (k, v) in &r.skipped {
        s.push_str(&format!("| {k} | _skipped: {v}_ |\n"));
    }
    s.push('\n');
    for sev in [Severity::Error, Severity::Warning, Severity::Info] {
        let items: Vec<&Finding> = r.findings.iter().filter(|f| f.severity == sev).collect();
        if items.is_empty() {
            continue;
        }
        s.push_str(&format!("## {} ({})\n\n", match sev { Severity::Error => "Errors", Severity::Warning => "Warnings", Severity::Info => "Notes" }, items.len()));
        for f in items {
            s.push_str(&format!("- **[{}] {}**", f.category, f.title.replace('|', "\\|")));
            if let Some(l) = &f.location {
                s.push_str(&format!(" — `{l}`"));
            }
            s.push_str(&format!("\n  {}\n  _Fix:_ {}\n", f.detail, f.fix));
        }
        s.push('\n');
    }
    if !r.color_vision.is_empty() {
        s.push_str("## Colour-vision collisions\n\n| deficiency | colours | ΔE normal → simulated | coverage |\n|---|---|---|---|\n");
        for p in &r.color_vision {
            s.push_str(&format!("| {:?} | {} / {} | {:.0} → {:.0} | {:.1} % |\n", p.cvd, p.a, p.b, p.delta_e_original, p.delta_e_simulated, p.coverage * 100.0));
        }
        s.push('\n');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn project() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let r = t.path();
        std::fs::create_dir_all(r.join("Assets/_Project/UI")).unwrap();
        std::fs::write(
            r.join("Assets/_Project/UI/Menu.uss"),
            ".panel { background-color: #202020; }\n.dim { color: #3a3a3a; font-size: 14px; }\n.ok { color: #ffffff; font-size: 28px; }\n.glass { background-color: rgba(0,0,0,0.4); }\n",
        )
        .unwrap();
        std::fs::write(
            r.join("Assets/_Project/UI/Menu.uxml"),
            r#"<ui:UXML xmlns:ui="UnityEngine.UIElements"><Style src="Menu.uss" /><ui:VisualElement class="panel"><ui:Label class="dim" text="Low contrast" /><ui:Label class="ok" text="Fine" /><ui:Label text="Default size" style="color: #ffffff;" /></ui:VisualElement><ui:VisualElement class="glass"><ui:Label class="ok" text="Over game" /></ui:VisualElement></ui:UXML>"#,
        )
        .unwrap();
        std::fs::create_dir_all(r.join("Assets/_Project/Input")).unwrap();
        std::fs::write(
            r.join("Assets/_Project/Input/Game.inputactions"),
            json!({"name":"Game","maps":[
                {"name":"Player","actions":[{"name":"Move","type":"Value"},{"name":"Jump","type":"Button"},{"name":"Charge","type":"Button","interactions":"Hold(duration=1)"}],
                 "bindings":[
                    {"path":"2DVector","isComposite":true,"action":"Move"},
                    {"path":"<Keyboard>/w","isPartOfComposite":true,"action":"Move"},
                    {"path":"<Gamepad>/leftStick","action":"Move"},
                    {"path":"<Keyboard>/space","action":"Jump"},
                    {"path":"<Gamepad>/buttonSouth","action":"Charge"},
                    {"path":"<Mouse>/leftButton","action":"Charge"}]},
                {"name":"UI","actions":[{"name":"Point"},{"name":"Submit"}],
                 "bindings":[{"path":"<Mouse>/position","action":"Point"},{"path":"*/{Submit}","action":"Submit"}]}
            ]})
            .to_string(),
        )
        .unwrap();
        std::fs::create_dir_all(r.join("Assets/_Project/Audio/Voice")).unwrap();
        for c in ["intro_01.wav", "intro_02.ogg"] {
            std::fs::write(r.join("Assets/_Project/Audio/Voice").join(c), b"RIFF").unwrap();
        }
        std::fs::create_dir_all(r.join("Assets/_Project/Localization")).unwrap();
        std::fs::write(r.join("Assets/_Project/Localization/Subtitles.csv"), "Key,English(en)\nsubtitle.intro_01,\"Hello, traveller\"\n").unwrap();
        t
    }

    #[test]
    fn static_audit_finds_the_planted_issues() {
        let t = project();
        let r = audit(t.path(), &AuditOptions::default(), &LiveInputs::default()).unwrap();
        let has = |cat: &str, needle: &str| r.findings.iter().any(|f| f.category == cat && (f.title.contains(needle) || f.location.as_deref().unwrap_or("").contains(needle)));
        assert!(has("contrast", "Label.dim"), "{:#?}", r.findings);
        assert!(!has("contrast", "Label.ok(2)"), "white on #202020 passes");
        assert!(has("font-size", "14 px"));
        assert!(r.findings.iter().any(|f| f.category == "font-size" && f.title.contains("default font size")));
        assert!(has("input", "Jump has no gamepad"));
        assert!(!has("input", "Point has no gamepad"), "UI Point is pointer-only by design");
        assert!(!has("input", "Submit"), "*/{{Submit}} counts for every device");
        assert!(has("hold", "Charge"));
        assert!(has("rebinding", "No control rebinding"));
        assert!(has("subtitles", "intro_02"));
        assert!(!has("subtitles", "intro_01"));
        assert!(r.skipped.contains_key("flash") && r.skipped.contains_key("liveUi"));
        let md = to_markdown(&r, "Test", "2026-12-11");
        assert!(md.contains("# Accessibility report — Test") && md.contains("## Warnings"));
        // the translucent panel over the game is flagged as uncertain, not as a hard error
        let glass = uxml_text_styles(t.path()).0.into_iter().find(|s| s.text.as_deref() == Some("Over game")).unwrap();
        assert!(glass.bg_uncertain);
    }

    #[test]
    fn rebinding_screen_clears_the_warning() {
        let t = project();
        std::fs::write(t.path().join("Assets/_Project/Rebind.cs"), "class R { void A(UnityEngine.InputSystem.InputAction a) { a.PerformInteractiveRebinding(0); } }").unwrap();
        let r = audit(t.path(), &AuditOptions::default(), &LiveInputs::default()).unwrap();
        assert!(!r.findings.iter().any(|f| f.category == "rebinding"));
        assert!(r.checks["rebinding"].contains("Rebind.cs"));
    }

    #[test]
    fn subtitle_key_matching() {
        let keys: BTreeSet<String> = ["subtitle.Intro_01", "VO/boss-taunt", "greeting", "xintro_03"].iter().map(|s| s.to_string()).collect();
        assert!(has_subtitle("intro_01", &keys));
        assert!(has_subtitle("boss-taunt", &keys));
        assert!(has_subtitle("Greeting", &keys));
        assert!(!has_subtitle("intro_03", &keys), "suffix must follow a separator");
        assert!(!has_subtitle("farewell", &keys));
    }

    #[test]
    fn live_dump_uses_screenshot_measurements() {
        let mut shot = RgbaImage::from_pixel(200, 100, image::Rgba([40, 40, 40, 255]));
        for x in 20..80 {
            for y in 20..30 {
                shot.put_pixel(x, y, image::Rgba([60, 60, 60, 255]));
            }
        }
        let dump = json!({"screen":[100, 50], "elements":[
            {"source":"tmp","path":"Canvas/HUD/Score","text":"Score","fg":"#3C3C3C","bg":"#FFFFFF","bgSource":"image","fontSize":20,"bold":false,"screenRect":[0,0,50,25]},
            {"source":"ugui","path":"Canvas/Title","text":"Title","fg":"#FFFFFF","bg":null,"fontSize":10,"screenRect":null}
        ]});
        let lt = live_texts(&dump, Some(&shot));
        assert!(lt[0].declared.unwrap().aa, "declared #3C3C3C on white passes…");
        assert!(!lt[0].measured.unwrap().aa, "…but the rendered pixels do not");
        assert!(lt[1].measured.is_none() && lt[1].declared.is_none());
        let r = audit(tempfile::tempdir().unwrap().path(), &AuditOptions::default(), &LiveInputs { ui_dump: Some(&dump), screenshot: Some(&shot), flash: None }).unwrap();
        assert!(r.findings.iter().any(|f| f.category == "contrast" && f.detail.starts_with("Measured")));
        assert!(r.findings.iter().any(|f| f.category == "font-size" && f.severity == Severity::Error && f.title.contains("Title")));
    }

    #[test]
    fn civil_dates() {
        assert_eq!(civil_date(0), "1970-01-01");
        assert_eq!(civil_date(20_433), "2025-12-11");
        assert_eq!(civil_date(11_016), "2000-02-29");
        assert_eq!(utc_today().len(), 10);
    }

    #[test]
    fn csv_split() {
        assert_eq!(split_csv_line(r#"a,"b,c","d""e""#), vec!["a", "b,c", "d\"e"]);
    }
}
