//! Device testing: Android phones/tablets over **USB** (`adb`) and, on a Mac, iOS devices
//! (`xcrun devicectl` + `xcodebuild`).
//!
//! Android
//! * `adb` is found in the Editor's Android Build Support module
//!   (`PlaybackEngines/AndroidPlayer/SDK/platform-tools/adb`), `ANDROID_HOME` /
//!   `ANDROID_SDK_ROOT`, or `PATH` ([`adb_candidates`]).
//! * Security: adb's own server listens on `localhost:5037` (adb's default). The studio never
//!   runs `adb tcpip`, `adb connect`, `adb -a` or wireless pairing, and devices that show up over
//!   the network (`host:port`, mDNS `_adb-tls-connect`) are ignored unless the project opts in
//!   with `[devices] allow_network_devices = true` ([`AdbDevice::usable`]).
//! * Logcat is streamed in `threadtime` format ([`parse_logcat_line`]) and filtered to the app's
//!   pid + crash tags; [`CrashDetector`] turns Unity managed exceptions, native `Fatal signal`
//!   tombstones and Java `FATAL EXCEPTION`s into [`DeviceCrash`]es, written as Player.log-style
//!   text under `Logs/DeviceCrashes/` (the crash-ingestion importer reads that format).
//! * Performance: frame times from `dumpsys SurfaceFlinger --latency <layer>` (Unity renders
//!   into a SurfaceView, so this is the accurate source), falling back to
//!   `dumpsys gfxinfo <pkg> framestats` / its summary percentiles; memory from
//!   `dumpsys meminfo <pkg>`. Formats checked against AOSP (`libs/hwui/FrameInfo.cpp`,
//!   `JankTracker.cpp`, `ProfileData.cpp`, `SurfaceFlinger.cpp`/`FrameTracker.cpp`) and the
//!   meminfo sample on developer.android.com/tools/dumpsys.
//!
//! iOS (macOS only, **unverified against a real device**): `xcrun devicectl list devices
//! --json-output`, `device install app`, `device process launch --console`; building the
//! Unity Xcode project uses `xcodebuild … -allowProvisioningUpdates` and only runs on an explicit
//! click (signing needs your Apple team selected in Xcode once).

use crate::db::{now_ms, Db};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::Duration;

// ------------------------------------------------------------------ settings

/// `[devices]` in `.gamedev-agent/project.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceSettings {
    /// Android application id override (empty = PlayerSettings `applicationIdentifier`).
    pub android_package: String,
    /// iOS bundle id override (empty = PlayerSettings).
    pub ios_bundle_id: String,
    /// Also list adb devices connected over the network (wireless debugging you enabled
    /// yourself). Off by default: the studio is USB-only and never enables network adb.
    pub allow_network_devices: bool,
    /// Seconds between performance samples while sampling is on.
    pub perf_interval_sec: u64,
}

impl Default for DeviceSettings {
    fn default() -> Self {
        Self { android_package: String::new(), ios_bundle_id: String::new(), allow_network_devices: false, perf_interval_sec: 5 }
    }
}

impl DeviceSettings {
    pub const TABLE: &'static str = "devices";

    pub fn load(root: &Path) -> Self {
        let mut s: Self = crate::capabilities::ProjectCapabilities::feature(root, Self::TABLE);
        s.perf_interval_sec = s.perf_interval_sec.clamp(2, 120);
        s
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        crate::capabilities::ProjectCapabilities::set_feature(root, Self::TABLE, self)
    }
}

// ------------------------------------------------------------ player settings

/// The bits of `ProjectSettings/ProjectSettings.asset` device testing needs.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct PlayerInfo {
    pub company: String,
    pub product: String,
    /// `applicationIdentifier` per platform key (`Android`, `iPhone`, `Standalone`).
    pub identifiers: Vec<(String, String)>,
}

impl PlayerInfo {
    pub fn read(root: &Path) -> Self {
        std::fs::read_to_string(root.join("ProjectSettings/ProjectSettings.asset")).map(|t| Self::parse(&t)).unwrap_or_default()
    }

    /// Unity YAML, read line-wise (the file is large; only top-level PlayerSettings keys matter).
    pub fn parse(text: &str) -> Self {
        let mut out = Self::default();
        let mut lines = text.lines().peekable();
        while let Some(line) = lines.next() {
            let t = line.trim_start();
            let indent = line.len() - t.len();
            if let Some(v) = t.strip_prefix("companyName:") {
                out.company = unquote(v);
            } else if let Some(v) = t.strip_prefix("productName:") {
                out.product = unquote(v);
            } else if let Some(v) = t.strip_prefix("applicationIdentifier:") {
                let v = v.trim();
                if !v.is_empty() && v != "{}" {
                    continue;
                }
                while let Some(next) = lines.peek() {
                    let nt = next.trim_start();
                    if nt.is_empty() || next.len() - nt.len() <= indent {
                        break;
                    }
                    if let Some((k, v)) = nt.split_once(':') {
                        out.identifiers.push((k.trim().to_owned(), unquote(v)));
                    }
                    lines.next();
                }
            }
        }
        out
    }

    pub fn identifier(&self, platform: &str) -> Option<&str> {
        self.identifiers.iter().find(|(k, _)| k == platform).map(|(_, v)| v.as_str()).filter(|v| !v.is_empty())
    }

    /// Unity's default when no identifier is set: `com.<Company>.<Product>` with characters
    /// that are not letters/digits/underscore removed from each part.
    pub fn default_identifier(&self) -> String {
        let clean = |s: &str, fallback: &str| {
            let c: String = s.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
            match c {
                c if c.is_empty() => fallback.to_owned(),
                c if c.starts_with(|ch: char| ch.is_ascii_digit()) => format!("_{c}"),
                c => c,
            }
        };
        format!("com.{}.{}", clean(&self.company, "DefaultCompany"), clean(&self.product, "Game"))
    }

    pub fn android_package(&self, settings: &DeviceSettings) -> String {
        let o = settings.android_package.trim();
        if !o.is_empty() {
            return o.to_owned();
        }
        self.identifier("Android").map(str::to_owned).unwrap_or_else(|| self.default_identifier())
    }

    pub fn ios_bundle_id(&self, settings: &DeviceSettings) -> String {
        let o = settings.ios_bundle_id.trim();
        if !o.is_empty() {
            return o.to_owned();
        }
        self.identifier("iPhone").or_else(|| self.identifier("iOS")).map(str::to_owned).unwrap_or_else(|| self.default_identifier())
    }
}

fn unquote(v: &str) -> String {
    v.trim().trim_matches('"').trim_matches('\'').to_owned()
}

/// Android application ids: dot-separated segments of `[A-Za-z][A-Za-z0-9_]*`, at least two.
pub fn valid_android_package(p: &str) -> bool {
    let parts: Vec<&str> = p.split('.').collect();
    parts.len() >= 2
        && parts.iter().all(|s| {
            let mut c = s.chars();
            c.next().is_some_and(|f| f.is_ascii_alphabetic()) && c.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        })
}

// ------------------------------------------------------------------ adb discovery

fn exe(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_owned() }
}

/// Where adb may live, most specific first: the Editor's Android module, the SDK env vars,
/// then `PATH` entries. Pure (env passed in) so it is testable.
pub fn adb_candidates(editor: Option<&Path>, env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let adb = exe("adb");
    let mut out = vec![];
    if let Some(e) = editor {
        for d in crate::build_targets::playback_engine_dirs(e) {
            out.push(d.join("AndroidPlayer").join("SDK").join("platform-tools").join(&adb));
        }
    }
    for var in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Some(v) = env(var).filter(|v| !v.trim().is_empty()) {
            out.push(PathBuf::from(v).join("platform-tools").join(&adb));
        }
    }
    if let Some(path) = env("PATH") {
        out.extend(std::env::split_paths(&path).map(|d| d.join(&adb)));
    }
    out
}

pub fn find_adb(editor: Option<&Path>) -> Option<PathBuf> {
    adb_candidates(editor, &|k| std::env::var(k).ok()).into_iter().find(|p| p.is_file())
}

// ------------------------------------------------------------------ adb devices

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AdbDevice {
    pub serial: String,
    /// `device`, `unauthorized`, `offline`, `no permissions (…)`, …
    pub state: String,
    pub model: String,
    pub product: String,
    pub device: String,
    pub transport_id: String,
    /// `usb:1-1` when adb reports it.
    pub usb: String,
    /// Reached over the network (wireless debugging / `adb connect`), not USB.
    pub network: bool,
    pub emulator: bool,
}

impl AdbDevice {
    pub fn label(&self) -> String {
        let name = if self.model.is_empty() { self.serial.clone() } else { self.model.replace('_', " ") };
        format!("{name} ({})", self.serial)
    }

    /// Ready for install/launch: authorized, and USB (or an emulator on this machine) unless
    /// network devices are explicitly allowed.
    pub fn usable(&self, allow_network: bool) -> bool {
        self.state == "device" && (!self.network || allow_network)
    }

