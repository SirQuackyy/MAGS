//! Local models: route cheap agent work (docs, conventions, translations, commit messages,
//! devlog drafts, lint fixes) to a model server running on this machine — Ollama, LM Studio, or
//! any OpenAI-compatible server that speaks the **Responses API** — while gameplay code stays on
//! the cloud model.
//!
//! How it reaches Codex (verified against openai/codex `rust-v0.177.0`):
//! * `thread/start` takes `modelProvider` plus dotted `config` overrides. A thread routed to the
//!   local server gets `modelProvider = "studio-local"` and
//!   `model_providers.studio-local = { name, base_url, wire_api = "responses", … }` as per-thread
//!   overrides, so nothing is written to the user's `~/.codex/config.toml`.
//! * `ollama` / `lmstudio` are Codex's built-in (reserved) provider ids, fixed to
//!   `localhost:11434/1234`; a custom id is the supported way to point at any URL.
//! * Codex 0.177 only speaks the Responses wire API (`wire_api = "chat"` was removed), so the
//!   server needs `/v1/responses`: Ollama ≥ 0.13.4 (Codex's own minimum) or a current LM Studio.
//!
//! Security: the studio is only ever a **client** of the user's own server, and only loopback
//! hosts (`localhost`, `127.0.0.0/8`, `::1`) are accepted by default. Another host is an explicit
//! advanced setting with a warning — every prompt and the code the agents read go to that host.
//! The studio never asks anyone to expose a model server (e.g. `OLLAMA_HOST=0.0.0.0`).
//!
//! Tokens spent on local threads are recorded in `local_usage` (not `token_ledger` /
//! `token_usage`), so they show separately on the Usage tab and never count toward the cloud
//! budget caps.

use crate::codex::protocol::ThreadTokenUsage;
use crate::db::{now_ms, Db};
use crate::doctor::Outcome;
use crate::roles::Role;
use anyhow::{bail, Context, Result};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::time::Duration;

/// The custom Codex provider id the studio defines per thread.
pub const PROVIDER_ID: &str = "studio-local";
/// [`crate::models::ModelChoice::provider`] value for "use the local server".
pub const LOCAL: &str = "local";
/// Explicit "cloud" (overrides a `local` from a less specific scope).
pub const CLOUD: &str = "cloud";
/// Codex's minimum Ollama version for the Responses API (`codex-ollama` `min_responses_version`).
pub const OLLAMA_MIN_VERSION: (u64, u64, u64) = (0, 13, 4);

/// Routes the Settings UI suggests for a local model (cheap, low-risk work).
pub const SUGGESTED_ROUTES: &[(&str, &str)] = &[
    ("ideation-chat", "ideation chat, docs, devlog drafts, translations, conventions"),
    ("qa-telemetry", "test/lint fixes and QA reports"),
];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LocalKind {
    #[default]
    Ollama,
    LmStudio,
    /// Any server with an OpenAI-compatible `/v1/models` + `/v1/responses`.
    Custom,
}

impl LocalKind {
    pub const ALL: [LocalKind; 3] = [LocalKind::Ollama, LocalKind::LmStudio, LocalKind::Custom];

    pub fn label(self) -> &'static str {
        match self {
            LocalKind::Ollama => "Ollama",
            LocalKind::LmStudio => "LM Studio",
            LocalKind::Custom => "OpenAI-compatible",
        }
    }

    /// Default base URL (loopback, OpenAI-compatible root). Codex's built-ins use the same ports.
    pub fn default_base_url(self) -> &'static str {
        match self {
            LocalKind::Ollama => "http://127.0.0.1:11434/v1",
            LocalKind::LmStudio => "http://127.0.0.1:1234/v1",
            LocalKind::Custom => "http://127.0.0.1:8080/v1",
        }
    }

    /// What Codex's `--oss` would pick when no model is given (a sensible suggestion).
    pub fn suggested_model(self) -> &'static str {
        match self {
            LocalKind::Ollama => "gpt-oss:20b",
            LocalKind::LmStudio => "openai/gpt-oss-20b",
            LocalKind::Custom => "",
        }
    }
}

/// Last tool-calling check of one local model.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolCheck {
    /// The model called the test tool with the right arguments through `/v1/responses`.
    pub ok: bool,
    /// The server answered `/v1/responses` at all (Codex needs it).
    pub responses_api: bool,
    pub checked_ms: i64,
    pub detail: String,
}

/// `[local_models]` in the studio's `config.toml` (machine-level).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalModelsConfig {
    /// Off → every route uses the cloud model, whatever the routes say.
    pub enabled: bool,
    pub kind: LocalKind,
    /// Empty → [`LocalKind::default_base_url`].
    pub base_url: String,
    /// Advanced: accept a host that is not this machine (see the module docs).
    pub allow_remote_host: bool,
    /// Model used by local routes that name none.
    pub default_model: Option<String>,
    /// Local models are slow to start: generous stream idle timeout (ms) for Codex.
    pub stream_idle_timeout_ms: u64,
    /// Per-model tool-calling check results (Settings shows them next to each model).
    pub checks: BTreeMap<String, ToolCheck>,
}

