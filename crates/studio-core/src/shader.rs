//! Shader assistant core: render the embedded HLSL templates (`studio_templates::shaders`),
//! lint any `.shader` source (structure, pragmas, SRP Batcher compatibility) and estimate a
//! per-platform cost budget (texture samples, branches, transcendental math, keyword variants,
//! alpha test, scene colour/depth reads). Static heuristics only — `shader_check` adds the
//! real compiler messages from the Editor when the bridge is online.

use anyhow::{bail, Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShaderKind {
    Unlit,
    Lit,
    Toon,
    Dissolve,
    Outline,
    Water,
    Custom,
}

impl ShaderKind {
    pub const ALL: [ShaderKind; 7] = [ShaderKind::Unlit, ShaderKind::Lit, ShaderKind::Toon, ShaderKind::Dissolve, ShaderKind::Outline, ShaderKind::Water, ShaderKind::Custom];

    pub fn as_str(self) -> &'static str {
        match self {
            ShaderKind::Unlit => "unlit",
            ShaderKind::Lit => "lit",
            ShaderKind::Toon => "toon",
            ShaderKind::Dissolve => "dissolve",
            ShaderKind::Outline => "outline",
            ShaderKind::Water => "water",
            ShaderKind::Custom => "custom",
        }
    }
}

impl std::str::FromStr for ShaderKind {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        ShaderKind::ALL.into_iter().find(|k| k.as_str().eq_ignore_ascii_case(s.trim())).ok_or_else(|| format!("unknown shader kind `{s}` (unlit, lit, toon, dissolve, outline, water, custom)"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Pipeline {
    Urp,
    Builtin,
}

impl Pipeline {
    pub fn as_str(self) -> &'static str {
        match self {
            Pipeline::Urp => "urp",
            Pipeline::Builtin => "builtin",
        }
    }
}

impl std::str::FromStr for Pipeline {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "urp" | "universal" => Ok(Pipeline::Urp),
            "builtin" | "built-in" | "standard" => Ok(Pipeline::Builtin),
            other => Err(format!("unknown pipeline `{other}` (urp, builtin; HDRP is not templated)")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PropType {
    Float,
    Range,
    Int,
    Color,
    Vector,
    Texture,
}

/// One extra material property for a generated shader.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PropSpec {
    /// `_Name` (leading underscore, letters/digits/underscore).
    pub name: String,
    #[serde(rename = "type")]
    pub ty: PropType,
    #[serde(default)]
    pub display: Option<String>,
    /// number (float/range/int), `[r,g,b,a]` or `"#RRGGBB(AA)"` (color), `[x,y,z,w]` (vector),
    /// `white|black|gray|bump|red` (texture).
    #[serde(default)]
    pub default: Option<Value>,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    /// HDR colour picker.
    #[serde(default)]
    pub hdr: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShaderSpec {
    pub name: String,
    pub kind: ShaderKind,
    pub pipeline: Pipeline,
    #[serde(default)]
    pub properties: Vec<PropSpec>,
    /// Agent HLSL: the body of `Modify(inout half4 color, ShadeInput i)`, or of
    /// `half4 Shade(ShadeInput i)` for `custom` (defaults to `return i.baseColor;`).
    #[serde(default)]
    pub hlsl: Option<String>,
}

const MAX_HLSL: usize = 8000;

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).expect("valid regex"))
}

/// `Studio/<name>` — the name materials use with `Shader.Find`.
pub fn shader_path_name(name: &str) -> String {
    format!("Studio/{}", name.trim())
}

/// File stem for `<stem>.shader`: letters, digits and underscores only.
pub fn file_stem(name: &str) -> String {
    let mut out = String::new();
    let mut upper = true;
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(if upper { c.to_ascii_uppercase() } else { c });
            upper = false;
        } else if c == '_' {
            out.push(c);
        } else {
            upper = true;
        }
    }
    if out.is_empty() {
        out.push_str("Shader");
    }
    out
}

fn check_name(name: &str) -> Result<()> {
    let n = name.trim();
    if n.is_empty() || n.len() > 48 {
        bail!("shader name must be 1..=48 characters");
    }
    if !n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '_' | '-' | '/')) || n.starts_with('/') || n.ends_with('/') || n.contains("//") {
        bail!("shader name may only contain letters, digits, spaces, '_', '-' and '/' (sub-menus)");
    }
    Ok(())
}

fn num(v: Option<&Value>, fallback: f64) -> Result<f64> {
    match v {
        None => Ok(fallback),
        Some(v) => v.as_f64().with_context(|| format!("default must be a number, got {v}")),
    }
}

fn fmt_num(f: f64) -> String {
    let s = format!("{f:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-" {
        "0".into()
    } else {
        s.to_string()
    }
}

fn vec4(v: Option<&Value>, fallback: [f64; 4], allow_hex: bool) -> Result<[f64; 4]> {
    let Some(v) = v else { return Ok(fallback) };
    if let (true, Some(s)) = (allow_hex, v.as_str()) {
        let h = s.trim_start_matches('#');
        if !(h.len() == 6 || h.len() == 8) || !h.chars().all(|c| c.is_ascii_hexdigit()) {
            bail!("colour must be \"#RRGGBB\" or \"#RRGGBBAA\", got {s:?}");
        }
        let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).map(|b| b as f64 / 255.0).unwrap_or(1.0);
        return Ok([byte(0), byte(2), byte(4), if h.len() == 8 { byte(6) } else { 1.0 }]);
    }
    let arr = v.as_array().with_context(|| format!("default must be [x, y, z, w], got {v}"))?;
    if arr.is_empty() || arr.len() > 4 {
        bail!("default must have 1..=4 numbers");
    }
    let mut out = fallback;
    for (i, x) in arr.iter().enumerate() {
        out[i] = x.as_f64().context("vector components must be numbers")?;
    }
    Ok(out)
}

