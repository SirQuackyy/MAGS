//! Sketchfab Data API v3 (verified against api.sketchfab.com, Dec 2026):
//!
//! * `GET /v3/search?type=models&downloadable=true&q=…&count=…[&license=<slug>][&max_face_count=…][&animated=true][&cursor=…]`
//!   — public; `license` takes one slug per request (a second one is ignored), so several
//!   licences are filtered client-side.
//! * `GET /v3/models/{uid}` — public model details, including `license {slug, label, url}`.
//! * `GET /v3/models/{uid}/download` with `Authorization: Token <api token>` (or an OAuth
//!   `Bearer`) → `{gltf|glb|usdz|source: {url, size, expires}}`, short-lived signed URLs on
//!   `sketchfab-prod-media.s3.amazonaws.com` (Download API docs). Without credentials the
//!   endpoint answers 401 `{"detail":"Authentication credentials were not provided."}`, with a bad
//!   token `{"detail":"Invalid API token"}`.

use super::{ExtLicense, ExtModel, ExtPage, ExtQuery, ExtSource, MAX_ARCHIVE_BYTES};
use crate::genapi::{error_message, ApiClient, Auth};
use crate::library::http::encode;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

pub const API: &str = "https://api.sketchfab.com/v3";
pub const TOKEN_ENV: &str = "SKETCHFAB_API_TOKEN";
/// Signed archive URLs (Download API) and thumbnails.
pub const DOWNLOAD_HOSTS: &[&str] = &["sketchfab-prod-media.s3.amazonaws.com", "media.sketchfab.com"];

/// Licence ids of `/v3/licenses` (stable uids) → slug, for search results that only carry `{uid, label}`.
pub const LICENSE_UIDS: &[(&str, &str)] = &[
    ("322a749bcfa841b29dff1e8a1bb74b0b", "by"),
    ("b9ddc40b93e34cdca1fc152f39b9f375", "by-sa"),
    ("72360ff1740d419791934298b8b6d270", "by-nd"),
    ("bbfe3f7dbcdd4122b966b85b9786a989", "by-nc"),
    ("2628dbe5140a4e9592126c8df566c0b7", "by-nc-sa"),
    ("34b725081a6a4184957efaec2cb84ed3", "by-nc-nd"),
    ("7c23a1ba438d4306920229c12afcb5f9", "cc0"),
    ("72eb2b1960364637901eacce19283624", "free-st"),
    ("783b685da9bf457d81e829fa283f3567", "st"),
    ("5b54cf13b1a4422ca439696eb152070d", "ed"),
];