impl Default for LocalModelsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            kind: LocalKind::Ollama,
            base_url: String::new(),
            allow_remote_host: false,
            default_model: None,
            stream_idle_timeout_ms: 600_000,
            checks: BTreeMap::new(),
        }
    }
}

impl LocalModelsConfig {
    pub fn effective_base_url(&self) -> String {
        let u = self.base_url.trim();
        if u.is_empty() {
            self.kind.default_base_url().to_owned()
        } else {
            u.to_owned()
        }
    }

    /// Checked + normalized base URL.
    pub fn url(&self) -> Result<UrlCheck> {
        check_base_url(&self.effective_base_url(), self.allow_remote_host)
    }

    pub fn validate(&self) -> Result<()> {
        if self.enabled {
            self.url().context("local_models.base_url")?;
        } else if !self.base_url.trim().is_empty() {
            // keep a bad URL from being saved even while switched off
            check_base_url(&self.base_url, self.allow_remote_host).context("local_models.base_url")?;
        }
        if !(10_000..=3_600_000).contains(&self.stream_idle_timeout_ms) {
            bail!("local_models.stream_idle_timeout_ms must be 10000..=3600000");
        }
        Ok(())
    }

    /// The binding for a thread whose resolved provider is `provider` (None = not local).
    pub fn binding_for(&self, provider: Option<&str>) -> Option<LocalBinding> {
        if !self.enabled || provider != Some(LOCAL) {
            return None;
        }
        match self.url() {
            Ok(u) => Some(LocalBinding { base_url: u.url, kind: self.kind, stream_idle_timeout_ms: self.stream_idle_timeout_ms }),
            Err(e) => {
                tracing::warn!("local model route ignored (using the cloud model): {e:#}");
                None
            }
        }
    }
}

// ------------------------------------------------------------------------ URLs

/// A validated base URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlCheck {
    /// Normalized (`scheme://host:port/path`, no trailing `/`, `/v1` added when the path is empty).
    pub url: String,
    pub host: String,
    pub loopback: bool,
    /// Shown in Settings for a non-loopback host.
    pub warning: Option<String>,
}

pub fn is_loopback_host(host: &str) -> bool {
    let h = host.trim_start_matches('[').trim_end_matches(']');
    h.eq_ignore_ascii_case("localhost") || h.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Accept `http(s)://host[:port][/path]`; loopback only unless `allow_remote`.
pub fn check_base_url(raw: &str, allow_remote: bool) -> Result<UrlCheck> {
    let raw = raw.trim();
    let uri: ureq::http::Uri = raw.parse().with_context(|| format!("`{raw}` is not a URL"))?;
    let scheme = uri.scheme_str().unwrap_or_default().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        bail!("`{raw}`: only http:// or https:// model servers are supported");
    }
    let authority = uri.authority().with_context(|| format!("`{raw}` has no host"))?;
    if authority.as_str().contains('@') {
        bail!("`{raw}`: credentials in the URL are not allowed");
    }
    let host = authority.host().to_owned();
    if host.is_empty() {
        bail!("`{raw}` has no host");
    }
    if uri.query().is_some() || raw.contains('#') {
        bail!("`{raw}`: no query string or fragment, just the server's API root (…/v1)");
    }
    let loopback = is_loopback_host(&host);
    if !loopback && !allow_remote {
        bail!(
            "`{host}` is not this machine. Local models run on 127.0.0.1 / localhost; to use a model server on another \
             machine turn on \"Allow a model server on another machine\" (advanced) and read the warning."
        );
    }
    let mut path = uri.path().trim_end_matches('/').to_owned();
    if path.is_empty() {
        path = "/v1".into();
    }
    let port = authority.port_u16().map(|p| format!(":{p}")).unwrap_or_default();
    let host_fmt = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.clone() };
    let url = format!("{scheme}://{host_fmt}{port}{path}");
    let warning = (!loopback).then(|| {
        format!(
            "{host} is another machine: every prompt, and the code and project files the agents read, are sent to it{}. \
             Anyone who can reach that server can use it — keep it on a private network you control and never expose a \
             model server to the internet.",
            if scheme == "http" { " unencrypted (http)" } else { "" }
        )
    });
    Ok(UrlCheck { url, host, loopback, warning })
}

/// `http://host:port/v1` → `http://host:port` (Ollama's native API lives at the root).
pub fn host_root(base_url: &str) -> String {
    let t = base_url.trim_end_matches('/');
    t.strip_suffix("/v1").unwrap_or(t).to_owned()
}