    pub fn hint(&self) -> Option<&'static str> {
        match self.state.as_str() {
            "device" if self.network => Some("connected over the network — ignored unless [devices] allow_network_devices = true (the studio itself only uses USB)"),
            "device" => None,
            "unauthorized" => Some("unlock the device and accept the \"Allow USB debugging?\" prompt"),
            "offline" => Some("device offline — reconnect the cable or restart adb"),
            s if s.starts_with("no permissions") => Some("no permission to access the USB device (Linux: add a udev rule for your phone's vendor id)"),
            _ => Some("not ready"),
        }
    }
}

fn is_network_serial(s: &str) -> bool {
    if s.contains("._adb-tls-connect._tcp") || s.contains("._adb._tcp") {
        return true;
    }
    // host:port (IPv4, hostname or [IPv6]:port)
    match s.rsplit_once(':') {
        Some((host, port)) => !host.is_empty() && !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()),
        None => false,
    }
}

/// `adb devices -l` output.
pub fn parse_adb_devices(text: &str) -> Vec<AdbDevice> {
    const KEYS: [&str; 5] = ["usb:", "product:", "model:", "device:", "transport_id:"];
    let mut out = vec![];
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with("List of devices") || l.starts_with('*') || l.starts_with("adb ") {
            continue;
        }
        let mut toks = l.split_whitespace();
        let Some(serial) = toks.next() else { continue };
        let rest: Vec<&str> = toks.collect();
        if rest.is_empty() {
            continue;
        }
        let split = rest.iter().position(|t| KEYS.iter().any(|k| t.starts_with(k))).unwrap_or(rest.len());
        let state = rest[..split].join(" ");
        let mut d = AdbDevice {
            serial: serial.to_owned(),
            state,
            model: String::new(),
            product: String::new(),
            device: String::new(),
            transport_id: String::new(),
            usb: String::new(),
            network: is_network_serial(serial),
            emulator: serial.starts_with("emulator-"),
        };
        for t in &rest[split..] {
            if let Some((k, v)) = t.split_once(':') {
                match k {
                    "usb" => d.usb = t.to_string(),
                    "product" => d.product = v.to_owned(),
                    "model" => d.model = v.to_owned(),
                    "device" => d.device = v.to_owned(),
                    "transport_id" => d.transport_id = v.to_owned(),
                    _ => {}
                }
            }
        }
        out.push(d);
    }
    out
}

// ------------------------------------------------------------------ adb commands

fn with_serial(serial: &str, args: &[&str]) -> Vec<String> {
    let mut v = vec!["-s".to_owned(), serial.to_owned()];
    v.extend(args.iter().map(|s| s.to_string()));
    v
}

/// POSIX single-quote for the device shell (`adb shell` joins its arguments into one line).
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

pub fn devices_args() -> Vec<String> {
    vec!["devices".into(), "-l".into()]
}

pub fn install_args(serial: &str, apk: &Path) -> Vec<String> {
    let mut v = with_serial(serial, &["install", "-r"]);
    v.push(apk.display().to_string());
    v
}

/// Launch through the launcher intent (works for UnityPlayerActivity and GameActivity alike).
pub fn launch_args(serial: &str, package: &str) -> Vec<String> {
    with_serial(serial, &["shell", "monkey", "-p", package, "-c", "android.intent.category.LAUNCHER", "1"])
}

pub fn force_stop_args(serial: &str, package: &str) -> Vec<String> {
    with_serial(serial, &["shell", "am", "force-stop", package])
}

pub fn pidof_args(serial: &str, package: &str) -> Vec<String> {
    with_serial(serial, &["shell", "pidof", package])
}

/// Stream from the newest line on (`-T 1`), never clearing the device's buffers.
pub fn logcat_args(serial: &str) -> Vec<String> {
    with_serial(serial, &["logcat", "-v", "threadtime", "-T", "1"])
}

pub fn screencap_args(serial: &str) -> Vec<String> {
    with_serial(serial, &["exec-out", "screencap", "-p"])
}

pub fn gfxinfo_args(serial: &str, package: &str, framestats: bool) -> Vec<String> {
    let mut v = with_serial(serial, &["shell", "dumpsys", "gfxinfo", package]);
    if framestats {
        v.push("framestats".into());
    }
    v
}

pub fn gfxinfo_reset_args(serial: &str, package: &str) -> Vec<String> {
    with_serial(serial, &["shell", "dumpsys", "gfxinfo", package, "reset"])
}

pub fn meminfo_args(serial: &str, package: &str) -> Vec<String> {
    with_serial(serial, &["shell", "dumpsys", "meminfo", package])
}

pub fn sf_list_args(serial: &str) -> Vec<String> {
    with_serial(serial, &["shell", "dumpsys", "SurfaceFlinger", "--list"])
}

pub fn sf_latency_args(serial: &str, layer: &str, clear: bool) -> Vec<String> {
    let mut v = with_serial(serial, &["shell", "dumpsys", "SurfaceFlinger", if clear { "--latency-clear" } else { "--latency" }]);
    v.push(sh_quote(layer));
    v
}

// ------------------------------------------------------------------ logcat

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LogLine {
    /// `MM-DD HH:MM:SS.mmm` (device local time).
    pub time: String,
    pub pid: u32,
    pub tid: u32,
    /// `V D I W E F` (`A` = assert, shown as F).
    pub level: char,
    pub tag: String,
    pub msg: String,
}

impl LogLine {
    pub fn rank(&self) -> u8 {
        level_rank(self.level)
    }
}

pub fn level_rank(l: char) -> u8 {
    match l {
        'V' => 0,
        'D' => 1,
        'I' => 2,
        'W' => 3,
        'E' => 4,
        _ => 5, // F, A
    }
}

/// One `logcat -v threadtime` line: `12-11 20:31:05.123  1234  1250 E Unity   : message`.
pub fn parse_logcat_line(line: &str) -> Option<LogLine> {
    let line = line.trim_end_matches(['\r', '\n']);
    let mut it = line.splitn(3, char::is_whitespace);
    let date = it.next()?;
    let time = it.next()?;
    if date.len() != 5 || date.as_bytes()[2] != b'-' || !time.contains(':') {
        return None;
    }
    let rest = it.next()?.trim_start();
    let mut f = rest.splitn(2, char::is_whitespace);
    let pid: u32 = f.next()?.parse().ok()?;
    let rest = f.next()?.trim_start();
    let mut f = rest.splitn(2, char::is_whitespace);
    let tid: u32 = f.next()?.parse().ok()?;
    let rest = f.next()?.trim_start();
    let mut chars = rest.chars();
    let level = chars.next()?;
    if !"VDIWEFA".contains(level) || !chars.next().is_some_and(char::is_whitespace) {
        return None;
    }
    let rest = &rest[2..];
    let (tag, msg) = match rest.find(": ") {
        Some(i) => (rest[..i].trim(), &rest[i + 2..]),
        None => (rest.trim_end_matches(':').trim(), ""),
    };
    Some(LogLine { time: format!("{date} {time}"), pid, tid, level: if level == 'A' { 'F' } else { level }, tag: tag.to_owned(), msg: msg.to_owned() })
}

/// Tags that matter even when the line is not from the app's pid (crash reporters).
pub const CRASH_TAGS: [&str; 5] = ["DEBUG", "libc", "crash_dump64", "crash_dump32", "AndroidRuntime"];

/// Keep a line in the Devices view: from the app's process, a Unity line, or crash-reporter
/// output that names the package.
pub fn relevant(line: &LogLine, pid: Option<u32>, package: &str) -> bool {
    if pid == Some(line.pid) {
        return true;
    }
    if line.tag == "Unity" || line.tag == "IL2CPP" || line.tag == "il2cpp" {
        return pid.is_none();
    }
    CRASH_TAGS.contains(&line.tag.as_str()) && (!package.is_empty() && line.msg.contains(package))
}

// ------------------------------------------------------------------ crash detection

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CrashKind {
    /// Unhandled C# exception logged by Unity.
    Managed,
    /// Native signal (SIGSEGV, SIGABRT …) with a tombstone backtrace.
    Native,
    /// Java/Kotlin `FATAL EXCEPTION` (plugin or activity code).
    Java,
}

