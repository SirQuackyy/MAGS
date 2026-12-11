//! `auto_rig` (Rigify) and `retarget` (Mixamo-style clips → target rig), both as
//! headless Blender recipes through `blender_batch::run` (same machine-wide lock,
//! `--factory-startup --disable-autoexec`). Bone tables live here so they are unit-tested.

use super::{blocking, s};
use crate::blender_batch as bb;
use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Map, Value};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// Rigify (Blender 4.x Human metarig) deform bones → Unity Humanoid names. `.001` limb segments
/// (twist bones) become `<Bone>Twist`; non-humanoid extras get readable names.
pub const RIGIFY_TO_UNITY: &[(&str, &str)] = &[
    ("DEF-spine", "Hips"),
    ("DEF-spine.001", "Spine"),
    ("DEF-spine.002", "Chest"),
    ("DEF-spine.003", "UpperChest"),
    ("DEF-spine.004", "Neck"),
    ("DEF-spine.005", "NeckUpper"),
    ("DEF-spine.006", "Head"),
    ("DEF-pelvis.L", "LeftPelvis"),
    ("DEF-pelvis.R", "RightPelvis"),
    ("DEF-breast.L", "LeftBreast"),
    ("DEF-breast.R", "RightBreast"),
    ("DEF-thigh.L", "LeftUpperLeg"),
    ("DEF-thigh.L.001", "LeftUpperLegTwist"),
    ("DEF-shin.L", "LeftLowerLeg"),
    ("DEF-shin.L.001", "LeftLowerLegTwist"),
    ("DEF-foot.L", "LeftFoot"),
    ("DEF-toe.L", "LeftToes"),
    ("DEF-thigh.R", "RightUpperLeg"),
    ("DEF-thigh.R.001", "RightUpperLegTwist"),
    ("DEF-shin.R", "RightLowerLeg"),
    ("DEF-shin.R.001", "RightLowerLegTwist"),
    ("DEF-foot.R", "RightFoot"),
    ("DEF-toe.R", "RightToes"),
    ("DEF-shoulder.L", "LeftShoulder"),
    ("DEF-upper_arm.L", "LeftUpperArm"),
    ("DEF-upper_arm.L.001", "LeftUpperArmTwist"),
    ("DEF-forearm.L", "LeftLowerArm"),
    ("DEF-forearm.L.001", "LeftLowerArmTwist"),
    ("DEF-hand.L", "LeftHand"),
    ("DEF-shoulder.R", "RightShoulder"),
    ("DEF-upper_arm.R", "RightUpperArm"),
    ("DEF-upper_arm.R.001", "RightUpperArmTwist"),
    ("DEF-forearm.R", "RightLowerArm"),
    ("DEF-forearm.R.001", "RightLowerArmTwist"),
    ("DEF-hand.R", "RightHand"),
    ("DEF-palm.01.L", "LeftPalm1"),
    ("DEF-palm.02.L", "LeftPalm2"),
    ("DEF-palm.03.L", "LeftPalm3"),
    ("DEF-palm.04.L", "LeftPalm4"),
    ("DEF-palm.01.R", "RightPalm1"),
    ("DEF-palm.02.R", "RightPalm2"),
    ("DEF-palm.03.R", "RightPalm3"),
    ("DEF-palm.04.R", "RightPalm4"),
    ("DEF-thumb.01.L", "LeftThumbProximal"),
    ("DEF-thumb.02.L", "LeftThumbIntermediate"),
    ("DEF-thumb.03.L", "LeftThumbDistal"),
    ("DEF-f_index.01.L", "LeftIndexProximal"),
    ("DEF-f_index.02.L", "LeftIndexIntermediate"),
    ("DEF-f_index.03.L", "LeftIndexDistal"),
    ("DEF-f_middle.01.L", "LeftMiddleProximal"),
    ("DEF-f_middle.02.L", "LeftMiddleIntermediate"),
    ("DEF-f_middle.03.L", "LeftMiddleDistal"),
    ("DEF-f_ring.01.L", "LeftRingProximal"),
    ("DEF-f_ring.02.L", "LeftRingIntermediate"),
    ("DEF-f_ring.03.L", "LeftRingDistal"),
    ("DEF-f_pinky.01.L", "LeftLittleProximal"),
    ("DEF-f_pinky.02.L", "LeftLittleIntermediate"),
    ("DEF-f_pinky.03.L", "LeftLittleDistal"),
    ("DEF-thumb.01.R", "RightThumbProximal"),
    ("DEF-thumb.02.R", "RightThumbIntermediate"),
    ("DEF-thumb.03.R", "RightThumbDistal"),
    ("DEF-f_index.01.R", "RightIndexProximal"),
    ("DEF-f_index.02.R", "RightIndexIntermediate"),
    ("DEF-f_index.03.R", "RightIndexDistal"),
    ("DEF-f_middle.01.R", "RightMiddleProximal"),
    ("DEF-f_middle.02.R", "RightMiddleIntermediate"),
    ("DEF-f_middle.03.R", "RightMiddleDistal"),
    ("DEF-f_ring.01.R", "RightRingProximal"),
    ("DEF-f_ring.02.R", "RightRingIntermediate"),
    ("DEF-f_ring.03.R", "RightRingDistal"),
    ("DEF-f_pinky.01.R", "RightLittleProximal"),
    ("DEF-f_pinky.02.R", "RightLittleIntermediate"),
    ("DEF-f_pinky.03.R", "RightLittleDistal"),
];