// --------------------------------------------------------------------- binding

/// Per-thread provider binding (what [`crate::codex::agent::AgentSpec`] carries).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalBinding {
    pub base_url: String,
    pub kind: LocalKind,
    pub stream_idle_timeout_ms: u64,
}

impl LocalBinding {
    /// Dotted `thread/start` config overrides defining the [`PROVIDER_ID`] provider.
    pub fn thread_config(&self) -> Vec<(String, Value)> {
        let k = |f: &str| format!("model_providers.{PROVIDER_ID}.{f}");
        vec![
            (k("name"), json!(format!("Studio local ({})", self.kind.label()))),
            (k("base_url"), json!(self.base_url)),
            (k("wire_api"), json!("responses")),
            (k("stream_idle_timeout_ms"), json!(self.stream_idle_timeout_ms)),
            (k("request_max_retries"), json!(1)),
            (k("stream_max_retries"), json!(1)),
        ]
    }
}

// ----------------------------------------------------------------- model lists

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalModel {
    pub name: String,
    pub size_bytes: Option<u64>,
    pub family: Option<String>,
    pub parameter_size: Option<String>,
    pub quantization: Option<String>,
}

impl LocalModel {
    /// `llama3.2:3b · 3.2B · Q4_K_M · 2.0 GB`.
    pub fn label(&self) -> String {
        let mut parts = vec![self.name.clone()];
        parts.extend(self.parameter_size.clone());
        parts.extend(self.quantization.clone());
        if let Some(b) = self.size_bytes {
            parts.push(format!("{:.1} GB", b as f64 / 1e9));
        }
        parts.join(" · ")
    }
}

/// Ollama `GET /api/tags`: `{"models":[{"name", "size", "details":{family, parameter_size, quantization_level}}]}`.
pub fn parse_ollama_tags(v: &Value) -> Vec<LocalModel> {
    let mut out: Vec<LocalModel> = v["models"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|m| {
                    let name = m["name"].as_str().or_else(|| m["model"].as_str())?.trim().to_owned();
                    if name.is_empty() {
                        return None;
                    }
                    let d = &m["details"];
                    let s = |x: &Value| x.as_str().map(str::trim).filter(|t| !t.is_empty()).map(str::to_owned);
                    Some(LocalModel { name, size_bytes: m["size"].as_u64(), family: s(&d["family"]), parameter_size: s(&d["parameter_size"]), quantization: s(&d["quantization_level"]) })
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out.dedup_by(|a, b| a.name == b.name);
    out
}

/// OpenAI-compatible `GET /v1/models`: `{"data":[{"id": …}]}` (LM Studio, llama.cpp, vLLM, Ollama's /v1).
pub fn parse_openai_models(v: &Value) -> Vec<LocalModel> {
    let mut out: Vec<LocalModel> = v["data"]
        .as_array()
        .map(|a| a.iter().filter_map(|m| m["id"].as_str().map(str::trim).filter(|s| !s.is_empty()).map(|id| LocalModel { name: id.to_owned(), ..Default::default() })).collect())
        .unwrap_or_default();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out.dedup_by(|a, b| a.name == b.name);
    out
}

/// `0.13.4`, `v0.14.0-rc1` → (0, 13, 4) / (0, 14, 0).
pub fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let s = s.trim().trim_start_matches('v');
    let core = s.split(['-', '+', ' ']).next()?;
    let mut it = core.split('.').map(|p| p.parse::<u64>().ok());
    let a = it.next()??;
    let b = it.next().flatten().unwrap_or(0);
    let c = it.next().flatten().unwrap_or(0);
    Some((a, b, c))
}

/// Ollama version string → too old for Codex? (`0.0.0` = dev build, accepted like Codex does.)
pub fn ollama_too_old(version: &str) -> bool {
    match parse_version(version) {
        Some((0, 0, 0)) | None => false,
        Some(v) => v < OLLAMA_MIN_VERSION,
    }
}

// ------------------------------------------------------------------------ HTTP

fn agent(timeout: Duration, loopback: bool) -> ureq::Agent {
    let mut b = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .user_agent(concat!("gamedev-studio/", env!("CARGO_PKG_VERSION"), " (local models)"))
        .timeout_connect(Some(Duration::from_secs(3)))
        .timeout_global(Some(timeout))
        .tls_config(tls());
    if loopback {
        // never send a request for this machine through an HTTP(S)_PROXY
        b = b.proxy(None);
    }
    b.build().into()
}

fn tls() -> ureq::tls::TlsConfig {
    #[cfg(any(windows, target_os = "macos"))]
    {
        ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).root_certs(ureq::tls::RootCerts::PlatformVerifier).build()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::Rustls).root_certs(ureq::tls::RootCerts::WebPki).build()
    }
}