impl CrashKind {
    pub fn label(self) -> &'static str {
        match self {
            CrashKind::Managed => "C# exception",
            CrashKind::Native => "native crash",
            CrashKind::Java => "Java crash",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DeviceCrash {
    pub kind: CrashKind,
    pub headline: String,
    pub time: String,
    pub pid: u32,
    /// Message text of every line, logcat prefixes stripped.
    pub lines: Vec<String>,
}

impl DeviceCrash {
    /// Player.log-style text (managed: `Type: message` + `  at …` frames; native: the
    /// `Fatal signal` line + tombstone), so the crash importer can read it like a Player.log.
    pub fn to_log_text(&self, device: &str, package: &str) -> String {
        let mut s = format!("# {} on {device} ({package}) at {} — captured from logcat by GameDev Agent Studio\n", self.kind.label(), self.time);
        for l in &self.lines {
            s.push_str(l);
            s.push('\n');
        }
        s
    }

    pub fn file_name(&self, serial: &str) -> String {
        let safe = |s: &str| s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect::<String>();
        format!("{}-{}-{}.log", safe(serial), safe(&self.time), match self.kind {
            CrashKind::Managed => "managed",
            CrashKind::Native => "native",
            CrashKind::Java => "java",
        })
    }
}

const MAX_CRASH_LINES: usize = 200;

/// Is `msg` the first line of a C# exception (`NullReferenceException: …`,
/// `Rethrow as …` excluded)?
pub fn is_exception_headline(msg: &str) -> bool {
    let head = msg.trim_start();
    let Some((ty, _)) = head.split_once(": ") else {
        return head.ends_with("Exception") && !head.contains(' ');
    };
    !ty.contains(' ') && (ty.ends_with("Exception") || ty.ends_with("Error")) && ty.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
}

fn is_managed_frame(msg: &str) -> bool {
    let t = msg.trim_start();
    t.starts_with("at ")
        || t.starts_with("Rethrow as ")
        || t.contains(" (at ")
        || t.contains("[0x")
        || t.starts_with("UnityEngine.")
        || t.starts_with("System.")
        || (t.ends_with(')') && t.contains(" ("))
        || t.contains(" in <")
}

#[derive(Debug, Default)]
enum Open {
    #[default]
    None,
    Managed { tid: u32, crash: DeviceCrash },
    Native { crash: DeviceCrash },
    Java { crash: DeviceCrash },
}

/// Feed logcat lines in order; finished crashes come out of [`CrashDetector::push`] /
/// [`CrashDetector::flush`].
#[derive(Debug, Default)]
pub struct CrashDetector {
    open: Open,
    /// Package whose crashes count (native/Java crash lines name it).
    pub package: String,
    pub pid: Option<u32>,
}

impl CrashDetector {
    pub fn new(package: &str) -> Self {
        Self { open: Open::None, package: package.to_owned(), pid: None }
    }

    fn ours(&self, line: &LogLine) -> bool {
        self.pid.is_none_or(|p| p == line.pid) || (!self.package.is_empty() && line.msg.contains(&self.package))
    }

    /// Returns a crash when `line` ends one (the line itself may start the next).
    pub fn push(&mut self, line: &LogLine) -> Option<DeviceCrash> {
        // continue an open block?
        let mut done = None;
        match &mut self.open {
            Open::Managed { tid, crash } => {
                if line.tag == "Unity" && line.tid == *tid && (is_managed_frame(&line.msg) || line.msg.trim().is_empty()) && crash.lines.len() < MAX_CRASH_LINES {
                    if !line.msg.trim().is_empty() {
                        crash.lines.push(line.msg.clone());
                    }
                    return None;
                }
                done = Some(std::mem::take(&mut self.open));
            }
            Open::Native { crash } => {
                if matches!(line.tag.as_str(), "DEBUG" | "crash_dump64" | "crash_dump32" | "libc") && crash.lines.len() < MAX_CRASH_LINES {
                    crash.lines.push(line.msg.clone());
                    return None;
                }
                done = Some(std::mem::take(&mut self.open));
            }
            Open::Java { crash } => {
                if line.tag == "AndroidRuntime" && crash.lines.len() < MAX_CRASH_LINES {
                    crash.lines.push(line.msg.clone());
                    return None;
                }
                done = Some(std::mem::take(&mut self.open));
            }
            Open::None => {}
        }
        let finished = done.and_then(Self::finish);
        self.start(line);
        finished
    }

    fn start(&mut self, line: &LogLine) {
        let new = |kind, headline: &str| DeviceCrash { kind, headline: headline.to_owned(), time: line.time.clone(), pid: line.pid, lines: vec![line.msg.clone()] };
        if line.tag == "Unity" && line.rank() >= 4 && is_exception_headline(&line.msg) && self.ours(line) {
            self.open = Open::Managed { tid: line.tid, crash: new(CrashKind::Managed, line.msg.trim()) };
        } else if line.tag == "libc" && line.msg.starts_with("Fatal signal") && self.ours(line) {
            self.open = Open::Native { crash: new(CrashKind::Native, line.msg.trim()) };
        } else if line.tag == "DEBUG" && line.msg.trim_start().starts_with("*** *** ***") && self.pid.is_none() {
            self.open = Open::Native { crash: new(CrashKind::Native, "native crash (tombstone)") };
        } else if line.tag == "AndroidRuntime" && line.msg.starts_with("FATAL EXCEPTION") {
            self.open = Open::Java { crash: new(CrashKind::Java, line.msg.trim()) };
        }
    }

    fn finish(open: Open) -> Option<DeviceCrash> {
        match open {
            Open::Managed { crash, .. } => Some(crash),
            Open::Native { mut crash } => {
                // a tombstone that turns out to be another process's is dropped by the caller's
                // package check; refine the headline from the signal line when we only saw DEBUG
                if let Some(sig) = crash.lines.iter().find(|l| l.contains("signal ") && l.contains("SIG")) {
                    if crash.headline.starts_with("native crash") {
                        crash.headline = sig.trim().to_owned();
                    }
                }
                Some(crash)
            }
            Open::Java { mut crash } => {
                if let Some(ex) = crash.lines.iter().skip(1).find(|l| !l.starts_with("Process:") && !l.trim_start().starts_with("at ")) {
                    crash.headline = format!("{}: {}", crash.headline, ex.trim());
                }
                Some(crash)
            }
            Open::None => None,
        }
    }

    /// Finish whatever is open (stream ended / idle).
    pub fn flush(&mut self) -> Option<DeviceCrash> {
        Self::finish(std::mem::take(&mut self.open))
    }

    /// Native/Java crash blocks are only ours when some line names the package or pid.
    pub fn concerns(&self, c: &DeviceCrash) -> bool {
        match c.kind {
            CrashKind::Managed => true,
            _ => {
                (!self.package.is_empty() && c.lines.iter().any(|l| l.contains(&self.package)))
                    || self.pid.is_some_and(|p| c.pid == p || c.lines.iter().any(|l| l.contains(&format!("pid: {p},")) || l.contains(&format!("PID: {p}"))))
            }
        }
    }
}

// ------------------------------------------------------------------ performance

/// Frame durations (ms) from `dumpsys gfxinfo <pkg> framestats` `---PROFILEDATA---` blocks:
/// `FrameCompleted - IntendedVsync` per row, rows with non-zero `Flags` skipped (AOSP marks
/// those frames as not representative).
pub fn parse_framestats(text: &str) -> Vec<f64> {
    let mut out = vec![];
    let mut in_block = false;
    let mut cols: Option<(usize, usize, usize)> = None;
    for line in text.lines() {
        let l = line.trim();
        if l == "---PROFILEDATA---" {
            in_block = !in_block;
            cols = None;
            continue;
        }
        if !in_block || l.is_empty() {
            continue;
        }
        let fields: Vec<&str> = l.split(',').map(str::trim).collect();
        match cols {
            None => {
                let idx = |n: &str| fields.iter().position(|f| *f == n);
                if let (Some(fl), Some(iv), Some(fc)) = (idx("Flags"), idx("IntendedVsync"), idx("FrameCompleted")) {
                    cols = Some((fl, iv, fc));
                }
            }
            Some((fl, iv, fc)) => {
                let num = |i: usize| fields.get(i).and_then(|v| v.parse::<i64>().ok());
                if let (Some(flags), Some(start), Some(end)) = (num(fl), num(iv), num(fc)) {
                    if flags == 0 && end > start {
                        out.push((end - start) as f64 / 1e6);
                    }
                }
            }
        }
    }
    out
}

/// The summary part of `dumpsys gfxinfo` (`ProfileData::dump`).
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct GfxSummary {
    pub total_frames: Option<u64>,
    pub janky_frames: Option<u64>,
    pub janky_percent: Option<f64>,
    pub p50_ms: Option<f64>,
    pub p90_ms: Option<f64>,
    pub p95_ms: Option<f64>,
    pub p99_ms: Option<f64>,
}

pub fn parse_gfx_summary(text: &str) -> GfxSummary {
    let mut s = GfxSummary::default();
    let ms = |v: &str| v.trim().trim_end_matches("ms").trim().parse::<f64>().ok();
    for line in text.lines() {
        let l = line.trim();
        if let Some(v) = l.strip_prefix("Total frames rendered:") {
            s.total_frames = s.total_frames.or(v.trim().parse().ok());
        } else if let Some(v) = l.strip_prefix("Janky frames:") {
            // "Janky frames: 12 (3.45%)"
            let v = v.trim();
            s.janky_frames = s.janky_frames.or(v.split_whitespace().next().and_then(|n| n.parse().ok()));
            s.janky_percent = s.janky_percent.or(v.split_once('(').and_then(|(_, p)| p.trim_end_matches(')').trim_end_matches('%').parse().ok()));
        } else if let Some(v) = l.strip_prefix("50th percentile:") {
            s.p50_ms = s.p50_ms.or(ms(v));
        } else if let Some(v) = l.strip_prefix("90th percentile:") {
            s.p90_ms = s.p90_ms.or(ms(v));
        } else if let Some(v) = l.strip_prefix("95th percentile:") {
            s.p95_ms = s.p95_ms.or(ms(v));
        } else if let Some(v) = l.strip_prefix("99th percentile:") {
            s.p99_ms = s.p99_ms.or(ms(v));
        }
    }
    s
}

/// `dumpsys SurfaceFlinger --latency <layer>`: line 1 = refresh period (ns), then
/// `desiredPresent \t actualPresent \t frameReady` rows. Returns intervals between
/// consecutive real presents (ms); pending (`INT64_MAX`) and empty (0) rows are skipped.
pub fn parse_sf_latency(text: &str) -> (Option<f64>, Vec<f64>) {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let period = lines.next().and_then(|l| l.parse::<i64>().ok()).filter(|p| *p > 0).map(|p| p as f64 / 1e6);
    let mut presents: Vec<i64> = lines
        .filter_map(|l| {
            let f: Vec<i64> = l.split_whitespace().filter_map(|x| x.parse().ok()).collect();
            (f.len() == 3).then(|| f[1])
        })
        .filter(|t| *t > 0 && *t != i64::MAX)
        .collect();
    presents.sort_unstable();
    presents.dedup();
    let intervals = presents.windows(2).map(|w| (w[1] - w[0]) as f64 / 1e6).filter(|d| *d > 0.0 && *d < 2000.0).collect();
    (period, intervals)
}

/// Pick the app's SurfaceView layer from `dumpsys SurfaceFlinger --list` (newer Android adds
/// a `(BLAST)` child that carries the frame stats). Heuristic — verify on your devices.
pub fn pick_unity_layer(list: &str, package: &str) -> Option<String> {
    let names: Vec<String> = list
        .lines()
        .filter(|l| l.contains(package))
        .filter_map(|l| {
            let start = l.find("SurfaceView")?;
            let tail = &l[start..];
            // name ends at "#<digits>" (layer id suffix) or the end of the token
            let end = tail.find('#').map(|h| h + 1 + tail[h + 1..].chars().take_while(char::is_ascii_digit).count()).unwrap_or_else(|| tail.find(char::is_whitespace).unwrap_or(tail.len()));
            Some(tail[..end].trim_end_matches(['}', ',', ' ']).to_owned())
        })
        .collect();
    names.iter().find(|n| n.contains("(BLAST)")).or_else(|| names.first()).cloned()
}

/// Nearest-rank percentile of unsorted values.
pub fn percentile(values: &[f64], p: f64) -> Option<f64> {
    let mut v: Vec<f64> = values.iter().copied().filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    let rank = ((p / 100.0) * v.len() as f64).ceil() as usize;
    Some(v[rank.clamp(1, v.len()) - 1])
}

/// `dumpsys meminfo <pkg>` (KB). Works with the classic table (`TOTAL` row, first column =
/// PSS total) and the newer "App Summary" block.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct MemInfo {
    pub total_pss_kb: Option<u64>,
    pub java_heap_kb: Option<u64>,
    pub native_heap_kb: Option<u64>,
    pub graphics_kb: Option<u64>,
    pub code_kb: Option<u64>,
    pub stack_kb: Option<u64>,
}

fn first_number(s: &str) -> Option<u64> {
    let t = s.trim_start();
    let digits: String = t.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

pub fn parse_meminfo(text: &str) -> MemInfo {
    let mut m = MemInfo::default();
    let mut summary = false;
    let (mut egl, mut gl, mut gfx) = (None, None, None);
    let mut table_native = None;
    let mut table_dalvik = None;
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with("App Summary") {
            summary = true;
            continue;
        }
        if let Some(i) = l.find("TOTAL PSS:") {
            m.total_pss_kb = first_number(&l[i + "TOTAL PSS:".len()..]);
            continue;
        }
        if summary {
            let take = |k: &str| l.strip_prefix(k).and_then(first_number);
            if let Some(v) = take("Java Heap:") {
                m.java_heap_kb = Some(v);
            } else if let Some(v) = take("Native Heap:") {
                m.native_heap_kb = Some(v);
            } else if let Some(v) = take("Graphics:") {
                m.graphics_kb = Some(v);
            } else if let Some(v) = take("Code:") {
                m.code_kb = Some(v);
            } else if let Some(v) = take("Stack:") {
                m.stack_kb = Some(v);
            }
            continue;
        }
        let row = |name: &str| l.strip_prefix(name).filter(|r| r.starts_with(char::is_whitespace)).and_then(first_number);
        if let Some(v) = row("TOTAL") {
            m.total_pss_kb.get_or_insert(v);
        } else if let Some(v) = row("Native Heap") {
            table_native = Some(v);
        } else if let Some(v) = row("Dalvik Heap") {
            table_dalvik = Some(v);
        } else if let Some(v) = row("EGL mtrack") {
            egl = Some(v);
        } else if let Some(v) = row("GL mtrack") {
            gl = Some(v);
        } else if let Some(v) = row("Gfx dev") {
            gfx = Some(v);
        } else if let Some(v) = row("Stack") {
            m.stack_kb.get_or_insert(v);
        }
    }
    m.native_heap_kb = m.native_heap_kb.or(table_native);
    m.java_heap_kb = m.java_heap_kb.or(table_dalvik);
    if m.graphics_kb.is_none() && (egl.is_some() || gl.is_some() || gfx.is_some()) {
        m.graphics_kb = Some(egl.unwrap_or(0) + gl.unwrap_or(0) + gfx.unwrap_or(0));
    }
    m
}

/// One performance sample of the app on a device.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct PerfSample {
    pub ts_ms: i64,
    pub serial: String,
    pub model: String,
    pub package: String,
    /// `surfaceflinger`, `framestats` or `gfxinfo-summary`.
    pub source: String,
    pub frames: u64,
    pub p50_ms: Option<f64>,
    pub p95_ms: Option<f64>,
    pub p99_ms: Option<f64>,
    pub janky_percent: Option<f64>,
    pub mem: MemInfo,
}