/// Unity `HumanBodyBones` names (the ones a humanoid Avatar can map).
pub const UNITY_HUMAN_BONES: &[&str] = &[
    "Hips", "Spine", "Chest", "UpperChest", "Neck", "Head", "LeftShoulder", "LeftUpperArm", "LeftLowerArm", "LeftHand", "RightShoulder", "RightUpperArm", "RightLowerArm", "RightHand",
    "LeftUpperLeg", "LeftLowerLeg", "LeftFoot", "LeftToes", "RightUpperLeg", "RightLowerLeg", "RightFoot", "RightToes",
    "LeftThumbProximal", "LeftThumbIntermediate", "LeftThumbDistal", "LeftIndexProximal", "LeftIndexIntermediate", "LeftIndexDistal", "LeftMiddleProximal", "LeftMiddleIntermediate", "LeftMiddleDistal",
    "LeftRingProximal", "LeftRingIntermediate", "LeftRingDistal", "LeftLittleProximal", "LeftLittleIntermediate", "LeftLittleDistal",
    "RightThumbProximal", "RightThumbIntermediate", "RightThumbDistal", "RightIndexProximal", "RightIndexIntermediate", "RightIndexDistal", "RightMiddleProximal", "RightMiddleIntermediate", "RightMiddleDistal",
    "RightRingProximal", "RightRingIntermediate", "RightRingDistal", "RightLittleProximal", "RightLittleIntermediate", "RightLittleDistal",
];

/// The 15 bones a Unity humanoid Avatar requires.
pub const UNITY_REQUIRED: &[&str] = &[
    "Hips", "Spine", "Head", "LeftUpperArm", "LeftLowerArm", "LeftHand", "RightUpperArm", "RightLowerArm", "RightHand", "LeftUpperLeg", "LeftLowerLeg", "LeftFoot", "RightUpperLeg", "RightLowerLeg", "RightFoot",
];

