//! Generation tools: concept art / textures / sprites via the OpenAI Images API
//! (`image_generate`, `texture_tileable`), music / voice / SFX via ElevenLabs
//! (`audio_generate`, `voice_list`) and headless-Blender rigging (`auto_rig`,
//! `retarget`).
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` routes names
//! for which [`handles`] is true here. Role allowlists live in
//! `studio-core/src/roles.rs` (checked again in `tools::call`).
//!
//! API keys (`OPENAI_API_KEY`, `ELEVENLABS_API_KEY`) are read from this
//! process's environment only — the app stores them in Credential Manager /
//! Keychain and codex passes them to this server through `env_vars`.

mod audio;
mod image;
mod rig;

use crate::Ctx;
use anyhow::Result;
use serde_json::{json, Value};
use std::sync::Arc;
use studio_core::Role;

pub struct GenTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[GenTool] = &[
    GenTool {
        name: "image_generate",
        description: "Generate concept art, textures, sprites, icons or UI pieces with the OpenAI Images API (needs OPENAI_API_KEY — a separate API key, not the ChatGPT sign-in; each call costs money). PNGs land in your staging folder (_Staging/<idea>/<kind>/…, ideation: Docs/Pitches/Concepts/) with a <name>.provenance.json sidecar (model, final prompt, date). With styleBible=true (default) the prompt carries the style-bible art-style keywords and palette. Every image is run through style_bible_checker + sprite inspect; tileable textures also get an edge-seam check (fixSeams: blend|mirror writes a fixed copy). The first image is returned so you can see it.",
        schema: || obj(json!({
            "prompt": {"type":"string","description":"what to draw (subject, composition, mood)"},
            "purpose": {"type":"string","enum":["concept","texture","sprite","icon","ui"]},
            "size": {"type":"string","description":"auto | WIDTHxHEIGHT (multiples of 16, 1:3..3:1, ≥ 1024x640 total pixels; default 1024x1024, concept 1536x1024)"},
            "transparentBackground": {"type":"boolean","description":"default true for sprite/icon"},
            "count": {"type":"integer","minimum":1,"maximum":4},
            "tileable": {"type":"boolean","description":"seamless texture prompt + seam check (default true for purpose=texture)"},
            "fixSeams": {"type":"string","enum":["none","blend","mirror"],"description":"when a tileable image fails the seam check, also write <name>_tileable_NN.png"},
            "styleBible": {"type":"boolean","description":"build the prompt from .gamedev-agent/style-bible (default true)"},
            "quality": {"type":"string","enum":["auto","low","medium","high","xhigh","max"],"description":"default medium; low for quick drafts"},
            "model": {"type":"string","description":"default gpt-image-2.6-flare; gpt-image-2.6-sunburst for detailed work"},
            "name": {"type":"string","description":"file stem, e.g. T_Cobblestone_BaseColor or Icon_Potion"}
        }), &["prompt"]),
    },
    GenTool {
        name: "texture_tileable",
        description: "Edge-seam check for a texture PNG/JPG in the worktree (wrap step vs interior step, border brightness drift) and, with method blend|mirror, write a tileable copy (<stem>_tileable.png next to it, or `output`). blend cross-fades the borders (keeps the look, softens a band); mirror is always seamless but visibly symmetric.",
        schema: || obj(json!({
            "path": {"type":"string"},
            "method": {"type":"string","enum":["check","blend","mirror"]},
            "bandPct": {"type":"number","description":"blend band as a fraction of the size (0.03..0.25, default 0.125)"},
            "output": {"type":"string"}
        }), &["path"]),
    },
    GenTool {
        name: "audio_generate",
        description: "Generate a sound effect, music track or voice line with ElevenLabs (needs ELEVENLABS_API_KEY; costs credits). The MP3 lands in _Staging/<idea>/audio/raw/, is mastered into _Staging/<idea>/audio/ (LUFS target per kind, true-peak ceiling) with a <name>.provenance.json sidecar, and the master kind is recorded for the review gate. Music/ambience and loop=true clips get a loop-seam check (head/tail RMS, wrap click); a failing loop is crossfaded during mastering and re-checked. Use voice_list for voiceId.",
        schema: || obj(json!({
            "kind": {"type":"string","enum":["sfx","music","voice"]},
            "prompt": {"type":"string","description":"sfx/music description"},
            "text": {"type":"string","description":"voice: the line to speak"},
            "durationSec": {"type":"number","description":"sfx 0.5-30, music 3-600; omit to let the model choose"},
            "voiceId": {"type":"string"},
            "loop": {"type":"boolean","description":"seamless loop (default true for ambience)"},
            "seed": {"type":"integer","description":"voice only (the music API does not accept a seed with a prompt)"},
            "masterKind": {"type":"string","enum":["sfx","ui","music","ambience"],"description":"loudness target (default: sfx -18 LUFS, music -14, voice uses sfx)"},
            "instrumental": {"type":"boolean","description":"music: guarantee no vocals"},
            "promptInfluence": {"type":"number","description":"sfx: 0..1 (default 0.3)"},
            "modelId": {"type":"string"},
            "name": {"type":"string","description":"file stem, e.g. SFX_DoorCreak or MUS_Explore"}
        }), &["kind"]),
    },
    GenTool {
        name: "voice_list",
        description: "List ElevenLabs voices (voice_id, name, category, labels such as accent/age/gender/use_case, preview URL) for audio_generate kind=voice. Needs ELEVENLABS_API_KEY.",
        schema: || obj(json!({"search": {"type":"string"}, "pageSize": {"type":"integer","minimum":1,"maximum":100}, "pageToken": {"type":"string"}}), &[]),
    },
    GenTool {
        name: "auto_rig",
        description: "Headless Blender + Rigify: fit the Human metarig to the mesh bounds, generate the rig, bind with automatic weights, then export a clean deform-only armature + mesh FBX (default _Staging/<idea>/animations/SK_<Name>.fbx). boneNames=unity renames DEF bones to Unity Humanoid names (Hips, Spine, LeftUpperArm…); boneNames=rigify keeps DEF-* names and writes <stem>.humanoid.json mapping them. Reports bone count, weight-paint coverage and missing humanoid bones; also saves <stem>_rigify.blend with the full control rig. The mesh should stand on the ground in a T/A pose facing -Y (Blender front).",
        schema: || obj(json!({
            "input": {"type":"string","description":"mesh .fbx/.glb/.gltf/.obj/.blend in the worktree"},
            "output": {"type":"string"},
            "boneNames": {"type":"string","enum":["unity","rigify"]},
            "facing": {"type":"string","enum":["-Y","+Y"],"description":"which way the character faces in Blender (default -Y)"},
            "fingers": {"type":"boolean","description":"keep finger bones (default true)"},
            "face": {"type":"boolean","description":"keep Rigify face bones (default false — Unity Humanoid does not need them)"},
            "fitWidth": {"type":"boolean","description":"also scale the metarig width to the arm span (default true)"},
            "saveBlend": {"type":"boolean","description":"save <stem>_rigify.blend (default true)"},
            "tier": {"type":"string"},
            "timeoutSec": {"type":"integer"}
        }), &["input"]),
    },
    GenTool {
        name: "retarget",
        description: "Headless Blender: bake animation clips from source FBX/GLB files (Mixamo `mixamorig:` names by default) onto a target rig (an auto_rig output or any Unity-Humanoid-named armature) via a bone-name map — Copy Rotation per bone + Copy Location on the hips, rest-pose (T vs A) alignment, NLA bake — and export one <Prefix>@<Clip>.fbx per clip (default _Staging/<idea>/animations/clips/). Clips are audited and get contact sheets via mesh_budget_and_rig_auditor / animation_contact_sheet_renderer.",
        schema: || obj(json!({
            "target": {"type":"string","description":"rigged model (fbx/glb/blend)"},
            "sources": {"type":"array","items":{"type":"string"},"description":"animation files in the worktree (≤ 32)"},
            "outputDir": {"type":"string"},
            "preset": {"type":"string","enum":["mixamo","none"],"description":"built-in source→Unity bone map (default mixamo)"},
            "boneMap": {"type":"object","description":"extra/override source→target bone names, e.g. {\"Bip01_Pelvis\":\"Hips\"}"},
            "rootMotion": {"type":"boolean","description":"keep horizontal hips motion (default true; false = in place)"},
            "includeMesh": {"type":"boolean","description":"export the skinned mesh with each clip (default false: armature only)"},
            "clips": {"type":"array","items":{"type":"string"},"description":"only these clip names"},
            "fps": {"type":"integer"},
            "scale": {"type":"number","description":"source scale multiplier (default: auto from hips height)"},
            "timeoutSec": {"type":"integer"}
        }), &["target", "sources"]),
    },
];

/// Intended roles (must match `Role::tools()` in studio-core; checked in tests).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::UiDesign2d, &["image_generate", "texture_tileable"]),
    (Role::Modeling3d, &["image_generate", "texture_tileable"]),
    (Role::IdeationGeneralist, &["image_generate"]),
    (Role::AudioSound, &["audio_generate", "voice_list"]),
    (Role::AnimationRigging, &["auto_rig", "retarget"]),
];

#[cfg_attr(not(test), allow(dead_code))]
pub fn names() -> impl Iterator<Item = &'static str> {
    TOOLS.iter().map(|t| t.name)
}

pub fn handles(name: &str) -> bool {
    TOOLS.iter().any(|t| t.name == name)
}

pub fn list(role: Role) -> Vec<Value> {
    TOOLS
        .iter()
        .filter(|t| role.may_call(t.name))
        .map(|t| json!({"name": t.name, "description": t.description, "inputSchema": (t.schema)()}))
        .collect()
}

pub async fn dispatch(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    match name {
        "image_generate" => image::image_generate(ctx, a).await,
        "texture_tileable" => image::texture_tileable(ctx, a).await,
        "audio_generate" => audio::audio_generate(ctx, a).await,
        "voice_list" => audio::voice_list(ctx, a).await,
        "auto_rig" => rig::auto_rig(ctx, a).await,
        "retarget" => rig::retarget(ctx, a).await,
        other => anyhow::bail!("unknown generation tool `{other}`"),
    }
}

// ---------------------------------------------------------------------------
// shared helpers
// ---------------------------------------------------------------------------

pub(crate) fn s<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).filter(|s| !s.trim().is_empty())
}

pub(crate) async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f).await?
}

/// `PascalCase`-ish file stem from free text: `"mossy cobble stone!"` → `mossy_cobble_stone`.
pub(crate) fn stem_from(text: &str, max_words: usize) -> String {
    let words: Vec<String> = text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(max_words)
        .map(|w| w.to_ascii_lowercase())
        .collect();
    let s = words.join("_");
    if s.is_empty() {
        "generated".into()
    } else {
        s.chars().take(48).collect()
    }
}

/// A caller-supplied file stem: letters, digits, `_`, `-`, `.` only (no paths).
pub(crate) fn clean_stem(name: &str) -> Result<String> {
    let n = name.trim();
    if n.is_empty() || n.len() > 64 || n.starts_with('.') || !n.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')) {
        anyhow::bail!("name `{name}` must be 1-64 characters of A-Z a-z 0-9 _ - . (a file stem, not a path)");
    }
    Ok(n.trim_end_matches(".png").trim_end_matches(".wav").to_owned())
}

/// First `<stem>_NN.<ext>` (NN = 01..) that does not exist yet in `dir`.
pub(crate) fn next_free(dir: &std::path::Path, stem: &str, ext: &str) -> (String, u32) {
    for i in 1..1000u32 {
        let f = format!("{stem}_{i:02}.{ext}");
        if !dir.join(&f).exists() {
            return (format!("{stem}_{i:02}"), i);
        }
    }
    (format!("{stem}_{}", std::process::id()), 1000)
}

/// ISO-8601 UTC timestamp without a date crate (`2026-12-11T10:16:26Z`).
pub(crate) fn utc_now() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    iso(secs)
}

pub(crate) fn iso(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Howard Hinnant's civil_from_days
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Write `<stem>.provenance.json` next to an asset (moves with it through review: same stem).
pub(crate) fn write_provenance(asset: &std::path::Path, v: &Value) -> Result<std::path::PathBuf> {
    let stem = asset.file_stem().and_then(|s| s.to_str()).unwrap_or("asset");
    let p = asset.with_file_name(format!("{stem}.provenance.json"));
    std::fs::write(&p, serde_json::to_vec_pretty(v)?)?;
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert_eq!(stem_from("Mossy cobble-stone, wet!", 3), "mossy_cobble_stone");
        assert_eq!(stem_from("!!!", 3), "generated");
        assert_eq!(clean_stem("T_Rock_BaseColor").unwrap(), "T_Rock_BaseColor");
        assert!(clean_stem("../x").is_err() && clean_stem("a/b").is_err() && clean_stem(".hidden").is_err());
        assert_eq!(iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso(1_796_985_386), "2026-12-11T10:36:26Z");
        assert!(utc_now().ends_with('Z'));
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a_01.png"), b"x").unwrap();
        assert_eq!(next_free(d.path(), "a", "png"), ("a_02".to_string(), 2));
        let p = write_provenance(&d.path().join("a_01.png"), &json!({"model":"m"})).unwrap();
        assert!(p.ends_with("a_01.provenance.json"));
    }

    #[test]
    fn roles_match_allowlists() {
        for (role, tools) in ROLE_TOOLS {
            for t in *tools {
                assert!(role.may_call(t), "{role} should be allowed {t}");
                assert!(handles(t));
            }
        }
        // nobody else gets the paid / Blender tools
        for r in studio_core::roles::ALL_ROLES {
            for t in names() {
                let intended = ROLE_TOOLS.iter().any(|(role, ts)| *role == r && ts.contains(&t));
                assert_eq!(r.may_call(t), intended, "{r} / {t}");
            }
        }
        for t in TOOLS {
            assert_eq!((t.schema)()["type"], "object", "{}", t.name);
        }
    }

    /// Each role's AGENT.md (bundled into new projects) and the layout doc describe its generation tools.
    #[test]
    fn docs_mention_the_tools() {
        let docs: &[(Role, &str)] = &[
            (Role::UiDesign2d, include_str!("../../../studio-templates/bundle/.gamedev-agent/2d-ui-design/AGENT.md")),
            (Role::Modeling3d, include_str!("../../../studio-templates/bundle/.gamedev-agent/3d-modeling/AGENT.md")),
            (Role::IdeationGeneralist, include_str!("../../../studio-templates/bundle/.gamedev-agent/ideation-generalist/AGENT.md")),
            (Role::AudioSound, include_str!("../../../studio-templates/bundle/.gamedev-agent/audio-sound/AGENT.md")),
            (Role::AnimationRigging, include_str!("../../../studio-templates/bundle/.gamedev-agent/animation-rigging/AGENT.md")),
        ];
        let layout = include_str!("../../../../docs/project-layout.md");
        for (role, text) in docs {
            for (r, tools) in ROLE_TOOLS {
                if r == role {
                    for t in *tools {
                        assert!(text.contains(t), "{role}/AGENT.md does not mention {t}");
                        assert!(layout.contains(&format!("`{t}`")), "docs/project-layout.md lacks {t}");
                    }
                }
            }
        }
    }
}
