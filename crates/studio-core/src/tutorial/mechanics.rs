//! Mechanic discovery for the tutorial generator.
//!
//! * Input System `.inputactions` assets (action maps → actions → bindings per device) and
//!   actions created in code (`new InputAction("Jump", …)` + `AddBinding` / composite `.With`,
//!   e.g. the Core starter kit's `StarterInput`).
//! * A tree-sitter scan of gameplay C# for where actions are read and what that triggers:
//!   `.ReadValue<T>()`, `.WasPressedThisFrame()`, `.IsPressed()`, `.triggered`,
//!   `performed/started/canceled +=`, PlayerInput messages (`OnJump(InputValue)`), and
//!   static wrappers such as `StarterInput.JumpPressed`.
//! * An inferred verb (move → look → jump → … → special) and the GDD's mentions order the list
//!   the way a tutorial should teach it; UI/menu actions are `meta` and not taught.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use tree_sitter::{Node, Parser};

/// Scripts scanned per project (largest projects keep the scan bounded).
pub const MAX_SCRIPTS: usize = 4000;
/// Skip generated or vendored files bigger than this.
pub const MAX_SCRIPT_BYTES: u64 = 512 * 1024;

/// One binding of an action, classified by device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BindingInfo {
    /// keyboard | mouse | gamepad | touch | joystick | xr | other
    pub device: String,
    /// Control path(s): `<Keyboard>/space`, or the parts of a composite joined by `|`.
    pub path: String,
    /// Human label, e.g. `Space`, `W/A/S/D`, `A / ✕`.
    pub display: String,
    /// Binding groups (control schemes) of the binding.
    pub groups: Vec<String>,
}

/// An action defined in an `.inputactions` asset or in code.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionInfo {
    pub map: String,
    pub name: String,
    /// Button | Value | PassThrough (from the asset; `Button` for code actions created as buttons).
    pub kind: String,
    pub bindings: Vec<BindingInfo>,
    /// Project-relative file it was found in.
    pub source: String,
}

/// A place in gameplay code that reads an action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Handler {
    pub action: String,
    pub file: String,
    pub line: usize,
    pub class: String,
    pub method: String,
    /// How the action is read: `WasPressedThisFrame`, `performed +=`, `PlayerInput message`, `StarterInput.JumpPressed`, …
    pub how: String,
    /// Methods called when it fires (if-body / lambda / handler method), first few.
    pub effects: Vec<String>,
}

/// One teachable (or meta) mechanic.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mechanic {
    /// Action name as the game defines it (use it in `{Action}` prompt placeholders).
    pub action: String,
    pub map: String,
    /// move | look | jump | sprint | crouch | interact | attack | block | dash | reload | throw | special | switch | other | meta
    pub verb: String,
    /// essential | secondary | meta
    pub importance: String,
    /// device → binding labels.
    pub bindings: BTreeMap<String, Vec<String>>,
    pub handlers: Vec<Handler>,
    /// Times the GDD mentions the action or its verb.
    pub gdd_mentions: usize,
    /// Teaching order (0 = first).
    pub order: usize,
    pub sources: Vec<String>,
}

/// Result of [`discover`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MechanicsReport {
    pub mechanics: Vec<Mechanic>,
    /// `.inputactions` assets found.
    pub action_assets: Vec<String>,
    pub scripts_scanned: usize,
    pub notes: Vec<String>,
}

impl MechanicsReport {
    /// Mechanics a tutorial should teach (not `meta`), in teaching order.
    pub fn teachable(&self) -> impl Iterator<Item = &Mechanic> {
        self.mechanics.iter().filter(|m| m.importance != "meta")
    }

    /// Defined/used action names (for prompt placeholder validation).
    pub fn action_names(&self) -> Vec<String> {
        self.mechanics.iter().map(|m| m.action.clone()).collect()
    }
}

// ------------------------------------------------------------------ .inputactions

/// Parse an `.inputactions` asset (JSON written by the Input System editor).
pub fn parse_inputactions(text: &str, source: &str) -> Result<Vec<ActionInfo>> {
    let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).with_context(|| format!("{source} is not valid JSON"))?;
    let mut out = vec![];
    for map in v["maps"].as_array().map(Vec::as_slice).unwrap_or_default() {
        let map_name = map["name"].as_str().unwrap_or("").to_owned();
        let actions = map["actions"].as_array().map(Vec::as_slice).unwrap_or_default();
        let bindings = map["bindings"].as_array().map(Vec::as_slice).unwrap_or_default();
        for a in actions {
            let name = a["name"].as_str().unwrap_or("").trim().to_owned();
            if name.is_empty() {
                continue;
            }
            let id = a["id"].as_str().unwrap_or("");
            let mine: Vec<&Value> = bindings
                .iter()
                .filter(|b| {
                    let act = b["action"].as_str().unwrap_or("");
                    act == name || (!id.is_empty() && act == id) || act.eq_ignore_ascii_case(&name)
                })
                .collect();
            out.push(ActionInfo {
                map: map_name.clone(),
                name,
                kind: a["type"].as_str().unwrap_or("Button").to_owned(),
                bindings: group_bindings(&mine),
                source: source.to_owned(),
            });
        }
    }
    Ok(out)
}

/// Composite bindings (a `2DVector` row followed by its `isPartOfComposite` parts) become one
/// [`BindingInfo`]; plain bindings map 1:1.
fn group_bindings(rows: &[&Value]) -> Vec<BindingInfo> {
    let mut out: Vec<BindingInfo> = vec![];
    let mut i = 0;
    while i < rows.len() {
        let b = rows[i];
        let groups = split_groups(b["groups"].as_str().unwrap_or(""));
        if b["isComposite"].as_bool() == Some(true) {
            let mut parts = vec![];
            let mut j = i + 1;
            while j < rows.len() && rows[j]["isPartOfComposite"].as_bool() == Some(true) {
                parts.push(rows[j]["path"].as_str().unwrap_or("").to_owned());
                j += 1;
            }
            if !parts.is_empty() {
                let mut g = groups.clone();
                for p in &rows[i + 1..j] {
                    for x in split_groups(p["groups"].as_str().unwrap_or("")) {
                        if !g.contains(&x) {
                            g.push(x);
                        }
                    }
                }
                out.push(composite_binding(&parts, g));
            }
            i = j;
            continue;
        }
        if b["isPartOfComposite"].as_bool() != Some(true) {
            if let Some(p) = b["path"].as_str().filter(|p| !p.is_empty()) {
                out.push(BindingInfo { device: device_of(p).into(), path: p.to_owned(), display: control_display(p), groups });
            }
        }
        i += 1;
    }
    dedupe(out)
}

