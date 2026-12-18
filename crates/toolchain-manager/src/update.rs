//! Self-update from GitHub Releases (Settings → Updates).
//!
//! * [`fetch_latest`] — `GET https://api.github.com/repos/{owner}/{repo}/releases/latest`
//!   (unauthenticated; GitHub only returns the newest **non-prerelease, non-draft** release, i.e.
//!   the "stable" channel). A 403/429 rate limit becomes [`CheckOutcome::RateLimited`].
//! * [`evaluate`] — semver compare with the running version and pick this platform's asset; a
//!   release without a `SHA256SUMS` asset is never offered.
//! * [`download_update`] — downloads `SHA256SUMS` and the asset into the studio data dir and
//!   refuses the asset unless size and SHA-256 match.
//! * [`stage_update`] — extracts into a fresh staging dir (zip-slip safe, no links).
//! * [`apply_update`] — swaps the new files in. A running executable can be **renamed** on
//!   Windows (NTFS), macOS and Linux, so every replaced file (or the whole `.app` bundle) is
//!   moved aside to `<name>.old-<stamp>` and the new copy put in its place; any failure rolls
//!   everything back. The startup watchdog launches the candidate after the old process
//!   exits and can restore the previous version after an unacknowledged startup exits.
//!
//! HTTP goes through the system `curl` (like the toolchain installers): HTTPS only, also for
//! redirects, and the host that finally served each download must be on [`DOWNLOAD_HOSTS`].
//! Nothing here listens on a socket, and nothing runs without an explicit click except the
//! (at most daily) release check.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

pub mod recovery;

/// Default release source (Settings → Updates → repository).
pub const DEFAULT_UPDATE_REPO: &str = "SirQuackyy/MAGS";
/// Checksum file every release must carry (`sha256sum` format: `<hex>  <file name>`).
pub const CHECKSUMS_ASSET: &str = "SHA256SUMS";
/// Hosts allowed to serve release bytes: `github.com/<repo>/releases/download/…` redirects to
/// `release-assets.githubusercontent.com` (older releases: `objects.githubusercontent.com`).
pub const DOWNLOAD_HOSTS: &[&str] = &["github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com"];
/// The automatic check runs at most once per this interval.
pub const CHECK_INTERVAL_MS: u64 = 24 * 60 * 60 * 1000;
pub const WINDOW_PROBE_ARG: &str = "--mags-update-window-probe";
pub const WINDOW_PROBE_READY: &str = "MAGS_UPDATE_WINDOW_READY_V1";
const API_HOST: &str = "api.github.com";
const USER_AGENT: &str = "gamedev-studio-updater";
const MAX_RELEASE_JSON_BYTES: u64 = 4 << 20;
const MAX_CHECKSUMS_BYTES: u64 = 64 << 10;
const MAX_ASSET_BYTES: u64 = 1 << 30;

// ------------------------------------------------------------------ versions

/// Semantic version (`v` prefix and `+build` metadata ignored; missing minor/patch = 0).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    /// Dot-separated prerelease identifiers (`1.2.0-rc.1` → `["rc", "1"]`); empty = release.
    pub pre: Vec<String>,
}

impl Version {
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        let s = s.strip_prefix(['v', 'V']).unwrap_or(s);
        let s = s.split('+').next()?;
        let (core, pre) = match s.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (s, None),
        };
        let num = |x: &str| -> Option<u64> { (!x.is_empty() && x.bytes().all(|b| b.is_ascii_digit())).then(|| x.parse().ok()).flatten() };
        let mut it = core.split('.');
        let major = num(it.next()?)?;
        let minor = it.next().map(num).unwrap_or(Some(0))?;
        let patch = it.next().map(num).unwrap_or(Some(0))?;
        if it.next().is_some() {
            return None;
        }
        let pre = match pre {
            None => vec![],
            Some(p) => {
                let ids: Vec<String> = p.split('.').map(str::to_owned).collect();
                if ids.iter().any(|i| i.is_empty() || !i.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')) {
                    return None;
                }
                ids
            }
        };
        Some(Self { major, minor, patch, pre })
    }

    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }
}

impl Ord for Version {
    fn cmp(&self, o: &Self) -> Ordering {
        (self.major, self.minor, self.patch).cmp(&(o.major, o.minor, o.patch)).then_with(|| match (self.pre.is_empty(), o.pre.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => {
                for (a, b) in self.pre.iter().zip(&o.pre) {
                    let c = match (a.parse::<u64>(), b.parse::<u64>()) {
                        (Ok(x), Ok(y)) => x.cmp(&y),
                        (Ok(_), Err(_)) => Ordering::Less,
                        (Err(_), Ok(_)) => Ordering::Greater,
                        _ => a.cmp(b),
                    };
                    if c != Ordering::Equal {
                        return c;
                    }
                }
                self.pre.len().cmp(&o.pre.len())
            }
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.pre.is_empty() {
            write!(f, "-{}", self.pre.join("."))?;
        }
        Ok(())
    }
}

// ------------------------------------------------------------------ platforms

/// A platform with a published build.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateTarget {
    WindowsX64,
    MacosArm64,
    LinuxX64,
}

impl UpdateTarget {
    /// The build this process can be replaced with (`None`: no published build for it).
    pub fn current() -> Option<Self> {
        if cfg!(all(windows, target_arch = "x86_64")) {
            Some(Self::WindowsX64)
        } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            Some(Self::MacosArm64)
        } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            Some(Self::LinuxX64)
        } else {
            None
        }
    }

    /// Release asset name (what `.github/workflows/release.yml` uploads).
    pub fn asset_name(self) -> &'static str {
        match self {
            Self::WindowsX64 => "gamedev-studio-windows-x64.zip",
            Self::MacosArm64 => "gamedev-studio-macos-arm64.zip",
            Self::LinuxX64 => "gamedev-studio-linux-x64.tar.gz",
        }
    }

    /// The entry that identifies the payload: the main executable, or the `.app` on macOS.
    pub fn main_entry(self) -> &'static str {
        match self {
            Self::WindowsX64 => "gamedev-studio.exe",
            Self::MacosArm64 => MAC_APP_NAME,
            Self::LinuxX64 => "gamedev-studio",
        }
    }
}

/// Bundle name produced by `tools/macos/bundle.sh`.
pub const MAC_APP_NAME: &str = "MAGS.app";
/// The original application name, still used by some installed supervisors.
pub const LEGACY_MAC_APP_NAME: &str = "GameDev Agent Studio.app";

// ------------------------------------------------------------------ release JSON

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
}

/// The fields of GitHub's release object the updater uses.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub assets: Vec<ReleaseAsset>,
}

pub fn parse_release(json: &str) -> Result<Release> {
    serde_json::from_str(json).context("unexpected release JSON from GitHub")
}

/// A verified-downloadable newer release for this platform.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvailableUpdate {
    /// Release tag (`v0.2.0`).
    pub tag: String,
    pub version: String,
    pub release_url: String,
    pub notes: String,
    pub asset: ReleaseAsset,
    pub checksums: ReleaseAsset,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckOutcome {
    UpToDate { latest: String },
    Available(AvailableUpdate),
    /// A newer release exists but can't be installed here (no build for this platform, no
    /// `SHA256SUMS`, unexpected URLs…). Shown with a link to the release page.
    NotInstallable { version: String, release_url: String, reason: String },
    /// The repository has no published (non-prerelease) release yet, or it is private/unknown.
    NoRelease,
    /// GitHub's anonymous API limit (60 requests/hour per IP) is used up.
    RateLimited { reset_epoch_secs: Option<u64> },
}

/// `owner/repo` with GitHub's allowed characters.
pub fn validate_repo(repo: &str) -> Result<()> {
    let ok = |s: &str| !s.is_empty() && s.len() <= 100 && s != "." && s != ".." && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
    match repo.split_once('/') {
        Some((o, r)) if ok(o) && ok(r) => Ok(()),
        _ => bail!("update repository must look like owner/name (got {repo:?})"),
    }
}

/// Release assets must come from `https://github.com/<repo>/releases/download/…`
/// (case-insensitive: GitHub may report the repository's canonical casing).
pub fn validate_asset_url(repo: &str, url: &str) -> Result<()> {
    let prefix = format!("https://github.com/{repo}/releases/download/");
    let rest = url.get(prefix.len()..);
    let ok = url.len() > prefix.len()
        && url.is_char_boundary(prefix.len())
        && url[..prefix.len()].eq_ignore_ascii_case(&prefix)
        && rest.is_some_and(|r| !r.contains("..") && !r.contains(['?', '#', '\\']));
    if !ok {
        bail!("refusing release asset URL outside {prefix}: {url}");
    }
    Ok(())
}

pub fn select_asset(release: &Release, target: UpdateTarget) -> Option<&ReleaseAsset> {
    release.assets.iter().find(|a| a.name == target.asset_name())
}

/// Compare `release` (the stable channel's latest) with the running version.
pub fn evaluate(repo: &str, release: &Release, current: &Version, target: UpdateTarget) -> CheckOutcome {
    let latest = release.tag_name.clone();
    let not_installable = |reason: String| CheckOutcome::NotInstallable { version: latest.clone(), release_url: release.html_url.clone(), reason };
    let Some(v) = Version::parse(&release.tag_name) else {
        return not_installable(format!("release tag {:?} is not a version number", release.tag_name));
    };
    // stable channel: never offer drafts or prereleases (GitHub's /latest already skips them)
    if release.draft || release.prerelease || v.is_prerelease() || v <= *current {
        return CheckOutcome::UpToDate { latest };
    }
    let Some(asset) = select_asset(release, target) else {
        return not_installable(format!("release {latest} has no {} asset", target.asset_name()));
    };
    let Some(sums) = release.assets.iter().find(|a| a.name == CHECKSUMS_ASSET) else {
        return not_installable(format!("release {latest} has no {CHECKSUMS_ASSET} asset, so the download can't be verified"));
    };
    for a in [asset, sums] {
        if let Err(e) = validate_asset_url(repo, &a.browser_download_url) {
            return not_installable(format!("{e:#}"));
        }
    }
    CheckOutcome::Available(AvailableUpdate {
        tag: latest.clone(),
        version: v.to_string(),
        release_url: release.html_url.clone(),
        notes: release.body.clone().unwrap_or_default(),
        asset: asset.clone(),
        checksums: sums.clone(),
    })
}

