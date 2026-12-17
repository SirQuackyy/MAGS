//! HTTPS client for the paid generation APIs (OpenAI Images, ElevenLabs, Tripo 3D).
//!
//! Same policy as [`crate::library::http`]: `ureq` as a client only (nothing
//! listens), HTTPS only, and a size cap on every response. On top of that:
//!
//! * a separate **exact-host** allowlist ([`API_HOSTS`]) — no subdomains, and
//!   redirects are never followed (an API answering 3xx is an error), so the
//!   auth header can only ever reach the host it was meant for;
//! * API keys come from the process environment only (the studio injects them
//!   from Credential Manager / Keychain into `codex app-server`, which passes
//!   them to this server via `env_vars`). A key is never logged, never written
//!   to disk and is scrubbed from any error text before it is returned.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::time::Duration;

/// Hosts the generation tools may call (exact match).
pub const API_HOSTS: &[&str] = &["api.openai.com", "api.elevenlabs.io", "openapi.tripo3d.ai", "api.sketchfab.com", "api.poly.pizza"];

/// Most redirects an unauthenticated result download may follow (each hop re-checked).
pub const MAX_DOWNLOAD_REDIRECTS: usize = 3;

pub const USER_AGENT: &str = concat!("gamedev-studio/", env!("CARGO_PKG_VERSION"), " (asset generation)");

/// How a request authenticates.
pub enum Auth<'a> {
    /// `Authorization: Bearer <key>` (OpenAI).
    Bearer(&'a str),
    /// A custom header, e.g. `xi-api-key: <key>` (ElevenLabs).
    Header(&'static str, &'a str),
    /// `Authorization: Token <key>` (Sketchfab API tokens).
    Token(&'a str),
    /// No credentials (public endpoints such as Sketchfab search).
    None,
}

impl Auth<'_> {
    fn secret(&self) -> &str {
        match self {
            Auth::Bearer(k) | Auth::Header(_, k) | Auth::Token(k) => k,
            Auth::None => "",
        }
    }
}

/// A finished response: status, `content-type` and the (size-capped) body.
#[derive(Debug, Clone)]
pub struct ApiResponse {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
    /// `request-id` / `x-request-id` header, for support tickets.
    pub request_id: Option<String>,
}

impl ApiResponse {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn json(&self) -> Result<Value> {
        serde_json::from_slice(&self.body).context("the API did not return JSON")
    }
}

/// `https://<exact allowlisted host>/...`.
pub fn check_api_url(url: &str) -> Result<()> {
    let uri: ureq::http::Uri = url.parse().with_context(|| format!("bad URL `{url}`"))?;
    if uri.scheme_str() != Some("https") {
        bail!("only https:// API calls are allowed (got `{url}`)");
    }
    let host = uri.host().unwrap_or_default().to_ascii_lowercase();
    if !API_HOSTS.contains(&host.as_str()) {
        bail!("host `{host}` is not an allowed generation API");
    }
    if uri.port().is_some() {
        bail!("explicit ports are not allowed in API URLs");
    }
    Ok(())
}

/// Read an API key from the environment. The error explains where to set it, never what it is.
pub fn api_key(name: &str) -> Result<String> {
    match std::env::var(name) {
        Ok(v) if !v.trim().is_empty() => Ok(v.trim().to_owned()),
        _ => bail!(
            "{name} is not set. Add it in MAGS → Settings → API keys (stored in Windows Credential Manager / macOS Keychain); the studio passes it to agents on their next start. It is a separate API key, not your ChatGPT sign-in."
        ),
    }
}

/// Remove a secret (and anything that looks like an OpenAI/ElevenLabs key) from text.
pub fn redact(text: &str, secret: &str) -> String {
    let mut s = text.to_owned();
    if secret.len() >= 4 {
        s = s.replace(secret, "***");
    }
    // OpenAI echoes a masked key ("sk-abc*****xyz") in 401s; drop even the fragments.
    let re = regex::Regex::new(r"\bsk-[A-Za-z0-9_\-\*]{4,}").unwrap();
    re.replace_all(&s, "sk-***").into_owned()
}

pub struct ApiClient {
    agent: ureq::Agent,
    /// Response body cap in bytes.
    pub max_bytes: u64,
}

