//! Minimal HTTPS client for the asset library: `ureq` (client only — nothing
//! listens), HTTPS-only, an explicit host allowlist that is re-checked on every
//! redirect hop (redirects are followed manually), and hard size caps.
//!
//! TLS uses the platform verifier on Windows and macOS. On Linux, rustls uses
//! Mozilla roots by default. A managed runner can supply a complete CA bundle
//! using MAGS_MEDIA_CA_BUNDLE. A project-relative bundle is never allowed.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

/// Hosts (and their subdomains) the library may contact.
pub const ALLOWED_HOSTS: &[&str] = &["polyhaven.com", "polyhaven.org", "ambientcg.com", "struffelproductions.com"];

pub const USER_AGENT: &str = concat!("gamedev-studio/", env!("CARGO_PKG_VERSION"), " (asset library)");

pub struct Http {
    agent: ureq::Agent,
    /// Per-download cap in bytes.
    pub max_bytes: u64,
}

#[cfg(not(any(windows, target_os = "macos")))]
fn media_roots(bundle: Option<&Path>) -> ureq::tls::RootCerts {
    use ureq::tls::{parse_pem, PemItem, RootCerts};
    let Some(path) = bundle else { return RootCerts::WebPki };
    // Never use the checkout as the base of a trust decision. Missing,
    // malformed or oversized files must not silently widen the trust store.
    let read = || -> Option<Vec<_>> {
        const LIMIT: u64 = 4 * 1024 * 1024;
        if !path.is_absolute() || !path.is_file() { return None; }
        let mut pem = Vec::new();
        std::fs::File::open(path).ok()?.take(LIMIT + 1).read_to_end(&mut pem).ok()?;
        if pem.len() as u64 > LIMIT { return None; }
        parse_pem(&pem).map(|item| match item {
            Ok(PemItem::Certificate(cert)) => Some(cert),
            _ => None,
        }).collect()
    };
    RootCerts::from(read().unwrap_or_default())
}

pub(crate) fn tls() -> ureq::tls::TlsConfig {
    #[cfg(any(windows, target_os = "macos"))]
    {
        ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::NativeTls)
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        // ring keeps the build free of cmake/NASM (aws-lc-rs); PQ key exchange is not needed for asset downloads.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let bundle = std::env::var_os("MAGS_MEDIA_CA_BUNDLE");
        let roots = media_roots(bundle.as_deref().map(Path::new));
        ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::Rustls).root_certs(roots).build()
    }
}

/// `https://host/...` with `host` on the allowlist (exact or subdomain).
pub fn check_url(url: &str) -> Result<()> {
    let uri: ureq::http::Uri = url.parse().with_context(|| format!("bad URL `{url}`"))?;
    if uri.scheme_str() != Some("https") {
        bail!("only https:// downloads are allowed (got `{url}`)");
    }
    let host = uri.host().unwrap_or_default().to_ascii_lowercase();
    if !ALLOWED_HOSTS.iter().any(|h| host == *h || host.ends_with(&format!(".{h}"))) {
        bail!("host `{host}` is not an allowed asset source");
    }
    Ok(())
}

fn resolve_location(current: &str, location: &str) -> Result<String> {
    if location.starts_with("https://") || location.starts_with("http://") {
        return Ok(location.to_owned());
    }
    let uri: ureq::http::Uri = current.parse()?;
    let base = format!("{}://{}", uri.scheme_str().unwrap_or("https"), uri.authority().map(|a| a.as_str()).unwrap_or(""));
    if let Some(rest) = location.strip_prefix('/') {
        Ok(format!("{base}/{rest}"))
    } else {
        let path = uri.path();
        let dir = path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        Ok(format!("{base}{dir}/{location}"))
    }
}

/// Percent-encode a query value.
pub fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

impl Http {
    pub fn new(max_bytes: u64) -> Self {
        Self::with_timeout(max_bytes, Duration::from_secs(900))
    }

    fn with_timeout(max_bytes: u64, timeout: Duration) -> Self {
        let config = ureq::Agent::config_builder()
            .https_only(true)
            .max_redirects(0)
            .user_agent(USER_AGENT)
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_global(Some(timeout))
            .tls_config(tls())
            .build();
        Self { agent: config.into(), max_bytes }
    }

    fn get(&self, url: &str) -> Result<(String, ureq::http::Response<ureq::Body>)> {
        let mut url = url.to_owned();
        for _ in 0..6 {
            check_url(&url)?;
            let resp = self.agent.get(&url).call().map_err(|e| anyhow!("GET {url}: {e}"))?;
            let status = resp.status().as_u16();
            if (300..400).contains(&status) {
                let loc = resp
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .with_context(|| format!("redirect without Location from {url}"))?;
                url = resolve_location(&url, loc)?;
                continue;
            }
            if !(200..300).contains(&status) {
                bail!("GET {url}: HTTP {status}");
            }
            return Ok((url, resp));
        }
        bail!("too many redirects for {url}")
    }

    /// GET and parse JSON (≤ 64 MB).
    pub fn get_json(&self, url: &str) -> Result<Value> {
        let (u, mut resp) = self.get(url)?;
        let bytes = resp.body_mut().with_config().limit(64 << 20).read_to_vec().map_err(|e| anyhow!("reading {u}: {e}"))?;
        serde_json::from_slice(&bytes).with_context(|| format!("{u} did not return JSON"))
    }

