//! Steam platform features (the `steam` capability + the `steam` starter kit):
//!
//! * achievement / stat definitions in `Design/steam/achievements.toml` ([`SteamDefinitions`]),
//!   validated against Steamworks' rules ([`validate`]);
//! * generated C# ids + definitions for the runtime kit ([`generate_csharp`]) — game code calls
//!   `Achievements.Unlock(SteamIds.Achievement.FIRST_WIN)` / `Stats.Add(SteamIds.Stat.wins, 1)`,
//!   and stat-based achievements unlock themselves at their threshold;
//! * the Steamworks partner site's **Bulk Import/Export** files ([`export_partner_files`]):
//!   `<appid>-achievements-definitions.csv`, `<appid>-achievements-localization.csv` and icons
//!   named `<API_NAME>_ACHIEVED.png` / `_UNACHIEVED.png` (formats from
//!   partner.steamgames.com/doc/features/achievements/ach_guide, Dec 2026). Stats have no CSV
//!   import — they must be created on the Stats page first, so a checklist is written for them.
//!   Steamworks has no public Web API for *defining* achievements; upload stays a manual step;
//! * `steam_appid.txt` for development (git-ignored; never copied into builds) and the local
//!   test backend's state file (`<persistentDataPath>/steam-fake.json`).

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub const DEFINITIONS: &str = "Design/steam/achievements.toml";
/// Inside the kit folder so it compiles into `Game.Starter.Steam` (the kit installer never
/// writes this file, so regenerating never conflicts with kit updates).
pub const GENERATED_CS: &str = "Assets/_Project/Scripts/Starter/Steam/Generated/SteamIds.g.cs";
pub const KIT_ASMDEF: &str = "Assets/_Project/Scripts/Starter/Steam/Game.Starter.Steam.asmdef";
pub const EXPORT_DIR: &str = "Design/steam/export";
pub const DEV_APPID_FILE: &str = "steam_appid.txt";
/// Valve's public test app ("Spacewar") — fine for development, never for release.
pub const SPACEWAR: u32 = 480;
/// New games start with this many achievements until they reach Profile Features.
pub const INITIAL_ACHIEVEMENT_LIMIT: usize = 100;
pub const FAKE_STATE_FILE: &str = "steam-fake.json";
/// Icons found here by convention when `icon` / `icon_locked` are empty:
/// `<API_NAME>.png` (achieved) and `<API_NAME>_locked.png` (unachieved).
pub const ICON_DIR: &str = "Design/steam/icons";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    #[default]
    Client,
    GameServer,
    OfficialGameServer,
}