impl PerfSample {
    /// Key used in the Performance tab (`perf_runs.scene`).
    pub fn scene_key(&self) -> String {
        format!("device: {} ({})", if self.model.is_empty() { &self.serial } else { &self.model }, self.package)
    }

    /// Build a sample from frame times; `budget_ms` (e.g. 16.6) gives the janky share when the
    /// source has no jank count of its own.
    pub fn from_frames(source: &str, frames: &[f64], budget_ms: f64) -> Self {
        let janky = (!frames.is_empty()).then(|| frames.iter().filter(|f| **f > budget_ms).count() as f64 * 100.0 / frames.len() as f64);
        Self {
            source: source.into(),
            frames: frames.len() as u64,
            p50_ms: percentile(frames, 50.0),
            p95_ms: percentile(frames, 95.0),
            p99_ms: percentile(frames, 99.0),
            janky_percent: janky,
            ..Default::default()
        }
    }
}

/// Persist a sample: one `device_perf` row (with memory) and one `perf_runs` row keyed by
/// [`PerfSample::scene_key`], so device frame times show up in the Performance tab and get the
/// regression rule. `budget_ms` decides the row's pass flag (p95 within budget).
pub fn record_sample(db: &Db, idea: Option<&str>, s: &PerfSample, budget_ms: f64) -> Result<Option<crate::perf::Regression>> {
    db.with(|c| {
        c.execute(
            "INSERT INTO device_perf(ts_ms,serial,model,package,source,frames,p50_ms,p95_ms,p99_ms,janky_pct,pss_kb,java_kb,native_kb,graphics_kb)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
            rusqlite::params![
                if s.ts_ms > 0 { s.ts_ms } else { now_ms() },
                s.serial,
                s.model,
                s.package,
                s.source,
                s.frames as i64,
                s.p50_ms,
                s.p95_ms,
                s.p99_ms,
                s.janky_percent,
                s.mem.total_pss_kb.map(|v| v as i64),
                s.mem.java_heap_kb.map(|v| v as i64),
                s.mem.native_heap_kb.map(|v| v as i64),
                s.mem.graphics_kb.map(|v| v as i64)
            ],
        )
        .map(|_| ())
    })?;
    if s.frames == 0 && s.p95_ms.is_none() {
        return Ok(None);
    }
    let capture = serde_json::json!({
        "scenePath": s.scene_key(),
        "frames": s.frames.max(1),
        "frameTimeMs": {"p50": s.p50_ms, "p95": s.p95_ms, "p99": s.p99_ms},
    });
    let pass = s.p95_ms.is_some_and(|p| p <= budget_ms);
    crate::perf::record_profiler_run(db, idea, &capture, &serde_json::json!({ "pass": pass }))
}