// ------------------------------------------------------------------ checksums

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// `sha256sum` output (`<hex>  <name>` or `<hex> *<name>`) → name → lowercase hex.
pub fn parse_sha256sums(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((hash, rest)) = line.split_once(char::is_whitespace) else { continue };
        let name = rest.trim_start();
        let name = name.strip_prefix('*').unwrap_or(name);
        let name = name.strip_prefix("./").unwrap_or(name);
        if is_sha256_hex(hash) && !name.is_empty() {
            out.insert(name.to_owned(), hash.to_ascii_lowercase());
        }
    }
    out
}

pub fn expected_sha256(sums: &str, asset_name: &str) -> Result<String> {
    parse_sha256sums(sums).remove(asset_name).with_context(|| format!("{CHECKSUMS_ASSET} has no entry for {asset_name}"))
}

// ------------------------------------------------------------------ HTTP (curl)

fn curl_program() -> PathBuf {
    if cfg!(windows) {
        // Windows 10 1803+ ships curl.exe in System32; use it by absolute path.
        if let Some(sys) = std::env::var_os("SystemRoot") {
            let p = PathBuf::from(sys).join("System32").join("curl.exe");
            if p.is_file() {
                return p;
            }
        }
        return PathBuf::from("curl.exe");
    }
    let p = PathBuf::from("/usr/bin/curl");
    if p.is_file() {
        p
    } else {
        PathBuf::from("curl")
    }
}

struct Fetched {
    status: u16,
    effective_url: String,
    headers: String,
}

/// `https://host[:port]/…` → `host` (lowercase).
pub fn url_host(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?;
    let host = host.split(':').next()?;
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

/// GET `url` into `out` (no `--fail`: the status code is returned so 403/404 can be handled).
fn curl_get(url: &str, out: &Path, accept: &str, max_bytes: u64, max_secs: u32) -> Result<Fetched> {
    if !url.starts_with("https://") {
        bail!("refusing non-https URL {url}");
    }
    let headers = out.with_extension("headers");
    let o = studio_proc::std_command(curl_program())
        .args(["--silent", "--show-error", "--location", "--proto", "=https", "--proto-redir", "=https", "--max-redirs", "5"])
        .args(["--connect-timeout", "20", "--speed-limit", "1024", "--speed-time", "60"])
        .arg("--max-time")
        .arg(max_secs.to_string())
        .arg("--max-filesize")
        .arg(max_bytes.to_string())
        .args(["-H", &format!("Accept: {accept}"), "-A", USER_AGENT])
        .arg("-D")
        .arg(&headers)
        .arg("-o")
        .arg(out)
        .args(["-w", "%{http_code} %{url_effective}"])
        .arg(url)
        .stdin(Stdio::null())
        .output()
        .context("running curl (needed for updates)")?;
    let headers_text = std::fs::read_to_string(&headers).unwrap_or_default();
    let _ = std::fs::remove_file(&headers);
    if !o.status.success() {
        let _ = std::fs::remove_file(out);
        bail!("download of {url} failed: {}", String::from_utf8_lossy(&o.stderr).trim());
    }
    let w = String::from_utf8_lossy(&o.stdout).into_owned();
    let (code, eff) = w.trim().split_once(' ').unwrap_or((w.trim(), ""));
    Ok(Fetched { status: code.parse().unwrap_or(0), effective_url: eff.to_owned(), headers: headers_text })
}

/// Last value of a response header (curl `-D` dumps every hop of a redirect chain).
fn header(headers: &str, name: &str) -> Option<String> {
    headers
        .lines()
        .filter_map(|l| l.split_once(':'))
        .filter(|(k, _)| k.trim().eq_ignore_ascii_case(name))
        .map(|(_, v)| v.trim().to_owned())
        .next_back()
}

/// HTTP status → outcome for the API call (pure; `body_path` holds the response body).
fn interpret_api_response(f: &Fetched, body: &str) -> Result<Option<CheckOutcome>> {
    match f.status {
        200 => Ok(None),
        404 => Ok(Some(CheckOutcome::NoRelease)),
        403 | 429 => {
            let limited = f.status == 429
                || header(&f.headers, "x-ratelimit-remaining").as_deref() == Some("0")
                || body.to_ascii_lowercase().contains("rate limit");
            if limited {
                let reset = header(&f.headers, "x-ratelimit-reset").and_then(|v| v.parse().ok()).or_else(|| {
                    let retry: u64 = header(&f.headers, "retry-after")?.parse().ok()?;
                    Some(now_ms() / 1000 + retry)
                });
                Ok(Some(CheckOutcome::RateLimited { reset_epoch_secs: reset }))
            } else {
                bail!("GitHub refused the release check (HTTP 403)")
            }
        }
        0 => bail!("no HTTP response from GitHub"),
        s => bail!("GitHub answered HTTP {s} to the release check"),
    }
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Ask GitHub for the stable channel's latest release and compare it with `current`.
/// `scratch` is a writable dir for the response body (e.g. `<data>/updates`).
pub fn fetch_latest(repo: &str, current: &Version, target: UpdateTarget, scratch: &Path) -> Result<CheckOutcome> {
    validate_repo(repo)?;
    std::fs::create_dir_all(scratch).with_context(|| format!("creating {}", scratch.display()))?;
    let body_path = scratch.join(format!("latest-{}.json", std::process::id()));
    let url = format!("https://{API_HOST}/repos/{repo}/releases/latest");
    let f = curl_get(&url, &body_path, "application/vnd.github+json", MAX_RELEASE_JSON_BYTES, 60)?;
    let body = std::fs::read_to_string(&body_path).unwrap_or_default();
    let _ = std::fs::remove_file(&body_path);
    if let Some(early) = interpret_api_response(&f, &body)? {
        return Ok(early);
    }
    // a renamed repository redirects to api.github.com/repositories/<id>/…
    if url_host(&f.effective_url).as_deref() != Some(API_HOST) {
        bail!("release check was redirected away from {API_HOST}: {}", f.effective_url);
    }
    let release = parse_release(&body)?;
    Ok(evaluate(repo, &release, current, target))
}

fn download_checked(url: &str, out: &Path, max_bytes: u64) -> Result<()> {
    let f = curl_get(url, out, "application/octet-stream", max_bytes, 3600)?;
    let host = url_host(&f.effective_url).unwrap_or_default();
    if f.status != 200 || !DOWNLOAD_HOSTS.contains(&host.as_str()) {
        let _ = std::fs::remove_file(out);
        if f.status != 200 {
            bail!("download of {url} failed (HTTP {})", f.status);
        }
        bail!("download of {url} was served by unexpected host {host:?}");
    }
    Ok(())
}

/// Tag → a safe directory name.
fn tag_dir(tag: &str) -> String {
    let s: String = tag.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect();
    let s = s.trim_matches('.').to_owned();
    if s.is_empty() {
        "release".into()
    } else {
        s
    }
}

/// Download `SHA256SUMS` and the asset into `<updates_dir>/<tag>/`; the asset is kept only if
/// its size and SHA-256 match. Returns the verified archive.
pub fn download_update(repo: &str, update: &AvailableUpdate, updates_dir: &Path) -> Result<PathBuf> {
    validate_repo(repo)?;
    validate_asset_url(repo, &update.asset.browser_download_url)?;
    validate_asset_url(repo, &update.checksums.browser_download_url)?;
    if update.asset.name.contains(['/', '\\']) || update.asset.name.starts_with('.') {
        bail!("bad asset name {:?}", update.asset.name);
    }
    let dir = updates_dir.join(tag_dir(&update.tag));
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let sums_path = dir.join(CHECKSUMS_ASSET);
    download_checked(&update.checksums.browser_download_url, &sums_path, MAX_CHECKSUMS_BYTES)?;
    let sums = std::fs::read_to_string(&sums_path).context("reading SHA256SUMS")?;
    let expected = expected_sha256(&sums, &update.asset.name)?;
    let part = dir.join(format!("{}.part", update.asset.name));
    download_checked(&update.asset.browser_download_url, &part, MAX_ASSET_BYTES)?;
    let archive = dir.join(&update.asset.name);
    verify_download(&part, update.asset.size, &expected, &archive)?;
    Ok(archive)
}

/// Size (when GitHub reported one) and SHA-256 check, then move `part` to `dest`.
pub fn verify_download(part: &Path, expected_size: u64, expected_sha256: &str, dest: &Path) -> Result<()> {
    let result = (|| {
        let len = std::fs::metadata(part)?.len();
        if expected_size > 0 && len != expected_size {
            bail!("downloaded {len} bytes, the release lists {expected_size}");
        }
        crate::verify_sha256(part, expected_sha256)?;
        if dest.exists() {
            std::fs::remove_file(dest)?;
        }
        std::fs::rename(part, dest)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(part);
    }
    result
}

// ------------------------------------------------------------------ extraction

fn safe_rel(rel: &str) -> bool {
    !rel.is_empty() && !rel.contains('\\') && Path::new(rel).components().all(|c| matches!(c, std::path::Component::Normal(_)))
}

/// Pure-Rust zip extraction (zip-slip safe, no symlinks; Unix modes restored).
pub fn extract_zip_to(archive: &Path, dest: &Path) -> Result<usize> {
    let f = std::fs::File::open(archive).with_context(|| format!("opening {}", archive.display()))?;
    let mut z = zip::ZipArchive::new(f).context("not a zip archive")?;
    let mut n = 0;
    let mut total: u64 = 0;
    for i in 0..z.len() {
        let mut e = z.by_index(i)?;
        let name = e.name()?.replace('\\', "/");
        let rel = name.trim_end_matches('/');
        if rel.is_empty() || rel.split('/').any(|c| c == "__MACOSX") {
            continue;
        }
        if !safe_rel(rel) {
            bail!("unsafe path in update archive: {name:?}");
        }
        if e.is_symlink() {
            bail!("update archive contains a symlink ({name}); refusing");
        }
        let p = dest.join(rel);
        if e.is_dir() {
            std::fs::create_dir_all(&p)?;
            continue;
        }
        total += e.size();
        if total > 4 * MAX_ASSET_BYTES {
            bail!("update archive is too large");
        }
        std::fs::create_dir_all(p.parent().context("entry without parent")?)?;
        let mut out = std::fs::File::create(&p).with_context(|| format!("creating {}", p.display()))?;
        std::io::copy(&mut e, &mut out)?;
        #[cfg(unix)]
        if let Some(mode) = e.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode & 0o777))?;
        }
        n += 1;
    }
    Ok(n)
}

