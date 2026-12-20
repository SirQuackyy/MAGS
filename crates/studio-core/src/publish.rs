//! One-click publishing to **itch.io** (butler) and **Steam** (steamcmd + SteamPipe VDFs),
//! with release notes generated from the features merged since the last publish.
//!
//! Publishing is outward-facing: nothing here runs on its own. The app builds a
//! [`PublishPlan`] (a local, network-free dry run listing every folder, file count, size,
//! destination and command), shows it in a confirmation, and only an explicit click runs
//! [`execute`]. Credentials:
//! * itch.io: `BUTLER_API_KEY` from the OS secret store, set **only** in butler's environment
//!   (butler's documented CI variable); never on the command line, in files or in logs.
//! * Steam: `STEAM_USERNAME` from the secret store; the password and Steam Guard code are
//!   typed at publish time, passed to that one steamcmd process and never stored or logged
//!   (displayed commands and output lines are redacted). An empty password uses steamcmd's
//!   cached login from a previous session.
//!
//! butler 15.32.0 (`butler push <dir> <user>/<game>:<channel> --userversion <v>`; docs:
//! itch.io/docs/butler/pushing.html). Steam VDF formats follow
//! partner.steamgames.com/doc/sdk/uploading (`AppBuild` + `DepotBuild`; `SetLive` cannot target
//! the `default` branch).

use crate::build_targets::BuildTarget;
use crate::project_settings::PublishSettings;
use anyhow::{bail, ensure, Context, Result};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Files Unity writes next to a player that must never ship.
pub const IGNORE_PATTERNS: &[&str] = &["*.pdb", "*_BurstDebugInformation_DoNotShip", "*_BackUpThisFolder_ButDontShipItWithYourGame"];

/// A secret that never shows in `Debug` output.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(s: impl Into<String>) -> Self {
        Self(s.into())
    }
    pub fn expose(&self) -> &str {
        &self.0
    }
    pub fn is_empty(&self) -> bool {
        self.0.trim().is_empty()
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_empty() { "Secret(<empty>)" } else { "Secret(***)" })
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct MergedFeature {
    pub idea: String,
    pub title: String,
    pub commit: String,
    pub at_ms: i64,
}

/// Markdown release notes for `version`.
pub fn release_notes(version: &str, date: &str, features: &[MergedFeature]) -> String {
    let mut s = format!("## {version} — {date}\n\n");
    if features.is_empty() {
        s.push_str("- Maintenance build (no new features merged since the last release).\n");
    }
    let mut sorted: Vec<&MergedFeature> = features.iter().collect();
    sorted.sort_by_key(|f| f.at_ms);
    for f in sorted {
        let _ = writeln!(s, "- {}", f.title.trim());
    }
    s
}

/// Prepend `notes` to `Docs/CHANGELOG.md` (below its `# ` title), creating the file if needed.
pub fn prepend_changelog(path: &Path, notes: &str) -> Result<()> {
    let notes = notes.trim_end();
    let existing = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let out = if existing.trim().is_empty() {
        format!("# Changelog\n\n{notes}\n")
    } else if existing.starts_with("# ") {
        let (title, rest) = existing.split_once('\n').unwrap_or((&existing, ""));
        format!("{title}\n\n{notes}\n\n{}", rest.trim_start_matches(['\n', '\r']))
    } else {
        format!("{notes}\n\n{existing}")
    };
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    crate::unity::atomic_write(path, out.as_bytes())
}

/// `PlayerSettings.bundleVersion` from `ProjectSettings/ProjectSettings.asset`.
pub fn player_version(project: &Path) -> Option<String> {
    let t = std::fs::read_to_string(project.join("ProjectSettings/ProjectSettings.asset")).ok()?;
    t.lines().find_map(|l| l.trim().strip_prefix("bundleVersion:").map(|v| v.trim().trim_matches('"').to_owned())).filter(|v| !v.is_empty())
}

pub fn valid_version(v: &str) -> bool {
    !v.is_empty() && v.len() <= 64 && v.chars().all(|c| c.is_ascii_alphanumeric() || "._-+".contains(c))
}

// ------------------------------------------------------------------ butler

pub fn butler_target(user: &str, game: &str, channel: &str) -> String {
    format!("{user}/{game}:{channel}")
}