const MAX_BODY: u64 = 8 << 20;

fn get_json(agent: &ureq::Agent, url: &str) -> Result<(u16, Value)> {
    let mut resp = agent.get(url).call().map_err(|e| anyhow::anyhow!("GET {url}: {e}"))?;
    let status = resp.status().as_u16();
    let body = resp.body_mut().with_config().limit(MAX_BODY).read_to_vec().map_err(|e| anyhow::anyhow!("reading {url}: {e}"))?;
    Ok((status, serde_json::from_slice(&body).unwrap_or(Value::Null)))
}

/// What "Test connection" found.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProbeResult {
    pub url: String,
    pub models: Vec<LocalModel>,
    /// Ollama's `/api/version`.
    pub version: Option<String>,
    pub warning: Option<String>,
}

/// List the server's models (blocking; short timeouts). Ollama: `/api/tags` (+ `/api/version`),
/// others: `<base>/models`.
pub fn probe(cfg: &LocalModelsConfig) -> Result<ProbeResult> {
    let u = cfg.url()?;
    let a = agent(Duration::from_secs(8), u.loopback);
    let mut out = ProbeResult { url: u.url.clone(), warning: u.warning.clone(), ..Default::default() };
    match cfg.kind {
        LocalKind::Ollama => {
            let root = host_root(&u.url);
            let (st, v) = get_json(&a, &format!("{root}/api/tags")).with_context(|| format!("is Ollama running? (`ollama serve`, or start the Ollama app) — tried {root}"))?;
            if st != 200 {
                bail!("{root}/api/tags answered HTTP {st} — is this an Ollama server?");
            }
            out.models = parse_ollama_tags(&v);
            if let Ok((200, v)) = get_json(&a, &format!("{root}/api/version")) {
                out.version = v["version"].as_str().map(str::to_owned);
            }
        }
        LocalKind::LmStudio | LocalKind::Custom => {
            let url = format!("{}/models", u.url);
            let (st, v) = get_json(&a, &url).with_context(|| {
                if cfg.kind == LocalKind::LmStudio {
                    "is LM Studio's server running? (Developer tab → Start server, or `lms server start`)".to_owned()
                } else {
                    format!("no answer from {url}")
                }
            })?;
            if st != 200 {
                bail!("{url} answered HTTP {st}");
            }
            out.models = parse_openai_models(&v);
        }
    }
    Ok(out)
}

/// The Responses-API request of the tool-calling check.
pub fn tool_check_request(model: &str) -> Value {
    json!({
        "model": model,
        "input": "This is a connectivity test. Call the studio_ping tool with the word \"hello\". Do not answer with text.",
        "tools": [{
            "type": "function",
            "name": "studio_ping",
            "description": "Connectivity check: call it with the word you were given.",
            "parameters": {
                "type": "object",
                "properties": {"word": {"type": "string"}},
                "required": ["word"],
                "additionalProperties": false
            }
        }],
        "tool_choice": "auto",
        "stream": false,
        "max_output_tokens": 512
    })
}

/// Judge a `/v1/responses` answer to [`tool_check_request`].
pub fn evaluate_tool_response(status: u16, body: &Value, now: i64) -> ToolCheck {
    let fail = |responses_api: bool, detail: String| ToolCheck { ok: false, responses_api, checked_ms: now, detail };
    match status {
        200 => {}
        404 | 405 => {
            return fail(
                false,
                "the server has no /v1/responses endpoint — Codex needs the Responses API (Ollama 0.13.4+, a current LM Studio, or another Responses-compatible server)".into(),
            )
        }
        s => {
            let msg = body["error"]["message"].as_str().or_else(|| body["error"].as_str()).unwrap_or("");
            return fail(true, format!("HTTP {s}{}", if msg.is_empty() { String::new() } else { format!(": {}", msg.chars().take(200).collect::<String>()) }));
        }
    }
    let items = body["output"].as_array().cloned().unwrap_or_default();
    let call = items.iter().find(|i| i["type"] == "function_call");
    match call {
        None => {
            let text: String = items
                .iter()
                .flat_map(|i| i["content"].as_array().cloned().unwrap_or_default())
                .filter_map(|c| c["text"].as_str().map(str::to_owned))
                .collect::<Vec<_>>()
                .join(" ");
            fail(true, format!("answered with text instead of calling the tool ({}) — this model is not reliable for agent work", if text.trim().is_empty() { "empty answer".to_owned() } else { text.chars().take(80).collect() }))
        }
        Some(c) if c["name"] != "studio_ping" => fail(true, format!("called an unknown tool `{}`", c["name"].as_str().unwrap_or("?"))),
        Some(c) => {
            let args: Value = match &c["arguments"] {
                Value::String(s) => serde_json::from_str(s).unwrap_or(Value::Null),
                v => v.clone(),
            };
            if args["word"].as_str().is_some_and(|w| w.trim().eq_ignore_ascii_case("hello")) {
                ToolCheck { ok: true, responses_api: true, checked_ms: now, detail: "calls tools correctly through /v1/responses".into() }
            } else {
                fail(true, format!("called the tool with wrong arguments ({}) — expect mistakes in agent work", args.to_string().chars().take(80).collect::<String>()))
            }
        }
    }
}