fn split_groups(s: &str) -> Vec<String> {
    s.split(';').map(str::trim).filter(|g| !g.is_empty()).map(str::to_owned).collect()
}

fn composite_binding(parts: &[String], groups: Vec<String>) -> BindingInfo {
    let device = parts.first().map(|p| device_of(p)).unwrap_or("other");
    let labels: Vec<String> = parts.iter().map(|p| control_display(p)).collect();
    BindingInfo { device: device.into(), path: parts.join("|"), display: labels.join("/"), groups }
}

fn dedupe(v: Vec<BindingInfo>) -> Vec<BindingInfo> {
    let mut seen = BTreeSet::new();
    v.into_iter().filter(|b| seen.insert((b.device.clone(), b.path.clone()))).collect()
}

/// Device class of a control path (`<Keyboard>/space` → keyboard).
pub fn device_of(path: &str) -> &'static str {
    let layout = path.trim().strip_prefix('<').and_then(|p| p.split('>').next()).unwrap_or("").to_ascii_lowercase();
    match layout.as_str() {
        "keyboard" => "keyboard",
        "mouse" | "pointer" | "pen" => "mouse",
        "touchscreen" | "touch" => "touch",
        "joystick" => "joystick",
        l if l.contains("gamepad") || l.contains("xinput") || l.contains("dualshock") || l.contains("dualsense") || l.contains("switchpro") || l.contains("xbox") => "gamepad",
        l if l.contains("xr") || l.contains("oculus") || l.contains("openxr") || l.contains("hmd") => "xr",
        _ => "other",
    }
}

/// Approximate on-screen label of a control path (the game resolves the real one at run time
/// with `InputAction.GetBindingDisplayString`).
pub fn control_display(path: &str) -> String {
    let p = path.trim();
    let device = device_of(p);
    let control = p.split_once('/').map(|(_, c)| c).unwrap_or(p);
    let control = control.trim_start_matches('{').trim_end_matches('}');
    match (device, control) {
        ("mouse", "leftButton") => "LMB".into(),
        ("mouse", "rightButton") => "RMB".into(),
        ("mouse", "middleButton") => "MMB".into(),
        ("mouse", "delta") => "Mouse".into(),
        ("mouse", c) if c.starts_with("scroll") => "Scroll".into(),
        ("mouse", "position") => "Pointer".into(),
        ("gamepad", "buttonSouth") => "A / ✕".into(),
        ("gamepad", "buttonEast") => "B / ○".into(),
        ("gamepad", "buttonWest") => "X / □".into(),
        ("gamepad", "buttonNorth") => "Y / △".into(),
        ("gamepad", "leftTrigger") => "LT / L2".into(),
        ("gamepad", "rightTrigger") => "RT / R2".into(),
        ("gamepad", "leftShoulder") => "LB / L1".into(),
        ("gamepad", "rightShoulder") => "RB / R1".into(),
        ("gamepad", "leftStickPress") => "L3".into(),
        ("gamepad", "rightStickPress") => "R3".into(),
        ("gamepad", "start") => "Start".into(),
        ("gamepad", "select") => "Select".into(),
        ("gamepad", "dpad") => "D-Pad".into(),
        ("gamepad", c) if c.starts_with("dpad/") => format!("D-Pad {}", title_words(&c[5..])),
        ("keyboard", "escape") => "Esc".into(),
        ("keyboard", "leftCtrl") => "Left Ctrl".into(),
        ("keyboard", "rightCtrl") => "Right Ctrl".into(),
        ("keyboard", c) if c.len() == 1 => c.to_ascii_uppercase(),
        ("keyboard", c) if c.starts_with("numpad") && c.len() > 6 => format!("Numpad {}", title_words(&c[6..])),
        _ => title_words(control),
    }
}

/// `leftShift` → `Left Shift`, `upArrow` → `Up Arrow`, `jump_pad` → `Jump Pad`.
fn title_words(s: &str) -> String {
    split_words(s).iter().map(|w| capitalize(w)).collect::<Vec<_>>().join(" ")
}

fn capitalize(w: &str) -> String {
    let mut c = w.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// Lower-case words of a camelCase / PascalCase / snake_case identifier.
pub fn split_words(s: &str) -> Vec<String> {
    let mut words = vec![];
    let mut cur = String::new();
    let chars: Vec<char> = s.chars().collect();
    for (i, &ch) in chars.iter().enumerate() {
        if !ch.is_alphanumeric() {
            if !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
            continue;
        }
        let case_boundary = ch.is_uppercase() && !cur.is_empty() && (chars[i - 1].is_lowercase() || chars[i - 1].is_ascii_digit() || chars.get(i + 1).is_some_and(|n| n.is_lowercase()));
        let digit_boundary = !cur.is_empty() && chars[i - 1].is_alphanumeric() && ch.is_ascii_digit() != chars[i - 1].is_ascii_digit();
        if case_boundary || digit_boundary {
            words.push(std::mem::take(&mut cur));
        }
        cur.extend(ch.to_lowercase());
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

// ------------------------------------------------------------------ C# scanning

fn text<'a>(n: Node, src: &'a str) -> &'a str {
    src.get(n.byte_range()).unwrap_or("")
}

/// Contents of a C# string literal node (regular or verbatim), `None` for other nodes.
fn string_value(n: Node, src: &str) -> Option<String> {
    match n.kind() {
        "string_literal" => {
            let mut s = String::new();
            let mut c = n.walk();
            for ch in n.named_children(&mut c) {
                match ch.kind() {
                    "string_literal_content" => s.push_str(text(ch, src)),
                    "escape_sequence" => s.push_str(&text(ch, src).replace("\\\"", "\"").replace("\\\\", "\\")),
                    _ => {}
                }
            }
            Some(s)
        }
        "verbatim_string_literal" => {
            let t = text(n, src);
            Some(t.trim_start_matches('@').trim_matches('"').replace("\"\"", "\""))
        }
        _ => None,
    }
}

fn is_binding_path(s: &str) -> bool {
    s.starts_with('<') && s.contains('>') && s.contains('/')
}

fn plausible_action_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 48 && s.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == ' ' || c == '/')
}

fn walk(n: Node, f: &mut dyn FnMut(Node)) {
    f(n);
    let mut c = n.walk();
    for ch in n.children(&mut c) {
        walk(ch, f);
    }
}

/// Argument expressions of an argument list: `(name, expression)`.
fn arguments(list: Node) -> Vec<(Option<Node>, Node)> {
    let mut out = vec![];
    let mut c = list.walk();
    for a in list.named_children(&mut c) {
        if a.kind() != "argument" {
            continue;
        }
        let name = a.child_by_field_name("name");
        let mut cc = a.walk();
        let expr = a.named_children(&mut cc).filter(|x| Some(*x) != name).last();
        if let Some(e) = expr {
            out.push((name, e));
        }
    }
    out
}