impl Permission {
    /// Value in the definitions CSV.
    pub fn csv(self) -> &'static str {
        match self {
            Permission::Client => "Client",
            Permission::GameServer => "GameServer",
            Permission::OfficialGameServer => "OfficialGameServer",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StatKind {
    #[default]
    Int,
    Float,
    Avgrate,
}

impl StatKind {
    pub fn label(self) -> &'static str {
        match self {
            StatKind::Int => "INT",
            StatKind::Float => "FLOAT",
            StatKind::Avgrate => "AVGRATE",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LocalizedText {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AchievementDef {
    /// API name (`ACH_WIN_ONE_GAME`).
    pub id: String,
    /// English display name.
    pub name: String,
    /// English description.
    #[serde(default)]
    pub description: String,
    /// Spoiler: details hidden until unlocked.
    #[serde(default)]
    pub hidden: bool,
    /// Achieved icon (project-relative PNG/JPG, square, 256 px recommended, ≥ 64 px).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub icon: String,
    /// Unachieved icon (optional — Steamworks can generate a grayscale one).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub icon_locked: String,
    /// Progress stat (optional): the achievement unlocks when the stat reaches `threshold`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub stat: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threshold: Option<f64>,
    #[serde(default, skip_serializing_if = "is_client")]
    pub set_by: Permission,
    /// Other languages by Steam language API name (`french`, `german`, `schinese`, …).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub localized: BTreeMap<String, LocalizedText>,
}

fn is_client(p: &Permission) -> bool {
    *p == Permission::Client
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StatDef {
    pub id: String,
    #[serde(default)]
    pub kind: StatKind,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub display: String,
    #[serde(default)]
    pub default: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default)]
    pub increment_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_change: Option<f64>,
    #[serde(default)]
    pub aggregated: bool,
    /// AVGRATE sliding window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<f64>,
    #[serde(default, skip_serializing_if = "is_client")]
    pub set_by: Permission,
}

/// `Design/steam/achievements.toml`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SteamDefinitions {
    /// Steam App ID (480 while you don't have one yet).
    #[serde(default)]
    pub app_id: u32,
    #[serde(default, rename = "stat", skip_serializing_if = "Vec::is_empty")]
    pub stats: Vec<StatDef>,
    #[serde(default, rename = "achievement", skip_serializing_if = "Vec::is_empty")]
    pub achievements: Vec<AchievementDef>,
}

const HEADER: &str = "# Steam achievements & stats for this game — edited by the studio's Steam panel and the\n\
# `steam_achievements` agent tool. Regenerate the C# ids after editing by hand (Ship → Steamworks).\n\
# Upload: Ship → Steamworks → Export for Steamworks writes the partner-site bulk-import files.\n\n";

impl SteamDefinitions {
    pub fn path(root: &Path) -> PathBuf {
        root.join(DEFINITIONS)
    }

    /// Missing file → empty definitions; a broken file is an error.
    pub fn load(root: &Path) -> Result<Self> {
        match std::fs::read_to_string(Self::path(root)) {
            Ok(t) => Self::parse(&t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("reading {DEFINITIONS}")),
        }
    }

    pub fn parse(text: &str) -> Result<Self> {
        toml::from_str(text).with_context(|| format!("parsing {DEFINITIONS}"))
    }

    pub fn to_toml(&self) -> Result<String> {
        Ok(format!("{HEADER}{}", toml::to_string_pretty(self)?))
    }

    /// Save only when there are no validation errors (warnings are fine).
    pub fn save(&self, root: &Path) -> Result<()> {
        let errors: Vec<String> = validate(self, Some(root)).into_iter().filter(|i| i.error).map(|i| i.message).collect();
        if !errors.is_empty() {
            bail!("{DEFINITIONS} not saved:\n- {}", errors.join("\n- "));
        }
        write_file(&Self::path(root), self.to_toml()?.as_bytes())
    }

    pub fn achievement(&self, id: &str) -> Option<&AchievementDef> {
        self.achievements.iter().find(|a| a.id == id)
    }

    pub fn stat(&self, id: &str) -> Option<&StatDef> {
        self.stats.iter().find(|s| s.id == id)
    }

    /// Insert or replace by id (keeps order).
    pub fn upsert_achievement(&mut self, a: AchievementDef) {
        match self.achievements.iter_mut().find(|x| x.id == a.id) {
            Some(x) => *x = a,
            None => self.achievements.push(a),
        }
    }

    pub fn upsert_stat(&mut self, s: StatDef) {
        match self.stats.iter_mut().find(|x| x.id == s.id) {
            Some(x) => *x = s,
            None => self.stats.push(s),
        }
    }

    pub fn remove_achievement(&mut self, id: &str) -> bool {
        let n = self.achievements.len();
        self.achievements.retain(|a| a.id != id);
        n != self.achievements.len()
    }

    /// Refuses while an achievement still uses the stat as its progress stat.
    pub fn remove_stat(&mut self, id: &str) -> Result<bool> {
        if let Some(a) = self.achievements.iter().find(|a| a.stat == id) {
            bail!("stat `{id}` is the progress stat of achievement `{}` — change that first", a.id);
        }
        let n = self.stats.len();
        self.stats.retain(|s| s.id != id);
        Ok(n != self.stats.len())
    }
}

/// The achieved / unachieved icon an achievement uses: its explicit path, else
/// `Design/steam/icons/<ID>.png` / `<ID>_locked.png` when that file exists.
pub fn effective_icons(root: Option<&Path>, a: &AchievementDef) -> (String, String) {
    let conv = |explicit: &str, file: String| -> String {
        if !explicit.is_empty() {
            return explicit.to_owned();
        }
        let rel = format!("{ICON_DIR}/{file}");
        match root {
            Some(r) if r.join(&rel).is_file() => rel,
            _ => String::new(),
        }
    };
    (conv(&a.icon, format!("{}.png", a.id)), conv(&a.icon_locked, format!("{}_locked.png", a.id)))
}

/// Create parent folders, write to a temp file next to `path`, then rename over it.
fn write_file(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("studio.tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))
}

// ------------------------------------------------------------------ validation

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Issue {
    pub error: bool,
    pub message: String,
}

fn err(m: impl Into<String>) -> Issue {
    Issue { error: true, message: m.into() }
}

fn warn(m: impl Into<String>) -> Issue {
    Issue { error: false, message: m.into() }
}

/// API names: our rule is ASCII letters/digits/underscore, not starting with a digit, ≤ 128
/// chars, so the same name works in the Steam API, the CSVs and as a C# identifier.
pub fn valid_api_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 128 && !n.starts_with(|c: char| c.is_ascii_digit()) && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Width × height of a PNG (IHDR) — enough to check icon sizes without an image decoder.
pub fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let be = |b: &[u8]| u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
    Some((be(&bytes[16..20]), be(&bytes[20..24])))
}

fn check_icon(root: Option<&Path>, owner: &str, field: &str, rel: &str, out: &mut Vec<Issue>) {
    if rel.is_empty() {
        return;
    }
    let lower = rel.to_ascii_lowercase();
    if !(lower.ends_with(".png") || lower.ends_with(".jpg") || lower.ends_with(".jpeg")) {
        out.push(err(format!("{owner}: {field} `{rel}` must be a .png or .jpg")));
        return;
    }
    if Path::new(rel).is_absolute() || rel.split(['/', '\\']).any(|p| p == "..") {
        out.push(err(format!("{owner}: {field} must be a project-relative path (got `{rel}`)")));
        return;
    }
    let Some(root) = root else { return };
    match std::fs::read(root.join(rel)) {
        Err(_) => out.push(warn(format!("{owner}: {field} `{rel}` does not exist yet"))),
        Ok(b) if lower.ends_with(".png") => match png_size(&b) {
            None => out.push(err(format!("{owner}: {field} `{rel}` is not a valid PNG"))),
            Some((w, h)) if w != h => out.push(err(format!("{owner}: {field} must be square (is {w}×{h})"))),
            Some((w, _)) if w < 64 => out.push(err(format!("{owner}: {field} is {w}×{w}; Steam needs at least 64×64"))),
            Some((w, _)) if w != 256 => out.push(warn(format!("{owner}: {field} is {w}×{w}; Steam recommends 256×256 (larger icons are scaled down)"))),
            Some(_) => {}
        },
        Ok(_) => {}
    }
}

/// Errors block saving/exporting; warnings are shown.
pub fn validate(d: &SteamDefinitions, root: Option<&Path>) -> Vec<Issue> {
    let mut out = vec![];
    if d.app_id == 0 {
        out.push(warn("app_id is not set — use 480 (Spacewar) for development until you have your own App ID"));
    } else if d.app_id == SPACEWAR {
        out.push(warn("app_id is 480 (Valve's Spacewar test app) — fine for development, replace it before release"));
    }
    let mut seen = BTreeSet::new();
    for s in &d.stats {
        let who = format!("stat `{}`", s.id);
        if !valid_api_name(&s.id) {
            out.push(err(format!("{who}: API name must be letters, digits and _ (not starting with a digit, ≤ 128 chars)")));
        }
        if !seen.insert(s.id.clone()) {
            out.push(err(format!("{who}: duplicate API name")));
        }
        if let (Some(lo), Some(hi)) = (s.min, s.max) {
            if lo >= hi {
                out.push(err(format!("{who}: min ({lo}) must be below max ({hi})")));
            }
        }
        if s.min.is_some_and(|lo| s.default < lo) || s.max.is_some_and(|hi| s.default > hi) {
            out.push(err(format!("{who}: default {} is outside min/max", s.default)));
        }
        if s.kind == StatKind::Int {
            for (k, v) in [("default", Some(s.default)), ("min", s.min), ("max", s.max), ("max_change", s.max_change)] {
                if v.is_some_and(|x| x.fract() != 0.0) {
                    out.push(err(format!("{who}: {k} must be a whole number for an INT stat")));
                }
            }
        }
        match (s.kind, s.window) {
            (StatKind::Avgrate, None) => out.push(err(format!("{who}: AVGRATE stats need a `window`"))),
            (StatKind::Avgrate, Some(w)) if w <= 0.0 => out.push(err(format!("{who}: window must be > 0"))),
            (StatKind::Int | StatKind::Float, Some(_)) => out.push(warn(format!("{who}: `window` only applies to AVGRATE stats"))),
            _ => {}
        }
    }
    let mut ach_seen = BTreeSet::new();
    for a in &d.achievements {
        let who = format!("achievement `{}`", a.id);
        if !valid_api_name(&a.id) {
            out.push(err(format!("{who}: API name must be letters, digits and _ (not starting with a digit, ≤ 128 chars)")));
        }
        if !ach_seen.insert(a.id.clone()) {
            out.push(err(format!("{who}: duplicate API name")));
        }
        if seen.contains(&a.id) {
            out.push(warn(format!("{who}: a stat has the same API name — the generated C# keeps them apart, but it is confusing")));
        }
        if a.name.trim().is_empty() {
            out.push(err(format!("{who}: needs a display name")));
        }
        if a.description.trim().is_empty() {
            out.push(warn(format!("{who}: no description")));
        }
        for (lang, t) in &a.localized {
            if lang.is_empty() || !lang.chars().all(|c| c.is_ascii_lowercase()) {
                out.push(err(format!("{who}: language `{lang}` must be a Steam language API name such as french, german, schinese")));
            }
            if t.name.trim().is_empty() {
                out.push(warn(format!("{who}: {lang} name is empty")));
            }
        }
        let (icon, locked) = effective_icons(root, a);
        check_icon(root, &who, "icon", &icon, &mut out);
        check_icon(root, &who, "icon_locked", &locked, &mut out);
        match (a.stat.is_empty(), a.threshold) {
            (true, Some(_)) => out.push(err(format!("{who}: `threshold` needs a `stat`"))),
            (false, None) => out.push(err(format!("{who}: progress stat `{}` needs a `threshold`", a.stat))),
            (false, Some(t)) => match d.stat(&a.stat) {
                None => out.push(err(format!("{who}: progress stat `{}` is not defined under [[stat]]", a.stat))),
                Some(s) => {
                    if s.kind == StatKind::Avgrate {
                        out.push(err(format!("{who}: an AVGRATE stat can't drive an achievement")));
                    }
                    if s.kind == StatKind::Int && t.fract() != 0.0 {
                        out.push(err(format!("{who}: threshold must be a whole number for INT stat `{}`", s.id)));
                    }
                    if t <= s.default {
                        out.push(err(format!("{who}: threshold {t} must be above the stat's default {}", s.default)));
                    }
                    if s.max.is_some_and(|hi| t > hi) {
                        out.push(err(format!("{who}: threshold {t} is above stat `{}`'s max", s.id)));
                    }
                    if s.set_by != a.set_by {
                        out.push(err(format!("{who}: Steam requires the progress stat to have the same permission (set_by) as the achievement")));
                    }
                }
            },
            (true, None) => {}
        }
    }
    if d.achievements.len() > INITIAL_ACHIEVEMENT_LIMIT {
        out.push(warn(format!(
            "{} achievements: Steam limits games to {INITIAL_ACHIEVEMENT_LIMIT} at first, until the app reaches the Profile Features threshold",
            d.achievements.len()
        )));
    }
    out
}

pub fn has_errors(issues: &[Issue]) -> bool {
    issues.iter().any(|i| i.error)
}

// ------------------------------------------------------------------ partner-site export

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}

fn csv_row(fields: &[String]) -> String {
    let mut s = fields.iter().map(|f| csv_field(f)).collect::<Vec<_>>().join(",");
    s.push_str("\r\n");
    s
}

fn num(v: f64, int: bool) -> String {
    if int || v.fract() == 0.0 { format!("{}", v as i64) } else { format!("{v}") }
}

/// `<appid>-achievements-definitions.csv` (columns from the Steamworks bulk-import docs).
pub fn definitions_csv(d: &SteamDefinitions) -> String {
    let mut s = csv_row(&["api_name", "setid", "permission", "spoiler", "archived", "progress_stat_name", "progress_stat_min", "progress_stat_max"].map(String::from));
    for a in &d.achievements {
        let (name, lo, hi) = match (d.stat(&a.stat), a.threshold) {
            (Some(st), Some(t)) => {
                let int = st.kind == StatKind::Int;
                let lo = st.min.map_or(st.default, |m| st.default.max(m));
                (st.id.clone(), num(lo, int), num(t, int))
            }
            _ => (String::new(), String::new(), String::new()),
        };
        s.push_str(&csv_row(&[a.id.clone(), String::new(), a.set_by.csv().into(), a.hidden.to_string(), "false".into(), name, lo, hi]));
    }
    s
}

/// Languages used by any achievement, `english` first.
pub fn languages(d: &SteamDefinitions) -> Vec<String> {
    let mut l: BTreeSet<String> = d.achievements.iter().flat_map(|a| a.localized.keys().cloned()).collect();
    l.remove("english");
    std::iter::once("english".to_owned()).chain(l).collect()
}

/// `<appid>-achievements-localization.csv`: two rows (name, description) per achievement.
pub fn localization_csv(d: &SteamDefinitions) -> String {
    let langs = languages(d);
    let mut header = vec!["api_name".to_owned(), "field".to_owned()];
    header.extend(langs.iter().cloned());
    let mut s = csv_row(&header);
    for a in &d.achievements {
        for field in ["name", "description"] {
            let mut row = vec![a.id.clone(), field.to_owned()];
            for lang in &langs {
                let text = if lang == "english" {
                    if field == "name" { a.name.clone() } else { a.description.clone() }
                } else {
                    a.localized.get(lang).map(|t| if field == "name" { t.name.clone() } else { t.description.clone() }).unwrap_or_default()
                };
                row.push(text);
            }
            s.push_str(&csv_row(&row));
        }
    }
    s
}

/// Markdown checklist for the stats (created by hand on the Stats page — there is no CSV).
pub fn stats_checklist(d: &SteamDefinitions) -> String {
    let mut s = String::from(
        "# Steam stats to create (Steamworks → App Admin → Stats & Achievements → Stats)\n\n\
         Create these **before** uploading the achievement CSVs: a progress stat must exist and have the\n\
         same permission as its achievement.\n\n\
         | API name | Type | Default | Min | Max | Increment only | Max change | Aggregated | Window | Display name | Set by |\n\
         |---|---|---|---|---|---|---|---|---|---|---|\n",
    );
    let o = |v: Option<f64>, int: bool| v.map(|x| num(x, int)).unwrap_or_default();
    for st in &d.stats {
        let int = st.kind == StatKind::Int;
        s.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            st.id,
            st.kind.label(),
            num(st.default, int),
            o(st.min, int),
            o(st.max, int),
            if st.increment_only { "yes" } else { "" },
            o(st.max_change, int),
            if st.aggregated { "yes" } else { "" },
            o(st.window, false),
            st.display.replace('|', "/"),
            st.set_by.csv()
        ));
    }
    if d.stats.is_empty() {
        s.push_str("| (none) |||||||||||\n");
    }
    s
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ExportReport {
    pub dir: PathBuf,
    pub files: Vec<PathBuf>,
    pub missing_icons: Vec<String>,
}

/// Write everything the partner site's Bulk Import/Export tab takes, plus the stats checklist
/// and a README with the upload steps, into `Design/steam/export/<appid>/`.
pub fn export_partner_files(root: &Path, d: &SteamDefinitions) -> Result<ExportReport> {
    let issues = validate(d, Some(root));
    if has_errors(&issues) {
        bail!("fix these first:\n- {}", issues.iter().filter(|i| i.error).map(|i| i.message.as_str()).collect::<Vec<_>>().join("\n- "));
    }
    let app = if d.app_id == 0 { "APPID".to_owned() } else { d.app_id.to_string() };
    let dir = root.join(EXPORT_DIR).join(&app);
    let icons = dir.join("icons");
    std::fs::create_dir_all(&icons)?;
    let mut rep = ExportReport { dir: dir.clone(), ..Default::default() };
    let mut write = |name: String, body: &[u8]| -> Result<()> {
        let p = dir.join(name);
        std::fs::write(&p, body)?;
        rep.files.push(p);
        Ok(())
    };
    write(format!("{app}-achievements-definitions.csv"), definitions_csv(d).as_bytes())?;
    write(format!("{app}-achievements-localization.csv"), localization_csv(d).as_bytes())?;
    write("STATS_CHECKLIST.md".into(), stats_checklist(d).as_bytes())?;
    write(
        "README.md".into(),
        format!(
            "# Upload to Steamworks (app {app})\n\n\
             1. Create the stats in `STATS_CHECKLIST.md` on the Stats page.\n\
             2. Achievements → **Bulk Import/Export**: drag both CSVs and everything in `icons/` onto the upload box.\n\
             3. Check *Automatically generate unachieved icons* if some `_UNACHIEVED` icons are missing.\n\
             4. Review **Pending Changes**, click **Save imported data**, then publish your Steamworks changes.\n\n\
             Achievements missing from the CSV are kept unless you tick *Delete these achievements* — don't, unless you mean it.\n"
        )
        .as_bytes(),
    )?;
    for a in &d.achievements {
        let (icon, locked) = effective_icons(Some(root), a);
        for (rel, suffix) in [(&icon, "ACHIEVED"), (&locked, "UNACHIEVED")] {
            if rel.is_empty() {
                if suffix == "ACHIEVED" {
                    rep.missing_icons.push(a.id.clone());
                }
                continue;
            }
            let src = root.join(rel);
            let ext = Path::new(rel).extension().and_then(|e| e.to_str()).unwrap_or("png").to_ascii_lowercase();
            let dst = icons.join(format!("{}_{suffix}.{ext}", a.id));
            match std::fs::copy(&src, &dst) {
                Ok(_) => rep.files.push(dst),
                Err(_) if suffix == "ACHIEVED" => rep.missing_icons.push(a.id.clone()),
                Err(_) => {}
            }
        }
    }
    Ok(rep)
}

// ------------------------------------------------------------------ C# generation

const CS_KEYWORDS: &[&str] = &[
    "abstract", "as", "base", "bool", "break", "byte", "case", "catch", "char", "checked", "class", "const", "continue", "decimal", "default", "delegate", "do", "double", "else",
    "enum", "event", "explicit", "extern", "false", "finally", "fixed", "float", "for", "foreach", "goto", "if", "implicit", "in", "int", "interface", "internal", "is", "lock",
    "long", "namespace", "new", "null", "object", "operator", "out", "override", "params", "private", "protected", "public", "readonly", "ref", "return", "sbyte", "sealed", "short",
    "sizeof", "stackalloc", "static", "string", "struct", "switch", "this", "throw", "true", "try", "typeof", "uint", "ulong", "unchecked", "unsafe", "ushort", "using", "virtual",
    "void", "volatile", "while",
];

fn cs_ident(name: &str) -> String {
    if CS_KEYWORDS.contains(&name) { format!("@{name}") } else { name.to_owned() }
}

fn cs_string(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if c.is_control() => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn cs_float(v: f64) -> String {
    let s = if v.fract() == 0.0 { format!("{v:.1}") } else { format!("{v}") };
    format!("{s}f")
}

/// `SteamIds.g.cs`: id constants + the definitions the runtime needs (progress stats and
/// thresholds; display text stays on Steam). Registered before the first scene loads.
pub fn generate_csharp(d: &SteamDefinitions) -> String {
    let mut s = String::from(
        "// <auto-generated>\n// Generated by MAGS from Design/steam/achievements.toml — edit the TOML\n// (or Ship → Steamworks), not this file.\n// </auto-generated>\n\
         namespace Game.Starter.Steam\n{\n    /// <summary>Steam API names as constants: <c>Achievements.Unlock(SteamIds.Achievement.X)</c>.</summary>\n    public static class SteamIds\n    {\n",
    );
    s.push_str(&format!("        public const uint AppId = {};\n\n", if d.app_id == 0 { SPACEWAR } else { d.app_id }));
    s.push_str("        public static class Achievement\n        {\n");
    for a in &d.achievements {
        s.push_str(&format!("            /// <summary>{}</summary>\n", xml_text(&a.name)));
        s.push_str(&format!("            public const string {} = {};\n", cs_ident(&a.id), cs_string(&a.id)));
    }
    s.push_str("        }\n\n        public static class Stat\n        {\n");
    for st in &d.stats {
        if !st.display.is_empty() {
            s.push_str(&format!("            /// <summary>{} ({})</summary>\n", xml_text(&st.display), st.kind.label()));
        }
        s.push_str(&format!("            public const string {} = {};\n", cs_ident(&st.id), cs_string(&st.id)));
    }
    s.push_str("        }\n    }\n\n    static class SteamDefinitionsGenerated\n    {\n        [UnityEngine.RuntimeInitializeOnLoadMethod(UnityEngine.RuntimeInitializeLoadType.BeforeSceneLoad)]\n        static void Register()\n        {\n");
    s.push_str("            Achievements.Register(new[]\n            {\n");
    for a in &d.achievements {
        let (stat, thr) = match (a.stat.is_empty(), a.threshold) {
            (false, Some(t)) => (cs_string(&a.stat), cs_float(t)),
            _ => ("null".to_owned(), "0f".to_owned()),
        };
        s.push_str(&format!("                new Achievements.Definition({}, {stat}, {thr}, {}),\n", cs_string(&a.id), a.hidden));
    }
    s.push_str("            });\n            Stats.Register(new[]\n            {\n");
    for st in &d.stats {
        let max = st.max.map(cs_float).unwrap_or_else(|| "float.MaxValue".into());
        let min = st.min.map(cs_float).unwrap_or_else(|| "float.MinValue".into());
        s.push_str(&format!(
            "                new Stats.Definition({}, {}, {}, {min}, {max}, {}),\n",
            cs_string(&st.id),
            if st.kind == StatKind::Int { "Stats.Kind.Int" } else { "Stats.Kind.Float" },
            cs_float(st.default),
            st.increment_only
        ));
    }
    s.push_str("            });\n        }\n    }\n}\n");
    s
}

fn xml_text(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace(['\n', '\r'], " ")
}

/// Write the generated C# — only when the Steam kit is installed (the file compiles into its
/// assembly; without the kit it would not compile).
pub fn write_generated(root: &Path, d: &SteamDefinitions) -> Result<PathBuf> {
    if !root.join(KIT_ASMDEF).is_file() {
        bail!("install the Steam scripts first (Ship → Steamworks → Install Steam scripts, or unity_starter_kit_install kit=steam)");
    }
    let p = root.join(GENERATED_CS);
    write_file(&p, generate_csharp(d).as_bytes())?;
    Ok(p)
}

// ------------------------------------------------------------------ dev helpers

/// Write `steam_appid.txt` at the project root (the Editor's working directory, where
/// `SteamAPI.Init` looks during development) and make sure git ignores it. It is never copied
/// into a build: shipped games are started by Steam, which supplies the App ID.
pub fn write_dev_app_id(root: &Path, app_id: u32) -> Result<PathBuf> {
    if app_id == 0 {
        bail!("set an App ID first (480 = Valve's Spacewar test app)");
    }
    let p = root.join(DEV_APPID_FILE);
    std::fs::write(&p, format!("{app_id}\n"))?;
    let gi = root.join(".gitignore");
    let line = format!("/{DEV_APPID_FILE}");
    let text = std::fs::read_to_string(&gi).unwrap_or_default();
    if !text.lines().any(|l| l.trim() == line || l.trim() == DEV_APPID_FILE) {
        let mut t = text;
        if !t.is_empty() && !t.ends_with('\n') {
            t.push('\n');
        }
        t.push_str(&format!("# Steamworks development App ID (never ship it)\n{line}\n"));
        std::fs::write(&gi, t)?;
    }
    Ok(p)
}

/// Unity Editor `Application.persistentDataPath` for a company/product (Unity docs:
/// Windows `%userprofile%\AppData\LocalLow\<company>\<product>`, macOS Editor
/// `~/Library/Application Support/<company>/<product>`, Linux `$XDG_CONFIG_HOME/unity3d/…`).
pub fn editor_persistent_data_path(company: &str, product: &str) -> Option<PathBuf> {
    if cfg!(windows) {
        let home = std::env::var_os("USERPROFILE")?;
        Some(PathBuf::from(home).join("AppData").join("LocalLow").join(company).join(product))
    } else if cfg!(target_os = "macos") {
        let home = std::env::var_os("HOME")?;
        Some(PathBuf::from(home).join("Library").join("Application Support").join(company).join(product))
    } else {
        let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("unity3d").join(company).join(product))
    }
}

/// What the runtime's local test backend recorded (`FakeSteamBackend`, JsonUtility format).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FakeState {
    pub achievements: Vec<FakeUnlock>,
    pub stats: Vec<FakeStat>,
    #[serde(rename = "richPresence")]
    pub rich_presence: Vec<FakeKv>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FakeUnlock {
    pub id: String,
    #[serde(rename = "unlockedAt")]
    pub unlocked_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FakeStat {
    pub id: String,
    #[serde(rename = "isFloat")]
    pub is_float: bool,
    pub i: i64,
    pub f: f64,
}

impl FakeStat {
    pub fn value(&self) -> f64 {
        if self.is_float { self.f } else { self.i as f64 }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FakeKv {
    pub key: String,
    pub value: String,
}

pub fn read_fake_state(dir: &Path) -> Option<FakeState> {
    let t = std::fs::read_to_string(dir.join(FAKE_STATE_FILE)).ok()?;
    serde_json::from_str(&t).ok()
}

/// Test-mode state for this project (Editor Play Mode), if the game ran with the test backend.
pub fn project_fake_state(root: &Path) -> Option<(PathBuf, FakeState)> {
    let p = crate::devices::PlayerInfo::read(root);
    let dir = editor_persistent_data_path(&p.company, &p.product)?;
    read_fake_state(&dir).map(|s| (dir, s))
}

/// Prompt for the 2D/UI agent to draw missing achievement icons with `image_generate`.
pub fn icon_task_prompt(root: &Path, d: &SteamDefinitions) -> Option<String> {
    let missing: Vec<&AchievementDef> = d.achievements.iter().filter(|a| effective_icons(Some(root), a).0.is_empty()).collect();
    if missing.is_empty() {
        return None;
    }
    let mut s = String::from(
        "Draw Steam achievement icons for the achievements below.\n\n\
         - Use image_generate (purpose: icon, styleBible: true, square, transparentBackground: false) — one icon per achievement, matching the game's style bible.\n\
         - Steam wants square PNGs, 256x256 recommended (at least 64x64); colorful for the achieved state (Steam generates the grayscale unachieved version).\n\
         - Submit them for review as usual. Once accepted, save each as Design/steam/icons/<API_NAME>.png (exact API name) — the studio picks icons up from there by name.\n\
         - Achievement names and icons must be all-ages appropriate.\n\nAchievements without an icon:\n",
    );
    for a in missing {
        s.push_str(&format!("- {} — \"{}\": {}{}\n", a.id, a.name, a.description, if a.hidden { " (spoiler)" } else { "" }));
    }
    Some(s)
}

/// One-task 2D/UI blueprint for the icon job (Quick-Edit fast path, assets still go through the
/// Tier-2 review).
pub fn icon_blueprint(prompt: &str, count: usize) -> crate::blueprint::FeatureBlueprint {
    use crate::blueprint::{Architecture, BlueprintTask, FeatureBlueprint, ScopeEstimate, QUICK_EDIT_TASK};
    FeatureBlueprint {
        title: format!("Steam achievement icons ({count})"),
        summary: prompt.to_owned(),
        activated_agents: vec![crate::Role::UiDesign2d],
        architecture: Architecture { modules: vec![], event_channels: vec![], save_data_impact: "none".into(), integration_points: vec![] },
        assets: vec![],
        test_plan: vec![],
        tasks: vec![BlueprintTask { contract: Default::default(),
            id: QUICK_EDIT_TASK.into(),
            role: crate::Role::UiDesign2d,
            title: format!("Draw {count} Steam achievement icon(s)"),
            detail: prompt.to_owned(),
            deps: vec![],
            produces_assets: vec![],
            consumes_assets: vec![],
            persona: None,
        }],
        risks: vec![],
        scope: ScopeEstimate { scripts: 0, models: 0, animations: 0, ui_screens: count as u32, sfx: 0 },
        critique: vec![],
        constraints: vec!["Icons only (Design/steam/icons/<API_NAME>.png): no code or scene changes".into()],
        alternatives: vec![], gdd_sections: vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
app_id = 480

[[stat]]
id = "wins"
kind = "int"
display = "Wins"
min = 0
max = 1000
increment_only = true

[[stat]]
id = "distance_km"
kind = "float"
display = "Distance (km)"

[[achievement]]
id = "FIRST_WIN"
name = "First Victory"
description = "Win a match."

[[achievement]]
id = "WIN_10"
name = "Seasoned, \"Veteran\""
description = "Win 10 matches, then more"
stat = "wins"
threshold = 10
hidden = true
[achievement.localized.french]
name = "Vétéran"
description = "Gagnez 10 parties."
"#;

    #[test]
    fn parses_validates_and_round_trips() {
        let d = SteamDefinitions::parse(SAMPLE).unwrap();
        assert_eq!(d.app_id, 480);
        assert_eq!(d.stats.len(), 2);
        assert_eq!(d.achievements[1].threshold, Some(10.0));
        assert_eq!(d.achievements[1].localized["french"].name, "Vétéran");
        let issues = validate(&d, None);
        assert!(!has_errors(&issues), "{issues:#?}");
        assert!(issues.iter().any(|i| i.message.contains("Spacewar")));
        let again = SteamDefinitions::parse(&d.to_toml().unwrap()).unwrap();
        assert_eq!(again, d);
    }

    #[test]
    fn validation_catches_steam_rule_violations() {
        let mut d = SteamDefinitions::parse(SAMPLE).unwrap();
        d.app_id = 12345;
        d.achievements.push(AchievementDef { id: "1BAD NAME".into(), name: String::new(), ..Default::default() });
        d.achievements.push(AchievementDef { id: "FIRST_WIN".into(), name: "dup".into(), ..Default::default() });
        d.achievements.push(AchievementDef { id: "NO_STAT".into(), name: "x".into(), stat: "missing".into(), threshold: Some(5.0), ..Default::default() });
        d.achievements.push(AchievementDef { id: "FRACT".into(), name: "x".into(), stat: "wins".into(), threshold: Some(2.5), ..Default::default() });
        d.achievements.push(AchievementDef { id: "LOW".into(), name: "x".into(), stat: "wins".into(), threshold: Some(0.0), ..Default::default() });
        d.achievements.push(AchievementDef { id: "HIGH".into(), name: "x".into(), stat: "wins".into(), threshold: Some(5000.0), ..Default::default() });
        d.achievements.push(AchievementDef { id: "PERM".into(), name: "x".into(), stat: "wins".into(), threshold: Some(3.0), set_by: Permission::GameServer, ..Default::default() });
        d.achievements.push(AchievementDef { id: "THR".into(), name: "x".into(), threshold: Some(3.0), ..Default::default() });
        d.achievements.push(AchievementDef { id: "ICON".into(), name: "x".into(), icon: "../outside.png".into(), ..Default::default() });
        d.stats.push(StatDef { id: "avg".into(), kind: StatKind::Avgrate, ..Default::default() });
        d.stats.push(StatDef { id: "range".into(), min: Some(5.0), max: Some(1.0), default: 0.0, ..Default::default() });
        let msgs: Vec<String> = validate(&d, None).into_iter().filter(|i| i.error).map(|i| i.message).collect();
        let has = |s: &str| msgs.iter().any(|m| m.contains(s));
        assert!(has("`1BAD NAME`: API name"), "{msgs:#?}");
        assert!(has("needs a display name"));
        assert!(has("`FIRST_WIN`: duplicate"));
        assert!(has("`missing` is not defined"));
        assert!(has("`FRACT`: threshold must be a whole number"));
        assert!(has("`LOW`: threshold 0 must be above"));
        assert!(has("`HIGH`: threshold 5000 is above"));
        assert!(has("`PERM`: Steam requires the progress stat to have the same permission"));
        assert!(has("`THR`: `threshold` needs a `stat`"));
        assert!(has("project-relative"));
        assert!(has("AVGRATE stats need a `window`"));
        assert!(has("min (5) must be below max (1)"));
        let mut many = SteamDefinitions { app_id: 1, ..Default::default() };
        for i in 0..101 {
            many.achievements.push(AchievementDef { id: format!("A{i}"), name: "n".into(), description: "d".into(), ..Default::default() });
        }
        assert!(validate(&many, None).iter().any(|i| !i.error && i.message.contains("limits games to 100")));
        assert!(valid_api_name("ACH_WIN_ONE_GAME") && !valid_api_name("") && !valid_api_name("a-b") && !valid_api_name(&"x".repeat(129)));
    }

    #[test]
    fn partner_csvs_match_the_bulk_import_format() {
        let d = SteamDefinitions::parse(SAMPLE).unwrap();
        let defs = definitions_csv(&d);
        let lines: Vec<&str> = defs.split("\r\n").filter(|l| !l.is_empty()).collect();
        assert_eq!(lines[0], "api_name,setid,permission,spoiler,archived,progress_stat_name,progress_stat_min,progress_stat_max");
        assert_eq!(lines[1], "FIRST_WIN,,Client,false,false,,,");
        assert_eq!(lines[2], "WIN_10,,Client,true,false,wins,0,10");
        let loc = localization_csv(&d);
        let l: Vec<&str> = loc.split("\r\n").filter(|l| !l.is_empty()).collect();
        assert_eq!(l[0], "api_name,field,english,french");
        assert_eq!(l[1], "FIRST_WIN,name,First Victory,");
        assert_eq!(l[3], "WIN_10,name,\"Seasoned, \"\"Veteran\"\"\",Vétéran");
        assert_eq!(l[4], "WIN_10,description,\"Win 10 matches, then more\",Gagnez 10 parties.");
        let check = stats_checklist(&d);
        assert!(check.contains("| wins | INT | 0 | 0 | 1000 | yes |"));
        assert!(check.contains("| distance_km | FLOAT |"));
    }

    #[test]
    fn export_writes_files_and_renames_icons() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let mut d = SteamDefinitions::parse(SAMPLE).unwrap();
        d.app_id = 2_345_670;
        std::fs::create_dir_all(root.join("Design/steam/icons")).unwrap();
        // 256x256 PNG header is enough for the size check
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend(256u32.to_be_bytes());
        png.extend(256u32.to_be_bytes());
        png.extend([8, 6, 0, 0, 0]);
        std::fs::write(root.join("Design/steam/icons/FIRST_WIN.png"), &png).unwrap();
        d.achievements[0].icon = "Design/steam/icons/FIRST_WIN.png".into();
        assert_eq!(png_size(&png), Some((256, 256)));
        let rep = export_partner_files(root, &d).unwrap();
        let dir = root.join("Design/steam/export/2345670");
        assert_eq!(rep.dir, dir);
        assert!(dir.join("2345670-achievements-definitions.csv").is_file());
        assert!(dir.join("2345670-achievements-localization.csv").is_file());
        assert!(dir.join("STATS_CHECKLIST.md").is_file() && dir.join("README.md").is_file());
        assert!(dir.join("icons/FIRST_WIN_ACHIEVED.png").is_file());
        assert_eq!(rep.missing_icons, vec!["WIN_10".to_string()]);
        // a non-square icon is an error and blocks the export
        let mut bad = png.clone();
        bad[20..24].copy_from_slice(&128u32.to_be_bytes());
        std::fs::write(root.join("Design/steam/icons/FIRST_WIN.png"), &bad).unwrap();
        assert!(export_partner_files(root, &d).unwrap_err().to_string().contains("square"));
    }

    #[test]
    fn generated_csharp_parses_and_registers_definitions() {
        let mut d = SteamDefinitions::parse(SAMPLE).unwrap();
        d.stats.push(StatDef { id: "class".into(), kind: StatKind::Float, max: Some(2.5), ..Default::default() });
        let cs = generate_csharp(&d);
        assert!(cs.contains("public const uint AppId = 480;"));
        assert!(cs.contains("public const string FIRST_WIN = \"FIRST_WIN\";"));
        assert!(cs.contains("public const string @class = \"class\";"), "keywords escaped");
        assert!(cs.contains("new Achievements.Definition(\"WIN_10\", \"wins\", 10.0f, true),"));
        assert!(cs.contains("new Achievements.Definition(\"FIRST_WIN\", null, 0f, false),"));
        assert!(cs.contains("new Stats.Definition(\"wins\", Stats.Kind.Int, 0.0f, 0.0f, 1000.0f, true),"));
        assert!(cs.contains("new Stats.Definition(\"class\", Stats.Kind.Float, 0.0f, float.MinValue, 2.5f, false),"));
        assert!(cs.contains("<summary>Seasoned, \"Veteran\"</summary>"));
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&tree_sitter_c_sharp::LANGUAGE.into()).unwrap();
        assert!(!parser.parse(&cs, None).unwrap().root_node().has_error(), "{cs}");
        // only with the kit installed
        let t = tempfile::tempdir().unwrap();
        assert!(write_generated(t.path(), &d).is_err());
        std::fs::create_dir_all(t.path().join(Path::new(KIT_ASMDEF).parent().unwrap())).unwrap();
        std::fs::write(t.path().join(KIT_ASMDEF), "{}").unwrap();
        assert_eq!(write_generated(t.path(), &d).unwrap(), t.path().join(GENERATED_CS));
        assert_eq!(cs_string("a\"b\\c\n"), "\"a\\\"b\\\\c\\n\"");
    }

    #[test]
    fn mutations_save_and_guard_stat_removal() {
        let t = tempfile::tempdir().unwrap();
        let mut d = SteamDefinitions::load(t.path()).unwrap();
        assert!(d.achievements.is_empty());
        d.app_id = 480;
        d.upsert_stat(StatDef { id: "wins".into(), ..Default::default() });
        d.upsert_achievement(AchievementDef { id: "W".into(), name: "Win".into(), stat: "wins".into(), threshold: Some(1.0), ..Default::default() });
        d.upsert_achievement(AchievementDef { id: "W".into(), name: "Win!".into(), stat: "wins".into(), threshold: Some(2.0), ..Default::default() });
        assert_eq!(d.achievements.len(), 1);
        assert_eq!(d.achievements[0].name, "Win!");
        assert!(d.remove_stat("wins").is_err());
        d.save(t.path()).unwrap();
        let back = SteamDefinitions::load(t.path()).unwrap();
        assert_eq!(back, d);
        assert!(std::fs::read_to_string(SteamDefinitions::path(t.path())).unwrap().starts_with("# Steam achievements"));
        let mut broken = back.clone();
        broken.achievements[0].threshold = None;
        assert!(broken.save(t.path()).is_err(), "errors block saving");
        assert!(d.remove_achievement("W") && d.remove_stat("wins").unwrap());
        assert!(icon_task_prompt(t.path(), &back).unwrap().contains("- W — \"Win!\""));
        std::fs::create_dir_all(t.path().join(ICON_DIR)).unwrap();
        std::fs::write(t.path().join(ICON_DIR).join("W.png"), b"x").unwrap();
        assert!(icon_task_prompt(t.path(), &back).is_none(), "conventional icon found");
        assert_eq!(effective_icons(Some(t.path()), &back.achievements[0]).0, "Design/steam/icons/W.png");
    }

    #[test]
    fn dev_app_id_file_is_gitignored_and_fake_state_reads_jsonutility_output() {
        let t = tempfile::tempdir().unwrap();
        std::fs::write(t.path().join(".gitignore"), "/Library/").unwrap();
        let p = write_dev_app_id(t.path(), 480).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "480\n");
        write_dev_app_id(t.path(), 480).unwrap();
        let gi = std::fs::read_to_string(t.path().join(".gitignore")).unwrap();
        assert_eq!(gi.matches("/steam_appid.txt").count(), 1, "{gi}");
        assert!(gi.starts_with("/Library/\n"));
        assert!(write_dev_app_id(t.path(), 0).is_err());
        // what FakeSteamBackend writes with JsonUtility.ToJson
        let json = r#"{"achievements":[{"id":"FIRST_WIN","unlockedAt":1797000000}],"stats":[{"id":"wins","isFloat":false,"i":3,"f":0.0},{"id":"distance_km","isFloat":true,"i":0,"f":1.5}],"richPresence":[{"key":"status","value":"In the menu"}]}"#;
        std::fs::write(t.path().join(FAKE_STATE_FILE), json).unwrap();
        let s = read_fake_state(t.path()).unwrap();
        assert_eq!(s.achievements[0].id, "FIRST_WIN");
        assert_eq!(s.stats[0].value(), 3.0);
        assert_eq!(s.stats[1].value(), 1.5);
        assert_eq!(s.rich_presence[0].value, "In the menu");
        let pdp = editor_persistent_data_path("Quacky Games", "Sky Hop");
        if let Some(p) = pdp {
            assert!(p.ends_with(Path::new("Quacky Games").join("Sky Hop")));
        }
    }
}
