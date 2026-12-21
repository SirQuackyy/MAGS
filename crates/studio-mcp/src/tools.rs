//! Tool catalogue + dispatch. `tools/list` only advertises tools the calling
//! role may use; `tools/call` re-checks the role allowlist and resolves every
//! path inside the agent's worktree (no traversal, no junction escapes).

mod captures;
use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use studio_core::guard::{resolve_in_root, Verdict, WriteGuard};
use studio_core::unity::{CallOptions, UnityBridge};
use studio_core::Role;

struct ToolDef {
    name: &'static str,
    description: &'static str,
    schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

const TOOLS: &[ToolDef] = &[
    ToolDef { name: "game_context_snapshot", description: "Compact digest of GDD pillars, existing C# systems/event channels, asset inventory, agent MEMORY.md files and the rejected-ideas log. Call this first when planning or pitching.", schema: || obj(json!({"includeMemories": {"type":"boolean"}, "maxChars": {"type":"integer"}}), &[]) },
    ToolDef { name: "gdd_and_symbol_indexer", description: "Fast FTS5 search over C# symbols (tree-sitter), Unity asset GUIDs (.meta) and Docs/*.md sections.", schema: || obj(json!({"query": {"type":"string"}, "scope": {"type":"string","enum":["symbols","gdd","assets","all"]}, "kind": {"type":"string","description":"class|struct|interface|enum|record|method|property|field|event|constructor"}, "guid": {"type":"string"}, "limit": {"type":"integer"}}), &[]) },
    ToolDef { name: "unity_scene_graph", description: "Read a scene or prefab hierarchy as JSON (components and optionally serialized fields) from the live Editor via com.studio.agentbridge.", schema: || obj(json!({"scenePath": {"type":"string"}, "prefabPath": {"type":"string"}, "maxDepth": {"type":"integer"}, "includeComponents": {"type":"boolean"}, "includeFields": {"type":"boolean"}}), &[]) },
    ToolDef { name: "unity_prefab_wire", description: "Deterministically mutate a prefab or scene through SerializedObject (never raw YAML). ops: set_field, add_component, remove_component, create_child, create_prefab.", schema: || obj(json!({"assetPath": {"type":"string"}, "objectPath": {"type":"string"}, "op": {"type":"string","enum":["set_field","add_component","remove_component","create_child","create_prefab"]}, "component": {"type":"string"}, "field": {"type":"string"}, "value": {}, "assetRef": {"type":"object"}, "objectRef": {"type":"object"}, "name": {"type":"string"}, "prefab": {"type":"string"}, "fromModel": {"type":"string"}, "saveAs": {"type":"string"}}), &["op"]) },
    ToolDef { name: "unity_live_eval", description: "Execute a C# snippet inside the running Unity Editor without a domain reload (uses `unity command eval` if configured, else the bridge's Roslyn eval). Return a value with `return ...;`.", schema: || obj(json!({"code": {"type":"string"}, "timeoutSec": {"type":"integer"}}), &["code"]) },
    ToolDef { name: "unity_run_tests", description: "Run Unity Test Framework tests (PlayMode or EditMode) and return pass/fail with failure messages.", schema: || obj(json!({"mode": {"type":"string","enum":["PlayMode","EditMode"]}, "filter": {"type":"string"}, "assemblies": {"type":"array","items":{"type":"string"}}}), &["mode"]) },
    ToolDef { name: "unity_input_replay", description: "Replay a deterministic JSON input sequence (Tests/Replays/*.json) in Play Mode and return sampled position/velocity curves for game-feel verification.", schema: || obj(json!({"replayPath": {"type":"string"}, "scenePath": {"type":"string"}, "probeObjectPath": {"type":"string"}, "timeScale": {"type":"number"}}), &["replayPath"]) },
    ToolDef { name: "unity_profiler_gate", description: "Run a headless Play Mode profiler capture (default 5 s) and gate frame time (default p95 budget 16.6 ms) and optional per-frame maxima for draw calls and GC allocation. Requested counters must be available.", schema: || obj(json!({"scenePath": {"type":"string"}, "seconds": {"type":"number"}, "maxFrameMsP95": {"type":"number"}, "maxDrawCalls": {"type":"number"}, "maxGcAllocBytesPerFrame": {"type":"number"}}), &[]) },
    ToolDef { name: "mesh_budget_and_rig_auditor", description: "Validate a .glb/.gltf/.fbx before import: triangles, UVs, materials, scale (1,1,1), bottom-center pivot, bones/humanoid map, clip durations and loop seams against a tier budget.", schema: || obj(json!({"path": {"type":"string"}, "tier": {"type":"string","enum":["prop","character","hero","environment","animation"]}, "budget": {"type":"object"}}), &["path"]) },
    ToolDef { name: "animation_contact_sheet_renderer", description: "Render multi-angle keyframe contact sheets (0/25/50/75/100%) for each selected clip in a GLB, glTF or FBX (headless wgpu with CPU fallback).", schema: || obj(json!({"path": {"type":"string"}, "clips": {"type":"array","items":{"type":"string"}}, "rootMotion": {"type":"boolean"}, "showSkeleton": {"type":"boolean"}}), &["path"]) },
    ToolDef { name: "style_bible_checker", description: "Heuristic style pre-check of an image or a rendered model preview against .gamedev-agent/style-bible (palette ΔE, value/saturation histograms, edge density). Not CLIP.", schema: || obj(json!({"path": {"type":"string"}, "threshold": {"type":"number"}}), &["path"]) },
    ToolDef { name: "ui_resolution_matrix_renderer", description: "Lay out a UI Toolkit .uxml (+.uss) at 1080p, 4K, 21:9 ultrawide and 16:10; report overlapping VisualElements, offscreen/clipped elements, text overflow, safe-zone issues and hardcoded px, and write wireframe PNGs.", schema: || obj(json!({"uxmlPath": {"type":"string"}, "scaleMode": {"type":"string","enum":["scale-with-screen-size","constant-pixel-size"]}, "safeZonePct": {"type":"number","minimum":0,"maximum":50}}), &["uxmlPath"]) },
    ToolDef { name: "audio_batch_master", description: "Master audio files: trim silence, normalize loudness (-14 LUFS music/ambience, -18 LUFS SFX/UI, -1 dBTP ceiling), optional seamless loop crossfade, export .wav (short SFX) / .ogg (long stems via ffmpeg) into a mastered/ folder next to the input.", schema: || obj(json!({"inputs": {"type":"array","items":{"type":"string"}}, "kind": {"type":"string","enum":["sfx","music","ui","ambience"]}, "targetLufs": {"type":"number"}, "loop": {"type":"boolean"}, "crossfadeMs": {"type":"integer"}, "output": {"type":"string","enum":["auto","wav","ogg"]}}), &["inputs", "kind"]) },
    ToolDef { name: "localization_string_extractor", description: "Find hardcoded user-facing strings in .uxml and C#; optionally merge them into Assets/_Project/Localization/<table>.csv and sync to Unity Localization tables via the bridge.", schema: || obj(json!({"paths": {"type":"array","items":{"type":"string"}}, "table": {"type":"string"}, "write": {"type":"boolean"}, "sync": {"type":"boolean"}}), &["paths"]) },
    ToolDef { name: "blender_queue_lock", description: "Serialized access to Blender (Blender MCP add-on on 127.0.0.1:9876 via the configured Blender MCP server). Use listTools first, then call a Blender MCP tool by name. Only one agent drives Blender at a time.", schema: || obj(json!({"listTools": {"type":"boolean"}, "tool": {"type":"string"}, "arguments": {"type":"object"}, "timeoutSec": {"type":"integer"}}), &[]) },
    ToolDef { name: "asset_library_search", description: "Search free CC0 libraries (Poly Haven models/textures/HDRIs, ambientCG PBR materials/HDRIs) and the user's own packs on disk (Kenney/Quaternius folders and zips, Unity Asset Store .unitypackage cache). Search here BEFORE generating an asset; reuse beats generation.", schema: || obj(json!({"query": {"type":"string"}, "source": {"type":"string","enum":["polyhaven","ambientcg","local","all"]}, "type": {"type":"string","enum":["model","texture","hdri","audio","package","any"]}, "limit": {"type":"integer"}}), &["query"]) },
    ToolDef { name: "asset_library_fetch", description: "Download/copy one asset from asset_library_search into your _Staging/<idea>/<kind>/ folder, with a <name>.license.json sidecar and a Docs/CREDITS.md entry. Models arrive as raw source: run blender_batch unity_fbx_export next. .unitypackage files are staged for the Unity Systems agent to import.", schema: || obj(json!({"source": {"type":"string","enum":["polyhaven","ambientcg","local"]}, "id": {"type":"string"}, "type": {"type":"string","enum":["model","texture","hdri","audio","package","any"]}, "resolution": {"type":"string","description":"1k|2k|4k (default from settings)"}, "format": {"type":"string","description":"model: fbx|gltf|blend; texture: jpg|png|exr; hdri: hdr|exr"}, "maps": {"type":"array","items":{"type":"string"},"description":"Poly Haven texture maps (default Diffuse, nor_gl, Rough, AO)"}, "assetId": {"type":"string"}}), &["source", "id"]) },
    ToolDef { name: "sfx_generate", description: "Procedural sfxr-style sound effects with no API key: pickup, coin, laser, shoot, explosion, powerup, hit, hurt, jump, blip, select, click, footstep, whoosh, ui_confirm, ui_back. Writes N variations to _Staging/<idea>/audio/raw/ and masters them into _Staging/<idea>/audio/ (gate preview per take). Great for retro games, UI and placeholders.", schema: || obj(json!({"preset": {"type":"string","enum":["pickup","coin","laser","shoot","explosion","powerup","hit","hurt","jump","blip","select","click","footstep","whoosh","ui_confirm","ui_back"]}, "variations": {"type":"integer"}, "seed": {"type":"integer"}, "name": {"type":"string"}, "durationScale": {"type":"number"}, "params": {"type":"object","description":"sfxr overrides: wave (square|saw|sine|noise), baseFreq, freqRamp, envAttack, envSustain, envDecay, envPunch, lpfFreq, hpfFreq, vibStrength, arpMod, repeatSpeed …"}, "kind": {"type":"string","enum":["sfx","ui"]}, "master": {"type":"boolean"}}), &["preset"]) },
    ToolDef { name: "sprite_tool", description: "2D sprite operations on PNGs in your staging folder: pack_atlas (atlas PNG + TexturePacker-style JSON with Unity rects), slice_grid (sheet → frames), pixelate, quantize_palette (default: style-bible palette), outline, trim, pad (power-of-two), palette_swap. Outputs are oxipng-optimised.", schema: || obj(json!({"op": {"type":"string","enum":["pack_atlas","slice_grid","pixelate","quantize_palette","outline","trim","pad","palette_swap"]}, "inputs": {"type":"array","items":{"type":"string"}}, "input": {"type":"string"}, "output": {"type":"string"}, "params": {"type":"object","description":"pack_atlas: padding, powerOfTwo, maxSize, trim, extrude · slice_grid: cellWidth+cellHeight or columns+rows, margin, spacing, skipEmpty, outputDir · pixelate: factor, hardAlpha, upscale, palette · quantize_palette: palette ([hex] or \"style-bible\"), dither · outline: color, thickness · trim: alphaThreshold · pad: pixels, powerOfTwo · palette_swap: map {\"#from\":\"#to\"}, tolerance"}}), &["op"]) },
    ToolDef { name: "blender_batch", description: "Headless Blender recipes (no GUI/add-on needed, one at a time machine-wide): unity_fbx_export (apply transforms, bottom-center pivot, -Z fwd/Y up, FBX Units Scale, no leaf bones, textures copied as sidecars), glb_to_fbx, decimate_lods (<name>_LOD0.._LODn so Unity builds an LODGroup), auto_uv (smart UV0 + optional lightmap UV1), apply_transforms, render_thumbnail (512px PNG returned as an image). FBX outputs are audited automatically.", schema: || obj(json!({"recipe": {"type":"string","enum":["unity_fbx_export","glb_to_fbx","decimate_lods","auto_uv","apply_transforms","render_thumbnail"]}, "input": {"type":"string"}, "output": {"type":"string","description":"default: _Staging/<idea>/<kind>/SM_<Name>.fbx etc."}, "params": {"type":"object","description":"pivot (bottom-center|keep), copyTextures, bakeAnimation, ratios [1,0.5,0.25], angleLimitDeg, islandMargin, lightmapUv, onlyMissing, size, samples, yawDeg, pitchDeg"}, "tier": {"type":"string"}, "timeoutSec": {"type":"integer"}}), &["recipe", "input"]) },
    ToolDef { name: "submit_for_review", description: "Submit a finished asset in _Staging/<idea-id>/<kind>/ to the human Tier-2 review queue. `assetId` must be the blueprint manifest id the file fulfils (wiring tasks wait for it). Runs the automated gate first (mesh audit, contact sheets, style check, UI matrix, loudness); failing assets are not queued.", schema: || obj(json!({"path": {"type":"string"}, "assetId": {"type":"string","description":"Blueprint asset manifest id (required when the idea has a blueprint)"}, "kind": {"type":"string","enum":["model","animation","sprite","ui","audio","vfx"]}, "tier": {"type":"string"}, "audioKind": {"type":"string","enum":["sfx","music","ui","ambience"]}, "spritePreview": {"type":"object","description":"Optional recorded sprite or animation sheet. Match the staged path and select its zero-based index.","additionalProperties":false,"required":["receipt","index"],"properties":{"receipt":{"type":"object","additionalProperties":false,"required":["kind","effect","capture","sha256"],"properties":{"kind":{"type":"string","enum":["sprite","animation_sheet"]},"effect":{"type":"string"},"capture":{"type":"string"},"sha256":{"type":"string"}}},"index":{"type":"integer","minimum":0,"maximum":63}}}, "notes": {"type":"string"}}), &["path", "assetId"]) },
    ToolDef { name: "unity_compile", description: "Refresh assets and compile scripts in Unity; returns every C# compiler error/warning with file:line. Run after every C# change and fix all errors before finishing.", schema: || obj(json!({"timeoutSec": {"type":"integer"}}), &[]) },
    ToolDef { name: "unity_console", description: "Recent Unity Console entries (logs, warnings, errors, exceptions with stack traces).", schema: || obj(json!({"sinceUtcMs": {"type":"integer"}, "limit": {"type":"integer"}, "minLevel": {"type":"string","enum":["log","warning","error"]}}), &[]) },
    ToolDef { name: "unity_screenshot", description: "Capture a PNG. For a saved scene pass scenePath (Assets/...unity) and view=camera. Required without a live Editor. Uses one active MainCamera or a root-relative cameraPath. Live Scene and Play Mode views omit scenePath. Use captures for a batch-only pose sequence returning PNG paths.", schema: || obj(json!({"view": {"type":"string","enum":["game","scene","camera"]}, "scenePath": {"type":"string"}, "cameraPath": {"type":"string"}, "captures":captures::schema(), "width": {"type":"integer"}, "height": {"type":"integer"}}), &[]) },
    ToolDef { name: "unity_play_mode", description: "Enter/exit/pause/resume/step Play Mode or read its status.", schema: || obj(json!({"action": {"type":"string","enum":["enter","exit","pause","resume","step","status"]}}), &["action"]) },
    ToolDef { name: "unity_create_asset", description: "Create a ScriptableObject asset (e.g. SoundBank, item data, event channel) of an existing C# type and set its serialized fields — never hand-write .asset YAML.", schema: || obj(json!({"type": {"type":"string"}, "path": {"type":"string","description":"Assets/_Project/.../Name.asset"}, "fields": {"type":"object"}, "overwrite": {"type":"boolean"}}), &["type", "path"]) },
    ToolDef { name: "unity_create_material", description: "Create a material for the active render pipeline (URP Lit / HDRP Lit / Standard) with colour, metallic/smoothness and texture maps.", schema: || obj(json!({"path": {"type":"string"}, "shader": {"type":"string"}, "color": {}, "metallic": {"type":"number"}, "smoothness": {"type":"number"}, "textures": {"type":"object"}, "emission": {}}), &["path"]) },
    ToolDef { name: "unity_import_settings", description: "Apply an import preset to an asset in Assets/: sprite-2d, sprite-ui, sprite-pixel (Point filter, uncompressed, no mipmaps), texture-albedo, texture-normal, texture-mask (linear roughness/metal/AO/height), texture-hdri (cubemap skybox from .hdr/.exr), model-prop, model-character (humanoid), model-animation (per-clip loop), audio-sfx, audio-music, audio-ui.", schema: || obj(json!({"path": {"type":"string"}, "preset": {"type":"string","enum":["sprite-2d","sprite-ui","sprite-pixel","texture-albedo","texture-normal","texture-mask","texture-hdri","model-prop","model-character","model-animation","audio-sfx","audio-music","audio-ui"]}, "humanoid": {"type":"boolean"}, "clips": {"type":"array","items":{"type":"object"}}, "pixelsPerUnit": {"type":"number"}, "overrides": {"type":"object"}}), &["path", "preset"]) },
    ToolDef { name: "unity_create_animator", description: "Create an Animator Controller from clips (FBX sub-assets or .anim): states, parameters, transitions and an optional 1D blend tree — never hand-write .controller YAML.", schema: || obj(json!({"path": {"type":"string"}, "clips": {"type":"array","items":{"type":"object"}}, "defaultState": {"type":"string"}, "parameters": {"type":"array","items":{"type":"object"}}, "transitions": {"type":"array","items":{"type":"object"}}, "blendTree": {"type":"object"}}), &["path", "clips"]) },
    ToolDef { name: "unity_package_add", description: "Add a Unity registry package via the Package Manager (e.g. com.unity.inputsystem, com.unity.cinemachine).", schema: || obj(json!({"name": {"type":"string"}, "version": {"type":"string"}}), &["name"]) },
    ToolDef { name: "unity_setup_project", description: "One-shot project setup: render pipeline asset (URP/HDRP), Input System, the _Project folder tree, and a Main scene in Build Settings.", schema: || obj(json!({"pipeline": {"type":"string","enum":["URP","HDRP","Builtin"]}, "inputSystem": {"type":"boolean"}, "companyName": {"type":"string"}, "productName": {"type":"string"}}), &[]) },
    ToolDef { name: "memory_append", description: "Save a concise reusable convention, pitfall or decision in your project role journal. Exclude credentials and private details.", schema: || obj(json!({"bullet": {"type":"string"}, "heading": {"type":"string"}}), &["bullet"]) },
    ToolDef { name: "report_progress", description: "Report a milestone to the studio UI (shown in your agent lane).", schema: || obj(json!({"message": {"type":"string"}, "percent": {"type":"integer"}}), &["message"]) },
];

pub fn list(role: Role) -> Vec<Value> {
    let mut v: Vec<Value> = TOOLS
        .iter()
        .filter(|t| role.may_call(t.name))
        .map(|t| json!({"name": t.name, "description": t.description, "inputSchema": (t.schema)()}))
        .collect();
    v.extend(crate::unity_extra::list(role));
    v.extend(crate::gen::list(role));
    v.extend(crate::accessibility::list(role));
    v.extend(crate::balance_tools::list(role));
    v.extend(crate::netcode_crash::list(role));
    v.extend(crate::design_tools::list(role));
    v.extend(crate::gameplay_design::list(role));
    v.extend(crate::knowledge::list(role));
    v.extend(crate::narrative_tools::list(role));
    v.extend(crate::music_tools::list(role));
    v.extend(crate::voice_tools::list(role));
    v.extend(crate::health::list(role));
    v.extend(crate::license_tools::list(role));
    v.extend(crate::release_tools::list(role));
    v.extend(crate::anim_vfx_tools::list(role));
    v.extend(crate::env_tools::list(role));
    v.extend(crate::qa_regress::list(role));
    v.extend(crate::ai_feel_tools::list(role));
    v.extend(crate::guardrail_tools::list(role));
    v.extend(crate::perf_tools::list(role));
    v.extend(crate::difficulty_tools::list(role));
    v.extend(crate::asset3d::list(role));
    v.extend(crate::extsrc_tools::list(role));
    v.extend(crate::flow_sketch::list(role));
    v.extend(crate::items_tools::list(role));
    v.extend(crate::studio_actions::list(role));
    v.extend(crate::dressing_physics::list(role));
    v.extend(crate::l10n_qa_tools::list(role));
    v.extend(crate::workspace_tools::list(role));
    v.extend(crate::world_tools::list(role));
    v.extend(crate::audio2d_tools::list(role));
    for tool in &mut v {
        if let Some(manifest)=tool["name"].as_str().and_then(|n|studio_core::module_path::tool_manifest(n,&tool["inputSchema"])) {
            tool["_meta"]["io.mags/contract"]=manifest;
        }
    }
    v
}

fn ok(v: Value) -> Value {
    let text = serde_json::to_string_pretty(&v).unwrap_or_default();
    let mut r = json!({"content": [{"type": "text", "text": text}], "isError": false});
    if v.is_object() {
        r["structuredContent"] = v;
    }
    r
}

/// Attach image blocks. Codex (0.177) sends the model only `structuredContent` (as text) when it
/// is present and drops image blocks, so it is removed whenever an image is attached — the
/// text block already carries the same JSON.
fn with_images(r: &mut Value, images: Vec<Value>) {
    if images.is_empty() {
        return;
    }
    if let Some(o) = r.as_object_mut() {
        o.remove("structuredContent");
    }
    if let Some(c) = r["content"].as_array_mut() {
        c.extend(images);
    }
}

fn err(msg: String) -> Value {
    json!({"content": [{"type": "text", "text": msg}], "isError": true})
}

fn s<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).filter(|s| !s.is_empty())
}