impl ApiClient {
    /// `timeout`: whole-request budget (image and music generation can take minutes).
    pub fn new(max_bytes: u64, timeout: Duration) -> Self {
        let config = ureq::Agent::config_builder()
            .https_only(true)
            .max_redirects(0)
            .http_status_as_error(false)
            .user_agent(USER_AGENT)
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_global(Some(timeout))
            .tls_config(crate::library::http::tls())
            .build();
        Self { agent: config.into(), max_bytes }
    }

    fn finish(&self, url: &str, auth: &Auth, resp: ureq::http::Response<ureq::Body>) -> Result<ApiResponse> {
        let status = resp.status().as_u16();
        if (300..400).contains(&status) {
            bail!("{url}: unexpected redirect (HTTP {status}); API redirects are not followed");
        }
        let header = |k: &str| resp.headers().get(k).and_then(|v| v.to_str().ok()).map(str::to_owned);
        let content_type = header("content-type").unwrap_or_default();
        let request_id = header("request-id").or_else(|| header("x-request-id"));
        if let Some(len) = header("content-length").and_then(|v| v.parse::<u64>().ok()) {
            if len > self.max_bytes {
                bail!("{url}: response is {} MB, over the {} MB cap", len >> 20, self.max_bytes >> 20);
            }
        }
        let mut resp = resp;
        let body = resp
            .body_mut()
            .with_config()
            .limit(self.max_bytes)
            .read_to_vec()
            .map_err(|e| anyhow!("{url}: reading the response failed (cap {} MB): {}", self.max_bytes >> 20, redact(&e.to_string(), auth.secret())))?;
        Ok(ApiResponse { status, content_type, body, request_id })
    }

    fn with_auth<B>(rb: ureq::RequestBuilder<B>, auth: &Auth) -> ureq::RequestBuilder<B> {
        match auth {
            Auth::Bearer(k) => rb.header("Authorization", format!("Bearer {k}")),
            Auth::Header(h, k) => rb.header(*h, *k),
            Auth::Token(k) => rb.header("Authorization", format!("Token {k}")),
            Auth::None => rb,
        }
    }

    /// Only the one-use session format is accepted by an isolated worker's
    /// local adapter. Real API credentials always stay on the HTTPS agent.
    fn transport(&self, url: &str, auth: &Auth) -> Result<(ureq::Agent, String)> {
        if !auth.secret().starts_with("mags-session-") {
            return Ok((self.agent.clone(), url.to_owned()));
        }
        let port = std::env::var("MAGS_PROVIDER_PORT").context("missing provider adapter")?;
        let target = provider_target(url, auth.secret(), &port)?;
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_global(Some(Duration::from_secs(900)))
            .build();
        Ok((agent.into(), target))
    }

    /// POST a JSON body.
    pub fn post_json(&self, url: &str, auth: &Auth, body: &Value, accept: &str) -> Result<ApiResponse> {
        check_api_url(url)?;
        let bytes = serde_json::to_vec(body)?;
        let (agent, target) = self.transport(url, auth)?;
        let rb = Self::with_auth(agent.post(target.as_str()), auth).header("Accept", accept).header("Content-Type", "application/json");
        let resp = rb.send(&bytes[..]).map_err(|e| anyhow!("POST {}: {}", strip_query(url), redact(&e.to_string(), auth.secret())))?;
        self.finish(&strip_query(url), auth, resp)
    }

    /// GET (JSON APIs).
    pub fn get(&self, url: &str, auth: &Auth) -> Result<ApiResponse> {
        check_api_url(url)?;
        let (agent, target) = self.transport(url, auth)?;
        let rb = Self::with_auth(agent.get(target.as_str()), auth).header("Accept", "application/json");
        let resp = rb.call().map_err(|e| anyhow!("GET {}: {}", strip_query(url), redact(&e.to_string(), auth.secret())))?;
        self.finish(&strip_query(url), auth, resp)
    }

