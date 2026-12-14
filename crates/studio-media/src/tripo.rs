//! Tripo 3D (image → 3D model) API v3 client, built on [`crate::genapi`].
//!
//! Verified against the official docs (developers.tripo3d.ai, 2026-12-11):
//! * `POST https://openapi.tripo3d.ai/v3/files` (multipart `file`, JPEG/PNG ≤ 20 MB) →
//!   `{code:0, data:{file_token}}`;
//! * `POST /v3/generation/image-to-model` `{input, model, face_limit?, texture, pbr,
//!   texture_quality, geometry_quality, auto_size, quad, smart_low_poly, orientation, …}` →
//!   `{code:0, data:{task_id}}`;
//! * `GET /v3/tasks/{task_id}` → `{code:0, data:{status: queued|running|success|failed|cancelled,
//!   progress, output:{model_url, rendered_image_url}, credits_consumed, cost_amount, …}}`;
//! * errors: `{code, message, suggestion}` (live 401 bodies are test fixtures).
//!
//! `Authorization: Bearer <TRIPO_API_KEY>` only ever goes to `openapi.tripo3d.ai` (exact host,
//! no redirects); result files are short-lived signed URLs downloaded **without** auth from
//! `tripo3d.ai` or the exact v3 result host. Neither is an additional API origin.

use crate::genapi::{self, ApiClient, ApiResponse, Auth};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;
use std::time::{Duration, Instant};

pub const BASE: &str = "https://openapi.tripo3d.ai/v3";
pub const KEY_ENV: &str = "TRIPO_API_KEY";
/// Recommended H-series model (docs: "latest, best quality").
pub const DEFAULT_MODEL: &str = "v3.1-20260211";
pub const MODELS: &[&str] = &["v3.1-20260211", "v3.0-20250812"];
pub const TERMS_URL: &str = "https://developers.tripo3d.ai/en/terms";
/// Domain result downloads must come from (signed CDN URLs, no auth header).
pub const DOWNLOAD_DOMAIN: &str = "tripo3d.ai";

fn result_host(host: &str) -> bool {
    genapi::host_within(host, DOWNLOAD_DOMAIN) || host.eq_ignore_ascii_case("openapi-dl.data.tripo3d.com")
}
pub const MAX_IMAGE_BYTES: usize = 20 << 20;
/// Cap for a downloaded model (8K PBR textures can be large).
pub const MAX_MODEL_BYTES: u64 = 300 << 20;

/// Options for `POST /v3/generation/image-to-model` (H series).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ImageToModel {
    pub model: String,
    /// Max faces; `None` = adaptive topology.
    pub face_limit: Option<u32>,
    pub texture: bool,
    pub pbr: bool,
    /// fast | standard | detailed | extreme
    pub texture_quality: String,
    /// standard | detailed
    pub geometry_quality: String,
    /// Scale to real-world metres.
    pub auto_size: bool,
    pub quad: bool,
    pub smart_low_poly: bool,
    /// default | align_image
    pub orientation: String,
    pub enable_image_autofix: bool,
    pub model_seed: Option<i64>,
    pub texture_seed: Option<i64>,
}

impl Default for ImageToModel {
    fn default() -> Self {
        Self {
            model: DEFAULT_MODEL.into(),
            face_limit: None,
            texture: true,
            pbr: true,
            texture_quality: "standard".into(),
            geometry_quality: "standard".into(),
            auto_size: true,
            quad: false,
            smart_low_poly: false,
            orientation: "default".into(),
            enable_image_autofix: false,
            model_seed: None,
            texture_seed: None,
        }
    }
}

impl ImageToModel {
    /// Check the documented limits before spending a request.
    pub fn validate(&self) -> Result<()> {
        if !MODELS.contains(&self.model.as_str()) {
            bail!("model must be one of {MODELS:?} (v2.5 was retired on 2026-12-01)");
        }
        if !["fast", "standard", "detailed", "extreme"].contains(&self.texture_quality.as_str()) {
            bail!("textureQuality must be fast|standard|detailed|extreme");
        }
        if !["standard", "detailed"].contains(&self.geometry_quality.as_str()) {
            bail!("geometryQuality must be standard|detailed");
        }
        if !["default", "align_image"].contains(&self.orientation.as_str()) {
            bail!("orientation must be default|align_image");
        }
        if let Some(f) = self.face_limit {
            let (lo, hi) = if self.smart_low_poly {
                (500, if self.quad { 10_000 } else { 20_000 })
            } else if self.quad {
                (100, 150_000)
            } else if self.model.starts_with("v3.1") {
                (100, if self.geometry_quality == "detailed" { 2_000_000 } else { 1_500_000 })
            } else {
                (100, if self.geometry_quality == "detailed" { 2_000_000 } else { 1_000_000 })
            };
            if f < lo || f > hi {
                bail!("faceLimit {f} is outside {lo}..={hi} for these options");
            }
        }
        Ok(())
    }