pub async fn call(ctx: Arc<Ctx>, name: &str, args: Value) -> Value {
    if let Some(r) = crate::plugin_tools::intercept(&ctx, name, &args).await {
        return r;
    }
    if !ctx.role.may_call(name) {
        return err(format!("tool `{name}` is not available to the {} role", ctx.role));
    }
    if let Some(why) = crate::unity_ai_play::guard(&ctx, name) {
        return err(why);
    }
    let task=std::env::var("STUDIO_TASK_ID").unwrap_or_default();
    let invocation=if let Some(idea)=ctx.idea.as_deref().filter(|_|!task.is_empty()) {
        match studio_core::blueprint::methods::Invocation::begin(&ctx.db,idea,&task,ctx.role,name,&args){
            Ok(v)=>v,
            Err(_)=>return err("The approved method binding changed. Refresh the task before calling this tool.".into()),
        }
    }else{None};
    match dispatch(ctx.clone(), name, args).await {
        Ok(mut v) => {
            let receipt_failed=invocation.is_some_and(|token|token.confirm(&ctx.db,&v).is_err());
            // Screenshots come back as real image content the model can see.
            let image = v.as_object_mut().and_then(|o| o.remove("__image")).and_then(|p| p.as_str().map(PathBuf::from));
            let inline = v.as_object_mut().and_then(|o| o.remove("__image_inline"));
            let mut r = ok(v);
            let mut images = vec![];
            if let Some(p) = image {
                if let Ok(bytes) = std::fs::read(&p) {
                    use base64::Engine;
                    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
                    images.push(json!({"type": "image", "data": data, "mimeType": "image/png"}));
                }
            }
            if let Some(i) = inline.filter(|i| i["data"].is_string()) {
                images.push(json!({"type": "image", "data": i["data"], "mimeType": i["mimeType"].as_str().unwrap_or("image/png")}));
            }
            with_images(&mut r, images);
            if receipt_failed {
                if let Some(items)=r["content"].as_array_mut() {
                    items.push(json!({"type":"text","text":"No successful method receipt was saved. Preserve the result, inspect the task, and reconcile before retrying any billed action."}));
                }
            }
            r
        }
        Err(e) => err(format!("{e:#}")),
    }
}