/// Mixamo (prefix `mixamorig:` stripped) → Unity Humanoid names.
pub const MIXAMO_TO_UNITY: &[(&str, &str)] = &[
    ("Hips", "Hips"),
    ("Spine", "Spine"),
    ("Spine1", "Chest"),
    ("Spine2", "UpperChest"),
    ("Neck", "Neck"),
    ("Head", "Head"),
    ("LeftShoulder", "LeftShoulder"),
    ("LeftArm", "LeftUpperArm"),
    ("LeftForeArm", "LeftLowerArm"),
    ("LeftHand", "LeftHand"),
    ("RightShoulder", "RightShoulder"),
    ("RightArm", "RightUpperArm"),
    ("RightForeArm", "RightLowerArm"),
    ("RightHand", "RightHand"),
    ("LeftUpLeg", "LeftUpperLeg"),
    ("LeftLeg", "LeftLowerLeg"),
    ("LeftFoot", "LeftFoot"),
    ("LeftToeBase", "LeftToes"),
    ("RightUpLeg", "RightUpperLeg"),
    ("RightLeg", "RightLowerLeg"),
    ("RightFoot", "RightFoot"),
    ("RightToeBase", "RightToes"),
    ("LeftHandThumb1", "LeftThumbProximal"),
    ("LeftHandThumb2", "LeftThumbIntermediate"),
    ("LeftHandThumb3", "LeftThumbDistal"),
    ("LeftHandIndex1", "LeftIndexProximal"),
    ("LeftHandIndex2", "LeftIndexIntermediate"),
    ("LeftHandIndex3", "LeftIndexDistal"),
    ("LeftHandMiddle1", "LeftMiddleProximal"),
    ("LeftHandMiddle2", "LeftMiddleIntermediate"),
    ("LeftHandMiddle3", "LeftMiddleDistal"),
    ("LeftHandRing1", "LeftRingProximal"),
    ("LeftHandRing2", "LeftRingIntermediate"),
    ("LeftHandRing3", "LeftRingDistal"),
    ("LeftHandPinky1", "LeftLittleProximal"),
    ("LeftHandPinky2", "LeftLittleIntermediate"),
    ("LeftHandPinky3", "LeftLittleDistal"),
    ("RightHandThumb1", "RightThumbProximal"),
    ("RightHandThumb2", "RightThumbIntermediate"),
    ("RightHandThumb3", "RightThumbDistal"),
    ("RightHandIndex1", "RightIndexProximal"),
    ("RightHandIndex2", "RightIndexIntermediate"),
    ("RightHandIndex3", "RightIndexDistal"),
    ("RightHandMiddle1", "RightMiddleProximal"),
    ("RightHandMiddle2", "RightMiddleIntermediate"),
    ("RightHandMiddle3", "RightMiddleDistal"),
    ("RightHandRing1", "RightRingProximal"),
    ("RightHandRing2", "RightRingIntermediate"),
    ("RightHandRing3", "RightRingDistal"),
    ("RightHandPinky1", "RightLittleProximal"),
    ("RightHandPinky2", "RightLittleIntermediate"),
    ("RightHandPinky3", "RightLittleDistal"),
];

fn map(pairs: &[(&str, &str)]) -> Map<String, Value> {
    pairs.iter().map(|(a, b)| (a.to_string(), json!(b))).collect()
}

/// Unity human bone → Rigify DEF bone (for the mapping file and as retarget aliases).
pub fn unity_to_rigify() -> Map<String, Value> {
    RIGIFY_TO_UNITY.iter().filter(|(_, u)| UNITY_HUMAN_BONES.contains(u)).map(|(d, u)| (u.to_string(), json!(d))).collect()
}

fn bone_name_ok(n: &str) -> bool {
    !n.is_empty() && n.len() <= 64 && !n.chars().any(|c| c.is_control() || matches!(c, '"' | '\\' | '/'))
}

fn stem_of(rel: &str) -> String {
    let file = rel.rsplit('/').next().unwrap_or(rel);
    let stem = file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file);
    stem.trim_start_matches("SM_").trim_start_matches("SK_").to_owned()
}

fn with_ext(rel: &str, suffix_ext: &str) -> String {
    let (dir, file) = rel.rsplit_once('/').unwrap_or(("", rel));
    let stem = file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file);
    if dir.is_empty() { format!("{stem}{suffix_ext}") } else { format!("{dir}/{stem}{suffix_ext}") }
}