/// Left-hand identifier an expression is assigned to (`s_move = new …` / `var jump = …`).
fn assigned_name<'a>(n: Node, src: &'a str) -> Option<&'a str> {
    let p = n.parent()?;
    match p.kind() {
        "assignment_expression" => {
            let left = p.child_by_field_name("left")?;
            Some(match left.kind() {
                "member_access_expression" => text(left.child_by_field_name("name")?, src),
                _ => text(left, src),
            })
        }
        "variable_declarator" => Some(text(p.child_by_field_name("name")?, src)),
        "equals_value_clause" => assigned_name(p, src),
        _ => None,
    }
}

/// Root identifier of a call chain: `s_move.AddCompositeBinding("2DVector").With(…)` → `s_move`.
fn chain_root<'a>(mut n: Node, src: &'a str) -> Option<&'a str> {
    loop {
        match n.kind() {
            "invocation_expression" => n = n.child_by_field_name("function")?,
            "member_access_expression" => n = n.child_by_field_name("expression")?,
            "identifier" => return Some(text(n, src)),
            _ => return None,
        }
    }
}

/// Actions created in code: `new InputAction("Jump", …, binding: "<Keyboard>/space")`, chained
/// `AddBinding` / `AddCompositeBinding(…).With(part, path)` on the variable it is assigned to, and
/// helper calls such as `Button("Jump", "<Keyboard>/space", "<Gamepad>/buttonSouth")` in files
/// that create actions.
pub fn code_actions(src: &str, file: &str, parser: &mut Parser) -> Vec<ActionInfo> {
    if !src.contains("InputAction") {
        return vec![];
    }
    let Some(tree) = parser.parse(src, None) else { return vec![] };
    let root = tree.root_node();
    let creates = src.contains("new InputAction(");
    // variable → action index
    let mut vars: BTreeMap<String, usize> = BTreeMap::new();
    let mut actions: Vec<(ActionInfo, Vec<Vec<String>>, Vec<String>)> = vec![]; // (info, composites, plain paths)
    walk(root, &mut |n| {
        let (name, paths, kind) = match n.kind() {
            "object_creation_expression" => {
                let ty = n.child_by_field_name("type").map(|t| text(t, src)).unwrap_or("");
                if ty.rsplit('.').next() != Some("InputAction") {
                    return;
                }
                let Some(list) = n.child_by_field_name("arguments") else { return };
                let args = arguments(list);
                let mut name = None;
                let mut paths = vec![];
                let mut kind = "Button".to_owned();
                for (i, (an, e)) in args.iter().enumerate() {
                    let label = an.map(|x| text(x, src)).unwrap_or("");
                    if let Some(s) = string_value(*e, src) {
                        if (label == "name" || (label.is_empty() && i == 0)) && plausible_action_name(&s) && !is_binding_path(&s) {
                            name = Some(s);
                        } else if is_binding_path(&s) {
                            paths.push(s);
                        }
                    } else if text(*e, src).contains("InputActionType.Value") {
                        kind = "Value".into();
                    } else if text(*e, src).contains("InputActionType.PassThrough") {
                        kind = "PassThrough".into();
                    }
                }
                let Some(name) = name else { return };
                (name, paths, kind)
            }
            "invocation_expression" if creates => {
                // helper: Button("Jump", "<Keyboard>/space", …) assigned to a variable
                let Some(list) = n.child_by_field_name("arguments") else { return };
                let args = arguments(list);
                let strs: Vec<String> = args.iter().filter_map(|(_, e)| string_value(*e, src)).collect();
                if args.len() < 2 || strs.len() != args.len() || assigned_name(n, src).is_none() {
                    return;
                }
                if !plausible_action_name(&strs[0]) || is_binding_path(&strs[0]) || !strs[1..].iter().all(|s| is_binding_path(s)) {
                    return;
                }
                (strs[0].clone(), strs[1..].to_vec(), "Button".to_owned())
            }
            _ => return,
        };
        let idx = match actions.iter().position(|(a, _, _)| a.name == name) {
            Some(i) => i,
            None => {
                actions.push((ActionInfo { map: String::new(), name: name.clone(), kind, bindings: vec![], source: file.to_owned() }, vec![], vec![]));
                actions.len() - 1
            }
        };
        actions[idx].2.extend(paths);
        if let Some(v) = assigned_name(n, src) {
            vars.insert(v.to_owned(), idx);
        }
    });
    // chained bindings on known variables
    walk(root, &mut |n| {
        if n.kind() != "expression_statement" {
            return;
        }
        let Some(expr) = n.named_child(0).filter(|e| e.kind() == "invocation_expression") else { return };
        let Some(var) = chain_root(expr, src) else { return };
        let Some(&idx) = vars.get(var) else { return };
        // collect each call of the chain, innermost first
        let mut calls = vec![];
        let mut cur = expr;
        while cur.kind() == "invocation_expression" {
            let Some(f) = cur.child_by_field_name("function") else { break };
            let method = if f.kind() == "member_access_expression" { f.child_by_field_name("name").map(|x| text(x, src)).unwrap_or("") } else { "" };
            let strs: Vec<String> = cur.child_by_field_name("arguments").map(|l| arguments(l).iter().filter_map(|(_, e)| string_value(*e, src)).collect()).unwrap_or_default();
            calls.push((method.to_owned(), strs));
            cur = if f.kind() == "member_access_expression" { f.child_by_field_name("expression").unwrap_or(f) } else { break };
        }
        calls.reverse();
        let mut composite: Option<Vec<String>> = None;
        for (method, strs) in calls {
            match method.as_str() {
                "AddCompositeBinding" => {
                    if let Some(c) = composite.take().filter(|c| !c.is_empty()) {
                        actions[idx].1.push(c);
                    }
                    composite = Some(vec![]);
                }
                "With" => {
                    if let (Some(c), Some(p)) = (composite.as_mut(), strs.iter().find(|s| is_binding_path(s))) {
                        c.push(p.clone());
                    }
                }
                "AddBinding" => {
                    if let Some(p) = strs.iter().find(|s| is_binding_path(s)) {
                        actions[idx].2.push(p.clone());
                    }
                }
                _ => {}
            }
        }
        if let Some(c) = composite.filter(|c| !c.is_empty()) {
            actions[idx].1.push(c);
        }
    });
    actions
        .into_iter()
        .map(|(mut a, composites, plain)| {
            let mut b: Vec<BindingInfo> = composites.iter().map(|c| composite_binding(c, vec![])).collect();
            b.extend(plain.iter().map(|p| BindingInfo { device: device_of(p).into(), path: p.clone(), display: control_display(p), groups: vec![] }));
            a.bindings = dedupe(b);
            a
        })
        .collect()
}

