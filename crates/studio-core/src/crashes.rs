//! Crash & log ingestion: turn players' logs and crash reports into deduplicated crash groups
//! that become backlog bugs.
//!
//! Inputs (a folder, a `.zip`, or dropped files — never uploaded anywhere):
//! * Unity `Player.log` / `Player-prev.log` / `Editor.log` (and the multiplayer test's
//!   `Logs/Multiplayer/instance-<i>.log`): managed exceptions with their stack frames
//!   (`file:line` when the build had script debugging / the Editor), the engine version and the
//!   build folder (`Mono path[0] = '…/<Product>_Data/Managed'`), plus the native stack trace a
//!   crashing player writes (`========== OUTPUTTING STACK TRACE ==================`).
//! * Windows crash folders (`%TEMP%\<Company>\<Product>\Crashes\Crash_<date>`): `error.log`
//!   (exception code, faulting module + offset, exe path, product version), `Player.log`,
//!   `crash.dmp` (noted, not read — native symbolication is out of scope).
//! * macOS `~/Library/Logs/DiagnosticReports/*.ips` (JSON header line + JSON body) and legacy
//!   `*.crash` text reports for the game binary.
//!
//! Dedupe: one signature per exception type + the top in-project frames (normalised: no
//! parameters, IL offsets, line numbers or lambda ordinals), or per native exception + faulting
//! module/symbol. Re-importing the same file never double-counts (content hash per report).
//! Builds: `build_player` writes `studio-build.json` (commit, branch, version, target, engine)
//! next to the player and records it; a crash links to it exactly (its build folder / a copy in
//! the import) or probably (same platform/engine/version, latest build before the crash).

use crate::db::{now_ms, Db};
use crate::roles::{Role, ALL_ROLES};
use anyhow::{bail, Context, Result};
use regex::Regex;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub const BUILD_INFO_FILE: &str = "studio-build.json";
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
const MAX_FILES: usize = 4000;
const TOP_FRAMES: usize = 3;
pub const SYMBOLICATION_NOTE: &str =
    "Native frames are shown as module + offset/symbol as written by the player — native symbolication is not supported. Open crash.dmp with the build's symbols (Visual Studio / WinDbg, Xcode) for full native stacks.";

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS crash_groups (
    signature TEXT PRIMARY KEY, kind TEXT NOT NULL, title TEXT NOT NULL, exception TEXT NOT NULL,
    message TEXT NOT NULL, frames TEXT NOT NULL, stack TEXT NOT NULL, count INTEGER NOT NULL, hits INTEGER NOT NULL,
    first_ms INTEGER NOT NULL, last_ms INTEGER NOT NULL, platforms TEXT NOT NULL DEFAULT '[]', engine TEXT,
    build_commit TEXT, build_version TEXT, build_match TEXT, suggested_role TEXT NOT NULL, backlog_id INTEGER,
    status TEXT NOT NULL DEFAULT 'open', sources TEXT NOT NULL DEFAULT '[]'
);
CREATE TABLE IF NOT EXISTS crash_reports (
    report_key TEXT PRIMARY KEY, signature TEXT NOT NULL, source TEXT NOT NULL, ts_ms INTEGER NOT NULL,
    platform TEXT NOT NULL, imported_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS crash_builds (
    id INTEGER PRIMARY KEY AUTOINCREMENT, built_ms INTEGER NOT NULL, commit_oid TEXT, branch TEXT, version TEXT,
    target TEXT NOT NULL, product TEXT, engine TEXT, output TEXT NOT NULL
);
"#;

pub fn ensure_schema(db: &Db) -> Result<()> {
    db.with(|c| c.execute_batch(SCHEMA))
}

// ------------------------------------------------------------------ model

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CrashKind {
    Managed,
    Native,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Frame {
    /// Normalised method (`Game.Player.Health.TakeDamage`) or native `module!symbol` / `module+0x…`.
    pub method: String,
    /// Project-relative path (`Assets/…`) when the log had one.
    pub file: Option<String>,
    pub line: Option<u32>,
    pub in_project: bool,
}

/// `studio-build.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildInfo {
    #[serde(default)]
    pub schema: u32,
    pub commit: Option<String>,
    pub branch: Option<String>,
    pub version: Option<String>,
    pub target: String,
    pub product: Option<String>,
    pub company: Option<String>,
    pub engine: Option<String>,
    /// RFC 3339.
    pub built_at: String,
    /// Player path relative to the project (or absolute when outside it).
    pub output: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CrashReport {
    pub kind: CrashKind,
    /// Exception type (`NullReferenceException`) or native exception (`EXC_BAD_ACCESS (SIGSEGV)`, `Access Violation (0xc0000005)`).
    pub exception: String,
    pub message: String,
    pub frames: Vec<Frame>,
    /// Native: faulting module and offset.
    pub module: Option<String>,
    pub offset: Option<String>,
    pub platform: String,
    pub engine: Option<String>,
    pub app_version: Option<String>,
    pub product: Option<String>,
    pub ts_ms: i64,
    /// Times this exception appeared in the same log.
    pub occurrences: u32,
    /// Folder of the player that crashed, when the log names it.
    pub build_dir: Option<PathBuf>,
    pub build_info: Option<BuildInfo>,
    pub source: String,
    pub content_key: String,
    pub has_dump: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrashGroup {
    pub signature: String,
    pub kind: CrashKind,
    pub title: String,
    pub exception: String,
    pub message: String,
    pub frames: Vec<Frame>,
    pub stack: String,
    /// Distinct reports (logs / crash folders).
    pub count: i64,
    /// Total occurrences including repeats inside one log.
    pub hits: i64,
    pub first_ms: i64,
    pub last_ms: i64,
    pub platforms: Vec<String>,
    pub engine: Option<String>,
    pub build_commit: Option<String>,
    pub build_version: Option<String>,
    /// `exact` | `probable`.
    pub build_match: Option<String>,
    pub suggested_role: Role,
    pub backlog_id: Option<i64>,
    /// `open` | `filed` | `ignored`.
    pub status: String,
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportSummary {
    pub files: usize,
    pub reports: usize,
    pub new_reports: usize,
    pub duplicates: usize,
    pub groups: Vec<String>,
    pub dumps: usize,
    pub skipped: Vec<String>,
}

/// Game identity from `ProjectSettings/ProjectSettings.asset` (filters other apps' reports).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProductFilter {
    pub product: Option<String>,
    pub company: Option<String>,
    pub bundle_id: Option<String>,
    pub version: Option<String>,
    pub engine: Option<String>,
}

impl ProductFilter {
    pub fn from_project(root: &Path) -> Self {
        let ps = std::fs::read_to_string(root.join("ProjectSettings/ProjectSettings.asset")).unwrap_or_default();
        let field = |k: &str| {
            ps.lines()
                .find_map(|l| l.trim_start().strip_prefix(k))
                .map(|v| v.trim().trim_matches('\'').trim_matches('"').to_owned())
                .filter(|v| !v.is_empty())
        };
        // applicationIdentifier:\n    Standalone: com.Company.Product
        let mut bundle_id = None;
        let mut in_ids = false;
        for l in ps.lines() {
            if l.trim_start().starts_with("applicationIdentifier:") {
                in_ids = true;
                continue;
            }
            if in_ids {
                let t = l.trim();
                if let Some(v) = t.strip_prefix("Standalone:") {
                    bundle_id = Some(v.trim().to_owned()).filter(|v| !v.is_empty());
                    break;
                }
                if !l.starts_with("    ") {
                    in_ids = false;
                }
            }
        }
        let pv = std::fs::read_to_string(root.join("ProjectSettings/ProjectVersion.txt")).unwrap_or_default();
        Self {
            product: field("productName:"),
            company: field("companyName:"),
            bundle_id,
            version: field("bundleVersion:"),
            engine: pv.lines().find_map(|l| l.strip_prefix("m_EditorVersion:")).map(|v| v.trim().to_owned()),
        }
    }

    fn matches_app(&self, name: Option<&str>, bundle: Option<&str>, uses_unity: bool) -> bool {
        let eq = |a: Option<&str>, b: Option<&String>| matches!((a, b), (Some(a), Some(b)) if a.eq_ignore_ascii_case(b));
        if eq(name, self.product.as_ref()) || eq(bundle, self.bundle_id.as_ref()) {
            return true;
        }
        self.product.is_none() && self.bundle_id.is_none() && uses_unity
    }
}

// ------------------------------------------------------------------ normalisation

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).expect("valid regex"))
}

const NOT_PROJECT: &[&str] = &[
    "UnityEngine.", "UnityEditor.", "Unity.", "System.", "Mono.", "Microsoft.", "TMPro.", "Cysharp.", "VContainer.",
    "Newtonsoft.", "DG.Tweening.", "Cinemachine.", "NUnit.", "UnityEngineInternal.",
];

/// `Game.Player.Health.TakeDamage (System.Int32 amount)` → `Game.Player.Health.TakeDamage`; also
/// Unity's `Game.Player.Health:TakeDamage(int)` form; lambda / iterator ordinals are dropped.
pub fn normalize_method(raw: &str) -> String {
    static ORD: OnceLock<Regex> = OnceLock::new();
    let head = raw.trim().trim_start_matches("at ").trim();
    let head = head.split(" (").next().unwrap_or(head);
    let head = head.split('(').next().unwrap_or(head).trim();
    let head = head.replace(':', ".").replace("..", ".");
    let head = re(&ORD, r"(DisplayClass|b__|d__|c__Iterator)\d+(_\d+)?").replace_all(&head, "$1");
    head.replace(['`'], "").trim_end_matches('.').to_owned()
}

/// `C:\Projects\Game\Assets\_Project\Scripts\A.cs` → `Assets/_Project/Scripts/A.cs`.
pub fn project_relative(path: &str) -> Option<String> {
    let p = path.trim().replace('\\', "/");
    if p.starts_with("Assets/") {
        return Some(p);
    }
    p.find("/Assets/").map(|i| p[i + 1..].to_owned())
}

fn in_project(method: &str, file: Option<&str>) -> bool {
    match file {
        Some(f) => f.starts_with("Assets/") && !f.starts_with("Assets/Plugins/") && !f.starts_with("Assets/ThirdParty/"),
        None => !method.is_empty() && !NOT_PROJECT.iter().any(|p| method.starts_with(p)) && !method.starts_with('<') && method.contains('.'),
    }
}

