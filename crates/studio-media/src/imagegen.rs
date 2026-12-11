//! OpenAI Images API (`POST https://api.openai.com/v1/images/generations`) for
//! concept art, textures, sprites, icons and UI mock-ups.
//!
//! Request/response shapes follow the official API reference
//! (developers.openai.com/api/reference/resources/images, checked 2026-12-11):
//! JSON body `{model, prompt, n (1-10), size ("auto" | WxH), quality,
//! background ("transparent"|"opaque"|"auto"), output_format ("png"), moderation}`;
//! GPT Image models always answer with base64 (`data[].b64_json`).
//! `gpt-image-1` was shut down on 2026-10-23; the default is the current
//! `gpt-image-2.6-flare` (fast iteration), `gpt-image-2.6-sunburst` for detailed work.

use crate::genapi::{self, ApiClient, Auth};
use crate::style::StyleBible;
use anyhow::{bail, Context, Result};
use base64::Engine;
use serde::Serialize;
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;

pub const ENDPOINT: &str = "https://api.openai.com/v1/images/generations";
pub const DEFAULT_MODEL: &str = "gpt-image-2.6-flare";
pub const KEY_ENV: &str = "OPENAI_API_KEY";
/// Up to 4 images per call keeps cost and the response size (base64 PNGs) bounded.
pub const MAX_COUNT: u32 = 4;
const MAX_RESPONSE: u64 = 192 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Purpose {
    Concept,
    Texture,
    Sprite,
    Icon,
    Ui,
}

impl Purpose {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "concept" | "concept-art" => Purpose::Concept,
            "texture" => Purpose::Texture,
            "sprite" => Purpose::Sprite,
            "icon" => Purpose::Icon,
            "ui" => Purpose::Ui,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Purpose::Concept => "concept",
            Purpose::Texture => "texture",
            Purpose::Sprite => "sprite",
            Purpose::Icon => "icon",
            Purpose::Ui => "ui",
        }
    }

    /// Default `size` when the caller passes none.
    pub fn default_size(self) -> &'static str {
        match self {
            Purpose::Concept => "1536x1024",
            _ => "1024x1024",
        }
    }

    fn brief(self) -> &'static str {
        match self {
            Purpose::Concept => "Video game concept art: a clear, readable key illustration that communicates shapes, materials, lighting and mood. No text, no logos, no watermark, no UI overlays.",
            Purpose::Texture => "A flat, evenly lit, straight-on orthographic material texture (albedo/base color) for a video game. It fills the entire frame edge to edge; no perspective, no objects casting shadows, no baked highlights or vignette, no text, no border.",
            Purpose::Sprite => "A single 2D video game sprite, centered with a small margin, fully inside the frame, clean readable silhouette, consistent lighting from the top-left, no ground shadow, no text, no frame or border.",
            Purpose::Icon => "A single video game UI icon, centered, bold readable silhouette that still reads at 64 px, limited detail, no text or letters, no frame unless asked for.",
            Purpose::Ui => "A video game UI element (panel, button, frame or HUD piece) shown flat and straight-on, crisp edges, no placeholder text unless asked for, no device mock-up.",
        }
    }
}

/// Style-bible hints used to build prompts (palette roles + art-style keywords).
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StyleHints {
    pub keywords: Option<String>,
    /// (role, `#RRGGBB`, notes) from the palette table; falls back to bare hexes.
    pub palette: Vec<(String, String, String)>,
    pub rules: Vec<String>,
}