/// (Properties line, cbuffer/uniform line, texture declaration lines)
fn prop_lines(p: &PropSpec, pipeline: Pipeline) -> Result<(String, Option<String>, Vec<String>)> {
    if !re(&PROP_NAME, r"^_[A-Za-z][A-Za-z0-9_]{0,40}$").is_match(&p.name) {
        bail!("property name `{}` must look like _MyValue", p.name);
    }
    let display = p.display.clone().unwrap_or_else(|| p.name.trim_start_matches('_').to_string());
    if display.contains('"') || display.contains('\n') || display.len() > 60 {
        bail!("display name for {} must be ≤ 60 chars without quotes", p.name);
    }
    let n = &p.name;
    Ok(match p.ty {
        PropType::Float => (format!("{n} (\"{display}\", Float) = {}", fmt_num(num(p.default.as_ref(), 0.0)?)), Some(format!("float {n};")), vec![]),
        PropType::Range => {
            let (min, max) = (p.min.unwrap_or(0.0), p.max.unwrap_or(1.0));
            if min >= max {
                bail!("{n}: range min must be < max");
            }
            let d = num(p.default.as_ref(), min)?.clamp(min, max);
            (format!("{n} (\"{display}\", Range({}, {})) = {}", fmt_num(min), fmt_num(max), fmt_num(d)), Some(format!("float {n};")), vec![])
        }
        PropType::Int => (format!("{n} (\"{display}\", Integer) = {}", num(p.default.as_ref(), 0.0)?.round() as i64), Some(format!("int {n};")), vec![]),
        PropType::Color => {
            let c = vec4(p.default.as_ref(), [1.0, 1.0, 1.0, 1.0], true)?;
            let attr = if p.hdr { "[HDR] " } else { "" };
            (format!("{attr}{n} (\"{display}\", Color) = ({}, {}, {}, {})", fmt_num(c[0]), fmt_num(c[1]), fmt_num(c[2]), fmt_num(c[3])), Some(format!("half4 {n};")), vec![])
        }
        PropType::Vector => {
            let c = vec4(p.default.as_ref(), [0.0; 4], false)?;
            (format!("{n} (\"{display}\", Vector) = ({}, {}, {}, {})", fmt_num(c[0]), fmt_num(c[1]), fmt_num(c[2]), fmt_num(c[3])), Some(format!("float4 {n};")), vec![])
        }
        PropType::Texture => {
            let d = p.default.as_ref().and_then(Value::as_str).unwrap_or("white");
            if !["white", "black", "gray", "grey", "bump", "red", "linearGrey"].contains(&d) {
                bail!("{n}: texture default must be white, black, gray, bump or red");
            }
            let decl = match pipeline {
                Pipeline::Urp => vec![format!("TEXTURE2D({n});"), format!("SAMPLER(sampler{n});")],
                Pipeline::Builtin => vec![format!("sampler2D {n};")],
            };
            (format!("{n} (\"{display}\", 2D) = \"{d}\" {{}}"), Some(format!("float4 {n}_ST;")), decl)
        }
    })
}

static PROP_NAME: OnceLock<Regex> = OnceLock::new();
static PROP_LINE: OnceLock<Regex> = OnceLock::new();

fn check_hlsl(code: &str) -> Result<()> {
    if code.len() > MAX_HLSL {
        bail!("hlsl is {} chars (max {MAX_HLSL}); keep the hook small or edit the .shader file directly", code.len());
    }
    let stripped = strip_comments(code);
    for bad in ["HLSLPROGRAM", "ENDHLSL", "CGPROGRAM", "ENDCG", "HLSLINCLUDE", "CGINCLUDE", "SubShader", "#include", "#pragma"] {
        if stripped.contains(bad) {
            bail!("hlsl must be a function body; `{bad}` is not allowed there (edit the generated file for structural changes)");
        }
    }
    let (mut depth, mut paren) = (0i64, 0i64);
    for c in stripped.chars() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            '(' => paren += 1,
            ')' => paren -= 1,
            _ => {}
        }
        if depth < 0 || paren < 0 {
            bail!("hlsl has an unbalanced closing bracket");
        }
    }
    if depth != 0 || paren != 0 {
        bail!("hlsl has unbalanced braces or parentheses");
    }
    Ok(())
}