/// One managed stack line in any of Unity's formats; `None` for non-frame lines.
pub fn parse_managed_frame(line: &str) -> Option<Frame> {
    static AT_FILE: OnceLock<Regex> = OnceLock::new();
    static AT_PAREN: OnceLock<Regex> = OnceLock::new();
    static COLON: OnceLock<Regex> = OnceLock::new();
    let l = line.trim_end();
    let t = l.trim_start();
    if t.is_empty() || t.starts_with("(Filename:") || t.starts_with("Rethrow as") {
        return None;
    }
    // `  at A.B.C (args) [0x0001e] in C:\path\File.cs:42` / `in <hash>:0`
    if let Some(c) = re(&AT_FILE, r"^at\s+(.+?)\s*(?:\[0x[0-9a-fA-F]+\])?\s+in\s+(.+?):(\d+)\s*$").captures(t) {
        let method = normalize_method(&c[1]);
        let loc = c[2].trim();
        let file = if loc.starts_with('<') { None } else { project_relative(loc) };
        let line_no = c[3].parse().ok().filter(|n| *n > 0 && file.is_some());
        return Some(Frame { in_project: in_project(&method, file.as_deref()), method, file, line: line_no });
    }
    if let Some(rest) = t.strip_prefix("at ") {
        let method = normalize_method(rest);
        if method.contains('.') {
            return Some(Frame { in_project: in_project(&method, None), method, file: None, line: None });
        }
    }
    // `A.B.C (args) (at Assets/File.cs:42)`
    if let Some(c) = re(&AT_PAREN, r"^(.+?)\s*\(at\s+(.+?):(\d+)\)\s*$").captures(t) {
        let method = normalize_method(&c[1]);
        let file = project_relative(&c[2]);
        return Some(Frame { in_project: in_project(&method, file.as_deref()), method, line: c[3].parse().ok(), file });
    }
    // `UnityEngine.Debug:LogException(Exception)` / `Game.Player:Update()`
    if re(&COLON, r"^[A-Za-z_][\w.`<>+]*:[A-Za-z_<][\w<>`]*\s*\(.*\)\s*$").is_match(t) {
        let method = normalize_method(t);
        return Some(Frame { in_project: in_project(&method, None), method, file: None, line: None });
    }
    None
}

/// Exception header line: `NullReferenceException: Object reference not set…`.
fn exception_header(line: &str) -> Option<(String, String)> {
    static H: OnceLock<Regex> = OnceLock::new();
    let c = re(&H, r"^([A-Za-z_][\w.`+]*Exception)(?::\s?(.*))?$").captures(line.trim_end())?;
    Some((c[1].to_owned(), c.get(2).map(|m| m.as_str().trim().to_owned()).unwrap_or_default()))
}

fn short_type(t: &str) -> &str {
    t.rsplit('.').next().unwrap_or(t)
}