/// Validate an asset path argument: inside the worktree, under `Assets/_Project/`, with one of `exts`.
fn project_asset(ctx: &Ctx, a: &Value, key: &str, exts: &[&str]) -> Result<String> {
    let p = s(a, key).with_context(|| format!("{key} is required"))?;
    let (_, rel) = ctx.read_path(p)?;
    if !rel.starts_with("Assets/_Project/") {
        bail!("`{rel}` must be under Assets/_Project/");
    }
    if !exts.is_empty() && !exts.iter().any(|e| rel.to_ascii_lowercase().ends_with(e)) {
        bail!("`{rel}` must end with one of {exts:?}");
    }
    Ok(rel)
}

fn screenshot_scene(root: &std::path::Path, args: &mut Value) -> Result<Option<String>> {
    let Some(scene) = args.get("scenePath") else { return Ok(None) };
    let (abs, rel) = resolve_in_root(root, scene.as_str().context("scenePath must be a string")?)?;
    if !rel.starts_with("Assets/") || !rel.to_ascii_lowercase().ends_with(".unity") || !abs.is_file() {
        bail!("scenePath must name an existing scene under Assets/ with extension .unity");
    }
    if args["view"] == "scene" {
        bail!("Omit scenePath for a live Scene view, or use view=camera for the saved scene.");
    }
    if args.get("view").is_none() {
        args["view"] = json!("camera");
    }
    args["scenePath"] = json!(rel);
    Ok(Some(rel))
}

fn verify_screenshot_scene(requested: Option<&str>, response: &Value) -> Result<()> {
    if let Some(path) = requested {
        if response["scenePath"].as_str() != Some(path) || !response["cameraPath"].as_str().is_some_and(|p| !p.is_empty()) {
            bail!("Unity did not confirm a camera in {path}. Check the scene and update AgentBridge to 0.10.4 or newer.");
        }
    }
    Ok(())
}

/// Compiler messages rendered like csc output so the stall watchdog can spot repeats.
fn compile_summary(r: &Value) -> String {
    let mut out = vec![];
    for (sev, key) in [("error", "errors"), ("warning", "warnings")] {
        for m in r.get(key).and_then(Value::as_array).cloned().unwrap_or_default() {
            out.push(format!(
                "{}({},{}): {sev} {}: {}",
                m["file"].as_str().unwrap_or("?"),
                m["line"],
                m["column"],
                m["code"].as_str().unwrap_or(""),
                m["message"].as_str().unwrap_or("")
            ));
        }
    }
    if out.is_empty() {
        "Build succeeded · 0 Error(s)".into()
    } else {
        out.join("\n")
    }
}