    /// POST one file as `multipart/form-data` (Tripo `POST /v3/files`).
    pub fn post_file(&self, url: &str, auth: &Auth, field: &str, filename: &str, content_type: &str, data: &[u8]) -> Result<ApiResponse> {
        check_api_url(url)?;
        let boundary = format!("gds-{:016x}", nonce());
        let body = multipart_file_body(&boundary, field, filename, content_type, data)?;
        let (agent, target) = self.transport(url, auth)?;
        let rb = Self::with_auth(agent.post(target.as_str()), auth)
            .header("Accept", "application/json")
            .header("Content-Type", format!("multipart/form-data; boundary={boundary}"));
        let resp = rb.send(&body[..]).map_err(|e| anyhow!("POST {}: {}", strip_query(url), redact(&e.to_string(), auth.secret())))?;
        self.finish(&strip_query(url), auth, resp)
    }

    /// GET a short-lived signed result URL (e.g. a Tripo `model_url`) **without** any auth
    /// header. Every hop must pass `host_ok` (HTTPS, no explicit port); redirects are followed by
    /// hand (≤ [`MAX_DOWNLOAD_REDIRECTS`]) so each target is checked before it is contacted.
    pub fn download(&self, url: &str, host_ok: impl Fn(&str) -> bool) -> Result<ApiResponse> {
        let none = Auth::Header("x-none", "");
        let mut current = url.to_owned();
        for _ in 0..=MAX_DOWNLOAD_REDIRECTS {
            check_download_url(&current, &host_ok)?;
            let resp = self.agent.get(&current).call().map_err(|e| anyhow!("GET {}: {e}", strip_query(&current)))?;
            let status = resp.status().as_u16();
            if (300..400).contains(&status) {
                let loc = resp.headers().get("location").and_then(|v| v.to_str().ok()).context("redirect without a Location header")?;
                current = resolve_location(&current, loc)?;
                continue;
            }
            return self.finish(&strip_query(&current), &none, resp);
        }
        bail!("{}: too many redirects (> {MAX_DOWNLOAD_REDIRECTS})", strip_query(url))
    }
}

fn nonce() -> u64 {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0) as u64;
    t ^ (std::process::id() as u64).rotate_left(32)
}

/// `multipart/form-data` body with one file part. The boundary must not occur in the data.
pub fn multipart_file_body(boundary: &str, field: &str, filename: &str, content_type: &str, data: &[u8]) -> Result<Vec<u8>> {
    let safe = |s: &str| !s.is_empty() && !s.chars().any(|c| matches!(c, '"' | '\\' | '\r' | '\n'));
    if !safe(field) || !safe(filename) || !safe(content_type) {
        bail!("multipart field / file name / content type contains quotes or line breaks");
    }
    let marker = format!("--{boundary}");
    if data.windows(marker.len()).any(|w| w == marker.as_bytes()) {
        bail!("multipart boundary collides with the file data");
    }
    let mut out = Vec::with_capacity(data.len() + 256);
    out.extend_from_slice(format!("{marker}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{filename}\"\r\nContent-Type: {content_type}\r\n\r\n").as_bytes());
    out.extend_from_slice(data);
    out.extend_from_slice(format!("\r\n{marker}--\r\n").as_bytes());
    Ok(out)
}

/// HTTPS, no explicit port, and a host accepted by `host_ok` (downloads carry no secrets, so a
/// provider's own CDN subdomains are fine — still never an arbitrary host).
pub fn check_download_url(url: &str, host_ok: impl Fn(&str) -> bool) -> Result<()> {
    let uri: ureq::http::Uri = url.parse().with_context(|| format!("bad URL `{}`", strip_query(url)))?;
    if uri.scheme_str() != Some("https") {
        bail!("only https:// downloads are allowed (got `{}`)", strip_query(url));
    }
    if uri.port().is_some() {
        bail!("explicit ports are not allowed in download URLs");
    }
    let host = uri.host().unwrap_or_default().to_ascii_lowercase();
    if !host_ok(&host) {
        bail!("download host `{host}` is not allowed for this provider");
    }
    Ok(())
}

/// `true` when `host` is `domain` or a subdomain of it (`cdn.tripo3d.ai` for `tripo3d.ai`).
pub fn host_within(host: &str, domain: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    h == domain || h.ends_with(&format!(".{domain}"))
}