/// Dedupe key for a report (stable across builds for managed exceptions).
pub fn signature(r: &CrashReport) -> String {
    let top: Vec<&str> = {
        let proj: Vec<&str> = r.frames.iter().filter(|f| f.in_project).map(|f| f.method.as_str()).take(TOP_FRAMES).collect();
        if proj.is_empty() {
            r.frames.iter().map(|f| f.method.as_str()).take(TOP_FRAMES).collect()
        } else {
            proj
        }
    };
    let text = match r.kind {
        CrashKind::Managed => format!("managed|{}|{}", short_type(&r.exception), top.join("|")),
        CrashKind::Native => {
            let where_ = if top.is_empty() {
                format!("{}+{}", r.module.as_deref().unwrap_or("?"), r.offset.as_deref().unwrap_or("?"))
            } else {
                top.join("|")
            };
            format!("native|{}|{}", r.exception, where_)
        }
    };
    let h = Sha256::digest(text.as_bytes());
    format!("{}-{}", if r.kind == CrashKind::Managed { "m" } else { "n" }, hex(&h[..8]))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn title(r: &CrashReport) -> String {
    let at = r.frames.iter().find(|f| f.in_project).or_else(|| r.frames.first()).map(|f| f.method.clone());
    match r.kind {
        CrashKind::Managed => match at {
            Some(m) => format!("{} in {m}", short_type(&r.exception)),
            None => short_type(&r.exception).to_owned(),
        },
        CrashKind::Native => format!("{} in {}", r.exception, at.or_else(|| r.module.clone()).unwrap_or_else(|| "native code".into())),
    }
}

fn stack_text(r: &CrashReport) -> String {
    let mut s = String::new();
    for f in &r.frames {
        s.push_str(&f.method);
        if let Some(file) = &f.file {
            s.push_str(&format!(" ({file}{})", f.line.map(|l| format!(":{l}")).unwrap_or_default()));
        }
        s.push('\n');
    }
    s
}

// ------------------------------------------------------------------ parsers

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LogHeader {
    pub engine: Option<String>,
    pub build_dir: Option<PathBuf>,
    pub platform: String,
    pub product: Option<String>,
}

fn log_header(text: &str) -> LogHeader {
    let mut h = LogHeader { platform: "unknown".into(), ..Default::default() };
    for l in text.lines().take(400) {
        if let Some(v) = l.strip_prefix("Initialize engine version:") {
            h.engine = v.split_whitespace().next().map(str::to_owned);
        }
        if let Some(rest) = l.strip_prefix("Mono path[0] = '") {
            let p = rest.trim_end_matches('\'').replace('\\', "/");
            if let Some(i) = p.find(".app/Contents/") {
                let app = &p[..i + 4];
                h.platform = "macos".into();
                h.product = Path::new(app).file_stem().and_then(|s| s.to_str()).map(str::to_owned);
                h.build_dir = Path::new(app).parent().map(Path::to_path_buf);
            } else if let Some(i) = p.find("_Data/Managed") {
                let data = &p[..i];
                let dir = Path::new(data).parent().map(Path::to_path_buf);
                h.product = Path::new(data).file_name().and_then(|s| s.to_str()).map(str::to_owned);
                h.platform = if p.as_bytes().get(1) == Some(&b':') { "windows".into() } else { "linux".into() };
                h.build_dir = dir;
            }
        }
        if h.engine.is_some() && h.build_dir.is_some() {
            break;
        }
    }
    if h.platform == "unknown" && text.contains("Unity Editor version:") {
        h.platform = "editor".into();
    }
    h
}

/// Managed exceptions (+ the native crash section, unless `skip_native`) from a Player/Editor log.
pub fn parse_unity_log(text: &str, source: &str, ts_ms: i64, skip_native: bool) -> Vec<CrashReport> {
    let header = log_header(text);
    let key = content_key(text.as_bytes());
    let mk = |kind, exception: String, message: String, frames: Vec<Frame>| CrashReport {
        kind,
        exception,
        message,
        frames,
        module: None,
        offset: None,
        platform: header.platform.clone(),
        engine: header.engine.clone(),
        app_version: None,
        product: header.product.clone(),
        ts_ms,
        occurrences: 1,
        build_dir: header.build_dir.clone(),
        build_info: None,
        source: source.to_owned(),
        content_key: key.clone(),
        has_dump: false,
    };
    let lines: Vec<&str> = text.lines().collect();
    let mut by_sig: BTreeMap<String, CrashReport> = BTreeMap::new();
    let mut i = 0;
    while i < lines.len() {
        if let Some((ty, msg)) = exception_header(lines[i]) {
            let mut frames = vec![];
            let mut j = i + 1;
            while j < lines.len() {
                match parse_managed_frame(lines[j]) {
                    Some(f) => frames.push(f),
                    None if lines[j].trim_start().starts_with("Rethrow as") => {}
                    None => break,
                }
                j += 1;
            }
            if !frames.is_empty() {
                let r = mk(CrashKind::Managed, ty, msg, frames);
                let sig = signature(&r);
                by_sig.entry(sig).and_modify(|e| e.occurrences += 1).or_insert(r);
                i = j;
                continue;
            }
        }
        i += 1;
    }
    if !skip_native {
        if let Some(n) = native_from_player_log(text) {
            let mut r = mk(CrashKind::Native, n.0, n.1, n.2);
            r.module = n.3;
            r.offset = n.4;
            by_sig.insert(signature(&r), r);
        }
    }
    by_sig.into_values().collect()
}

type NativeParts = (String, String, Vec<Frame>, Option<String>, Option<String>);

fn native_frames(text: &str) -> Vec<Frame> {
    static WIN: OnceLock<Regex> = OnceLock::new();
    static NIX: OnceLock<Regex> = OnceLock::new();
    let Some(start) = text.find("========== OUTPUTTING STACK TRACE ==================") else { return vec![] };
    let body = &text[start..];
    let end = body.find("========== END OF STACKTRACE ===========").unwrap_or(body.len());
    let mut out = vec![];
    for l in body[..end].lines().skip(1) {
        // 0x00007FFB1C2D3E4F (UnityPlayer) [C:\…\Foo.cpp:123] Foo::Bar
        if let Some(c) = re(&WIN, r"^0x[0-9A-Fa-f]+ \(([^)]+)\)\s*(?:\[[^\]]*\]\s*)?(.*)$").captures(l.trim()) {
            let sym = c[2].trim();
            let method = if sym.is_empty() || sym.contains("not available") { c[1].to_owned() } else { format!("{}!{}", &c[1], sym) };
            out.push(Frame { method, file: None, line: None, in_project: c[1].eq_ignore_ascii_case("GameAssembly") });
        } else if let Some(c) = re(&NIX, r"^#\d+\s+0x[0-9a-fA-F]+\s+in\s+(.+)$").captures(l.trim()) {
            out.push(Frame { method: c[1].trim().to_owned(), file: None, line: None, in_project: false });
        }
    }
    out
}

fn native_from_player_log(text: &str) -> Option<NativeParts> {
    static CAUSED: OnceLock<Regex> = OnceLock::new();
    static MODULE: OnceLock<Regex> = OnceLock::new();
    let crashed = text.contains("Crash!!!") || text.contains("========== OUTPUTTING STACK TRACE") || text.contains("Received signal SIG");
    if !crashed {
        return None;
    }
    let mut exception = None;
    let mut module = None;
    let mut offset = None;
    for l in text.lines() {
        if let Some(c) = re(&CAUSED, r"^(\S+) caused an? (.+?) \((0x[0-9a-fA-F]+)\)").captures(l.trim()) {
            exception = Some(format!("{} ({})", &c[2], &c[3]));
            module = Some(c[1].to_owned());
        }
        if let Some(c) = re(&MODULE, r"^in module (\S+) at [0-9a-fA-F]{4}:([0-9a-fA-F]+)").captures(l.trim()) {
            module = Some(c[1].to_owned());
            offset = Some(c[2].to_lowercase());
        }
        if exception.is_none() {
            if let Some(sig) = l.trim().strip_prefix("Received signal ") {
                exception = Some(sig.trim().to_owned());
            }
        }
    }
    let frames = native_frames(text);
    Some((exception.unwrap_or_else(|| "native crash".into()), String::new(), frames, module, offset))
}

/// Windows crash folder `error.log`.
pub fn parse_error_log(text: &str, source: &str, folder_ts: Option<i64>, fallback_ts: i64) -> Option<CrashReport> {
    static CAUSED: OnceLock<Regex> = OnceLock::new();
    static MODULE: OnceLock<Regex> = OnceLock::new();
    static EXE: OnceLock<Regex> = OnceLock::new();
    let lines: Vec<&str> = text.lines().map(|l| l.trim_end_matches('\r')).collect();
    let mut r = CrashReport {
        kind: CrashKind::Native,
        exception: String::new(),
        message: String::new(),
        frames: vec![],
        module: None,
        offset: None,
        platform: "windows".into(),
        engine: None,
        app_version: None,
        product: None,
        ts_ms: folder_ts.unwrap_or(fallback_ts),
        occurrences: 1,
        build_dir: None,
        build_info: None,
        source: source.to_owned(),
        content_key: content_key(text.as_bytes()),
        has_dump: false,
    };
    if let Some(first) = lines.iter().find(|l| !l.trim().is_empty()) {
        if let Some((p, _company)) = first.split_once(" by ") {
            r.product = Some(p.trim().to_owned());
        }
    }
    for l in &lines {
        let t = l.trim();
        if let Some(v) = t.strip_prefix("Version:") {
            let v = v.trim();
            if r.app_version.is_none() && !v.is_empty() {
                r.app_version = Some(v.split_whitespace().next().unwrap_or(v).to_owned());
            }
        }
        if let Some(v) = t.strip_prefix("Unity Player [version: Unity ") {
            r.engine = v.split(['_', ']']).next().map(str::to_owned);
        }
        if let Some(c) = re(&CAUSED, r"^(\S+) caused an? (.+?) \((0x[0-9a-fA-F]+)\)").captures(t) {
            r.exception = format!("{} ({})", &c[2], &c[3]);
            r.module = Some(c[1].to_owned());
        }
        if let Some(c) = re(&MODULE, r"^in module (\S+) at [0-9a-fA-F]{4}:([0-9a-fA-F]+)").captures(t) {
            r.module = Some(c[1].to_owned());
            r.offset = Some(c[2].to_lowercase());
        }
        if let Some(v) = t.strip_prefix("Error occurred at ") {
            if let Some(ts) = parse_civil_ms("%Y-%m-%d_%H%M%S", v.trim_end_matches('.')) {
                if folder_ts.is_none() {
                    r.ts_ms = ts;
                }
            }
        }
        if let Some(c) = re(&EXE, r"^(.+\.exe), run by .*$").captures(t) {
            let p = c[1].replace('\\', "/");
            r.build_dir = Path::new(&p).parent().map(Path::to_path_buf);
        }
    }
    if r.exception.is_empty() {
        return None;
    }
    Some(r)
}

/// macOS `.ips` (JSON header line + JSON body, macOS 12+).
pub fn parse_ips(text: &str, source: &str, filter: &ProductFilter) -> Result<Option<CrashReport>> {
    let (head, body) = text.split_once('\n').context("not an .ips report")?;
    let header: Value = serde_json::from_str(head.trim()).context(".ips header is not JSON")?;
    let body: Value = serde_json::from_str(body.trim()).context(".ips body is not JSON")?;
    let images: Vec<String> = body["usedImages"].as_array().map(|a| a.iter().map(|i| i["name"].as_str().unwrap_or("?").to_owned()).collect()).unwrap_or_default();
    let uses_unity = images.iter().any(|n| n.starts_with("UnityPlayer"));
    let name = body["procName"].as_str().or_else(|| header["app_name"].as_str());
    let bundle = body.pointer("/bundleInfo/CFBundleIdentifier").and_then(Value::as_str).or_else(|| header["bundleID"].as_str());
    if !filter.matches_app(name, bundle, uses_unity) {
        return Ok(None);
    }
    let exc = &body["exception"];
    let exception = match (exc["type"].as_str(), exc["signal"].as_str()) {
        (Some(t), Some(s)) => format!("{t} ({s})"),
        (Some(t), None) => t.to_owned(),
        _ => "crash".into(),
    };
    let ft = body["faultingThread"].as_u64().unwrap_or(0) as usize;
    let mut frames = vec![];
    if let Some(fr) = body["threads"].get(ft).and_then(|t| t["frames"].as_array()) {
        for f in fr.iter().take(32) {
            let img = f["imageIndex"].as_u64().and_then(|i| images.get(i as usize)).cloned().unwrap_or_else(|| "?".into());
            let method = match f["symbol"].as_str() {
                Some(s) => format!("{img}!{s}"),
                None => format!("{img}+0x{:x}", f["imageOffset"].as_u64().unwrap_or(0)),
            };
            let game = name.is_some_and(|n| img == n) || img.starts_with("GameAssembly");
            frames.push(Frame { method, file: None, line: None, in_project: game });
        }
    }
    let ts = body["captureTime"].as_str().or_else(|| header["timestamp"].as_str()).and_then(|t| parse_ts_ms("%Y-%m-%d %H:%M:%S%.f %z", t)).unwrap_or_else(now_ms);
    let proc_path = body["procPath"].as_str().unwrap_or("");
    let build_dir = proc_path.find(".app/").and_then(|i| Path::new(&proc_path[..i + 4]).parent().map(Path::to_path_buf));
    Ok(Some(CrashReport {
        kind: CrashKind::Native,
        exception,
        message: exc["subtype"].as_str().unwrap_or("").to_owned(),
        module: frames.first().map(|f| f.method.split(['!', '+']).next().unwrap_or("").to_owned()),
        offset: None,
        frames,
        platform: "macos".into(),
        engine: None,
        app_version: body.pointer("/bundleInfo/CFBundleShortVersionString").and_then(Value::as_str).or_else(|| header["app_version"].as_str()).map(str::to_owned),
        product: name.map(str::to_owned),
        ts_ms: ts,
        occurrences: 1,
        build_dir,
        build_info: None,
        source: source.to_owned(),
        content_key: content_key(text.as_bytes()),
        has_dump: false,
    }))
}

/// Legacy macOS `.crash` text report.
pub fn parse_mac_crash(text: &str, source: &str, filter: &ProductFilter) -> Option<CrashReport> {
    static FRAME: OnceLock<Regex> = OnceLock::new();
    let field = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)).map(|v| v.trim().to_owned());
    let process = field("Process:").map(|p| p.split(" [").next().unwrap_or(&p).trim().to_owned());
    let bundle = field("Identifier:");
    let uses_unity = text.contains("UnityPlayer");
    if !filter.matches_app(process.as_deref(), bundle.as_deref(), uses_unity) {
        return None;
    }
    let exception = field("Exception Type:")?;
    let mut frames = vec![];
    let mut in_crashed = false;
    for l in text.lines() {
        if l.starts_with("Thread ") && l.contains("Crashed") {
            in_crashed = true;
            continue;
        }
        if in_crashed {
            match re(&FRAME, r"^\d+\s+(\S+)\s+0x[0-9a-fA-F]+\s+(.+)$").captures(l.trim()) {
                Some(c) => {
                    let sym = c[2].trim();
                    let sym = sym.rsplit_once(" + ").map(|(s, _)| s).unwrap_or(sym);
                    let method = if sym.starts_with("0x") { c[1].to_owned() } else { format!("{}!{sym}", &c[1]) };
                    let game = process.as_deref().is_some_and(|p| &c[1] == p) || c[1].starts_with("GameAssembly");
                    frames.push(Frame { method, file: None, line: None, in_project: game });
                }
                None => break,
            }
        }
    }
    let path = field("Path:").unwrap_or_default();
    Some(CrashReport {
        kind: CrashKind::Native,
        exception,
        message: field("Exception Codes:").unwrap_or_default(),
        module: frames.first().map(|f| f.method.split('!').next().unwrap_or("").to_owned()),
        offset: None,
        frames,
        platform: "macos".into(),
        engine: None,
        app_version: field("Version:").map(|v| v.split_whitespace().next().unwrap_or(&v).to_owned()),
        product: process,
        ts_ms: field("Date/Time:").and_then(|t| parse_ts_ms("%Y-%m-%d %H:%M:%S%.f %z", &t)).unwrap_or_else(now_ms),
        occurrences: 1,
        build_dir: path.find(".app/").and_then(|i| Path::new(&path[..i + 4]).parent().map(Path::to_path_buf)),
        build_info: None,
        source: source.to_owned(),
        content_key: content_key(text.as_bytes()),
        has_dump: false,
    })
}

fn parse_ts_ms(fmt: &str, s: &str) -> Option<i64> {
    jiff::Timestamp::strptime(fmt, s.trim()).ok().map(|t| t.as_millisecond())
}

fn parse_civil_ms(fmt: &str, s: &str) -> Option<i64> {
    let dt = jiff::civil::DateTime::strptime(fmt, s.trim()).ok()?;
    dt.to_zoned_datetime(jiff::tz::TimeZone::UTC).ok().map(|z| z.timestamp().as_millisecond())
}

fn fmt_utc(ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms).map(|t| t.strftime("%Y-%m-%d %H:%M UTC").to_string()).unwrap_or_else(|_| ms.to_string())
}

fn content_key(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes)[..16])
}

// ------------------------------------------------------------------ collecting files

/// A candidate file from a folder, zip or drop.
#[derive(Debug, Clone)]
pub struct SourceFile {
    /// Display name (`Crash_2026-12-11_101200123/error.log`, `logs.zip!Player.log`).
    pub name: String,
    /// Folder (or zip folder) it came from: files of one crash folder are parsed together.
    pub group: String,
    pub bytes: Vec<u8>,
    pub mtime_ms: Option<i64>,
}