/// Run the tool-calling check against `model` (blocking; local models can take a while to load).
pub fn tool_check(cfg: &LocalModelsConfig, model: &str) -> Result<ToolCheck> {
    let model = model.trim();
    if model.is_empty() {
        bail!("pick a model first");
    }
    let u = cfg.url()?;
    let a = agent(Duration::from_secs(240), u.loopback);
    let url = format!("{}/responses", u.url);
    let mut resp = a.post(&url).header("content-type", "application/json").send(tool_check_request(model).to_string()).map_err(|e| anyhow::anyhow!("POST {url}: {e}"))?;
    let status = resp.status().as_u16();
    let body = resp.body_mut().with_config().limit(MAX_BODY).read_to_vec().unwrap_or_default();
    Ok(evaluate_tool_response(status, &serde_json::from_slice(&body).unwrap_or(Value::Null), now_ms()))
}

// ---------------------------------------------------------------------- Doctor

/// Doctor verdict for the local model server (pure; `probe` is the result of [`probe`]).
pub fn doctor_outcome(cfg: &LocalModelsConfig, local_routes: usize, probe: Option<Result<ProbeResult, String>>) -> Outcome {
    if !cfg.enabled {
        return Outcome::skip("local models are off (Settings → Local models)");
    }
    let Some(p) = probe else { return Outcome::skip("not checked") };
    match p {
        Err(e) => Outcome::fail(
            format!("{} — {e}", cfg.effective_base_url()),
            match cfg.kind {
                LocalKind::Ollama => "Start Ollama (the app, or `ollama serve`) — it listens on 127.0.0.1:11434 by default; keep it that way.",
                LocalKind::LmStudio => "Start LM Studio's local server (Developer tab → Start server, or `lms server start`).",
                LocalKind::Custom => "Start your model server, or fix the URL in Settings → Local models.",
            },
        ),
        Ok(r) => {
            if cfg.kind == LocalKind::Ollama && r.version.as_deref().is_some_and(ollama_too_old) {
                let v = r.version.unwrap_or_default();
                let (a, b, c) = OLLAMA_MIN_VERSION;
                return Outcome::fail(format!("Ollama {v} is too old for Codex (needs {a}.{b}.{c}+ for the Responses API)"), "Update Ollama (ollama.com/download).");
            }
            if r.models.is_empty() {
                return Outcome::warn(
                    format!("{} is up but has no models", r.url),
                    match cfg.kind {
                        LocalKind::Ollama => format!("Download one, e.g. `ollama pull {}`.", LocalKind::Ollama.suggested_model()),
                        _ => "Download / load a model in the server first.".to_owned(),
                    },
                );
            }
            let wanted = cfg.default_model.as_deref();
            if let Some(m) = wanted {
                if !r.models.iter().any(|x| x.name == m) {
                    return Outcome::warn(format!("default local model `{m}` is not on the server ({} models there)", r.models.len()), "Pick another default in Settings → Local models, or download it.");
                }
            }
            let untested = wanted.map(|m| !cfg.checks.get(m).is_some_and(|c| c.ok)).unwrap_or(false);
            let detail = format!(
                "{}{} · {} model(s) · {} route(s) on local{}",
                r.url,
                r.version.map(|v| format!(" (Ollama {v})")).unwrap_or_default(),
                r.models.len(),
                local_routes,
                r.warning.map(|_| " · remote host").unwrap_or_default()
            );
            if untested {
                Outcome::warn(detail, "Run \"Check tool calling\" for the default local model — small models often can't drive agent tools.")
            } else {
                Outcome::pass(detail)
            }
        }
    }
}

/// Doctor check (runs the probe on a blocking thread).
pub async fn doctor_check(cfg: LocalModelsConfig, local_routes: usize) -> Outcome {
    if !cfg.enabled {
        return doctor_outcome(&cfg, local_routes, None);
    }
    let c2 = cfg.clone();
    let r = tokio::task::spawn_blocking(move || probe(&c2).map_err(|e| format!("{e:#}"))).await.unwrap_or_else(|e| Err(e.to_string()));
    doctor_outcome(&cfg, local_routes, Some(r))
}

/// How many machine routes point at the local server.
pub fn local_route_count(cfg: &crate::config::StudioConfig) -> usize {
    cfg.codex.routes.values().filter(|c| c.provider.as_deref() == Some(LOCAL)).count()
}

