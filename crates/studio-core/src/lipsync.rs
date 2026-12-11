//! Lip-sync planning and character viseme mappings.
//!
//! * Viseme tracks live next to their clip: `<lineId>.wav` → `<lineId>.visemes.json` (built by
//!   studio-media `lipsync`, played by the Unity `lipsync` starter kit). A track records the
//!   hash of the clip it was made from, so [`plan`] only rebuilds tracks whose clip changed.
//! * A **mapping** (`Design/lipsync/<character>.json`) says which blendshapes form each viseme
//!   on a character's face mesh. [`detect`] fills one from the mesh's blendshape names for the
//!   common naming schemes (Oculus/Meta `viseme_*`, ARKit 52, VRM / VRoid `A I U E O`), plus
//!   blink shapes for the idle layer.
//!
//! Pure logic (no audio decoding, no network); the studio app and the MCP tools call
//! studio-media for the tracks.

use crate::narrative::characters;
use crate::narrative::lines::{DialogueLine, LineKind};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;

/// Same order and names as studio-media `lipsync::ALL` (checked in studio-mcp tests).
pub const VISEMES: [&str; 10] = ["rest", "aa", "e", "i", "o", "u", "mbp", "fv", "l", "wq"];
pub const MAP_DIR: &str = "Design/lipsync";
pub const TRACK_SUFFIX: &str = ".visemes.json";
/// Where baked AnimationClips go (MCP `lipsync_bake` refuses other folders).
pub const BAKE_DIR: &str = "Assets/_Project/Animations/LipSync";

/// `…/k_1.wav` → `…/k_1.visemes.json`.
pub fn track_rel(clip_rel: &str) -> String {
    let stem = clip_rel.rsplit_once('.').map(|(s, _)| s).unwrap_or(clip_rel);
    format!("{stem}{TRACK_SUFFIX}")
}

/// sha256 prefix (24 hex chars) of the clip bytes.
pub fn clip_hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().take(12).map(|b| format!("{b:02x}")).collect()
}

pub fn clip_hash_file(path: &Path) -> Result<String> {
    Ok(clip_hash(&std::fs::read(path).with_context(|| format!("reading {}", path.display()))?))
}