/// `args.json` for the auto_rig recipe (paths absolute; the caller fills them).
pub fn auto_rig_args(a: &Value, input: &Path, output: &Path, blend: Option<&Path>, mapping: &Path) -> Result<Value> {
    let names = s(a, "boneNames").unwrap_or("unity");
    let rename = match names {
        "unity" => map(RIGIFY_TO_UNITY),
        "rigify" => Map::new(),
        other => bail!("boneNames must be unity|rigify (got `{other}`)"),
    };
    let facing = s(a, "facing").unwrap_or("-Y");
    if !matches!(facing, "-Y" | "+Y") {
        bail!("facing must be -Y or +Y");
    }
    let b = |k: &str, d: bool| a.get(k).and_then(Value::as_bool).unwrap_or(d);
    Ok(json!({
        "input": input,
        "output": output,
        "rename": rename,
        "humanBones": unity_to_rigify(),
        "requiredHumanBones": UNITY_REQUIRED,
        "facing": facing,
        "fingers": b("fingers", true),
        "face": b("face", false),
        "fitWidth": b("fitWidth", true),
        "armatureName": "Armature",
        "saveBlend": blend.map(|p| json!(p)).unwrap_or(json!("")),
        "mappingFile": mapping,
    }))
}

/// Recipe result → tool result: rel paths + a humanoid readiness verdict.
pub fn summarize_auto_rig(mut r: Value, rel: impl Fn(&str) -> String) -> Value {
    for k in ["output", "blend", "mappingFile"] {
        if let Some(p) = r.get(k).and_then(Value::as_str).filter(|p| !p.is_empty()).map(str::to_owned) {
            r[k] = json!(rel(&p));
        }
    }
    let coverage = r["weightCoverage"].as_f64().unwrap_or(0.0);
    let missing = r["missingHumanBones"].as_array().map(|a| a.len()).unwrap_or(usize::MAX);
    let ready = missing == 0 && coverage >= 0.98;
    r["humanoidReady"] = json!(ready);
    let mut next = vec![];
    if missing > 0 {
        next.push(format!("missing Unity humanoid bones: {} — check the facing/pose and re-run", r["missingHumanBones"]));
    }
    if coverage < 0.98 {
        next.push(format!("only {:.1}% of vertices got weights — fix non-manifold/intersecting geometry or paint weights in the saved .blend", coverage * 100.0));
    }
    next.push("Render animation_contact_sheet_renderer / mesh_budget_and_rig_auditor on the FBX, then retarget clips onto it.".into());
    r["next"] = json!(next);
    r
}

/// `args.json` for the retarget recipe.
pub fn retarget_args(a: &Value, target: &Path, sources: &[std::path::PathBuf], out_dir: &Path, prefix: &str) -> Result<Value> {
    let mut bone_map = match s(a, "preset").unwrap_or("mixamo") {
        "mixamo" => map(MIXAMO_TO_UNITY),
        "none" => Map::new(),
        other => bail!("preset must be mixamo|none (got `{other}`)"),
    };
    if let Some(extra) = a.get("boneMap") {
        let o = extra.as_object().context("boneMap must be an object {source: target}")?;
        for (k, v) in o {
            let v = v.as_str().context("boneMap values must be bone names")?;
            if !bone_name_ok(k) || !bone_name_ok(v) {
                bail!("bad bone name in boneMap: `{k}` → `{v}`");
            }
            let key = k.rsplit_once(':').map(|(_, n)| n).unwrap_or(k);
            bone_map.insert(key.to_owned(), json!(v));
        }
    }
    if bone_map.is_empty() {
        bail!("no bone map: use preset=mixamo or pass boneMap");
    }
    let clips: Vec<String> = a.get("clips").and_then(Value::as_array).map(|v| v.iter().filter_map(|c| c.as_str().map(str::to_owned)).collect()).unwrap_or_default();
    let scale = match a.get("scale").and_then(Value::as_f64) {
        Some(x) if x > 0.0 && x < 1000.0 => json!(x),
        Some(_) => bail!("scale must be a positive multiplier"),
        None => json!("auto"),
    };
    Ok(json!({
        "input": target,
        "sources": sources,
        "outputDir": out_dir,
        "prefix": prefix,
        "boneMap": bone_map,
        "aliases": unity_to_rigify(),
        "rootBone": "Hips",
        "rootMotion": a.get("rootMotion").and_then(Value::as_bool).unwrap_or(true),
        "includeMesh": a.get("includeMesh").and_then(Value::as_bool).unwrap_or(false),
        "clips": clips,
        "fps": a.get("fps").and_then(Value::as_u64).unwrap_or(30).clamp(1, 240),
        "scale": scale,
        "alignRest": true,
        "saveBlend": "",
    }))
}