// ----------------------------------------------------------------------- usage

pub(crate) const LOCAL_USAGE_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS local_usage (
    thread_id TEXT PRIMARY KEY, idea_id TEXT, task_id TEXT, role TEXT NOT NULL, model TEXT, updated_ms INTEGER NOT NULL,
    input INTEGER NOT NULL DEFAULT 0, output INTEGER NOT NULL DEFAULT 0, total INTEGER NOT NULL DEFAULT 0
)";

fn thread_key(thread_id: &str) -> String {
    format!("local-thread:{thread_id}")
}

/// Remember that `thread_id` runs on the local server (called right after `thread/start`).
pub fn mark_thread(db: &Db, thread_id: &str, model: Option<&str>) -> Result<()> {
    if thread_id.is_empty() {
        return Ok(());
    }
    db.meta_set(&thread_key(thread_id), model.unwrap_or(""))
}

pub fn is_local_thread(db: &Db, thread_id: &str) -> bool {
    !thread_id.is_empty() && db.meta_get(&thread_key(thread_id)).ok().flatten().is_some()
}

/// Upsert a local thread's cumulative usage (never shrinks; separate from the cloud tables).
pub fn record_usage(db: &Db, thread_id: &str, idea: Option<&str>, task: Option<&str>, role: Role, u: &ThreadTokenUsage) -> Result<()> {
    let model = db.meta_get(&thread_key(thread_id))?.filter(|m| !m.is_empty());
    let t = &u.total;
    db.with(|c| {
        c.execute(LOCAL_USAGE_SCHEMA, [])?;
        c.execute(
            "INSERT INTO local_usage(thread_id,idea_id,task_id,role,model,updated_ms,input,output,total) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)
             ON CONFLICT(thread_id) DO UPDATE SET updated_ms=excluded.updated_ms,
               input=MAX(input,excluded.input), output=MAX(output,excluded.output), total=MAX(total,excluded.total)",
            params![thread_id, idea, task, role.dir(), model, now_ms(), t.input_tokens, t.output_tokens, t.total_tokens],
        )
        .map(|_| ())
    })
}

/// Local totals since `since_ms` (all when `None`): threads, input, output, total, per model.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalTotals {
    pub threads: usize,
    pub input: i64,
    pub output: i64,
    pub total: i64,
    pub by_model: Vec<(String, i64)>,
}

