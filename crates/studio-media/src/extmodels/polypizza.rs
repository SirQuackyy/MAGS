//! Poly Pizza (poly.pizza) — free low-poly models, CC0 and CC-BY.
//!
//! Verified (Dec 2026): `https://api.poly.pizza/v1.1/search/{keyword}` exists and requires an API
//! key in the `x-auth-token` header (401 `{"error":"You need an API key to do that dingus"}`
//! without one, `{"error":"API key not valid 😭"}` with a bad one). The API docs page is
//! client-rendered behind a bot check, so the **response fields are not verified**: the parser
//! accepts the field names Poly Pizza's site and third-party clients use (`ID`, `Title`,
//! `Creator.Username`, `Licence`, `Thumbnail`, `Download`, `Tri Count`, `Animated`, `Category`,
//! `Tags`) and common lower-case variants, and the live `#[ignore]` test checks them with a real
//! key. `GET /v1.1/model/{id}` (model details) is likewise unverified beyond answering 401.

use super::{ExtLicense, ExtModel, ExtPage, ExtQuery, ExtSource, MAX_ARCHIVE_BYTES};
use crate::genapi::{error_message, ApiClient, Auth};
use crate::library::http::encode;
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::time::Duration;

pub const API: &str = "https://api.poly.pizza/v1.1";
pub const KEY_ENV: &str = "POLYPIZZA_API_KEY";
pub const AUTH_HEADER: &str = "x-auth-token";
/// Model files and thumbnails.
pub const DOWNLOAD_HOSTS: &[&str] = &["static.poly.pizza", "poly.pizza"];

/// Poly Pizza ids are short alphanumerics (plus `-`/`_`).
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn search_url(q: &ExtQuery) -> Result<String> {
    let text = q.text.trim();
    if text.is_empty() {
        bail!("Poly Pizza search needs a keyword");
    }
    let mut url = format!("{API}/search/{}?Limit={}", encode(text), q.limit());
    if let Some(page) = q.cursor.as_deref().and_then(|c| c.parse::<u32>().ok()) {
        url.push_str(&format!("&Page={page}"));
    }
    Ok(url)
}

fn first<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|k| v.get(*k).filter(|x| !x.is_null()))
}

fn first_str(v: &Value, keys: &[&str]) -> Option<String> {
    first(v, keys).and_then(|x| x.as_str()).map(str::to_owned).filter(|s| !s.is_empty())
}

/// One model entry.
pub fn parse_model(r: &Value) -> Result<ExtModel> {
    let id = first_str(r, &["ID", "Id", "id"]).context("Poly Pizza entry without ID")?;
    if !valid_id(&id) {
        bail!("unexpected Poly Pizza id `{id}`");
    }
    let creator = first(r, &["Creator", "creator"]).cloned().unwrap_or(Value::Null);
    let author = first_str(&creator, &["Username", "UserName", "username", "DisplayName", "name"]).unwrap_or_default();
    let lic_text = first_str(r, &["Licence", "License", "licence", "license"]).unwrap_or_default();
    let license = ExtLicense::parse(&lic_text);
    let license_url = if lic_text.contains("3.0") && license == ExtLicense::CcBy { "https://creativecommons.org/licenses/by/3.0/".to_owned() } else { license.default_url().to_owned() };
    let tris = first(r, &["Tri Count", "TriCount", "triCount", "tris"]).and_then(|x| x.as_u64().or_else(|| x.as_str().and_then(|s| s.replace(',', "").parse().ok())));
    let download = first_str(r, &["Download", "download", "Url"]);
    Ok(ExtModel {
        source: ExtSource::Polypizza,
        id: id.clone(),
        name: first_str(r, &["Title", "title", "Name", "name"]).unwrap_or_else(|| "Untitled".into()),
        author_url: (!author.is_empty()).then(|| format!("https://poly.pizza/u/{}", encode(&author))),
        author,
        page_url: format!("https://poly.pizza/m/{id}"),
        license,
        license_label: lic_text,
        license_url,
        thumbnail: first_str(r, &["Thumbnail", "thumbnail"]),
        triangles: tris,
        vertices: None,
        formats: vec!["glb".into()],
        download_bytes: None,
        animated: first(r, &["Animated", "animated"]).and_then(Value::as_bool).unwrap_or(false),
        downloadable: download.is_some(),
        tags: first(r, &["Tags", "tags"]).and_then(Value::as_array).map(|t| t.iter().filter_map(|x| x.as_str().map(str::to_owned)).take(12).collect()).unwrap_or_default(),
        direct_download: download,
    })
}

pub fn parse_search(v: &Value, q: &ExtQuery) -> Result<ExtPage> {
    let arr = first(v, &["results", "Results", "models", "assets"]).and_then(Value::as_array).context("Poly Pizza search: no results array")?;
    let models: Vec<ExtModel> = arr.iter().filter_map(|r| parse_model(r).ok()).filter(|m| q.accepts(m)).collect();
    let total = first(v, &["total", "Total"]).and_then(Value::as_u64);
    let page = q.cursor.as_deref().and_then(|c| c.parse::<u32>().ok()).unwrap_or(0);
    let next_cursor = match total {
        Some(t) if ((page as u64 + 1) * q.limit() as u64) < t => Some((page + 1).to_string()),
        _ => None,
    };
    Ok(ExtPage { models, next_cursor, total })
}

pub struct PolyPizzaClient {
    api: ApiClient,
}

impl PolyPizzaClient {
    pub fn new(max_bytes: u64) -> Self {
        Self { api: ApiClient::new(max_bytes.max(1 << 20), Duration::from_secs(300)) }
    }