fn wanted(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.ends_with(".log") || n.ends_with(".ips") || n.ends_with(".crash") || n == BUILD_INFO_FILE || n == "crash.dmp"
}

fn mtime_ms(p: &Path) -> Option<i64> {
    let t = std::fs::metadata(p).ok()?.modified().ok()?;
    jiff::Timestamp::try_from(t).ok().map(|t| t.as_millisecond())
}

/// Gather log/crash files from folders (recursive), `.zip` archives (one level) and files.
/// Big files are skipped (64 MB each, 512 MB total); `crash.dmp` is only noted.
pub fn collect_sources(paths: &[PathBuf]) -> Result<(Vec<SourceFile>, Vec<String>)> {
    fn add_file(p: &Path, base: &Path, out: &mut Vec<SourceFile>, skipped: &mut Vec<String>, total: &mut u64) -> Result<()> {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_owned();
        if name.to_ascii_lowercase().ends_with(".zip") {
            return collect_zip(p, out, skipped, total);
        }
        if !wanted(&name) {
            return Ok(());
        }
        let rel = p.strip_prefix(base).unwrap_or(p).to_string_lossy().replace('\\', "/");
        let group = p.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
        if name.eq_ignore_ascii_case("crash.dmp") {
            out.push(SourceFile { name: rel, group, bytes: vec![], mtime_ms: mtime_ms(p) });
            return Ok(());
        }
        let len = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        if len > MAX_FILE_BYTES || *total + len > MAX_TOTAL_BYTES {
            skipped.push(format!("{rel}: too large ({} MB)", len / 1_048_576));
            return Ok(());
        }
        *total += len;
        let bytes = std::fs::read(p).with_context(|| format!("reading {}", p.display()))?;
        out.push(SourceFile { name: rel, group, bytes, mtime_ms: mtime_ms(p) });
        Ok(())
    }
    let mut out = vec![];
    let mut skipped = vec![];
    let mut total = 0u64;
    for p in paths {
        if p.is_dir() {
            let base = p.parent().unwrap_or(p);
            for e in walkdir::WalkDir::new(p).max_depth(6).into_iter().flatten() {
                if out.len() >= MAX_FILES {
                    skipped.push(format!("stopped after {MAX_FILES} files"));
                    break;
                }
                if e.file_type().is_file() {
                    add_file(e.path(), base, &mut out, &mut skipped, &mut total)?;
                }
            }
        } else if p.is_file() {
            add_file(p, p.parent().unwrap_or(p), &mut out, &mut skipped, &mut total)?;
        } else {
            skipped.push(format!("{}: not found", p.display()));
        }
    }
    Ok((out, skipped))
}

fn collect_zip(p: &Path, out: &mut Vec<SourceFile>, skipped: &mut Vec<String>, total: &mut u64) -> Result<()> {
    let f = std::fs::File::open(p).with_context(|| format!("opening {}", p.display()))?;
    let mut z = zip::ZipArchive::new(f).with_context(|| format!("{} is not a zip archive", p.display()))?;
    let zname = p.file_name().and_then(|n| n.to_str()).unwrap_or("archive.zip").to_owned();
    let mtime = mtime_ms(p);
    for i in 0..z.len() {
        let mut e = z.by_index(i)?;
        if !e.is_file() {
            continue;
        }
        // Names are only used as labels — nothing is written to disk.
        let inner = e.name().map(|n| n.replace('\\', "/")).unwrap_or_default();
        let file = inner.rsplit('/').next().unwrap_or(&inner).to_owned();
        if !wanted(&file) {
            continue;
        }
        let group = format!("{zname}!{}", inner.rsplit_once('/').map(|(d, _)| d).unwrap_or(""));
        let name = format!("{zname}!{inner}");
        if file.eq_ignore_ascii_case("crash.dmp") {
            out.push(SourceFile { name, group, bytes: vec![], mtime_ms: mtime });
            continue;
        }
        let size = e.size();
        if size > MAX_FILE_BYTES || *total + size > MAX_TOTAL_BYTES {
            skipped.push(format!("{name}: too large ({} MB)", size / 1_048_576));
            continue;
        }
        let mut bytes = Vec::with_capacity(size as usize);
        (&mut e).take(MAX_FILE_BYTES).read_to_end(&mut bytes)?;
        *total += bytes.len() as u64;
        out.push(SourceFile { name, group, bytes, mtime_ms: mtime });
    }
    Ok(())
}

fn crash_folder_ts(group: &str) -> Option<i64> {
    // …/Crash_2026-12-11_101200123
    let name = group.replace('\\', "/");
    let last = name.rsplit(['/', '!']).next().unwrap_or("");
    let stamp = last.strip_prefix("Crash_")?;
    parse_civil_ms("%Y-%m-%d_%H%M%S", stamp.get(..17)?)
}

/// Parse collected files. Files of one folder belong together (Windows crash folder:
/// `error.log` + `Player.log` + `crash.dmp` → one native crash; managed exceptions from the log).
pub fn parse_sources(files: &[SourceFile], filter: &ProductFilter) -> (Vec<CrashReport>, Vec<String>) {
    let mut groups: BTreeMap<&str, Vec<&SourceFile>> = BTreeMap::new();
    for f in files {
        groups.entry(f.group.as_str()).or_default().push(f);
    }
    let mut reports = vec![];
    let mut skipped = vec![];
    for (group, fs) in groups {
        let lower = |f: &SourceFile| f.name.rsplit(['/', '!']).next().unwrap_or("").to_ascii_lowercase();
        let has_dump = fs.iter().any(|f| lower(f) == "crash.dmp");
        let build_info: Option<BuildInfo> = fs.iter().find(|f| lower(f) == BUILD_INFO_FILE).and_then(|f| serde_json::from_slice(&f.bytes).ok());
        let error_log = fs.iter().find(|f| lower(f) == "error.log");
        let mut group_reports = vec![];
        let folder_ts = crash_folder_ts(group);
        let mut native_from_error = None;
        if let Some(e) = error_log {
            let text = String::from_utf8_lossy(&e.bytes);
            match parse_error_log(&text, &e.name, folder_ts, e.mtime_ms.unwrap_or_else(now_ms)) {
                Some(mut r) => {
                    if !filter.matches_app(r.product.as_deref(), None, true) {
                        skipped.push(format!("{}: crash of another app ({})", e.name, r.product.clone().unwrap_or_default()));
                    } else {
                        // the player's own native stack (if it wrote one) makes the signature stable
                        if let Some(pl) = fs.iter().find(|f| lower(f).starts_with("player") && lower(f).ends_with(".log")) {
                            r.frames = native_frames(&String::from_utf8_lossy(&pl.bytes));
                        }
                        native_from_error = Some(r);
                    }
                }
                None => skipped.push(format!("{}: no crash summary found", e.name)),
            }
        }
        for f in &fs {
            let n = lower(f);
            let text = String::from_utf8_lossy(&f.bytes);
            let ts = folder_ts.or(f.mtime_ms).unwrap_or_else(now_ms);
            if n.ends_with(".log") && n != "error.log" {
                let h = log_header(&text);
                if let (Some(want), Some(got)) = (filter.product.as_deref(), h.product.as_deref()) {
                    if !want.eq_ignore_ascii_case(got) {
                        skipped.push(format!("{}: log of another game ({got})", f.name));
                        continue;
                    }
                }
                group_reports.extend(parse_unity_log(&text, &f.name, ts, error_log.is_some()));
            } else if n.ends_with(".ips") {
                match parse_ips(&text, &f.name, filter) {
                    Ok(Some(r)) => group_reports.push(r),
                    Ok(None) => skipped.push(format!("{}: crash of another app", f.name)),
                    Err(e) => skipped.push(format!("{}: {e:#}", f.name)),
                }
            } else if n.ends_with(".crash") {
                match parse_mac_crash(&text, &f.name, filter) {
                    Some(r) => group_reports.push(r),
                    None => skipped.push(format!("{}: crash of another app or not a crash report", f.name)),
                }
            }
        }
        if let Some(mut r) = native_from_error {
            if r.engine.is_none() {
                r.engine = group_reports.iter().find_map(|g| g.engine.clone());
            }
            group_reports.push(r);
        }
        for r in &mut group_reports {
            r.has_dump = has_dump && r.kind == CrashKind::Native;
            if r.build_info.is_none() {
                r.build_info = build_info.clone();
            }
            if r.app_version.is_none() {
                r.app_version = r.build_info.as_ref().and_then(|b| b.version.clone());
            }
        }
        reports.extend(group_reports);
    }
    (reports, skipped)
}

// ------------------------------------------------------------------ owners

/// Owner role for a crash, from the in-project files in its stack (the most specific role
/// write-glob wins: `Assets/_Project/Scripts/Audio/**` → audio-sound over unity-systems).
pub fn suggest_role(frames: &[Frame]) -> Role {
    let mut best: Option<(usize, Role)> = None;
    for f in frames.iter().filter(|f| f.in_project) {
        let Some(file) = &f.file else { continue };
        for role in ALL_ROLES {
            for g in role.write_globs() {
                let pat = g.replace("{idea}", "*");
                let Ok(m) = globset::Glob::new(&pat).map(|g| g.compile_matcher()) else { continue };
                if m.is_match(file) && best.is_none_or(|(len, _)| pat.len() > len) {
                    best = Some((pat.len(), role));
                }
            }
        }
        if best.is_some() {
            break;
        }
    }
    best.map(|(_, r)| r).unwrap_or(Role::UnitySystems)
}

// ------------------------------------------------------------------ builds

fn platform_of_target(target: &str) -> &str {
    match target {
        "windows64" | "windows" | "win64" => "windows",
        "macos" | "osx" => "macos",
        "linux64" | "linux" => "linux",
        other => other,
    }
}