pub fn totals(db: &Db, since_ms: Option<i64>) -> Result<LocalTotals> {
    let rows: Vec<(String, i64, i64, i64)> = db.with(|c| {
        c.execute(LOCAL_USAGE_SCHEMA, [])?;
        let mut st = c.prepare("SELECT COALESCE(model,''),input,output,total FROM local_usage WHERE updated_ms>=?1")?;
        let r = st.query_map([since_ms.unwrap_or(0)], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        r.collect()
    })?;
    let mut out = LocalTotals { threads: rows.len(), ..Default::default() };
    let mut per: BTreeMap<String, i64> = BTreeMap::new();
    for (m, i, o, t) in rows {
        out.input += i;
        out.output += o;
        out.total += t;
        *per.entry(if m.is_empty() { "(default)".into() } else { m }).or_default() += t;
    }
    let mut v: Vec<(String, i64)> = per.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    out.by_model = v;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codex::protocol::TokenUsageBreakdown;

    #[test]
    fn urls_are_loopback_by_default() {
        let u = check_base_url("http://127.0.0.1:11434", false).unwrap();
        assert_eq!(u.url, "http://127.0.0.1:11434/v1", "empty path gets /v1");
        assert!(u.loopback && u.warning.is_none());
        assert_eq!(check_base_url("http://localhost:1234/v1/", false).unwrap().url, "http://localhost:1234/v1");
        assert!(check_base_url("http://[::1]:8080/v1", false).unwrap().loopback);
        assert!(check_base_url("http://127.0.0.2:9/v1", false).unwrap().loopback, "all of 127.0.0.0/8");

        let e = check_base_url("http://192.168.1.20:11434/v1", false).unwrap_err().to_string();
        assert!(e.contains("not this machine") && e.contains("advanced"), "{e}");
        let e = check_base_url("http://0.0.0.0:11434", false).unwrap_err().to_string();
        assert!(e.contains("not this machine"), "0.0.0.0 is not a loopback client target: {e}");

        let r = check_base_url("http://gpu-box.lan:11434/v1", true).unwrap();
        assert!(!r.loopback);
        let w = r.warning.unwrap();
        assert!(w.contains("gpu-box.lan") && w.contains("unencrypted") && w.contains("never expose"), "{w}");
        assert!(!check_base_url("https://gpu-box.lan/v1", true).unwrap().warning.unwrap().contains("unencrypted"));

        for bad in ["ftp://127.0.0.1/v1", "http://user:pw@127.0.0.1/v1", "http://127.0.0.1/v1?x=1", "http://127.0.0.1/v1#a", "not a url", "http:///v1"] {
            assert!(check_base_url(bad, true).is_err(), "{bad}");
        }
        assert_eq!(host_root("http://127.0.0.1:11434/v1/"), "http://127.0.0.1:11434");
        assert_eq!(host_root("http://127.0.0.1:11434"), "http://127.0.0.1:11434");
    }

    #[test]
    fn config_validation_and_binding() {
        let mut c = LocalModelsConfig::default();
        c.validate().unwrap();
        assert_eq!(c.effective_base_url(), "http://127.0.0.1:11434/v1");
        assert!(c.binding_for(Some(LOCAL)).is_none(), "disabled → no binding");
        c.enabled = true;
        let b = c.binding_for(Some(LOCAL)).unwrap();
        assert_eq!(b.base_url, "http://127.0.0.1:11434/v1");
        assert!(c.binding_for(Some(CLOUD)).is_none() && c.binding_for(None).is_none());
        c.kind = LocalKind::LmStudio;
        assert_eq!(c.binding_for(Some(LOCAL)).unwrap().base_url, "http://127.0.0.1:1234/v1");

        c.base_url = "http://10.0.0.5:11434/v1".into();
        assert!(c.validate().is_err(), "remote host needs the advanced switch");
        assert!(c.binding_for(Some(LOCAL)).is_none(), "an invalid URL never binds");
        c.allow_remote_host = true;
        c.validate().unwrap();
        assert_eq!(c.binding_for(Some(LOCAL)).unwrap().base_url, "http://10.0.0.5:11434/v1");
        c.stream_idle_timeout_ms = 5;
        assert!(c.validate().is_err());
    }

    #[test]
    fn thread_config_defines_a_responses_provider() {
        let b = LocalBinding { base_url: "http://127.0.0.1:11434/v1".into(), kind: LocalKind::Ollama, stream_idle_timeout_ms: 600_000 };
        let cfg: BTreeMap<String, Value> = b.thread_config().into_iter().collect();
        assert_eq!(cfg["model_providers.studio-local.base_url"], "http://127.0.0.1:11434/v1");
        assert_eq!(cfg["model_providers.studio-local.wire_api"], "responses", "Codex 0.177 removed the chat wire API");
        assert_eq!(cfg["model_providers.studio-local.name"], "Studio local (Ollama)");
        assert_eq!(cfg["model_providers.studio-local.stream_idle_timeout_ms"], 600_000);
        assert!(!cfg.keys().any(|k| k.contains("env_key") || k.contains("bearer")), "no credentials for a local server");
        assert!(!["ollama", "lmstudio", "openai"].contains(&PROVIDER_ID), "built-in provider ids are reserved in Codex");
    }

    #[test]
    fn parses_model_lists() {
        let tags: Value = serde_json::from_str(include_str!("../tests/fixtures/local_models/ollama-tags.json")).unwrap();
        let m = parse_ollama_tags(&tags);
        assert_eq!(m.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), vec!["gpt-oss:20b", "llama3.2:3b", "qwen2.5-coder:7b"]);
        let g = m.iter().find(|x| x.name == "gpt-oss:20b").unwrap();
        assert_eq!(g.parameter_size.as_deref(), Some("20.9B"));
        assert_eq!(g.quantization.as_deref(), Some("MXFP4"));
        assert_eq!(g.size_bytes, Some(13_780_173_839));
        assert_eq!(g.label(), "gpt-oss:20b · 20.9B · MXFP4 · 13.8 GB");

        let oa: Value = serde_json::from_str(include_str!("../tests/fixtures/local_models/openai-models.json")).unwrap();
        assert_eq!(parse_openai_models(&oa).iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), vec!["openai/gpt-oss-20b", "qwen/qwen3-coder-30b"]);
        assert!(parse_ollama_tags(&json!({})).is_empty() && parse_openai_models(&json!({"data": "x"})).is_empty());
    }

    #[test]
    fn ollama_versions() {
        assert_eq!(parse_version("v0.13.4"), Some((0, 13, 4)));
        assert_eq!(parse_version("0.14.0-rc1"), Some((0, 14, 0)));
        assert!(ollama_too_old("0.12.11") && ollama_too_old("0.13.3"));
        assert!(!ollama_too_old("0.13.4") && !ollama_too_old("1.0") && !ollama_too_old("0.0.0") && !ollama_too_old("dev"));
    }

    #[test]
    fn tool_call_check_verdicts() {
        let ok: Value = serde_json::from_str(include_str!("../tests/fixtures/local_models/responses-function-call.json")).unwrap();
        let c = evaluate_tool_response(200, &ok, 7);
        assert!(c.ok && c.responses_api && c.checked_ms == 7, "{c:?}");

        let text = json!({"output": [{"type": "message", "content": [{"type": "output_text", "text": "Hello! How can I help?"}]}]});
        let c = evaluate_tool_response(200, &text, 1);
        assert!(!c.ok && c.responses_api && c.detail.contains("instead of calling the tool") && c.detail.contains("Hello"), "{c:?}");

        let wrong = json!({"output": [{"type": "function_call", "name": "studio_ping", "arguments": "{\"word\":\"bye\"}"}]});
        assert!(evaluate_tool_response(200, &wrong, 1).detail.contains("wrong arguments"));
        let other = json!({"output": [{"type": "function_call", "name": "rm", "arguments": "{}"}]});
        assert!(evaluate_tool_response(200, &other, 1).detail.contains("unknown tool"));

        let c = evaluate_tool_response(404, &Value::Null, 1);
        assert!(!c.responses_api && c.detail.contains("/v1/responses"), "{c:?}");
        let c = evaluate_tool_response(400, &json!({"error": {"message": "model 'x' not found"}}), 1);
        assert!(c.responses_api && c.detail.contains("not found"), "{c:?}");

        let req = tool_check_request("gpt-oss:20b");
        assert_eq!(req["tools"][0]["name"], "studio_ping");
        assert_eq!(req["stream"], false);
    }

    #[test]
    fn doctor_verdicts() {
        use crate::doctor::Status;
        let mut c = LocalModelsConfig::default();
        assert_eq!(doctor_outcome(&c, 0, None).status, Status::Skip);
        c.enabled = true;
        let r = doctor_outcome(&c, 1, Some(Err("connection refused".into())));
        assert_eq!(r.status, Status::Fail);
        assert!(r.fix.unwrap().contains("127.0.0.1:11434"));
        let models = vec![LocalModel { name: "gpt-oss:20b".into(), ..Default::default() }];
        let old = doctor_outcome(&c, 1, Some(Ok(ProbeResult { url: "u".into(), models: models.clone(), version: Some("0.12.0".into()), warning: None })));
        assert_eq!(old.status, Status::Fail);
        assert!(old.detail.contains("too old"));
        let empty = doctor_outcome(&c, 1, Some(Ok(ProbeResult { url: "u".into(), ..Default::default() })));
        assert_eq!(empty.status, Status::Warn);
        c.default_model = Some("gpt-oss:20b".into());
        let ok = ProbeResult { url: "u".into(), models, version: Some("0.13.5".into()), warning: None };
        assert_eq!(doctor_outcome(&c, 2, Some(Ok(ok.clone()))).status, Status::Warn, "default model not tool-checked yet");
        c.checks.insert("gpt-oss:20b".into(), ToolCheck { ok: true, responses_api: true, checked_ms: 1, detail: String::new() });
        let pass = doctor_outcome(&c, 2, Some(Ok(ok)));
        assert_eq!(pass.status, Status::Pass);
        assert!(pass.detail.contains("2 route(s)"), "{}", pass.detail);
    }

    fn usage(input: i64, output: i64) -> ThreadTokenUsage {
        let b = TokenUsageBreakdown { input_tokens: input, cached_input_tokens: 0, output_tokens: output, reasoning_output_tokens: 0, total_tokens: input + output };
        ThreadTokenUsage { total: b.clone(), last: b, model_context_window: None }
    }

    #[test]
    fn local_usage_is_separate_and_never_shrinks() {
        let tmp = tempfile::tempdir().unwrap();
        let db = Db::open(&tmp.path().join("s.db")).unwrap();
        assert!(!is_local_thread(&db, "t1") && !is_local_thread(&db, ""));
        mark_thread(&db, "t1", Some("gpt-oss:20b")).unwrap();
        mark_thread(&db, "t2", None).unwrap();
        assert!(is_local_thread(&db, "t1") && is_local_thread(&db, "t2"));
        record_usage(&db, "t1", Some("idea-1"), None, Role::QaTelemetry, &usage(100, 20)).unwrap();
        record_usage(&db, "t1", Some("idea-1"), None, Role::QaTelemetry, &usage(90, 10)).unwrap();
        record_usage(&db, "t2", None, None, Role::IdeationGeneralist, &usage(5, 5)).unwrap();
        let t = totals(&db, None).unwrap();
        assert_eq!((t.threads, t.input, t.output, t.total), (2, 105, 25, 130));
        assert_eq!(t.by_model, vec![("gpt-oss:20b".to_owned(), 120), ("(default)".to_owned(), 10)]);
        let cloud = crate::usage::threads(&db, None).unwrap();
        assert!(cloud.is_empty(), "local threads never land in the cloud usage table");
    }
}
