//! Wireframe → UI Toolkit: per screen a UXML (absolute, percentage-positioned elements on the
//! 32 × 18 grid — scales with any resolution) + USS (colours/fonts from the project's USS
//! custom properties or the style bible palette, focus/hover states, transitions), a C# controller
//! written once (yours to edit), the runtime `flow.json` and a `UIFlowConfig.asset` that the
//! `ui-flow` starter kit's `UIFlowRouter` loads (push/pop screens, back/escape, d-pad focus).

use super::{nav, Action, Back, Element, ElementKind, Flow, Screen, ScreenKind, Trigger, GRID_H, GRID_W};
use crate::unity_meta::deterministic_guid;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::{Path, PathBuf};

pub const KIT_ID: &str = "ui-flow";
pub const UI_DIR: &str = "Assets/_Project/UI/Flow";
pub const SCREENS_DIR: &str = "Assets/_Project/UI/Flow/Screens";
pub const SCRIPTS_DIR: &str = "Assets/_Project/Scripts/UI/Flow";
pub const FLOW_JSON: &str = "Assets/_Project/UI/Flow/flow.json";
pub const CONFIG_ASSET: &str = "Assets/_Project/UI/Flow/UIFlowConfig.asset";
/// Main object of an imported `.uxml` (VisualTreeAsset).
const UXML_FILE_ID: &str = "9197481963319205126";
/// Main object of a TextAsset (`.json`).
const TEXT_FILE_ID: &str = "4900000";

/// Colours and sizes the generated USS uses. Each value is a USS expression: the project's own
/// variable with a fallback (`var(--brand-primary, #82AAFF)`) or a plain colour.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StyleTokens {
    pub bg: String,
    pub panel: String,
    pub text: String,
    pub muted: String,
    pub accent: String,
    pub border: String,
    /// Where the values came from (`project USS`, `style bible`, `defaults`).
    pub source: String,
}

impl Default for StyleTokens {
    fn default() -> Self {
        Self {
            bg: "#14161B".into(),
            panel: "#21252F".into(),
            text: "#E6E8EE".into(),
            muted: "#8A91A1".into(),
            accent: "#82AAFF".into(),
            border: "#3A4050".into(),
            source: "defaults".into(),
        }
    }
}

/// `--name: value;` custom properties in a USS text.
pub fn uss_variables(text: &str) -> Vec<(String, String)> {
    let re = regex::Regex::new(r"(--[A-Za-z0-9_-]+)\s*:\s*([^;}{]+);").unwrap();
    re.captures_iter(text).map(|c| (c[1].to_string(), c[2].trim().to_string())).collect()
}

fn hex_colors(text: &str) -> Vec<[u8; 3]> {
    let re = regex::Regex::new(r"#([0-9A-Fa-f]{6})\b").unwrap();
    let mut out: Vec<[u8; 3]> = vec![];
    for c in re.captures_iter(text) {
        if let Ok(v) = u32::from_str_radix(&c[1], 16) {
            let rgb = [(v >> 16) as u8, (v >> 8) as u8, v as u8];
            if !out.contains(&rgb) {
                out.push(rgb);
            }
        }
    }
    out
}