fn provider_target(url: &str, session: &str, port: &str) -> Result<String> {
    check_api_url(url)?;
    let token = session.strip_prefix("mags-session-").context("invalid session")?;
    let port = port.parse::<u16>()?;
    if port == 0 || token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("invalid provider adapter");
    }
    let uri: ureq::http::Uri = url.parse()?;
    if !matches!(uri.host(), Some("api.elevenlabs.io" | "openapi.tripo3d.ai")) {
        bail!("invalid provider host");
    }
    let route = uri.path_and_query().context("missing provider route")?;
    Ok(format!("http://127.0.0.1:{port}{route}"))
}

fn resolve_location(base: &str, loc: &str) -> Result<String> {
    if loc.starts_with("https://") || loc.starts_with("http://") {
        return Ok(loc.to_owned());
    }
    let uri: ureq::http::Uri = base.parse()?;
    let host = uri.host().context("redirect from a URL without a host")?;
    if loc.starts_with('/') {
        return Ok(format!("https://{host}{loc}"));
    }
    bail!("unsupported relative redirect `{loc}`")
}

impl ApiClient {
    /// POST `multipart/form-data` (ElevenLabs dubbing / forced alignment). `fields` are plain
    /// text parts; `files` are `(field, file name, content type, bytes)`.
    pub fn post_multipart(&self, url: &str, auth: &Auth, fields: &[(&str, String)], files: &[(&str, &str, &str, &[u8])], accept: &str) -> Result<ApiResponse> {
        check_api_url(url)?;
        let (content_type, body) = multipart_body(fields, files)?;
        let (agent, target) = self.transport(url, auth)?;
        let rb = Self::with_auth(agent.post(target.as_str()), auth).header("Accept", accept).header("Content-Type", content_type);
        let resp = rb.send(&body[..]).map_err(|e| anyhow!("POST {}: {}", strip_query(url), redact(&e.to_string(), auth.secret())))?;
        self.finish(&strip_query(url), auth, resp)
    }

    /// GET a binary resource (e.g. a dubbed audio file) with an explicit `Accept`.
    pub fn get_bytes(&self, url: &str, auth: &Auth, accept: &str) -> Result<ApiResponse> {
        check_api_url(url)?;
        let (agent, target) = self.transport(url, auth)?;
        let rb = Self::with_auth(agent.get(target.as_str()), auth).header("Accept", accept);
        let resp = rb.call().map_err(|e| anyhow!("GET {}: {}", strip_query(url), redact(&e.to_string(), auth.secret())))?;
        self.finish(&strip_query(url), auth, resp)
    }
}

/// `(content type with boundary, body)`. Field names / file names may not contain quotes or
/// line breaks (they are written into part headers).
pub fn multipart_body(fields: &[(&str, String)], files: &[(&str, &str, &str, &[u8])]) -> Result<(String, Vec<u8>)> {
    let safe = |s: &str| !s.is_empty() && !s.contains(['"', '\r', '\n', '\\']);
    let boundary = format!("----gamedev-studio-{:016x}", {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        std::time::SystemTime::now().hash(&mut h);
        files.iter().map(|f| f.3.len()).sum::<usize>().hash(&mut h);
        h.finish()
    });
    let mut body = Vec::new();
    for (name, value) in fields {
        if !safe(name) {
            bail!("bad multipart field name `{name}`");
        }
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes());
        body.extend_from_slice(value.as_bytes());
        body.extend_from_slice(b"\r\n");
    }
    for (name, file_name, ct, bytes) in files {
        if !safe(name) || !safe(file_name) || !safe(ct) {
            bail!("bad multipart file part `{name}` / `{file_name}`");
        }
        body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{file_name}\"\r\nContent-Type: {ct}\r\n\r\n").as_bytes());
        body.extend_from_slice(bytes);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    Ok((format!("multipart/form-data; boundary={boundary}"), body))
}

fn strip_query(url: &str) -> String {
    url.split('?').next().unwrap_or(url).to_owned()
}