// ------------------------------------------------------------------ mappings

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShapeWeight {
    pub shape: String,
    pub weight: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VisemeMapping {
    pub character: String,
    /// `oculus` | `arkit` | `vrm` | `custom`.
    pub scheme: String,
    /// Hierarchy path (scene) or prefab path of the face's SkinnedMeshRenderer, if known.
    pub renderer: Option<String>,
    /// viseme name → blendshapes with weights (0..1). `rest` is usually empty (neutral face).
    pub map: BTreeMap<String, Vec<ShapeWeight>>,
    /// Eye-blink blendshapes for the idle layer.
    pub blink: Vec<String>,
    /// Visemes with no blendshape (they fall back to the closest mapped shape at runtime).
    pub unmapped: Vec<String>,
}

impl VisemeMapping {
    pub fn validate(&self) -> Result<()> {
        for (v, shapes) in &self.map {
            if !VISEMES.contains(&v.as_str()) {
                bail!("`{v}` is not a viseme ({})", VISEMES.join(", "));
            }
            for s in shapes {
                if s.shape.trim().is_empty() || s.shape.len() > 128 {
                    bail!("viseme `{v}`: blendshape names must be 1-128 characters");
                }
                if !(0.0..=1.0).contains(&s.weight) {
                    bail!("viseme `{v}` / `{}`: weight must be 0..1", s.shape);
                }
            }
        }
        Ok(())
    }

    fn recompute_unmapped(&mut self) {
        self.unmapped = VISEMES.iter().skip(1).filter(|v| self.map.get(**v).is_none_or(|s| s.is_empty())).map(|v| v.to_string()).collect();
    }
}

/// Lowercased name without a mesh prefix (`blendShape1.jawOpen`, `Body.viseme_aa` → `jawopen`, `viseme_aa`).
fn norm(name: &str) -> String {
    name.rsplit('.').next().unwrap_or(name).trim().to_ascii_lowercase()
}

/// Detect the scheme from blendshape names and build a mapping (character left empty).
pub fn detect(names: &[String]) -> VisemeMapping {
    let by_norm: BTreeMap<String, String> = names.iter().map(|n| (norm(n), n.clone())).collect();
    let has = |k: &str| by_norm.contains_key(k);
    let pick = |cands: &[&str]| cands.iter().find_map(|c| by_norm.get(*c).cloned());
    let mut m = VisemeMapping::default();
    let put = |m: &mut VisemeMapping, v: &str, parts: &[(&[&str], f32)]| {
        let shapes: Vec<ShapeWeight> = parts.iter().filter_map(|(cands, w)| pick(cands).map(|shape| ShapeWeight { shape, weight: *w })).collect();
        if !shapes.is_empty() {
            m.map.insert(v.into(), shapes);
        }
    };
    let oculus = by_norm.keys().filter(|k| k.starts_with("viseme_")).count() >= 5;
    let arkit = has("jawopen") && (has("mouthfunnel") || has("mouthpucker") || has("mouthclose"));
    let vrm0 = ["a", "i", "u", "e", "o"].iter().all(|k| has(k));
    let vroid = ["fcl_mth_a", "fcl_mth_i", "fcl_mth_u", "fcl_mth_e", "fcl_mth_o"].iter().all(|k| has(k));
    let vrm1 = ["aa", "ih", "ou", "ee", "oh"].iter().all(|k| has(k));
    if oculus {
        m.scheme = "oculus".into();
        put(&mut m, "aa", &[(&["viseme_aa"], 1.0)]);
        put(&mut m, "e", &[(&["viseme_e"], 1.0)]);
        put(&mut m, "i", &[(&["viseme_i", "viseme_ih"], 1.0)]);
        put(&mut m, "o", &[(&["viseme_o", "viseme_oh"], 1.0)]);
        put(&mut m, "u", &[(&["viseme_u", "viseme_ou"], 1.0)]);
        put(&mut m, "mbp", &[(&["viseme_pp"], 1.0)]);
        put(&mut m, "fv", &[(&["viseme_ff"], 1.0)]);
        put(&mut m, "l", &[(&["viseme_nn", "viseme_dd", "viseme_th"], 1.0)]);
        put(&mut m, "wq", &[(&["viseme_u", "viseme_ou"], 0.8), (&["viseme_o", "viseme_oh"], 0.3)]);
    } else if arkit {
        m.scheme = "arkit".into();
        put(&mut m, "aa", &[(&["jawopen"], 0.7), (&["mouthlowerdownleft"], 0.3), (&["mouthlowerdownright"], 0.3)]);
        put(&mut m, "e", &[(&["jawopen"], 0.3), (&["mouthstretchleft"], 0.5), (&["mouthstretchright"], 0.5)]);
        put(&mut m, "i", &[(&["jawopen"], 0.15), (&["mouthsmileleft"], 0.5), (&["mouthsmileright"], 0.5)]);
        put(&mut m, "o", &[(&["jawopen"], 0.5), (&["mouthfunnel"], 0.6)]);
        put(&mut m, "u", &[(&["mouthpucker"], 0.8), (&["jawopen"], 0.1)]);
        put(&mut m, "mbp", &[(&["mouthclose"], 0.8), (&["mouthpressleft"], 0.4), (&["mouthpressright"], 0.4)]);
        put(&mut m, "fv", &[(&["mouthrolllower"], 0.6), (&["mouthupperupleft"], 0.3), (&["mouthupperupright"], 0.3)]);
        put(&mut m, "l", &[(&["jawopen"], 0.25), (&["mouthstretchleft"], 0.2), (&["mouthstretchright"], 0.2)]);
        put(&mut m, "wq", &[(&["mouthpucker"], 1.0), (&["mouthfunnel"], 0.4)]);
    } else if vrm0 || vroid || vrm1 {
        m.scheme = "vrm".into();
        let a: &[&str] = &["a", "fcl_mth_a", "aa"];
        let i: &[&str] = &["i", "fcl_mth_i", "ih"];
        let u: &[&str] = &["u", "fcl_mth_u", "ou"];
        let e: &[&str] = &["e", "fcl_mth_e", "ee"];
        let o: &[&str] = &["o", "fcl_mth_o", "oh"];
        put(&mut m, "aa", &[(a, 1.0)]);
        put(&mut m, "e", &[(e, 1.0)]);
        put(&mut m, "i", &[(i, 1.0)]);
        put(&mut m, "o", &[(o, 1.0)]);
        put(&mut m, "u", &[(u, 1.0)]);
        put(&mut m, "wq", &[(u, 0.8), (o, 0.3)]);
        put(&mut m, "fv", &[(i, 0.3)]);
        put(&mut m, "l", &[(e, 0.4)]);
        // MBP = mouth closed = all vowel shapes at 0 (nothing to drive)
    } else {
        m.scheme = "custom".into();
        // names that literally are the viseme (`AA`, `MBP`, `viseme_MBP`, `mouth_FV`)
        for v in VISEMES.iter().skip(1) {
            let hit = by_norm.iter().find(|(k, _)| k.as_str() == *v || k.ends_with(&format!("_{v}")) || k.ends_with(&format!("-{v}")));
            if let Some((_, orig)) = hit {
                m.map.insert(v.to_string(), vec![ShapeWeight { shape: orig.clone(), weight: 1.0 }]);
            }
        }
        // a lone "mouth open"/"jaw open" shape still gives readable flapping
        if m.map.is_empty() {
            if let Some(open) = by_norm.iter().find(|(k, _)| k.contains("mouthopen") || k.contains("mouth_open") || k.contains("jawopen") || k.contains("jaw_open")).map(|(_, o)| o.clone()) {
                for (v, w) in [("aa", 1.0), ("o", 0.8), ("e", 0.5), ("i", 0.35), ("u", 0.4), ("l", 0.4), ("wq", 0.3), ("fv", 0.15)] {
                    m.map.insert(v.into(), vec![ShapeWeight { shape: open.clone(), weight: w }]);
                }
            }
        }
    }
    m.blink = names
        .iter()
        .filter(|n| {
            let k = norm(n);
            k.contains("blink") || k == "eyesclosed" || k.contains("eyeclose") || k.contains("eye_close") || k.contains("fcl_eye_close")
        })
        .filter(|n| !norm(n).contains("squint"))
        .cloned()
        .collect();
    m.recompute_unmapped();
    m
}

pub fn mapping_rel(character: &str) -> Result<String> {
    Ok(format!("{MAP_DIR}/{}.json", characters::slug(character)?))
}

pub fn load_mapping(root: &Path, character: &str) -> Result<Option<VisemeMapping>> {
    let p = root.join(mapping_rel(character)?);
    if !p.is_file() {
        return Ok(None);
    }
    let m: VisemeMapping = serde_json::from_str(&std::fs::read_to_string(&p)?).with_context(|| format!("{} is not a valid mapping", p.display()))?;
    Ok(Some(m))
}

pub fn load_mappings(root: &Path) -> Vec<VisemeMapping> {
    let mut out = vec![];
    let Ok(rd) = std::fs::read_dir(root.join(MAP_DIR)) else { return out };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) == Some("json") {
            if let Ok(m) = std::fs::read_to_string(&p).map_err(anyhow::Error::from).and_then(|t| Ok(serde_json::from_str::<VisemeMapping>(&t)?)) {
                out.push(m);
            }
        }
    }
    out.sort_by_key(|m| m.character.to_lowercase());
    out
}