/// Write `studio-build.json` next to the player (inside it for folder builds such as WebGL) and
/// record the build so crashes can be matched to a commit later.
pub fn write_build_info(db: Option<&Db>, project: &Path, player: &Path, target: &str) -> Result<PathBuf> {
    let filter = ProductFilter::from_project(project);
    let (commit, branch) = match git2::Repository::discover(project) {
        Ok(repo) => {
            let head = repo.head().ok();
            let commit = head.as_ref().and_then(|h| h.peel_to_commit().ok()).map(|c| c.id().to_string());
            let branch = head.as_ref().filter(|h| h.is_branch()).and_then(|h| h.shorthand().ok().map(str::to_owned));
            (commit, branch)
        }
        Err(_) => (None, None),
    };
    let output = player.strip_prefix(project).unwrap_or(player).to_string_lossy().replace('\\', "/");
    let info = BuildInfo {
        schema: 1,
        commit,
        branch,
        version: filter.version.clone(),
        target: target.to_owned(),
        product: filter.product.clone(),
        company: filter.company.clone(),
        engine: filter.engine.clone(),
        built_at: jiff::Timestamp::now().to_string(),
        output,
    };
    let dir = if player.is_dir() && player.extension().is_none_or(|e| e != "app") { player.to_path_buf() } else { player.parent().context("player path has no folder")?.to_path_buf() };
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(BUILD_INFO_FILE);
    crate::unity::atomic_write(&path, serde_json::to_string_pretty(&info)?.as_bytes())?;
    if let Some(db) = db {
        record_build(db, &info)?;
    }
    Ok(path)
}

pub fn record_build(db: &Db, info: &BuildInfo) -> Result<()> {
    ensure_schema(db)?;
    let built = info.built_at.parse::<jiff::Timestamp>().map(|t| t.as_millisecond()).unwrap_or_else(|_| now_ms());
    db.with(|c| {
        c.execute(
            "INSERT INTO crash_builds(built_ms,commit_oid,branch,version,target,product,engine,output) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
            params![built, info.commit, info.branch, info.version, info.target, info.product, info.engine, info.output],
        )
        .map(|_| ())
    })
}

/// `(commit, version, "exact"|"probable")`.
type BuildMatch = (Option<String>, Option<String>, &'static str);
/// `(built_ms, commit, version, target, product, engine)` rows of `crash_builds`.
type BuildRow = (i64, Option<String>, Option<String>, String, Option<String>, Option<String>);

/// Build match for a report.
fn resolve_build(db: &Db, r: &CrashReport) -> Result<Option<BuildMatch>> {
    if let Some(b) = &r.build_info {
        return Ok(Some((b.commit.clone(), b.version.clone(), "exact")));
    }
    if let Some(dir) = &r.build_dir {
        if let Ok(bytes) = std::fs::read(dir.join(BUILD_INFO_FILE)) {
            if let Ok(b) = serde_json::from_slice::<BuildInfo>(&bytes) {
                return Ok(Some((b.commit, b.version, "exact")));
            }
        }
    }
    let rows: Vec<BuildRow> = db.with(|c| {
        let mut st = c.prepare("SELECT built_ms,commit_oid,version,target,product,engine FROM crash_builds WHERE built_ms <= ?1 ORDER BY built_ms DESC LIMIT 200")?;
        let rows = st.query_map([r.ts_ms], |x| Ok((x.get(0)?, x.get(1)?, x.get(2)?, x.get(3)?, x.get(4)?, x.get(5)?)))?;
        rows.collect()
    })?;
    let same = |a: &Option<String>, b: &Option<String>| match (a, b) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
        _ => true,
    };
    for (_, commit, version, target, product, engine) in rows {
        if r.platform != "unknown" && r.platform != "editor" && platform_of_target(&target) != r.platform {
            continue;
        }
        if same(&r.engine, &engine) && same(&r.app_version, &version) && same(&r.product, &product) {
            return Ok(Some((commit, version, "probable")));
        }
    }
    Ok(None)
}

// ------------------------------------------------------------------ ingest + queries

/// Store reports, deduplicated into groups. Safe to call repeatedly with the same files.
pub fn ingest(db: &Db, reports: &[CrashReport]) -> Result<ImportSummary> {
    ensure_schema(db)?;
    let mut s = ImportSummary { reports: reports.len(), ..Default::default() };
    let mut touched = BTreeSet::new();
    for r in reports {
        if r.has_dump {
            s.dumps += 1;
        }
        let sig = signature(r);
        let key = hex(&Sha256::digest(format!("{}|{sig}", r.content_key).as_bytes())[..16]);
        let inserted = db.with(|c| {
            c.execute(
                "INSERT OR IGNORE INTO crash_reports(report_key,signature,source,ts_ms,platform,imported_ms) VALUES(?1,?2,?3,?4,?5,?6)",
                params![key, sig, r.source, r.ts_ms, r.platform, now_ms()],
            )
        })?;
        if inserted == 0 {
            s.duplicates += 1;
            continue;
        }
        s.new_reports += 1;
        touched.insert(sig.clone());
        let build = resolve_build(db, r)?;
        let existing = group(db, &sig)?;
        let mut platforms: BTreeSet<String> = existing.as_ref().map(|g| g.platforms.iter().cloned().collect()).unwrap_or_default();
        platforms.insert(r.platform.clone());
        let mut sources: Vec<String> = existing.as_ref().map(|g| g.sources.clone()).unwrap_or_default();
        if !sources.contains(&r.source) {
            sources.push(r.source.clone());
            if sources.len() > 20 {
                sources.remove(0);
            }
        }
        let (commit, version, matched) = match (&existing, build) {
            (Some(g), Some(b)) if g.build_match.as_deref() == Some("exact") && b.2 != "exact" => (g.build_commit.clone(), g.build_version.clone(), g.build_match.clone()),
            (_, Some(b)) => (b.0, b.1, Some(b.2.to_owned())),
            (Some(g), None) => (g.build_commit.clone(), g.build_version.clone(), g.build_match.clone()),
            (None, None) => (None, None, None),
        };
        let role = suggest_role(&r.frames);
        db.with(|c| {
            c.execute(
                "INSERT INTO crash_groups(signature,kind,title,exception,message,frames,stack,count,hits,first_ms,last_ms,platforms,engine,build_commit,build_version,build_match,suggested_role,status,sources)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,1,?8,?9,?9,?10,?11,?12,?13,?14,?15,'open',?16)
                 ON CONFLICT(signature) DO UPDATE SET count=count+1, hits=hits+excluded.hits,
                   first_ms=MIN(first_ms,excluded.first_ms), last_ms=MAX(last_ms,excluded.last_ms),
                   platforms=excluded.platforms, engine=COALESCE(excluded.engine,engine),
                   build_commit=excluded.build_commit, build_version=excluded.build_version, build_match=excluded.build_match,
                   sources=excluded.sources,
                   status=CASE WHEN status='ignored' THEN 'ignored' ELSE status END",
                params![
                    sig,
                    serde_json::to_value(r.kind).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default(),
                    title(r),
                    r.exception,
                    r.message.chars().take(2000).collect::<String>(),
                    serde_json::to_string(&r.frames).unwrap_or_else(|_| "[]".into()),
                    stack_text(r),
                    r.occurrences as i64,
                    r.ts_ms,
                    serde_json::to_string(&platforms).unwrap_or_else(|_| "[]".into()),
                    r.engine,
                    commit,
                    version,
                    matched,
                    role.dir(),
                    serde_json::to_string(&sources).unwrap_or_else(|_| "[]".into()),
                ],
            )
            .map(|_| ())
        })?;
    }
    s.groups = touched.into_iter().collect();
    Ok(s)
}

/// Collect, parse and ingest in one go (what the Crashes tab and drops call).
pub fn import_paths(db: &Db, project_root: &Path, paths: &[PathBuf]) -> Result<ImportSummary> {
    let (files, mut skipped) = collect_sources(paths)?;
    let filter = ProductFilter::from_project(project_root);
    let (reports, more) = parse_sources(&files, &filter);
    skipped.extend(more);
    let mut s = ingest(db, &reports)?;
    s.files = files.len();
    s.skipped = skipped;
    Ok(s)
}

const GROUP_COLS: &str = "signature,kind,title,exception,message,frames,stack,count,hits,first_ms,last_ms,platforms,engine,build_commit,build_version,build_match,suggested_role,backlog_id,status,sources";

fn row_to_group(r: &rusqlite::Row<'_>) -> rusqlite::Result<CrashGroup> {
    let kind: String = r.get(1)?;
    let role: String = r.get(16)?;
    Ok(CrashGroup {
        signature: r.get(0)?,
        kind: if kind == "native" { CrashKind::Native } else { CrashKind::Managed },
        title: r.get(2)?,
        exception: r.get(3)?,
        message: r.get(4)?,
        frames: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or_default(),
        stack: r.get(6)?,
        count: r.get(7)?,
        hits: r.get(8)?,
        first_ms: r.get(9)?,
        last_ms: r.get(10)?,
        platforms: serde_json::from_str(&r.get::<_, String>(11)?).unwrap_or_default(),
        engine: r.get(12)?,
        build_commit: r.get(13)?,
        build_version: r.get(14)?,
        build_match: r.get(15)?,
        suggested_role: role.parse().unwrap_or(Role::UnitySystems),
        backlog_id: r.get(17)?,
        status: r.get(18)?,
        sources: serde_json::from_str(&r.get::<_, String>(19)?).unwrap_or_default(),
    })
}

/// Groups, most recent first; `status` filters (`open`, `filed`, `ignored`).
pub fn groups(db: &Db, status: Option<&str>) -> Result<Vec<CrashGroup>> {
    ensure_schema(db)?;
    db.with(|c| {
        let mut st = c.prepare(&format!("SELECT {GROUP_COLS} FROM crash_groups WHERE (?1 IS NULL OR status=?1) ORDER BY last_ms DESC, count DESC"))?;
        let rows = st.query_map([status], row_to_group)?;
        rows.collect()
    })
}

pub fn group(db: &Db, signature: &str) -> Result<Option<CrashGroup>> {
    ensure_schema(db)?;
    db.with(|c| c.query_row(&format!("SELECT {GROUP_COLS} FROM crash_groups WHERE signature=?1"), [signature], row_to_group).optional())
}

pub fn set_status(db: &Db, signature: &str, status: &str) -> Result<()> {
    if !matches!(status, "open" | "filed" | "ignored") {
        bail!("status must be open, filed or ignored");
    }
    ensure_schema(db)?;
    db.with(|c| c.execute("UPDATE crash_groups SET status=?2 WHERE signature=?1", params![signature, status]).map(|_| ()))
}

pub fn link_backlog(db: &Db, signature: &str, backlog_id: i64) -> Result<()> {
    ensure_schema(db)?;
    db.with(|c| c.execute("UPDATE crash_groups SET backlog_id=?2, status='filed' WHERE signature=?1", params![signature, backlog_id]).map(|_| ()))
}