    /// Request body for a given `input` (a `file_token`, a public URL or an image `task_id`).
    pub fn body(&self, input: &str) -> Result<Value> {
        self.validate()?;
        if input.trim().is_empty() {
            bail!("image input is empty");
        }
        let mut v = json!({
            "input": input,
            "model": self.model,
            "texture": self.texture || self.pbr,
            "pbr": self.pbr,
            "texture_quality": self.texture_quality,
            "geometry_quality": self.geometry_quality,
            "auto_size": self.auto_size,
            "orientation": self.orientation,
            "enable_image_autofix": self.enable_image_autofix,
        });
        if self.quad {
            v["quad"] = json!(true);
        }
        if self.smart_low_poly {
            v["smart_low_poly"] = json!(true);
        }
        if let Some(f) = self.face_limit {
            v["face_limit"] = json!(f);
        }
        if let Some(s) = self.model_seed {
            v["model_seed"] = json!(s);
        }
        if let Some(s) = self.texture_seed {
            v["texture_seed"] = json!(s);
        }
        Ok(v)
    }

    /// Output container: quad meshes are FBX, everything else GLB (docs).
    pub fn output_ext(&self) -> &'static str {
        if self.quad {
            "fbx"
        } else {
            "glb"
        }
    }
}

/// Async task state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskStatus {
    Queued,
    Running,
    Success,
    Failed,
    Cancelled,
    /// Any other value (`unknown`, legacy `banned`/`expired`, …).
    Other(String),
}

impl TaskStatus {
    pub fn parse(s: &str) -> Self {
        match s {
            "queued" => Self::Queued,
            "running" => Self::Running,
            "success" => Self::Success,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            o => Self::Other(o.to_owned()),
        }
    }