fn clean_md(s: &str) -> String {
    s.replace(['`', '*'], "").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Pull the "Art style keywords" line, the palette table and palette rules out of STYLE_BIBLE.md.
pub fn style_hints(md: &str, bible: &StyleBible) -> StyleHints {
    let mut h = StyleHints::default();
    let lines: Vec<&str> = md.lines().collect();
    for (i, l) in lines.iter().enumerate() {
        let low = l.to_ascii_lowercase();
        if h.keywords.is_none() && low.contains("style keywords") {
            let mut text = l.split_once(':').map(|(_, r)| r.to_owned()).unwrap_or_default();
            for next in &lines[i + 1..] {
                if next.trim().is_empty() || next.trim_start().starts_with('#') {
                    break;
                }
                text.push(' ');
                text.push_str(next);
            }
            let t = clean_md(&text);
            if !t.is_empty() {
                h.keywords = Some(t);
            }
        }
        if low.trim_start().starts_with("rules:") {
            h.rules.push(clean_md(l.trim_start()[6..].trim()));
        }
    }
    let row = regex::Regex::new(r"^\|\s*([^|]+?)\s*\|\s*`?#([0-9A-Fa-f]{6})`?\s*\|\s*([^|]*?)\s*\|").unwrap();
    for l in &lines {
        if let Some(c) = row.captures(l.trim()) {
            h.palette.push((clean_md(&c[1]), format!("#{}", c[2].to_ascii_uppercase()), clean_md(&c[3])));
        }
    }
    if h.palette.is_empty() {
        h.palette = bible.palette.iter().map(|c| (String::new(), format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2]), String::new())).collect();
    }
    h
}

/// The final prompt: purpose brief + the agent's description + style-bible direction.
pub fn build_prompt(purpose: Purpose, prompt: &str, style: Option<&StyleHints>, transparent: bool, tileable: bool) -> String {
    let mut p = format!("{}\n\nSubject: {}", purpose.brief(), prompt.trim());
    if tileable {
        p.push_str("\n\nSeamless tileable texture: the left edge continues exactly into the right edge and the top edge into the bottom edge, with no visible seams, no centered focal object and evenly distributed detail.");
    }
    if transparent {
        p.push_str("\n\nTransparent background: only the subject is opaque; no backdrop, floor or glow halo.");
    }
    if let Some(s) = style {
        if let Some(k) = &s.keywords {
            p.push_str(&format!("\n\nArt style (project style bible): {k}."));
        }
        if !s.palette.is_empty() {
            let cols: Vec<String> = s
                .palette
                .iter()
                .map(|(role, hex, notes)| match (role.is_empty(), notes.is_empty()) {
                    (true, _) => hex.clone(),
                    (false, true) => format!("{role} {hex}"),
                    (false, false) => format!("{role} {hex} ({notes})"),
                })
                .collect();
            p.push_str(&format!("\n\nUse this color palette: {}.", cols.join("; ")));
        }
        for r in &s.rules {
            p.push_str(&format!(" {r}"));
        }
    }
    p
}

