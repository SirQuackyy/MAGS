//! OpenAI image **edits** with reference images (`POST https://api.openai.com/v1/images/edits`).
//!
//! Used for sprite frame animation: the base sprite goes in as a reference so the generated
//! frames keep the character's design. Shape checked against the official API reference
//! (developers.openai.com/api/reference/resources/images/methods/edit, 2026-12-12): JSON body
//! `{model, prompt, images: [{image_url: <https or base64 data URL>}] (1..16), n (1..10), size,
//! quality, background, output_format}`; GPT Image models answer with `data[].b64_json` exactly
//! like generations, so [`crate::imagegen::parse_response`] decodes the result. A real 401 body
//! (no key) is kept as a test fixture.

use crate::genapi::{self, ApiClient, Auth};
use crate::imagegen::{self, GeneratedImages};
use anyhow::{bail, Result};
use base64::Engine;
use serde_json::{json, Value};
use std::time::Duration;

pub const ENDPOINT: &str = "https://api.openai.com/v1/images/edits";
/// The API accepts up to 16 reference images; frames need one or two.
pub const MAX_REFERENCES: usize = 4;
/// `image_url` may hold at most 20,971,520 characters (documented `maxLength`).
const MAX_DATA_URL: usize = 20_971_520;
const MAX_RESPONSE: u64 = 192 << 20;

#[derive(Debug, Clone)]
pub struct EditRequest {
    pub model: String,
    pub prompt: String,
    /// PNG bytes of the reference images.
    pub references: Vec<Vec<u8>>,
    pub size: String,
    pub count: u32,
    pub quality: String,
    pub transparent: bool,
}

/// `data:image/png;base64,…` for a PNG.
pub fn data_url(png: &[u8]) -> Result<String> {
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        bail!("reference images must be PNGs");
    }
    let url = format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png));
    if url.len() > MAX_DATA_URL {
        bail!("reference image is too large for the API ({} MB as base64; the limit is 20 MB) — downscale it first", url.len() >> 20);
    }
    Ok(url)
}

pub fn request_body(r: &EditRequest) -> Result<Value> {
    if r.references.is_empty() || r.references.len() > MAX_REFERENCES {
        bail!("pass 1..{MAX_REFERENCES} reference images");
    }
    // the generation body's checks (size limits, count, quality, model id) apply unchanged
    let mut b = imagegen::request_body(&imagegen::ImageRequest {
        model: r.model.clone(),
        prompt: r.prompt.clone(),
        size: r.size.clone(),
        count: r.count,
        quality: r.quality.clone(),
        transparent: r.transparent,
    })?;
    let images: Result<Vec<Value>> = r.references.iter().map(|p| Ok(json!({"image_url": data_url(p)?}))).collect();
    b["images"] = Value::Array(images?);
    Ok(b)
}

/// One live edit call. `key` comes from [`genapi::api_key`] (`OPENAI_API_KEY`).
pub fn edit(req: &EditRequest, key: &str) -> Result<GeneratedImages> {
    let body = request_body(req)?;
    let client = ApiClient::new(MAX_RESPONSE, Duration::from_secs(600));
    let r = client.post_json(ENDPOINT, &Auth::Bearer(key), &body, "application/json")?;
    if !r.ok() {
        bail!(genapi::error_message("OpenAI Images (edits)", &r, key));
    }
    imagegen::parse_response(&r.json()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png() -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 255])).write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn body_has_reference_data_urls_and_generation_checks() {
        let r = EditRequest { model: imagegen::DEFAULT_MODEL.into(), prompt: "walk cycle".into(), references: vec![png()], size: "3072x1024".into(), count: 1, quality: "medium".into(), transparent: true };
        let b = request_body(&r).unwrap();
        assert_eq!(b["model"], "gpt-image-2.6-flare");
        assert_eq!(b["background"], "transparent");
        assert_eq!(b["output_format"], "png");
        assert_eq!(b["n"], 1);
        let url = b["images"][0]["image_url"].as_str().unwrap();
        assert!(url.starts_with("data:image/png;base64,iVBORw0KGgo"));
        assert!(request_body(&EditRequest { references: vec![], ..r.clone() }).is_err());
        assert!(request_body(&EditRequest { references: vec![b"GIF89a".to_vec()], ..r.clone() }).is_err());
        assert!(request_body(&EditRequest { size: "4096x1024".into(), ..r.clone() }).is_err(), "size limits are the generation ones");
        assert!(request_body(&EditRequest { references: vec![png(); 5], ..r }).is_err());
    }

    /// Real response of the endpoint without a key (captured with curl, 2026-12-12).
    #[test]
    fn unauthorized_body_becomes_a_readable_error() {
        let body = include_bytes!("../tests/fixtures/genapi/openai-image-edits-401.json").to_vec();
        let r = genapi::ApiResponse { status: 401, content_type: "application/json".into(), body, request_id: Some("req_1".into()) };
        let m = genapi::error_message("OpenAI Images (edits)", &r, "sk-secret");
        assert!(m.contains("Missing bearer or basic authentication") && m.contains("Settings → API keys") && !m.contains("sk-secret"), "{m}");
    }

    /// Live call (needs OPENAI_API_KEY; one low-quality image): `cargo test -p studio-media -- --ignored openai_edit_live`.
    #[test]
    #[ignore]
    fn openai_edit_live() {
        let key = genapi::api_key(imagegen::KEY_ENV).unwrap();
        let mut base = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(1024, 1024, image::Rgba([200, 60, 60, 255])).write_to(&mut base, image::ImageFormat::Png).unwrap();
        let r = EditRequest { model: imagegen::DEFAULT_MODEL.into(), prompt: "the same red square, now blue".into(), references: vec![base.into_inner()], size: "1024x1024".into(), count: 1, quality: "low".into(), transparent: false };
        let g = edit(&r, &key).unwrap();
        assert!(image::load_from_memory(&g.png[0]).is_ok());
    }
}