    /// Legacy `banned` / `expired` are terminal too; `unknown` is not (bounded wait).
    pub fn is_terminal(&self) -> bool {
        match self {
            Self::Success | Self::Failed | Self::Cancelled => true,
            Self::Other(o) => o == "banned" || o == "expired",
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskInfo {
    pub task_id: String,
    pub status: TaskStatus,
    pub progress: u32,
    pub model_url: Option<String>,
    pub rendered_image_url: Option<String>,
    pub error_code: Option<i64>,
    pub error_message: Option<String>,
    pub credits_consumed: Option<f64>,
    /// USD, e.g. `"0.30"`.
    pub cost_amount: Option<String>,
    pub files_expired: bool,
}

impl TaskInfo {
    pub fn cost_usd(&self) -> Option<f64> {
        self.cost_amount.as_deref().and_then(|s| s.parse().ok()).or(self.credits_consumed.map(|c| c / 100.0))
    }
}

fn data(v: &Value) -> Result<&Value> {
    let code = v.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code != 0 {
        bail!("Tripo error {code}: {}", v.get("message").and_then(Value::as_str).unwrap_or("unknown"));
    }
    v.get("data").context("Tripo response has no `data`")
}

pub fn parse_upload(v: &Value) -> Result<String> {
    Ok(data(v)?.get("file_token").and_then(Value::as_str).context("upload response has no file_token")?.to_owned())
}

pub fn parse_create(v: &Value) -> Result<String> {
    Ok(data(v)?.get("task_id").and_then(Value::as_str).context("create response has no task_id")?.to_owned())
}

pub fn parse_task(v: &Value) -> Result<TaskInfo> {
    let d = data(v)?;
    let s = |k: &str| d.get(k).and_then(Value::as_str).map(str::to_owned);
    let out = d.get("output");
    let o = |k: &str| out.and_then(|o| o.get(k)).and_then(Value::as_str).map(str::to_owned);
    Ok(TaskInfo {
        task_id: s("task_id").context("task has no task_id")?,
        status: TaskStatus::parse(d.get("status").and_then(Value::as_str).unwrap_or("unknown")),
        progress: d.get("progress").and_then(Value::as_u64).unwrap_or(0).min(100) as u32,
        model_url: o("model_url"),
        rendered_image_url: o("rendered_image_url"),
        error_code: d.get("error_code").and_then(Value::as_i64),
        error_message: s("error_message"),
        credits_consumed: d.get("credits_consumed").and_then(Value::as_f64),
        cost_amount: s("cost_amount"),
        files_expired: d.get("files_expired").and_then(Value::as_bool).unwrap_or(false),
    })
}

/// Readable error from a Tripo error body (`{code, message, suggestion}`), secrets scrubbed.
pub fn error_message(r: &ApiResponse, secret: &str) -> String {
    let v: Option<Value> = serde_json::from_slice(&r.body).ok();
    let code = v.as_ref().and_then(|v| v.get("code")).and_then(Value::as_i64);
    let msg = v.as_ref().and_then(|v| v.get("message")).and_then(Value::as_str).map(str::to_owned).unwrap_or_else(|| String::from_utf8_lossy(&r.body[..r.body.len().min(300)]).into_owned());
    let hint = match code {
        Some(2) | Some(1002) => " — check TRIPO_API_KEY in Settings → API keys (a Tripo API key from the Tripo console)",
        Some(2010) => " — insufficient Tripo balance; top up in the Tripo console",
        Some(2008) => " — the image was rejected by Tripo's content policy",
        Some(1007) | Some(2000) => " — rate or concurrency limit; wait and retry (not retried automatically)",
        Some(2015) => " — model version retired; use v3.1-20260211",
        Some(2004) | Some(2003) => " — unsupported or empty image (PNG/JPEG/WebP, ≤ 20 MB)",
        _ => "",
    };
    let code_s = code.map(|c| format!(" (code {c})")).unwrap_or_default();
    genapi::redact(&format!("Tripo HTTP {}{code_s}: {msg}{hint}", r.status), secret)
}

/// Image bytes ready for `POST /files`: PNG/JPEG pass through, anything else is re-encoded as PNG.
pub fn upload_payload(path: &Path) -> Result<(Vec<u8>, &'static str, String)> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    if bytes.len() > MAX_IMAGE_BYTES {
        bail!("{} is {} MB; Tripo accepts images up to 20 MB", path.display(), bytes.len() >> 20);
    }
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("image");
    let safe: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Ok((bytes, "image/png", format!("{safe}.png")));
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Ok((bytes, "image/jpeg", format!("{safe}.jpg")));
    }
    let img = image::load_from_memory(&bytes).with_context(|| format!("{} is not a readable image", path.display()))?;
    let mut png = std::io::Cursor::new(Vec::new());
    img.write_to(&mut png, image::ImageFormat::Png)?;
    Ok((png.into_inner(), "image/png", format!("{safe}.png")))
}

/// Blocking client (call from `spawn_blocking`).
pub struct TripoClient {
    api: ApiClient,
    key: String,
}

impl TripoClient {
    pub fn new(key: String) -> Self {
        Self { api: ApiClient::new(MAX_MODEL_BYTES, Duration::from_secs(300)), key }
    }

    fn auth(&self) -> Auth<'_> {
        Auth::Bearer(&self.key)
    }

    fn ok_json(&self, r: ApiResponse) -> Result<Value> {
        if !r.ok() {
            bail!("{}", error_message(&r, &self.key));
        }
        r.json()
    }

    pub fn upload_image(&self, path: &Path) -> Result<String> {
        let (bytes, ct, name) = upload_payload(path)?;
        let r = self.api.post_file(&format!("{BASE}/files"), &self.auth(), "file", &name, ct, &bytes)?;
        parse_upload(&self.ok_json(r)?)
    }

    pub fn create_image_to_model(&self, input: &str, opts: &ImageToModel) -> Result<String> {
        let body = opts.body(input)?;
        let r = self.api.post_json(&format!("{BASE}/generation/image-to-model"), &self.auth(), &body, "application/json")?;
        parse_create(&self.ok_json(r)?)
    }