/// Newest-last device samples for one device+package (for the Devices tab charts).
pub fn device_history(db: &Db, serial: &str, package: &str, limit: usize) -> Result<Vec<PerfSample>> {
    db.with(|c| {
        let mut st = c.prepare(
            "SELECT ts_ms,serial,model,package,source,frames,p50_ms,p95_ms,p99_ms,janky_pct,pss_kb,java_kb,native_kb,graphics_kb
             FROM device_perf WHERE serial=?1 AND package=?2 ORDER BY id DESC LIMIT ?3",
        )?;
        let rows = st.query_map(rusqlite::params![serial, package, limit as i64], |r| {
            let kb = |i: usize| r.get::<_, Option<i64>>(i).map(|v| v.map(|x| x.max(0) as u64));
            Ok(PerfSample {
                ts_ms: r.get(0)?,
                serial: r.get(1)?,
                model: r.get(2)?,
                package: r.get(3)?,
                source: r.get(4)?,
                frames: r.get::<_, i64>(5)?.max(0) as u64,
                p50_ms: r.get(6)?,
                p95_ms: r.get(7)?,
                p99_ms: r.get(8)?,
                janky_percent: r.get(9)?,
                mem: MemInfo { total_pss_kb: kb(10)?, java_heap_kb: kb(11)?, native_heap_kb: kb(12)?, graphics_kb: kb(13)?, ..Default::default() },
            })
        })?;
        let mut v: Vec<PerfSample> = rows.collect::<rusqlite::Result<_>>()?;
        v.reverse();
        Ok(v)
    })
}

// ------------------------------------------------------------------ adb runner

/// Thin async wrapper around one adb binary (no shell; every argument passed as-is).
#[derive(Debug, Clone)]
pub struct Adb {
    pub exe: PathBuf,
}

const ADB_TIMEOUT: Duration = Duration::from_secs(30);

impl Adb {
    pub fn new(exe: impl Into<PathBuf>) -> Self {
        Self { exe: exe.into() }
    }

    pub async fn run(&self, args: &[String], timeout: Duration) -> Result<std::process::Output> {
        let mut cmd = studio_proc::tokio_command(&self.exe);
        cmd.args(args).stdin(std::process::Stdio::null()).kill_on_drop(true);
        let out = tokio::time::timeout(timeout, cmd.output()).await.with_context(|| format!("adb {} timed out", args.join(" ")))?.with_context(|| format!("running {}", self.exe.display()))?;
        Ok(out)
    }

    async fn text(&self, args: &[String], timeout: Duration) -> Result<String> {
        let out = self.run(args, timeout).await?;
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            bail!("adb {} failed: {}", args.iter().skip(2).cloned().collect::<Vec<_>>().join(" "), err.trim().lines().last().unwrap_or(stdout.trim()));
        }
        Ok(stdout)
    }

    pub async fn devices(&self) -> Result<Vec<AdbDevice>> {
        Ok(parse_adb_devices(&self.text(&devices_args(), ADB_TIMEOUT).await?))
    }

    /// `adb install -r`. `.aab` bundles can't be installed directly.
    pub async fn install(&self, serial: &str, apk: &Path) -> Result<()> {
        ensure_apk(apk)?;
        let out = self.text(&install_args(serial, apk), Duration::from_secs(600)).await?;
        if !out.contains("Success") {
            bail!("adb install did not report Success: {}", out.trim().lines().last().unwrap_or(""));
        }
        Ok(())
    }

    pub async fn launch(&self, serial: &str, package: &str) -> Result<()> {
        let out = self.text(&launch_args(serial, package), ADB_TIMEOUT).await?;
        if out.contains("No activities found") || out.contains("monkey aborted") {
            bail!("could not launch {package}: is it installed on the device? ({})", out.trim().lines().last().unwrap_or(""));
        }
        Ok(())
    }

    pub async fn force_stop(&self, serial: &str, package: &str) -> Result<()> {
        self.text(&force_stop_args(serial, package), ADB_TIMEOUT).await.map(|_| ())
    }

    /// The app's pid (`None` when it isn't running; `pidof` exits 1 then).
    pub async fn pidof(&self, serial: &str, package: &str) -> Option<u32> {
        let out = self.run(&pidof_args(serial, package), ADB_TIMEOUT).await.ok()?;
        String::from_utf8_lossy(&out.stdout).split_whitespace().next()?.parse().ok()
    }

    /// PNG bytes of the screen.
    pub async fn screencap(&self, serial: &str) -> Result<Vec<u8>> {
        let out = self.run(&screencap_args(serial), ADB_TIMEOUT).await?;
        if !out.stdout.starts_with(b"\x89PNG\r\n\x1a\n") {
            bail!("screencap returned no PNG ({})", String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(out.stdout)
    }

    /// One performance sample over the interval since the previous call (the frame stats are
    /// cleared after reading, so samples don't overlap).
    pub async fn sample(&self, serial: &str, package: &str, budget_ms: f64) -> Result<PerfSample> {
        let mut s = PerfSample::default();
        if let Ok(list) = self.text(&sf_list_args(serial), ADB_TIMEOUT).await {
            if let Some(layer) = pick_unity_layer(&list, package) {
                if let Ok(t) = self.text(&sf_latency_args(serial, &layer, false), ADB_TIMEOUT).await {
                    let (_, frames) = parse_sf_latency(&t);
                    if frames.len() >= 10 {
                        s = PerfSample::from_frames("surfaceflinger", &frames, budget_ms);
                    }
                }
                let _ = self.run(&sf_latency_args(serial, &layer, true), ADB_TIMEOUT).await;
            }
        }
        if s.frames == 0 {
            let t = self.text(&gfxinfo_args(serial, package, true), ADB_TIMEOUT).await?;
            let frames = parse_framestats(&t);
            let sum = parse_gfx_summary(&t);
            if frames.len() >= 10 {
                s = PerfSample::from_frames("framestats", &frames, budget_ms);
                s.janky_percent = sum.janky_percent.or(s.janky_percent);
            } else if sum.total_frames.unwrap_or(0) > 0 {
                s = PerfSample { source: "gfxinfo-summary".into(), frames: sum.total_frames.unwrap_or(0), p50_ms: sum.p50_ms, p95_ms: sum.p95_ms, p99_ms: sum.p99_ms, janky_percent: sum.janky_percent, ..Default::default() };
            }
            let _ = self.run(&gfxinfo_reset_args(serial, package), ADB_TIMEOUT).await;
        }
        if let Ok(t) = self.text(&meminfo_args(serial, package), ADB_TIMEOUT).await {
            s.mem = parse_meminfo(&t);
        }
        s.ts_ms = now_ms();
        s.serial = serial.to_owned();
        s.package = package.to_owned();
        Ok(s)
    }

    /// Start `adb logcat`; the child is killed when the returned value is dropped.
    pub fn logcat(&self, serial: &str) -> Result<tokio::process::Child> {
        let mut cmd = studio_proc::tokio_command(&self.exe);
        cmd.args(logcat_args(serial)).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).kill_on_drop(true);
        cmd.spawn().with_context(|| format!("starting {} logcat", self.exe.display()))
    }
}

pub fn ensure_apk(p: &Path) -> Result<()> {
    match p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("apk") if p.is_file() => Ok(()),
        Some("apk") => bail!("{} does not exist — build Android first", p.display()),
        Some("aab") => bail!("{} is an App Bundle (.aab) — adb installs .apk files; turn off \"App Bundle\" in Ship → Android for device runs", p.display()),
        _ => bail!("{} is not an Android .apk", p.display()),
    }
}

/// Where a crash from the device is written (Unity's `Logs/` folder is git-ignored).
pub fn crash_dir(project: &Path) -> PathBuf {
    project.join("Logs").join("DeviceCrashes")
}

pub fn screenshot_dir(project: &Path) -> PathBuf {
    project.join("Logs").join("DeviceScreenshots")
}

pub fn save_crash(project: &Path, serial: &str, device: &str, package: &str, c: &DeviceCrash) -> Result<PathBuf> {
    let dir = crash_dir(project);
    std::fs::create_dir_all(&dir)?;
    let p = dir.join(c.file_name(serial));
    std::fs::write(&p, c.to_log_text(device, package))?;
    Ok(p)
}

/// Bounded log buffer for the UI.
#[derive(Debug, Default, Clone)]
pub struct LogRing {
    pub lines: VecDeque<LogLine>,
    pub cap: usize,
    pub dropped: u64,
}

impl LogRing {
    pub fn new(cap: usize) -> Self {
        Self { lines: VecDeque::with_capacity(cap.min(4096)), cap: cap.max(1), dropped: 0 }
    }

    pub fn push(&mut self, l: LogLine) {
        if self.lines.len() >= self.cap {
            self.lines.pop_front();
            self.dropped += 1;
        }
        self.lines.push_back(l);
    }
}

// ------------------------------------------------------------------ iOS (macOS)

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IosDevice {
    /// devicectl identifier (used with `--device`).
    pub id: String,
    pub udid: String,
    pub name: String,
    pub model: String,
    pub os: String,
    /// `wired` / `localNetwork` (Xcode-paired; no listener of ours involved).
    pub transport: String,
    pub tunnel: String,
}

impl IosDevice {
    pub fn connected(&self) -> bool {
        self.tunnel == "connected" || (self.tunnel.is_empty() && !self.transport.is_empty())
    }
}