const READ_METHODS: &[&str] = &["ReadValue", "WasPressedThisFrame", "WasReleasedThisFrame", "WasPerformedThisFrame", "WasCompletedThisFrame", "IsPressed", "IsInProgress", "ReadValueAsObject", "ReadValueAsButton"];
const EVENTS: &[&str] = &["performed", "started", "canceled"];
const WRAPPER_SUFFIXES: &[&str] = &["Pressed", "Held", "Released", "Down", "Up", "Triggered"];

fn normalize_candidate(raw: &str) -> String {
    let mut s = raw.trim().trim_start_matches("m_").trim_start_matches("s_").trim_start_matches('_').to_owned();
    for suffix in ["InputActionReference", "InputAction", "ActionReference", "ActionRef", "Action", "Reference", "Ref"] {
        if s.len() > suffix.len() && s.to_ascii_lowercase().ends_with(&suffix.to_ascii_lowercase()) {
            s.truncate(s.len() - suffix.len());
            break;
        }
    }
    if let Some((_, last)) = s.rsplit_once('/') {
        s = last.to_owned();
    }
    s
}

fn squash(s: &str) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase()
}

/// Match a candidate name against the known actions (case/punctuation-insensitive).
fn resolve(candidate: &str, known: &[String], literal: bool) -> Option<String> {
    let n = normalize_candidate(candidate);
    let sq = squash(&n);
    if sq.is_empty() {
        return None;
    }
    if let Some(k) = known.iter().find(|k| squash(k) == sq) {
        return Some(k.clone());
    }
    // an explicit string (FindAction("Jump"), actions["Jump"]) is an action even if no asset defines it
    (literal || known.is_empty()).then(|| capitalize(&n)).filter(|s| plausible_action_name(s))
}

/// Action named by the receiver of a read: `jump.action` → `jump`, `controls.Player.Jump` →
/// `Jump`, `actions["Jump"]`, `FindAction("Jump")`.
fn action_from_expr(e: Node, src: &str, known: &[String]) -> Option<String> {
    match e.kind() {
        "member_access_expression" => {
            let name = e.child_by_field_name("name").map(|x| text(x, src)).unwrap_or("");
            if name == "action" {
                return action_from_expr(e.child_by_field_name("expression")?, src, known);
            }
            resolve(name, known, false)
        }
        "identifier" => resolve(text(e, src), known, false),
        "element_access_expression" => {
            let sub = e.child_by_field_name("subscript")?;
            let mut c = sub.walk();
            let lit = sub.named_children(&mut c).filter(|a| a.kind() == "argument").find_map(|a| a.named_child(0).and_then(|x| string_value(x, src)))?;
            resolve(&lit, known, true)
        }
        "invocation_expression" => {
            let f = e.child_by_field_name("function")?;
            let method = if f.kind() == "member_access_expression" { f.child_by_field_name("name").map(|x| text(x, src)).unwrap_or("") } else { text(f, src) };
            if method != "FindAction" {
                return None;
            }
            let lit = e.child_by_field_name("arguments").and_then(|l| arguments(l).into_iter().find_map(|(_, x)| string_value(x, src)))?;
            resolve(&lit, known, true)
        }
        "parenthesized_expression" => action_from_expr(e.named_child(0)?, src, known),
        _ => None,
    }
}

fn enclosing<'t>(n: Node<'t>, kinds: &[&str]) -> Option<Node<'t>> {
    let mut p = n.parent();
    while let Some(x) = p {
        if kinds.contains(&x.kind()) {
            return Some(x);
        }
        p = x.parent();
    }
    None
}

fn decl_name(n: Option<Node>, src: &str) -> String {
    n.and_then(|x| x.child_by_field_name("name")).map(|x| text(x, src).to_owned()).unwrap_or_default()
}

/// Names of methods invoked inside `n` (first `max`, without duplicates or noise).
fn invoked(n: Node, src: &str, max: usize) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    walk(n, &mut |x| {
        if out.len() >= max || x.kind() != "invocation_expression" {
            return;
        }
        let Some(f) = x.child_by_field_name("function") else { return };
        let name = match f.kind() {
            "member_access_expression" => f.child_by_field_name("name").map(|y| text(y, src)).unwrap_or(""),
            "identifier" | "generic_name" => text(f, src),
            _ => "",
        };
        let name = name.split('<').next().unwrap_or("").trim();
        if name.is_empty() || READ_METHODS.contains(&name) || matches!(name, "Log" | "LogWarning" | "ToString" | "GetComponent" | "Equals") {
            return;
        }
        if !out.iter().any(|o| o == name) {
            out.push(name.to_owned());
        }
    });
    out
}

/// What fires when a polled read is true: the body of the enclosing `if`.
fn polled_effects(n: Node, src: &str) -> Vec<String> {
    let mut p = n.parent();
    while let Some(x) = p {
        match x.kind() {
            "if_statement" => {
                let in_cond = x.child_by_field_name("condition").is_some_and(|c| c.start_byte() <= n.start_byte() && n.end_byte() <= c.end_byte());
                if in_cond {
                    return x.child_by_field_name("consequence").map(|c| invoked(c, src, 4)).unwrap_or_default();
                }
                return vec![];
            }
            "method_declaration" | "local_function_statement" | "block" => return vec![],
            _ => {}
        }
        p = x.parent();
    }
    vec![]
}