/// Human-readable error from an API error body (OpenAI `{error:{message}}`, ElevenLabs
/// `{detail:{message}}` or FastAPI `{detail:[{loc,msg}]}`), with secrets scrubbed.
pub fn error_message(provider: &str, r: &ApiResponse, secret: &str) -> String {
    let v: Option<Value> = serde_json::from_slice(&r.body).ok();
    let msg = v
        .as_ref()
        .and_then(|v| {
            if let Some(m) = v.pointer("/error/message").and_then(Value::as_str) {
                return Some(m.to_owned());
            }
            match v.get("detail") {
                Some(Value::String(s)) => Some(s.clone()),
                Some(Value::Object(o)) => o.get("message").and_then(Value::as_str).map(str::to_owned).or_else(|| o.get("status").and_then(Value::as_str).map(str::to_owned)),
                Some(Value::Array(a)) => Some(
                    a.iter()
                        .map(|e| {
                            let loc = e.get("loc").and_then(Value::as_array).map(|l| l.iter().map(|x| x.to_string().trim_matches('"').to_owned()).collect::<Vec<_>>().join(".")).unwrap_or_default();
                            format!("{loc}: {}", e.get("msg").and_then(Value::as_str).unwrap_or("invalid"))
                        })
                        .collect::<Vec<_>>()
                        .join("; "),
                ),
                _ => None,
            }
        })
        .unwrap_or_else(|| String::from_utf8_lossy(&r.body[..r.body.len().min(300)]).into_owned());
    let hint = match r.status {
        401 => " — check the API key in Settings → API keys",
        402 | 429 => " — quota, credits or rate limit; wait or check your plan (not retried automatically)",
        403 => " — the key/organization may lack access to this model or feature (OpenAI image models can require organization verification)",
        _ => "",
    };
    let rid = r.request_id.as_deref().map(|i| format!(" [request id {i}]")).unwrap_or_default();
    redact(&format!("{provider} HTTP {}: {msg}{hint}{rid}", r.status), secret)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_url_policy() {
        assert!(check_api_url("https://api.openai.com/v1/images/generations").is_ok());
        assert!(check_api_url("https://api.elevenlabs.io/v1/sound-generation?output_format=mp3_44100_128").is_ok());
        assert!(check_api_url("http://api.openai.com/v1/images/generations").is_err(), "plain http");
        assert!(check_api_url("https://evil.api.openai.com/x").is_err(), "no subdomains");
        assert!(check_api_url("https://api.openai.com.evil.example/x").is_err());
        assert!(check_api_url("https://polyhaven.com/x").is_err(), "the asset-library hosts are a different list");
        assert!(check_api_url("https://api.openai.com:8443/v1").is_err());
        assert!(check_api_url("file:///etc/passwd").is_err());
    }

    #[test]
    fn redaction() {
        let k = "sk-proj-abcdefghijklmnop1234";
        assert_eq!(redact(&format!("bad key {k} here"), k), "bad key *** here");
        let echoed = "Incorrect API key provided: sk-proj-abc1****************************wxyz. You can find your API key at https://platform.openai.com/account/api-keys.";
        let r = redact(echoed, "unrelated-secret");
        assert!(!r.contains("abc1") && !r.contains("wxyz") && r.contains("provided: sk-***."), "{r}");
        assert_eq!(redact("xi key 0123456789abcdef in text", "0123456789abcdef"), "xi key *** in text");
    }

    fn resp(status: u16, body: &str) -> ApiResponse {
        ApiResponse { status, content_type: "application/json".into(), body: body.as_bytes().to_vec(), request_id: None }
    }

    /// Error bodies captured live (2026-12-11) from unauthenticated / invalid requests.
    #[test]
    fn error_shapes_from_live_responses() {
        let oai = resp(401, include_str!("../tests/fixtures/genapi/openai-images-401.json"));
        let m = error_message("OpenAI", &oai, "k");
        assert!(m.contains("HTTP 401") && m.contains("Missing bearer") && m.contains("Settings"), "{m}");
        let el = resp(401, include_str!("../tests/fixtures/genapi/elevenlabs-401.json"));
        assert!(error_message("ElevenLabs", &el, "k").contains("Neither authorization header nor xi-api-key"));
        let el422 = resp(422, include_str!("../tests/fixtures/genapi/elevenlabs-music-422.json"));
        let m = error_message("ElevenLabs", &el422, "k");
        assert!(m.contains("body.music_length_ms: Input should be greater than or equal to 3000"), "{m}");
        assert!(error_message("X", &resp(500, "<html>oops</html>"), "k").contains("oops"));
    }

    #[test]
    fn multipart_parts_and_header_safety() {
        let (ct, body) = multipart_body(&[("target_lang", "fr".into())], &[("file", "k_1.wav", "audio/wav", b"RIFFxx")]).unwrap();
        let boundary = ct.strip_prefix("multipart/form-data; boundary=").unwrap();
        let text = String::from_utf8_lossy(&body);
        assert!(text.starts_with(&format!("--{boundary}\r\nContent-Disposition: form-data; name=\"target_lang\"\r\n\r\nfr\r\n")), "{text}");
        assert!(text.contains("name=\"file\"; filename=\"k_1.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFFxx\r\n"));
        assert!(text.ends_with(&format!("--{boundary}--\r\n")));
        assert!(multipart_body(&[("a\"b", "x".into())], &[]).is_err());
        assert!(multipart_body(&[], &[("file", "x\r\nEvil: 1", "audio/wav", b"")]).is_err());
    }

    #[test]
    fn multipart_and_download_policy() {
        let body = multipart_file_body("b0und", "file", "ref.png", "image/png", b"\x89PNG data").unwrap();
        let text = String::from_utf8_lossy(&body);
        assert!(text.starts_with("--b0und\r\nContent-Disposition: form-data; name=\"file\"; filename=\"ref.png\"\r\nContent-Type: image/png\r\n\r\n"), "{text}");
        assert!(text.ends_with("\r\n--b0und--\r\n"));
        assert!(multipart_file_body("b0und", "file", "a\"b.png", "image/png", b"x").is_err(), "quotes in the file name");
        assert!(multipart_file_body("b0und", "file", "a.png", "image/png", b"xx--b0undyy").is_err(), "boundary collision");
        let tripo = |h: &str| host_within(h, "tripo3d.ai");
        assert!(check_download_url("https://cdn.tripo3d.ai/output/model_pbr.glb?sig=abc", tripo).is_ok());
        assert!(check_download_url("https://tripo3d.ai/x.glb", tripo).is_ok());
        assert!(check_download_url("http://cdn.tripo3d.ai/x.glb", tripo).is_err(), "plain http");
        assert!(check_download_url("https://cdn.tripo3d.ai.evil.example/x.glb", tripo).is_err());
        assert!(check_download_url("https://eviltripo3d.ai/x.glb", tripo).is_err(), "suffix without a dot");
        assert!(check_download_url("https://cdn.tripo3d.ai:8443/x.glb", tripo).is_err());
        assert_eq!(resolve_location("https://cdn.tripo3d.ai/a?x=1", "/b/c.glb").unwrap(), "https://cdn.tripo3d.ai/b/c.glb");
        assert!(check_api_url("https://openapi.tripo3d.ai/v3/files").is_ok());
        assert!(check_api_url("https://cdn.tripo3d.ai/v3/files").is_err(), "the API allowlist stays exact");
    }

    #[test]
    fn missing_key_is_explained_not_echoed() {
        let e = api_key("GDS_TEST_UNSET_KEY_FOR_GENAPI").unwrap_err().to_string();
        assert!(e.contains("GDS_TEST_UNSET_KEY_FOR_GENAPI is not set") && e.contains("Settings"));
    }
}

#[cfg(test)]
mod scoped_transport_tests {
    use super::*;

    #[test]
    fn provider_route_is_bound_to_session_and_loopback() {
        let session = format!("mags-session-{}", "a".repeat(64));
        let url = "https://api.elevenlabs.io/v2/voices?page_size=8";
        assert_eq!(provider_target(url, &session, "54321").unwrap(), "http://127.0.0.1:54321/v2/voices?page_size=8");
        assert!(provider_target(url, "real-key", "54321").is_err());
        for port in ["0", "65536", "1@other.example", "127.0.0.1:90"] {
            assert!(provider_target(url, &session, port).is_err());
        }
        assert!(provider_target("https://example.org/show", &session, "8888").is_err());
    }
}