/// Refuse anything but plain files and directories below `dir`.
fn reject_links(dir: &Path) -> Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            bail!("update contains a link ({}); refusing", entry.path().display());
        }
        if ft.is_dir() {
            reject_links(&entry.path())?;
        }
    }
    Ok(())
}

/// The dir holding [`UpdateTarget::main_entry`]: the staging root or its single top folder.
pub fn payload_root(staging: &Path, target: UpdateTarget) -> Result<PathBuf> {
    let marker = target.main_entry();
    if staging.join(marker).exists() {
        return Ok(staging.to_path_buf());
    }
    for e in std::fs::read_dir(staging)?.flatten() {
        if e.file_type().is_ok_and(|t| t.is_dir()) && e.path().join(marker).exists() {
            return Ok(e.path());
        }
    }
    bail!("the update archive does not contain {marker}")
}

/// Extract the verified archive into a fresh `staging` dir; returns the payload root.
pub fn stage_update(archive: &Path, target: UpdateTarget, staging: &Path) -> Result<PathBuf> {
    if staging.exists() {
        std::fs::remove_dir_all(staging).with_context(|| format!("clearing {}", staging.display()))?;
    }
    std::fs::create_dir_all(staging)?;
    match target {
        UpdateTarget::WindowsX64 => {
            extract_zip_to(archive, staging)?;
        }
        UpdateTarget::MacosArm64 => {
            // ditto keeps the bundle's code signature resources and permissions exactly.
            let ditto = Path::new("/usr/bin/ditto");
            if ditto.is_file() {
                let o = studio_proc::std_command(ditto).arg("-x").arg("-k").arg(archive).arg(staging).stdin(Stdio::null()).output()?;
                if !o.status.success() {
                    bail!("ditto could not extract the update: {}", String::from_utf8_lossy(&o.stderr).trim());
                }
                // bundles legitimately contain symlinks only in frameworks; ours has none
                reject_links(staging)?;
            } else {
                extract_zip_to(archive, staging)?;
            }
        }
        UpdateTarget::LinuxX64 => {
            // GNU/BSD tar refuse absolute and `..` member names; links are rejected below.
            let o = studio_proc::std_command("tar").arg("-xzf").arg(archive).arg("-C").arg(staging).arg("--no-same-owner").stdin(Stdio::null()).output().context("running tar")?;
            if !o.status.success() {
                bail!("tar could not extract the update: {}", String::from_utf8_lossy(&o.stderr).trim());
            }
            reject_links(staging)?;
        }
    }
    let root = payload_root(staging, target)?;
    #[cfg(unix)]
    if target != UpdateTarget::MacosArm64 {
        use std::os::unix::fs::PermissionsExt;
        for exe in ["gamedev-studio", "gamedev-studio-mcp", "mags-node"] {
            let p = root.join(exe);
            if p.is_file() {
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755))?;
            }
        }
    }
    Ok(root)
}

// ------------------------------------------------------------------ install location

/// What gets replaced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum InstallLayout {
    /// Windows / Linux: the folder holding `gamedev-studio(.exe)`; payload files replace theirs.
    Dir(PathBuf),
    /// macOS: the whole `MAGS.app`.
    MacBundle(PathBuf),
}

/// A cargo output dir (`target/debug`, a custom `CARGO_TARGET_DIR/release`…): never self-update.
pub fn is_dev_build(exe_dir: &Path) -> bool {
    if exe_dir.join(".fingerprint").is_dir() {
        return true;
    }
    let s = exe_dir.to_string_lossy().to_ascii_lowercase();
    let names: Vec<&str> = s.split(['/', '\\']).filter(|c| !c.is_empty()).collect();
    names.windows(2).any(|w| w[0] == "target" && (w[1] == "debug" || w[1] == "release"))
}

pub fn install_layout(current_exe: &Path, target: UpdateTarget) -> Result<InstallLayout> {
    let dir = current_exe.parent().context("executable has no parent directory")?;
    if is_dev_build(dir) {
        bail!("this is a development build ({}): update it with git pull + cargo build instead", dir.display());
    }
    match target {
        UpdateTarget::MacosArm64 => current_exe
            .ancestors()
            .find(|a| a.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")))
            .map(|a| InstallLayout::MacBundle(a.to_path_buf()))
            .context("not running from an .app bundle — install with tools/install.sh first"),
        _ => Ok(InstallLayout::Dir(dir.to_path_buf())),
    }
}

// ------------------------------------------------------------------ apply

/// Result of [`apply_update`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Applied {
    /// What to start after this process exits ([`relaunch`]).
    pub relaunch: PathBuf,
    /// The moved-aside originals (`*.old-<stamp>`), for [`cleanup_previous`].
    pub moved_aside: Vec<PathBuf>,
    /// Portable files that had no predecessor and must also leave on rollback.
    added: Vec<PathBuf>,
}

fn aside_path(p: &Path, stamp: &str) -> PathBuf {
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    p.with_file_name(format!("{name}.old-{stamp}"))
}

fn walk_files(root: &Path, rel: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(root.join(rel))?.collect::<std::result::Result<_, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let ft = e.file_type()?;
        let r = rel.join(e.file_name());
        if ft.is_symlink() {
            bail!("refusing link {}", r.display());
        } else if ft.is_dir() {
            walk_files(root, &r, out)?;
        } else {
            out.push(r);
        }
    }
    Ok(())
}

/// Windows / Linux: rename each existing file aside and copy the new one in (per file:
/// copy to `<name>.new-<stamp>` then rename). All-or-nothing.
pub fn apply_files(payload: &Path, install_dir: &Path, stamp: &str) -> Result<Vec<PathBuf>> {
    let (backups, _) = swap_files(payload, install_dir, stamp)?;
    Ok(backups)
}

fn swap_files(payload: &Path, install_dir: &Path, stamp: &str) -> Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let mut files = vec![];
    walk_files(payload, Path::new(""), &mut files)?;
    if files.is_empty() {
        bail!("the update payload is empty");
    }
    // (dest, aside if an original existed)
    let mut done: Vec<(PathBuf, Option<PathBuf>)> = vec![];
    let result = (|| -> Result<()> {
        for rel in &files {
            let src = payload.join(rel);
            let dest = install_dir.join(rel);
            if dest.is_dir() {
                bail!("{} is a directory in the install folder", dest.display());
            }
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let fresh = dest.with_file_name(format!("{}.new-{stamp}", dest.file_name().unwrap_or_default().to_string_lossy()));
            std::fs::copy(&src, &fresh).with_context(|| format!("copying {} into {}", rel.display(), install_dir.display()))?;
            let aside = if dest.exists() {
                let a = aside_path(&dest, stamp);
                let _ = std::fs::remove_file(&a);
                if let Err(e) = std::fs::rename(&dest, &a) {
                    let _ = std::fs::remove_file(&fresh);
                    return Err(e).with_context(|| format!("moving {} aside", dest.display()));
                }
                Some(a)
            } else {
                None
            };
            done.push((dest.clone(), aside));
            std::fs::rename(&fresh, &dest).with_context(|| format!("moving the new {} into place", rel.display()))?;
        }
        Ok(())
    })();
    if let Err(e) = result {
        for (dest, aside) in done.into_iter().rev() {
            if let Some(a) = aside {
                let _ = std::fs::remove_file(&dest);
                let _ = std::fs::rename(&a, &dest);
            } else {
                let _ = std::fs::remove_file(&dest);
            }
        }
        for rel in &files {
            let dest = install_dir.join(rel);
            let _ = std::fs::remove_file(dest.with_file_name(format!("{}.new-{stamp}", dest.file_name().unwrap_or_default().to_string_lossy())));
        }
        return Err(e.context("update rolled back; the installed version is unchanged"));
    }
    let mut backups = Vec::new();
    let mut added = Vec::new();
    for (destination, backup) in done {
        if let Some(backup) = backup {
            backups.push(backup);
        } else {
            added.push(destination);
        }
    }
    Ok((backups, added))
}