fn hex(c: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

fn lum(c: [u8; 3]) -> f32 {
    0.2126 * c[0] as f32 + 0.7152 * c[1] as f32 + 0.0722 * c[2] as f32
}

fn sat(c: [u8; 3]) -> f32 {
    let (mx, mn) = (c.iter().max().copied().unwrap_or(0) as f32, c.iter().min().copied().unwrap_or(0) as f32);
    if mx <= 0.0 {
        0.0
    } else {
        (mx - mn) / mx
    }
}

/// Tokens from USS custom properties (by name: accent/primary/brand, background/bg, panel/card/
/// surface, text/foreground) and, for anything not found, the style bible's palette (darkest →
/// background, lightest → text, most saturated → accent).
pub fn tokens_from(uss_texts: &[String], style_bible: Option<&str>) -> StyleTokens {
    let mut t = StyleTokens::default();
    let vars: Vec<(String, String)> = uss_texts.iter().flat_map(|u| uss_variables(u)).filter(|(n, _)| !n.starts_with("--flow-")).collect();
    let mut found = vec![];
    let mut pick = |slot: &mut String, keys: &[&str], name: &str| {
        if let Some((n, _)) = vars.iter().find(|(n, v)| keys.iter().any(|k| n.to_ascii_lowercase().contains(k)) && looks_like_color(v)) {
            *slot = format!("var({n}, {})", slot);
            found.push(name.to_string());
        }
    };
    // palette fallbacks first so the var() fallback values are the bible's colours
    if let Some(md) = style_bible {
        let mut pal = hex_colors(md);
        if pal.len() >= 2 {
            pal.sort_by(|a, b| lum(*a).total_cmp(&lum(*b)));
            t.bg = hex(pal[0]);
            t.text = hex(*pal.last().unwrap());
            if pal.len() >= 3 {
                t.panel = hex(pal[1]);
            }
            if let Some(acc) = pal.iter().copied().filter(|c| sat(*c) > 0.3).max_by(|a, b| sat(*a).total_cmp(&sat(*b))) {
                t.accent = hex(acc);
            }
            t.source = "style bible".into();
        }
    }
    pick(&mut t.accent, &["accent", "primary", "brand", "highlight"], "accent");
    pick(&mut t.bg, &["background", "-bg", "bg-"], "background");
    pick(&mut t.panel, &["panel", "card", "surface"], "panel");
    pick(&mut t.text, &["text", "foreground", "-fg"], "text");
    pick(&mut t.border, &["border", "outline"], "border");
    if !found.is_empty() {
        t.source = format!("project USS ({})", found.join(", "));
    }
    t
}

fn looks_like_color(v: &str) -> bool {
    let v = v.trim().to_ascii_lowercase();
    v.starts_with('#') || v.starts_with("rgb") || v.starts_with("var(")
}

/// Read the project's USS files (outside the generated folder) and the style bible.
pub fn project_tokens(root: &Path) -> StyleTokens {
    let mut uss = vec![];
    let assets = root.join("Assets");
    if assets.is_dir() {
        for e in walkdir::WalkDir::new(&assets).max_depth(12).into_iter().flatten() {
            let p = e.path();
            if uss.len() >= 200 || !p.extension().is_some_and(|x| x.eq_ignore_ascii_case("uss")) {
                continue;
            }
            let rel = p.strip_prefix(root).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
            if rel.starts_with(UI_DIR) {
                continue;
            }
            if e.metadata().map(|m| m.len() <= 256 * 1024).unwrap_or(false) {
                if let Ok(t) = std::fs::read_to_string(p) {
                    uss.push(t);
                }
            }
        }
    }
    let bible = std::fs::read_to_string(root.join(".gamedev-agent/style-bible/STYLE_BIBLE.md")).ok();
    tokens_from(&uss, bible.as_deref())
}

/// `main_menu` → `MainMenu`.
pub fn pascal(id: &str) -> String {
    let mut out = String::new();
    for part in id.split(['_', '-', ' ']).filter(|p| !p.is_empty()) {
        let mut cs = part.chars();
        if let Some(f) = cs.next() {
            out.extend(f.to_uppercase());
            out.extend(cs);
        }
    }
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        format!("Screen{out}")
    } else {
        out
    }
}

pub fn uxml_rel(screen: &Screen) -> String {
    format!("{SCREENS_DIR}/{}.uxml", pascal(&screen.id))
}

pub fn uss_rel(screen: &Screen) -> String {
    format!("{SCREENS_DIR}/{}.uss", pascal(&screen.id))
}