    /// Read a small provider thumbnail in memory using the existing HTTPS allowlist.
    pub fn thumbnail(url: &str, max_bytes: u64) -> Result<Vec<u8>> {
        let http = Self::with_timeout(max_bytes, Duration::from_secs(10));
        let (_, mut response) = http.get(url)?;
        Ok(response.body_mut().with_config().limit(http.max_bytes).read_to_vec()?)
    }

    /// Stream a download to `dest` (via `<dest>.part`), enforcing `max_bytes` and an optional expected size.
    pub fn download(&self, url: &str, dest: &Path, expected: Option<u64>) -> Result<u64> {
        if let Some(e) = expected {
            if e > self.max_bytes {
                bail!("{url} is {} MB, over the {} MB download cap (asset_library.max_download_mb)", e >> 20, self.max_bytes >> 20);
            }
        }
        let (u, resp) = self.get(url)?;
        if let Some(len) = resp.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok()) {
            if len > self.max_bytes {
                bail!("{u} is {} MB, over the {} MB download cap", len >> 20, self.max_bytes >> 20);
            }
        }
        if let Some(d) = dest.parent() {
            std::fs::create_dir_all(d)?;
        }
        let part = dest.with_extension(format!("{}.part", crate::library::ext_lower(dest)));
        let mut reader = resp.into_body().into_reader();
        let mut file = std::fs::File::create(&part).with_context(|| format!("create {}", part.display()))?;
        let mut buf = vec![0u8; 256 * 1024];
        let mut total = 0u64;
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) => {
                    drop(file);
                    let _ = std::fs::remove_file(&part);
                    bail!("download of {u} failed: {e}");
                }
            };
            total += n as u64;
            if total > self.max_bytes {
                drop(file);
                let _ = std::fs::remove_file(&part);
                bail!("{u} exceeded the {} MB download cap", self.max_bytes >> 20);
            }
            file.write_all(&buf[..n])?;
        }
        file.flush()?;
        drop(file);
        if let Some(e) = expected {
            if e != total {
                let _ = std::fs::remove_file(&part);
                bail!("{u}: got {total} bytes, expected {e}");
            }
        }
        std::fs::rename(&part, dest)?;
        Ok(total)
    }
}

/// Read a cached JSON file if it is younger than `ttl`.
pub fn read_cache(path: &Path, ttl: Duration) -> Option<Value> {
    let meta = std::fs::metadata(path).ok()?;
    let age = meta.modified().ok()?.elapsed().ok()?;
    if age > ttl {
        return None;
    }
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

pub fn write_cache(path: &Path, v: &Value) {
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, serde_json::to_vec(v).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(tmp, path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn managed_bundle_fails_closed() {
        use ureq::tls::RootCerts;
        assert!(matches!(media_roots(None), RootCerts::WebPki));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bundle.pem");
        for missing in [Path::new("project.pem"), path.as_path()] {
            assert!(matches!(media_roots(Some(missing)), RootCerts::Specific(v) if v.is_empty()));
        }
        std::fs::write(&path, b"not a PEM").unwrap();
        assert!(matches!(media_roots(Some(&path)), RootCerts::Specific(v) if v.is_empty()));
        std::fs::write(&path, b"-----BEGIN CERTIFICATE-----\nAQID\n-----END CERTIFICATE-----\n").unwrap();
        assert!(matches!(media_roots(Some(&path)), RootCerts::Specific(v) if v.len() == 1));
        std::fs::File::create(&path).unwrap().set_len(4 * 1024 * 1024 + 1).unwrap();
        assert!(matches!(media_roots(Some(&path)), RootCerts::Specific(v) if v.is_empty()));
    }

    #[test]
    fn url_policy() {
        assert!(check_url("https://api.polyhaven.com/assets?t=models").is_ok());
        assert!(check_url("https://dl.polyhaven.org/file/x.fbx").is_ok());
        assert!(check_url("https://acg-download.struffelproductions.com/file/a.zip").is_ok());
        assert!(check_url("http://api.polyhaven.com/assets").is_err(), "plain http");
        assert!(check_url("https://evil.example.com/x").is_err());
        assert!(check_url("https://polyhaven.com.evil.example/x").is_err());
        assert!(check_url("https://notpolyhaven.com/x").is_err());
        assert!(check_url("file:///etc/passwd").is_err());
    }

    #[test]
    fn redirects_and_encoding() {
        assert_eq!(resolve_location("https://ambientcg.com/get?file=a.zip", "https://acg-download.struffelproductions.com/f/a.zip").unwrap(), "https://acg-download.struffelproductions.com/f/a.zip");
        assert_eq!(resolve_location("https://ambientcg.com/x/get", "/y/z").unwrap(), "https://ambientcg.com/y/z");
        assert_eq!(resolve_location("https://ambientcg.com/x/get", "z").unwrap(), "https://ambientcg.com/x/z");
        assert_eq!(encode("wooden crate&x"), "wooden%20crate%26x");
    }
}