/// Where gameplay code reads actions (see the module docs for the patterns).
pub fn find_handlers(src: &str, file: &str, known: &[String], parser: &mut Parser) -> Vec<Handler> {
    let Some(tree) = parser.parse(src, None) else { return vec![] };
    let mut out: Vec<Handler> = vec![];
    let mk = |n: Node, action: String, how: String, effects: Vec<String>| {
        let class = decl_name(enclosing(n, &["class_declaration", "struct_declaration"]), src);
        let method = decl_name(enclosing(n, &["method_declaration", "local_function_statement", "property_declaration", "constructor_declaration"]), src);
        Handler { action, file: file.to_owned(), line: n.start_position().row + 1, class, method, how, effects }
    };
    walk(tree.root_node(), &mut |n| match n.kind() {
        "invocation_expression" => {
            let Some(f) = n.child_by_field_name("function").filter(|f| f.kind() == "member_access_expression") else { return };
            let name = f.child_by_field_name("name").map(|x| text(x, src)).unwrap_or("");
            let base = name.split('<').next().unwrap_or("");
            if !READ_METHODS.contains(&base) {
                return;
            }
            let Some(recv) = f.child_by_field_name("expression") else { return };
            if let Some(a) = action_from_expr(recv, src, known) {
                out.push(mk(n, a, base.to_owned(), polled_effects(n, src)));
            }
        }
        "member_access_expression" => {
            let name = f_name(n, src);
            let Some(recv) = n.child_by_field_name("expression") else { return };
            if name == "triggered" {
                if let Some(a) = action_from_expr(recv, src, known) {
                    out.push(mk(n, a, "triggered".into(), polled_effects(n, src)));
                }
                return;
            }
            // static wrappers: StarterInput.JumpPressed / PlayerControls.Move
            if recv.kind() == "identifier" && text(recv, src).ends_with("Input") && n.parent().is_none_or(|p| p.kind() != "invocation_expression" || p.child_by_field_name("function") != Some(n)) {
                let stem = WRAPPER_SUFFIXES.iter().find_map(|s| name.strip_suffix(s).filter(|x| !x.is_empty())).unwrap_or(name);
                if let Some(a) = known.iter().find(|k| squash(k) == squash(stem)).cloned() {
                    out.push(mk(n, a, format!("{}.{name}", text(recv, src)), polled_effects(n, src)));
                }
            }
        }
        "assignment_expression" => {
            let op = n.child_by_field_name("operator").map(|o| text(o, src)).unwrap_or("");
            let Some(left) = n.child_by_field_name("left").filter(|l| l.kind() == "member_access_expression") else { return };
            let ev = f_name(left, src);
            if op != "+=" || !EVENTS.contains(&ev) {
                return;
            }
            let Some(recv) = left.child_by_field_name("expression") else { return };
            let Some(a) = action_from_expr(recv, src, known) else { return };
            let right = n.child_by_field_name("right");
            let effects = match right {
                Some(r) if r.kind() == "lambda_expression" => r.child_by_field_name("body").map(|b| invoked(b, src, 4)).unwrap_or_default(),
                Some(r) if matches!(r.kind(), "identifier" | "member_access_expression") => {
                    vec![if r.kind() == "member_access_expression" { f_name(r, src).to_owned() } else { text(r, src).to_owned() }]
                }
                _ => vec![],
            };
            out.push(mk(n, a, format!("{ev} +="), effects));
        }
        "method_declaration" => {
            // PlayerInput "Send Messages" / "Broadcast Messages": void OnJump(InputValue v)
            let name = decl_name(Some(n), src);
            let Some(stem) = name.strip_prefix("On").filter(|s| s.chars().next().is_some_and(|c| c.is_uppercase())) else { return };
            let params = n.child_by_field_name("parameters").map(|p| text(p, src)).unwrap_or("");
            // InputValue = "Send/Broadcast Messages" (name = action); CallbackContext handlers are
            // free-named Unity Events, so they only count when the name matches an action.
            let message = params.contains("InputValue");
            let callback = params.contains("CallbackContext");
            let matched = known.iter().find(|k| squash(k) == squash(stem)).cloned();
            let action = match matched {
                Some(a) if message || callback || (params.trim() == "()" && src.contains("PlayerInput")) => a,
                None if message => capitalize(stem),
                _ => return,
            };
            let effects = n.child_by_field_name("body").map(|b| invoked(b, src, 4)).unwrap_or_default();
            let class = decl_name(enclosing(n, &["class_declaration", "struct_declaration"]), src);
            out.push(Handler { action, file: file.to_owned(), line: n.start_position().row + 1, class, method: name, how: "PlayerInput message".into(), effects });
        }
        _ => {}
    });
    out
}

fn f_name<'a>(n: Node, src: &'a str) -> &'a str {
    n.child_by_field_name("name").map(|x| text(x, src)).unwrap_or("")
}

// ------------------------------------------------------------------ verbs + ordering

/// (verb, synonyms, teaching rank). `meta` actions (menus, UI) are never taught.
const VERBS: &[(&str, &[&str], usize)] = &[
    ("move", &["move", "walk", "locomotion", "strafe", "movement", "steer"], 0),
    ("look", &["look", "aim", "camera", "turn", "rotate", "lookstick", "view"], 1),
    ("jump", &["jump", "hop", "leap"], 2),
    ("sprint", &["sprint", "run", "boost"], 3),
    ("crouch", &["crouch", "duck", "slide", "prone"], 4),
    ("interact", &["interact", "use", "talk", "pickup", "pick", "grab", "open", "activate", "examine", "action"], 5),
    ("attack", &["attack", "fire", "shoot", "hit", "slash", "strike", "punch", "melee", "swing", "primary"], 6),
    ("block", &["block", "parry", "shield", "guard", "defend"], 7),
    ("dash", &["dash", "dodge", "roll", "evade", "blink"], 8),
    ("reload", &["reload"], 9),
    ("throw", &["throw", "grenade", "toss"], 10),
    ("special", &["special", "ability", "skill", "ultimate", "ult", "power", "spell", "cast", "secondary"], 11),
    ("switch", &["switch", "swap", "next", "previous", "prev", "cycle", "weapon"], 12),
];
const META_WORDS: &[&str] = &[
    "pause", "menu", "cancel", "submit", "navigate", "point", "click", "scroll", "escape", "back", "ui", "debug", "console", "screenshot", "quit", "tracked", "middleclick", "rightclick", "scrollwheel",
];

/// `(verb, rank)` of an action from its name, then its handler/effect names.
pub fn infer_verb(action: &str, map: &str, handlers: &[Handler]) -> (&'static str, usize) {
    let words = split_words(action);
    if map.eq_ignore_ascii_case("ui") || words.iter().any(|w| META_WORDS.contains(&w.as_str())) {
        return ("meta", usize::MAX);
    }
    let pick = |ws: &[String]| VERBS.iter().find(|(_, syn, _)| ws.iter().any(|w| syn.contains(&w.as_str()))).map(|(v, _, r)| (*v, *r));
    if let Some(v) = pick(&words) {
        return v;
    }
    let mut hw: Vec<String> = vec![];
    for h in handlers {
        hw.extend(split_words(&h.method));
        for e in &h.effects {
            hw.extend(split_words(e));
        }
    }
    pick(&hw).unwrap_or(("other", 50))
}

/// Times `text` mentions any of `needles` as a whole word (case-insensitive).
fn mentions(text: &str, needles: &[String]) -> usize {
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    words.iter().filter(|w| needles.iter().any(|n| n == *w)).count()
}