/// Queue and link one open crash in the same write transaction.
pub(crate) fn queue_bug(db: &Db, signature: &str) -> Result<Option<(i64, CrashGroup)>> {
    ensure_schema(db)?;
    db.with(|conn| {
        let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
        let group = tx.query_row(
            &format!("SELECT {GROUP_COLS} FROM crash_groups WHERE signature=?1 AND status='open' AND backlog_id IS NULL"),
            [signature], row_to_group,
        ).optional()?;
        let Some(group) = group else { return Ok(None) };
        let (prompt, labels, priority) = bug_request(&group);
        let id = Db::backlog_insert(&tx, prompt.trim(), &labels, &[], priority)?;
        tx.execute(
            "UPDATE crash_groups SET backlog_id=?2, status='filed' WHERE signature=?1",
            params![signature, id],
        )?;
        tx.commit()?;
        Ok(Some((id, group)))
    })
}

/// Ignore only a group still open and unfiled when the action executes.
pub fn ignore_open(db: &Db, signature: &str) -> Result<bool> {
    ensure_schema(db)?;
    db.with(|c| c.execute(
        "UPDATE crash_groups SET status='ignored' WHERE signature=?1 AND status='open' AND backlog_id IS NULL",
        [signature],
    ).map(|count| count == 1))
}

/// Reopen an ignored group and preserve any previously filed bug.
pub fn reopen_ignored(db: &Db, signature: &str) -> Result<bool> {
    ensure_schema(db)?;
    db.with(|c| c.execute(
        "UPDATE crash_groups SET status=CASE WHEN backlog_id IS NULL THEN 'open' ELSE 'filed' END WHERE signature=?1 AND status='ignored'",
        [signature],
    ).map(|count| count == 1))
}

/// Backlog request for a group: `(prompt, labels, priority)`.
pub fn bug_request(g: &CrashGroup) -> (String, Vec<String>, i64) {
    let mut p = format!("Fix crash: {}\n\n", g.title);
    p.push_str(&format!(
        "Seen in {} report(s) ({} occurrence(s)) on {} between {} and {}.\n",
        g.count,
        g.hits,
        if g.platforms.is_empty() { "unknown platform".to_owned() } else { g.platforms.join(", ") },
        fmt_utc(g.first_ms),
        fmt_utc(g.last_ms)
    ));
    match (&g.build_commit, &g.build_match) {
        (Some(c), Some(m)) => p.push_str(&format!("Build: commit {} ({m} match{})\n", &c[..c.len().min(12)], g.build_version.as_deref().map(|v| format!(", version {v}")).unwrap_or_default())),
        _ => p.push_str("Build: unknown (no studio-build.json matched)\n"),
    }
    if let Some(e) = &g.engine {
        p.push_str(&format!("Unity: {e}\n"));
    }
    p.push_str(&format!("Suggested owner: {}\n\n", g.suggested_role.dir()));
    p.push_str(&format!("{}{}\n\nStack (top first):\n", g.exception, if g.message.is_empty() { String::new() } else { format!(": {}", g.message) }));
    for line in g.stack.lines().take(20) {
        p.push_str(&format!("- {line}\n"));
    }
    if g.kind == CrashKind::Native {
        p.push_str(&format!("\n{SYMBOLICATION_NOTE}\n"));
    }
    p.push_str(&format!(
        "\nCrash signature: {}\nReproduce it, add a regression test (EditMode/PlayMode) that fails before the fix, then fix the root cause — do not just swallow the exception.",
        g.signature
    ));
    let priority = match g.count {
        n if n >= 10 => 1,
        n if n >= 3 => 2,
        _ => 3,
    };
    let priority = if g.kind == CrashKind::Native { priority.min(2) } else { priority };
    (p, vec!["bug".into()], priority)
}

/// Standard places where this project's players and Unity write logs and crash reports on this
/// machine (only the ones that exist).
pub fn local_log_locations(project_root: &Path) -> Vec<PathBuf> {
    let f = ProductFilter::from_project(project_root);
    let mut out = vec![crate::netcode::instance_log_dir(project_root)];
    if let (Some(company), Some(product)) = (f.company.as_deref(), f.product.as_deref()) {
        if cfg!(windows) {
            if let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
                out.push(home.join("AppData").join("LocalLow").join(company).join(product));
            }
            if let Some(tmp) = std::env::var_os("TEMP").map(PathBuf::from) {
                out.push(tmp.join(company).join(product).join("Crashes"));
            }
        } else if cfg!(target_os = "macos") {
            if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
                out.push(home.join("Library/Logs").join(company).join(product));
            }
        } else if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            out.push(home.join(".config/unity3d").join(company).join(product));
        }
    }
    if cfg!(target_os = "macos") {
        if let (Some(home), Some(product)) = (std::env::var_os("HOME").map(PathBuf::from), f.product.as_deref()) {
            let reports = home.join("Library/Logs/DiagnosticReports");
            if let Ok(rd) = std::fs::read_dir(&reports) {
                for e in rd.flatten() {
                    let n = e.file_name().to_string_lossy().into_owned();
                    if n.starts_with(product) && (n.ends_with(".ips") || n.ends_with(".crash")) {
                        out.push(e.path());
                    }
                }
            }
        }
    }
    out.retain(|p| p.exists());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) const PLAYER_LOG_WIN: &str = r#"Mono path[0] = 'C:/Games/SkyRunner/SkyRunner_Data/Managed'
Mono config path = 'C:/Games/SkyRunner/MonoBleedingEdge/etc'
Initialize engine version: 2022.3.62f3 (96770f904ca7)
[Subsystems] Discovering subsystems at path C:/Games/SkyRunner/SkyRunner_Data/UnitySubsystems
GfxDevice: creating device client; threaded=1; jobified=0
Direct3D:
    Version:  Direct3D 11.0 [level 11.1]
    Renderer: NVIDIA GeForce RTX 3060 (ID=0x2503)
Begin MonoManager ReloadAssembly
- Finished resetting the current domain, in  0.004 seconds
NullReferenceException: Object reference not set to an instance of an object
  at Game.Player.PlayerHealth.TakeDamage (System.Int32 amount) [0x0001e] in C:\Projects\SkyRunner\Assets\_Project\Scripts\Player\PlayerHealth.cs:42
  at Game.Combat.DamageOnContact.OnTriggerEnter (UnityEngine.Collider other) [0x00010] in C:\Projects\SkyRunner\Assets\_Project\Scripts\Combat\DamageOnContact.cs:18

(Filename: C:/Projects/SkyRunner/Assets/_Project/Scripts/Player/PlayerHealth.cs Line: 42)

NullReferenceException: Object reference not set to an instance of an object
  at Game.Player.PlayerHealth.TakeDamage (System.Int32 amount) [0x0001e] in C:\Projects\SkyRunner\Assets\_Project\Scripts\Player\PlayerHealth.cs:42
  at Game.Combat.DamageOnContact.OnTriggerEnter (UnityEngine.Collider other) [0x00010] in C:\Projects\SkyRunner\Assets\_Project\Scripts\Combat\DamageOnContact.cs:18

(Filename: C:/Projects/SkyRunner/Assets/_Project/Scripts/Player/PlayerHealth.cs Line: 42)

Setting up 8 worker threads for Enlighten.
IndexOutOfRangeException: Index was outside the bounds of the array.
  at Game.Audio.MusicPlayer.NextTrack () [0x00000] in <8e2f0a4f5c0b4b5b9a1e0f1c2d3e4f50>:0
  at Game.Audio.MusicPlayer+<FadeRoutine>d__12.MoveNext () [0x00000] in <8e2f0a4f5c0b4b5b9a1e0f1c2d3e4f50>:0
  at UnityEngine.SetupCoroutine.InvokeMoveNext (System.Collections.IEnumerator enumerator, System.IntPtr returnValueAddress) [0x00000] in <a1b2c3d4e5f6a7b8c9d0e1f2a3b4c5d6>:0

Some other log line
"#;

    pub(super) const EDITOR_LOG: &str = r#"Unity Editor version:    6000.3.30f1 (2fdaaa454674)