#[cfg(target_os = "macos")]
fn rename_bundle(from: &Path, to: &Path, flags: libc::c_uint) -> std::io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let from = CString::new(from.as_os_str().as_bytes()).map_err(std::io::Error::other)?;
    let to = CString::new(to.as_os_str().as_bytes()).map_err(std::io::Error::other)?;
    // Both strings remain valid until the synchronous filesystem operation returns.
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), flags) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

/// Keep the registered application path available throughout the update.
#[cfg(target_os = "macos")]
fn apply_bundle(new_app: &Path, app: &Path, stamp: &str) -> Result<PathBuf> {
    for bundle in [new_app, app] {
        anyhow::ensure!(bundle.symlink_metadata()?.is_dir(),
            "Expected an application bundle at {}", bundle.display());
    }
    let aside = aside_path(app, stamp);
    let moved = match rename_bundle(new_app, &aside, libc::RENAME_EXCL) {
        Ok(()) => true,
        Err(error) if error.raw_os_error() == Some(libc::EXDEV) => {
            // Prepare on the destination volume while the incumbent path still
            // points to the old application. ditto preserves the signed bundle.
            std::fs::create_dir(&aside)?;
            let result = (|| -> Result<()> {
                let copied = studio_proc::std_command("/usr/bin/ditto")
                    .args([new_app, aside.as_path()]).status()?;
                anyhow::ensure!(copied.success(), "Could not stage the application on the install volume");
                let verified = studio_proc::std_command("/usr/bin/codesign")
                    .args(["--verify", "--deep", "--strict"]).arg(&aside).status()?;
                anyhow::ensure!(verified.success(), "Copied application failed signature verification");
                Ok(())
            })();
            if let Err(error) = result {
                std::fs::remove_dir_all(&aside).with_context(|| format!("{error:#}; removing incomplete bundle"))?;
                return Err(error);
            }
            false
        }
        Err(error) => return Err(error).context("Preparing the candidate beside the installed app"),
    };
    if let Err(error) = rename_bundle(app, &aside, libc::RENAME_SWAP) {
        let cleanup = if moved {
            rename_bundle(&aside, new_app, libc::RENAME_EXCL)
        } else {
            std::fs::remove_dir_all(&aside)
        };
        cleanup.with_context(|| format!("Atomic swap failed ({error}); candidate retained at {}", aside.display()))?;
        return Err(error).context("Atomic swap failed; the installed application is still in place");
    }
    Ok(aside)
}

#[cfg(target_os = "macos")]
fn restore_bundle(applied: &Applied, app: &Path, stamp: &str) -> Result<()> {
    let backup = aside_path(app, stamp);
    anyhow::ensure!(applied.relaunch == app && applied.moved_aside == [backup.clone()]
        && applied.added.is_empty() && app.symlink_metadata()?.is_dir()
        && backup.symlink_metadata()?.is_dir(), "Invalid macOS rollback bundle");
    let rejected = aside_path(app, &format!("rejected-{stamp}"));
    anyhow::ensure!(
        std::fs::symlink_metadata(&rejected).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound),
        "A rejected update already exists at {}", rejected.display());
    rename_bundle(app, &backup, libc::RENAME_SWAP).context("Restoring the previous macOS application")?;
    rename_bundle(&backup, &rejected, libc::RENAME_EXCL)
        .with_context(|| format!("Previous application restored; rejected update remains at {}", backup.display()))?;
    Ok(())
}

/// Restore the original installation and quarantine files from the failed update.
pub fn restore_update(applied: &Applied, layout: &InstallLayout, stamp: &str) -> Result<()> {
    if let InstallLayout::MacBundle(_app) = layout {
        #[cfg(target_os = "macos")]
        return restore_bundle(applied, _app, stamp);
        #[cfg(not(target_os = "macos"))]
        bail!("macOS bundles must be restored on macOS");
    }
    let suffix = format!(".old-{stamp}");
    let rejected_stamp = format!("rejected-{stamp}");
    let mut plan = Vec::new();
    for backup in &applied.moved_aside {
        let name = backup.file_name().and_then(|s| s.to_str())
            .and_then(|s| s.strip_suffix(&suffix)).context("Unexpected backup")?;
        let original = backup.with_file_name(name);
        plan.push((original.clone(), Some((backup.clone(), original))));
    }
    plan.extend(applied.added.iter().cloned().map(|path| (path, None)));
    for (live, backup) in &plan {
        anyhow::ensure!(
            live.exists() && backup.as_ref().is_none_or(|(path, _)| path.exists())
                && std::fs::symlink_metadata(aside_path(live, &rejected_stamp))
                    .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound),
            "Install rollback needs manual review at {}", live.display()
        );
    }
    let mut renamed = Vec::new();
    let restore = (|| -> Result<()> {
        for (live, backup) in plan {
            let rejected = aside_path(&live, &rejected_stamp);
            std::fs::rename(&live, &rejected)?;
            renamed.push((live, rejected));
            if let Some((backup, original)) = backup {
                std::fs::rename(&backup, &original)?;
                renamed.push((backup, original));
            }
        }
        Ok(())
    })();
    if let Err(error) = restore {
        let mut undo_errors = Vec::new();
        for (from, to) in renamed.into_iter().rev() {
            if let Err(error) = std::fs::rename(&to, &from) {
                undo_errors.push(format!("{}: {error}", to.display()));
            }
        }
        anyhow::ensure!(undo_errors.is_empty(),
            "Install rollback failed ({error}) and needs manual review: {}", undo_errors.join(", "));
        return Err(error.context("Install rollback could not complete; the pre-rollback files were restored"));
    }
    Ok(())
}

pub fn apply_update(payload: &Path, layout: &InstallLayout, target: UpdateTarget, stamp: &str) -> Result<Applied> {
    match layout {
        InstallLayout::Dir(dir) => {
            let (moved_aside, added) = swap_files(payload, dir, stamp)?;
            Ok(Applied { relaunch: dir.join(target.main_entry()), moved_aside, added })
        }
        #[cfg(target_os = "macos")]
        InstallLayout::MacBundle(app) => {
            let aside = apply_bundle(&payload.join(MAC_APP_NAME), app, stamp)?;
            // Supervisors and shortcuts keep using the registered path, including
            // installations that still have the original application name.
            Ok(Applied { relaunch: app.clone(), moved_aside: vec![aside], added: vec![] })
        }
        #[cfg(not(target_os = "macos"))]
        InstallLayout::MacBundle(_) => bail!("macOS bundles must be updated on macOS"),
    }
}

/// Wait up to 120 seconds for this Studio process to exit. Start the updated build
/// only after the process is gone: `/bin/sh` on macOS / Linux (`open -n` for the bundle), hidden
/// PowerShell (`Wait-Process` + `Start-Process`) on Windows. Pure, for tests.
pub fn relaunch_command(applied: &Applied, pid: u32, windows: bool) -> (String, Vec<String>) {
    relaunch_command_with_wait(applied, pid, windows, 120)
}

fn relaunch_command_with_wait(applied: &Applied, pid: u32, windows: bool, timeout_secs: u32) -> (String, Vec<String>) {
    let target = &applied.relaunch;
    if windows {
        let q = |p: &Path| format!("'{}'", p.display().to_string().replace('\'', "''"));
        let dir = target.parent().unwrap_or(Path::new("."));
        let script = format!(
            "Wait-Process -Id {pid} -Timeout {timeout_secs} -ErrorAction SilentlyContinue; if (Get-Process -Id {pid} -ErrorAction SilentlyContinue) {{ exit 1 }}; Start-Process -FilePath {} -WorkingDirectory {}",
            q(target),
            q(dir)
        );
        let ps = std::env::var_os("SystemRoot")
            .map(|r| PathBuf::from(r).join("System32").join("WindowsPowerShell").join("v1.0").join("powershell.exe"))
            .filter(|p| p.is_file())
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "powershell.exe".into());
        let mut args: Vec<String> = ["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-EncodedCommand"].map(String::from).to_vec();
        args.push(utf16le_base64(&script));
        return (ps, args);
    }
    let script = format!(r#"p="$1"; shift; i=0; while kill -0 "$p" 2>/dev/null && [ "$i" -lt {} ]; do sleep 0.2; i=$((i+1)); done; if kill -0 "$p" 2>/dev/null; then exit 1; fi; exec "$@""#, timeout_secs.saturating_mul(5));
    let mut args: Vec<String> = vec!["-c".into(), script.into(), "gamedev-studio-relaunch".into(), pid.to_string()];
    if target.extension().is_some_and(|e| e == "app") {
        args.extend(["/usr/bin/open".to_string(), "-n".into()]);
    }
    args.push(target.display().to_string());
    ("/bin/sh".into(), args)
}