/// `auto`, or `WIDTHxHEIGHT` within the documented GPT Image 2.x limits
/// (multiples of 16, aspect 1:3..3:1, edges ≤ 3840, 655,360..8,294,400 pixels).
pub fn validate_size(size: &str) -> Result<()> {
    if size == "auto" {
        return Ok(());
    }
    let (w, h) = size.split_once('x').and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?))).with_context(|| format!("size must be `auto` or WIDTHxHEIGHT, got `{size}`"))?;
    if w % 16 != 0 || h % 16 != 0 {
        bail!("size {size}: width and height must be multiples of 16");
    }
    if w > 3840 || h > 3840 {
        bail!("size {size}: edges may not exceed 3840 px");
    }
    if w.max(h) > 3 * w.min(h) {
        bail!("size {size}: aspect ratio must be between 1:3 and 3:1");
    }
    let px = w as u64 * h as u64;
    if !(655_360..=8_294_400).contains(&px) {
        bail!("size {size}: total pixels must be between 655,360 (e.g. 1024x640) and 8,294,400; generate at 1024x1024 and downscale for small icons");
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageRequest {
    pub model: String,
    pub prompt: String,
    pub size: String,
    pub count: u32,
    pub quality: String,
    pub transparent: bool,
}

pub fn request_body(r: &ImageRequest) -> Result<Value> {
    validate_size(&r.size)?;
    if r.prompt.chars().count() > 32_000 {
        bail!("prompt is longer than the API's 32,000 characters");
    }
    if !(1..=MAX_COUNT).contains(&r.count) {
        bail!("count must be 1..{MAX_COUNT}");
    }
    if !matches!(r.quality.as_str(), "auto" | "low" | "medium" | "high" | "xhigh" | "max") {
        bail!("quality must be auto|low|medium|high|xhigh|max");
    }
    if !regex::Regex::new(r"^[a-z0-9][a-z0-9.\-]{1,63}$").unwrap().is_match(&r.model) {
        bail!("model `{}` is not a valid model id", r.model);
    }
    Ok(json!({
        "model": r.model,
        "prompt": r.prompt,
        "n": r.count,
        "size": r.size,
        "quality": r.quality,
        "background": if r.transparent { "transparent" } else { "opaque" },
        "output_format": "png",
    }))
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedImages {
    pub png: Vec<Vec<u8>>,
    /// Model id the API reports (may be a dated snapshot).
    pub model: Option<String>,
    pub created: Option<i64>,
    pub size: Option<String>,
    pub quality: Option<String>,
    pub background: Option<String>,
    pub usage: Option<Value>,
}

const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

/// Decode `data[].b64_json` and check every image really is a PNG.
pub fn parse_response(v: &Value) -> Result<GeneratedImages> {
    let data = v.get("data").and_then(Value::as_array).context("response has no `data` array")?;
    let mut png = vec![];
    for (i, d) in data.iter().enumerate() {
        let b64 = d.get("b64_json").and_then(Value::as_str).with_context(|| format!("data[{i}] has no b64_json (URL responses are not used)"))?;
        let bytes = base64::engine::general_purpose::STANDARD.decode(b64.trim()).with_context(|| format!("data[{i}].b64_json is not base64"))?;
        if !bytes.starts_with(PNG_MAGIC) {
            bail!("data[{i}] is not a PNG");
        }
        png.push(bytes);
    }
    if png.is_empty() {
        bail!("the API returned no images");
    }
    let st = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
    Ok(GeneratedImages { png, model: st("model"), created: v.get("created").and_then(Value::as_i64), size: st("size"), quality: st("quality"), background: st("background"), usage: v.get("usage").cloned() })
}

/// One live call. `key` comes from [`genapi::api_key`].
pub fn generate(req: &ImageRequest, key: &str) -> Result<GeneratedImages> {
    let body = request_body(req)?;
    // high/max quality at large sizes can take minutes
    let client = ApiClient::new(MAX_RESPONSE, Duration::from_secs(600));
    let r = client.post_json(ENDPOINT, &Auth::Bearer(key), &body, "application/json")?;
    if !r.ok() {
        bail!(genapi::error_message("OpenAI Images", &r, key));
    }
    parse_response(&r.json()?)
}

/// Load the hints from a style-bible directory (`STYLE_BIBLE.md`); `None` without a bible.
pub fn load_hints(style_dir: &Path) -> Result<Option<StyleHints>> {
    let bible = crate::style::load_bible(style_dir)?;
    let Some(src) = bible.source.clone() else {
        return Ok(None);
    };
    let md = std::fs::read_to_string(&src)?;
    Ok(Some(style_hints(&md, &bible)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BIBLE: &str = "# STYLE\n\n## Visual direction\n\n**Art style keywords:** stylized low-poly painterly · soft hand-painted\ngradients · chunky readable silhouettes.\n\n**Rendering:** URP\n\n### Palette\n\n| role | hex | notes |\n|---|---|---|\n| primary | `#2E4057` | deep slate blue — environment base |\n| accent | `#edae49` | warm amber |\n\nRules: max 3 hues per asset plus neutrals; avoid pure `#000000`.\n";

    #[test]
    fn hints_and_prompt() {
        let h = style_hints(BIBLE, &StyleBible::default());
        assert_eq!(h.keywords.as_deref(), Some("stylized low-poly painterly · soft hand-painted gradients · chunky readable silhouettes."));
        assert_eq!(h.palette.len(), 2);
        assert_eq!(h.palette[1], ("accent".into(), "#EDAE49".into(), "warm amber".into()));
        assert_eq!(h.rules, vec!["max 3 hues per asset plus neutrals; avoid pure #000000.".to_string()]);
        let p = build_prompt(Purpose::Texture, "mossy cobblestone", Some(&h), false, true);
        assert!(p.starts_with("A flat, evenly lit"));
        assert!(p.contains("Subject: mossy cobblestone") && p.contains("Seamless tileable") && p.contains("primary #2E4057 (deep slate blue — environment base)"));
        assert!(p.contains("Art style (project style bible): stylized low-poly"));
        let s = build_prompt(Purpose::Sprite, "a fox knight", None, true, false);
        assert!(s.contains("Transparent background") && !s.contains("palette"));
        // the template bible bundled with new projects parses too
        let tmpl = include_str!("../../studio-templates/bundle/.gamedev-agent/style-bible/STYLE_BIBLE.md.tmpl");
        let t = style_hints(tmpl, &StyleBible::default());
        assert!(t.keywords.as_deref().unwrap_or("").contains("painterly") && t.palette.len() >= 6, "{t:?}");
    }

    #[test]
    fn sizes() {
        for ok in ["auto", "1024x1024", "1536x1024", "1024x1536", "3840x2160", "1024x640"] {
            assert!(validate_size(ok).is_ok(), "{ok}");
        }
        for bad in ["512x512", "1000x1000", "4096x4096", "3840x1024", "big", "1024"] {
            assert!(validate_size(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn body_shape() {
        let r = ImageRequest { model: DEFAULT_MODEL.into(), prompt: "p".into(), size: "1024x1024".into(), count: 2, quality: "medium".into(), transparent: true };
        let b = request_body(&r).unwrap();
        assert_eq!(b, json!({"model":"gpt-image-2.6-flare","prompt":"p","n":2,"size":"1024x1024","quality":"medium","background":"transparent","output_format":"png"}));
        assert!(request_body(&ImageRequest { count: 9, ..r.clone() }).is_err());
        assert!(request_body(&ImageRequest { model: "../x".into(), ..r.clone() }).is_err());
        assert!(request_body(&ImageRequest { quality: "ultra".into(), ..r }).is_err());
    }

    /// Shape of the documented 200 response (API reference example) with a real 1×1 PNG.
    #[test]
    fn parses_documented_response() {
        let v: Value = serde_json::from_str(include_str!("../tests/fixtures/genapi/openai-images-200.json")).unwrap();
        let g = parse_response(&v).unwrap();
        assert_eq!(g.png.len(), 1);
        assert!(image::load_from_memory(&g.png[0]).is_ok());
        assert_eq!(g.model.as_deref(), Some("gpt-image-2.6-flare"));
        assert_eq!(g.usage.as_ref().unwrap()["output_tokens"], 50);
        assert!(parse_response(&json!({"data": [{"b64_json": "aGVsbG8="}]})).unwrap_err().to_string().contains("not a PNG"));
        assert!(parse_response(&json!({"data": []})).is_err());
        assert!(parse_response(&json!({"data": [{"url": "https://x"}]})).is_err());
    }

    /// Live call (needs OPENAI_API_KEY; costs one low-quality image): `cargo test -p studio-media -- --ignored openai_live`.
    #[test]
    #[ignore]
    fn openai_live() {
        let key = genapi::api_key(KEY_ENV).unwrap();
        let r = ImageRequest { model: DEFAULT_MODEL.into(), prompt: build_prompt(Purpose::Icon, "a red potion bottle", None, true, false), size: "1024x1024".into(), count: 1, quality: "low".into(), transparent: true };
        let g = generate(&r, &key).unwrap();
        let img = image::load_from_memory(&g.png[0]).unwrap();
        assert_eq!((img.width(), img.height()), (1024, 1024));
    }
}