/// Replace whole-line placeholders (`{{KEY}}` / `{{> partial}}`) keeping their indentation.
fn expand_lines(text: &str, f: &dyn Fn(&str) -> Option<Vec<String>>) -> String {
    let mut out = String::with_capacity(text.len() + 512);
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("{{") && t.ends_with("}}") {
            if let Some(block) = f(&t[2..t.len() - 2]) {
                let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
                for l in block {
                    if l.trim().is_empty() {
                        out.push('\n');
                    } else {
                        out.push_str(&indent);
                        out.push_str(&l);
                        out.push('\n');
                    }
                }
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Names declared in a template's `Properties` block.
pub fn declared_properties(src: &str) -> Vec<(String, String)> {
    let stripped = strip_comments(src);
    let Some(block) = properties_block(&stripped) else { return vec![] };
    let line_re = re(&PROP_LINE, r#"^\s*(?:\[[^\]]*\]\s*)*(_?[A-Za-z]\w*)\s*\(\s*"[^"]*"\s*,\s*([A-Za-z0-9]+)"#);
    block.lines().filter_map(|l| line_re.captures(l).map(|c| (c[1].to_string(), c[2].to_string()))).collect()
}

fn properties_block(src: &str) -> Option<&str> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let m = re(&RE, r"\bProperties\s*\{").find(src)?;
    let start = m.end();
    let mut depth = 1;
    for (i, c) in src[start..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&src[start..start + i]);
                }
            }
            _ => {}
        }
    }
    None
}

/// Render a shader from its template. Fails on invalid names/properties/HLSL; the output still
/// goes through [`lint`] before anything writes it.
pub fn render(spec: &ShaderSpec) -> Result<String> {
    check_name(&spec.name)?;
    let pipeline = spec.pipeline.as_str();
    let template = studio_templates::shaders::template(pipeline, spec.kind.as_str()).with_context(|| format!("no {} template for {pipeline}", spec.kind.as_str()))?;
    let builtin_props: BTreeSet<String> = declared_properties(template).into_iter().map(|(n, _)| n).collect();
    if spec.properties.len() > 32 {
        bail!("at most 32 extra properties");
    }
    let (mut props, mut cbuffer, mut textures) = (vec![], vec![], vec![]);
    let mut seen = BTreeSet::new();
    for p in &spec.properties {
        if builtin_props.contains(&p.name) {
            bail!("{} is already defined by the {} template", p.name, spec.kind.as_str());
        }
        if !seen.insert(p.name.clone()) {
            bail!("duplicate property {}", p.name);
        }
        let (prop, cb, tex) = prop_lines(p, spec.pipeline)?;
        props.push(prop);
        cbuffer.extend(cb);
        textures.extend(tex);
    }
    let custom = spec.hlsl.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if let Some(code) = custom {
        check_hlsl(code)?;
    }
    let custom_lines: Vec<String> = match (custom, spec.kind) {
        (Some(code), _) => code.lines().map(String::from).collect(),
        (None, ShaderKind::Custom) => vec!["return i.baseColor;".into()],
        (None, _) => vec!["// e.g. color.rgb += i.baseColor.rgb * 0.1h;".into()],
    };
    let with_partials = expand_lines(template, &|key| {
        let name = key.strip_prefix('>')?.trim();
        studio_templates::shaders::partial(pipeline, name).map(|p| p.lines().map(String::from).collect())
    });
    let body = expand_lines(&with_partials, &|key| match key {
        "PROPERTIES" => Some(props.clone()),
        "CBUFFER" => Some(cbuffer.clone()),
        "TEXTURES" => Some(textures.clone()),
        "CUSTOM" => Some(custom_lines.clone()),
        _ => None,
    });
    let out = body.replace("{{NAME}}", &shader_path_name(&spec.name));
    if out.contains("{{") {
        bail!("template placeholder left unrendered (template bug)");
    }
    Ok(out)
}

// ------------------------------------------------------------------ lint

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Lint {
    pub ok: bool,
    pub pipeline: Option<Pipeline>,
    pub shader_name: Option<String>,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    pub properties: Vec<String>,
    pub passes: usize,
}

/// Comments → spaces (newlines kept so positions stay meaningful); string literals untouched.
pub fn strip_comments(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'"' {
            let start = i;
            i += 1;
            while i < b.len() && b[i] != b'"' && b[i] != b'\n' {
                i += 1;
            }
            i = (i + 1).min(b.len());
            out.push_str(&src[start..i]);
        } else if b[i] == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                out.push(' ');
                i += 1;
            }
        } else if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
            i += 2;
            out.push_str("  ");
            while i < b.len() && !(b[i] == b'*' && b.get(i + 1) == Some(&b'/')) {
                out.push(if b[i] == b'\n' { '\n' } else { ' ' });
                i += 1;
            }
            i = (i + 2).min(b.len());
            out.push_str("  ");
        } else {
            let ch = src[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

#[derive(Debug, Clone)]
struct Block {
    kind: &'static str, // HLSLPROGRAM | CGPROGRAM | HLSLINCLUDE | CGINCLUDE
    body: String,
    line: usize,
}

fn line_of(src: &str, byte: usize) -> usize {
    src[..byte.min(src.len())].matches('\n').count() + 1
}

fn blocks(src: &str, errors: &mut Vec<String>) -> Vec<Block> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let tok = re(&RE, r"\b(HLSLPROGRAM|HLSLINCLUDE|CGPROGRAM|CGINCLUDE|ENDHLSL|ENDCG)\b");
    let mut out = vec![];
    let mut open: Option<(&'static str, usize, usize)> = None;
    for m in tok.find_iter(src) {
        let t = m.as_str();
        let kind: &'static str = match t {
            "HLSLPROGRAM" => "HLSLPROGRAM",
            "HLSLINCLUDE" => "HLSLINCLUDE",
            "CGPROGRAM" => "CGPROGRAM",
            "CGINCLUDE" => "CGINCLUDE",
            "ENDHLSL" => "ENDHLSL",
            _ => "ENDCG",
        };
        match (open, kind) {
            (None, "ENDHLSL" | "ENDCG") => errors.push(format!("line {}: {t} without an opening block", line_of(src, m.start()))),
            (None, k) => open = Some((k, m.end(), m.start())),
            (Some((k, start, at)), "ENDHLSL" | "ENDCG") => {
                let want = if k.starts_with("HLSL") { "ENDHLSL" } else { "ENDCG" };
                if kind != want {
                    errors.push(format!("line {}: {k} closed by {t} (expected {want})", line_of(src, m.start())));
                }
                out.push(Block { kind: k, body: src[start..m.start()].to_string(), line: line_of(src, at) });
                open = None;
            }
            (Some((k, _, _)), _) => {
                errors.push(format!("line {}: {t} inside an unterminated {k}", line_of(src, m.start())));
            }
        }
    }
    if let Some((k, _, at)) = open {
        errors.push(format!("line {}: {k} is never closed", line_of(src, at)));
    }
    out
}

fn defines_fn(code: &str, name: &str) -> bool {
    Regex::new(&format!(r"\b\w+\s+{}\s*\(", regex::escape(name))).map(|r| r.is_match(code)).unwrap_or(false)
}

fn decl_names(code: &str) -> BTreeSet<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    re(&RE, r"\b(?:uniform\s+)?(?:float|half|fixed|real|int|uint|bool)(?:[1-4](?:x[1-4])?)?\s+(_\w+)\s*(?:\[[^\]]*\])?\s*;")
        .captures_iter(code)
        .map(|c| c[1].to_string())
        .collect()
}