/// `butler push <dir> <user>/<game>:<channel> --userversion <v> --ignore … [--dry-run]`.
pub fn butler_push_args(dir: &Path, user: &str, game: &str, channel: &str, version: &str, dry_run: bool) -> Vec<String> {
    let mut a = vec!["push".to_owned(), dir.display().to_string(), butler_target(user, game, channel), "--userversion".into(), version.to_owned()];
    for p in IGNORE_PATTERNS {
        a.push("--ignore".into());
        a.push((*p).into());
    }
    if dry_run {
        a.push("--dry-run".into());
    }
    a
}

// ------------------------------------------------------------------- steam

/// Quote a KeyValues string (`\` and `"` escaped; paths use `/`, which steamcmd accepts everywhere).
pub fn vdf_str(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn vdf_path(p: &Path) -> String {
    vdf_str(&p.display().to_string().replace('\\', "/"))
}

/// `depot_build_<depot>.vdf`: everything under `content_root`, minus symbols/debug folders.
pub fn depot_build_vdf(depot: u32, content_root: &Path) -> String {
    let mut s = String::from("\"DepotBuild\"\n{\n");
    let _ = writeln!(s, "\t\"DepotID\" {}", vdf_str(&depot.to_string()));
    let _ = writeln!(s, "\t\"ContentRoot\" {}", vdf_path(content_root));
    s.push_str("\t\"FileMapping\"\n\t{\n\t\t\"LocalPath\" \"*\"\n\t\t\"DepotPath\" \".\"\n\t\t\"Recursive\" \"1\"\n\t}\n");
    for p in IGNORE_PATTERNS {
        let pat = if p.starts_with("*.") { (*p).to_owned() } else { format!("{p}*") };
        let _ = writeln!(s, "\t\"FileExclusion\" {}", vdf_str(&pat));
    }
    s.push_str("}\n");
    s
}

/// `app_build_<appid>.vdf` referencing one depot script per depot.
pub fn app_build_vdf(appid: u32, desc: &str, build_output: &Path, depots: &[(u32, PathBuf)], set_live: Option<&str>, preview: bool) -> String {
    let mut s = String::from("\"AppBuild\"\n{\n");
    let _ = writeln!(s, "\t\"AppID\" {}", vdf_str(&appid.to_string()));
    let desc: String = desc.chars().filter(|c| !c.is_control()).take(240).collect();
    let _ = writeln!(s, "\t\"Desc\" {}", vdf_str(&desc));
    let _ = writeln!(s, "\t\"BuildOutput\" {}", vdf_path(build_output));
    if preview {
        s.push_str("\t\"Preview\" \"1\"\n");
    }
    if let Some(b) = set_live.filter(|b| !b.is_empty()) {
        let _ = writeln!(s, "\t\"SetLive\" {}", vdf_str(b));
    }
    s.push_str("\t\"Depots\"\n\t{\n");
    for (d, file) in depots {
        let _ = writeln!(s, "\t\t{} {}", vdf_str(&d.to_string()), vdf_path(file));
    }
    s.push_str("\t}\n}\n");
    s
}

/// `steamcmd +login <user> [<password> [<guard code>]] +run_app_build <vdf> +quit`.
pub fn steamcmd_args(user: &str, password: Option<&str>, guard_code: Option<&str>, app_vdf: &Path) -> Vec<String> {
    let mut a = vec!["+login".to_owned(), user.to_owned()];
    if let Some(p) = password.filter(|p| !p.is_empty()) {
        a.push(p.to_owned());
        if let Some(g) = guard_code.filter(|g| !g.trim().is_empty()) {
            a.push(g.trim().to_owned());
        }
    }
    a.extend(["+run_app_build".to_owned(), app_vdf.display().to_string(), "+quit".to_owned()]);
    a
}

/// A command line for display: `secrets` are replaced by `***`, arguments with spaces quoted.
pub fn display_command(program: &str, args: &[String], secrets: &[&str]) -> String {
    std::iter::once(program.to_owned())
        .chain(args.iter().map(|a| {
            let a = redact(a, secrets);
            if a.contains(' ') { format!("\"{a}\"") } else { a }
        }))
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn redact(line: &str, secrets: &[&str]) -> String {
    let mut out = line.to_owned();
    for s in secrets.iter().filter(|s| s.len() >= 3) {
        out = out.replace(s, "***");
    }
    out
}

// -------------------------------------------------------------------- plan

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    Itch,
    Steam,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PublishItem {
    pub service: Service,
    pub target: BuildTarget,
    pub folder: PathBuf,
    pub files: usize,
    pub bytes: u64,
    /// Fingerprint of the reviewed file paths, bytes and package links.
    pub sha256: String,
    /// `user/game:channel` or `app 480 depot 481 (branch beta)`.
    pub destination: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct PublishPlan {
    pub version: String,
    pub notes: String,
    pub items: Vec<PublishItem>,
    /// butler pushes: (folder, `user/game:channel`).
    pub itch: Vec<(PathBuf, String)>,
    /// Steam app build: (appid, app VDF path, every VDF to write with its contents).
    pub steam: Option<(u32, PathBuf, Vec<(PathBuf, String)>)>,
    /// Commands as they will run, secrets shown as placeholders.
    pub commands: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PublishRequest {
    pub itch: bool,
    pub steam: bool,
    pub targets: Vec<BuildTarget>,
    pub version: String,
    pub notes: String,
}

#[derive(Debug, PartialEq, Eq)]
struct Artifact {
    files: usize,
    bytes: u64,
    sha256: String,
}

fn artifact(folder: &Path) -> Result<Option<Artifact>> {
    let metadata = match std::fs::symlink_metadata(folder) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    ensure!(metadata.is_dir(), "Expected a build directory at {}", folder.display());
    let root = folder.canonicalize()?;
    let ignore: Vec<_> = IGNORE_PATTERNS
        .iter()
        .filter_map(|pattern| globset::Glob::new(pattern).ok())
        .map(|glob| glob.compile_matcher())
        .collect();
    let mut walk = walkdir::WalkDir::new(&root).sort_by_file_name().min_depth(1).into_iter();
    let mut fingerprint = Sha256::new();
    let mut files = 0;
    let mut bytes = 0;
    while let Some(entry) = walk.next() {
        let entry = entry?;
        let path = entry.path();
        let relative = path.strip_prefix(&root)?;
        if ignore.iter().any(|glob| glob.is_match(Path::new(entry.file_name()))) {
            if entry.file_type().is_dir() {
                walk.skip_current_dir();
            }
            continue;
        }
        let kind = entry.file_type();
        let name = relative.as_os_str().as_encoded_bytes();
        fingerprint.update((name.len() as u64).to_le_bytes());
        fingerprint.update(name);
        if kind.is_file() {
            let before = path.symlink_metadata()?;
            ensure!(before.is_file(), "Build file changed: {}", relative.display());
            let content = crate::review::sha256_file(path)?;
            let after = path.symlink_metadata()?;
            ensure!(
                after.is_file() && before.len() == after.len()
                    && before.modified()? == after.modified()?,
                "Build file changed while it was being read: {}", relative.display()
            );
            fingerprint.update(b"file");
            fingerprint.update(content);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fingerprint.update(after.permissions().mode().to_le_bytes());
            }
            files += 1;
            bytes += after.len();
        } else if kind.is_symlink() {
            let target = path.read_link()?;
            let resolved = path.canonicalize()?;
            let inside = resolved.strip_prefix(&root).ok().filter(|p| !p.as_os_str().is_empty());
            ensure!(
                !target.is_absolute() && inside.is_some_and(|p| {
                    p.components().all(|part| !ignore.iter().any(|glob| glob.is_match(Path::new(part.as_os_str()))))
                }),
                "Build link points outside the reviewed files: {}", relative.display()
            );
            let target = target.as_os_str().as_encoded_bytes();
            fingerprint.update(b"link");
            fingerprint.update((target.len() as u64).to_le_bytes());
            fingerprint.update(target);
        } else {
            ensure!(kind.is_dir(), "Unsupported build entry: {}", relative.display());
            fingerprint.update(b"directory");
        }
    }
    Ok(Some(Artifact { files, bytes, sha256: fingerprint.finalize().iter().map(|byte| format!("{byte:02x}")).collect() }))
}

pub fn human_bytes(b: u64) -> String {
    match b {
        b if b >= 1 << 30 => format!("{:.2} GB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1 << 10 => format!("{:.1} KB", b as f64 / 1024.0),
        b => format!("{b} B"),
    }
}

/// Dry run: what would be uploaded where. Network-free; writes nothing.
/// `staging`: folder for the generated Steam scripts and SteamPipe output (`.gamedev-studio/steam`).
pub fn make_plan(settings: &PublishSettings, build_dir: &Path, staging: &Path, req: &PublishRequest, steam_user: Option<&str>) -> Result<PublishPlan> {
    if !valid_version(&req.version) {
        bail!("version `{}` may only contain letters, digits and . _ - + (e.g. 1.2.0)", req.version);
    }
    if !req.itch && !req.steam {
        bail!("pick itch.io and/or Steam");
    }
    let mut plan = PublishPlan { version: req.version.clone(), notes: req.notes.clone(), items: vec![], itch: vec![], steam: None, commands: vec![], warnings: vec![] };
    let mut ready = vec![];
    for &t in &req.targets {
        if !t.publishable() {
            plan.warnings.push(format!("{t}: not published here (iOS builds go through Xcode / App Store Connect)"));
            continue;
        }
        let folder = t.folder(build_dir);
        let Some(artifact) = artifact(&folder).with_context(|| format!("Checking {t} build files"))?.filter(|artifact| artifact.files != 0) else {
            plan.warnings.push(format!("{t}: no build in {} — build for {t} first", folder.display()));
            continue;
        };
        ready.push((t, folder, artifact));
    }
    if req.itch {
        let it = &settings.itch;
        if !it.configured() {
            plan.warnings.push("itch.io: set [publish.itch] user and game first".into());
        } else {
            for (t, folder, artifact) in &ready {
                let channel = it.channel(*t);
                let dest = butler_target(it.user.trim(), it.game.trim(), &channel);
                let args = butler_push_args(folder, it.user.trim(), it.game.trim(), &channel, &req.version, false);
                plan.commands.push(format!("BUTLER_API_KEY=<from secret store> {}", display_command("butler", &args, &[])));
                plan.items.push(PublishItem { service: Service::Itch, target: *t, folder: folder.clone(), files: artifact.files, bytes: artifact.bytes, sha256: artifact.sha256.clone(), destination: dest.clone() });
                plan.itch.push((folder.clone(), dest));
            }
            if ready.iter().any(|(t, ..)| *t == BuildTarget::Webgl) {
                plan.warnings.push("itch.io HTML5: after the first push, set the game's Kind of project to HTML and tick \"This file will be played in the browser\" on the html5 upload".into());
            }
        }
    }
    if req.steam {
        let st = &settings.steam;
        if !st.configured() {
            plan.warnings.push("Steam: set [publish.steam] appid and depots first".into());
        } else {
            let mut depots = vec![];
            let mut vdfs = vec![];
            for (t, folder, artifact) in &ready {
                let Some(depot) = st.depot(*t) else {
                    plan.warnings.push(format!("Steam: no depot configured for {t} ([publish.steam.depots] {} = <depot id>)", t.id()));
                    continue;
                };
                let file = staging.join(format!("depot_build_{depot}.vdf"));
                vdfs.push((file.clone(), depot_build_vdf(depot, folder)));
                depots.push((depot, file));
                let branch = if st.branch.is_empty() { String::new() } else { format!(" (set live on {})", st.branch) };
                plan.items.push(PublishItem { service: Service::Steam, target: *t, folder: folder.clone(), files: artifact.files, bytes: artifact.bytes, sha256: artifact.sha256.clone(), destination: format!("app {} depot {depot}{branch}", st.appid) });
            }
            if st.branch.eq_ignore_ascii_case("default") {
                plan.warnings.push("Steam: the default branch cannot be set live by SteamPipe — the build is uploaded; set it live on the partner site".into());
            }
            if !depots.is_empty() {
                let app_vdf = staging.join(format!("app_build_{}.vdf", st.appid));
                let set_live = Some(st.branch.as_str()).filter(|b| !b.is_empty() && !b.eq_ignore_ascii_case("default"));
                let desc = format!("{} — {}", req.version, req.notes.lines().map(|l| l.trim_start_matches(['#', '-', ' '])).filter(|l| !l.is_empty()).nth(1).unwrap_or("MAGS build"));
                vdfs.push((app_vdf.clone(), app_build_vdf(st.appid, &desc, &staging.join("output"), &depots, set_live, false)));
                let user = steam_user.filter(|u| !u.is_empty()).unwrap_or("<STEAM_USERNAME from secret store>");
                let args = steamcmd_args(user, Some("<password typed at publish>"), Some("<Steam Guard code>"), &app_vdf);
                plan.commands.push(display_command("steamcmd", &args, &[]));
                plan.steam = Some((st.appid, app_vdf, vdfs));
            }
        }
    }
    if plan.items.is_empty() {
        plan.warnings.push("nothing to upload".into());
    }
    Ok(plan)
}

impl PublishPlan {
    /// The confirmation text: exactly what will be uploaded and created.
    pub fn confirmation(&self) -> String {
        let mut s = format!("Publish version {}:\n", self.version);
        for i in &self.items {
            let svc = match i.service {
                Service::Itch => "itch.io",
                Service::Steam => "Steam",
            };
            let _ = writeln!(s, "• upload {} ({} files, {}) → {svc} {}\n  SHA-256 {}", i.folder.display(), i.files, human_bytes(i.bytes), i.destination, i.sha256);
        }
        if let Some((_, _, vdfs)) = &self.steam {
            for (p, _) in vdfs {
                let _ = writeln!(s, "• write {}", p.display());
            }
        }
        s.push_str("• prepend the release notes to Docs/CHANGELOG.md\n");
        s
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    async fn verify_artifacts(&self, service: Service, folder: Option<&Path>) -> Result<()> {
        let expected: Vec<_> = self.items.iter().filter(|item| {
            item.service == service && folder.is_none_or(|folder| item.folder == folder)
        }).cloned().collect();
        tokio::task::spawn_blocking(move || {
            ensure!(!expected.is_empty(), "There are no reviewed build files for this upload.");
            for item in expected {
                let matches = artifact(&item.folder)?.is_some_and(|actual| actual.sha256 == item.sha256);
                ensure!(matches, "{} build changed. Preview the upload again.", item.target);
            }
            Ok(())
        }).await?
    }
}

#[derive(Debug, Clone, Default)]
pub struct PublishCredentials {
    pub butler_api_key: Option<Secret>,
    pub steam_user: Option<String>,
    pub steam_password: Option<Secret>,
    pub steam_guard: Option<Secret>,
}

/// Run a confirmed plan. Output lines go to `log` with every secret redacted.
pub async fn execute(plan: &PublishPlan, butler: &Path, steamcmd: &Path, creds: &PublishCredentials, log: &(dyn Fn(String) + Send + Sync)) -> Result<Vec<String>> {
    let secrets: Vec<String> =
        [creds.butler_api_key.as_ref(), creds.steam_password.as_ref(), creds.steam_guard.as_ref()].into_iter().flatten().map(|s| s.expose().to_owned()).filter(|s| !s.is_empty()).collect();
    let secret_refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
    let mut done = vec![];
    if !plan.itch.is_empty() {
        let key = creds.butler_api_key.as_ref().filter(|k| !k.is_empty()).context("save BUTLER_API_KEY (itch.io → Settings → API keys) in Toolchain → Secrets vault first")?;
        for (folder, dest) in &plan.itch {
            plan.verify_artifacts(Service::Itch, Some(folder)).await?;
            let (user_game, channel) = dest.rsplit_once(':').context("bad itch destination")?;
            let (user, game) = user_game.split_once('/').context("bad itch destination")?;
            let args = butler_push_args(folder, user, game, channel, &plan.version, false);
            log(format!("$ {}", display_command("butler", &args, &secret_refs)));
            let mut cmd = studio_proc::tokio_command(butler);
            cmd.args(&args).env("BUTLER_API_KEY", key.expose());
            run_streaming(cmd, &secret_refs, log, std::time::Duration::from_secs(4 * 3600)).await.with_context(|| format!("butler push to {dest}"))?;
            done.push(format!("itch.io {dest}"));
        }
    }
    if let Some((appid, app_vdf, vdfs)) = &plan.steam {
        plan.verify_artifacts(Service::Steam, None).await?;
        let user = creds.steam_user.as_deref().filter(|u| !u.trim().is_empty()).context("save STEAM_USERNAME in Toolchain → Secrets vault first")?;
        for (p, text) in vdfs {
            if let Some(d) = p.parent() {
                std::fs::create_dir_all(d)?;
            }
            std::fs::write(p, text).with_context(|| format!("writing {}", p.display()))?;
        }
        let args = steamcmd_args(user, creds.steam_password.as_ref().map(Secret::expose), creds.steam_guard.as_ref().map(Secret::expose), app_vdf);
        log(format!("$ {}", display_command("steamcmd", &args, &secret_refs)));
        let mut cmd = studio_proc::tokio_command(steamcmd);
        cmd.args(&args);
        run_streaming(cmd, &secret_refs, log, std::time::Duration::from_secs(4 * 3600)).await.with_context(|| format!("steamcmd app build {appid}"))?;
        done.push(format!("Steam app {appid}"));
    }
    Ok(done)
}

async fn run_streaming(mut cmd: tokio::process::Command, secrets: &[&str], log: &(dyn Fn(String) + Send + Sync), timeout: std::time::Duration) -> Result<()> {
    use tokio::io::{AsyncBufReadExt, BufReader};
    // stdin closed: a tool that wants interactive input (login prompt) fails instead of hanging.
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    let mut child = studio_proc::spawn_tokio(&mut cmd).await.context("starting the upload tool")?;
    let out = child.stdout.take().context("no stdout")?;
    let err = child.stderr.take().context("no stderr")?;
    let mut lines = futures::stream::select(
        tokio_stream_lines(BufReader::new(out).lines()),
        tokio_stream_lines(BufReader::new(err).lines()),
    );
    let mut tail: Vec<String> = vec![];
    let fut = async {
        use futures::StreamExt;
        while let Some(l) = lines.next().await {
            let l = redact(l.trim_end(), secrets);
            if l.trim().is_empty() {
                continue;
            }
            tail.push(l.clone());
            if tail.len() > 20 {
                tail.remove(0);
            }
            log(l);
        }
        child.wait().await
    };
    let status = tokio::time::timeout(timeout, fut).await.context("upload timed out")??;
    if !status.success() {
        bail!("exited with {status}: {}", tail.last().cloned().unwrap_or_default());
    }
    Ok(())
}

fn tokio_stream_lines<R: tokio::io::AsyncBufRead + Unpin + Send + 'static>(lines: tokio::io::Lines<R>) -> futures::stream::BoxStream<'static, String> {
    use futures::StreamExt;
    futures::stream::unfold(lines, |mut l| async move { l.next_line().await.ok().flatten().map(|s| (s, l)) }).boxed()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project_settings::{ItchSettings, SteamSettings};

    fn feat(t: &str, at: i64) -> MergedFeature {
        MergedFeature { idea: format!("idea-{at}"), title: t.into(), commit: "abc".into(), at_ms: at }
    }

    #[test]
    fn notes_and_changelog() {
        let n = release_notes("1.2.0", "2026-12-11", &[feat("Grapple hook", 2), feat("Double jump", 1)]);
        assert_eq!(n, "## 1.2.0 — 2026-12-11\n\n- Double jump\n- Grapple hook\n");
        assert!(release_notes("1.2.1", "d", &[]).contains("Maintenance build"));

        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("Docs/CHANGELOG.md");
        prepend_changelog(&p, &n).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), format!("# Changelog\n\n{}", n));
        prepend_changelog(&p, "## 1.3.0 — x\n\n- New\n").unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.starts_with("# Changelog\n\n## 1.3.0 — x\n\n- New\n\n## 1.2.0"), "{text}");
    }

    #[test]
    fn reads_player_version() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("ProjectSettings")).unwrap();
        std::fs::write(t.path().join("ProjectSettings/ProjectSettings.asset"), "PlayerSettings:\n  productName: X\n  bundleVersion: 0.3.1\n").unwrap();
        assert_eq!(player_version(t.path()).as_deref(), Some("0.3.1"));
        assert!(valid_version("1.0.0-rc.1+5") && !valid_version("1 0") && !valid_version("a;rm"));
    }

    #[test]
    fn butler_and_steamcmd_command_lines() {
        let a = butler_push_args(Path::new("/b/Windows"), "me", "game", "windows", "1.0", false);
        assert_eq!(&a[..5], ["push", "/b/Windows", "me/game:windows", "--userversion", "1.0"]);
        assert!(a.windows(2).any(|w| w == ["--ignore", "*.pdb"]));
        assert!(a.windows(2).any(|w| w == ["--ignore", "*_BurstDebugInformation_DoNotShip"]));
        assert!(!a.contains(&"--dry-run".to_string()));
        assert!(butler_push_args(Path::new("x"), "u", "g", "c", "1", true).ends_with(&["--dry-run".to_string()]));

        let vdf = Path::new("/s/app_build_480.vdf");
        assert_eq!(steamcmd_args("bob", None, None, vdf), ["+login", "bob", "+run_app_build", "/s/app_build_480.vdf", "+quit"]);
        assert_eq!(steamcmd_args("bob", Some("pw"), Some(" K2X9 "), vdf), ["+login", "bob", "pw", "K2X9", "+run_app_build", "/s/app_build_480.vdf", "+quit"]);
        assert_eq!(steamcmd_args("bob", Some(""), Some("K2X9"), vdf)[..2], ["+login", "bob"], "no guard code without a password");
        let shown = display_command("steamcmd", &steamcmd_args("bob", Some("hunter22"), Some("K2X9"), vdf), &["hunter22", "K2X9"]);
        assert_eq!(shown, "steamcmd +login bob *** *** +run_app_build /s/app_build_480.vdf +quit");
        assert_eq!(redact("token abcd123 here", &["abcd123"]), "token *** here");
        assert!(!format!("{:?}", Secret::new("hunter22")).contains("hunter22"));
    }

    #[test]
    fn steam_vdfs() {
        let d = depot_build_vdf(481, Path::new(r"C:\Proj\Builds\Windows"));
        assert_eq!(
            d,
            "\"DepotBuild\"\n{\n\t\"DepotID\" \"481\"\n\t\"ContentRoot\" \"C:/Proj/Builds/Windows\"\n\t\"FileMapping\"\n\t{\n\t\t\"LocalPath\" \"*\"\n\t\t\"DepotPath\" \".\"\n\t\t\"Recursive\" \"1\"\n\t}\n\t\"FileExclusion\" \"*.pdb\"\n\t\"FileExclusion\" \"*_BurstDebugInformation_DoNotShip*\"\n\t\"FileExclusion\" \"*_BackUpThisFolder_ButDontShipItWithYourGame*\"\n}\n"
        );
        let a = app_build_vdf(480, "1.0 — \"Grapple\"\nhook", Path::new("/s/output"), &[(481, PathBuf::from("/s/depot_build_481.vdf"))], Some("beta"), true);
        assert_eq!(
            a,
            "\"AppBuild\"\n{\n\t\"AppID\" \"480\"\n\t\"Desc\" \"1.0 — \\\"Grapple\\\"hook\"\n\t\"BuildOutput\" \"/s/output\"\n\t\"Preview\" \"1\"\n\t\"SetLive\" \"beta\"\n\t\"Depots\"\n\t{\n\t\t\"481\" \"/s/depot_build_481.vdf\"\n\t}\n}\n"
        );
        assert!(!app_build_vdf(480, "x", Path::new("/o"), &[], Some(""), false).contains("SetLive"));
        assert_eq!(vdf_str(r#"a\b"c"#), r#""a\\b\"c""#);
    }

    #[cfg(unix)]
    #[test]
    fn artifact_reviews_relative_package_links_and_refuses_external_targets() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Build");
        std::fs::create_dir_all(root.join("Framework/Versions/A")).unwrap();
        std::fs::write(root.join("Framework/Versions/A/Game"), b"player").unwrap();
        let link = root.join("Framework/Versions/Current");
        std::os::unix::fs::symlink("A", &link).unwrap();
        let reviewed = artifact(&root).unwrap().unwrap();
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink("./A", &link).unwrap();
        assert_ne!(artifact(&root).unwrap().unwrap().sha256, reviewed.sha256);
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink("../../..", &link).unwrap();
        assert!(artifact(&root).is_err());
    }

    #[test]
    fn plan_lists_exactly_what_is_uploaded() {
        let t = tempfile::tempdir().unwrap();
        let builds = t.path().join("Builds");
        std::fs::create_dir_all(builds.join("Windows/Game_Data")).unwrap();
        std::fs::write(builds.join("Windows/Game.exe"), vec![0u8; 2048]).unwrap();
        std::fs::write(builds.join("Windows/Game_Data/level0"), vec![0u8; 100]).unwrap();
        std::fs::write(builds.join("Windows/Game.pdb"), b"sym").unwrap();
        std::fs::create_dir_all(builds.join("Windows/Game_BurstDebugInformation_DoNotShip")).unwrap();
        std::fs::write(builds.join("Windows/Game_BurstDebugInformation_DoNotShip/x.txt"), b"x").unwrap();
        std::fs::create_dir_all(builds.join("WebGL/Build")).unwrap();
        std::fs::write(builds.join("WebGL/index.html"), b"<html>").unwrap();
        let windows = artifact(&builds.join("Windows")).unwrap().unwrap();
        assert_eq!((windows.files, windows.bytes), (2, 2148), "ignored files are not counted");

        let settings = PublishSettings {
            version: String::new(),
            itch: ItchSettings { user: "me".into(), game: "game".into(), channels: Default::default() },
            steam: SteamSettings { appid: 480, depots: [("windows64".to_string(), 481u32)].into(), branch: "beta".into() },
        };
        let req = PublishRequest {
            itch: true,
            steam: true,
            targets: vec![BuildTarget::Windows64, BuildTarget::Webgl, BuildTarget::Macos, BuildTarget::Ios],
            version: "1.0.0".into(),
            notes: "## 1.0.0 — d\n\n- Grapple hook\n".into(),
        };
        let staging = t.path().join(".gamedev-studio/steam");
        let plan = make_plan(&settings, &builds, &staging, &req, Some("bob")).unwrap();
        let dests: Vec<_> = plan.items.iter().map(|i| (i.service, i.target, i.destination.as_str())).collect();
        assert_eq!(
            dests,
            vec![
                (Service::Itch, BuildTarget::Windows64, "me/game:windows"),
                (Service::Itch, BuildTarget::Webgl, "me/game:html5"),
                (Service::Steam, BuildTarget::Windows64, "app 480 depot 481 (set live on beta)"),
            ]
        );
        assert!(plan.warnings.iter().any(|w| w.contains("macOS: no build")));
        assert!(plan.warnings.iter().any(|w| w.contains("iOS")));
        assert!(plan.warnings.iter().any(|w| w.contains("no depot configured for WebGL")));
        let (appid, app_vdf, vdfs) = plan.steam.clone().unwrap();
        assert_eq!(appid, 480);
        assert_eq!(app_vdf, staging.join("app_build_480.vdf"));
        assert!(vdfs[1].1.contains("\"Desc\" \"1.0.0 — Grapple hook\""), "{}", vdfs[1].1);
        assert!(plan.commands.iter().all(|c| !c.contains("hunter")));
        assert!(plan.commands[2].contains("+login bob \"<password typed at publish>\""), "{}", plan.commands[2]);
        let c = plan.confirmation();
        assert!(c.contains("(2 files, 2.1 KB) → itch.io me/game:windows"), "{c}");
        assert!(c.contains("app_build_480.vdf") && c.contains("CHANGELOG.md"), "{c}");
        assert!(!staging.exists(), "the dry run writes nothing");

        assert!(make_plan(&settings, &builds, &staging, &PublishRequest { version: "1 0".into(), ..req.clone() }, None).is_err());
        assert!(make_plan(&settings, &builds, &staging, &PublishRequest { itch: false, steam: false, ..req }, None).is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn execute_passes_key_by_env_and_redacts() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let rec = t.path().join("argv.txt");
        let fake = t.path().join("butler");
        std::fs::write(&fake, format!("#!/bin/sh\necho \"$@\" >> {}\necho \"key=$BUTLER_API_KEY\"\n", rec.display())).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let folder = BuildTarget::Windows64.folder(t.path());
        std::fs::create_dir(&folder).unwrap();
        let player = folder.join("Game.exe");
        std::fs::write(&player, b"reviewed").unwrap();
        let settings = PublishSettings {
            itch: ItchSettings { user: "me".into(), game: "game".into(), channels: Default::default() },
            ..Default::default()
        };
        let request = PublishRequest {
            itch: true,
            targets: vec![BuildTarget::Windows64],
            version: "1.0".into(),
            ..Default::default()
        };
        let plan = make_plan(&settings, t.path(), &t.path().join("steam"), &request, None).unwrap();
        let logs = std::sync::Mutex::new(Vec::<String>::new());
        let creds = PublishCredentials { butler_api_key: Some(Secret::new("itchkey123")), ..Default::default() };
        std::fs::write(&player, b"replaced").unwrap();
        let error = execute(&plan, &fake, Path::new("/nonexistent"), &creds, &|_| {}).await.unwrap_err();
        assert!(error.to_string().contains("build changed"), "{error:#}");
        assert!(!rec.exists(), "a stale build must not start the uploader");
        std::fs::write(&player, b"reviewed").unwrap();
        let done = execute(&plan, &fake, Path::new("/nonexistent"), &creds, &|l| logs.lock().unwrap().push(l)).await.unwrap();
        assert_eq!(done, vec!["itch.io me/game:windows"]);
        let argv = std::fs::read_to_string(&rec).unwrap();
        assert!(argv.starts_with(&format!("push {} me/game:windows --userversion 1.0", t.path().join("Windows").display())), "{argv}");
        assert!(!argv.contains("itchkey123"), "the key is never on the command line");
        let logs = logs.into_inner().unwrap();
        assert!(logs.iter().any(|l| l == "key=***"), "{logs:?}");
        assert!(logs.iter().all(|l| !l.contains("itchkey123")));
        let none = PublishCredentials::default();
        assert!(execute(&plan, &fake, Path::new("/x"), &none, &|_| {}).await.is_err(), "no key → refuse");
    }
}
