//! Level generator and shader assistant tools (com.studio.agentbridge 0.6.0).
//!
//! * `level_generate` — deterministic BSP / cave / WFC / 3D-graybox layouts with pacing and a
//!   reachability report (`studio_core::levelgen`), optionally saved as JSON.
//! * `unity_level_build` — builds a layout in the Editor (blockout / ProBuilder / Tilemap) and
//!   checks every marker on a temporary NavMesh.
//! * `shader_create` / `shader_check` / `shader_preview` — HLSL templates (`studio_core::shader`),
//!   lint + per-platform budgets, the Editor's compiler messages and a preview render.
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` routes names for which
//! [`handles`] is true to [`run`]. Role allowlists live in `studio-core/src/roles.rs`.

use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;
use studio_core::levelgen::{self, DifficultyCurve, GenParams, LevelKind, Layout};
use studio_core::shader::{self, Pipeline, Platform, PropSpec, ShaderKind, ShaderSpec};
use studio_core::Role;

pub struct DesignTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[DesignTool] = &[
    DesignTool {
        name: "level_generate",
        description: "Generate a level layout deterministically from a seed: bsp (rooms + corridors), cave (cellular automata), wfc (Wave Function Collapse dungeon) or graybox (3D rooms on several floor levels joined by ramps). Difficulty follows a curve along the critical path (intro → rise → peak → cooldown): enemies scale with it, pickups reward side rooms/dead ends, hazards appear late. Returns an ASCII preview (# wall . floor / ramp S spawn G goal E enemy P pickup ^ hazard), the layout JSON and a reachability check (goal reachable, every marker reachable, path length in range). Same seed ⇒ same level; change the seed to iterate.",
        schema: || obj(json!({
            "kind": {"type":"string","enum":["bsp","cave","wfc","graybox"]},
            "width": {"type":"integer","description":"cells, 12..128 (wfc ≤ 64), default 48"},
            "height": {"type":"integer","description":"cells, default 32"},
            "seed": {"type":"integer","description":"default: random (reported back)"},
            "rooms": {"type":"integer","description":"target rooms (bsp/graybox) or pacing zones (cave/wfc), 2..40"},
            "difficultyCurve": {"description":"standard | linear | flat | [0..1 control points]"},
            "enemyDensity": {"type":"number","description":"multiplier 0..4 (default 1)"},
            "minPath": {"type":"integer"}, "maxPath": {"type":"integer"},
            "maxLevel": {"type":"integer","description":"graybox: highest floor level (default 3)"},
            "brief": {"type":"string","description":"design intent, stored in the layout"},
            "save": {"type":"string","description":"write the layout JSON here (Unity Systems: Assets/_Project/Levels/<Name>.level.json; Ideation: Docs/Pitches/<idea>/<name>.level.json)"}
        }), &[]),
    },
    DesignTool {
        name: "unity_level_build",
        description: "Build a level_generate layout in the open (or a new) scene: mode blockout (3D primitives with raised floors, ramps and markers), probuilder (editable ProBuilder meshes; falls back to primitives if the package is missing) or tilemap (2D top-down Grid with Floor/Walls/Hazards tilemaps). tileMap maps kinds (floor, wall, hazard, ramp, spawn, goal, enemy, pickup) to TileBase assets (tilemap) or prefabs (modular kit pieces / markers). 3D builds are checked on a temporary NavMesh — every enemy/pickup/goal must be reachable from the spawn; with AI Navigation installed a NavMeshSurface is baked too. Undoable; saves the scene.",
        schema: || obj(json!({
            "layout": {"type":"object","description":"the `layout` object returned by level_generate (edit grid rows freely)"},
            "layoutPath": {"type":"string","description":"or a saved .level.json"},
            "mode": {"type":"string","enum":["blockout","probuilder","tilemap"]},
            "tileMap": {"type":"object","description":"kind or grid char -> Assets/... .asset (TileBase) or .prefab"},
            "cellSize": {"type":"number","description":"metres per cell (3D default 2, tilemap 1)"},
            "stepHeight": {"type":"number","description":"metres per floor level (default 1)"},
            "wallHeight": {"type":"number"},
            "name": {"type":"string","description":"root object (default Level)"},
            "scenePath": {"type":"string","description":"Assets/_Project/Scenes/<Name>.unity — opened or created (and added to Build Settings)"},
            "force": {"type":"boolean","description":"discard unsaved changes in other open scenes"},
            "replace": {"type":"boolean"}, "save": {"type":"boolean"}, "bakeNavMesh": {"type":"boolean"}, "addToBuild": {"type":"boolean"},
            "timeoutSec": {"type":"integer"}
        }), &[]),
    },
    DesignTool {
        name: "shader_create",
        description: "Write a hand-readable HLSL .shader from a tested template — kinds: unlit, lit (main light + shadows + ambient), toon (cel bands + rim), dissolve (noise burn with HDR edge, shadows follow the cut), outline (inverted hull + cel body), water (waves, depth fade, fresnel; transparent), custom (your HLSL is the body of half4 Shade(ShadeInput i)). For other kinds `hlsl` is the body of void Modify(inout half4 color, ShadeInput i) (i.uv, i.positionWS, i.normalWS, i.viewDirWS, i.baseColor, i.time). Extra `properties` are added to Properties + the SRP-Batcher UnityPerMaterial CBUFFER. Pipeline defaults to the project's (URP or built-in). The result is linted and budgeted (mobile/desktop); when Unity is connected it is compiled (shader_check) and a material is created. Agents write HLSL; Shader Graph is for humans.",
        schema: || obj(json!({
            "name": {"type":"string","description":"menu name under Studio/ (e.g. \"Hero Toon\" or \"FX/Portal\")"},
            "kind": {"type":"string","enum":["unlit","lit","toon","dissolve","outline","water","custom"]},
            "pipeline": {"type":"string","enum":["urp","builtin"]},
            "properties": {"type":"array","items":{"type":"object","properties":{
                "name":{"type":"string","description":"_MyValue"},
                "type":{"type":"string","enum":["float","range","int","color","vector","texture"]},
                "display":{"type":"string"}, "default":{}, "min":{"type":"number"}, "max":{"type":"number"}, "hdr":{"type":"boolean"}
            },"required":["name","type"]}},
            "hlsl": {"type":"string","description":"function body (no #include/#pragma/HLSLPROGRAM); URP textures: SAMPLE_TEXTURE2D(_Tex, sampler_Tex, i.uv)"},
            "path": {"type":"string","description":"default Assets/_Project/Shaders/<Name>.shader (2D/UI: Assets/_Project/Shaders/UI/)"},
            "material": {"type":"boolean","description":"create a material when the shader compiles (default true)"},
            "materialPath": {"type":"string"},
            "overwrite": {"type":"boolean"}
        }), &["name"]),
    },
    DesignTool {
        name: "shader_check",
        description: "Check any .shader: structural lint (blocks, #pragma vertex/fragment functions, URP vs built-in mistakes, SRP Batcher CBUFFER coverage), a static cost budget per platform (texture samples, dynamic branches, transcendental ops, keyword-variant estimate, alpha test, depth/opaque-texture reads, float vs half) and — when Unity is connected — the Editor's real compiler errors/warnings. pass = no lint/compile errors and every requested platform within budget.",
        schema: || obj(json!({
            "path": {"type":"string"},
            "platforms": {"type":"array","items":{"type":"string","enum":["mobile","desktop"]}}
        }), &["path"]),
    },
    DesignTool {
        name: "shader_preview",
        description: "Render a shader or material on a sphere, cube, quad or a project mesh in a temporary preview scene (own camera and lights — the open scene is not touched) and return the PNG as an image you can look at. Use it after every shader change; compare light angles to judge shading.",
        schema: || obj(json!({
            "shader": {"type":"string","description":"Assets/....shader or a shader name (Studio/Hero Toon)"},
            "material": {"type":"string","description":"Assets/....mat (takes precedence)"},
            "mesh": {"type":"string","description":"sphere | cube | quad | Assets/... model or mesh"},
            "lightAngle": {"description":"[pitch, yaw] degrees or a yaw number (default [50, -30])"},
            "rotation": {"type":"number","description":"mesh yaw in degrees"},
            "size": {"type":"integer","description":"64..2048 (default 512)"},
            "background": {"type":"string","description":"#RRGGBB"}
        }), &[]),
    },
];

/// Roles that should get each tool (mirror this in `studio-core/src/roles.rs`).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::UnitySystems, &["level_generate", "unity_level_build"]),
    (Role::IdeationGeneralist, &["level_generate"]),
    (Role::Modeling3d, &["shader_create", "shader_check", "shader_preview"]),
    (Role::UiDesign2d, &["shader_create", "shader_check", "shader_preview"]),
];

#[cfg_attr(not(test), allow(dead_code))]
pub fn names() -> impl Iterator<Item = &'static str> {
    TOOLS.iter().map(|t| t.name)
}

pub fn list(role: Role) -> Vec<Value> {
    TOOLS
        .iter()
        .filter(|t| role.may_call(t.name))
        .map(|t| json!({"name": t.name, "description": t.description, "inputSchema": (t.schema)()}))
        .collect()
}

pub fn handles(name: &str) -> bool {
    TOOLS.iter().any(|t| t.name == name)
}

fn s<'a>(a: &'a Value, k: &str) -> Option<&'a str> {
    a.get(k).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn uint(a: &Value, k: &str) -> Option<usize> {
    a.get(k).and_then(Value::as_u64).map(|v| v as usize)
}

const MAX_LAYOUT_BYTES: u64 = 2 * 1024 * 1024;

pub async fn run(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    match name {
        "level_generate" => level_generate(&ctx, &a).await,
        "unity_level_build" => level_build(&ctx, &a).await,
        "shader_create" => shader_create(&ctx, &a).await,
        "shader_check" => shader_check(&ctx, &a).await,
        "shader_preview" => shader_preview(ctx, &a).await,
        other => bail!("unknown tool `{other}`"),
    }
}

// ------------------------------------------------------------------ levels

/// Parse `level_generate` arguments (seed defaults to a time-derived value).
pub fn gen_params(a: &Value) -> Result<GenParams> {
    let kind: LevelKind = s(a, "kind").unwrap_or("bsp").parse().map_err(anyhow::Error::msg)?;
    let (dw, dh) = if kind == LevelKind::Wfc { (40, 28) } else { (48, 32) };
    let seed = a.get("seed").and_then(Value::as_u64).unwrap_or_else(|| {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64 % 1_000_000_007).unwrap_or(1)
    });
    let curve = match a.get("difficultyCurve") {
        Some(v) if !v.is_null() => serde_json::from_value::<DifficultyCurve>(v.clone()).map_err(|e| anyhow::anyhow!("difficultyCurve: {e}"))?,
        _ => DifficultyCurve::Standard,
    };
    let mut p = GenParams::new(kind, uint(a, "width").unwrap_or(dw), uint(a, "height").unwrap_or(dh), seed);
    p.rooms = uint(a, "rooms");
    p.difficulty_curve = curve;
    p.enemy_density = a.get("enemyDensity").and_then(Value::as_f64).map(|v| v as f32);
    p.min_path = uint(a, "minPath");
    p.max_path = uint(a, "maxPath");
    p.max_level = uint(a, "maxLevel").map(|v| v.min(255) as u8);
    p.brief = s(a, "brief").unwrap_or_default().chars().take(2000).collect();
    Ok(p)
}

async fn level_generate(ctx: &Ctx, a: &Value) -> Result<Value> {
    let p = gen_params(a)?;
    let save = match s(a, "save") {
        Some(path) => {
            let (abs, rel) = ctx.write_path(path)?;
            if !rel.to_ascii_lowercase().ends_with(".json") {
                bail!("save path must end with .json (e.g. Assets/_Project/Levels/Crypt.level.json)");
            }
            Some((abs, rel))
        }
        None => None,
    };
    let layout = tokio::task::spawn_blocking(move || levelgen::generate(&p)).await??;
    let mut saved = Value::Null;
    if let Some((abs, rel)) = save {
        if let Some(dir) = abs.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&abs, serde_json::to_string_pretty(&layout)?)?;
        saved = json!(rel);
    }
    let next = if ctx.role == Role::UnitySystems {
        "Review the ASCII preview, then unity_level_build {layout} (blockout/probuilder for 3D, tilemap for 2D top-down) — pass scenePath to get a dedicated scene. Playtest with unity_play_mode and iterate on seed/rooms/difficultyCurve."
    } else {
        "Put the ASCII preview and seed in the pitch; Unity Systems builds it with unity_level_build."
    };
    let mut result = json!({
        "summary": layout.summary(),
        "seed": layout.seed,
        "valid": layout.validation.ok,
        "ascii": layout.ascii(),
        "validation": layout.validation,
        "layout": layout,
        "saved": saved,
        "next": next,
    });
    if let Some(idea) = ctx.idea.clone() {
        let project = ctx.project.clone();
        let worktree = ctx.worktree.clone();
        let role = ctx.role;
        match crate::gen::blocking(move || {
            studio_core::tool_preview::write_generated_level(&project, &worktree, &idea, role, &layout)
        }).await {
            Ok(receipt) => result["previewReceipt"] = json!(receipt),
            Err(error) => {
                tracing::warn!(%error, "Could not archive the generated level");
                result["previewStatus"] = json!("The level was generated but could not be saved for Review.");
            }
        }
    }
    Ok(result)
}

/// Read + validate the layout argument of `unity_level_build`.
pub fn layout_arg(ctx: &Ctx, a: &Value) -> Result<(Value, Layout)> {
    let raw = match (a.get("layout").filter(|v| v.is_object()), s(a, "layoutPath")) {
        (Some(v), _) => v.clone(),
        (None, Some(p)) => {
            let (abs, rel) = ctx.read_path(p)?;
            if !rel.to_ascii_lowercase().ends_with(".json") {
                bail!("layoutPath must be a .json layout");
            }
            let len = std::fs::metadata(&abs).with_context(|| format!("`{rel}` not found"))?.len();
            if len > MAX_LAYOUT_BYTES {
                bail!("`{rel}` is larger than 2 MB");
            }
            serde_json::from_str(&std::fs::read_to_string(&abs)?).with_context(|| format!("`{rel}` is not valid JSON"))?
        }
        (None, None) => bail!("pass layout (from level_generate) or layoutPath"),
    };
    let layout: Layout = serde_json::from_value(raw.clone()).context("layout must be a level_generate layout (grid, width, height, markers, …)")?;
    if layout.width * layout.height > 40_000 || layout.grid.len() > 256 {
        bail!("layout is too large (max 40000 cells, 256 rows)");
    }
    layout.to_grid()?;
    layout.height_cells()?;
    Ok((raw, layout))
}

async fn level_build(ctx: &Ctx, a: &Value) -> Result<Value> {
    let (raw, layout) = layout_arg(ctx, a)?;
    let grid_check = levelgen::validate(&layout, 0, usize::MAX);
    let mut args = json!({ "layout": raw });
    for k in ["mode", "cellSize", "stepHeight", "wallHeight", "name", "force", "replace", "save", "bakeNavMesh", "addToBuild"] {
        if let Some(v) = a.get(k) {
            args[k] = v.clone();
        }
    }
    if let Some(map) = a.get("tileMap").and_then(Value::as_object) {
        let mut out = serde_json::Map::new();
        for (k, v) in map {
            let p = v.as_str().with_context(|| format!("tileMap.{k} must be an asset path"))?;
            let (_, rel) = ctx.read_path(p)?;
            let lower = rel.to_ascii_lowercase();
            if !rel.starts_with("Assets/") || !(lower.ends_with(".asset") || lower.ends_with(".prefab")) {
                bail!("tileMap.{k}: `{rel}` must be an Assets/… .asset (TileBase) or .prefab");
            }
            out.insert(k.clone(), json!(rel));
        }
        args["tileMap"] = Value::Object(out);
    }
    if let Some(p) = s(a, "scenePath") {
        let (_, rel) = ctx.read_path(p)?;
        if !rel.starts_with("Assets/_Project/Scenes/") || !rel.ends_with(".unity") {
            bail!("scenePath must be Assets/_Project/Scenes/<Name>.unity, got `{rel}`");
        }
        args["scenePath"] = json!(rel);
    }
    let secs = a.get("timeoutSec").and_then(Value::as_u64).unwrap_or(300).clamp(30, 1800);
    let mut r = ctx.bridge().call("level_build", args, &ctx.bridge_opts(secs)).await?.into_result()?;
    if let Some(idea) = ctx.idea.as_deref() {
        let assets: Vec<String> = r["assets"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default();
        studio_core::forge::record_bridge_paths(&ctx.db, idea, ctx.role, &assets)?;
    }
    r["gridValidation"] = json!({ "ok": grid_check.ok, "goalReachable": grid_check.goal_reachable, "pathLength": grid_check.path_length, "issues": grid_check.issues });
    let nav_ok = r.pointer("/navmesh/ok").and_then(Value::as_bool);
    r["next"] = json!(match nav_ok {
        Some(false) => "Some markers are unreachable on the NavMesh (narrow corridors vs agent radius, ramp slope, gaps). Widen corridors (cellSize ≥ 2), lower stepHeight or regenerate, then rebuild.",
        _ => "Playtest with unity_play_mode + unity_screenshot; replace blockout pieces with art via tileMap prefabs once the layout plays well.",
    });
    Ok(r)
}

// ------------------------------------------------------------------ shaders

/// Pipeline from the project's packages (URP if installed, else built-in).
fn project_pipeline(root: &std::path::Path) -> Result<Pipeline> {
    let manifest = std::fs::read_to_string(root.join("Packages/manifest.json")).unwrap_or_default();
    if manifest.contains("com.unity.render-pipelines.universal") {
        Ok(Pipeline::Urp)
    } else if manifest.contains("com.unity.render-pipelines.high-definition") {
        bail!("this project uses HDRP: shader_create has URP and built-in templates only — write HDRP shaders by hand or use Shader Graph")
    } else {
        Ok(Pipeline::Builtin)
    }
}

/// Default locations for the calling role.
pub fn default_paths(role: Role, stem: &str) -> (String, String) {
    if role == Role::UiDesign2d {
        (format!("Assets/_Project/Shaders/UI/{stem}.shader"), format!("Assets/_Project/UI/Materials/M_{stem}.mat"))
    } else {
        (format!("Assets/_Project/Shaders/{stem}.shader"), format!("Assets/_Project/Art/Materials/M_{stem}.mat"))
    }
}

pub fn shader_spec(a: &Value, default_pipeline: impl FnOnce() -> Result<Pipeline>) -> Result<ShaderSpec> {
    let name = s(a, "name").context("name is required")?.to_string();
    let kind: ShaderKind = s(a, "kind").unwrap_or("lit").parse().map_err(anyhow::Error::msg)?;
    let pipeline = match s(a, "pipeline") {
        Some(p) => p.parse().map_err(anyhow::Error::msg)?,
        None => default_pipeline()?,
    };
    let properties: Vec<PropSpec> = match a.get("properties") {
        Some(v) if !v.is_null() => serde_json::from_value(v.clone()).map_err(|e| anyhow::anyhow!("properties: {e} (expected [{{name, type, default?, display?, min?, max?, hdr?}}])"))?,
        _ => vec![],
    };
    Ok(ShaderSpec { name, kind, pipeline, properties, hlsl: s(a, "hlsl").map(String::from) })
}

async fn shader_create(ctx: &Ctx, a: &Value) -> Result<Value> {
    let worktree = ctx.worktree.clone();
    let spec = shader_spec(a, || project_pipeline(&worktree))?;
    let text = shader::render(&spec)?;
    let lint = shader::lint(&text);
    if !lint.ok {
        bail!("the generated shader failed lint: {}", lint.errors.join("; "));
    }
    let stem = shader::file_stem(&spec.name);
    let (default_shader, default_mat) = default_paths(ctx.role, &stem);
    let (abs, rel) = ctx.write_path(s(a, "path").unwrap_or(&default_shader))?;
    if !rel.starts_with("Assets/_Project/Shaders/") || !rel.ends_with(".shader") {
        bail!("shader path must be Assets/_Project/Shaders/…/<Name>.shader, got `{rel}`");
    }
    let overwrite = a.get("overwrite").and_then(Value::as_bool).unwrap_or(false);
    if abs.exists() && !overwrite {
        bail!("`{rel}` already exists (pass overwrite:true, or edit the file directly)");
    }
    if let Some(dir) = abs.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&abs, &text)?;
    let budget = shader::budget(&text, &[Platform::Mobile, Platform::Desktop]);
    let shader_name = shader::shader_path_name(&spec.name);
    let mut out = json!({
        "path": rel,
        "shader": shader_name,
        "kind": spec.kind,
        "pipeline": spec.pipeline,
        "lint": lint,
        "budget": budget,
    });
    let bridge = ctx.bridge();
    if !bridge.is_online() {
        out["compile"] = json!({ "skipped": "Unity is not connected — run shader_check once the Editor is open" });
        out["next"] = json!("Open the project in Unity, then shader_check and shader_preview.");
        return Ok(out);
    }
    let compile = bridge.call("shader_check", json!({ "path": rel }), &ctx.bridge_opts(180)).await.and_then(|r| r.into_result());
    let compiled = match &compile {
        Ok(c) => c.get("hasError").and_then(Value::as_bool) == Some(false),
        Err(_) => false,
    };
    out["compile"] = compile.unwrap_or_else(|e| json!({ "error": format!("{e:#}") }));
    if compiled && a.get("material").and_then(Value::as_bool).unwrap_or(true) {
        let mat = s(a, "materialPath").map(String::from).unwrap_or(default_mat);
        let (_, mat_rel) = ctx.read_path(&mat)?;
        if !mat_rel.starts_with("Assets/_Project/") || !mat_rel.ends_with(".mat") {
            bail!("materialPath must be Assets/_Project/…/<Name>.mat, got `{mat_rel}`");
        }
        let created = bridge
            .call("create_material", json!({ "path": mat_rel, "shader": shader_name, "overwrite": overwrite }), &ctx.bridge_opts(60))
            .await
            .and_then(|r| r.into_result());
        match created {
            Ok(m) => {
                if let Some(idea) = ctx.idea.as_deref() {
                    studio_core::forge::record_bridge_paths(&ctx.db, idea, ctx.role, std::slice::from_ref(&mat_rel))?;
                }
                out["material"] = m;
            }
            Err(e) => out["material"] = json!({ "error": format!("{e:#}") }),
        }
    }
    out["next"] = json!(if compiled {
        "shader_preview {material or shader} to look at it (try two lightAngle values), then tune properties/hlsl and shader_create overwrite:true or edit the file."
    } else {
        "Fix the compiler errors (see compile.errors), then shader_check again."
    });
    Ok(out)
}

async fn shader_check(ctx: &Ctx, a: &Value) -> Result<Value> {
    let (abs, rel) = ctx.read_path(s(a, "path").context("path is required")?)?;
    if !rel.starts_with("Assets/") || !rel.to_ascii_lowercase().ends_with(".shader") {
        bail!("path must be an Assets/… .shader file");
    }
    let text = std::fs::read_to_string(&abs).with_context(|| format!("`{rel}` not found"))?;
    let platforms: Vec<Platform> = match a.get("platforms").and_then(Value::as_array) {
        Some(list) if !list.is_empty() => list.iter().map(|v| v.as_str().unwrap_or("").parse().map_err(anyhow::Error::msg)).collect::<Result<_>>()?,
        _ => vec![Platform::Mobile, Platform::Desktop],
    };
    let lint = shader::lint(&text);
    let budget = shader::budget(&text, &platforms);
    let bridge = ctx.bridge();
    let compile = if bridge.is_online() {
        bridge.call("shader_check", json!({ "path": rel }), &ctx.bridge_opts(180)).await.and_then(|r| r.into_result()).unwrap_or_else(|e| json!({ "error": format!("{e:#}") }))
    } else {
        json!({ "skipped": "Unity is not connected — compile errors not checked" })
    };
    let compile_ok = compile.get("hasError").and_then(Value::as_bool) != Some(true) && compile.get("error").is_none();
    let pass = lint.ok && compile_ok && budget.platforms.iter().all(|p| p.pass);
    Ok(json!({ "path": rel, "pass": pass, "lint": lint, "budget": budget, "compile": compile }))
}

async fn shader_preview(ctx: Arc<Ctx>, a: &Value) -> Result<Value> {
    let mut args = json!({});
    if let Some(m) = s(a, "material") {
        let (_, rel) = ctx.read_path(m)?;
        if !rel.starts_with("Assets/") || !rel.ends_with(".mat") {
            bail!("material must be an Assets/… .mat");
        }
        args["material"] = json!(rel);
    } else if let Some(sh) = s(a, "shader") {
        if sh.to_ascii_lowercase().ends_with(".shader") {
            let (_, rel) = ctx.read_path(sh)?;
            if !rel.starts_with("Assets/") {
                bail!("shader file must be under Assets/");
            }
            args["shader"] = json!(rel);
        } else {
            if sh.contains("..") || sh.len() > 120 {
                bail!("invalid shader name");
            }
            args["shader"] = json!(sh);
        }
    } else {
        bail!("pass material or shader");
    }
    let mesh = s(a, "mesh").unwrap_or("sphere");
    if ["sphere", "cube", "quad"].contains(&mesh.to_ascii_lowercase().as_str()) {
        args["mesh"] = json!(mesh.to_ascii_lowercase());
    } else {
        let (_, rel) = ctx.read_path(mesh)?;
        if !rel.starts_with("Assets/") {
            bail!("mesh must be sphere, cube, quad or an Assets/… model");
        }
        args["mesh"] = json!(rel);
    }
    for k in ["lightAngle", "rotation", "size", "background"] {
        if let Some(v) = a.get(k) {
            args[k] = v.clone();
        }
    }
    let reply = ctx.bridge().call("shader_preview", args, &ctx.bridge_opts(120)).await?;
    let request = reply.id.clone();
    let mut r = reply.into_result()?;
    if let Some(p) = r.get("path").and_then(Value::as_str).map(String::from) {
        r["__image"] = json!(p);
        if let Some(idea) = ctx.idea.clone() {
            let result = crate::gen::blocking(move || studio_core::tool_preview::write_shader_preview(
                &ctx.project, &ctx.worktree, &idea, ctx.role, &request, Path::new(&p),
            )).await;
            match result {
                Ok(receipt) => r["previewReceipt"] = json!(receipt),
                Err(error) => {
                    tracing::warn!(%error, "Could not save the shader render");
                    r["previewStatus"] = json!("Unity rendered the shader, but the capture could not be saved for Review.");
                }
            }
        }
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schemas_are_objects_and_names_unique() {
        let mut seen = std::collections::HashSet::new();
        for t in TOOLS {
            assert!(seen.insert(t.name), "{}", t.name);
            assert_eq!((t.schema)()["type"], "object");
        }
        for (role, tools) in ROLE_TOOLS {
            for n in *tools {
                assert!(seen.contains(n), "{n}");
                assert!(role.may_call(n), "{role} should be allowed {n}");
            }
        }
        assert!(handles("level_generate") && !handles("unity_blockout"));
        assert_eq!(list(Role::QaTelemetry).len(), 0);
        assert_eq!(list(Role::UnitySystems).len(), 2);
    }

    #[test]
    fn level_args_parse() {
        let p = gen_params(&json!({"kind": "graybox", "width": 40, "height": 30, "seed": 9, "rooms": 6, "difficultyCurve": [0.2, 0.9, 0.5], "maxLevel": 2, "enemyDensity": 0.5})).unwrap();
        assert_eq!(p.kind, LevelKind::Graybox);
        assert_eq!((p.width, p.height, p.seed, p.rooms, p.max_level), (40, 30, 9, Some(6), Some(2)));
        assert_eq!(p.difficulty_curve, DifficultyCurve::Custom(vec![0.2, 0.9, 0.5]));
        assert!(gen_params(&json!({"kind": "maze"})).is_err());
        assert!(gen_params(&json!({"difficultyCurve": "wobbly"})).is_err());
        let w = gen_params(&json!({"kind": "wfc"})).unwrap();
        assert_eq!((w.width, w.height), (40, 28));
        // generated layouts round-trip through the build argument parser's types
        let l = levelgen::generate(&GenParams::new(LevelKind::Bsp, 24, 16, 3)).unwrap();
        let v = serde_json::to_value(&l).unwrap();
        assert_eq!(serde_json::from_value::<Layout>(v).unwrap(), l);
    }

    #[test]
    fn shader_args_and_paths() {
        let spec = shader_spec(&json!({"name": "Hero Toon", "kind": "toon", "properties": [{"name": "_Glow", "type": "color", "default": "#FFAA00", "hdr": true}]}), || Ok(Pipeline::Urp)).unwrap();
        assert_eq!((spec.kind, spec.pipeline, spec.properties.len()), (ShaderKind::Toon, Pipeline::Urp, 1));
        assert!(shader_spec(&json!({"name": "X", "pipeline": "hdrp"}), || Ok(Pipeline::Urp)).is_err());
        assert!(shader_spec(&json!({"name": "X", "properties": [{"name": "_A"}]}), || Ok(Pipeline::Urp)).is_err(), "type required");
        assert_eq!(default_paths(Role::UiDesign2d, "Glow").0, "Assets/_Project/Shaders/UI/Glow.shader");
        assert_eq!(default_paths(Role::Modeling3d, "Glow").1, "Assets/_Project/Art/Materials/M_Glow.mat");
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("Packages")).unwrap();
        assert_eq!(project_pipeline(tmp.path()).unwrap(), Pipeline::Builtin);
        std::fs::write(tmp.path().join("Packages/manifest.json"), r#"{"dependencies":{"com.unity.render-pipelines.universal":"17.0.3"}}"#).unwrap();
        assert_eq!(project_pipeline(tmp.path()).unwrap(), Pipeline::Urp);
        std::fs::write(tmp.path().join("Packages/manifest.json"), r#"{"dependencies":{"com.unity.render-pipelines.high-definition":"17.0.3"}}"#).unwrap();
        assert!(project_pipeline(tmp.path()).is_err());
    }
}