impl Ctx {
    /// Resolve an agent-supplied path for reading (must stay in the worktree).
    pub fn read_path(&self, p: &str) -> Result<(PathBuf, String)> {
        Ok(resolve_in_root(&self.worktree, p)?)
    }

    /// Resolve for writing: worktree + role allowlist.
    pub fn write_path(&self, p: &str) -> Result<(PathBuf, String)> {
        let (abs, rel) = self.read_path(p)?;
        match WriteGuard::new(self.role, self.idea.as_deref()).check_rel(&rel) {
            Verdict::Allowed => Ok((abs, rel)),
            Verdict::Denied(why) => bail!(why),
        }
    }

    pub fn bridge(&self) -> UnityBridge {
        let mut b = UnityBridge::new(&self.worktree, self.cfg.unity.editor_path.clone());
        b.eval_cli = self.cfg.unity.eval_cli.clone();
        b
    }

    pub fn bridge_opts(&self, secs: u64) -> CallOptions {
        CallOptions { timeout: Duration::from_secs(secs), role: self.role.dir().into(), allow_batch: self.cfg.unity.allow_batch }
    }

    pub fn previews_dir(&self, sub: &str) -> PathBuf {
        let idea = self.idea.clone().unwrap_or_else(|| "adhoc".into());
        self.project.join(".gamedev-studio").join("previews").join(idea).join(sub)
    }
}

fn assets_path(rel: &str) -> Result<()> {
    if !(rel.starts_with("Assets/") || rel.starts_with("Packages/")) {
        bail!("`{rel}` is not a Unity asset path (must start with Assets/)");
    }
    Ok(())
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(f).await?
}

pub(crate) fn render_ui_resolution_matrix(
    ctx: &Ctx,
    kind: studio_core::tool_preview::Kind,
    source: &Path,
    mut options: studio_media::uxml::MatrixOptions,
) -> Result<Value> {
    let scratch = tempfile::Builder::new().prefix("mags-ui-matrix-").tempdir()?;
    options.out_dir = Some(scratch.path().to_owned());
    let mut report = studio_media::uxml::render_matrix(source, &options)?;
    let names = report.per_resolution.iter().map(|resolution| {
        resolution.png_path.as_deref().and_then(Path::file_name).and_then(|name| name.to_str())
            .context("Missing UI matrix wireframe")
    }).collect::<Result<Vec<_>>>()?;
    let idea = ctx.idea.as_deref().unwrap_or("adhoc");
    let archived = studio_core::tool_preview::write_ui_wireframes(
        kind, &ctx.project, &ctx.worktree, idea, ctx.role, scratch.path(), &names,
    ).and_then(|receipt| {
        let files = receipt.resolve(&ctx.project, &ctx.worktree, idea, ctx.role)?;
        anyhow::ensure!(files.len() == report.per_resolution.len(), "Incomplete UI matrix preview");
        Ok((receipt, files))
    });
    match archived {
        Ok((receipt, files)) => {
            for (resolution, file) in report.per_resolution.iter_mut().zip(files) {
                resolution.png_path = Some(ctx.project.join(file.relative));
            }
            let mut result = serde_json::to_value(report)?;
            if ctx.idea.is_some() {
                result["previewReceipt"] = serde_json::to_value(receipt)?;
            }
            Ok(result)
        }
        Err(error) => {
            tracing::warn!(%error, "Could not archive UI resolution matrix");
            let mut result = serde_json::to_value(report)?;
            let _ = scratch.keep();
            result["previewStatus"] = json!("Wireframes were rendered locally. Workflow Review could not archive them.");
            Ok(result)
        }
    }
}