fn is_texture_type(t: &str) -> bool {
    matches!(t, "2D" | "3D" | "Cube" | "2DArray" | "CubeArray" | "Any")
}

/// Structural lint of a `.shader` source.
pub fn lint(src: &str) -> Lint {
    let mut l = Lint::default();
    let code = strip_comments(src);
    // brackets (outside string literals)
    let (mut depth, mut line, mut in_str) = (0i64, 1usize, false);
    for c in code.chars() {
        match c {
            '\n' => {
                line += 1;
                in_str = false;
            }
            '"' => in_str = !in_str,
            '{' if !in_str => depth += 1,
            '}' if !in_str => {
                depth -= 1;
                if depth < 0 {
                    l.errors.push(format!("line {line}: unmatched '}}'"));
                    depth = 0;
                }
            }
            _ => {}
        }
    }
    if depth > 0 {
        l.errors.push(format!("{depth} unclosed '{{'"));
    }
    static HEADER: OnceLock<Regex> = OnceLock::new();
    let headers: Vec<String> = re(&HEADER, r#"(?m)^\s*Shader\s+"([^"]*)""#).captures_iter(&code).map(|c| c[1].to_string()).collect();
    match headers.len() {
        0 => l.errors.push("missing `Shader \"Name\"` header".into()),
        1 => l.shader_name = headers.first().cloned(),
        n => l.errors.push(format!("{n} `Shader` headers (expected one)")),
    }
    let is_urp = code.contains("UniversalPipeline") || code.contains("com.unity.render-pipelines.universal");
    let is_builtin = !is_urp && (code.contains("UnityCG.cginc") || code.contains("CGPROGRAM") || code.contains("#pragma surface"));
    l.pipeline = if is_urp { Some(Pipeline::Urp) } else if is_builtin { Some(Pipeline::Builtin) } else { None };
    // properties
    let props = declared_properties(src);
    let mut seen = BTreeSet::new();
    for (n, _) in &props {
        if !seen.insert(n.clone()) {
            l.errors.push(format!("property {n} is declared twice"));
        }
    }
    l.properties = props.iter().map(|(n, _)| n.clone()).collect();
    // program blocks
    let bl = blocks(&code, &mut l.errors);
    let include: String = bl.iter().filter(|b| b.kind.ends_with("INCLUDE")).map(|b| b.body.as_str()).collect::<Vec<_>>().join("\n");
    static PRAGMA: OnceLock<Regex> = OnceLock::new();
    let pragma = re(&PRAGMA, r"(?m)^\s*#pragma\s+(vertex|fragment|surface)\s+(\w+)(?:\s+(\w+))?");
    let programs: Vec<&Block> = bl.iter().filter(|b| b.kind.ends_with("PROGRAM")).collect();
    if programs.is_empty() {
        l.errors.push("no HLSLPROGRAM/CGPROGRAM block".into());
    }
    static PASS: OnceLock<Regex> = OnceLock::new();
    l.passes = re(&PASS, r"\bPass\s*\{").find_iter(&code).count();
    for b in &programs {
        let scope = format!("{include}\n{}", b.body);
        let mut vertex = None;
        let mut fragment = None;
        let mut surface = None;
        for c in pragma.captures_iter(&b.body) {
            match &c[1] {
                "vertex" => vertex = Some(c[2].to_string()),
                "fragment" => fragment = Some(c[2].to_string()),
                _ => surface = Some((c[2].to_string(), c.get(3).map(|m| m.as_str().to_string()))),
            }
        }
        if b.kind == "CGPROGRAM" && is_urp {
            l.warnings.push(format!("line {}: CGPROGRAM in a URP shader — use HLSLPROGRAM (UnityCG.cginc clashes with URP's Core.hlsl)", b.line));
        }
        match surface {
            Some((surf, model)) => {
                l.passes += 2; // forward base + add (plus generated shadow/meta passes)
                if is_urp {
                    l.errors.push(format!("line {}: surface shaders (#pragma surface) are not supported by URP", b.line));
                }
                if !defines_fn(&scope, &surf) {
                    l.errors.push(format!("line {}: surface function `{surf}` is not defined", b.line));
                }
                if let Some(m) = model.filter(|m| !["Standard", "StandardSpecular", "Lambert", "BlinnPhong"].contains(&m.as_str())) {
                    if !defines_fn(&scope, &format!("Lighting{m}")) {
                        l.errors.push(format!("line {}: custom lighting model needs `Lighting{m}(...)`", b.line));
                    }
                }
            }
            None => {
                for (what, f) in [("vertex", &vertex), ("fragment", &fragment)] {
                    match f {
                        None => l.errors.push(format!("line {}: missing `#pragma {what} <function>`", b.line)),
                        Some(name) if !defines_fn(&scope, name) => l.errors.push(format!("line {}: {what} function `{name}` is not defined", b.line)),
                        _ => {}
                    }
                }
            }
        }
        if is_urp && scope.contains("UnityCG.cginc") {
            l.errors.push(format!("line {}: UnityCG.cginc must not be included in a URP shader", b.line));
        }
    }
    // SRP Batcher / uniforms
    let all_code = bl.iter().map(|b| b.body.as_str()).collect::<Vec<_>>().join("\n");
    let declared = decl_names(&all_code);
    if is_urp {
        if !code.contains("\"RenderPipeline\"") {
            l.warnings.push("no \"RenderPipeline\" = \"UniversalPipeline\" SubShader tag".into());
        }
        static CB: OnceLock<Regex> = OnceLock::new();
        let cbs: Vec<String> = re(&CB, r"(?s)CBUFFER_START\s*\(\s*UnityPerMaterial\s*\)(.*?)CBUFFER_END").captures_iter(&all_code).map(|c| c[1].split_whitespace().collect::<Vec<_>>().join(" ")).collect();
        let cb_names: BTreeSet<String> = cbs.iter().flat_map(|c| decl_names(c)).collect();
        if cbs.iter().collect::<BTreeSet<_>>().len() > 1 {
            l.warnings.push("UnityPerMaterial differs between passes — not SRP Batcher compatible (declare it once in HLSLINCLUDE)".into());
        }
        for (n, t) in &props {
            if is_texture_type(t) {
                let tex = Regex::new(&format!(r"TEXTURE(?:2D|3D|CUBE|2D_ARRAY|2D_X)\w*\s*\(\s*{}\s*\)", regex::escape(n))).map(|r| r.is_match(&all_code)).unwrap_or(false);
                if !tex {
                    l.warnings.push(format!("texture property {n} is never declared with TEXTURE2D({n})"));
                }
                let st = format!("{n}_ST");
                let transformed = Regex::new(&format!(r"TRANSFORM_TEX\s*\([^,()]+,\s*{}\s*\)", regex::escape(n))).map(|r| r.is_match(&all_code)).unwrap_or(false);
                if transformed && !cb_names.contains(&st) {
                    l.warnings.push(format!("{st} is used by TRANSFORM_TEX but not in UnityPerMaterial"));
                }
            } else if cbs.is_empty() {
                l.warnings.push(format!("property {n} is not in a UnityPerMaterial CBUFFER — not SRP Batcher compatible"));
            } else if !cb_names.contains(n) {
                l.warnings.push(format!("property {n} is missing from CBUFFER_START(UnityPerMaterial) — not SRP Batcher compatible"));
            }
        }
    } else {
        for (n, t) in &props {
            if !is_texture_type(t) && !declared.contains(n) {
                l.warnings.push(format!("property {n} has no matching shader variable (the material value is ignored)"));
            }
        }
    }
    l.ok = l.errors.is_empty();
    l
}

// ------------------------------------------------------------------ budget

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Mobile,
    Desktop,
}