pub fn controller_rel(screen: &Screen) -> String {
    format!("{SCRIPTS_DIR}/{}Screen.cs", pascal(&screen.id))
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

fn pct(v: u16, of: u16) -> String {
    let p = v as f64 * 100.0 / of as f64;
    let s = format!("{p:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    format!("{s}%")
}

fn element_tag(e: &Element) -> String {
    let name = xml(&e.id);
    let text = xml(&e.text);
    let class = format!("flow-el flow-{}", e.kind.as_str());
    match e.kind {
        ElementKind::Title | ElementKind::Label | ElementKind::Text => format!("<ui:Label name=\"{name}\" text=\"{text}\" class=\"{class}\" />"),
        ElementKind::Button => format!("<ui:Button name=\"{name}\" text=\"{text}\" class=\"{class}\" />"),
        ElementKind::Toggle => format!("<ui:Toggle name=\"{name}\" label=\"{text}\" class=\"{class}\" />"),
        ElementKind::Slider => format!("<ui:Slider name=\"{name}\" label=\"{text}\" low-value=\"0\" high-value=\"1\" value=\"1\" class=\"{class}\" />"),
        ElementKind::Dropdown => format!("<ui:DropdownField name=\"{name}\" label=\"{text}\" class=\"{class}\" />"),
        ElementKind::List => format!("<ui:ListView name=\"{name}\" class=\"{class}\" />"),
        ElementKind::Input => format!("<ui:TextField name=\"{name}\" label=\"{text}\" class=\"{class}\" />"),
        ElementKind::Image | ElementKind::Panel => format!("<ui:VisualElement name=\"{name}\" class=\"{class}\" />"),
    }
}

/// Index of the smallest panel that contains element `i` (panels nest; equal rects resolve by
/// document order so there are no cycles).
pub fn parent_panel(s: &Screen, i: usize) -> Option<usize> {
    let e = &s.elements[i];
    s.elements
        .iter()
        .enumerate()
        .filter(|(j, p)| *j != i && p.kind == ElementKind::Panel && p.contains(e) && (p.rect != e.rect || *j < i))
        .min_by_key(|(j, p)| (p.rect[2] as u32 * p.rect[3] as u32, usize::MAX - *j))
        .map(|(j, _)| j)
}

/// Children of `parent` (None = the screen root) in draw order: panels first (behind), then the
/// rest in document order.
fn children(s: &Screen, parent: Option<usize>) -> Vec<usize> {
    let mine: Vec<usize> = (0..s.elements.len()).filter(|&i| parent_panel(s, i) == parent).collect();
    let mut v: Vec<usize> = mine.iter().copied().filter(|&i| s.elements[i].kind == ElementKind::Panel).collect();
    v.extend(mine.iter().copied().filter(|&i| s.elements[i].kind != ElementKind::Panel));
    v
}

fn render_children(s: &Screen, parent: Option<usize>, depth: usize, out: &mut String) {
    let pad = "    ".repeat(depth);
    for i in children(s, parent) {
        let e = &s.elements[i];
        let kids = children(s, Some(i));
        if e.kind == ElementKind::Panel && !kids.is_empty() {
            let tag = element_tag(e);
            out.push_str(&format!("{pad}{}>\n", tag.trim_end_matches(" />")));
            render_children(s, Some(i), depth + 1, out);
            out.push_str(&format!("{pad}</ui:VisualElement>\n"));
        } else {
            out.push_str(&format!("{pad}{}\n", element_tag(e)));
        }
    }
}

pub fn render_uxml(s: &Screen) -> String {
    let stem = pascal(&s.id);
    let mut out = String::new();
    out += "<ui:UXML xmlns:ui=\"UnityEngine.UIElements\" editor-extension-mode=\"False\">\n";
    out += &format!("    <!-- Generated by MAGS from Design/ui/flow.toml (screen \"{}\"). Rebuilt on every UI flow build. -->\n", xml(&s.id));
    out += &format!("    <Style src=\"{stem}.uss\" />\n");
    out += &format!(
        "    <ui:VisualElement name=\"flow-{}\" class=\"flow-screen flow-{} flow-t-{}\">\n",
        xml(&s.id),
        s.kind.as_str(),
        s.transition.as_str()
    );
    if s.kind == ScreenKind::Modal {
        // `overlay` keeps the resolution-matrix check from counting the backdrop as an overlap
        out += "        <ui:VisualElement name=\"flow-backdrop\" class=\"flow-backdrop overlay\" />\n";
    }
    render_children(s, None, 2, &mut out);
    out += "    </ui:VisualElement>\n</ui:UXML>\n";
    out
}

/// Write a bounded pair of generated layout sources to a caller-owned temporary directory.
pub fn write_preview_source(root: &Path, draft: &Screen, scratch: &Path) -> Result<PathBuf> {
    anyhow::ensure!(super::valid_id(&draft.id), "The screen needs a valid ID.");
    anyhow::ensure!(
        draft.elements.len() <= 256,
        "Layout estimates support up to 256 elements per screen."
    );
    let uxml = render_uxml(draft);
    let uss = render_uss(draft, &project_tokens(root));
    anyhow::ensure!(uxml.len() + uss.len() <= 1024 * 1024, "The generated layout exceeds 1 MiB.");
    let stem = pascal(&draft.id);
    let source = scratch.join(format!("{stem}.uxml"));
    std::fs::write(&source, uxml)?;
    std::fs::write(scratch.join(format!("{stem}.uss")), uss)?;
    Ok(source)
}

pub fn render_uss(s: &Screen, t: &StyleTokens) -> String {
    let mut out = format!(
        "/* Generated by MAGS from Design/ui/flow.toml (screen \"{id}\"); rebuilt on every UI flow build.\n   Colours: {src}. Put hand-written rules in your own .uss on the PanelSettings theme. */\n",
        id = s.id,
        src = t.source
    );
    out += &format!(
        ":root {{\n    --flow-bg: {bg};\n    --flow-panel: {panel};\n    --flow-text: {text};\n    --flow-muted: {muted};\n    --flow-accent: {accent};\n    --flow-border: {border};\n}}\n",
        bg = t.bg,
        panel = t.panel,
        text = t.text,
        muted = t.muted,
        accent = t.accent,
        border = t.border
    );
    out += r#".flow-screen {
    position: absolute;
    left: 0;
    top: 0;
    right: 0;
    bottom: 0;
    opacity: 1;
    translate: 0 0;
    scale: 1 1;
    transition-property: opacity, translate, scale;
    transition-duration: 0.18s;
    transition-timing-function: ease-out;
}
.flow-full {
    background-color: var(--flow-bg);
}
.flow-hud,
.flow-overlay {
    background-color: rgba(0, 0, 0, 0);
}
.flow-t-none {
    transition-duration: 0s;
}
.flow-enter.flow-t-fade,
.flow-enter.flow-t-slide_left,
.flow-enter.flow-t-slide_up,
.flow-enter.flow-t-scale {
    opacity: 0;
}
.flow-enter.flow-t-slide_left {
    translate: 8% 0;
}
.flow-enter.flow-t-slide_up {
    translate: 0 8%;
}
.flow-enter.flow-t-scale {
    scale: 0.94 0.94;
}
.flow-backdrop {
    position: absolute;
    left: 0;
    top: 0;
    right: 0;
    bottom: 0;
    background-color: rgba(0, 0, 0, 0.55);
}
.flow-el {
    position: absolute;
    margin: 0;
    color: var(--flow-text);
}
.flow-title {
    font-size: 48px;
    -unity-font-style: bold;
    -unity-text-align: middle-center;
}
.flow-label {
    font-size: 22px;
    -unity-text-align: middle-left;
}
.flow-text {
    font-size: 20px;
    color: var(--flow-muted);
    white-space: normal;
    -unity-text-align: upper-left;
}
.flow-button {
    font-size: 26px;
    -unity-font-style: bold;
    background-color: var(--flow-panel);
    border-width: 2px;
    border-color: var(--flow-border);
    border-radius: 10px;
    padding: 0 12px;
}
.flow-button:hover {
    border-color: var(--flow-accent);
}
.flow-button:focus {
    border-color: var(--flow-accent);
    border-width: 3px;
}
.flow-button:active {
    background-color: var(--flow-accent);
    color: var(--flow-bg);
}
.flow-toggle,
.flow-slider,
.flow-dropdown,
.flow-input {
    font-size: 22px;
}
.flow-toggle:focus,
.flow-slider:focus,
.flow-dropdown:focus,
.flow-input:focus {
    border-color: var(--flow-accent);
    border-width: 2px;
    border-radius: 6px;
}
.flow-panel {
    background-color: var(--flow-panel);
    border-width: 2px;
    border-color: var(--flow-border);
    border-radius: 14px;
}
.flow-list {
    background-color: var(--flow-panel);
    border-radius: 8px;
}
.flow-image {
    background-color: var(--flow-border);
    border-radius: 6px;
    -unity-background-scale-mode: scale-to-fit;
}
"#;
    for (i, e) in s.elements.iter().enumerate() {
        // positions are relative to the containing panel (or the screen)
        let [px, py, pw, ph] = parent_panel(s, i).map(|p| s.elements[p].rect).unwrap_or([0, 0, GRID_W, GRID_H]);
        let [x, y, w, h] = e.rect;
        out += &format!(
            "#{} {{\n    left: {};\n    top: {};\n    width: {};\n    height: {};\n}}\n",
            e.id,
            pct(x.saturating_sub(px), pw.max(1)),
            pct(y.saturating_sub(py), ph.max(1)),
            pct(w, pw.max(1)),
            pct(h, ph.max(1))
        );
    }
    out
}

/// The controller (written once, never overwritten): typed fields for value elements with
/// commented binding stubs; buttons are wired by the router from `flow.json`.
pub fn render_controller(s: &Screen) -> String {
    let class = format!("{}Screen", pascal(&s.id));
    let mut body = String::new();
    for e in &s.elements {
        let ty = match e.kind {
            ElementKind::Toggle => "Toggle",
            ElementKind::Slider => "Slider",
            ElementKind::Dropdown => "DropdownField",
            ElementKind::List => "ListView",
            ElementKind::Input => "TextField",
            _ => continue,
        };
        let var = local_name(&e.id);
        let bind = e.bind.as_deref().map(|b| format!(" // bind: {b}")).unwrap_or_default();
        body += &format!("            {ty} {var} = root.Q<{ty}>(\"{}\");{bind}\n", e.id);
        body += &format!("            if ({var} != null)\n            {{\n");
        body += &match e.kind {
            ElementKind::Toggle | ElementKind::Slider | ElementKind::Input | ElementKind::Dropdown => format!(
                "                // {var}.SetValueWithoutNotify(/* current value */);\n                // {var}.RegisterValueChangedCallback(evt => {{ /* apply evt.newValue */ }});\n"
            ),
            _ => format!("                // {var}.itemsSource = /* your list */;\n                // {var}.makeItem = () => new Label();\n                // {var}.bindItem = (ve, i) => ((Label)ve).text = /* item i */;\n"),
        };
        body += "            }\n";
    }
    if body.is_empty() {
        body = "            // Buttons on this screen are wired by UIFlowRouter (see Design/ui/flow.toml).\n".into();
    }
    format!(
        "// Generated once by MAGS for screen \"{id}\" (Design/ui/flow.toml).\n\
         // This file is yours: the studio never overwrites it. Buttons are wired by UIFlowRouter from\n\
         // flow.json; `root` is a fresh instance every time the screen is shown.\n\
         using Game.Starter.UIFlow;\n\
         using UnityEngine.UIElements;\n\
         \n\
         namespace Game.UI.Flow\n\
         {{\n\
         \x20   [UnityEngine.Scripting.Preserve]\n\
         \x20   public sealed class {class} : UIFlowScreen\n\
         \x20   {{\n\
         \x20       public override string ScreenId => \"{id}\";\n\
         \n\
         \x20       protected override void OnShow(VisualElement root)\n\
         \x20       {{\n\
         {body}\
         \x20       }}\n\
         \n\
         \x20       protected override void OnHide()\n\
         \x20       {{\n\
         \x20       }}\n\
         \x20   }}\n\
         }}\n",
        id = s.id,
    )
}

fn local_name(id: &str) -> String {
    let p = pascal(id);
    let mut cs = p.chars();
    let first = cs.next().map(|c| c.to_ascii_lowercase()).unwrap_or('e');
    let name = format!("{first}{}", cs.as_str());
    // C# keywords an id could collide with, plus the method parameter `root`
    const KEYWORDS: &[&str] = &[
        "abstract", "as", "base", "bool", "break", "case", "catch", "char", "checked", "class", "const", "continue", "decimal", "default", "delegate", "do",
        "double", "else", "enum", "event", "explicit", "extern", "false", "finally", "fixed", "float", "for", "foreach", "goto", "if", "implicit", "in", "int",
        "interface", "internal", "is", "lock", "long", "namespace", "new", "null", "object", "operator", "out", "override", "params", "private", "protected",
        "public", "readonly", "ref", "return", "sbyte", "sealed", "short", "sizeof", "static", "string", "struct", "switch", "this", "throw", "true", "try",
        "typeof", "uint", "ulong", "unchecked", "unsafe", "ushort", "using", "virtual", "void", "volatile", "while", "root",
    ];
    if KEYWORDS.contains(&name.as_str()) {
        format!("{name}Field")
    } else {
        name
    }
}

/// Runtime data (`flow.json`, JsonUtility-friendly) read by `UIFlowRouter`.
pub fn render_flow_json(flow: &Flow) -> String {
    let screens: Vec<_> = flow
        .screens
        .iter()
        .map(|s| {
            let (back, target) = match s.back() {
                Ok(Back::Pop) | Err(_) => ("pop", String::new()),
                Ok(Back::None) => ("none", String::new()),
                Ok(Back::To(t)) => ("to", t),
            };
            let f = nav::focusables(s);
            let focus = nav::default_focus(&f).map(|i| f[i].id.clone()).unwrap_or_default();
            let actions: Vec<_> = s
                .elements
                .iter()
                .filter(|e| e.kind == ElementKind::Button)
                .filter_map(|e| e.action().and_then(|a| a.ok()).map(|a| (e, a)))
                .map(|(e, a)| {
                    let (verb, arg) = match a {
                        Action::Navigate(t) => ("navigate", t),
                        Action::Open(t) => ("open", t),
                        Action::Back => ("back", String::new()),
                        Action::Quit => ("quit", String::new()),
                        Action::Event(n) => ("event", n),
                    };
                    json!({"element": e.id, "verb": verb, "arg": arg})
                })
                .collect();
            json!({
                "id": s.id, "title": s.display_title(), "kind": s.kind.as_str(), "transition": s.transition.as_str(),
                "back": back, "backTarget": target, "defaultFocus": focus, "actions": actions
            })
        })
        .collect();
    let edges: Vec<_> = flow
        .edges
        .iter()
        .filter_map(|e| Trigger::parse(&e.trigger).ok().map(|t| (e, t)))
        .map(|(e, t)| {
            let (kind, arg, secs) = match t {
                Trigger::InputAction(a) => ("action", a, 0.0),
                Trigger::GameEvent(n) => ("event", n, 0.0),
                Trigger::Timer(s) => ("timer", String::new(), s),
                Trigger::Button(b) => ("button", b, 0.0),
            };
            json!({"from": e.from, "to": e.to, "kind": kind, "arg": arg, "seconds": secs})
        })
        .collect();
    serde_json::to_string_pretty(&json!({"version": 1, "start": flow.start, "screens": screens, "edges": edges})).unwrap_or_default() + "\n"
}

pub fn render_config(flow_guid: &str, script_guid: &str, screens: &[(String, String)]) -> String {
    let mut out = format!(
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &11400000\nMonoBehaviour:\n  m_ObjectHideFlags: 0\n  m_CorrespondingSourceObject: {{fileID: 0}}\n  m_PrefabInstance: {{fileID: 0}}\n  m_PrefabAsset: {{fileID: 0}}\n  m_GameObject: {{fileID: 0}}\n  m_Enabled: 1\n  m_EditorHideFlags: 0\n  m_Script: {{fileID: 11500000, guid: {script_guid}, type: 3}}\n  m_Name: UIFlowConfig\n  m_EditorClassIdentifier: \n  flow: {{fileID: {TEXT_FILE_ID}, guid: {flow_guid}, type: 3}}\n"
    );
    if screens.is_empty() {
        out += "  screens: []\n";
    } else {
        out += "  screens:\n";
        for (id, guid) in screens {
            out += &format!("  - id: {id}\n    uxml: {{fileID: {UXML_FILE_ID}, guid: {guid}, type: 3}}\n");
        }
    }
    out
}

// ------------------------------------------------------------------ build

/// What [`build`] did. Paths are project-relative.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildReport {
    pub kit_written: Vec<String>,
    pub written: Vec<String>,
    pub unchanged: Vec<String>,
    /// Controllers that already exist (yours — never overwritten).
    pub kept: Vec<String>,
    /// Files the caller may not write (e.g. controllers for the 2D/UI role).
    pub skipped: Vec<String>,
    /// UXML files to check with the resolution matrix.
    pub uxml: Vec<String>,
    pub warnings: Vec<String>,
    pub tokens: Option<StyleTokens>,
}