/// `xcrun devicectl list devices --json-output <file>` — field names per Xcode 15/16 output
/// (unverified here; parsed defensively).
pub fn parse_devicectl_devices(json: &str) -> Result<Vec<IosDevice>> {
    let v: serde_json::Value = serde_json::from_str(json).context("devicectl JSON")?;
    let s = |v: &serde_json::Value, p: &str| v.pointer(p).and_then(|x| x.as_str()).unwrap_or("").to_owned();
    let list = v.pointer("/result/devices").and_then(|d| d.as_array()).cloned().unwrap_or_default();
    Ok(list
        .iter()
        .filter(|d| {
            let platform = s(d, "/hardwareProperties/platform");
            platform.is_empty() || platform.eq_ignore_ascii_case("iOS") || platform.eq_ignore_ascii_case("iPadOS")
        })
        .map(|d| IosDevice {
            id: s(d, "/identifier"),
            udid: s(d, "/hardwareProperties/udid"),
            name: s(d, "/deviceProperties/name"),
            model: s(d, "/hardwareProperties/marketingName"),
            os: s(d, "/deviceProperties/osVersionNumber"),
            transport: s(d, "/connectionProperties/transportType"),
            tunnel: s(d, "/connectionProperties/tunnelState"),
        })
        .filter(|d| !d.id.is_empty())
        .collect())
}

pub fn devicectl_list_args(json_out: &Path) -> Vec<String> {
    vec!["devicectl".into(), "list".into(), "devices".into(), "--json-output".into(), json_out.display().to_string()]
}

pub fn devicectl_install_args(device: &str, app: &Path) -> Vec<String> {
    vec!["devicectl".into(), "device".into(), "install".into(), "app".into(), "--device".into(), device.into(), app.display().to_string()]
}

pub fn devicectl_launch_args(device: &str, bundle_id: &str, console: bool) -> Vec<String> {
    let mut v: Vec<String> = vec!["devicectl".into(), "device".into(), "process".into(), "launch".into(), "--device".into(), device.into(), "--terminate-existing".into()];
    if console {
        v.push("--console".into());
    }
    v.push(bundle_id.into());
    v
}

/// Build the Unity-exported Xcode project for one device (explicit click only:
/// `-allowProvisioningUpdates` lets Xcode create/download provisioning profiles for your team).
pub fn xcodebuild_args(ios_build_dir: &Path, udid: &str, derived: &Path) -> Vec<String> {
    vec![
        "-project".into(),
        ios_build_dir.join("Unity-iPhone.xcodeproj").display().to_string(),
        "-scheme".into(),
        "Unity-iPhone".into(),
        "-configuration".into(),
        "Debug".into(),
        "-destination".into(),
        format!("id={udid}"),
        "-derivedDataPath".into(),
        derived.display().to_string(),
        "-allowProvisioningUpdates".into(),
        "build".into(),
    ]
}