/// A Sketchfab model uid: 32 lowercase hex characters.
pub fn valid_uid(uid: &str) -> bool {
    uid.len() == 32 && uid.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn search_url(q: &ExtQuery) -> String {
    let mut url = format!("{API}/search?type=models&downloadable=true&count={}", q.limit());
    if !q.text.trim().is_empty() {
        url.push_str(&format!("&q={}", encode(q.text.trim())));
    }
    if let [one] = q.licenses.as_slice() {
        if let Some(slug) = one.sketchfab_slug() {
            url.push_str(&format!("&license={slug}"));
        }
    }
    if let Some(m) = q.max_triangles {
        url.push_str(&format!("&max_face_count={m}"));
    }
    if q.animated == Some(true) {
        url.push_str("&animated=true");
    }
    if let Some(c) = q.cursor.as_deref().filter(|c| !c.is_empty()) {
        url.push_str(&format!("&cursor={}", encode(c)));
    }
    url
}

fn license_of(v: &Value) -> (ExtLicense, String, String) {
    let label = v["label"].as_str().unwrap_or("").to_owned();
    let url = v["url"].as_str().unwrap_or("").replace("http://creativecommons.org", "https://creativecommons.org");
    let slug = v["slug"].as_str().map(str::to_owned).or_else(|| {
        let uid = v["uid"].as_str().map(str::to_owned).or_else(|| v["uri"].as_str().and_then(|u| u.rsplit('/').next()).map(str::to_owned))?;
        LICENSE_UIDS.iter().find(|(u, _)| *u == uid).map(|(_, s)| s.to_string())
    });
    let lic = match slug {
        Some(s) => ExtLicense::from_sketchfab_slug(&s),
        None => ExtLicense::parse(&label),
    };
    let url = if url.is_empty() { lic.default_url().to_owned() } else { url };
    (lic, label, url)
}

/// A search result or a `/v3/models/{uid}` document.
pub fn parse_model(r: &Value) -> Result<ExtModel> {
    let uid = r["uid"].as_str().context("model without uid")?.to_owned();
    if !valid_uid(&uid) {
        bail!("unexpected Sketchfab uid `{uid}`");
    }
    let (license, license_label, license_url) = license_of(&r["license"]);
    let thumb = r["thumbnails"]["images"].as_array().and_then(|imgs| {
        imgs.iter()
            .filter_map(|i| Some((i["width"].as_u64()?, i["url"].as_str()?)))
            .min_by_key(|(w, _)| (*w as i64 - 256).abs())
            .map(|(_, u)| u.to_owned())
    });
    let archives = r["archives"].as_object();
    let mut formats: Vec<String> = archives.map(|a| a.keys().filter(|k| *k == "glb" || *k == "gltf").cloned().collect()).unwrap_or_default();
    formats.sort();
    let download_bytes = archives.and_then(|a| a.get("glb").or_else(|| a.get("gltf"))).and_then(|x| x["size"].as_u64());
    let user = &r["user"];
    Ok(ExtModel {
        source: ExtSource::Sketchfab,
        id: uid.clone(),
        name: r["name"].as_str().unwrap_or("Untitled").to_owned(),
        author: user["displayName"].as_str().or_else(|| user["username"].as_str()).unwrap_or("").to_owned(),
        author_url: user["profileUrl"].as_str().map(str::to_owned),
        page_url: r["viewerUrl"].as_str().map(str::to_owned).unwrap_or_else(|| format!("https://sketchfab.com/3d-models/{uid}")),
        license,
        license_label,
        license_url,
        thumbnail: thumb,
        triangles: r["faceCount"].as_u64(),
        vertices: r["vertexCount"].as_u64(),
        formats,
        download_bytes,
        animated: r["animationCount"].as_u64().unwrap_or(0) > 0,
        downloadable: r["isDownloadable"].as_bool().unwrap_or(false),
        tags: r["tags"].as_array().map(|t| t.iter().filter_map(|x| x["name"].as_str().map(str::to_owned)).take(12).collect()).unwrap_or_default(),
        direct_download: None,
    })
}

pub fn parse_search(v: &Value, q: &ExtQuery) -> Result<ExtPage> {
    let results = v["results"].as_array().context("Sketchfab search: no results array")?;
    let models: Vec<ExtModel> = results.iter().filter_map(|r| parse_model(r).ok()).filter(|m| q.accepts(m)).collect();
    let next_cursor = v["cursors"]["next"].as_str().map(str::to_owned).or_else(|| {
        v["next"].as_str().and_then(|u| u.split(['?', '&']).find_map(|kv| kv.strip_prefix("cursor="))).map(|c| c.to_owned())
    });
    Ok(ExtPage { models, next_cursor, total: None })
}

/// One temporary archive link.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArchiveLink {
    pub url: String,
    pub size: Option<u64>,
    /// Seconds the signed URL stays valid.
    pub expires: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DownloadLinks {
    pub glb: Option<ArchiveLink>,
    pub gltf: Option<ArchiveLink>,
    pub usdz: Option<ArchiveLink>,
}

pub fn parse_download(v: &Value) -> Result<DownloadLinks> {
    let link = |k: &str| -> Option<ArchiveLink> {
        let o = v.get(k)?;
        Some(ArchiveLink { url: o["url"].as_str()?.to_owned(), size: o["size"].as_u64(), expires: o["expires"].as_u64() })
    };
    let d = DownloadLinks { glb: link("glb"), gltf: link("gltf"), usdz: link("usdz") };
    if d.glb.is_none() && d.gltf.is_none() {
        bail!("Sketchfab offered no glTF/GLB download for this model");
    }
    Ok(d)
}

impl DownloadLinks {
    /// GLB (one file) before the glTF zip; never USDZ or the uploader's `source` archive.
    pub fn pick(&self) -> Option<(&'static str, &ArchiveLink)> {
        self.glb.as_ref().map(|l| ("glb", l)).or_else(|| self.gltf.as_ref().map(|l| ("gltf", l)))
    }
}

pub struct SketchfabClient {
    api: ApiClient,
}

impl SketchfabClient {
    pub fn new(max_bytes: u64) -> Self {
        Self { api: ApiClient::new(max_bytes.max(1 << 20), Duration::from_secs(600)) }
    }

    pub fn search(&self, q: &ExtQuery) -> Result<ExtPage> {
        let r = self.api.get(&search_url(q), &Auth::None)?;
        if !r.ok() {
            bail!("{}", error_message("Sketchfab", &r, ""));
        }
        parse_search(&r.json()?, q)
    }

    pub fn model(&self, uid: &str) -> Result<ExtModel> {
        if !valid_uid(uid) {
            bail!("`{uid}` is not a Sketchfab model uid (32 hex characters)");
        }
        let r = self.api.get(&format!("{API}/models/{uid}"), &Auth::None)?;
        if r.status == 404 {
            bail!("Sketchfab model {uid} not found");
        }
        if !r.ok() {
            bail!("{}", error_message("Sketchfab", &r, ""));
        }
        parse_model(&r.json()?)
    }

    /// The temporary archive links (needs the user's API token).
    pub fn download_links(&self, uid: &str, token: &str) -> Result<DownloadLinks> {
        if !valid_uid(uid) {
            bail!("`{uid}` is not a Sketchfab model uid");
        }
        let r = self.api.get(&format!("{API}/models/{uid}/download"), &Auth::Token(token))?;
        if r.status == 401 {
            bail!("Sketchfab rejected the API token ({}) — set SKETCHFAB_API_TOKEN in Settings → API keys (Sketchfab → Settings → Password & API)", crate::genapi::redact(&String::from_utf8_lossy(&r.body), token));
        }
        if !r.ok() {
            bail!("{}", error_message("Sketchfab", &r, token));
        }
        parse_download(&r.json()?)
    }

    /// Fetch a signed archive URL (no token), every hop on [`DOWNLOAD_HOSTS`].
    pub fn fetch(&self, link: &ArchiveLink) -> Result<Vec<u8>> {
        if let Some(sz) = link.size {
            if sz > MAX_ARCHIVE_BYTES {
                bail!("the archive is {} MB, over the {} MB cap — pick a lighter model", sz >> 20, MAX_ARCHIVE_BYTES >> 20);
            }
        }
        let r = self.api.download(&link.url, |h| ExtSource::Sketchfab.download_host_ok(h))?;
        if !r.ok() {
            bail!("downloading the archive failed (HTTP {})", r.status);
        }
        Ok(r.body)
    }

    /// A thumbnail image (media.sketchfab.com).
    pub fn thumbnail(&self, url: &str) -> Result<Vec<u8>> {
        let r = self.api.download(url, |h| ExtSource::Sketchfab.download_host_ok(h))?;
        if !r.ok() {
            bail!("thumbnail HTTP {}", r.status);
        }
        Ok(r.body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Value {
        let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/extmodels").join(name);
        serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap()
    }

    #[test]
    fn parses_a_real_search_page() {
        let page = parse_search(&fixture("sketchfab_search.json"), &ExtQuery::default()).unwrap();
        assert_eq!(page.models.len(), 3);
        let m = &page.models[1];
        assert_eq!(m.name, "FREE Lowpoly Barrels Set");
        assert_eq!(m.license, ExtLicense::CcBy, "mapped from the licence uid");
        assert_eq!(m.license_label, "CC Attribution");
        assert_eq!(m.triangles, Some(3848));
        assert!(m.thumbnail.as_deref().unwrap().starts_with("https://media.sketchfab.com/"));
        assert!(m.formats.contains(&"glb".to_string()) && m.formats.contains(&"gltf".to_string()));
        assert!(m.download_bytes.unwrap() > 0);
        assert!(m.page_url.starts_with("https://sketchfab.com/3d-models/"));
        assert!(!m.author.is_empty() && m.author_url.as_deref().unwrap().starts_with("https://sketchfab.com/"));
        assert!(page.next_cursor.is_some());
        assert!(m.attribution().contains("licensed under CC Attribution"));
    }

    #[test]
    fn parses_model_details_with_slug_and_url() {
        let m = parse_model(&fixture("sketchfab_model.json")).unwrap();
        assert_eq!(m.license, ExtLicense::CcBy);
        assert_eq!(m.license_url, "https://creativecommons.org/licenses/by/4.0/");
        assert!(m.downloadable);
    }

    #[test]
    fn licence_table_matches_the_api() {
        let v = fixture("sketchfab_licenses.json");
        for l in v["results"].as_array().unwrap() {
            let uid = l["uri"].as_str().unwrap().rsplit('/').next().unwrap();
            let slug = l["slug"].as_str().unwrap();
            assert!(LICENSE_UIDS.contains(&(uid, slug)), "{uid} {slug}");
            assert_eq!(ExtLicense::from_sketchfab_slug(slug).sketchfab_slug(), Some(slug));
        }
    }

    #[test]
    fn search_url_filters() {
        let q = ExtQuery { text: "low poly barrel".into(), licenses: vec![ExtLicense::Cc0], max_triangles: Some(5000), animated: Some(true), limit: 10, cursor: Some("Mg==".into()) };
        let u = search_url(&q);
        assert!(u.starts_with("https://api.sketchfab.com/v3/search?type=models&downloadable=true&count=10"));
        assert!(u.contains("&q=low%20poly%20barrel") && u.contains("&license=cc0") && u.contains("&max_face_count=5000") && u.contains("&animated=true") && u.contains("&cursor=Mg%3D%3D"));
        let two = ExtQuery { licenses: vec![ExtLicense::Cc0, ExtLicense::CcBy], ..Default::default() };
        assert!(!search_url(&two).contains("license="), "several licences are filtered client-side");
        crate::genapi::check_api_url(&u).unwrap();
    }

    #[test]
    fn download_links_prefer_glb_and_hosts_are_exact() {
        let v = serde_json::json!({
            "gltf": {"url": "https://sketchfab-prod-media.s3.amazonaws.com/archives/abc/gltf/x.zip?sig=1", "size": 45388265, "expires": 300},
            "usdz": {"url": "https://sketchfab-prod-media.s3.amazonaws.com/archives/abc/usdz/x.usdz", "size": 6394777, "expires": 300}
        });
        let d = parse_download(&v).unwrap();
        assert_eq!(d.pick().unwrap().0, "gltf");
        let mut d2 = d.clone();
        d2.glb = Some(ArchiveLink { url: "https://sketchfab-prod-media.s3.amazonaws.com/x.glb".into(), size: Some(1), expires: None });
        assert_eq!(d2.pick().unwrap().0, "glb");
        assert!(parse_download(&serde_json::json!({"usdz": {"url": "https://x"}})).is_err());
        assert!(crate::genapi::check_download_url(&d.gltf.as_ref().unwrap().url, |h| ExtSource::Sketchfab.download_host_ok(h)).is_ok());
        assert!(crate::genapi::check_download_url("https://sketchfab-prod-media.s3.amazonaws.com.evil.example/x", |h| ExtSource::Sketchfab.download_host_ok(h)).is_err());
        assert!(crate::genapi::check_download_url("http://media.sketchfab.com/x.jpg", |h| ExtSource::Sketchfab.download_host_ok(h)).is_err());
    }

    #[test]
    fn error_bodies_are_real() {
        let bad = fixture("sketchfab_download_401.json");
        assert_eq!(bad["detail"], "Invalid API token");
        let none = fixture("sketchfab_download_noauth_401.json");
        assert!(none["detail"].as_str().unwrap().contains("credentials were not provided"));
        assert!(valid_uid("a9f7dd1d84864736a9786d8e2878eaa8") && !valid_uid("../etc") && !valid_uid("A9F7DD1D84864736A9786D8E2878EAA8"));
    }

    /// Live: search (public) and, with SKETCHFAB_API_TOKEN set, the download links of the first hit.
    #[test]
    #[ignore = "network; set SKETCHFAB_API_TOKEN to also test the download links"]
    fn live_sketchfab() {
        let c = SketchfabClient::new(MAX_ARCHIVE_BYTES);
        let page = c.search(&ExtQuery { text: "barrel".into(), licenses: vec![ExtLicense::Cc0], limit: 3, ..Default::default() }).unwrap();
        assert!(!page.models.is_empty());
        if let Ok(t) = std::env::var(TOKEN_ENV) {
            let links = c.download_links(&page.models[0].id, &t).unwrap();
            assert!(links.pick().is_some());
        }
    }
}