/// Merge definitions and handlers into ordered mechanics.
pub fn build_mechanics(actions: &[ActionInfo], handlers: &[Handler], gdd: Option<&str>) -> Vec<Mechanic> {
    let mut by: BTreeMap<String, Mechanic> = BTreeMap::new();
    let key = |n: &str| squash(n);
    for a in actions {
        let m = by.entry(key(&a.name)).or_insert_with(|| Mechanic {
            action: a.name.clone(),
            map: a.map.clone(),
            verb: String::new(),
            importance: String::new(),
            bindings: BTreeMap::new(),
            handlers: vec![],
            gdd_mentions: 0,
            order: 0,
            sources: vec![],
        });
        if m.map.is_empty() {
            m.map = a.map.clone();
        }
        for b in &a.bindings {
            let list = m.bindings.entry(b.device.clone()).or_default();
            if !list.contains(&b.display) {
                list.push(b.display.clone());
            }
        }
        if !m.sources.contains(&a.source) {
            m.sources.push(a.source.clone());
        }
    }
    for h in handlers {
        let m = by.entry(key(&h.action)).or_insert_with(|| Mechanic {
            action: h.action.clone(),
            map: String::new(),
            verb: String::new(),
            importance: String::new(),
            bindings: BTreeMap::new(),
            handlers: vec![],
            gdd_mentions: 0,
            order: 0,
            sources: vec![],
        });
        if m.handlers.len() < 12 && !m.handlers.iter().any(|x| x.file == h.file && x.line == h.line) {
            m.handlers.push(h.clone());
        }
    }
    let mut list: Vec<(usize, Mechanic)> = by
        .into_values()
        .map(|mut m| {
            let (verb, rank) = infer_verb(&m.action, &m.map, &m.handlers);
            m.verb = verb.to_owned();
            let mut needles = split_words(&m.action);
            needles.push(m.action.to_lowercase());
            if let Some((_, syn, _)) = VERBS.iter().find(|(v, _, _)| *v == verb) {
                needles.extend(syn.iter().map(|s| (*s).to_owned()));
            }
            m.gdd_mentions = gdd.map(|g| mentions(g, &needles)).unwrap_or(0);
            m.importance = if verb == "meta" {
                "meta".into()
            } else if rank <= 6 || m.gdd_mentions >= 2 {
                "essential".into()
            } else {
                "secondary".into()
            };
            (rank, m)
        })
        .collect();
    let imp = |m: &Mechanic| match m.importance.as_str() {
        "essential" => 0,
        "secondary" => 1,
        _ => 2,
    };
    list.sort_by(|(ra, a), (rb, b)| {
        imp(a)
            .cmp(&imp(b))
            .then(ra.cmp(rb))
            .then(b.gdd_mentions.cmp(&a.gdd_mentions))
            .then(b.handlers.len().cmp(&a.handlers.len()))
            .then(a.action.cmp(&b.action))
    });
    list.into_iter()
        .enumerate()
        .map(|(i, (_, mut m))| {
            m.order = i;
            m
        })
        .collect()
}

fn skip_dir(name: &str) -> bool {
    name.starts_with('.') || name.ends_with('~') || matches!(name, "Library" | "Temp" | "Logs" | "obj" | "Build" | "Builds" | "Editor" | "Tests" | "Plugins" | "ThirdParty" | "TextMesh Pro" | "Samples")
}