/// Validate and write `Design/lipsync/<character>.json`; returns the relative path.
pub fn save_mapping(root: &Path, m: &VisemeMapping) -> Result<String> {
    if m.character.trim().is_empty() {
        bail!("a mapping needs the character's name");
    }
    m.validate()?;
    let mut m = m.clone();
    m.recompute_unmapped();
    let rel = mapping_rel(&m.character)?;
    let p = root.join(&rel);
    std::fs::create_dir_all(p.parent().unwrap())?;
    std::fs::write(&p, serde_json::to_vec_pretty(&m)?)?;
    Ok(rel)
}

// ------------------------------------------------------------------ plan

/// A voice clip whose track is missing or stale.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LipsyncJob {
    pub line_id: String,
    /// `""` = source language.
    pub locale: String,
    pub clip: String,
    pub track: String,
    pub clip_hash: String,
    /// Line text (source lines; dubs use the translation when known) — for forced alignment.
    pub text: Option<String>,
    pub speaker: Option<String>,
    /// `missing` | `changed` | `forced`.
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LipsyncPlan {
    pub jobs: Vec<LipsyncJob>,
    pub up_to_date: usize,
    /// Characters with lines but no mapping yet.
    pub unmapped_speakers: Vec<String>,
}

/// Existing track's clip hash (`None` when there is no readable track).
pub fn track_clip_hash(root: &Path, track_rel: &str) -> Option<String> {
    let t = std::fs::read_to_string(root.join(track_rel)).ok()?;
    let v: serde_json::Value = serde_json::from_str(&t).ok()?;
    v["clipHash"].as_str().map(str::to_owned)
}