async fn dispatch(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    match name {
        "game_context_snapshot" => {
            let opts = studio_core::context::SnapshotOptions {
                include_memories: a.get("includeMemories").and_then(Value::as_bool).unwrap_or(true),
                max_chars: a.get("maxChars").and_then(Value::as_u64).map(|n| n as usize).unwrap_or(14_000).clamp(2_000, 60_000),
                ..Default::default()
            };
            let c = ctx.clone();
            let text = blocking(move || studio_core::context::snapshot(&c.worktree, Some(&c.db), opts)).await?;
            Ok(json!({ "snapshot": text }))
        }
        "gdd_and_symbol_indexer" => {
            let c = ctx.clone();
            blocking(move || {
                let mut idx = studio_core::index::SymbolIndex::open(&c.worktree)?;
                let stats = idx.refresh()?;
                let limit = a.get("limit").and_then(Value::as_u64).unwrap_or(20).min(200) as usize;
                if let Some(g) = s(&a, "guid") {
                    return Ok(json!({ "asset": idx.asset_by_guid(g)?, "stats": stats }));
                }
                let q = s(&a, "query").unwrap_or_default();
                let scope = s(&a, "scope").unwrap_or("all");
                let mut out = json!({ "stats": stats });
                if matches!(scope, "symbols" | "all") {
                    let hits=idx.search_symbols(q, s(&a, "kind"), limit)?;
                    out["serializedComponents"]=json!(idx.bindings(&hits,limit)?);
                    out["symbols"]=json!(hits);
                }
                if matches!(scope, "gdd" | "all") {
                    out["gdd"] = json!(idx.search_gdd(q, limit)?);
                }
                if matches!(scope, "assets" | "all") {
                    out["assets"] = json!(idx.assets_like(q, limit)?);
                }
                Ok(out)
            })
            .await
        }
        "unity_scene_graph" => {
            let mut args = a.clone();
            for k in ["scenePath", "prefabPath"] {
                if let Some(p) = s(&a, k) {
                    let (_, rel) = ctx.read_path(p)?;
                    assets_path(&rel)?;
                    args[k] = json!(rel);
                }
            }
            ctx.bridge().call("scene_graph", args, &ctx.bridge_opts(60)).await?.into_result()
        }
        "unity_prefab_wire" => {
            let mut args = a.clone();
            for k in ["assetPath", "saveAs", "fromModel", "prefab"] {
                if let Some(p) = s(&a, k) {
                    let (_, rel) = ctx.read_path(p)?;
                    assets_path(&rel)?;
                    args[k] = json!(rel);
                }
            }
            ctx.bridge().call("prefab_wire", args, &ctx.bridge_opts(120)).await?.into_result()
        }
        "unity_live_eval" => {
            let code = s(&a, "code").context("code is required")?;
            let secs = a.get("timeoutSec").and_then(Value::as_u64).unwrap_or(60).min(600);
            ctx.bridge().eval(code, &ctx.bridge_opts(secs)).await
        }
        "unity_run_tests" => {
            let r = ctx.bridge().call("run_tests", a.clone(), &ctx.bridge_opts(1800)).await?.into_result()?;
            crate::release_tools::record_tests(&ctx, &a, &r);
            Ok(r)
        }
        "unity_input_replay" => {
            let mut args = a.clone();
            let (_, rel) = ctx.read_path(s(&a, "replayPath").context("replayPath is required")?)?;
            args["replayPath"] = json!(rel);
            let r = ctx.bridge().call("input_replay", args, &ctx.bridge_opts(600)).await?.into_result()?;
            let _ = ctx.db.telemetry(ctx.idea.as_deref(), None, Some(ctx.role), "input_replay", r.get("peakSpeed").and_then(Value::as_f64), Some(&r));
            Ok(r)
        }
        "unity_profiler_gate" => {
            let seconds = a.get("seconds").and_then(Value::as_f64).unwrap_or(5.0).clamp(1.0, 120.0);
            let mut args = json!({ "seconds": seconds, "warmupSeconds": 1.0 });
            if let Some(p) = s(&a, "scenePath") {
                let (_, rel) = ctx.read_path(p)?;
                args["scenePath"] = json!(rel);
            }
            let r = ctx.bridge().call("profiler_capture", args, &ctx.bridge_opts(600)).await?.into_result()?;
            let gate = profiler_gate(&r, &a);
            let _ = ctx.db.telemetry(ctx.idea.as_deref(), None, Some(ctx.role), "frame_ms_p95", r.pointer("/frameTimeMs/p95").and_then(Value::as_f64), Some(&r));
            let regression = studio_core::perf::record_profiler_run(&ctx.db, ctx.idea.as_deref(), &r, &gate).ok().flatten();
            Ok(json!({ "capture": r, "gate": gate, "regression": regression }))
        }
        "mesh_budget_and_rig_auditor" => {
            let (abs, _) = ctx.read_path(s(&a, "path").context("path is required")?)?;
            blocking(move || {
                let budget = crate::gate::budget(s(&a, "tier"), a.get("budget"))?;
                Ok(serde_json::to_value(studio_mesh::audit::audit(&abs, &budget)?)?)
            })
            .await
        }
        "animation_contact_sheet_renderer" => {
            let (abs, source) = ctx.read_path(s(&a, "path").context("path is required")?)?;
            blocking(move || {
                let mut opts = studio_mesh::contact_sheet::ContactSheetOptions::default();
                if let Some(c) = a.get("clips").and_then(Value::as_array) {
                    opts.clips = c.iter().filter_map(Value::as_str).map(str::to_owned).collect();
                }
                if let Some(b) = a.get("rootMotion").and_then(Value::as_bool) {
                    opts.root_motion = b;
                }
                if let Some(b) = a.get("showSkeleton").and_then(Value::as_bool) {
                    opts.show_skeleton = b;
                }
                let scratch = tempfile::tempdir()?;
                let (mut report, glb_sha256) = {
                    let model_dir = tempfile::tempdir()?;
                    let snapshot = motion_glb_snapshot(&abs, model_dir.path())?;
                    let input = snapshot.as_ref().map_or(abs.as_path(), |(path, _)| path);
                    let report = studio_mesh::contact_sheet::render_contact_sheets(input, scratch.path(), &opts)?;
                    (report, snapshot.map(|(_, sha)| sha))
                };
                let names = report.sheets.iter().map(|sheet| {
                    sheet.png_path.file_name().and_then(|name| name.to_str()).context("Invalid motion contact sheet filename")
                }).collect::<Result<Vec<_>>>()?;
                let layouts: Vec<_> = report.sheets.iter().map(|sheet| studio_core::tool_preview::MotionLayout {
                    clip: sheet.clip.clone(),
                    angles: sheet.angle_names.clone(),
                    times_s: sheet.frame_times_s.clone(),
                    cell_width: sheet.cell_width,
                    cell_height: sheet.cell_height,
                    header_height: studio_mesh::contact_sheet::HEADER_HEIGHT,
                    root_displacements_m: sheet.root_displacements_m.clone(),
                    loop_seam: sheet.loop_seam_error.as_ref().and_then(|seam| {
                        studio_core::tool_preview::MotionSeam::measured(seam.position_m, seam.rotation_deg)
                    }),
                }).collect();
                let motion = studio_core::tool_preview::RecordedMotion { layouts, glb_sha256 };
                let idea = ctx.idea.as_deref().unwrap_or("adhoc");
                let archived = studio_core::tool_preview::write_motion_contact_sheets(
                    &ctx.project, &ctx.worktree, idea, ctx.role, scratch.path(), &names, &motion,
                ).and_then(|receipt| {
                    let files = receipt.resolve(&ctx.project, &ctx.worktree, idea, ctx.role)?;
                    anyhow::ensure!(files.len() == report.sheets.len(), "Incomplete motion contact sheets");
                    Ok((receipt, files))
                });
                let mut result = match archived {
                    Ok((receipt, files)) => {
                        for (sheet, file) in report.sheets.iter_mut().zip(files) {
                            sheet.png_path = ctx.project.join(file.relative);
                        }
                        let mut result = serde_json::to_value(report)?;
                        if ctx.idea.is_some() {
                            result["previewReceipt"] = serde_json::to_value(receipt)?;
                        }
                        result
                    }
                    Err(error) => {
                        tracing::warn!(%error, "Could not archive the motion contact sheets");
                        let mut result = serde_json::to_value(report)?;
                        // Preserve this request's original images for the returned paths.
                        let _ = scratch.keep();
                        result["previewStatus"] = json!("Rendered locally. Workflow Review could not archive these contact sheets.");
                        result
                    }
                };
                result["source"] = json!(source);
                if let Some(sha) = motion.glb_sha256 {
                    result["sourceGlbSha256"] = json!(sha);
                }
                Ok(result)
            })
            .await
        }
        "style_bible_checker" => {
            let (abs, _) = ctx.read_path(s(&a, "path").context("path is required")?)?;
            let style_dir = ctx.worktree.join(".gamedev-agent/style-bible");
            let previews = ctx.previews_dir("style");
            let threshold = a.get("threshold").and_then(Value::as_f64).unwrap_or(0.55) as f32;
            blocking(move || crate::gate::style_check(&abs, &style_dir, &previews, threshold)).await
        }
        "ui_resolution_matrix_renderer" => {
            let (abs, _) = ctx.read_path(s(&a, "uxmlPath").context("uxmlPath is required")?)?;
            let mut options = studio_media::uxml::MatrixOptions::default();
            if let Some(percent) = a.get("safeZonePct") {
                let percent = percent.as_f64().filter(|percent| (0.0..=50.0).contains(percent))
                    .context("safeZonePct must be between 0 and 50")?;
                options.safe_zone_pct = percent as f32;
            }
            if let Some(mode) = a.get("scaleMode") {
                match mode.as_str() {
                    Some("scale-with-screen-size") => {}
                    Some("constant-pixel-size") => {
                        options.scale_mode = studio_media::uxml::ScaleMode::ConstantPixelSize { scale: 1.0 };
                    }
                    _ => bail!("Unknown UI scale mode"),
                }
            }
            blocking(move || render_ui_resolution_matrix(&ctx, studio_core::tool_preview::Kind::UiResolutionMatrix, &abs, options)).await
        }
        "audio_batch_master" => {
            let kind = studio_media::audio::AudioKind::parse(s(&a, "kind").unwrap_or("sfx")).context("unknown audio kind")?;
            let mut inputs = vec![];
            let mut out_dir = None;
            for p in a.get("inputs").and_then(Value::as_array).cloned().unwrap_or_default() {
                let p = p.as_str().context("inputs must be strings")?;
                let (abs, rel) = ctx.write_path(p)?;
                let dir_rel = format!("{}/mastered", rel.rsplit_once('/').map(|(d, _)| d).unwrap_or("."));
                let (dir_abs, _) = ctx.write_path(&format!("{dir_rel}/.probe"))?;
                out_dir.get_or_insert(dir_abs.parent().unwrap().to_path_buf());
                inputs.push(abs);
            }
            let out_dir = out_dir.context("no inputs")?;
            let kind_name = s(&a, "kind").unwrap_or("sfx").to_owned();
            let c2 = ctx.clone();
            let kind_for_meta = kind_name.clone();
            let mut out = blocking(move || {
                let mut opts = studio_media::audio::MasterOptions::new(kind, &out_dir);
                opts.target_lufs = a.get("targetLufs").and_then(Value::as_f64).map(|v| v as f32);
                opts.make_loop = a.get("loop").and_then(Value::as_bool).unwrap_or(false);
                if let Some(ms) = a.get("crossfadeMs").and_then(Value::as_u64) {
                    opts.crossfade_ms = ms as u32;
                }
                opts.output = match s(&a, "output") {
                    Some("wav") => studio_media::audio::OutputFormat::Wav,
                    Some("ogg") => studio_media::audio::OutputFormat::Ogg,
                    _ => studio_media::audio::OutputFormat::Auto,
                };
                let results: Vec<Value> = studio_media::audio::master_batch(&inputs, &opts)
                    .into_iter()
                    .map(|r| match r {
                        Ok(rep) => serde_json::to_value(rep).unwrap_or(Value::Null),
                        Err(e) => json!({ "error": e }),
                    })
                    .collect();
                Ok(json!({ "results": results, "kind": kind_name }))
            })
            .await?;
            // remember the mastering kind so submit_for_review gates against the same loudness target
            for r in out["results"].as_array().cloned().unwrap_or_default() {
                if let Some(o) = r.get("output").and_then(Value::as_str) {
                    if let Ok((_, rel)) = c2.read_path(o) {
                        let _ = c2.db.meta_set(&format!("master-kind:{rel}"), &kind_for_meta);
                    }
                }
            }
            out["note"] = json!("submit the mastered files (with assetId); the gate checks them against this kind's loudness target");
            Ok(out)
        }
        "localization_string_extractor" => {
            let mut paths = vec![];
            for p in a.get("paths").and_then(Value::as_array).cloned().unwrap_or_default() {
                paths.push(ctx.read_path(p.as_str().context("paths must be strings")?)?.0);
            }
            let table = s(&a, "table").unwrap_or("UI").to_owned();
            let write = a.get("write").and_then(Value::as_bool).unwrap_or(false);
            let csv_rel = format!("Assets/_Project/Localization/{}.csv", studio_core::db::slugify(&table, 40));
            let csv_abs = if write { Some(ctx.write_path(&csv_rel)?.0) } else { None };
            let root = ctx.worktree.clone();
            let mut out = blocking(move || {
                let rep = studio_media::localization::extract(&root, &paths)?;
                let mut v = json!({ "extracted": serde_json::to_value(&rep)? });
                if let Some(csv) = csv_abs {
                    std::fs::create_dir_all(csv.parent().unwrap())?;
                    let w = studio_media::localization::write_table_csv(&csv, &rep.entries, "English(en)")?;
                    v["table"] = serde_json::to_value(w)?;
                }
                Ok(v)
            })
            .await?;
            if write && a.get("sync").and_then(Value::as_bool).unwrap_or(false) {
                let r = ctx
                    .bridge()
                    .call("localization_sync", json!({ "csvPath": csv_rel, "tableCollection": table, "locale": "en" }), &ctx.bridge_opts(120))
                    .await?
                    .into_result()?;
                out["sync"] = r;
            }
            Ok(out)
        }
        "blender_queue_lock" => {
            if a.get("listTools").and_then(Value::as_bool).unwrap_or(false) {
                return ctx.blender.list_tools().await;
            }
            let tool = s(&a, "tool").context("tool (or listTools:true) is required")?;
            let secs = a.get("timeoutSec").and_then(Value::as_u64).unwrap_or(300).min(1800);
            ctx.blender.call(tool, a.get("arguments").cloned().unwrap_or(json!({})), Duration::from_secs(secs)).await
        }
        "unity_compile" => {
            let secs = a.get("timeoutSec").and_then(Value::as_u64).unwrap_or(180).clamp(30, 1800);
            let mut r = ctx.bridge().call("compile", json!({ "timeoutSec": secs }), &ctx.bridge_opts(secs + 30)).await?.into_result()?;
            crate::release_tools::record_compile(&ctx, &r);
            let summary = compile_summary(&r);
            r["summary"] = json!(summary);
            Ok(r)
        }
        "unity_console" => ctx.bridge().call("console", a, &ctx.bridge_opts(30)).await?.into_result(),
        "unity_screenshot" => {
            let mut args = a.clone();
            if args.get("width").is_none() {
                args["width"] = json!(960);
                args["height"] = json!(540);
            }
            let requested = screenshot_scene(&ctx.worktree, &mut args)?;
            captures::validate(&args)?;
            let seconds = if args.get("captures").is_some() { 300 } else { 60 };
            let mut r = ctx.bridge().call("screenshot", args.clone(), &ctx.bridge_opts(seconds)).await?.into_result()?;
            captures::verify(&args, &r)?;
            verify_screenshot_scene(requested.as_deref(), &r)?;
            if let Some(p) = r.get("path").and_then(Value::as_str).map(str::to_owned) {
                r["__image"] = json!(p);
            }
            Ok(r)
        }
        "unity_play_mode" => ctx.bridge().call("play_mode", a, &ctx.bridge_opts(120)).await?.into_result(),
        "unity_create_asset" => {
            let mut args = a.clone();
            args["path"] = json!(project_asset(&ctx, &a, "path", &[".asset"])?);
            ctx.bridge().call("create_asset", args, &ctx.bridge_opts(60)).await?.into_result()
        }
        "unity_create_material" => {
            let mut args = a.clone();
            args["path"] = json!(project_asset(&ctx, &a, "path", &[".mat"])?);
            ctx.bridge().call("create_material", args, &ctx.bridge_opts(60)).await?.into_result()
        }
        "unity_import_settings" => {
            let mut args = a.clone();
            let (_, rel) = ctx.read_path(s(&a, "path").context("path is required")?)?;
            assets_path(&rel)?;
            args["path"] = json!(rel);
            ctx.bridge().call("import_settings", args, &ctx.bridge_opts(300)).await?.into_result()
        }
        "unity_create_animator" => {
            let mut args = a.clone();
            args["path"] = json!(project_asset(&ctx, &a, "path", &[".controller"])?);
            ctx.bridge().call("create_animator", args, &ctx.bridge_opts(120)).await?.into_result()
        }
        "unity_package_add" => {
            let name = s(&a, "name").context("name is required")?;
            let ok_name = regex::Regex::new(r"^com\.[a-z0-9][a-z0-9._-]*$").unwrap().is_match(name);
            if !ok_name {
                bail!("only Unity registry package names are allowed (e.g. com.unity.inputsystem), not URLs or paths");
            }
            ctx.bridge().call("package_add", a, &ctx.bridge_opts(600)).await?.into_result()
        }
        "unity_setup_project" => ctx.bridge().call("setup_project", a, &ctx.bridge_opts(600)).await?.into_result(),
        "submit_for_review" => crate::gate::submit(ctx, a).await,
        "asset_library_search" => crate::assets::library_search(ctx, a).await,
        "asset_library_fetch" => crate::assets::library_fetch(ctx, a).await,
        "sfx_generate" => crate::assets::sfx_generate(ctx, a).await,
        "sprite_tool" => crate::assets::sprite_tool(ctx, a).await,
        "blender_batch" => crate::assets::blender_batch(ctx, a).await,
        "memory_append" => {
            let bullet = s(&a, "bullet").context("bullet is required")?;
            if bullet.len() > 400 {
                bail!("keep memory bullets concise (≤ 400 chars)");
            }
            ctx.db.record_memory(ctx.role, bullet, s(&a, "heading"))?;
            Ok(json!({ "appended": true, "storage": "project-role-journal" }))
        }
        "report_progress" => {
            let msg = s(&a, "message").context("message is required")?;
            let pct = a.get("percent").and_then(Value::as_i64).map(|p| p.clamp(0, 100));
            let id = ctx.db.report_progress(ctx.role, ctx.idea.as_deref(), msg, pct)?;
            Ok(json!({ "recorded": id }))
        }
        other if crate::gen::handles(other) => crate::gen::dispatch(ctx, other, a).await,
        other if crate::design_tools::handles(other) => crate::design_tools::run(ctx, other, a).await,
        other if crate::gameplay_design::handles(other) => crate::gameplay_design::run(ctx, other, a).await,
        other if crate::knowledge::handles(other) => crate::knowledge::dispatch(ctx, other, a).await,
        other if crate::narrative_tools::handles(other) => crate::narrative_tools::dispatch(ctx, other, a).await,
        other if crate::music_tools::handles(other) => crate::music_tools::dispatch(ctx, other, a).await,
        other if crate::voice_tools::handles(other) => crate::voice_tools::dispatch(ctx, other, a).await,
        other if crate::health::handles(other) => crate::health::dispatch(ctx, other, a).await,
        other if crate::license_tools::handles(other) => crate::license_tools::dispatch(ctx, other, a).await,
        other if crate::release_tools::handles(other) => crate::release_tools::dispatch(ctx, other, a).await,
        other if crate::anim_vfx_tools::handles(other) => crate::anim_vfx_tools::dispatch(ctx, other, a).await,
        other if crate::env_tools::handles(other) => crate::env_tools::dispatch(ctx, other, a).await,
        other if crate::qa_regress::handles(other) => crate::qa_regress::dispatch(ctx, other, a).await,
        other if crate::ai_feel_tools::handles(other) => crate::ai_feel_tools::dispatch(ctx, other, a).await,
        other if crate::guardrail_tools::handles(other) => crate::guardrail_tools::dispatch(ctx, other, a).await,
        other if crate::perf_tools::handles(other) => crate::perf_tools::dispatch(ctx, other, a).await,
        other if crate::difficulty_tools::handles(other) => crate::difficulty_tools::dispatch(ctx, other, a).await,
        other if crate::l10n_qa_tools::handles(other) => crate::l10n_qa_tools::dispatch(ctx, other, a).await,
        other if crate::workspace_tools::handles(other) => crate::workspace_tools::dispatch(ctx, other, a).await,
        other if crate::asset3d::handles(other) => crate::asset3d::dispatch(ctx, other, a).await,
        other if crate::extsrc_tools::handles(other) => crate::extsrc_tools::dispatch(ctx, other, a).await,
        other if crate::flow_sketch::handles(other) => crate::flow_sketch::dispatch(ctx, other, a).await,
        other if crate::items_tools::handles(other) => crate::items_tools::dispatch(ctx, other, a).await,
        other if crate::studio_actions::handles(other) => crate::studio_actions::dispatch(ctx, other, a).await,
        other if crate::dressing_physics::handles(other) => crate::dressing_physics::dispatch(ctx, other, a).await,
        other if crate::world_tools::handles(other) => crate::world_tools::dispatch(ctx, other, a).await,
        other if crate::audio2d_tools::handles(other) => crate::audio2d_tools::dispatch(ctx, other, a).await,
        other => {
            if let Some(r) = crate::accessibility::dispatch(ctx.clone(), other, a.clone()).await {
                return r;
            }
            match crate::unity_extra::dispatch(ctx.clone(), other, a.clone()).await {
                Some(r) => r,
                None => match crate::balance_tools::dispatch(ctx.clone(), other, a.clone()).await {
                    Some(r) => r,
                    None => match crate::netcode_crash::dispatch(ctx, other, a).await {
                        Some(r) => r,
                        None => bail!("unknown tool `{other}`"),
                    },
                },
            }
        }
    }
}