fn write_if_changed(path: &Path, contents: &[u8]) -> Result<bool> {
    if std::fs::read(path).ok().as_deref() == Some(contents) {
        return Ok(false);
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    crate::unity::atomic_write(path, contents)?;
    Ok(true)
}

fn meta_guid(root: &Path, rel: &str) -> Option<String> {
    std::fs::read_to_string(root.join(format!("{rel}.meta"))).ok().as_deref().and_then(crate::tutorial::plan::meta_guid)
}

/// GUID of `rel`: its `.meta` (Unity's or ours), else a deterministic one written now so the
/// config can reference the asset before Unity imports it.
fn ensure_guid(root: &Path, rel: &str) -> Result<String> {
    if let Some(g) = meta_guid(root, rel) {
        return Ok(g);
    }
    let g = deterministic_guid(rel);
    write_if_changed(&root.join(format!("{rel}.meta")), format!("fileFormatVersion: 2\nguid: {g}\n").as_bytes())?;
    Ok(g)
}

/// An asmdef covering the controllers folder must reference `Game.Starter.UIFlow`.
fn covering_asmdef(root: &Path) -> Option<String> {
    let mut dir = Path::new(SCRIPTS_DIR);
    loop {
        if let Ok(rd) = std::fs::read_dir(root.join(dir)) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.ends_with(".asmdef") {
                    let rel = format!("{}/{name}", dir.display()).replace('\\', "/");
                    let text = std::fs::read_to_string(e.path()).unwrap_or_default();
                    if !text.contains("Game.Starter.UIFlow") {
                        return Some(rel);
                    }
                    return None;
                }
            }
        }
        dir = dir.parent()?;
        if dir.as_os_str().is_empty() || dir == Path::new("Assets") {
            return None;
        }
    }
}