/// `clips`: `(line id, locale, clip rel path, text)` for every clip to consider.
pub fn plan(root: &Path, clips: &[(String, String, String, Option<String>)], lines: &[DialogueLine], force: bool, filter_ids: &[String]) -> LipsyncPlan {
    let mut p = LipsyncPlan::default();
    let speakers: BTreeMap<&str, &str> = lines.iter().filter(|l| l.kind == LineKind::Line).filter_map(|l| Some((l.id.as_deref()?, l.speaker.as_deref()?))).collect();
    let mapped: Vec<String> = load_mappings(root).into_iter().map(|m| m.character.to_lowercase()).collect();
    let mut unmapped = std::collections::BTreeSet::new();
    for (id, locale, clip, text) in clips {
        if !filter_ids.is_empty() && !filter_ids.contains(id) {
            continue;
        }
        let Ok(hash) = clip_hash_file(&root.join(clip)) else { continue };
        let track = track_rel(clip);
        let reason = match track_clip_hash(root, &track) {
            _ if force => "forced",
            None => "missing",
            Some(h) if h != hash => "changed",
            Some(_) => {
                p.up_to_date += 1;
                continue;
            }
        };
        let speaker = speakers.get(id.as_str()).map(|s| s.to_string());
        if let Some(s) = &speaker {
            if !mapped.contains(&s.to_lowercase()) {
                unmapped.insert(s.clone());
            }
        }
        p.jobs.push(LipsyncJob { line_id: id.clone(), locale: locale.clone(), clip: clip.clone(), track, clip_hash: hash, text: text.clone(), speaker, reason: reason.into() });
    }
    p.unmapped_speakers = unmapped.into_iter().collect();
    p
}