/// Base64 of the UTF-16LE bytes (PowerShell `-EncodedCommand`).
fn utf16le_base64(s: &str) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let bytes: Vec<u8> = s.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for (i, shift) in [18u32, 12, 6, 0].into_iter().enumerate() {
            out.push(if i <= c.len() { T[(n >> shift & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// Spawn [`relaunch_command`] for this process; the caller quits right after, and the updated
/// studio starts once this process is gone (no overlap with its Codex sessions / project DB).
pub fn relaunch(applied: &Applied) -> Result<()> {
    let (program, args) = relaunch_command(applied, std::process::id(), cfg!(windows));
    studio_proc::std_command(&program)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("starting the relaunch step for {}", applied.relaunch.display()))?;
    Ok(())
}

/// Run only the staged binary's isolated native-window check before asking the
/// incumbent to drain. A successful result requires both the proof and a clean exit.
pub async fn probe_update_window(executable: &Path) -> Result<()> {
    probe_update_window_with_timeout(executable, std::time::Duration::from_secs(60)).await
}

async fn probe_update_window_with_timeout(executable: &Path, timeout: std::time::Duration) -> Result<()> {
    use tokio::io::AsyncReadExt;

    let mut command = studio_proc::tokio_command(executable);
    command.arg(WINDOW_PROBE_ARG)
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())
        .env_clear().kill_on_drop(true);
    for key in [
        "DISPLAY", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "XAUTHORITY", "DBUS_SESSION_BUS_ADDRESS",
        "SYSTEMROOT", "WINDIR", "LANG", "LC_ALL",
    ] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    let mut child = command.spawn().context("Could not start the updated desktop window check")?;
    let stdout = child.stdout.take().context("Updated desktop window check closed its output")?;
    let (status, proof) = tokio::time::timeout(timeout, async {
        let mut proof = Vec::new();
        stdout.take(1024).read_to_end(&mut proof).await?;
        Ok::<_, std::io::Error>((child.wait().await?, proof))
    }).await.context("Updated desktop window check timed out. The current desktop remains in control")??;
    anyhow::ensure!(
        status.success()
            && std::str::from_utf8(&proof).is_ok_and(|value| value.trim() == WINDOW_PROBE_READY),
        "Updated desktop could not open and draw a native window. The current desktop remains in control."
    );
    Ok(())
}

// ------------------------------------------------------------------ bookkeeping

/// `<updates_dir>/state.json`: last automatic check and the moved-aside files still to delete.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateState {
    pub last_check_ms: u64,
    pub latest_seen: Option<String>,
    pub pending_cleanup: Vec<PathBuf>,
    pub pending_startup: Option<PendingStartup>,
    pub last_recovery: Option<String>,
}

/// The backup remains available until this executable starts and verifies these projects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingStartup {
    #[serde(default)]
    pub generation: String,
    pub executable_sha256: String,
    /// True for a project that must retain its Companion connection.
    pub projects: BTreeMap<PathBuf, bool>,
}

impl UpdateState {
    pub fn load(updates_dir: &Path) -> Self {
        Self::load_checked(updates_dir).unwrap_or_default()
    }

    pub fn load_checked(updates_dir: &Path) -> Result<Self> {
        match std::fs::read_to_string(updates_dir.join("state.json")) {
            Ok(state) => Ok(serde_json::from_str(&state)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn save(&self, updates_dir: &Path) -> Result<()> {
        crate::write_atomic(&updates_dir.join("state.json"), serde_json::to_string_pretty(self)?.as_bytes())
    }

    /// The automatic (startup) check is due.
    pub fn check_due(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.last_check_ms) >= CHECK_INTERVAL_MS || self.last_check_ms > now_ms
    }

    /// Consume only the exact verification record observed before probing projects.
    pub fn acknowledge_startup(&mut self, observed: &PendingStartup) -> bool {
        if self.pending_startup.as_ref() != Some(observed) {
            return false;
        }
        self.pending_startup = None;
        true
    }
}

/// Delete moved-aside originals recorded in `state.pending_cleanup` (only `*.old-<digits>`
/// paths; files still in use — Windows, the old process just exiting — stay for next time).
/// Returns how many were removed.
pub fn cleanup_previous(state: &mut UpdateState) -> usize {
    if state.pending_startup.is_some() {
        return 0;
    }
    let mut removed = 0;
    state.pending_cleanup.retain(|p| {
        let ours = p.file_name().and_then(|n| n.to_str()).and_then(|n| n.rsplit_once(".old-")).is_some_and(|(_, s)| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()));
        if !ours {
            return false;
        }
        let r = match std::fs::symlink_metadata(p) {
            Err(_) => return false, // already gone
            Ok(m) if m.is_dir() => std::fs::remove_dir_all(p),
            Ok(_) => std::fs::remove_file(p),
        };
        if r.is_ok() {
            removed += 1;
        }
        r.is_err()
    });
    removed
}

/// Remove downloads/staging of other releases (keeps `keep_tag` if given).
pub fn prune_downloads(updates_dir: &Path, keep_tag: Option<&str>) {
    let keep = keep_tag.map(tag_dir);
    if let Ok(rd) = std::fs::read_dir(updates_dir) {
        for e in rd.flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) && keep.as_deref() != e.file_name().to_str() {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
}

/// Staging dir for a release's extracted payload.
pub fn staging_dir(updates_dir: &Path, tag: &str) -> PathBuf {
    updates_dir.join(tag_dir(tag)).join("staging")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap_or_else(|| panic!("parse {s}"))
    }

    #[test]
    fn version_parse_and_order() {
        assert_eq!(v("v1.2.3"), Version { major: 1, minor: 2, patch: 3, pre: vec![] });
        assert_eq!(v("0.2"), v("0.2.0"));
        assert_eq!(v("1.0.0+build.5"), v("1.0.0"));
        assert!(v("0.2.0") > v("0.1.9"));
        assert!(v("0.10.0") > v("0.9.9"));
        assert!(v("1.0.0") > v("1.0.0-rc.1"));
        assert!(v("1.0.0-rc.2") > v("1.0.0-rc.1"));
        assert!(v("1.0.0-rc.10") > v("1.0.0-rc.9"));
        assert!(v("1.0.0-beta") > v("1.0.0-alpha.1"));
        assert!(v("1.0.0-alpha.1") > v("1.0.0-alpha"));
        assert!(v("1.0.0-alpha.beta") > v("1.0.0-alpha.1"), "alphanumeric ids sort after numeric");
        assert_eq!(v("1.2.3-rc.1").to_string(), "1.2.3-rc.1");
        for bad in ["", "v", "1.2.3.4", "1..2", "a.b.c", "1.2.x", "1.2.3-", "1.2.3-rc..1", "-1.0.0", "1.2.3-rc_1"] {
            assert!(Version::parse(bad).is_none(), "{bad:?} must not parse");
        }
        // the running build's version is always parseable
        assert!(Version::parse(env!("CARGO_PKG_VERSION")).is_some());
    }

    #[test]
    fn repo_and_url_validation() {
        validate_repo("SirQuackyy/MAGS").unwrap();
        validate_repo("a-b_c.d/e.f-g").unwrap();
        for bad in ["", "MAGS", "a/b/c", "../x", "a/..", "a b/c", "a/c?x=1", "/c"] {
            assert!(validate_repo(bad).is_err(), "{bad:?}");
        }
        let ok = "https://github.com/SirQuackyy/MAGS/releases/download/v0.2.0/gamedev-studio-windows-x64.zip";
        validate_asset_url("SirQuackyy/MAGS", ok).unwrap();
        validate_asset_url("sirquackyy/mags", ok).unwrap();
        for bad in [
            "http://github.com/SirQuackyy/MAGS/releases/download/v0.2.0/a.zip",
            "https://github.com/Other/MAGS/releases/download/v0.2.0/a.zip",
            "https://github.com/SirQuackyy/MAGS/releases/download/",
            "https://github.com/SirQuackyy/MAGS/releases/download/../../x",
            "https://github.com/SirQuackyy/MAGSX/releases/download/v1/a.zip",
            "https://evil.example/SirQuackyy/MAGS/releases/download/v1/a.zip",
            "https://github.com/SirQuackyy/MAGS/releases/download/v1/a.zip?x=https://evil",
        ] {
            assert!(validate_asset_url("SirQuackyy/MAGS", bad).is_err(), "{bad}");
        }
        assert_eq!(url_host("https://release-assets.githubusercontent.com/github-production-release-asset/1?x=y").as_deref(), Some("release-assets.githubusercontent.com"));
        assert_eq!(url_host("https://user@GitHub.com:443/a").as_deref(), Some("github.com"));
        assert_eq!(url_host("http://github.com/a"), None);
    }

    fn asset(name: &str) -> ReleaseAsset {
        ReleaseAsset { name: name.into(), browser_download_url: format!("https://github.com/SirQuackyy/MAGS/releases/download/v0.2.0/{name}"), size: 10 }
    }

    fn release(tag: &str, names: &[&str]) -> Release {
        Release {
            tag_name: tag.into(),
            name: None,
            draft: false,
            prerelease: false,
            html_url: format!("https://github.com/SirQuackyy/MAGS/releases/tag/{tag}"),
            body: Some("notes".into()),
            published_at: None,
            assets: names.iter().map(|n| asset(n)).collect(),
        }
    }

    const ALL: &[&str] = &["gamedev-studio-windows-x64.zip", "gamedev-studio-macos-arm64.zip", "gamedev-studio-linux-x64.tar.gz", "SHA256SUMS"];

    #[test]
    fn asset_selection_per_platform() {
        let r = release("v0.2.0", ALL);
        for t in [UpdateTarget::WindowsX64, UpdateTarget::MacosArm64, UpdateTarget::LinuxX64] {
            assert_eq!(select_asset(&r, t).unwrap().name, t.asset_name());
            match evaluate("SirQuackyy/MAGS", &r, &v("0.1.0"), t) {
                CheckOutcome::Available(u) => {
                    assert_eq!(u.asset.name, t.asset_name());
                    assert_eq!(u.checksums.name, "SHA256SUMS");
                    assert_eq!(u.version, "0.2.0");
                    assert_eq!(u.tag, "v0.2.0");
                }
                o => panic!("{t:?}: {o:?}"),
            }
        }
        if cfg!(any(all(windows, target_arch = "x86_64"), all(target_os = "macos", target_arch = "aarch64"), all(target_os = "linux", target_arch = "x86_64"))) {
            assert!(UpdateTarget::current().is_some());
        }
    }

    #[test]
    fn stable_040_upgrades_previous_and_beta_once_on_every_platform() {
        let repo = "SirQuackyy/MAGS";
        let mut stable = release("v0.4.0", ALL);
        for asset in &mut stable.assets {
            asset.browser_download_url = asset.browser_download_url.replace("/v0.2.0/", "/v0.4.0/");
        }
        for t in [UpdateTarget::WindowsX64, UpdateTarget::MacosArm64, UpdateTarget::LinuxX64] {
            for from in ["0.2.0", "0.3.0-beta.1", "0.3.0"] {
                let CheckOutcome::Available(update) = evaluate(repo, &stable, &v(from), t) else {
                    panic!("missing update from {from} on {t:?}");
                };
                assert_eq!(update.tag, "v0.4.0");
                assert_eq!(update.asset.name, t.asset_name());
                assert!(update.checksums.browser_download_url.ends_with("/v0.4.0/SHA256SUMS"));
            }
            assert!(matches!(evaluate(repo, &stable, &v("0.4.0"), t), CheckOutcome::UpToDate { .. }));
        }
    }

    #[test]
    fn stable_030_upgrades_previous_and_beta_once_on_every_platform() {
        let repo = "SirQuackyy/MAGS";
        let mut stable = release("v0.3.0", ALL);
        for asset in &mut stable.assets {
            asset.browser_download_url = asset.browser_download_url.replace("/v0.2.0/", "/v0.3.0/");
        }
        for t in [UpdateTarget::WindowsX64, UpdateTarget::MacosArm64, UpdateTarget::LinuxX64] {
            for from in ["0.2.0", "0.3.0-beta.1"] {
                let CheckOutcome::Available(update) = evaluate(repo, &stable, &v(from), t) else {
                    panic!("missing update from {from} on {t:?}");
                };
                assert_eq!(update.tag, "v0.3.0");
                assert_eq!(update.asset.name, t.asset_name());
                assert!(update.checksums.browser_download_url.ends_with("/v0.3.0/SHA256SUMS"));
            }
            assert!(matches!(evaluate(repo, &stable, &v("0.3.0"), t), CheckOutcome::UpToDate { .. }));
        }
    }

    #[test]
    fn evaluate_edge_cases() {
        let repo = "SirQuackyy/MAGS";
        let cur = v("0.2.0");
        assert_eq!(evaluate(repo, &release("v0.2.0", ALL), &cur, UpdateTarget::LinuxX64), CheckOutcome::UpToDate { latest: "v0.2.0".into() });
        assert!(matches!(evaluate(repo, &release("v0.1.5", ALL), &cur, UpdateTarget::LinuxX64), CheckOutcome::UpToDate { .. }));
        let mut pre = release("v0.3.0-rc.1", ALL);
        assert!(matches!(evaluate(repo, &pre, &cur, UpdateTarget::LinuxX64), CheckOutcome::UpToDate { .. }), "prerelease tag");
        pre.tag_name = "v0.3.0".into();
        pre.prerelease = true;
        assert!(matches!(evaluate(repo, &pre, &cur, UpdateTarget::LinuxX64), CheckOutcome::UpToDate { .. }), "prerelease flag");
        let no_sums = release("v0.3.0", &ALL[..3]);
        assert!(matches!(evaluate(repo, &no_sums, &cur, UpdateTarget::LinuxX64), CheckOutcome::NotInstallable { reason, .. } if reason.contains("SHA256SUMS")));
        let no_linux = release("v0.3.0", &["gamedev-studio-windows-x64.zip", "SHA256SUMS"]);
        assert!(matches!(evaluate(repo, &no_linux, &cur, UpdateTarget::LinuxX64), CheckOutcome::NotInstallable { reason, .. } if reason.contains("linux")));
        let mut foreign = release("v0.3.0", ALL);
        foreign.assets[2].browser_download_url = "https://example.com/gamedev-studio-linux-x64.tar.gz".into();
        assert!(matches!(evaluate(repo, &foreign, &cur, UpdateTarget::LinuxX64), CheckOutcome::NotInstallable { .. }));
        assert!(matches!(evaluate(repo, &release("nightly", ALL), &cur, UpdateTarget::LinuxX64), CheckOutcome::NotInstallable { .. }));
    }

    #[test]
    fn parses_github_release_json() {
        let json = r#"{"url":"x","html_url":"https://github.com/SirQuackyy/MAGS/releases/tag/v0.2.0","id":1,"tag_name":"v0.2.0",
            "name":"v0.2.0","draft":false,"prerelease":false,"published_at":"2026-12-11T00:00:00Z","body":"Changes",
            "author":{"login":"x"},"assets":[{"id":7,"name":"SHA256SUMS","size":300,"content_type":"text/plain",
            "browser_download_url":"https://github.com/SirQuackyy/MAGS/releases/download/v0.2.0/SHA256SUMS"}]}"#;
        let r = parse_release(json).unwrap();
        assert_eq!(r.tag_name, "v0.2.0");
        assert_eq!(r.assets[0].size, 300);
        assert!(parse_release("{\"message\":\"Not Found\"}").is_err());
    }

    #[test]
    fn api_status_handling() {
        let f = |status, headers: &str| Fetched { status, effective_url: "https://api.github.com/repos/a/b/releases/latest".into(), headers: headers.into() };
        assert_eq!(interpret_api_response(&f(200, ""), "{}").unwrap(), None);
        assert_eq!(interpret_api_response(&f(404, ""), "").unwrap(), Some(CheckOutcome::NoRelease));
        let limited = "HTTP/2 403\r\nx-ratelimit-limit: 60\r\nx-ratelimit-remaining: 0\r\nx-ratelimit-reset: 1765400000\r\n";
        assert_eq!(interpret_api_response(&f(403, limited), "").unwrap(), Some(CheckOutcome::RateLimited { reset_epoch_secs: Some(1765400000) }));
        assert!(matches!(interpret_api_response(&f(403, ""), "{\"message\":\"API rate limit exceeded for 1.2.3.4\"}").unwrap(), Some(CheckOutcome::RateLimited { reset_epoch_secs: None })));
        assert!(matches!(interpret_api_response(&f(429, "retry-after: 60\r\n"), "").unwrap(), Some(CheckOutcome::RateLimited { reset_epoch_secs: Some(_) })));
        assert!(interpret_api_response(&f(403, "x-ratelimit-remaining: 12\r\n"), "forbidden").is_err());
        assert!(interpret_api_response(&f(500, ""), "").is_err());
        // redirect chains: the last hop's value wins
        assert_eq!(header("x-a: 1\r\n\r\nHTTP/2 200\r\nX-A: 2\r\n", "x-a").as_deref(), Some("2"));
    }

    #[test]
    fn sha256sums_parsing_and_verification() {
        let tmp = tempfile::tempdir().unwrap();
        let part = tmp.path().join("a.zip.part");
        std::fs::write(&part, b"hello").unwrap();
        let good = crate::sha256_file(&part).unwrap();
        let sums = format!("# release v0.2.0\n{good}  gamedev-studio-windows-x64.zip\n{}  *gamedev-studio-macos-arm64.zip\n\nnot-a-hash  x\n{}  ./gamedev-studio-linux-x64.tar.gz\n", "A".repeat(64), "b".repeat(64));
        let m = parse_sha256sums(&sums);
        assert_eq!(m.len(), 3);
        assert_eq!(m["gamedev-studio-macos-arm64.zip"], "a".repeat(64));
        assert_eq!(m["gamedev-studio-linux-x64.tar.gz"], "b".repeat(64));
        assert!(expected_sha256(&sums, "missing.zip").is_err());
        let expected = expected_sha256(&sums, "gamedev-studio-windows-x64.zip").unwrap();
        // wrong size → rejected and the partial download removed
        let dest = tmp.path().join("a.zip");
        assert!(verify_download(&part, 6, &expected, &dest).is_err());
        assert!(!part.exists() && !dest.exists());
        // wrong hash → rejected
        std::fs::write(&part, b"hellO").unwrap();
        assert!(verify_download(&part, 5, &expected, &dest).is_err());
        assert!(!dest.exists());
        // match → moved into place
        std::fs::write(&part, b"hello").unwrap();
        verify_download(&part, 5, &expected, &dest).unwrap();
        assert!(dest.is_file() && !part.exists());
    }

    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        use std::io::Write;
        let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, data) in entries {
            let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
            z.start_file(*name, opts).unwrap();
            z.write_all(data).unwrap();
        }
        z.finish().unwrap();
    }

    #[test]
    fn zip_staging_is_safe() {
        let tmp = tempfile::tempdir().unwrap();
        let good = tmp.path().join("good.zip");
        write_zip(&good, &[("gamedev-studio.exe", b"new-exe"), ("gamedev-studio-mcp.exe", b"new-mcp"), ("README.md", b"r")]);
        let staging = tmp.path().join("staging");
        std::fs::create_dir_all(staging.join("leftover")).unwrap();
        let root = stage_update(&good, UpdateTarget::WindowsX64, &staging).unwrap();
        assert_eq!(root, staging);
        assert!(!staging.join("leftover").exists(), "staging is cleared first");
        assert_eq!(std::fs::read(root.join("gamedev-studio.exe")).unwrap(), b"new-exe");
        let evil = tmp.path().join("evil.zip");
        write_zip(&evil, &[("../escape.txt", b"x")]);
        assert!(extract_zip_to(&evil, &tmp.path().join("s2")).is_err());
        assert!(!tmp.path().join("escape.txt").exists());
        let wrong = tmp.path().join("wrong.zip");
        write_zip(&wrong, &[("other.exe", b"x")]);
        assert!(stage_update(&wrong, UpdateTarget::WindowsX64, &tmp.path().join("s3")).is_err(), "payload must contain the main exe");
    }

    #[cfg(unix)]
    #[test]
    fn tarball_staging_finds_the_top_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src").join("gamedev-studio-linux-x64");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("gamedev-studio"), b"bin").unwrap();
        std::fs::write(src.join("gamedev-studio-mcp"), b"mcp").unwrap();
        std::fs::write(src.join("gamedev-studio.desktop"), b"[Desktop Entry]").unwrap();
        let tgz = tmp.path().join("gamedev-studio-linux-x64.tar.gz");
        let ok = std::process::Command::new("tar").arg("-czf").arg(&tgz).arg("-C").arg(tmp.path().join("src")).arg("gamedev-studio-linux-x64").status().unwrap();
        assert!(ok.success());
        let staging = tmp.path().join("staging");
        let root = stage_update(&tgz, UpdateTarget::LinuxX64, &staging).unwrap();
        assert_eq!(root, staging.join("gamedev-studio-linux-x64"));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(root.join("gamedev-studio")).unwrap().permissions().mode() & 0o111, 0o111);
        // a tarball with a symlink is refused
        std::os::unix::fs::symlink("/etc/passwd", src.join("link")).unwrap();
        let ok = std::process::Command::new("tar").arg("-czf").arg(&tgz).arg("-C").arg(tmp.path().join("src")).arg("gamedev-studio-linux-x64").status().unwrap();
        assert!(ok.success());
        assert!(stage_update(&tgz, UpdateTarget::LinuxX64, &staging).is_err());
    }

    #[test]
    fn dev_builds_are_never_updated() {
        assert!(is_dev_build(Path::new("/home/me/MAGS/target/release")));
        assert!(is_dev_build(Path::new(r"C:\src\MAGS\target\debug")));
        let tmp = tempfile::tempdir().unwrap();
        let custom = tmp.path().join("release");
        std::fs::create_dir_all(custom.join(".fingerprint")).unwrap();
        assert!(is_dev_build(&custom));
        assert!(install_layout(&custom.join("gamedev-studio"), UpdateTarget::LinuxX64).is_err());
        let app = tmp.path().join("app");
        std::fs::create_dir_all(&app).unwrap();
        assert!(!is_dev_build(&app));
        assert_eq!(install_layout(&app.join("gamedev-studio"), UpdateTarget::LinuxX64).unwrap(), InstallLayout::Dir(app.clone()));
        let mac = tmp.path().join("Applications").join(MAC_APP_NAME).join("Contents").join("MacOS").join("gamedev-studio");
        assert_eq!(install_layout(&mac, UpdateTarget::MacosArm64).unwrap(), InstallLayout::MacBundle(tmp.path().join("Applications").join(MAC_APP_NAME)));
        assert!(install_layout(&app.join("gamedev-studio"), UpdateTarget::MacosArm64).is_err(), "macOS needs a bundle");
    }

    #[test]
    fn apply_swaps_files_and_cleanup_removes_originals() {
        let tmp = tempfile::tempdir().unwrap();
        let install = tmp.path().join("app");
        let payload = tmp.path().join("payload");
        std::fs::create_dir_all(&install).unwrap();
        std::fs::create_dir_all(payload.join("docs")).unwrap();
        std::fs::write(install.join("gamedev-studio"), b"old-exe").unwrap();
        std::fs::write(install.join("gamedev-studio-mcp"), b"old-mcp").unwrap();
        std::fs::write(install.join("user-notes.txt"), b"keep me").unwrap();
        std::fs::write(payload.join("gamedev-studio"), b"new-exe").unwrap();
        std::fs::write(payload.join("gamedev-studio-mcp"), b"new-mcp").unwrap();
        std::fs::write(payload.join("docs").join("SETUP.md"), b"setup").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(payload.join("gamedev-studio"), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let layout = install_layout(&install.join("gamedev-studio"), UpdateTarget::LinuxX64).unwrap();
        let applied = apply_update(&payload, &layout, UpdateTarget::LinuxX64, "1765400000000").unwrap();
        assert_eq!(applied.relaunch, install.join("gamedev-studio"));
        assert_eq!(std::fs::read(install.join("gamedev-studio")).unwrap(), b"new-exe");
        assert_eq!(std::fs::read(install.join("gamedev-studio-mcp")).unwrap(), b"new-mcp");
        assert_eq!(std::fs::read(install.join("docs").join("SETUP.md")).unwrap(), b"setup");
        assert_eq!(std::fs::read(install.join("user-notes.txt")).unwrap(), b"keep me");
        assert_eq!(std::fs::read(install.join("gamedev-studio.old-1765400000000")).unwrap(), b"old-exe");
        assert_eq!(applied.moved_aside.len(), 2, "only replaced files are moved aside");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(install.join("gamedev-studio")).unwrap().permissions().mode() & 0o111, 0o111);
        }
        // no temp files left behind
        assert!(std::fs::read_dir(&install).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().contains(".new-")));

        let updates = tmp.path().join("updates");
        let mut st = UpdateState { pending_cleanup: applied.moved_aside.clone(), ..Default::default() };
        st.pending_cleanup.push(install.join("user-notes.txt")); // not ours: never deleted
        st.save(&updates).unwrap();
        let mut st = UpdateState::load(&updates);
        assert_eq!(cleanup_previous(&mut st), 2);
        assert!(st.pending_cleanup.is_empty());
        assert!(install.join("user-notes.txt").exists());
        assert!(!install.join("gamedev-studio.old-1765400000000").exists());
        assert_eq!(cleanup_previous(&mut st), 0);
    }

    #[test]
    fn apply_rolls_back_on_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let install = tmp.path().join("app");
        let payload = tmp.path().join("payload");
        std::fs::create_dir_all(install.join("zz-conflict")).unwrap(); // a dir where the payload has a file
        std::fs::create_dir_all(&payload).unwrap();
        std::fs::write(install.join("gamedev-studio"), b"old-exe").unwrap();
        std::fs::write(payload.join("gamedev-studio"), b"new-exe").unwrap();
        std::fs::write(payload.join("zz-conflict"), b"file").unwrap();
        let err = apply_files(&payload, &install, "1").unwrap_err();
        assert!(format!("{err:#}").contains("rolled back"));
        assert_eq!(std::fs::read(install.join("gamedev-studio")).unwrap(), b"old-exe");
        let names: Vec<String> = std::fs::read_dir(&install).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names.len(), 2, "{names:?}");
    }

    #[test]
    fn portable_rollback_quarantines_new_files_and_restores_previous_files() {
        let tmp = tempfile::tempdir().unwrap();
        let install = tmp.path().join("app");
        let payload = tmp.path().join("payload");
        std::fs::create_dir_all(install.join("AccountSync")).unwrap();
        std::fs::create_dir_all(payload.join("AccountSync")).unwrap();
        let target = UpdateTarget::LinuxX64;
        let exe = install.join(target.main_entry());
        let adapter = install.join("AccountSync").join("entry.mjs");
        let additional = install.join("AccountSync").join("new-module.mjs");
        std::fs::write(&exe, b"old-exe").unwrap();
        std::fs::write(&adapter, b"old-adapter").unwrap();
        std::fs::write(install.join("user-notes.txt"), b"keep me").unwrap();
        std::fs::write(payload.join(target.main_entry()), b"new-exe").unwrap();
        std::fs::write(payload.join("AccountSync").join("entry.mjs"), b"new-adapter").unwrap();
        std::fs::write(payload.join("AccountSync").join("new-module.mjs"), b"new-module").unwrap();
        let layout = InstallLayout::Dir(install.clone());
        let applied = apply_update(&payload, &layout, target, "3").unwrap();
        assert_eq!(applied.added, [additional.clone()]);

        let quarantine = aside_path(&additional, "rejected-3");
        std::fs::write(&quarantine, b"existing evidence").unwrap();
        assert!(restore_update(&applied, &layout, "3").is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), b"new-exe");
        assert_eq!(std::fs::read(&adapter).unwrap(), b"new-adapter");
        assert_eq!(std::fs::read(&quarantine).unwrap(), b"existing evidence");
        std::fs::remove_file(&quarantine).unwrap();

        restore_update(&applied, &layout, "3").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"old-exe");
        assert_eq!(std::fs::read(&adapter).unwrap(), b"old-adapter");
        assert_eq!(std::fs::read(install.join("user-notes.txt")).unwrap(), b"keep me");
        assert_eq!(std::fs::read(&quarantine).unwrap(), b"new-module");
        assert!(!additional.exists());
    }

    #[test]
    fn cleanup_requires_acknowledging_the_exact_pending_startup_after_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let previous = tmp.path().join("MAGS.app.old-4");
        std::fs::create_dir(&previous).unwrap();
        std::fs::write(previous.join("checkpoint"), b"previous package").unwrap();
        let pending = PendingStartup {
            generation: "1".into(),
            executable_sha256: "8".repeat(64),
            projects: BTreeMap::from([(tmp.path().join("Project"), true)]),
        };
        let state = UpdateState {
            pending_cleanup: vec![previous.clone()],
            pending_startup: Some(pending.clone()),
            ..Default::default()
        };
        state.save(tmp.path()).unwrap();
        let mut reopened = UpdateState::load(tmp.path());
        assert_eq!(reopened, state);
        assert_eq!(cleanup_previous(&mut reopened), 0);
        assert!(previous.exists());

        let mut stale = pending.clone();
        stale.projects.clear();
        assert!(!reopened.acknowledge_startup(&stale));
        assert_eq!(cleanup_previous(&mut reopened), 0);
        assert!(reopened.acknowledge_startup(&pending));
        assert_eq!(cleanup_previous(&mut reopened), 1);
        assert!(!previous.exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn apply_bundle_swaps_the_app() {
        let tmp = tempfile::tempdir().unwrap();
        let apps = tmp.path().join("Applications");
        let app = apps.join(MAC_APP_NAME);
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::write(app.join("Contents/MacOS/gamedev-studio"), b"old").unwrap();
        let payload = tmp.path().join("staging");
        std::fs::create_dir_all(payload.join(MAC_APP_NAME).join("Contents/MacOS")).unwrap();
        std::fs::write(payload.join(MAC_APP_NAME).join("Contents/MacOS/gamedev-studio"), b"new").unwrap();
        let applied = apply_update(&payload, &InstallLayout::MacBundle(app.clone()), UpdateTarget::MacosArm64, "42").unwrap();
        assert_eq!(applied.relaunch, app);
        assert_eq!(std::fs::read(app.join("Contents/MacOS/gamedev-studio")).unwrap(), b"new");
        let aside = apps.join(format!("{MAC_APP_NAME}.old-42"));
        assert_eq!(applied.moved_aside, vec![aside.clone()]);
        let mut st = UpdateState { pending_cleanup: applied.moved_aside, ..Default::default() };
        assert_eq!(cleanup_previous(&mut st), 1);
        assert!(!aside.exists() && app.exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn application_path_remains_readable_during_concurrent_swaps() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join(MAC_APP_NAME);
        let payload = tmp.path().join("payload");
        let executable = Path::new("Contents/MacOS/gamedev-studio");
        std::fs::create_dir_all(app.join(executable).parent().unwrap()).unwrap();
        std::fs::write(app.join(executable), b"original").unwrap();
        let (started, reading) = std::sync::mpsc::sync_channel(0);
        let (stop, stopping) = std::sync::mpsc::channel();
        let watched = app.join(executable);
        let observer = std::thread::spawn(move || {
            let mut reads = 0;
            loop {
                let bytes = std::fs::read(&watched).unwrap();
                assert!(bytes == b"original" || bytes == b"candidate");
                if reads == 0 {
                    started.send(()).unwrap();
                }
                reads += 1;
                if !matches!(stopping.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)) {
                    return reads;
                }
            }
        });
        reading.recv().unwrap();
        let layout = InstallLayout::MacBundle(app.clone());
        for generation in 0..24 {
            let stamp = generation.to_string();
            let staged = payload.join(MAC_APP_NAME).join(executable);
            std::fs::create_dir_all(staged.parent().unwrap()).unwrap();
            std::fs::write(staged, b"candidate").unwrap();
            let applied = apply_update(&payload, &layout, UpdateTarget::MacosArm64, &stamp).unwrap();
            assert_eq!(std::fs::read(app.join(executable)).unwrap(), b"candidate");
            restore_update(&applied, &layout, &stamp).unwrap();
            assert_eq!(std::fs::read(app.join(executable)).unwrap(), b"original");
        }
        stop.send(()).unwrap();
        assert!(observer.join().unwrap() > 1);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn legacy_bundle_name_survives_update_and_rollback() {
        let tmp = tempfile::tempdir().unwrap();
        let apps = tmp.path().join("Applications");
        let old = apps.join(LEGACY_MAC_APP_NAME);
        std::fs::create_dir_all(old.join("Contents/MacOS")).unwrap();
        std::fs::write(old.join("Contents/MacOS/gamedev-studio"), b"old").unwrap();
        let payload = tmp.path().join("staging");
        std::fs::create_dir_all(payload.join(MAC_APP_NAME).join("Contents/MacOS")).unwrap();
        std::fs::write(payload.join(MAC_APP_NAME).join("Contents/MacOS/gamedev-studio"), b"new").unwrap();
        let applied = apply_update(&payload, &InstallLayout::MacBundle(old.clone()), UpdateTarget::MacosArm64, "7").unwrap();
        assert_eq!(applied.relaunch, old);
        assert_eq!(std::fs::read(old.join("Contents/MacOS/gamedev-studio")).unwrap(), b"new");
        assert_eq!(applied.moved_aside, vec![apps.join(format!("{LEGACY_MAC_APP_NAME}.old-7"))]);
        restore_update(&applied,&InstallLayout::MacBundle(old.clone()),"7").unwrap();
        assert_eq!(std::fs::read(old.join("Contents/MacOS/gamedev-studio")).unwrap(),b"old");
        let rejected = aside_path(&old, "rejected-7");
        assert_eq!(std::fs::read(rejected.join("Contents/MacOS/gamedev-studio")).unwrap(), b"new");
    }

    #[test]
    fn relaunch_commands() {
        assert_eq!(utf16le_base64("a"), "YQA=");
        assert_eq!(utf16le_base64("ab"), "YQBiAA==");
        assert_eq!(utf16le_base64("abc"), "YQBiAGMA");
        let win = Applied { relaunch: PathBuf::from(r"C:\Users\O'Neil\AppData\Local\gamedev-studio\app\gamedev-studio.exe"), moved_aside: vec![], added: vec![] };
        let (prog, args) = relaunch_command(&win, 4242, true);
        assert!(prog.ends_with("powershell.exe"));
        assert_eq!(args[args.len() - 2], "-EncodedCommand");
        let quoted = |p: &Path| p.display().to_string().replace('\'', "''");
        let expected = format!(
            "Wait-Process -Id 4242 -Timeout 120 -ErrorAction SilentlyContinue; if (Get-Process -Id 4242 -ErrorAction SilentlyContinue) {{ exit 1 }}; Start-Process -FilePath '{}' -WorkingDirectory '{}'",
            quoted(&win.relaunch),
            quoted(win.relaunch.parent().unwrap_or(Path::new(".")))
        );
        assert!(expected.contains("O''Neil"));
        assert_eq!(args.last().unwrap(), &utf16le_base64(&expected));
        let mac = Applied { relaunch: PathBuf::from("/Applications").join(MAC_APP_NAME), moved_aside: vec![], added: vec![] };
        let (prog, args) = relaunch_command(&mac, 7, false);
        assert_eq!(prog, "/bin/sh");
        let app = mac.relaunch.display().to_string(); // backslash separator when this test runs on a Windows host
        assert_eq!(&args[3..], ["7", "/usr/bin/open", "-n", app.as_str()]);
    }

    #[cfg(unix)]
    #[test]
    fn relaunch_waits_for_the_old_process() {
        let tmp = tempfile::tempdir().unwrap();
        let marker = tmp.path().join("started");
        let exe = tmp.path().join("new build");
        std::fs::write(&exe, format!("#!/bin/sh\necho ok > '{}'\n", marker.display())).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut old = std::process::Command::new("sleep").arg("0.4").spawn().unwrap();
        let applied = Applied { relaunch: exe, moved_aside: vec![], added: vec![] };
        let (prog, args) = relaunch_command(&applied, old.id(), false);
        let t0 = std::time::Instant::now();
        let waiter = std::thread::spawn(move || std::process::Command::new(prog).args(args).status().unwrap());
        std::thread::sleep(std::time::Duration::from_millis(150));
        assert!(!marker.exists(), "must not start while the old process runs");
        old.wait().unwrap();
        assert!(waiter.join().unwrap().success());
        assert!(t0.elapsed() >= std::time::Duration::from_millis(350));
        assert_eq!(std::fs::read_to_string(&marker).unwrap().trim(), "ok");
    }

    #[cfg(unix)]
    #[test]
    fn relaunch_times_out_without_starting_a_second_owner() {
        let tmp = tempfile::tempdir().unwrap();
        let marker = tmp.path().join("started");
        let exe = tmp.path().join("new build");
        std::fs::write(&exe, format!("#!/bin/sh\necho ok > '{}'\n", marker.display())).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut old = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        let applied = Applied { relaunch: exe, moved_aside: vec![], added: vec![] };
        let (prog, args) = relaunch_command_with_wait(&applied, old.id(), false, 0);
        let status = std::process::Command::new(prog).args(args).status().unwrap();
        let old_still_running = old.try_wait().unwrap().is_none();
        if old_still_running {
            old.kill().unwrap();
            old.wait().unwrap();
        }
        assert!(old_still_running);
        assert_eq!(status.code(), Some(1));
        assert!(!marker.exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn staged_window_requires_a_proof_clean_exit_and_a_bounded_wait() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let binary = tmp.path().join("staged executable");
        let fixture = |script: &str| {
            std::fs::write(&binary, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        fixture(&format!("[ \"$1\" = '{WINDOW_PROBE_ARG}' ] || exit 2\nprintf '%s\\n' '{WINDOW_PROBE_READY}'"));
        assert!(probe_update_window(&binary).await.is_ok());
        for invalid in [
            "printf 'opened a window\n'",
            "printf 'MAGS_UPDATE_WINDOW_READY_V1\n'; exit 1",
        ] {
            fixture(invalid);
            assert!(probe_update_window(&binary).await.is_err());
        }
        fixture("exec /bin/sleep 30");
        let result = probe_update_window_with_timeout(&binary, std::time::Duration::from_millis(40)).await;
        assert!(result.unwrap_err().to_string().contains("timed out"));
    }

    #[test]
    fn check_interval() {
        let st = UpdateState { last_check_ms: 1_000, ..Default::default() };
        assert!(!st.check_due(1_000 + CHECK_INTERVAL_MS - 1));
        assert!(st.check_due(1_000 + CHECK_INTERVAL_MS));
        assert!(UpdateState::default().check_due(now_ms()));
        assert!(st.check_due(10), "a clock moved backwards re-checks");
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(UpdateState::load(tmp.path()), UpdateState::default());
        assert_eq!(tag_dir("v0.2.0"), "v0.2.0");
        assert_eq!(tag_dir("../x"), "_x");
        assert_eq!(staging_dir(tmp.path(), "v1/2"), tmp.path().join("v1_2").join("staging"));
    }
}