/// Install the `ui-flow` kit and (re)generate the screens (`only` = these screen ids, `None` =
/// all), `flow.json` and `UIFlowConfig.asset`. Controllers are written only when missing.
/// `can_write(rel)` gates every file (role allowlists for agents; always true for the studio).
pub fn build(root: &Path, flow: &Flow, only: Option<&[String]>, can_write: &dyn Fn(&str) -> bool) -> Result<BuildReport> {
    let findings = super::check(flow);
    if super::has_errors(&findings) {
        let errs: Vec<String> = findings.iter().filter(|f| f.severity == crate::narrative::graph::Severity::Error).map(|f| format!("{}: {}", f.subject, f.message)).collect();
        anyhow::bail!("fix the flow first: {}", errs.join("; "));
    }
    let mut r = BuildReport::default();
    let kit_rel = studio_templates::starter_kit(KIT_ID).context("ui-flow starter kit missing")?.install_dir();
    if can_write(&kit_rel) || can_write(&format!("{kit_rel}/UIFlowRouter.cs")) {
        let kit = studio_templates::install_starter_kit(root, KIT_ID)?;
        r.kit_written = kit.written;
        if !kit.skipped_modified.is_empty() {
            r.warnings.push(format!("kept your edited kit files: {}", kit.skipped_modified.join(", ")));
        }
    } else if !root.join(&kit_rel).join("UIFlowRouter.cs").is_file() {
        r.warnings.push(format!("the ui-flow starter kit is not installed ({kit_rel}) — Unity Systems or the studio installs it"));
    }
    let tokens = project_tokens(root);
    let put = |rel: String, contents: String, r: &mut BuildReport| -> Result<()> {
        if !can_write(&rel) {
            r.skipped.push(rel);
            return Ok(());
        }
        if write_if_changed(&root.join(&rel), contents.as_bytes())? {
            r.written.push(rel);
        } else {
            r.unchanged.push(rel);
        }
        Ok(())
    };
    for s in &flow.screens {
        if only.is_some_and(|o| !o.iter().any(|id| id == &s.id)) {
            continue;
        }
        let ux = uxml_rel(s);
        put(ux.clone(), render_uxml(s), &mut r)?;
        put(uss_rel(s), render_uss(s, &tokens), &mut r)?;
        if root.join(&ux).is_file() {
            r.uxml.push(ux);
        }
        let ctrl = controller_rel(s);
        if root.join(&ctrl).exists() {
            r.kept.push(ctrl);
        } else {
            put(ctrl, render_controller(s), &mut r)?;
        }
    }
    put(FLOW_JSON.into(), render_flow_json(flow), &mut r)?;
    if can_write(CONFIG_ASSET) {
        let flow_guid = ensure_guid(root, FLOW_JSON)?;
        let script_guid = ensure_guid(root, &format!("{kit_rel}/UIFlowConfig.cs"))?;
        let mut screens = vec![];
        for s in &flow.screens {
            let ux = uxml_rel(s);
            if root.join(&ux).is_file() {
                screens.push((s.id.clone(), ensure_guid(root, &ux)?));
            } else {
                r.warnings.push(format!("screen `{}` has no generated UXML yet — build it to include it in UIFlowConfig", s.id));
            }
        }
        put(CONFIG_ASSET.into(), render_config(&flow_guid, &script_guid, &screens), &mut r)?;
        if !root.join(format!("{CONFIG_ASSET}.meta")).exists() {
            ensure_guid(root, CONFIG_ASSET)?;
        }
    } else {
        r.skipped.push(CONFIG_ASSET.into());
    }
    if let Some(asm) = covering_asmdef(root) {
        r.warnings.push(format!("{asm} covers {SCRIPTS_DIR} — add \"Game.Starter.UIFlow\" to its references so the screen controllers compile"));
    }
    r.warnings.extend(findings.iter().filter(|f| f.severity == crate::narrative::graph::Severity::Warning).map(|f| format!("{}: {}", f.subject, f.message)));
    r.tokens = Some(tokens);
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui_flow::Flow;

    #[test]
    fn golden_main_menu_uxml_and_uss() {
        let flow = Flow::starter();
        let s = flow.screen("main_menu").unwrap();
        let uxml = render_uxml(s);
        let expected = "<ui:UXML xmlns:ui=\"UnityEngine.UIElements\" editor-extension-mode=\"False\">\n    <!-- Generated by MAGS from Design/ui/flow.toml (screen \"main_menu\"). Rebuilt on every UI flow build. -->\n    <Style src=\"MainMenu.uss\" />\n    <ui:VisualElement name=\"flow-main_menu\" class=\"flow-screen flow-full flow-t-fade\">\n        <ui:Label name=\"title\" text=\"My Game\" class=\"flow-el flow-title\" />\n        <ui:Button name=\"play\" text=\"Play\" class=\"flow-el flow-button\" />\n        <ui:Button name=\"settings\" text=\"Settings\" class=\"flow-el flow-button\" />\n        <ui:Button name=\"credits\" text=\"Credits\" class=\"flow-el flow-button\" />\n        <ui:Button name=\"quit\" text=\"Quit\" class=\"flow-el flow-button\" />\n    </ui:VisualElement>\n</ui:UXML>\n";
        assert_eq!(uxml, expected);
        let uss = render_uss(s, &StyleTokens::default());
        assert!(uss.contains("#play {\n    left: 37.5%;\n    top: 38.889%;\n    width: 25%;\n    height: 11.111%;\n}\n"), "{uss}");
        assert!(uss.contains("--flow-accent: #82AAFF;"));
        // modals get a backdrop, panels are drawn first
        let set = render_uxml(flow.screen("settings").unwrap());
        let (b, p, h) = (set.find("flow-backdrop").unwrap(), set.find("name=\"panel\"").unwrap(), set.find("name=\"heading\"").unwrap());
        assert!(b < p && p < h);
        assert!(set.contains("        <ui:VisualElement name=\"panel\" class=\"flow-el flow-panel\">\n            <ui:Label name=\"heading\""), "{set}");
        let set_uss = render_uss(flow.screen("settings").unwrap(), &StyleTokens::default());
        // heading [8,3,16,2] inside panel [6,2,20,14] → left 2/20, top 1/14, width 16/20
        assert!(set_uss.contains("#heading {\n    left: 10%;\n    top: 7.143%;\n    width: 80%;\n    height: 14.286%;\n}"), "{set_uss}");
        assert!(set.contains("<ui:Slider name=\"volume\" label=\"Volume\""));
        // text is escaped
        let mut odd = Screen::new("odd", "Odd", ScreenKind::Full);
        odd.elements.push(Element::new("t", ElementKind::Label, "Tom & \"Jerry\" <3", [0, 0, 4, 1]));
        assert!(render_uxml(&odd).contains("text=\"Tom &amp; &quot;Jerry&quot; &lt;3\""));
    }

    #[test]
    fn tokens_prefer_project_variables_then_style_bible() {
        let uss = vec![":root { --brand-primary: #FF8800; --color-background: #101010; --spacing: 4px; }".to_string()];
        let t = tokens_from(&uss, None);
        assert_eq!(t.accent, "var(--brand-primary, #82AAFF)");
        assert_eq!(t.bg, "var(--color-background, #14161B)");
        assert!(t.source.starts_with("project USS"));
        let md = "## Palette\n- #0D0F14 night\n- #F4EBD0 parchment\n- #2A3142 slate\n- #E0533D ember\n";
        let b = tokens_from(&[], Some(md));
        assert_eq!((b.bg.as_str(), b.text.as_str(), b.accent.as_str()), ("#0D0F14", "#F4EBD0", "#E0533D"));
        assert_eq!(b.source, "style bible");
        let both = tokens_from(&uss, Some(md));
        assert_eq!(both.accent, "var(--brand-primary, #E0533D)", "the bible colour is the fallback");
        assert_eq!(uss_variables("a { --x: 1px; --y:#fff; }"), vec![("--x".into(), "1px".into()), ("--y".into(), "#fff".into())]);
    }

    #[test]
    fn generated_controllers_parse_as_csharp() {
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&tree_sitter_c_sharp::LANGUAGE.into()).unwrap();
        let mut flow = Flow::starter();
        // ids that collide with C# keywords still produce valid code
        flow.screen_mut("settings").unwrap().elements.push(Element::new("class", ElementKind::Toggle, "Class", [8, 15, 16, 1]));
        for s in &flow.screens {
            let src = render_controller(s);
            let tree = parser.parse(&src, None).unwrap();
            assert!(!tree.root_node().has_error(), "{}:\n{src}", s.id);
        }
        assert!(render_controller(flow.screen("settings").unwrap()).contains("Toggle classField = root.Q<Toggle>(\"class\");"));
    }

    #[test]
    fn controller_and_flow_json() {
        let flow = Flow::starter();
        let c = render_controller(flow.screen("settings").unwrap());
        assert!(c.contains("public sealed class SettingsScreen : UIFlowScreen"));
        assert!(c.contains("public override string ScreenId => \"settings\";"));
        assert!(c.contains("Slider volume = root.Q<Slider>(\"volume\"); // bind: MasterVolume"), "{c}");
        assert!(c.contains("Toggle fullscreen = root.Q<Toggle>(\"fullscreen\");"));
        let j: serde_json::Value = serde_json::from_str(&render_flow_json(&flow)).unwrap();
        assert_eq!(j["start"], "main_menu");
        let mm = &j["screens"][0];
        assert_eq!(mm["defaultFocus"], "play");
        assert_eq!(mm["back"], "none");
        assert_eq!(mm["actions"][0], json!({"element": "play", "verb": "navigate", "arg": "hud"}));
        let over = j["screens"].as_array().unwrap().iter().find(|s| s["id"] == "game_over").unwrap();
        assert_eq!((over["back"].as_str(), over["backTarget"].as_str()), (Some("to"), Some("main_menu")));
        assert_eq!(j["edges"][0], json!({"from": "hud", "to": "pause", "kind": "action", "arg": "Pause", "seconds": 0.0}));
        let cfg = render_config("a".repeat(32).as_str(), "b".repeat(32).as_str(), &[("main_menu".into(), "c".repeat(32))]);
        assert!(cfg.contains("  flow: {fileID: 4900000, guid: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa, type: 3}\n"));
        assert!(cfg.contains("  - id: main_menu\n    uxml: {fileID: 9197481963319205126, guid: cccccccccccccccccccccccccccccccc, type: 3}\n"));
        assert_eq!(pascal("main_menu"), "MainMenu");
        assert_eq!(pascal("2d"), "Screen2d");
    }

    #[test]
    fn build_writes_everything_once_and_respects_permissions() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("Assets")).unwrap();
        let flow = Flow::starter();
        let r = build(tmp.path(), &flow, None, &|_| true).unwrap();
        assert!(r.kit_written.iter().any(|p| p.ends_with("UIFlowRouter.cs")), "{:?}", r.kit_written);
        assert!(r.written.contains(&"Assets/_Project/UI/Flow/Screens/MainMenu.uxml".to_string()));
        assert!(r.written.contains(&CONFIG_ASSET.to_string()));
        assert_eq!(r.uxml.len(), 6);
        let cfg = std::fs::read_to_string(tmp.path().join(CONFIG_ASSET)).unwrap();
        assert_eq!(cfg.matches("  - id: ").count(), 6);
        let g = deterministic_guid("Assets/_Project/UI/Flow/Screens/MainMenu.uxml");
        assert!(cfg.contains(&g), "config references the deterministic uxml guid");
        // edit a controller → kept on rebuild; unchanged files are reported unchanged
        let ctrl = tmp.path().join("Assets/_Project/Scripts/UI/Flow/MainMenuScreen.cs");
        std::fs::write(&ctrl, "// mine").unwrap();
        let r2 = build(tmp.path(), &flow, None, &|_| true).unwrap();
        assert!(r2.kept.iter().any(|p| p.ends_with("MainMenuScreen.cs")));
        assert_eq!(std::fs::read_to_string(&ctrl).unwrap(), "// mine");
        assert!(r2.written.is_empty(), "{:?}", r2.written);
        // a role without script access skips controllers + config
        let tmp2 = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp2.path().join("Assets")).unwrap();
        let r3 = build(tmp2.path(), &flow, Some(&["settings".to_string()]), &|rel| rel.starts_with("Assets/_Project/UI/Flow/")).unwrap();
        assert!(r3.skipped.iter().any(|p| p.ends_with("SettingsScreen.cs")));
        assert!(r3.written.iter().all(|p| p.starts_with("Assets/_Project/UI/Flow/")), "{:?}", r3.written);
        assert!(r3.warnings.iter().any(|w| w.contains("starter kit is not installed")));
        // an asmdef above the controllers folder triggers a reference hint
        std::fs::write(tmp.path().join("Assets/_Project/Scripts/Game.asmdef"), "{\"name\":\"Game\"}").unwrap();
        let r4 = build(tmp.path(), &flow, None, &|_| true).unwrap();
        assert!(r4.warnings.iter().any(|w| w.contains("Game.asmdef")), "{:?}", r4.warnings);
        // flows with errors are refused
        let mut bad = flow.clone();
        bad.start = "nope".into();
        assert!(build(tmp.path(), &bad, None, &|_| true).is_err());
    }
}