/// Give the rendered bytes a revision only when the complete binary container
/// fits the review bound and has no external resources. The renderer opens the
/// private copy, so concurrent project edits cannot change the captured poses.
fn motion_glb_snapshot(path: &Path, scratch: &Path) -> Result<Option<(PathBuf, String)>> {
    use studio_core::review::{forge, resources};

    if !path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("glb")) {
        return Ok(None);
    }
    let file = std::fs::File::open(path)?;
    if file.metadata()?.len() > forge::LIMIT {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    file.take(forge::LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > forge::LIMIT || !bytes.starts_with(b"glTF") {
        return Ok(None);
    }
    if !matches!(resources::gltf_review_resources_from_slice(&bytes), Ok(paths) if paths.is_empty()) {
        return Ok(None);
    }
    let snapshot = scratch.join(path.file_name().context("Invalid motion model name")?);
    std::fs::write(&snapshot, &bytes)?;
    Ok(Some((snapshot, forge::digest(&bytes))))
}

/// Evaluate a profiler capture against budgets (defaults: p95 ≤ 16.6 ms).
pub fn profiler_gate(r: &Value, a: &Value) -> Value {
    let max_ms = a.get("maxFrameMsP95").and_then(Value::as_f64).unwrap_or(16.6);
    let max_dc = a.get("maxDrawCalls").and_then(Value::as_f64);
    let max_gc = a.get("maxGcAllocBytesPerFrame").and_then(Value::as_f64);
    let p95 = r.pointer("/frameTimeMs/p95").and_then(Value::as_f64);
    let mut failures = vec![];
    if r.get("frames").and_then(Value::as_u64) == Some(0) {
        failures.push("capture recorded 0 frames".to_string());
    }
    if r.get("available") == Some(&json!(false)) || r.pointer("/frameTimeMs/available") == Some(&json!(false)) {
        failures.push("profiler counters unavailable (run with graphics / in the Editor, not -nographics)".to_string());
    }
    match p95 {
        Some(v) if v > max_ms => failures.push(format!("frame time p95 {v:.2} ms > {max_ms} ms")),
        None => failures.push("frame time unavailable".to_string()),
        _ => {}
    }
    for (metric, label, unit, budget) in [
        ("drawCalls", "draw calls", "", max_dc),
        ("gcAllocBytesPerFrame", "GC alloc/frame", " B", max_gc),
    ] {
        if let Some(limit) = budget {
            let counter = &r[metric];
            let maximum = counter["max"]
                .as_f64()
                .filter(|_| counter["available"].as_bool() != Some(false));
            match maximum {
                Some(value) if value > limit => {
                    failures.push(format!("{label} max {value:.0}{unit} > {limit}{unit}"));
                }
                None => failures.push(format!("{label} unavailable")),
                _ => {}
            }
        }
    }
    json!({ "pass": failures.is_empty(), "failures": failures, "budgets": { "maxFrameMsP95": max_ms, "maxDrawCalls": max_dc, "maxGcAllocBytesPerFrame": max_gc } })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_glb_receipt_matches_the_private_render_input() -> Result<()> {
        fn binary_glb(json: &[u8]) -> Vec<u8> {
            let len = json.len().next_multiple_of(4);
            let mut bytes = b"glTF".to_vec();
            bytes.extend(2u32.to_le_bytes());
            bytes.extend(((20 + len) as u32).to_le_bytes());
            bytes.extend((len as u32).to_le_bytes());
            bytes.extend(b"JSON");
            bytes.extend(json);
            bytes.resize(20 + len, b' ');
            bytes
        }

        let source = tempfile::tempdir()?;
        let path = source.path().join("Beacon.GLB");
        let model = binary_glb(br#"{"asset":{"version":"2.0"}}"#);
        std::fs::write(&path, &model)?;
        let scratch = tempfile::tempdir()?;
        let (snapshot, sha) = motion_glb_snapshot(&path, scratch.path())?.unwrap();
        assert_eq!(snapshot.file_name(), path.file_name());

        let external = binary_glb(br#"{"asset":{"version":"2.0"},"images":[{"uri":"skin.png"}]}"#);
        std::fs::write(&path, external)?;
        assert!(motion_glb_snapshot(&path, scratch.path())?.is_none());
        assert_eq!(std::fs::read(snapshot)?, model);
        assert_eq!(sha, studio_core::review::forge::digest(&model));

        let fbx = source.path().join("Beacon.fbx");
        assert!(motion_glb_snapshot(&fbx, scratch.path())?.is_none());
        let opaque = source.path().join("opaque.glb");
        std::fs::write(&opaque, br#"{"asset":{"version":"2.0"}}"#)?;
        assert!(motion_glb_snapshot(&opaque, scratch.path())?.is_none());
        Ok(())
    }


    #[test]
    fn screenshot_requires_the_requested_scene_and_a_confirmed_camera() {
        let requested = Some("Assets/A.unity");
        assert!(verify_screenshot_scene(None, &json!({})).is_ok());
        for r in [json!({}), json!({"scenePath":"Assets/A.unity"}),
                  json!({"scenePath":"Assets/B.unity","cameraPath":"Main Camera"})] {
            assert!(verify_screenshot_scene(requested, &r).is_err());
        }
        assert!(verify_screenshot_scene(requested, &json!({"scenePath":"Assets/A.unity","cameraPath":"Main Camera"})).is_ok());
    }

    /// Every tool the MCP server can serve (plugin tools are per-project and excluded).
    fn registry() -> Vec<&'static str> {
        let mut v: Vec<&'static str> = TOOLS.iter().map(|t| t.name).collect();
        v.extend(crate::unity_extra::names());
        v.extend(crate::gen::names());
        v.extend(crate::accessibility::names());
        v.extend(crate::balance_tools::names());
        v.extend(crate::netcode_crash::names());
        v.extend(crate::design_tools::names());
        v.extend(crate::gameplay_design::names());
        v.extend(crate::narrative_tools::names());
        v.extend(crate::health::names());
        v.extend(crate::license_tools::names());
        v.extend(crate::anim_vfx_tools::names());
        v.extend(crate::env_tools::names());
        v.extend(crate::qa_regress::names());
        v.extend(crate::music_tools::names());
        v.extend(crate::ai_feel_tools::names());
        v.extend(crate::guardrail_tools::names());
        v.extend(crate::perf_tools::names());
        v.extend(crate::difficulty_tools::names());
        v.extend(crate::voice_tools::names());
        v.extend(crate::asset3d::names());
        v.extend(crate::flow_sketch::names());
        v.extend(crate::items_tools::names());
        v.extend(crate::studio_actions::names());
        v.extend(crate::release_tools::names());
        v.extend(crate::dressing_physics::names());
        v.extend(crate::l10n_qa_tools::names());
        v.extend(crate::workspace_tools::names());
        v.extend(crate::extsrc_tools::names());
        v.extend(crate::world_tools::names());
        v.extend(crate::audio2d_tools::names());
        if crate::knowledge::handles("knowledge_search") {
            v.push("knowledge_search");
        }
        v
    }

    /// (a) role tools exist (role_scoped_listing) · (b) every served tool belongs to a role ·
    /// (c) every tool is in the planners' capability catalog and the catalog names no unknown tool.
    #[test]
    fn registry_roles_and_catalog_agree() {
        use studio_core::roles::{ALL_ROLES, COMMON_TOOLS};
        let reg = registry();
        let mut dups = reg.clone();
        dups.sort();
        let n = dups.len();
        dups.dedup();
        assert_eq!(n, dups.len(), "a tool name is registered twice");
        for t in &reg {
            assert!(COMMON_TOOLS.contains(t) || ALL_ROLES.iter().any(|r| r.tools().contains(t)), "`{t}` is served but no role may call it — assign it in roles.rs or remove it");
        }
        let catalog: Vec<&str> = studio_core::capability_catalog::tools().collect();
        for t in &reg {
            assert!(catalog.contains(t), "`{t}` is missing from studio-core/src/capability_catalog.rs (planners would not know it exists)");
        }
        for t in &catalog {
            assert!(reg.contains(t), "the capability catalog names `{t}`, which no module serves");
        }
    }

    /// (d) docs/agent-tool-parity.md: every public Studio method is triaged, no row is left
    /// "missing", and every tool the table names exists.
    #[test]
    fn parity_doc_covers_every_studio_action() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let doc = std::fs::read_to_string(root.join("docs/agent-tool-parity.md")).expect("docs/agent-tool-parity.md");
        let reg = registry();
        let mut missing_rows = vec![];
        for line in doc.lines().filter(|l| l.starts_with('|') && !l.starts_with("|---") && !l.starts_with("| Action")) {
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            let status = cells.get(4).copied().unwrap_or_default();
            if status.is_empty() || status.eq_ignore_ascii_case("missing") {
                missing_rows.push(line.to_owned());
            }
            // the tools column: every `backticked` name must be a served tool
            let tools = cells.get(3).copied().unwrap_or_default();
            for (i, name) in tools.split('`').enumerate() {
                if i % 2 == 1 {
                    assert!(reg.contains(&name), "parity table names unknown tool `{name}` in: {line}");
                }
            }
        }
        assert!(missing_rows.is_empty(), "rows without a status / still missing:\n{}", missing_rows.join("\n"));
        for k in studio_core::agent_jobs::JobKind::ALL {
            assert!(doc.contains(&format!("`{}`", k.id())), "studio job `{}` is not documented in docs/agent-tool-parity.md", k.id());
        }
        // every pub method of an `impl Studio` block appears in the table (new actions must be triaged)
        let src = root.join("crates/studio-core/src");
        let mut untriaged = vec![];
        let mut stack = vec![src];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    let text = std::fs::read_to_string(&p).unwrap();
                    let mut in_impl = false;
                    for l in text.lines() {
                        if l.starts_with("impl Studio {") {
                            in_impl = true;
                        } else if in_impl && l.starts_with('}') {
                            in_impl = false;
                        } else if in_impl {
                            let t = l.trim_start();
                            if l.starts_with("    pub fn ") || l.starts_with("    pub async fn ") {
                                let name = t.trim_start_matches("pub ").trim_start_matches("async ").trim_start_matches("fn ").split(['(', '<']).next().unwrap_or_default();
                                if !doc.contains(&format!("`{name}`")) {
                                    untriaged.push(format!("{}: {name}", p.file_name().unwrap().to_string_lossy()));
                                }
                            }
                        }
                    }
                }
            }
        }
        untriaged.sort();
        assert!(untriaged.is_empty(), "add these Studio methods to docs/agent-tool-parity.md (tool, human-only or n/a):\n{}", untriaged.join("\n"));
    }

    #[test]
    fn images_replace_structured_content() {
        let mut r = ok(json!({"path": "/x.png"}));
        assert!(r.get("structuredContent").is_some());
        with_images(&mut r, vec![]);
        assert!(r.get("structuredContent").is_some(), "no image: unchanged");
        with_images(&mut r, vec![json!({"type": "image", "data": "AAAA", "mimeType": "image/jpeg"})]);
        assert!(r.get("structuredContent").is_none(), "Codex would drop the image otherwise");
        let c = r["content"].as_array().unwrap();
        assert_eq!((c[0]["type"].as_str(), c[1]["type"].as_str()), (Some("text"), Some("image")));
        assert!(c[0]["text"].as_str().unwrap().contains("/x.png"), "the JSON stays in the text block");
    }

    #[test]
    fn role_scoped_listing() {
        let names = |r: Role| list(r).into_iter().map(|t| t["name"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        let sys = names(Role::UnitySystems);
        for t in ["unity_compile", "unity_create_material", "unity_create_animator", "unity_import_settings", "unity_setup_project"] {
            assert!(sys.contains(&t.to_string()), "{t}");
        }
        assert!(names(Role::AudioSound).contains(&"unity_create_asset".to_string()));
        let qa = names(Role::QaTelemetry);
        assert!(qa.contains(&"unity_profiler_gate".to_string()) && qa.contains(&"unity_run_tests".to_string()));
        assert!(!qa.contains(&"blender_queue_lock".to_string()));
        let m = names(Role::Modeling3d);
        assert!(m.contains(&"blender_queue_lock".to_string()) && m.contains(&"submit_for_review".to_string()));
        assert!(!m.contains(&"unity_live_eval".to_string()));
        assert!(m.contains(&"blender_batch".to_string()) && m.contains(&"asset_library_fetch".to_string()));
        assert!(names(Role::AudioSound).contains(&"sfx_generate".to_string()));
        assert!(names(Role::UiDesign2d).contains(&"sprite_tool".to_string()));
        assert_eq!(names(Role::Orchestrator).iter().filter(|n| n.starts_with("asset_library")).count(), 1);
        // every tool named in an allowlist exists in the catalogue
        for r in studio_core::roles::ALL_ROLES {
            for t in r.tools() {
                assert!(
                    TOOLS.iter().any(|d| d.name == *t)
                        || crate::unity_extra::names().any(|n| n == *t)
                        || crate::gen::names().any(|n| n == *t)
                        || crate::accessibility::names().any(|n| n == *t)
                        || crate::balance_tools::names().any(|n| n == *t)
                        || crate::netcode_crash::names().any(|n| n == *t)
                        || crate::design_tools::names().any(|n| n == *t)
                        || crate::gameplay_design::names().any(|n| n == *t)
                        || crate::narrative_tools::names().any(|n| n == *t)
                        || crate::health::names().any(|n| n == *t)
                        || crate::license_tools::names().any(|n| n == *t)
                        || crate::anim_vfx_tools::names().any(|n| n == *t)
                        || crate::env_tools::names().any(|n| n == *t)
                        || crate::qa_regress::names().any(|n| n == *t)
                        || crate::music_tools::names().any(|n| n == *t)
                        || crate::ai_feel_tools::names().any(|n| n == *t)
                        || crate::guardrail_tools::names().any(|n| n == *t)
                        || crate::perf_tools::names().any(|n| n == *t)
                        || crate::difficulty_tools::names().any(|n| n == *t)
                        || crate::voice_tools::names().any(|n| n == *t)
                        || crate::asset3d::names().any(|n| n == *t)
                        || crate::l10n_qa_tools::names().any(|n| n == *t)
                        || crate::workspace_tools::names().any(|n| n == *t)
                        || crate::extsrc_tools::names().any(|n| n == *t)
                        || crate::flow_sketch::names().any(|n| n == *t)
                        || crate::items_tools::names().any(|n| n == *t)
                        || crate::studio_actions::names().any(|n| n == *t)
                        || crate::release_tools::names().any(|n| n == *t)
                        || crate::dressing_physics::names().any(|n| n == *t)
                        || crate::world_tools::names().any(|n| n == *t)
                        || crate::audio2d_tools::names().any(|n| n == *t),
                    "{t} ({r}) has no ToolDef"
                );
            }
        }
        // unity_extra's intended roles match the allowlists in roles.rs
        for (role, tools) in crate::unity_extra::ROLE_TOOLS {
            for t in *tools {
                assert!(role.may_call(t), "{role} should be allowed {t}");
            }
        }
        // every listed tool has an object schema
        for t in list(Role::UnitySystems) {
            assert_eq!(t["inputSchema"]["type"], "object");
        }
    }

    #[test]
    fn compile_summary_feeds_watchdog() {
        let r = json!({"errors":[{"file":"Assets/_Project/Scripts/A.cs","line":3,"column":9,"code":"CS0103","message":"The name 'x' does not exist"}],"warnings":[]});
        let s = compile_summary(&r);
        assert_eq!(studio_core::watchdog::extract_compiler_errors(&s).len(), 1);
        assert!(compile_summary(&json!({"errors":[],"warnings":[]})).contains("0 Error(s)"));
    }

    #[test]
    fn profiler_budget() {
        let r = json!({"frameTimeMs": {"p95": 18.2}, "drawCalls": {"avg": 900.0, "max": 990.0}});
        let g = profiler_gate(&r, &json!({"maxDrawCalls": 1000}));
        assert_eq!(g["pass"], false);
        assert!(g["failures"][0].as_str().unwrap().contains("18.20"));
        let ok = profiler_gate(&json!({"frameTimeMs": {"p95": 12.0}, "frames": 300}), &json!({}));
        assert_eq!(ok["pass"], true);
        let empty = profiler_gate(&json!({"frameTimeMs": {"p95": 0.0}, "frames": 0}), &json!({}));
        assert_eq!(empty["pass"], false, "an empty capture must not pass");
    }

    #[test]
    fn profiler_maximum_budgets_reject_spikes_and_missing_counters() {
        let budgets = json!({"maxDrawCalls": 1000, "maxGcAllocBytesPerFrame": 0});
        let mut capture = json!({
            "frames": 300,
            "frameTimeMs": {"p95": 12.0},
            "drawCalls": {"avg": 900, "max": 1100},
            "gcAllocBytesPerFrame": {"avg": 0, "max": 8},
        });
        let gate = profiler_gate(&capture, &budgets);
        assert_eq!(gate["pass"], false);
        assert_eq!(
            gate["failures"],
            json!(["draw calls max 1100 > 1000", "GC alloc/frame max 8 B > 0 B"])
        );

        capture["drawCalls"] = json!({"avg": 0, "max": 0, "available": false});
        capture.as_object_mut().unwrap().remove("gcAllocBytesPerFrame");
        let gate = profiler_gate(&capture, &budgets);
        assert_eq!(gate["pass"], false);
        assert_eq!(
            gate["failures"],
            json!(["draw calls unavailable", "GC alloc/frame unavailable"])
        );

        capture["drawCalls"] = json!({"avg": 900, "max": 1000});
        capture["gcAllocBytesPerFrame"] = json!({"avg": 0, "max": 0});
        assert_eq!(profiler_gate(&capture, &budgets)["pass"], true);
    }
}