/// Source clips (`voice::index_clips`) + their line text, as [`plan`] input.
pub fn source_clips(root: &Path, lines: &[DialogueLine]) -> Vec<(String, String, String, Option<String>)> {
    let text: BTreeMap<&str, &str> = lines.iter().filter_map(|l| Some((l.id.as_deref()?, l.text.as_str()))).collect();
    crate::narrative::voice::index_clips(root)
        .into_iter()
        .filter(|(_, c)| c.path.ends_with(".wav") || c.path.ends_with(".ogg") || c.path.ends_with(".mp3"))
        .map(|(id, c)| {
            let t = text.get(id.as_str()).map(|s| s.to_string());
            (id, String::new(), c.path, t)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn detects_oculus_arkit_vrm_and_custom() {
        let rpm = names(&["Wolf3D_Head.viseme_sil", "Wolf3D_Head.viseme_PP", "Wolf3D_Head.viseme_FF", "Wolf3D_Head.viseme_aa", "Wolf3D_Head.viseme_E", "Wolf3D_Head.viseme_I", "Wolf3D_Head.viseme_O", "Wolf3D_Head.viseme_U", "Wolf3D_Head.viseme_nn", "Wolf3D_Head.eyeBlinkLeft", "Wolf3D_Head.eyeBlinkRight", "Wolf3D_Head.eyeSquintLeft"]);
        let m = detect(&rpm);
        assert_eq!(m.scheme, "oculus");
        assert_eq!(m.map["mbp"][0].shape, "Wolf3D_Head.viseme_PP", "original names are kept");
        assert_eq!(m.map["wq"].len(), 2);
        assert_eq!(m.blink.len(), 2, "blinks without squints: {:?}", m.blink);
        assert!(m.unmapped.is_empty(), "{:?}", m.unmapped);

        let arkit = names(&["jawOpen", "mouthClose", "mouthFunnel", "mouthPucker", "mouthSmileLeft", "mouthSmileRight", "mouthStretchLeft", "mouthStretchRight", "mouthPressLeft", "mouthPressRight", "mouthRollLower", "mouthUpperUpLeft", "mouthUpperUpRight", "mouthLowerDownLeft", "mouthLowerDownRight", "eyeBlinkLeft", "eyeBlinkRight"]);
        let m = detect(&arkit);
        assert_eq!(m.scheme, "arkit");
        assert_eq!(m.map["aa"].iter().map(|s| s.shape.as_str()).collect::<Vec<_>>(), vec!["jawOpen", "mouthLowerDownLeft", "mouthLowerDownRight"]);
        assert!(m.map["mbp"].iter().any(|s| s.shape == "mouthClose"));
        assert!(m.unmapped.is_empty());

        let vroid = names(&["Fcl_MTH_A", "Fcl_MTH_I", "Fcl_MTH_U", "Fcl_MTH_E", "Fcl_MTH_O", "Fcl_EYE_Close"]);
        let m = detect(&vroid);
        assert_eq!(m.scheme, "vrm");
        assert_eq!(m.map["aa"][0].shape, "Fcl_MTH_A");
        assert_eq!(m.blink, vec!["Fcl_EYE_Close"]);
        assert_eq!(m.unmapped, vec!["mbp"], "MBP is the closed (neutral) mouth on VRM");
        assert_eq!(detect(&names(&["A", "I", "U", "E", "O"])).scheme, "vrm");

        let custom = names(&["Mouth_MBP", "Mouth_AA", "mouth_open", "Blink"]);
        let m = detect(&custom);
        assert_eq!(m.scheme, "custom");
        assert_eq!(m.map["mbp"][0].shape, "Mouth_MBP");
        assert!(m.unmapped.contains(&"fv".to_string()));
        let flap = detect(&names(&["MouthOpen"]));
        assert_eq!(flap.map["aa"][0].shape, "MouthOpen");
        assert_eq!(flap.map.len(), 8);
        assert!(detect(&[]).map.is_empty());
    }

    #[test]
    fn mappings_round_trip_and_validate() {
        let d = tempfile::tempdir().unwrap();
        let mut m = detect(&names(&["viseme_aa", "viseme_E", "viseme_I", "viseme_O", "viseme_U", "viseme_PP"]));
        assert!(save_mapping(d.path(), &m).is_err(), "needs a character");
        m.character = "Old Tom".into();
        assert_eq!(save_mapping(d.path(), &m).unwrap(), "Design/lipsync/old-tom.json");
        let back = load_mapping(d.path(), "Old Tom").unwrap().unwrap();
        assert_eq!(back.map, m.map);
        assert_eq!(load_mappings(d.path()).len(), 1);
        let mut bad = m.clone();
        bad.map.insert("zz".into(), vec![]);
        assert!(save_mapping(d.path(), &bad).is_err());
        let mut bad = m.clone();
        bad.map.get_mut("aa").unwrap()[0].weight = 2.0;
        assert!(bad.validate().is_err());
        assert_eq!(track_rel("Assets/_Project/Audio/Voice/fr/k_1.wav"), "Assets/_Project/Audio/Voice/fr/k_1.visemes.json");
    }

    #[test]
    fn plan_rebuilds_only_missing_or_changed_tracks() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("Assets/_Project/Audio/Voice");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("k_1.wav"), b"RIFF-one").unwrap();
        std::fs::write(dir.join("k_2.wav"), b"RIFF-two").unwrap();
        std::fs::write(dir.join("k_3.wav"), b"RIFF-three").unwrap();
        std::fs::write(dir.join("k_1.visemes.json"), format!(r#"{{"clipHash":"{}"}}"#, clip_hash(b"RIFF-one"))).unwrap();
        std::fs::write(dir.join("k_2.visemes.json"), r#"{"clipHash":"old"}"#).unwrap();
        let clips: Vec<_> = ["k_1", "k_2", "k_3"].iter().map(|id| (id.to_string(), String::new(), format!("Assets/_Project/Audio/Voice/{id}.wav"), Some("Hi.".to_string()))).collect();
        let lines = vec![DialogueLine { id: Some("k_2".into()), file: "a.ink".into(), line: 1, section: "s".into(), kind: LineKind::Line, speaker: Some("Ann".into()), speaker_source: None, text: "Hi.".into(), dynamic: false, tags: vec![] }];
        let p = plan(d.path(), &clips, &lines, false, &[]);
        assert_eq!(p.up_to_date, 1);
        assert_eq!(p.jobs.iter().map(|j| (j.line_id.as_str(), j.reason.as_str())).collect::<Vec<_>>(), vec![("k_2", "changed"), ("k_3", "missing")]);
        assert_eq!(p.unmapped_speakers, vec!["Ann"]);
        assert_eq!(plan(d.path(), &clips, &lines, true, &["k_1".into()]).jobs[0].reason, "forced");
    }
}