impl std::str::FromStr for Platform {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "mobile" | "android" | "ios" | "webgl" | "switch" => Ok(Platform::Mobile),
            "desktop" | "pc" | "windows" | "mac" | "macos" | "linux" | "console" => Ok(Platform::Desktop),
            other => Err(format!("unknown platform `{other}` (mobile, desktop)")),
        }
    }
}

struct Limits {
    samples: (usize, usize),
    branches: (usize, usize),
    transcendental: (usize, usize),
    variants: (usize, usize),
}

impl Platform {
    fn limits(self) -> Limits {
        match self {
            Platform::Mobile => Limits { samples: (4, 8), branches: (2, 6), transcendental: (8, 24), variants: (64, 512) },
            Platform::Desktop => Limits { samples: (12, 24), branches: (8, 24), transcendental: (32, 96), variants: (512, 4096) },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformBudget {
    pub platform: Platform,
    pub pass: bool,
    pub failures: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Budget {
    /// Most texture samples in any one program (includes shared HLSLINCLUDE code).
    pub texture_samples: usize,
    pub branches: usize,
    pub loops: usize,
    pub transcendental: usize,
    pub alpha_test: bool,
    pub reads_scene_color: bool,
    pub reads_scene_depth: bool,
    /// Upper-bound estimate of compiled variants (all passes; shader_feature counted unstripped).
    pub variants: usize,
    pub keywords: Vec<String>,
    pub passes: usize,
    pub float_decls: usize,
    pub half_decls: usize,
    pub platforms: Vec<PlatformBudget>,
}

fn count(code: &str, cell: &'static OnceLock<Regex>, pat: &str) -> usize {
    re(cell, pat).find_iter(code).count()
}

static SAMPLES: OnceLock<Regex> = OnceLock::new();
static METHOD_SAMPLES: OnceLock<Regex> = OnceLock::new();
static BRANCHES: OnceLock<Regex> = OnceLock::new();
static LOOPS: OnceLock<Regex> = OnceLock::new();
static TRANS: OnceLock<Regex> = OnceLock::new();
static FLOATS: OnceLock<Regex> = OnceLock::new();
static HALFS: OnceLock<Regex> = OnceLock::new();
static KW: OnceLock<Regex> = OnceLock::new();

fn samples_in(code: &str) -> usize {
    count(code, &SAMPLES, r"\b(?:SAMPLE_TEXTURE2D(?:_X)?(?:_LOD|_BIAS|_GRAD)?|SAMPLE_TEXTURECUBE(?:_LOD)?|SAMPLE_TEXTURE2D_ARRAY(?:_LOD)?|SAMPLE_TEXTURE3D|tex2D(?:lod|bias|grad|proj)?|texCUBE(?:lod)?|tex3D|SampleSceneDepth|SampleSceneColor|SampleSceneNormals|SAMPLE_DEPTH_TEXTURE(?:_PROJ)?)\s*\(")
        + count(code, &METHOD_SAMPLES, r"\.Sample(?:Level|Bias|Grad|Cmp)?\s*\(")
}

/// (variant count, keywords) for the keyword directives in `code`.
fn variants_in(code: &str, keywords: &mut BTreeSet<String>) -> usize {
    let mut total = 1usize;
    for c in re(&KW, r"(?m)^\s*#pragma\s+(multi_compile|shader_feature|dynamic_branch)(\w*)[ \t]*([^\n]*)").captures_iter(code) {
        let directive = &c[1];
        let suffix = &c[2];
        if directive == "dynamic_branch" {
            continue; // no variants
        }
        let n = match (directive, suffix) {
            ("multi_compile", "_fog") => 4,
            ("multi_compile", "_instancing") => 2,
            ("multi_compile", "_fwdbase") => 12,
            ("multi_compile", "_fwdadd") => 5,
            ("multi_compile", "_fwdadd_fullshadows") => 10,
            ("multi_compile", "_shadowcaster") => 2,
            ("multi_compile", "_particles") => 2,
            ("multi_compile", "_lightpass") => 5,
            _ => {
                let toks: Vec<&str> = c[3].split_whitespace().collect();
                for t in &toks {
                    if *t != "_" && !t.chars().all(|c| c == '_') {
                        keywords.insert(t.to_string());
                    }
                }
                match toks.len() {
                    0 => 1,
                    1 => 2, // implicit "off" state (upper bound for multi_compile)
                    n => n,
                }
            }
        };
        total = total.saturating_mul(n);
    }
    total
}

/// Static cost estimate per platform.
pub fn budget(src: &str, platforms: &[Platform]) -> Budget {
    let code = strip_comments(src);
    let mut errs = vec![];
    let bl = blocks(&code, &mut errs);
    let include: String = bl.iter().filter(|b| b.kind.ends_with("INCLUDE")).map(|b| b.body.as_str()).collect::<Vec<_>>().join("\n");
    let mut b = Budget::default();
    let mut keywords = BTreeSet::new();
    let include_variants = variants_in(&include, &mut keywords);
    let programs: Vec<&Block> = bl.iter().filter(|x| x.kind.ends_with("PROGRAM")).collect();
    for p in &programs {
        let scope = format!("{include}\n{}", p.body);
        b.texture_samples = b.texture_samples.max(samples_in(&scope));
        b.branches = b.branches.max(count(&scope, &BRANCHES, r"\bif\s*\("));
        b.loops = b.loops.max(count(&scope, &LOOPS, r"\b(?:for|while)\s*\("));
        b.transcendental = b.transcendental.max(count(&scope, &TRANS, r"\b(?:pow|exp|exp2|log|log2|sin|cos|tan|asin|acos|atan|atan2|sinh|cosh|tanh|sincos)\s*\("));
        let surface = p.body.contains("#pragma surface");
        let mut v = include_variants.saturating_mul(variants_in(&p.body, &mut keywords));
        if surface {
            v = v.saturating_mul(50); // generated forward base/add + shadow/meta variants (estimate)
        }
        b.variants = b.variants.saturating_add(v);
    }
    b.alpha_test = Regex::new(r"\b(?:clip|discard)\b").map(|r| r.is_match(&code)).unwrap_or(false) || code.contains("alphatest:");
    b.reads_scene_color = code.contains("SampleSceneColor") || code.contains("_CameraOpaqueTexture") || code.contains("GrabPass");
    b.reads_scene_depth = code.contains("SampleSceneDepth") || code.contains("_CameraDepthTexture");
    b.passes = re(&PASS2, r"\bPass\s*\{").find_iter(&code).count() + programs.iter().filter(|p| p.body.contains("#pragma surface")).count() * 2;
    b.float_decls = count(&code, &FLOATS, r"\bfloat[1-4]?(?:x[1-4])?\s+\w");
    b.half_decls = count(&code, &HALFS, r"\bhalf[1-4]?(?:x[1-4])?\s+\w");
    b.keywords = keywords.into_iter().collect();
    for &platform in platforms {
        let lim = platform.limits();
        let (mut failures, mut warnings) = (vec![], vec![]);
        let mut check = |what: &str, v: usize, (warn, fail): (usize, usize)| {
            if v > fail {
                failures.push(format!("{what} {v} > {fail}"));
            } else if v > warn {
                warnings.push(format!("{what} {v} > {warn} (recommended)"));
            }
        };
        check("texture samples", b.texture_samples, lim.samples);
        check("dynamic branches", b.branches, lim.branches);
        check("transcendental ops", b.transcendental, lim.transcendental);
        check("variants (estimate)", b.variants, lim.variants);
        if platform == Platform::Mobile {
            if b.alpha_test {
                warnings.push("alpha test (clip/discard) breaks early-Z on tile-based mobile GPUs — prefer alpha blend or keep the area small".into());
            }
            if b.reads_scene_color {
                warnings.push("reads the opaque/grab texture — an extra full-screen copy on mobile".into());
            }
            if b.reads_scene_depth {
                warnings.push("reads the camera depth texture — needs a depth prepass/copy on mobile".into());
            }
            if b.float_decls > b.half_decls * 2 && b.float_decls > 12 {
                warnings.push(format!("{} float vs {} half declarations — use half for colours/normals on mobile", b.float_decls, b.half_decls));
            }
            if b.passes > 3 {
                warnings.push(format!("{} passes — each one redraws the mesh", b.passes));
            }
        }
        b.platforms.push(PlatformBudget { platform, pass: failures.is_empty(), failures, warnings });
    }
    b
}

static PASS2: OnceLock<Regex> = OnceLock::new();

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spec(kind: ShaderKind, pipeline: Pipeline) -> ShaderSpec {
        ShaderSpec { name: "Test Shader".into(), kind, pipeline, properties: vec![], hlsl: None }
    }

    /// `STUDIO_SHADER=urp/dissolve cargo test -p studio-core shader::tests::print_rendered -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn print_rendered() {
        let which = std::env::var("STUDIO_SHADER").unwrap_or_else(|_| "urp/lit".into());
        let (p, k) = which.split_once('/').unwrap();
        println!("{}", render(&spec(k.parse().unwrap(), p.parse().unwrap())).unwrap());
    }

    #[test]
    fn every_template_renders_and_lints_clean() {
        for pipeline in [Pipeline::Urp, Pipeline::Builtin] {
            for kind in ShaderKind::ALL {
                let s = render(&spec(kind, pipeline)).unwrap_or_else(|e| panic!("{kind:?}/{pipeline:?}: {e:#}"));
                assert!(s.contains("Shader \"Studio/Test Shader\""));
                let l = lint(&s);
                assert!(l.ok, "{kind:?}/{pipeline:?}: {:?}\n{s}", l.errors);
                assert!(l.warnings.is_empty(), "{kind:?}/{pipeline:?}: {:?}", l.warnings);
                assert_eq!(l.pipeline, Some(pipeline), "{kind:?}");
                let b = budget(&s, &[Platform::Desktop]);
                assert!(b.platforms[0].pass, "{kind:?}/{pipeline:?} over desktop budget: {:?}", b.platforms);
            }
        }
    }

    #[test]
    fn properties_and_custom_hlsl_are_inserted() {
        let mut s = spec(ShaderKind::Unlit, Pipeline::Urp);
        s.properties = vec![
            PropSpec { name: "_Speed".into(), ty: PropType::Range, display: Some("Scroll Speed".into()), default: Some(json!(2)), min: Some(0.0), max: Some(5.0), hdr: false },
            PropSpec { name: "_Glow".into(), ty: PropType::Color, display: None, default: Some(json!("#FF8000")), min: None, max: None, hdr: true },
            PropSpec { name: "_Mask".into(), ty: PropType::Texture, display: None, default: Some(json!("black")), min: None, max: None, hdr: false },
        ];
        s.hlsl = Some("half m = SAMPLE_TEXTURE2D(_Mask, sampler_Mask, i.uv).r;\ncolor.rgb += _Glow.rgb * m * (0.5h + 0.5h * sin(i.time * _Speed));".into());
        let out = render(&s).unwrap();
        assert!(out.contains("_Speed (\"Scroll Speed\", Range(0, 5)) = 2"));
        assert!(out.contains("[HDR] _Glow (\"Glow\", Color) = (1, 0.502, 0, 1)"));
        assert!(out.contains("_Mask (\"Mask\", 2D) = \"black\" {}"));
        assert!(out.contains("float _Speed;") && out.contains("float4 _Mask_ST;") && out.contains("TEXTURE2D(_Mask);"));
        assert!(out.contains("color.rgb += _Glow.rgb"));
        let l = lint(&out);
        assert!(l.ok && l.warnings.is_empty(), "{l:?}");
        assert_eq!(l.properties.len(), 5);
        // builtin variant uses sampler2D
        s.pipeline = Pipeline::Builtin;
        s.hlsl = None;
        let out = render(&s).unwrap();
        assert!(out.contains("sampler2D _Mask;"));
        assert!(lint(&out).ok);
    }

    #[test]
    fn render_rejects_bad_input() {
        let mut s = spec(ShaderKind::Lit, Pipeline::Urp);
        s.hlsl = Some("} ENDHLSL Pass { HLSLPROGRAM".into());
        assert!(render(&s).is_err(), "structure injection");
        s.hlsl = Some("color.rgb = (1;".into());
        assert!(render(&s).is_err(), "unbalanced");
        s.hlsl = None;
        s.properties = vec![PropSpec { name: "_Smoothness".into(), ty: PropType::Float, display: None, default: None, min: None, max: None, hdr: false }];
        assert!(render(&s).unwrap_err().to_string().contains("already defined"));
        s.properties = vec![PropSpec { name: "bad name".into(), ty: PropType::Float, display: None, default: None, min: None, max: None, hdr: false }];
        assert!(render(&s).is_err());
        s.properties.clear();
        s.name = "../evil".into();
        assert!(render(&s).is_err());
        assert_eq!(file_stem("hero glow-fx"), "HeroGlowFx");
        assert_eq!(shader_path_name("Water/Lake"), "Studio/Water/Lake");
    }

    #[test]
    fn lint_catches_structural_problems() {
        let broken = "Shader \"X\" {\n SubShader { Pass {\n HLSLPROGRAM\n #pragma vertex vert\n float4 vert(float4 p : POSITION) : SV_POSITION { return p; }\n ENDHLSL\n } }\n";
        let l = lint(broken);
        assert!(l.errors.iter().any(|e| e.contains("unclosed")), "{:?}", l.errors);
        assert!(l.errors.iter().any(|e| e.contains("#pragma fragment")), "{:?}", l.errors);
        let urp_surface = "Shader \"X\" { SubShader { Tags { \"RenderPipeline\" = \"UniversalPipeline\" }\nCGPROGRAM\n#pragma surface surf Standard\nvoid surf(Input IN, inout SurfaceOutputStandard o) {}\nENDCG\n} }";
        let l = lint(urp_surface);
        assert!(l.errors.iter().any(|e| e.contains("not supported by URP")));
        assert!(l.warnings.iter().any(|w| w.contains("CGPROGRAM")));
        let no_cbuffer = "Shader \"X\" {\nProperties {\n_Tint (\"Tint\", Color) = (1,1,1,1)\n_Tint (\"Again\", Float) = 0\n}\nSubShader { Tags { \"RenderPipeline\" = \"UniversalPipeline\" } Pass {\nHLSLPROGRAM\n#pragma vertex v\n#pragma fragment f\nhalf4 _Tint;\nfloat4 v(float4 p : POSITION) : SV_POSITION { return p; }\nhalf4 f() : SV_Target { return _Tint; }\nENDHLSL\n} } }";
        let l = lint(no_cbuffer);
        assert!(l.errors.iter().any(|e| e.contains("declared twice")));
        assert!(l.warnings.iter().any(|w| w.contains("SRP Batcher")), "{:?}", l.warnings);
        let unclosed = "Shader \"X\" { SubShader { Pass { HLSLPROGRAM\n#pragma vertex v\n } } }";
        assert!(lint(unclosed).errors.iter().any(|e| e.contains("never closed")));
    }

    #[test]
    fn budget_heuristics() {
        let heavy = format!(
            "Shader \"X\" {{ SubShader {{ Pass {{\nHLSLPROGRAM\n#pragma vertex v\n#pragma fragment f\n#pragma multi_compile _ A B\n#pragma shader_feature C\n#pragma multi_compile_fog\nfloat4 v(float4 p : POSITION) : SV_POSITION {{ return p; }}\nhalf4 f() : SV_Target {{ half4 c = 0; {} if (c.r > 0) {{ clip(c.a); }} return pow(c, 2); }}\nENDHLSL\n}} }} }}",
            "c += SAMPLE_TEXTURE2D(_T, sampler_T, 0); ".repeat(10)
        );
        let b = budget(&heavy, &[Platform::Mobile, Platform::Desktop]);
        assert_eq!(b.texture_samples, 10);
        assert_eq!(b.variants, 3 * 2 * 4);
        assert_eq!(b.keywords, vec!["A", "B", "C"]);
        assert!(b.alpha_test && b.branches == 1 && b.transcendental == 1);
        let mobile = &b.platforms[0];
        assert!(!mobile.pass && mobile.failures.iter().any(|f| f.contains("texture samples 10")));
        assert!(mobile.warnings.iter().any(|w| w.contains("alpha test")));
        assert!(b.platforms[1].pass, "{:?}", b.platforms[1]);
        // the generated water shader reads the depth texture: warned on mobile only
        let water = render(&spec(ShaderKind::Water, Pipeline::Urp)).unwrap();
        let wb = budget(&water, &[Platform::Mobile, Platform::Desktop]);
        assert!(wb.reads_scene_depth);
        assert!(wb.platforms[0].warnings.iter().any(|w| w.contains("depth texture")));
        assert!(!wb.platforms[1].warnings.iter().any(|w| w.contains("depth texture")));
        assert_eq!("android".parse::<Platform>().unwrap(), Platform::Mobile);
    }
}