fn blender() -> Result<std::path::PathBuf> {
    bb::resolve_blender(studio_core::config::studio_config_dir().map(|d| d.join("toolchain.toml")).as_deref(), &bb::default_program_files())
        .context("Blender not found — install it from the Setup tab or set [paths] blender in the studio's toolchain.toml")
}

fn model_input(ctx: &Ctx, p: &str, exts: &[&str]) -> Result<(std::path::PathBuf, String)> {
    let (abs, rel) = ctx.read_path(p)?;
    let ext = studio_media::library::ext_lower(&abs);
    if !exts.contains(&ext.as_str()) {
        bail!("`{rel}` must be one of {exts:?}");
    }
    if !abs.is_file() {
        bail!("`{rel}` does not exist");
    }
    Ok((abs, rel))
}

async fn audit(path: std::path::PathBuf, tier: &'static str) -> Value {
    blocking(move || Ok(serde_json::to_value(studio_mesh::audit::audit(&path, &crate::gate::budget(Some(tier), None)?)?)?)).await.unwrap_or_else(|e| json!({"error": format!("{e:#}")}))
}

pub async fn auto_rig(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let (in_abs, in_rel) = model_input(&ctx, s(&a, "input").context("input is required")?, bb::MODEL_INPUTS)?;
    let out_rel = match s(&a, "output") {
        Some(o) => o.to_owned(),
        None => {
            let idea = ctx.idea.as_deref().context("auto_rig needs an idea context (STUDIO_IDEA_ID) or an explicit output")?;
            format!("_Staging/{idea}/animations/SK_{}.fbx", stem_of(&in_rel))
        }
    };
    if !out_rel.to_ascii_lowercase().ends_with(".fbx") {
        bail!("output must be an .fbx");
    }
    let (out_abs, out_rel) = ctx.write_path(&out_rel)?;
    let (map_abs, _) = ctx.write_path(&with_ext(&out_rel, ".humanoid.json"))?;
    // `Rigify_<stem>.blend` (not `<stem>_…`) so it does not travel into Assets/ with the FBX on accept
    let blend = if a.get("saveBlend").and_then(Value::as_bool).unwrap_or(true) {
        let (dir, file) = out_rel.rsplit_once('/').unwrap_or(("", out_rel.as_str()));
        let stem = file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file);
        let rel = if dir.is_empty() { format!("Rigify_{stem}.blend") } else { format!("{dir}/Rigify_{stem}.blend") };
        Some(ctx.write_path(&rel)?.0)
    } else {
        None
    };
    if let Some(d) = out_abs.parent() {
        std::fs::create_dir_all(d)?;
    }
    let args = auto_rig_args(&a, &in_abs, &out_abs, blend.as_deref(), &map_abs)?;
    let secs = a.get("timeoutSec").and_then(Value::as_u64).unwrap_or(900).clamp(60, 3600);
    let r = bb::run(&blender()?, "auto_rig", &args, Duration::from_secs(secs)).await?;
    let wt = ctx.clone();
    let mut r = summarize_auto_rig(r, |p| wt.rel(Path::new(p)));
    r["input"] = json!(in_rel);
    if out_abs.is_file() {
        let tier = if s(&a, "tier") == Some("hero") { "hero" } else { "character" };
        r["audit"] = audit(out_abs, tier).await;
    }
    Ok(r)
}