/// Scan `root/Assets` (action assets + C#) and order the mechanics with `Docs/GDD.md`.
pub fn discover(root: &Path) -> Result<MechanicsReport> {
    let gdd = std::fs::read_to_string(root.join("Docs/GDD.md")).ok();
    let assets = root.join("Assets");
    let mut report = MechanicsReport::default();
    if !assets.is_dir() {
        report.notes.push("no Assets/ folder — open a Unity project".into());
        return Ok(report);
    }
    let mut parser = Parser::new();
    parser.set_language(&tree_sitter_c_sharp::LANGUAGE.into()).context("loading the C# grammar")?;
    let rel = |p: &Path| p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/");
    let mut actions = vec![];
    let mut scripts: Vec<(String, String)> = vec![];
    let walker = walkdir::WalkDir::new(&assets).into_iter().filter_entry(|e| !(e.file_type().is_dir() && e.file_name().to_str().is_some_and(skip_dir)));
    for e in walker.flatten() {
        if !e.file_type().is_file() {
            continue;
        }
        let p = e.path();
        let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("").to_ascii_lowercase();
        if e.metadata().map(|m| m.len()).unwrap_or(0) > MAX_SCRIPT_BYTES {
            continue;
        }
        match ext.as_str() {
            "inputactions" => {
                let r = rel(p);
                match std::fs::read_to_string(p).map_err(anyhow::Error::from).and_then(|t| parse_inputactions(&t, &r)) {
                    Ok(a) => actions.extend(a),
                    Err(err) => report.notes.push(format!("{r}: {err:#}")),
                }
                report.action_assets.push(r);
            }
            "cs" if scripts.len() < MAX_SCRIPTS => {
                if let Ok(t) = std::fs::read_to_string(p) {
                    scripts.push((rel(p), t));
                }
            }
            _ => {}
        }
    }
    for (file, src) in &scripts {
        actions.extend(code_actions(src, file, &mut parser));
    }
    let known: Vec<String> = {
        let mut seen = BTreeSet::new();
        actions.iter().filter(|a| seen.insert(squash(&a.name))).map(|a| a.name.clone()).collect()
    };
    let mut handlers = vec![];
    for (file, src) in &scripts {
        if src.contains("Input") {
            handlers.extend(find_handlers(src, file, &known, &mut parser));
        }
    }
    report.scripts_scanned = scripts.len();
    if scripts.len() >= MAX_SCRIPTS {
        report.notes.push(format!("scanned the first {MAX_SCRIPTS} scripts only"));
    }
    if actions.is_empty() {
        report.notes.push("no Input System actions found (no .inputactions asset and no `new InputAction(…)` in code) — prompts cannot name controls".into());
    }
    report.mechanics = build_mechanics(&actions, &handlers, gdd.as_deref());
    if report.mechanics.iter().any(|m| m.handlers.is_empty() && m.importance != "meta") {
        report.notes.push("some actions are defined but no gameplay script reads them (listed without handlers)".into());
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parser() -> Parser {
        let mut p = Parser::new();
        p.set_language(&tree_sitter_c_sharp::LANGUAGE.into()).unwrap();
        p
    }

    const ACTIONS: &str = r#"{
        "name": "PlayerControls",
        "maps": [
            { "name": "Player", "id": "m1",
              "actions": [
                {"name": "Move", "type": "Value", "id": "a1", "expectedControlType": "Vector2"},
                {"name": "Jump", "type": "Button", "id": "a2"},
                {"name": "Attack", "type": "Button", "id": "a3"},
                {"name": "Pause", "type": "Button", "id": "a4"}
              ],
              "bindings": [
                {"name": "WASD", "id": "b1", "path": "2DVector", "groups": "", "action": "Move", "isComposite": true, "isPartOfComposite": false},
                {"name": "up", "id": "b2", "path": "<Keyboard>/w", "groups": "Keyboard&Mouse", "action": "Move", "isComposite": false, "isPartOfComposite": true},
                {"name": "down", "id": "b3", "path": "<Keyboard>/s", "groups": "Keyboard&Mouse", "action": "Move", "isComposite": false, "isPartOfComposite": true},
                {"name": "left", "id": "b4", "path": "<Keyboard>/a", "groups": "Keyboard&Mouse", "action": "Move", "isComposite": false, "isPartOfComposite": true},
                {"name": "right", "id": "b5", "path": "<Keyboard>/d", "groups": "Keyboard&Mouse", "action": "Move", "isComposite": false, "isPartOfComposite": true},
                {"name": "", "id": "b6", "path": "<Gamepad>/leftStick", "groups": "Gamepad", "action": "Move", "isComposite": false, "isPartOfComposite": false},
                {"name": "", "id": "b7", "path": "<Keyboard>/space", "groups": "Keyboard&Mouse", "action": "Jump", "isComposite": false, "isPartOfComposite": false},
                {"name": "", "id": "b8", "path": "<Gamepad>/buttonSouth", "groups": "Gamepad", "action": "a2", "isComposite": false, "isPartOfComposite": false},
                {"name": "", "id": "b9", "path": "<Mouse>/leftButton", "groups": "Keyboard&Mouse", "action": "Attack", "isComposite": false, "isPartOfComposite": false},
                {"name": "", "id": "b10", "path": "<Gamepad>/rightTrigger", "groups": "Gamepad", "action": "Attack", "isComposite": false, "isPartOfComposite": false},
                {"name": "", "id": "b11", "path": "<Keyboard>/escape", "groups": "Keyboard&Mouse", "action": "Pause", "isComposite": false, "isPartOfComposite": false}
              ]
            },
            { "name": "UI", "id": "m2",
              "actions": [{"name": "Navigate", "type": "PassThrough", "id": "u1"}],
              "bindings": [{"name": "", "id": "u2", "path": "<Gamepad>/dpad", "groups": "", "action": "Navigate", "isComposite": false, "isPartOfComposite": false}]
            }
        ],
        "controlSchemes": []
    }"#;

    #[test]
    fn inputactions_parsing_groups_composites_by_device() {
        let a = parse_inputactions(&format!("\u{feff}{ACTIONS}"), "Assets/Input/Player.inputactions").unwrap();
        let names: Vec<_> = a.iter().map(|x| (x.map.as_str(), x.name.as_str())).collect();
        assert_eq!(names, vec![("Player", "Move"), ("Player", "Jump"), ("Player", "Attack"), ("Player", "Pause"), ("UI", "Navigate")]);
        let mv = &a[0];
        assert_eq!(mv.kind, "Value");
        assert_eq!(mv.bindings.len(), 2, "{:?}", mv.bindings);
        assert_eq!(mv.bindings[0].device, "keyboard");
        assert_eq!(mv.bindings[0].display, "W/S/A/D");
        assert_eq!(mv.bindings[0].path, "<Keyboard>/w|<Keyboard>/s|<Keyboard>/a|<Keyboard>/d");
        assert_eq!(mv.bindings[0].groups, vec!["Keyboard&Mouse"]);
        assert_eq!(mv.bindings[1].device, "gamepad");
        assert_eq!(mv.bindings[1].display, "Left Stick");
        let jump = &a[1];
        assert_eq!(jump.bindings.iter().map(|b| b.display.as_str()).collect::<Vec<_>>(), vec!["Space", "A / ✕"], "binding referenced by action id");
        assert_eq!(a[2].bindings[0].display, "LMB");
        assert!(parse_inputactions("{nope", "x").is_err());
    }

    #[test]
    fn control_labels() {
        assert_eq!(control_display("<Keyboard>/leftShift"), "Left Shift");
        assert_eq!(control_display("<Keyboard>/upArrow"), "Up Arrow");
        assert_eq!(control_display("<Keyboard>/e"), "E");
        assert_eq!(control_display("<Keyboard>/escape"), "Esc");
        assert_eq!(control_display("<Gamepad>/dpad/up"), "D-Pad Up");
        assert_eq!(control_display("<XInputController>/buttonEast"), "B / ○");
        assert_eq!(device_of("<DualSenseGamepadHID>/buttonSouth"), "gamepad");
        assert_eq!(device_of("<Touchscreen>/primaryTouch/tap"), "touch");
        assert_eq!(device_of("<XRController>{LeftHand}/trigger"), "xr");
        assert_eq!(split_words("LookStick"), vec!["look", "stick"]);
        assert_eq!(split_words("HTTPServer2D"), vec!["http", "server", "2", "d"]);
        assert_eq!(split_words("Ability1"), vec!["ability", "1"]);
        assert_eq!(split_words("double_jump"), vec!["double", "jump"]);
    }

    #[test]
    fn code_defined_actions_from_the_starter_input() {
        let kit = studio_templates::starter_kit("core").unwrap();
        let (_, bytes) = kit.files().into_iter().find(|(f, _)| f.ends_with("StarterInput.cs")).unwrap();
        let src = String::from_utf8(bytes.to_vec()).unwrap();
        let a = code_actions(&src, "Assets/_Project/Scripts/Starter/Core/Input/StarterInput.cs", &mut parser());
        let names: Vec<_> = a.iter().map(|x| x.name.as_str()).collect();
        for n in ["Move", "LookStick", "Jump", "Sprint", "Crouch", "Interact", "Pause", "Fire"] {
            assert!(names.contains(&n), "{n} in {names:?}");
        }
        let mv = a.iter().find(|x| x.name == "Move").unwrap();
        assert_eq!(mv.kind, "Value");
        let labels: Vec<_> = mv.bindings.iter().map(|b| b.display.as_str()).collect();
        assert_eq!(labels, vec!["W/S/A/D", "Up Arrow/Down Arrow/Left Arrow/Right Arrow", "Left Stick"], "{:?}", mv.bindings);
        let jump = a.iter().find(|x| x.name == "Jump").unwrap();
        assert_eq!(jump.bindings.iter().map(|b| b.device.as_str()).collect::<Vec<_>>(), vec!["keyboard", "gamepad"]);
        let look = a.iter().find(|x| x.name == "LookStick").unwrap();
        assert_eq!(look.bindings[0].display, "Right Stick");
        assert!(code_actions("class A { void F() { var x = 1; } }", "a.cs", &mut parser()).is_empty());
    }

    const PLAYER: &str = r#"
using UnityEngine;
using UnityEngine.InputSystem;

public class PlayerController : MonoBehaviour
{
    [SerializeField] InputActionReference jumpAction;
    PlayerControls controls;
    PlayerInput playerInput;

    void Awake()
    {
        controls = new PlayerControls();
        controls.Player.Attack.performed += ctx => Swing();
        playerInput.actions["Dash"].started += OnDashStarted;
    }

    void Update()
    {
        Vector2 move = controls.Player.Move.ReadValue<Vector2>();
        Walk(move);
        if (jumpAction.action.WasPressedThisFrame())
        {
            Jump();
            PlayJumpSound();
        }
        if (playerInput.actions.FindAction("Interact").triggered) { Use(); }
        if (StarterInput.CrouchHeld) Crouch();
    }

    void OnSprint(InputValue value) { StartSprint(); }
    void OnDashStarted(InputAction.CallbackContext c) { }
    void Swing() { }
    void Walk(Vector2 v) { }
    void Jump() { }
    void PlayJumpSound() { }
    void Use() { }
    void Crouch() { }
    void StartSprint() { }
}
"#;

    #[test]
    fn handler_discovery_on_fixture_csharp() {
        let known: Vec<String> = ["Move", "Jump", "Attack", "Dash", "Interact", "Crouch", "Sprint"].iter().map(|s| s.to_string()).collect();
        let h = find_handlers(PLAYER, "Assets/Scripts/PlayerController.cs", &known, &mut parser());
        let find = |a: &str| h.iter().filter(|x| x.action == a).collect::<Vec<_>>();
        let jump = find("Jump");
        assert_eq!(jump.len(), 1, "{h:#?}");
        assert_eq!(jump[0].how, "WasPressedThisFrame");
        assert_eq!(jump[0].class, "PlayerController");
        assert_eq!(jump[0].method, "Update");
        assert_eq!(jump[0].effects, vec!["Jump", "PlayJumpSound"]);
        let mv = find("Move");
        assert_eq!(mv[0].how, "ReadValue");
        let atk = find("Attack");
        assert_eq!(atk[0].how, "performed +=");
        assert_eq!(atk[0].effects, vec!["Swing"]);
        assert_eq!(atk[0].method, "Awake");
        let dash = find("Dash");
        assert_eq!(dash[0].how, "started +=");
        assert_eq!(dash[0].effects, vec!["OnDashStarted"]);
        let inter = find("Interact");
        assert_eq!(inter[0].how, "triggered");
        assert_eq!(inter[0].effects, vec!["Use"]);
        let crouch = find("Crouch");
        assert_eq!(crouch[0].how, "StarterInput.CrouchHeld");
        assert_eq!(crouch[0].effects, vec!["Crouch"]);
        let sprint = find("Sprint");
        assert_eq!(sprint[0].how, "PlayerInput message");
        assert_eq!(sprint[0].method, "OnSprint");
        assert_eq!(sprint[0].effects, vec!["StartSprint"]);
        // OnDashStarted has a CallbackContext param but "DashStarted" is not an action → no extra entry
        assert!(h.iter().all(|x| x.action != "DashStarted"), "{h:#?}");
    }

    #[test]
    fn verbs_and_teaching_order_use_the_gdd() {
        let actions = parse_inputactions(ACTIONS, "Assets/Input/Player.inputactions").unwrap();
        let mut extra = actions.clone();
        extra.push(ActionInfo { map: "Player".into(), name: "Fireball".into(), kind: "Button".into(), bindings: vec![], source: "x".into() });
        extra.push(ActionInfo { map: "Player".into(), name: "Emote".into(), kind: "Button".into(), bindings: vec![], source: "x".into() });
        let handlers = vec![Handler { action: "Emote".into(), file: "a.cs".into(), line: 1, class: "P".into(), method: "Update".into(), how: "WasPressedThisFrame".into(), effects: vec!["Wave".into()] }];
        let gdd = "# Game\nThe core loop is to emote at villagers. Emote to make friends; emote again to trade.";
        let m = build_mechanics(&extra, &handlers, Some(gdd));
        let order: Vec<_> = m.iter().map(|x| (x.action.as_str(), x.verb.as_str(), x.importance.as_str())).collect();
        assert_eq!(
            order,
            vec![
                ("Move", "move", "essential"),
                ("Jump", "jump", "essential"),
                ("Attack", "attack", "essential"),
                ("Emote", "other", "essential"),
                ("Fireball", "other", "secondary"),
                ("Navigate", "meta", "meta"),
                ("Pause", "meta", "meta"),
            ],
            "{m:#?}"
        );
        assert_eq!(m[3].gdd_mentions, 3);
        assert_eq!(m[0].bindings["keyboard"], vec!["W/S/A/D"]);
        assert_eq!(m.iter().map(|x| x.order).collect::<Vec<_>>(), (0..7).collect::<Vec<_>>());
        assert_eq!(infer_verb("Primary", "Player", &[]).0, "attack");
        assert_eq!(infer_verb("Ability1", "Player", &[]).0, "special");
        let h = [Handler { action: "X".into(), file: String::new(), line: 0, class: String::new(), method: "Update".into(), how: String::new(), effects: vec!["DoDodgeRoll".into()] }];
        assert_eq!(infer_verb("ButtonB", "Player", &h).0, "dash");
    }

    #[test]
    fn discover_scans_a_project() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        std::fs::create_dir_all(root.join("Assets/Input")).unwrap();
        std::fs::create_dir_all(root.join("Assets/Scripts/Editor")).unwrap();
        std::fs::create_dir_all(root.join("Docs")).unwrap();
        std::fs::write(root.join("Assets/Input/Player.inputactions"), ACTIONS).unwrap();
        std::fs::write(root.join("Assets/Scripts/PlayerController.cs"), PLAYER).unwrap();
        std::fs::write(root.join("Assets/Scripts/Editor/Tool.cs"), "class T { void F() { jumpAction.action.WasPressedThisFrame(); } }").unwrap();
        std::fs::write(root.join("Docs/GDD.md"), "Jump over gaps.").unwrap();
        let r = discover(root).unwrap();
        assert_eq!(r.action_assets, vec!["Assets/Input/Player.inputactions"]);
        assert_eq!(r.scripts_scanned, 1, "Editor folders are skipped");
        let jump = r.mechanics.iter().find(|m| m.action == "Jump").unwrap();
        assert_eq!(jump.handlers.len(), 1);
        assert_eq!(jump.gdd_mentions, 1);
        assert!(r.teachable().all(|m| m.importance != "meta"));
        assert!(r.action_names().contains(&"Pause".to_string()));
        // actions only read in code (Dash, Sprint, …) are still listed
        assert!(r.mechanics.iter().any(|m| m.action == "Dash" && m.bindings.is_empty()));
    }
}