    pub fn search(&self, q: &ExtQuery, key: &str) -> Result<ExtPage> {
        let r = self.api.get(&search_url(q)?, &Auth::Header(AUTH_HEADER, key))?;
        if r.status == 401 {
            bail!("Poly Pizza rejected the API key — set POLYPIZZA_API_KEY in Settings → API keys (poly.pizza → account → API)");
        }
        if !r.ok() {
            bail!("{}", error_message("Poly Pizza", &r, key));
        }
        parse_search(&r.json()?, q)
    }

    pub fn model(&self, id: &str, key: &str) -> Result<ExtModel> {
        if !valid_id(id) {
            bail!("`{id}` is not a Poly Pizza id");
        }
        let r = self.api.get(&format!("{API}/model/{id}"), &Auth::Header(AUTH_HEADER, key))?;
        if r.status == 404 {
            bail!("Poly Pizza model {id} not found");
        }
        if !r.ok() {
            bail!("{}", error_message("Poly Pizza", &r, key));
        }
        let v = r.json()?;
        parse_model(v.get("model").filter(|m| m.is_object()).unwrap_or(&v))
    }

    /// The `.glb` (direct link from the model entry, no key), every hop on [`DOWNLOAD_HOSTS`].
    pub fn fetch(&self, url: &str) -> Result<Vec<u8>> {
        let r = self.api.download(url, |h| ExtSource::Polypizza.download_host_ok(h))?;
        if !r.ok() {
            bail!("downloading the model failed (HTTP {})", r.status);
        }
        if r.body.len() as u64 > MAX_ARCHIVE_BYTES {
            bail!("the model is over the {} MB cap", MAX_ARCHIVE_BYTES >> 20);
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

    /// Shape as used by Poly Pizza clients (not verified against a live key — see module docs).
    fn sample() -> Value {
        serde_json::json!({
            "total": 40,
            "results": [
                {"ID": "fRjY6c0WtKx", "Title": "Barrel", "Attribution": "Barrel by Quaternius", "Thumbnail": "https://static.poly.pizza/fRjY6c0WtKx.webp",
                 "Download": "https://static.poly.pizza/fRjY6c0WtKx.glb", "Tri Count": 412, "Creator": {"Username": "Quaternius", "DPURL": "https://static.poly.pizza/u/q.jpg"},
                 "Category": "Objects", "Tags": ["barrel", "wood"], "Licence": "CC0 1.0", "Animated": false},
                {"ID": "a-1", "Title": "Knight", "Download": "https://static.poly.pizza/a-1.glb", "TriCount": "2,140", "Creator": {"Username": "Kay Lousberg"},
                 "Licence": "CC-BY 3.0", "Animated": true},
                {"ID": "../x", "Title": "bad id"}
            ]
        })
    }

    #[test]
    fn parses_entries_tolerantly() {
        let page = parse_search(&sample(), &ExtQuery { text: "barrel".into(), limit: 2, ..Default::default() }).unwrap();
        assert_eq!(page.models.len(), 2, "the entry with a bad id is dropped");
        let b = &page.models[0];
        assert_eq!((b.license, b.triangles, b.animated), (ExtLicense::Cc0, Some(412), false));
        assert_eq!(b.page_url, "https://poly.pizza/m/fRjY6c0WtKx");
        assert_eq!(b.direct_download.as_deref(), Some("https://static.poly.pizza/fRjY6c0WtKx.glb"));
        let k = &page.models[1];
        assert_eq!((k.license, k.triangles), (ExtLicense::CcBy, Some(2140)));
        assert_eq!(k.license_url, "https://creativecommons.org/licenses/by/3.0/");
        assert!(k.attribution().contains("by Kay Lousberg, licensed under CC Attribution (https://creativecommons.org/licenses/by/3.0/)"));
        assert_eq!(page.next_cursor.as_deref(), Some("1"));
    }

    #[test]
    fn urls_hosts_and_real_errors() {
        let u = search_url(&ExtQuery { text: "low poly tree".into(), limit: 8, cursor: Some("2".into()), ..Default::default() }).unwrap();
        assert_eq!(u, "https://api.poly.pizza/v1.1/search/low%20poly%20tree?Limit=8&Page=2");
        crate::genapi::check_api_url(&u).unwrap();
        assert!(search_url(&ExtQuery::default()).is_err());
        assert!(crate::genapi::check_download_url("https://static.poly.pizza/x.glb", |h| ExtSource::Polypizza.download_host_ok(h)).is_ok());
        assert!(crate::genapi::check_download_url("https://static.poly.pizza.evil.example/x.glb", |h| ExtSource::Polypizza.download_host_ok(h)).is_err());
        assert_eq!(fixture("polypizza_401_missing.json")["error"], "You need an API key to do that dingus");
        assert!(fixture("polypizza_401_invalid.json")["error"].as_str().unwrap().contains("not valid"));
        assert!(valid_id("fRjY6c0WtKx") && !valid_id("a/b") && !valid_id(""));
    }

    /// Live: needs POLYPIZZA_API_KEY; checks the response field names the parser expects.
    #[test]
    #[ignore = "network + POLYPIZZA_API_KEY"]
    fn live_polypizza() {
        let key = std::env::var(KEY_ENV).expect("POLYPIZZA_API_KEY");
        let c = PolyPizzaClient::new(MAX_ARCHIVE_BYTES);
        let page = c.search(&ExtQuery { text: "barrel".into(), limit: 3, ..Default::default() }, &key).unwrap();
        let m = page.models.first().expect("at least one parsed result");
        assert!(m.direct_download.is_some() && m.license != ExtLicense::Other, "{m:?}");
    }
}