pub async fn retarget(ctx: Arc<Ctx>, a: Value) -> Result<Value> {
    let (t_abs, t_rel) = model_input(&ctx, s(&a, "target").context("target is required")?, &["fbx", "glb", "gltf", "blend"])?;
    let list = a.get("sources").and_then(Value::as_array).context("sources must be an array of animation files")?;
    if list.is_empty() || list.len() > 32 {
        bail!("pass 1..32 source files");
    }
    let mut sources = vec![];
    for v in list {
        let p = v.as_str().context("sources must be strings")?;
        sources.push(model_input(&ctx, p, &["fbx", "glb", "gltf"])?.0);
    }
    let out_rel = match s(&a, "outputDir") {
        Some(o) => o.trim_end_matches('/').to_owned(),
        None => format!("_Staging/{}/animations/clips", ctx.idea.as_deref().context("retarget needs an idea context (STUDIO_IDEA_ID) or an explicit outputDir")?),
    };
    let (probe, _) = ctx.write_path(&format!("{out_rel}/.probe"))?;
    let out_dir = probe.parent().context("bad outputDir")?.to_path_buf();
    std::fs::create_dir_all(&out_dir)?;
    let prefix = format!("SK_{}", stem_of(&t_rel));
    let args = retarget_args(&a, &t_abs, &sources, &out_dir, &prefix)?;
    let secs = a.get("timeoutSec").and_then(Value::as_u64).unwrap_or(1200).clamp(60, 3600);
    let mut r = bb::run(&blender()?, "retarget", &args, Duration::from_secs(secs)).await?;
    let mut clips = vec![];
    for c in r["clips"].as_array().cloned().unwrap_or_default() {
        let mut c = c;
        if let Some(p) = c["output"].as_str().map(std::path::PathBuf::from) {
            // the recipe only writes inside outputDir; anything else is reported, not trusted
            if !p.starts_with(&out_dir) {
                c["error"] = json!("recipe wrote outside outputDir");
            } else if p.is_file() {
                c["output"] = json!(ctx.rel(&p));
                c["audit"] = audit(p, "animation").await;
            }
        }
        clips.push(c);
    }
    r["clips"] = json!(clips);
    r["target"] = json!(t_rel);
    r["next"] = json!("Check each clip with animation_contact_sheet_renderer (foot sliding, wrist flips), then submit_for_review with its assetId. In Unity set the clip's Rig to Humanoid → Copy From Other Avatar (the rig's avatar).");
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn bone_tables_are_consistent() {
        let keys: HashSet<_> = RIGIFY_TO_UNITY.iter().map(|(k, _)| *k).collect();
        let vals: HashSet<_> = RIGIFY_TO_UNITY.iter().map(|(_, v)| *v).collect();
        assert_eq!(keys.len(), RIGIFY_TO_UNITY.len(), "duplicate Rigify bone");
        assert_eq!(vals.len(), RIGIFY_TO_UNITY.len(), "two Rigify bones renamed to the same name");
        for r in UNITY_REQUIRED {
            assert!(vals.contains(r), "Rigify map lacks required {r}");
            assert!(MIXAMO_TO_UNITY.iter().any(|(_, u)| u == r), "Mixamo map lacks required {r}");
        }
        for (_, u) in MIXAMO_TO_UNITY {
            assert!(UNITY_HUMAN_BONES.contains(u), "{u} is not a Unity human bone");
            assert!(vals.contains(u), "{u} has no Rigify counterpart (retarget alias)");
        }
        assert_eq!(unity_to_rigify()["Hips"], "DEF-spine");
        assert_eq!(unity_to_rigify()["LeftLowerArm"], "DEF-forearm.L");
        assert!(unity_to_rigify().get("LeftUpperArmTwist").is_none());
    }

    #[test]
    fn auto_rig_args_shape() {
        let a = json!({"boneNames": "unity", "facing": "+Y", "face": true});
        let v = auto_rig_args(&a, Path::new("/w/in.fbx"), Path::new("/w/out.fbx"), Some(Path::new("/w/Rigify_out.blend")), Path::new("/w/out.humanoid.json")).unwrap();
        assert_eq!(v["rename"]["DEF-upper_arm.L"], "LeftUpperArm");
        assert_eq!(v["facing"], "+Y");
        assert_eq!(v["face"], true);
        assert_eq!(v["fingers"], true);
        assert_eq!(v["requiredHumanBones"].as_array().unwrap().len(), 15);
        assert_eq!(v["saveBlend"], "/w/Rigify_out.blend");
        let k = auto_rig_args(&json!({"boneNames": "rigify"}), Path::new("/i"), Path::new("/o"), None, Path::new("/m")).unwrap();
        assert!(k["rename"].as_object().unwrap().is_empty() && k["saveBlend"] == "");
        assert!(auto_rig_args(&json!({"boneNames": "mixamo"}), Path::new("/i"), Path::new("/o"), None, Path::new("/m")).is_err());
        assert!(auto_rig_args(&json!({"facing": "X"}), Path::new("/i"), Path::new("/o"), None, Path::new("/m")).is_err());
        assert_eq!(stem_of("_Staging/i/models/SM_Hero.fbx"), "Hero");
        assert_eq!(with_ext("_Staging/i/animations/SK_Hero.fbx", ".humanoid.json"), "_Staging/i/animations/SK_Hero.humanoid.json");
    }

    #[test]
    fn auto_rig_result_parsing() {
        let out = "Blender 4.2\nGDS_RESULT {\"ok\": true, \"output\": \"/w/_Staging/i/animations/SK_Hero.fbx\", \"boneCount\": 64, \"weightCoverage\": 0.995, \"missingHumanBones\": [], \"blend\": \"/w/_Staging/i/animations/Rigify_SK_Hero.blend\", \"mappingFile\": \"\", \"warnings\": []}\n";
        let r = summarize_auto_rig(bb::parse_result(out, "", true).unwrap(), |p| p.trim_start_matches("/w/").to_owned());
        assert_eq!(r["humanoidReady"], true);
        assert_eq!(r["output"], "_Staging/i/animations/SK_Hero.fbx");
        assert_eq!(r["mappingFile"], "");
        let bad = json!({"ok": true, "weightCoverage": 0.71, "missingHumanBones": ["LeftHand"]});
        let r = summarize_auto_rig(bad, |p| p.to_owned());
        assert_eq!(r["humanoidReady"], false);
        let next = r["next"].to_string();
        assert!(next.contains("LeftHand") && next.contains("71.0%"), "{next}");
    }

    #[test]
    fn retarget_args_shape() {
        let a = json!({"boneMap": {"mixamorig:Spine1": "Spine", "Bip01 Pelvis": "Hips"}, "rootMotion": false, "clips": ["Run"], "fps": 60});
        let v = retarget_args(&a, Path::new("/w/SK_Hero.fbx"), &[Path::new("/w/Run.fbx").to_path_buf()], Path::new("/w/clips"), "SK_Hero").unwrap();
        assert_eq!(v["boneMap"]["LeftArm"], "LeftUpperArm");
        assert_eq!(v["boneMap"]["Spine1"], "Spine", "overrides win and lose their namespace prefix");
        assert_eq!(v["boneMap"]["Bip01 Pelvis"], "Hips");
        assert_eq!(v["aliases"]["Hips"], "DEF-spine");
        assert_eq!(v["rootMotion"], false);
        assert_eq!(v["scale"], "auto");
        assert_eq!(v["fps"], 60);
        assert!(retarget_args(&json!({"preset": "none"}), Path::new("/t"), &[], Path::new("/o"), "p").is_err());
        assert!(retarget_args(&json!({"boneMap": {"a": "b/../c"}}), Path::new("/t"), &[], Path::new("/o"), "p").is_err());
        assert!(retarget_args(&json!({"scale": -1}), Path::new("/t"), &[], Path::new("/o"), "p").is_err());
    }
}