    pub fn task(&self, task_id: &str) -> Result<TaskInfo> {
        if task_id.is_empty() || !task_id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            bail!("bad task id `{task_id}`");
        }
        let r = self.api.get(&format!("{BASE}/tasks/{task_id}"), &self.auth())?;
        parse_task(&self.ok_json(r)?)
    }

    /// Poll until terminal (or `timeout`), reporting `(status, progress)` changes.
    pub fn wait(&self, task_id: &str, timeout: Duration, interval: Duration, mut on_progress: impl FnMut(&TaskInfo)) -> Result<TaskInfo> {
        let start = Instant::now();
        let mut last: Option<(TaskStatus, u32)> = None;
        loop {
            let t = self.task(task_id)?;
            if last.as_ref() != Some(&(t.status.clone(), t.progress)) {
                on_progress(&t);
                last = Some((t.status.clone(), t.progress));
            }
            if t.status.is_terminal() {
                return Ok(t);
            }
            if start.elapsed() > timeout {
                bail!("Tripo task {task_id} still {:?} after {}s — check it later (it keeps running; outputs are kept 7 days)", t.status, timeout.as_secs());
            }
            std::thread::sleep(interval);
        }
    }

    /// Download a result URL (signed, unauthenticated) to `dest`.
    pub fn download(&self, url: &str, dest: &Path) -> Result<u64> {
        let r = self.api.download(url, result_host)?;
        if !r.ok() {
            bail!("downloading the Tripo result failed: HTTP {}", r.status);
        }
        if let Some(d) = dest.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(dest, &r.body)?;
        Ok(r.body.len() as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v3_downloads_do_not_expand_api_authority() {
        let asset = "https://openapi-dl.data.tripo3d.com/path/model.glb?signature=test";
        assert!(genapi::check_download_url(asset, result_host).is_ok());
        assert!(genapi::check_api_url(asset).is_err());
        for unsafe_url in [
            "http://openapi-dl.data.tripo3d.com/m.glb",
            "https://openapi-dl.data.tripo3d.com:8443/m.glb",
            "https://openapi-dl.data.tripo3d.com.example.org/m.glb",
            "https://other.data.tripo3d.com/m.glb",
            "https://tripo3d.com/m.glb",
        ] {
            assert!(genapi::check_download_url(unsafe_url, result_host).is_err());
        }
    }

    #[test]
    fn body_and_validation() {
        let o = ImageToModel { face_limit: Some(20_000), ..Default::default() };
        let b = o.body("file_abc123").unwrap();
        assert_eq!(b["input"], "file_abc123");
        assert_eq!(b["model"], DEFAULT_MODEL);
        assert_eq!(b["face_limit"], 20_000);
        assert_eq!(b["pbr"], true);
        assert_eq!(b["texture"], true);
        assert!(b.get("quad").is_none() && b.get("smart_low_poly").is_none());
        // pbr forces texture on (docs)
        let o = ImageToModel { texture: false, pbr: true, ..Default::default() };
        assert_eq!(o.body("x").unwrap()["texture"], true);
        // documented limits
        assert!(ImageToModel { face_limit: Some(30_000), smart_low_poly: true, ..Default::default() }.validate().is_err());
        assert!(ImageToModel { face_limit: Some(8_000), smart_low_poly: true, ..Default::default() }.validate().is_ok());
        assert!(ImageToModel { face_limit: Some(200_000), quad: true, ..Default::default() }.validate().is_err());
        assert!(ImageToModel { model: "v2.5-20250123".into(), ..Default::default() }.validate().is_err());
        assert!(ImageToModel { texture_quality: "ultra".into(), ..Default::default() }.validate().is_err());
        assert!(o.body(" ").is_err());
        assert_eq!(ImageToModel { quad: true, ..Default::default() }.output_ext(), "fbx");
        assert_eq!(ImageToModel::default().output_ext(), "glb");
    }

    #[test]
    fn task_parsing_from_documented_response() {
        let v: Value = serde_json::from_str(include_str!("../tests/fixtures/genapi/tripo-task-success.json")).unwrap();
        let t = parse_task(&v).unwrap();
        assert_eq!(t.status, TaskStatus::Success);
        assert!(t.status.is_terminal());
        assert_eq!(t.progress, 100);
        assert_eq!(t.model_url.as_deref(), Some("https://cdn.tripo3d.ai/output/model_pbr.glb"));
        assert_eq!(t.cost_usd(), Some(0.30));
        assert!(genapi::check_download_url(t.model_url.as_deref().unwrap(), result_host).is_ok());
        assert_eq!(parse_create(&json!({"code":0,"data":{"task_id":"t-1"}})).unwrap(), "t-1");
        assert_eq!(parse_upload(&json!({"code":0,"data":{"file_token":"file_abc123"}})).unwrap(), "file_abc123");
        assert!(parse_create(&json!({"code":2010,"message":"Insufficient balance"})).unwrap_err().to_string().contains("2010"));
        let running = parse_task(&json!({"code":0,"data":{"task_id":"t","status":"running","progress":42}})).unwrap();
        assert_eq!(running.status, TaskStatus::Running);
        assert!(!running.status.is_terminal());
        assert!(TaskStatus::parse("expired").is_terminal() && !TaskStatus::parse("unknown").is_terminal());
    }

    /// Bodies captured live (2026-12-11) from unauthenticated / bad-key requests to openapi.tripo3d.ai.
    #[test]
    fn errors_from_live_responses() {
        let r = |status: u16, body: &str| ApiResponse { status, content_type: "application/json".into(), body: body.as_bytes().to_vec(), request_id: None };
        let m = error_message(&r(401, include_str!("../tests/fixtures/genapi/tripo-401-missing.json")), "tsk_secret");
        assert!(m.contains("HTTP 401") && m.contains("Authentication required") && m.contains("TRIPO_API_KEY"), "{m}");
        let m = error_message(&r(401, include_str!("../tests/fixtures/genapi/tripo-401-invalid.json")), "tsk_secret");
        assert!(m.contains("Invalid API key"), "{m}");
        let m = error_message(&r(403, r#"{"code":2010,"message":"Insufficient balance"}"#), "k");
        assert!(m.contains("top up"), "{m}");
        let m = error_message(&r(400, r#"{"code":1004,"message":"bad tsk_secret here"}"#), "tsk_secret");
        assert!(!m.contains("tsk_secret"), "{m}");
    }

    #[test]
    fn upload_payload_formats() {
        let d = tempfile::tempdir().unwrap();
        let png = d.path().join("ref image.png");
        image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 255])).save(&png).unwrap();
        let (b, ct, name) = upload_payload(&png).unwrap();
        assert!(b.starts_with(b"\x89PNG") && ct == "image/png" && name == "ref_image.png");
        let bmp = d.path().join("x.bmp");
        image::RgbImage::from_pixel(4, 4, image::Rgb([1, 2, 3])).save(&bmp).unwrap();
        let (b, ct, name) = upload_payload(&bmp).unwrap();
        assert!(b.starts_with(b"\x89PNG") && ct == "image/png" && name == "x.png", "re-encoded");
    }

    /// Live: needs TRIPO_API_KEY and spends credits. `cargo test -p studio-media tripo_live -- --ignored`
    #[test]
    #[ignore]
    fn tripo_live() {
        let key = genapi::api_key(KEY_ENV).unwrap();
        let c = TripoClient::new(key);
        let d = tempfile::tempdir().unwrap();
        let img = d.path().join("cube.png");
        let mut im = image::RgbaImage::from_pixel(512, 512, image::Rgba([255, 255, 255, 255]));
        for y in 128..384 {
            for x in 128..384 {
                im.put_pixel(x, y, image::Rgba([200, 60, 40, 255]));
            }
        }
        im.save(&img).unwrap();
        let tok = c.upload_image(&img).unwrap();
        let opts = ImageToModel { face_limit: Some(5_000), smart_low_poly: true, texture_quality: "standard".into(), ..Default::default() };
        let id = c.create_image_to_model(&tok, &opts).unwrap();
        let t = c.wait(&id, Duration::from_secs(900), Duration::from_secs(5), |t| eprintln!("{:?} {}%", t.status, t.progress)).unwrap();
        assert_eq!(t.status, TaskStatus::Success, "{t:?}");
        let n = c.download(t.model_url.as_deref().unwrap(), &d.path().join("m.glb")).unwrap();
        assert!(n > 1000);
    }
}