/// The `.app` xcodebuild produced (`<derived>/Build/Products/Debug-iphoneos/*.app`).
pub fn built_ios_app(derived: &Path) -> Option<PathBuf> {
    let dir = derived.join("Build").join("Products").join("Debug-iphoneos");
    let mut apps: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "app")).collect();
    apps.sort();
    apps.into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEVICES: &str = "List of devices attached\n\
        R58M123ABC             device usb:1-1 product:beyond1lteeea model:SM_G973F device:beyond1 transport_id:3\n\
        emulator-5554          device product:sdk_gphone64_x86_64 model:sdk_gphone64_x86_64 device:emu64xa transport_id:1\n\
        192.168.1.20:5555      device product:panther model:Pixel_7 device:panther transport_id:4\n\
        adb-28041FDH2000E6-abcd._adb-tls-connect._tcp device product:oriole model:Pixel_6 device:oriole transport_id:5\n\
        0123456789ABCDEF       unauthorized usb:2-3 transport_id:6\n\
        FA6AB0301234           no permissions (missing udev rules? user is in the plugdev group); see [http://developer.android.com/tools/device.html] usb:1-2 transport_id:7\n\n";

    #[test]
    fn parses_adb_devices_and_flags_network_ones() {
        let d = parse_adb_devices(DEVICES);
        assert_eq!(d.len(), 6);
        assert_eq!(d[0].serial, "R58M123ABC");
        assert_eq!(d[0].model, "SM_G973F");
        assert_eq!(d[0].usb, "usb:1-1");
        assert_eq!(d[0].label(), "SM G973F (R58M123ABC)");
        assert!(d[0].usable(false) && !d[0].network);
        assert!(d[1].emulator && d[1].usable(false), "local emulators are fine");
        assert!(d[2].network && !d[2].usable(false) && d[2].usable(true));
        assert!(d[3].network && !d[3].usable(false), "mDNS wireless debugging counts as network");
        assert_eq!(d[4].state, "unauthorized");
        assert!(!d[4].usable(true) && d[4].hint().unwrap().contains("Allow USB debugging"));
        assert!(d[5].state.starts_with("no permissions"), "{}", d[5].state);
        assert_eq!(d[5].usb, "usb:1-2");
        assert!(parse_adb_devices("* daemon not running; starting now at tcp:5037\n* daemon started successfully\nList of devices attached\n").is_empty());
    }

    #[test]
    fn adb_command_lines() {
        assert_eq!(install_args("S1", Path::new("/b/Game.apk")), ["-s", "S1", "install", "-r", "/b/Game.apk"]);
        assert_eq!(launch_args("S1", "com.a.b"), ["-s", "S1", "shell", "monkey", "-p", "com.a.b", "-c", "android.intent.category.LAUNCHER", "1"]);
        assert_eq!(logcat_args("S1"), ["-s", "S1", "logcat", "-v", "threadtime", "-T", "1"]);
        assert_eq!(screencap_args("S1"), ["-s", "S1", "exec-out", "screencap", "-p"]);
        assert_eq!(gfxinfo_args("S1", "com.a.b", true).last().unwrap(), "framestats");
        assert_eq!(sf_latency_args("S1", "SurfaceView[com.a.b/x.Y](BLAST)#12", false).last().unwrap(), "'SurfaceView[com.a.b/x.Y](BLAST)#12'");
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
        for args in [devices_args(), install_args("S", Path::new("a.apk")), logcat_args("S"), launch_args("S", "p.q")] {
            for bad in ["tcpip", "connect", "-a", "pair"] {
                assert!(!args.iter().any(|a| a == bad), "never use network adb: {args:?}");
            }
        }
    }

    #[test]
    fn adb_is_found_in_module_sdk_env_and_path() {
        let env = |k: &str| match k {
            "ANDROID_HOME" => Some("/sdk".to_owned()),
            "PATH" => Some(std::env::join_paths(["/usr/local/bin", "/opt/bin"]).unwrap().to_string_lossy().into_owned()),
            _ => None,
        };
        let c = adb_candidates(Some(Path::new("/Hub/Editor/2022.3.62f3/Editor/Unity.exe")), &env);
        let adb = exe("adb");
        assert_eq!(c[0], PathBuf::from("/Hub/Editor/2022.3.62f3/Editor/Data/PlaybackEngines/AndroidPlayer/SDK/platform-tools").join(&adb));
        assert_eq!(c[1], PathBuf::from("/sdk/platform-tools").join(&adb));
        assert_eq!(c[2], PathBuf::from("/usr/local/bin").join(&adb));
        let mac = adb_candidates(Some(Path::new("/Applications/Unity/Hub/Editor/6000.3.30f1/Unity.app/Contents/MacOS/Unity")), &|_| None);
        assert_eq!(mac[0], PathBuf::from("/Applications/Unity/Hub/Editor/6000.3.30f1/PlaybackEngines/AndroidPlayer/SDK/platform-tools").join(&adb));
        // a real (fake) layout on disk
        let t = tempfile::tempdir().unwrap();
        let editor = t.path().join("Editor/Unity.exe");
        let tools = t.path().join("Editor/Data/PlaybackEngines/AndroidPlayer/SDK/platform-tools");
        std::fs::create_dir_all(&tools).unwrap();
        std::fs::write(tools.join(&adb), b"").unwrap();
        assert_eq!(adb_candidates(Some(&editor), &|_| None).into_iter().find(|p| p.is_file()), Some(tools.join(&adb)));
    }

    fn ll(s: &str) -> LogLine {
        parse_logcat_line(s).unwrap_or_else(|| panic!("unparsed: {s}"))
    }

    #[test]
    fn parses_threadtime_lines() {
        let l = ll("12-11 20:31:05.123  4321  4350 E Unity   : NullReferenceException: Object reference not set to an instance of an object.");
        assert_eq!((l.pid, l.tid, l.level), (4321, 4350, 'E'));
        assert_eq!(l.tag, "Unity");
        assert!(l.msg.starts_with("NullReferenceException:"));
        assert_eq!(l.time, "12-11 20:31:05.123");
        let a = ll("12-11 20:31:05.200   600   600 F libc    : Fatal signal 11 (SIGSEGV), code 1 (SEGV_MAPERR), fault addr 0x0 in tid 4350 (UnityMain), pid 4321 (com.studio.game)");
        assert_eq!((a.level, a.tag.as_str()), ('F', "libc"));
        let tag_with_space = ll("01-02 03:04:05.678  1000  1001 I chatty  : uid=10123(com.x) UnityMain identical 3 lines");
        assert_eq!(tag_with_space.tag, "chatty");
        assert_eq!(ll("01-02 03:04:05.678  1000  1001 A DEBUG   : Abort message").level, 'F');
        assert_eq!(ll("01-02 03:04:05.678  1000  1001 I Unity   : ").msg, "");
        assert!(parse_logcat_line("--------- beginning of main").is_none());
        assert!(parse_logcat_line("garbage").is_none());
        assert!(level_rank('W') < level_rank('E'));
    }

    #[test]
    fn detects_managed_native_and_java_crashes() {
        let log = "\
12-11 20:31:05.100  4321  4350 I Unity   : Player spawned
12-11 20:31:05.123  4321  4350 E Unity   : NullReferenceException: Object reference not set to an instance of an object.
12-11 20:31:05.123  4321  4350 E Unity   :   at PlayerController.Update () [0x0000c] in <2f1c3d1e0b8f4c3a9d5e6f7a8b9c0d1e>:0
12-11 20:31:05.123  4321  4350 E Unity   :   at Game.Loop.Tick () [0x00001] in <2f1c3d1e0b8f4c3a9d5e6f7a8b9c0d1e>:0
12-11 20:31:05.123  4321  4350 E Unity   :
12-11 20:31:05.200  4321  4350 E Unity   : Couldn't load level data
12-11 20:31:06.000  4321  4350 F libc    : Fatal signal 11 (SIGSEGV), code 1 (SEGV_MAPERR), fault addr 0x0 in tid 4350 (UnityMain), pid 4321 (com.studio.game)
12-11 20:31:06.100  9999  9999 F DEBUG   : *** *** *** *** *** *** *** *** *** *** *** *** *** *** *** ***
12-11 20:31:06.100  9999  9999 F DEBUG   : pid: 4321, tid: 4350, name: UnityMain  >>> com.studio.game <<<
12-11 20:31:06.100  9999  9999 F DEBUG   : backtrace:
12-11 20:31:06.100  9999  9999 F DEBUG   :       #00 pc 000000000123abcd  /data/app/~~x==/com.studio.game-1/lib/arm64/libil2cpp.so
12-11 20:31:06.300  1500  1500 I ActivityManager: Process com.studio.game (pid 4321) has died
12-11 20:31:07.000  5555  5555 E AndroidRuntime: FATAL EXCEPTION: main
12-11 20:31:07.000  5555  5555 E AndroidRuntime: Process: com.studio.game, PID: 5555
12-11 20:31:07.000  5555  5555 E AndroidRuntime: java.lang.IllegalStateException: plugin not initialised
12-11 20:31:07.000  5555  5555 E AndroidRuntime: \tat com.studio.plugin.Bridge.call(Bridge.java:42)
12-11 20:31:07.100  1500  1500 I ActivityManager: Start proc
";
        let mut d = CrashDetector::new("com.studio.game");
        let mut crashes = vec![];
        for l in log.lines().filter_map(parse_logcat_line) {
            crashes.extend(d.push(&l));
        }
        crashes.extend(d.flush());
        assert_eq!(crashes.len(), 3, "{crashes:#?}");
        let m = &crashes[0];
        assert_eq!(m.kind, CrashKind::Managed);
        assert!(m.headline.starts_with("NullReferenceException"));
        assert_eq!(m.lines.len(), 3, "headline + 2 frames, blank skipped, next log line not swallowed");
        let text = m.to_log_text("Pixel 7", "com.studio.game");
        assert!(text.contains("NullReferenceException: Object reference") && text.contains("  at PlayerController.Update ()"));
        let n = &crashes[1];
        assert_eq!(n.kind, CrashKind::Native);
        assert!(n.headline.starts_with("Fatal signal 11 (SIGSEGV)"));
        assert!(n.lines.iter().any(|l| l.contains("libil2cpp.so")) && d.concerns(n));
        let j = &crashes[2];
        assert_eq!(j.kind, CrashKind::Java);
        assert!(j.headline.contains("IllegalStateException"), "{}", j.headline);
        assert!(m.file_name("R58M:1").ends_with("-managed.log") && !m.file_name("a/b").contains('/'));
        // a Debug.LogError that is not an exception is no crash
        assert!(!is_exception_headline("Couldn't load level data"));
        assert!(is_exception_headline("ArgumentOutOfRangeException: Index was out of range."));
        assert!(!is_exception_headline("Some Error: not a type"));
        // someone else's tombstone is not ours
        let other = DeviceCrash { kind: CrashKind::Native, headline: "x".into(), time: "t".into(), pid: 1, lines: vec![">>> com.other.app <<<".into()] };
        assert!(!d.concerns(&other));
    }

    #[test]
    fn relevance_filter() {
        let mine = ll("12-11 20:31:05.100  4321  4350 I Unity   : hi");
        let other = ll("12-11 20:31:05.100  1111  1111 I Unity   : other game");
        let sys = ll("12-11 20:31:05.100  1500  1500 I ActivityManager: Displayed com.studio.game/.Main");
        let tomb = ll("12-11 20:31:06.100  9999  9999 F DEBUG   : pid: 4321, tid: 4350, name: UnityMain  >>> com.studio.game <<<");
        assert!(relevant(&mine, Some(4321), "com.studio.game"));
        assert!(!relevant(&other, Some(4321), "com.studio.game"));
        assert!(relevant(&other, None, "com.studio.game"), "before the pid is known, Unity lines show");
        assert!(!relevant(&sys, Some(4321), "com.studio.game"));
        assert!(relevant(&tomb, Some(4321), "com.studio.game"));
    }

    #[test]
    fn framestats_and_summary() {
        // header + rows per AOSP JankTracker::dumpFrames (23 columns, trailing commas)
        let header = "Flags,FrameTimelineVsyncId,IntendedVsync,Vsync,InputEventId,HandleInputStart,AnimationStart,PerformTraversalsStart,DrawStart,FrameDeadline,FrameInterval,FrameStartTime,SyncQueued,SyncStart,IssueDrawCommandsStart,SwapBuffers,FrameCompleted,DequeueBufferDuration,QueueBufferDuration,GpuCompleted,SwapBuffersCompleted,DisplayPresentTime,CommandSubmissionCompleted,";
        let row = |flags: i64, start: i64, end: i64| {
            let mut v = vec![0i64; 23];
            v[0] = flags;
            v[2] = start;
            v[13] = start + 1;
            v[16] = end;
            v.iter().map(|x| format!("{x},")).collect::<String>()
        };
        let text = format!(
            "Applications Graphics Acceleration Info:\n\
             ** Graphics info for pid 4321 [com.studio.game] **\n\nStats since: 123ns\nTotal frames rendered: 120\nJanky frames: 6 (5.00%)\n\
             50th percentile: 9ms\n90th percentile: 14ms\n95th percentile: 17ms\n99th percentile: 33ms\nNumber Missed Vsync: 2\n\n\
             ---PROFILEDATA---\n{header}\n{}\n{}\n{}\n---PROFILEDATA---\n\n",
            row(0, 1_000_000_000, 1_008_000_000),
            row(1, 2_000_000_000, 2_900_000_000),
            row(0, 3_000_000_000, 3_020_500_000)
        );
        let f = parse_framestats(&text);
        assert_eq!(f, vec![8.0, 20.5], "flagged frame skipped");
        let s = parse_gfx_summary(&text);
        assert_eq!((s.total_frames, s.janky_frames, s.janky_percent), (Some(120), Some(6), Some(5.0)));
        assert_eq!((s.p50_ms, s.p95_ms, s.p99_ms), (Some(9.0), Some(17.0), Some(33.0)));
        // the older (pre-Android 12) header has fewer columns; lookup is by name
        let old = "---PROFILEDATA---\nFlags,IntendedVsync,Vsync,OldestInputEvent,NewestInputEvent,HandleInputStart,AnimationStart,PerformTraversalsStart,DrawStart,SyncQueued,SyncStart,IssueDrawCommandsStart,SwapBuffers,FrameCompleted,\n0,100000000,0,0,0,0,0,0,0,0,1,0,0,116600000,\n---PROFILEDATA---\n";
        assert_eq!(parse_framestats(old), vec![16.6]);
    }

    #[test]
    fn surfaceflinger_latency_and_layer_pick() {
        let mut t = String::from("16666666\n");
        let mut ts = 1_000_000_000i64;
        for i in 0..20 {
            ts += if i == 10 { 50_000_000 } else { 16_666_666 };
            t.push_str(&format!("{}\t{}\t{}\n", ts - 1000, ts, ts - 2000));
        }
        t.push_str("0\t0\t0\n");
        t.push_str(&format!("1\t{}\t1\n", i64::MAX));
        let (period, frames) = parse_sf_latency(&t);
        assert!((period.unwrap() - 16.666666).abs() < 1e-6);
        assert_eq!(frames.len(), 19);
        assert_eq!(percentile(&frames, 50.0).map(|v| (v * 10.0).round() / 10.0), Some(16.7));
        assert!(percentile(&frames, 99.0).unwrap() > 49.0);
        let s = PerfSample::from_frames("surfaceflinger", &frames, 16.7);
        assert_eq!(s.frames, 19);
        assert!(s.janky_percent.unwrap() > 0.0 && s.janky_percent.unwrap() < 10.0);
        let list = "Display 0 HWC layers\n\
            com.studio.game/com.unity3d.player.UnityPlayerActivity#123\n\
            SurfaceView[com.studio.game/com.unity3d.player.UnityPlayerActivity]#124\n\
            SurfaceView[com.studio.game/com.unity3d.player.UnityPlayerActivity](BLAST)#125\n\
            SurfaceView[com.other/x.Y]#9\n";
        assert_eq!(pick_unity_layer(list, "com.studio.game").as_deref(), Some("SurfaceView[com.studio.game/com.unity3d.player.UnityPlayerActivity](BLAST)#125"));
        assert_eq!(pick_unity_layer("SurfaceView[com.a/b.C]#3\n", "com.a").as_deref(), Some("SurfaceView[com.a/b.C]#3"));
        assert_eq!(pick_unity_layer(list, "com.none"), None);
        assert_eq!(percentile(&[], 50.0), None);
    }

    #[test]
    fn meminfo_classic_and_app_summary() {
        // trimmed from the sample on developer.android.com/tools/dumpsys
        let classic = "** MEMINFO in pid 18227 [com.google.android.apps.maps] **\n\
                   Pss  Private  Private  Swapped     Heap     Heap     Heap\n\
                 Total    Dirty    Clean    Dirty     Size    Alloc     Free\n\
                ------   ------   ------   ------   ------   ------   ------\n\
  Native Heap    10468    10408        0        0    20480    14462     6017\n\
  Dalvik Heap    34340    33816        0        0    62436    53883     8553\n\
        Stack     1144     1144        0        0\n\
      Gfx dev    35300    35300        0        0\n\
   EGL mtrack    73072    73072        0        0\n\
    GL mtrack    51044    51044        0        0\n\
        TOTAL   216524   208232     4384        0    82916    68345    14570\n";
        let m = parse_meminfo(classic);
        assert_eq!(m.total_pss_kb, Some(216524));
        assert_eq!(m.native_heap_kb, Some(10468));
        assert_eq!(m.java_heap_kb, Some(34340));
        assert_eq!(m.graphics_kb, Some(35300 + 73072 + 51044));
        assert_eq!(m.stack_kb, Some(1144));
        let old = "        TOTAL  24358(1) 4188    9724   17972(2)16388    4260(2)16968   16595     336\n";
        assert_eq!(parse_meminfo(old).total_pss_kb, Some(24358));
        let modern = "        TOTAL   300000   280000\n\n App Summary\n                       Pss(KB)                        Rss(KB)\n                        ------                         ------\n           Java Heap:    12000                          20000\n         Native Heap:    90000                          91000\n                Code:     8000                          30000\n               Stack:     1000                           1000\n            Graphics:   150000                         150000\n\n           TOTAL PSS:   290000            TOTAL RSS:   400000       TOTAL SWAP PSS:      12\n";
        let m = parse_meminfo(modern);
        assert_eq!((m.total_pss_kb, m.java_heap_kb, m.native_heap_kb, m.graphics_kb, m.code_kb), (Some(290000), Some(12000), Some(90000), Some(150000), Some(8000)));
    }

    #[test]
    fn samples_are_recorded_for_charts_and_the_performance_tab() {
        let t = tempfile::tempdir().unwrap();
        let db = Db::open(&t.path().join("s.db")).unwrap();
        let mut s = PerfSample::from_frames("surfaceflinger", &[16.0, 17.0, 15.0, 40.0], 16.7);
        s.serial = "R58".into();
        s.model = "Pixel_7".into();
        s.package = "com.a.b".into();
        s.mem.total_pss_kb = Some(300_000);
        record_sample(&db, None, &s, 16.7).unwrap();
        let h = device_history(&db, "R58", "com.a.b", 10).unwrap();
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].mem.total_pss_kb, Some(300_000));
        assert_eq!(h[0].p95_ms, Some(40.0));
        let perf = crate::perf::perf_history(&db, 10).unwrap();
        assert_eq!(perf.len(), 1);
        assert_eq!(perf[0].0, "device: Pixel_7 (com.a.b)");
        assert!(!perf[0].1[0].pass, "p95 over budget fails");
        // memory-only sample: no perf_runs row
        let mem_only = PerfSample { serial: "R58".into(), package: "com.a.b".into(), ..Default::default() };
        record_sample(&db, None, &mem_only, 16.7).unwrap();
        assert_eq!(crate::perf::perf_history(&db, 10).unwrap()[0].1.len(), 1);
        assert_eq!(device_history(&db, "R58", "com.a.b", 10).unwrap().len(), 2);
    }

    #[test]
    fn player_settings_identifiers() {
        let asset = "PlayerSettings:\n  companyName: Quacky Games\n  productName: Sky Hop!\n  applicationIdentifier:\n    Android: com.quacky.skyhop\n    Standalone: com.quacky.skyhop.desktop\n    iPhone: com.quacky.skyhop.ios\n  buildNumber:\n    iPhone: 0\n";
        let p = PlayerInfo::parse(asset);
        assert_eq!(p.company, "Quacky Games");
        assert_eq!(p.product, "Sky Hop!");
        assert_eq!(p.android_package(&DeviceSettings::default()), "com.quacky.skyhop");
        assert_eq!(p.ios_bundle_id(&DeviceSettings::default()), "com.quacky.skyhop.ios");
        let empty = PlayerInfo::parse("PlayerSettings:\n  companyName: DefaultCompany\n  productName: 3D Runner\n  applicationIdentifier: {}\n  bundleVersion: 1\n");
        assert_eq!(empty.android_package(&DeviceSettings::default()), "com.DefaultCompany._3DRunner");
        let o = DeviceSettings { android_package: "com.override.x".into(), ..Default::default() };
        assert_eq!(p.android_package(&o), "com.override.x");
        assert!(valid_android_package("com.quacky.skyhop") && !valid_android_package("skyhop") && !valid_android_package("com.1x.y"));
    }

    #[test]
    fn device_settings_round_trip_in_project_toml() {
        let t = tempfile::tempdir().unwrap();
        assert_eq!(DeviceSettings::load(t.path()), DeviceSettings::default());
        let s = DeviceSettings { android_package: "com.a.b".into(), perf_interval_sec: 1, ..Default::default() };
        s.save(t.path()).unwrap();
        let back = DeviceSettings::load(t.path());
        assert_eq!(back.android_package, "com.a.b");
        assert_eq!(back.perf_interval_sec, 2, "clamped");
        assert!(!back.allow_network_devices);
    }

    #[test]
    fn apk_checks_and_log_ring() {
        let t = tempfile::tempdir().unwrap();
        let apk = t.path().join("G.apk");
        assert!(ensure_apk(&apk).is_err());
        std::fs::write(&apk, b"PK").unwrap();
        assert!(ensure_apk(&apk).is_ok());
        assert!(ensure_apk(&t.path().join("G.aab")).unwrap_err().to_string().contains("App Bundle"));
        let mut r = LogRing::new(2);
        for i in 0..3 {
            r.push(LogLine { time: String::new(), pid: i, tid: 0, level: 'I', tag: "t".into(), msg: String::new() });
        }
        assert_eq!(r.lines.len(), 2);
        assert_eq!(r.dropped, 1);
        assert_eq!(r.lines[0].pid, 1);
    }

    #[test]
    fn ios_devicectl_json_and_commands() {
        let json = r#"{"info":{"outcome":"success"},"result":{"devices":[
            {"identifier":"0A1B2C3D-1111-2222-3333-444455556666","deviceProperties":{"name":"Quacky's iPhone","osVersionNumber":"18.1"},
             "hardwareProperties":{"platform":"iOS","marketingName":"iPhone 15","udid":"00008120-001234567890ABCD"},
             "connectionProperties":{"transportType":"wired","tunnelState":"connected","pairingState":"paired"}},
            {"identifier":"W1","deviceProperties":{"name":"Watch"},"hardwareProperties":{"platform":"watchOS"},"connectionProperties":{}}
        ]}}"#;
        let d = parse_devicectl_devices(json).unwrap();
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].udid, "00008120-001234567890ABCD");
        assert!(d[0].connected());
        assert_eq!(devicectl_launch_args("X", "com.a.b", true), ["devicectl", "device", "process", "launch", "--device", "X", "--terminate-existing", "--console", "com.a.b"]);
        assert_eq!(devicectl_install_args("X", Path::new("/d/G.app"))[3], "app");
        let x = xcodebuild_args(Path::new("/p/Builds/iOS"), "U1", Path::new("/tmp/dd"));
        assert!(x.contains(&"-allowProvisioningUpdates".to_string()) && x.contains(&"id=U1".to_string()));
        assert_eq!(x[1], Path::new("/p/Builds/iOS").join("Unity-iPhone.xcodeproj").display().to_string());
        let t = tempfile::tempdir().unwrap();
        let prod = t.path().join("Build/Products/Debug-iphoneos/Game.app");
        std::fs::create_dir_all(&prod).unwrap();
        assert_eq!(built_ios_app(t.path()), Some(prod));
        assert!(parse_devicectl_devices("not json").is_err());
    }
}