InvalidOperationException: Collection was modified; enumeration operation may not execute.
System.Collections.Generic.List`1+Enumerator[T].MoveNextRare () (at <b3e1a2c4d5f6>:0)
Game.Enemies.Spawner.Tick () (at Assets/_Project/Scripts/Enemies/Spawner.cs:77)
Game.Enemies.Spawner.Update () (at Assets/_Project/Scripts/Enemies/Spawner.cs:31)

"#;

    pub(super) const ERROR_LOG: &str = "SkyRunner by MyStudio\r\nVersion: 1.0.3\r\nThu Dec 11 10:12:00 2026\r\n\r\nUnity Player [version: Unity 2022.3.62f3_96770f904ca7]\r\n\r\nUnityPlayer.dll caused an Access Violation (0xc0000005)\r\n  in module UnityPlayer.dll at 0033:1c2d3e4f.\r\n\r\nError occurred at 2026-12-11_101200.\r\nC:\\Games\\SkyRunner\\SkyRunner.exe, run by tester.\r\n47% physical memory in use.\r\n16310 MB physical memory [8547 MB free].\r\n";

    pub(super) const CRASH_PLAYER_LOG: &str = r#"Mono path[0] = 'C:/Games/SkyRunner/SkyRunner_Data/Managed'
Initialize engine version: 2022.3.62f3 (96770f904ca7)
Crash!!!
SymInit: Symbol-SearchPath: 'C:/Games/SkyRunner', symOptions: 534, UserName: 'tester'
========== OUTPUTTING STACK TRACE ==================

0x00007FFB1C2D3E4F (UnityPlayer) [C:\build\output\unity\unity\Runtime\Graphics\Mesh\Mesh.cpp:812] Mesh::UploadMeshData
0x00007FFB1C2D1234 (UnityPlayer) [C:\build\output\unity\unity\Runtime\Graphics\Renderer.cpp:120] Renderer::Render
0x00007FFC2E3F4A5B (KERNEL32) BaseThreadInitThunk
0x00007FFC2F4A5B6C (ntdll) RtlUserThreadStart

========== END OF STACKTRACE ===========
"#;

    pub(super) const IPS: &str = r#"{"app_name":"SkyRunner","timestamp":"2026-12-11 10:12:00.00 +0000","app_version":"1.0.3","slice_uuid":"0b9b3c3e-1111-2222-3333-444455556666","build_version":"0","platform":1,"bundleID":"com.MyStudio.SkyRunner","share_with_app_devs":0,"is_first_party":0,"bug_type":"309","os_version":"macOS 15.1 (24B83)","roots_installed":0,"name":"SkyRunner","incident_id":"A1B2C3D4-0000-1111-2222-333344445555"}
{
  "uptime" : 1000,
  "procName" : "SkyRunner",
  "procPath" : "\/Applications\/Games\/SkyRunner.app\/Contents\/MacOS\/SkyRunner",
  "bundleInfo" : {"CFBundleShortVersionString":"1.0.3","CFBundleVersion":"0","CFBundleIdentifier":"com.MyStudio.SkyRunner"},
  "captureTime" : "2026-12-11 10:12:00.1234 +0000",
  "exception" : {"codes":"0x0000000000000001, 0x0000000000000000","rawCodes":[1,0],"type":"EXC_BAD_ACCESS","signal":"SIGSEGV","subtype":"KERN_INVALID_ADDRESS at 0x0000000000000000"},
  "faultingThread" : 0,
  "threads" : [{"triggered":true,"id":1234,"queue":"com.apple.main-thread","frames":[{"imageOffset":123456,"symbol":"Mesh::UploadMeshData()","symbolLocation":44,"imageIndex":1},{"imageOffset":7890,"imageIndex":1},{"imageOffset":789,"imageIndex":0}]}],
  "usedImages" : [{"source":"P","arch":"arm64","base":4294967296,"size":16384,"uuid":"aa","path":"\/Applications\/Games\/SkyRunner.app\/Contents\/MacOS\/SkyRunner","name":"SkyRunner"},{"source":"P","arch":"arm64","base":4311744512,"size":60000000,"uuid":"bb","path":"\/Applications\/Games\/SkyRunner.app\/Contents\/Frameworks\/UnityPlayer.dylib","name":"UnityPlayer.dylib"}]
}"#;

    pub(super) const MAC_CRASH: &str = "Process:               SkyRunner [1234]\nPath:                  /Applications/SkyRunner.app/Contents/MacOS/SkyRunner\nIdentifier:            com.MyStudio.SkyRunner\nVersion:               1.0.2 (0)\nCode Type:             ARM-64 (Native)\nDate/Time:             2026-12-10 09:00:00.000 +0000\nOS Version:            macOS 11.6 (20G165)\n\nException Type:        EXC_BAD_ACCESS (SIGSEGV)\nException Codes:       KERN_INVALID_ADDRESS at 0x0000000000000010\n\nThread 0 Crashed:: Dispatch queue: com.apple.main-thread\n0   UnityPlayer.dylib             \t0x0000000103a1b2c4 AudioManager::Update() + 44\n1   UnityPlayer.dylib             \t0x0000000103a1b000 0x103000000 + 10596352\n2   SkyRunner                     \t0x0000000100003f00 main + 32\n\nThread 1:\n0   libsystem_kernel.dylib        \t0x00000001a1b2c3d4 __workq_kernreturn + 8\n";

    fn filter() -> ProductFilter {
        ProductFilter { product: Some("SkyRunner".into()), company: Some("MyStudio".into()), bundle_id: Some("com.MyStudio.SkyRunner".into()), ..Default::default() }
    }

    #[test]
    fn managed_frames_in_every_format() {
        let f = parse_managed_frame("  at Game.Player.PlayerHealth.TakeDamage (System.Int32 amount) [0x0001e] in C:\\Projects\\Sky\\Assets\\_Project\\Scripts\\Player\\PlayerHealth.cs:42 ").unwrap();
        assert_eq!((f.method.as_str(), f.file.as_deref(), f.line, f.in_project), ("Game.Player.PlayerHealth.TakeDamage", Some("Assets/_Project/Scripts/Player/PlayerHealth.cs"), Some(42), true));
        let f = parse_managed_frame("  at Game.Audio.MusicPlayer+<FadeRoutine>d__12.MoveNext () [0x00000] in <8e2f0a4f>:0 ").unwrap();
        assert_eq!((f.method.as_str(), f.file, f.line, f.in_project), ("Game.Audio.MusicPlayer+<FadeRoutine>d__.MoveNext", None, None, true));
        let f = parse_managed_frame("Game.Enemies.Spawner.Tick () (at Assets/_Project/Scripts/Enemies/Spawner.cs:77)").unwrap();
        assert_eq!((f.file.as_deref(), f.line), (Some("Assets/_Project/Scripts/Enemies/Spawner.cs"), Some(77)));
        let f = parse_managed_frame("UnityEngine.Debug:LogException(Exception)").unwrap();
        assert_eq!((f.method.as_str(), f.in_project), ("UnityEngine.Debug.LogException", false));
        let f = parse_managed_frame("Game.Player:Update()").unwrap();
        assert!(f.in_project && f.method == "Game.Player.Update");
        assert!(parse_managed_frame("(Filename: ./Runtime/Export/Debug/Debug.bindings.h Line: 39)").is_none());
        assert!(parse_managed_frame("Setting up 8 worker threads for Enlighten.").is_none());
        assert_eq!(normalize_method("Game.Ui.Menu+<>c__DisplayClass5_0.<Open>b__0 ()"), "Game.Ui.Menu+<>c__DisplayClass.<Open>b__");
    }

    #[test]
    fn player_log_dedupes_within_a_log_and_reads_the_header() {
        let r = parse_unity_log(PLAYER_LOG_WIN, "Player.log", 1_000, false);
        assert_eq!(r.len(), 2, "{r:#?}");
        let nre = r.iter().find(|x| x.exception == "NullReferenceException").unwrap();
        assert_eq!(nre.occurrences, 2);
        assert_eq!(nre.platform, "windows");
        assert_eq!(nre.engine.as_deref(), Some("2022.3.62f3"));
        assert_eq!(nre.product.as_deref(), Some("SkyRunner"));
        assert_eq!(nre.build_dir.as_deref(), Some(Path::new("C:/Games/SkyRunner")));
        assert_eq!(nre.frames.len(), 2);
        let ioe = r.iter().find(|x| x.exception == "IndexOutOfRangeException").unwrap();
        assert_eq!(ioe.frames.len(), 3);
        assert!(!ioe.frames[2].in_project);
        assert_eq!(title(ioe), "IndexOutOfRangeException in Game.Audio.MusicPlayer.NextTrack");
        let ed = parse_unity_log(EDITOR_LOG, "Editor.log", 1_000, false);
        assert_eq!(ed.len(), 1);
        assert_eq!(ed[0].platform, "editor");
        assert_eq!(ed[0].frames.iter().filter(|f| f.in_project).count(), 2);
    }

    #[test]
    fn signatures_ignore_lines_offsets_and_messages() {
        let a = parse_unity_log(PLAYER_LOG_WIN, "a", 1, false);
        let moved = PLAYER_LOG_WIN.replace("PlayerHealth.cs:42", "PlayerHealth.cs:57").replace("[0x0001e]", "[0x00031]").replace("Object reference not set", "Different message");
        let b = parse_unity_log(&moved, "b", 2, false);
        let sig = |v: &[CrashReport], ty: &str| signature(v.iter().find(|x| x.exception == ty).unwrap());
        assert_eq!(sig(&a, "NullReferenceException"), sig(&b, "NullReferenceException"));
        assert_ne!(sig(&a, "NullReferenceException"), sig(&a, "IndexOutOfRangeException"));
        assert!(sig(&a, "NullReferenceException").starts_with("m-"));
    }

    #[test]
    fn windows_crash_folder_is_one_native_report() {
        let g = "C:/Users/t/AppData/Local/Temp/MyStudio/SkyRunner/Crashes/Crash_2026-12-11_101200123".to_string();
        let files = vec![
            SourceFile { name: "Crash_2026-12-11_101200123/error.log".into(), group: g.clone(), bytes: ERROR_LOG.as_bytes().to_vec(), mtime_ms: Some(5) },
            SourceFile { name: "Crash_2026-12-11_101200123/Player.log".into(), group: g.clone(), bytes: CRASH_PLAYER_LOG.as_bytes().to_vec(), mtime_ms: Some(5) },
            SourceFile { name: "Crash_2026-12-11_101200123/crash.dmp".into(), group: g.clone(), bytes: vec![], mtime_ms: Some(5) },
        ];
        let (reports, skipped) = parse_sources(&files, &filter());
        assert!(skipped.is_empty(), "{skipped:?}");
        assert_eq!(reports.len(), 1, "{reports:#?}");
        let r = &reports[0];
        assert_eq!(r.kind, CrashKind::Native);
        assert_eq!(r.exception, "Access Violation (0xc0000005)");
        assert_eq!((r.module.as_deref(), r.offset.as_deref()), (Some("UnityPlayer.dll"), Some("1c2d3e4f")));
        assert_eq!(r.app_version.as_deref(), Some("1.0.3"));
        assert_eq!(r.engine.as_deref(), Some("2022.3.62f3"));
        assert_eq!(r.build_dir.as_deref(), Some(Path::new("C:/Games/SkyRunner")));
        assert!(r.has_dump);
        assert_eq!(r.frames[0].method, "UnityPlayer!Mesh::UploadMeshData");
        assert_eq!(r.ts_ms, parse_civil_ms("%Y-%m-%d_%H%M%S", "2026-12-11_101200").unwrap());
        assert_eq!(title(r), "Access Violation (0xc0000005) in UnityPlayer!Mesh::UploadMeshData");
        // another game's crash folder is ignored
        let other = ProductFilter { product: Some("OtherGame".into()), ..Default::default() };
        let (none, skipped) = parse_sources(&files, &other);
        assert!(none.iter().all(|r| r.kind == CrashKind::Managed), "{none:#?}");
        assert!(skipped.iter().any(|s| s.contains("another")));
    }

    #[test]
    fn mac_reports() {
        let r = parse_ips(IPS, "SkyRunner-2026-12-11-101200.ips", &filter()).unwrap().unwrap();
        assert_eq!(r.exception, "EXC_BAD_ACCESS (SIGSEGV)");
        assert_eq!(r.platform, "macos");
        assert_eq!(r.app_version.as_deref(), Some("1.0.3"));
        assert_eq!(r.frames[0].method, "UnityPlayer.dylib!Mesh::UploadMeshData()");
        assert_eq!(r.frames[1].method, "UnityPlayer.dylib+0x1ed2");
        assert!(r.frames[2].in_project);
        assert_eq!(r.build_dir.as_deref(), Some(Path::new("/Applications/Games")));
        assert_eq!(r.ts_ms, parse_ts_ms("%Y-%m-%d %H:%M:%S %z", "2026-12-11 10:12:00 +0000").unwrap() + 123);
        assert!(parse_ips(IPS, "x.ips", &ProductFilter { product: Some("Other".into()), ..Default::default() }).unwrap().is_none());
        let c = parse_mac_crash(MAC_CRASH, "SkyRunner.crash", &filter()).unwrap();
        assert_eq!(c.exception, "EXC_BAD_ACCESS (SIGSEGV)");
        assert_eq!(c.frames.len(), 3);
        assert_eq!(c.frames[0].method, "UnityPlayer.dylib!AudioManager::Update()");
        assert_eq!(c.frames[1].method, "UnityPlayer.dylib");
        assert!(c.frames[2].in_project);
        assert_eq!(c.app_version.as_deref(), Some("1.0.2"));
        assert!(parse_mac_crash(MAC_CRASH, "x", &ProductFilter { bundle_id: Some("com.other".into()), ..Default::default() }).is_none());
    }

    #[test]
    fn ingest_dedupes_links_builds_and_files_bugs() {
        let db = Db::open_in_memory().unwrap();
        // a build recorded before the crash (same platform/engine) → probable match
        record_build(
            &db,
            &BuildInfo { schema: 1, commit: Some("abcdef1234567890".into()), target: "windows64".into(), engine: Some("2022.3.62f3".into()), built_at: "2026-12-10T08:00:00Z".into(), output: "Builds/Windows/SkyRunner.exe".into(), ..Default::default() },
        )
        .unwrap();
        let crash_ts = parse_civil_ms("%Y-%m-%d_%H%M%S", "2026-12-11_101200").unwrap();
        let reports = parse_unity_log(PLAYER_LOG_WIN, "Player.log", crash_ts, false);
        let s = ingest(&db, &reports).unwrap();
        assert_eq!((s.new_reports, s.duplicates, s.groups.len()), (2, 0, 2));
        // same file again → nothing new
        let again = ingest(&db, &reports).unwrap();
        assert_eq!((again.new_reports, again.duplicates), (0, 2));
        // another session with the same bug → count 2
        let other = PLAYER_LOG_WIN.replace("Some other log line", "Another session");
        ingest(&db, &parse_unity_log(&other, "Player-prev.log", crash_ts + 10, false)).unwrap();
        let gs = groups(&db, None).unwrap();
        let nre = gs.iter().find(|g| g.exception == "NullReferenceException").unwrap();
        assert_eq!((nre.count, nre.hits), (2, 4));
        assert_eq!(nre.build_commit.as_deref(), Some("abcdef1234567890"));
        assert_eq!(nre.build_match.as_deref(), Some("probable"));
        assert_eq!(nre.suggested_role, Role::UnitySystems);
        assert_eq!(nre.sources, vec!["Player.log".to_string(), "Player-prev.log".to_string()]);
        let audio = gs.iter().find(|g| g.exception == "IndexOutOfRangeException").unwrap();
        assert_eq!(audio.suggested_role, Role::UnitySystems, "no file paths in release builds → default owner");

        let (prompt, labels, prio) = bug_request(nre);
        assert!(prompt.contains("Fix crash: NullReferenceException in Game.Player.PlayerHealth.TakeDamage"), "{prompt}");
        assert!(prompt.contains("commit abcdef123456 (probable match)") && prompt.contains("Assets/_Project/Scripts/Player/PlayerHealth.cs:42"), "{prompt}");
        assert!(prompt.contains("regression test"));
        assert_eq!((labels, prio), (vec!["bug".to_string()], 3));
        link_backlog(&db, &nre.signature, 7).unwrap();
        let filed = group(&db, &nre.signature).unwrap().unwrap();
        assert_eq!((filed.backlog_id, filed.status.as_str()), (Some(7), "filed"));
        set_status(&db, &audio.signature, "ignored").unwrap();
        assert_eq!(groups(&db, Some("open")).unwrap().len(), 0);
        assert!(set_status(&db, &audio.signature, "bogus").is_err());
    }

    #[test]
    fn concurrent_filing_links_one_bug_and_rejects_stale_ignore() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("crashes.sqlite");
        let db = Db::open(&path).unwrap();
        let reports = parse_unity_log(PLAYER_LOG_WIN, "Player.log", 1, false);
        ingest(&db, &reports).unwrap();
        let signature = signature(&reports[0]);
        let peer = Db::open(&path).unwrap();
        let barrier = std::sync::Barrier::new(2);
        let results = std::thread::scope(|scope| {
            let from_peer = scope.spawn(|| {
                barrier.wait();
                queue_bug(&peer, &signature).unwrap()
            });
            barrier.wait();
            [queue_bug(&db, &signature).unwrap(), from_peer.join().unwrap()]
        });
        let filed: Vec<_> = results.into_iter().flatten().collect();
        assert_eq!(filed.len(), 1);
        assert_eq!(db.backlog_items().unwrap().len(), 1);
        assert!(!ignore_open(&peer, &signature).unwrap());
        let group = group(&peer, &signature).unwrap().unwrap();
        assert_eq!((group.backlog_id, group.status.as_str()), (Some(filed[0].0), "filed"));
    }

    #[test]
    fn exact_build_match_from_build_folder_and_owner_by_path() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("Sky");
        std::fs::create_dir_all(project.join("ProjectSettings")).unwrap();
        std::fs::write(project.join("ProjectSettings/ProjectSettings.asset"), "PlayerSettings:\n  companyName: MyStudio\n  productName: SkyRunner\n  bundleVersion: 1.0.3\n  applicationIdentifier:\n    Standalone: com.MyStudio.SkyRunner\n  buildNumber:\n").unwrap();
        std::fs::write(project.join("ProjectSettings/ProjectVersion.txt"), "m_EditorVersion: 2022.3.62f3\nm_EditorVersionWithRevision: 2022.3.62f3 (96770f904ca7)\n").unwrap();
        let f = ProductFilter::from_project(&project);
        assert_eq!(f.bundle_id.as_deref(), Some("com.MyStudio.SkyRunner"));
        assert_eq!((f.product.as_deref(), f.version.as_deref(), f.engine.as_deref()), (Some("SkyRunner"), Some("1.0.3"), Some("2022.3.62f3")));
        let player = project.join("Builds/Windows/SkyRunner.exe");
        std::fs::create_dir_all(player.parent().unwrap()).unwrap();
        std::fs::write(&player, b"MZ").unwrap();
        let db = Db::open_in_memory().unwrap();
        let info_path = write_build_info(Some(&db), &project, &player, "windows64").unwrap();
        assert_eq!(info_path, project.join("Builds/Windows/studio-build.json"));
        let info: BuildInfo = serde_json::from_slice(&std::fs::read(&info_path).unwrap()).unwrap();
        assert_eq!((info.target.as_str(), info.version.as_deref(), info.output.as_str()), ("windows64", Some("1.0.3"), "Builds/Windows/SkyRunner.exe"));
        // a log whose Mono path points at that build folder → exact match
        let build_dir = player.parent().unwrap().to_string_lossy().replace('\\', "/");
        let log = format!("Mono path[0] = '{build_dir}/SkyRunner_Data/Managed'\nInitialize engine version: 2022.3.62f3 (96770f904ca7)\nArgumentException: bad volume\n  at Game.Audio.Mixer.SetVolume (System.Single v) [0x00001] in /src/Assets/_Project/Scripts/Audio/Mixer.cs:9 \n");
        let r = parse_unity_log(&log, "Player.log", now_ms(), false);
        assert_eq!(r.len(), 1);
        ingest(&db, &r).unwrap();
        let g = &groups(&db, None).unwrap()[0];
        assert_eq!(g.build_match.as_deref(), Some("exact"));
        assert_eq!(g.suggested_role, Role::AudioSound, "Scripts/Audio/** belongs to audio-sound");
    }

    #[test]
    fn collect_from_folders_and_zips() {
        let tmp = tempfile::tempdir().unwrap();
        let crash = tmp.path().join("Crashes/Crash_2026-12-11_101200123");
        std::fs::create_dir_all(&crash).unwrap();
        std::fs::write(crash.join("error.log"), ERROR_LOG).unwrap();
        std::fs::write(crash.join("Player.log"), CRASH_PLAYER_LOG).unwrap();
        std::fs::write(crash.join("crash.dmp"), [0u8; 16]).unwrap();
        std::fs::write(crash.join("notes.txt"), "ignored").unwrap();
        let zip_path = tmp.path().join("tester.zip");
        {
            let mut z = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
            let o = zip::write::SimpleFileOptions::default();
            z.start_file("logs/Player.log", o).unwrap();
            std::io::Write::write_all(&mut z, PLAYER_LOG_WIN.as_bytes()).unwrap();
            z.start_file("logs/studio-build.json", o).unwrap();
            std::io::Write::write_all(&mut z, br#"{"schema":1,"commit":"feedface","target":"windows64","builtAt":"2026-12-10T08:00:00Z","output":"Builds/Windows/SkyRunner.exe"}"#).unwrap();
            z.start_file("readme.md", o).unwrap();
            z.finish().unwrap();
        }
        let (files, skipped) = collect_sources(&[tmp.path().join("Crashes"), zip_path.clone(), tmp.path().join("missing")]).unwrap();
        assert_eq!(files.len(), 5, "{:?}", files.iter().map(|f| &f.name).collect::<Vec<_>>());
        assert!(skipped.iter().any(|s| s.contains("not found")));
        let (reports, _) = parse_sources(&files, &filter());
        assert_eq!(reports.iter().filter(|r| r.kind == CrashKind::Native).count(), 1);
        let zipped: Vec<&CrashReport> = reports.iter().filter(|r| r.source.starts_with("tester.zip!")).collect();
        assert_eq!(zipped.len(), 2);
        assert!(zipped.iter().all(|r| r.build_info.as_ref().and_then(|b| b.commit.as_deref()) == Some("feedface")));
        let db = Db::open_in_memory().unwrap();
        let s = ingest(&db, &reports).unwrap();
        assert_eq!((s.new_reports, s.dumps), (3, 1));
        assert!(groups(&db, None).unwrap().iter().any(|g| g.build_match.as_deref() == Some("exact") && g.build_commit.as_deref() == Some("feedface")));
    }
}
