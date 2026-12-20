//! UI flow designer + sketch-to-level tools (the same operations as the studio's UI flow and
//! Sketch level tabs, so agents can use them too).
//!
//! * `ui_flow` — read / check / edit `Design/ui/flow.toml` (screens, wireframes, edges).
//! * `ui_screen_generate` — wireframe → UI Toolkit UXML + USS (+ controllers, flow.json and the
//!   router config for roles that may write them), checked with the resolution matrix; with
//!   `image` it shows you a sketch to turn into a wireframe first.
//! * `level_sketch` — hand-drawn level grids in `Design/levels/` (paint ops, image import with a
//!   colour → tile mapping, export to the levelgen layout that `unity_level_build` builds).
//!
//! Wiring (tools.rs): `list(role)` appends [`list`]; `dispatch` routes names for which
//! [`handles`] is true. Role allowlists live in `studio-core/src/roles.rs`; writes go through the
//! role's write globs (`Ctx::write_path`).

use crate::Ctx;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::sync::Arc;
use studio_core::level_sketch::{self, Op, Sketch, SketchEditor, Tile};
use studio_core::ui_flow::{self, gen, Edge, Flow, Screen};
use studio_core::Role;

pub struct FlowTool {
    pub name: &'static str,
    pub description: &'static str,
    pub schema: fn() -> Value,
}

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

pub const TOOLS: &[FlowTool] = &[
    FlowTool {
        name: "ui_flow",
        description: "The game's UI screen flow in Design/ui/flow.toml: screens (full | modal | hud | overlay, transition, back = pop | none | to:<screen>) with wireframe elements on a 32×18 grid (kinds title label text button toggle slider dropdown list image panel input; rect [x,y,w,h]; focus = default focus; button action navigate:<screen> | open:<screen> | back | quit | event:<Name>; bind = value name for the controller) and edges for non-button transitions (trigger action:<InputAction> | event:<GameEvent> | timer:<seconds> | button:<element>). \
actions: get (flow + checks), check (unreachable screens, dead ends, missing back/close, broken targets, overlaps, controller d-pad reachability), starter (a main menu / settings / HUD / pause / game over / credits flow — saved when save:true and none exists), set (whole flow), set_screen (upsert one screen), remove_screen, add_edge, remove_edge. Writes need Design/ui/** access (2D/UI, Unity Systems); everyone else can read.",
        schema: || obj(json!({
            "action": {"type":"string","enum":["get","check","starter","set","set_screen","remove_screen","add_edge","remove_edge"]},
            "flow": {"type":"object","description":"set: the whole flow {version, start, screens:[…], edges:[…]}"},
            "screen": {"description":"set_screen: a screen object; remove_screen: its id"},
            "from": {"type":"string"}, "to": {"type":"string"}, "trigger": {"type":"string"},
            "save": {"type":"boolean","description":"starter: write it (default false = just return it)"}
        }), &["action"]),
    },
    FlowTool {
        name: "ui_screen_generate",
        description: "Generate UI Toolkit screens from the flow's wireframes: per screen Assets/_Project/UI/Flow/Screens/<Name>.uxml + .uss (absolute %-positioned elements, colours from the project's USS variables or the style bible, hover/focus states, transitions), a C# controller Assets/_Project/Scripts/UI/Flow/<Name>Screen.cs written once (never overwritten), flow.json and UIFlowConfig.asset for the ui-flow starter kit's UIFlowRouter (push/pop, Esc/B back, button actions, d-pad focus). Every UXML is checked with the resolution matrix (1080p, 4K, 21:9, 16:10) by default. Set previewOnly:true with a single screen id to review its four wireframes before writing any flow or Unity assets. Pass `wireframe` to replace a screen's elements first; pass `image` (a sketch/mock-up path) to see it as an image and get instructions — then call again with the wireframe you read from it. Files your role may not write are skipped and listed (2D/UI: no controllers/config; Unity Systems: everything). wireScene (Unity Systems, Unity connected) imports the assets and adds the UIFlowRouter + UIDocument to the open scene.",
        schema: || obj(json!({
            "screens": {"type":"array","items":{"type":"string"},"description":"screen ids (default: all)"},
            "screen": {"type":"string","description":"one screen id (with wireframe/image)"},
            "wireframe": {"type":"array","items":{"type":"object"},"description":"[{kind, text, x, y, w, h, action?, focus?, bind?, id?}] replaces that screen's elements (saved to flow.toml)"},
            "image": {"type":"string","description":"a sketch / mock-up image in the worktree to look at"},
            "wireScene": {"type":"boolean"},
            "matrix": {"type":"boolean","description":"run the resolution matrix (default true)"},
            "previewOnly": {"type":"boolean","description":"review a single screen at four sizes without saving or wiring it"}
        }), &[]),
    },
    FlowTool {
        name: "level_sketch",
        description: "Hand-drawn level sketches in Design/levels/<Name>.sketch.json (the studio's Sketch level tab). Glyphs: ' ' empty # wall . floor D door ~ water O pit / ramp (paint at its LOW level; it rises toward the neighbour one level higher) S spawn G goal E enemy P pickup ^ hazard; optional per-cell floor levels 0-9. \
actions: list, get (sketch + ASCII + validation + pacing), new {name,width,height} (walled room), set {name, rows, heights?, brief?}, paint {name, ops:[{op: paint|erase|rect|line|fill|height, x, y, x2?, y2?, tile?, size?, filled?, level?}]}, import_image {name, image, width, height?, colors?, mapping?} (k-means colours of a drawing/photo → tiles; without mapping you get the palette + a suggested mapping + a source and tile comparison; marker blobs collapse to one marker), export {name, save?: Assets/_Project/Levels/<Name>.level.json, minPath?, maxPath?} → the levelgen layout for unity_level_build (layoutPath) with the reachability check. Writes need Design/levels/** access.",
        schema: || obj(json!({
            "action": {"type":"string","enum":["list","get","new","set","paint","import_image","export"]},
            "name": {"type":"string"},
            "width": {"type":"integer"}, "height": {"type":"integer"},
            "rows": {"type":"array","items":{"type":"string"}},
            "heights": {"type":"array","items":{"type":"string"}},
            "brief": {"type":"string"},
            "ops": {"type":"array","items":{"type":"object"}},
            "image": {"type":"string"},
            "colors": {"type":"integer","description":"2..8 (default 5)"},
            "mapping": {"description":"palette index → tile: [\"wall\",\"floor\",…] or {\"0\":\"wall\",\"#3B7DD8\":\"water\"}"},
            "overwrite": {"type":"boolean"},
            "save": {"description":"import_image: true to save; export: a .level.json path"},
            "minPath": {"type":"integer"}, "maxPath": {"type":"integer"}
        }), &["action"]),
    },
];

/// Roles that should get each tool (mirror this in `studio-core/src/roles.rs`).
#[cfg_attr(not(test), allow(dead_code))]
pub const ROLE_TOOLS: &[(Role, &[&str])] = &[
    (Role::UiDesign2d, &["ui_flow", "ui_screen_generate"]),
    (Role::UnitySystems, &["ui_flow", "ui_screen_generate", "level_sketch"]),
    (Role::IdeationGeneralist, &["ui_flow", "level_sketch"]),
    (Role::Orchestrator, &["ui_flow"]),
    (Role::Modeling3d, &["level_sketch"]),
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

pub async fn dispatch(ctx: Arc<Ctx>, name: &str, a: Value) -> Result<Value> {
    match name {
        "ui_flow" => ui_flow_tool(&ctx, &a),
        "ui_screen_generate" => screen_generate(&ctx, &a).await,
        "level_sketch" => sketch_tool(&ctx, &a).await,
        other => bail!("unknown tool `{other}`"),
    }
}

// ------------------------------------------------------------------ ui_flow

fn flow_json(flow: &Flow) -> Value {
    let findings = ui_flow::check(flow);
    json!({
        "summary": ui_flow::summary(flow, &findings),
        "flow": flow,
        "links": flow.links().iter().map(|l| format!("{} → {} ({})", l.from, l.to, l.label)).collect::<Vec<_>>(),
        "findings": findings,
    })
}

fn save_flow(ctx: &Ctx, flow: &Flow) -> Result<Value> {
    let (_, rel) = ctx.write_path(ui_flow::FLOW_PATH)?;
    ui_flow::save(&ctx.worktree, flow)?;
    let mut v = flow_json(flow);
    v["saved"] = json!(rel);
    Ok(v)
}

fn load_flow(ctx: &Ctx) -> Result<Flow> {
    ui_flow::load(&ctx.worktree)?.context("there is no Design/ui/flow.toml yet — start with ui_flow {action:\"starter\", save:true} or set a flow")
}

fn ui_flow_tool(ctx: &Ctx, a: &Value) -> Result<Value> {
    match s(a, "action").unwrap_or("get") {
        "get" | "check" => {
            let flow = load_flow(ctx)?;
            let mut v = flow_json(&flow);
            if s(a, "action") == Some("check") {
                v.as_object_mut().unwrap().remove("flow");
            }
            Ok(v)
        }
        "starter" => {
            let flow = Flow::starter();
            if a["save"].as_bool().unwrap_or(false) {
                if ui_flow::load(&ctx.worktree)?.is_some() {
                    bail!("Design/ui/flow.toml already exists — edit it with set / set_screen");
                }
                save_flow(ctx, &flow)
            } else {
                Ok(flow_json(&flow))
            }
        }
        "set" => {
            let flow: Flow = serde_json::from_value(a.get("flow").cloned().context("flow is required")?).context("flow must be {version, start, screens, edges}")?;
            save_flow(ctx, &flow)
        }
        "set_screen" => {
            let mut flow = ui_flow::load(&ctx.worktree)?.unwrap_or_else(|| Flow { version: 1, start: String::new(), screens: vec![], edges: vec![] });
            let screen: Screen = serde_json::from_value(a.get("screen").cloned().context("screen is required")?).context("screen must be {id, title, kind, elements, …}")?;
            if flow.start.is_empty() {
                flow.start = screen.id.clone();
            }
            ui_flow::upsert_screen(&mut flow, screen);
            save_flow(ctx, &flow)
        }
        "remove_screen" => {
            let mut flow = load_flow(ctx)?;
            let id = a["screen"].as_str().context("screen (id) is required")?;
            let before = flow.screens.len();
            flow.screens.retain(|s| s.id != id);
            if flow.screens.len() == before {
                bail!("no screen `{id}`");
            }
            flow.edges.retain(|e| e.from != id && e.to != id);
            save_flow(ctx, &flow)
        }
        "add_edge" => {
            let mut flow = load_flow(ctx)?;
            let e = Edge { from: s(a, "from").context("from")?.into(), to: s(a, "to").context("to")?.into(), trigger: s(a, "trigger").context("trigger (action:/event:/timer:/button:)")?.into() };
            ui_flow::Trigger::parse(&e.trigger)?;
            flow.edges.push(e);
            save_flow(ctx, &flow)
        }
        "remove_edge" => {
            let mut flow = load_flow(ctx)?;
            let (from, to) = (s(a, "from").context("from")?, s(a, "to").context("to")?);
            let trig = s(a, "trigger");
            let before = flow.edges.len();
            flow.edges.retain(|e| !(e.from == from && e.to == to && trig.is_none_or(|t| t == e.trigger)));
            if flow.edges.len() == before {
                bail!("no edge {from} → {to}");
            }
            save_flow(ctx, &flow)
        }
        other => bail!("unknown ui_flow action `{other}`"),
    }
}

// ------------------------------------------------------------------ ui_screen_generate

fn matrix(root: &std::path::Path, rels: &[String]) -> Vec<Value> {
    rels.iter()
        .map(|rel| match studio_media::uxml::render_matrix(&root.join(rel), &studio_media::uxml::MatrixOptions::default()) {
            Ok(r) => {
                let problems: Vec<String> = r
                    .per_resolution
                    .iter()
                    .filter(|p| !p.pass)
                    .map(|p| {
                        format!(
                            "{}: {} overlap(s), {} offscreen, {} text overflow(s)",
                            p.name,
                            p.overlaps.len(),
                            p.offscreen.len(),
                            p.text_overflow.len()
                        )
                    })
                    .collect();
                json!({"uxml": rel, "pass": r.pass, "problems": problems})
            }
            Err(e) => json!({"uxml": rel, "pass": false, "problems": [format!("{e:#}")]}),
        })
        .collect()
}

fn render_screen_proposal(ctx: &Ctx, screen: &Screen) -> Result<Value> {
    let scratch = tempfile::tempdir()?;
    let source = gen::write_preview_source(&ctx.worktree, screen, scratch.path())?;
    let mut preview = crate::tools::render_ui_resolution_matrix(
        ctx, studio_core::tool_preview::Kind::UiScreenPreview, &source, Default::default(),
    )?;
    preview["uxml"] = json!(gen::uxml_rel(screen));
    preview["stylesheets"] = json!([gen::uss_rel(screen)]);
    preview["previewOnly"] = json!(true);
    preview["screen"] = json!(screen.id);
    Ok(preview)
}

async fn screen_generate(ctx: &Arc<Ctx>, a: &Value) -> Result<Value> {
    let preview_only = a["previewOnly"].as_bool().unwrap_or(false);
    if preview_only {
        anyhow::ensure!(
            a.get("screens").is_none() && a.get("image").is_none() && s(a, "screen").is_some(),
            "Preview requires one screen id and accepts an optional wireframe"
        );
        anyhow::ensure!(
            a["wireScene"].as_bool() != Some(true) && a["matrix"].as_bool() != Some(false),
            "Preview runs the matrix and cannot wire a Unity scene"
        );
    }
    if let Some(img) = s(a, "image") {
        let (abs, rel) = ctx.read_path(img)?;
        let png = tokio::task::spawn_blocking(move || studio_media::color_cluster::preview_png(&abs, 1024)).await??;
        use base64::Engine;
        let screen = s(a, "screen").unwrap_or("<screen id>");
        return Ok(json!({
            "image": rel,
            "next": format!("Read the attached sketch and call ui_screen_generate {{screen: \"{screen}\", previewOnly: true, wireframe: [{{kind, text, x, y, w, h, action?, focus?}}…]}} on the {}×{} grid (x right, y down). Buttons get navigate:/open:/back/quit/event: actions using the flow's screen ids.", ui_flow::GRID_W, ui_flow::GRID_H),
            "__image_inline": {"data": base64::engine::general_purpose::STANDARD.encode(png), "mimeType": "image/png"},
        }));
    }
    let mut flow = load_flow(ctx)?;
    let mut only: Option<Vec<String>> = a.get("screens").and_then(Value::as_array).map(|v| v.iter().filter_map(|x| x.as_str().map(String::from)).collect());
    if let Some(id) = s(a, "screen") {
        only = Some(vec![id.to_string()]);
        if let Some(w) = a.get("wireframe") {
            let els = ui_flow::parse_elements(&json!({"elements": w}))?;
            flow.screen_mut(id).with_context(|| format!("no screen `{id}` — add it with ui_flow set_screen first"))?.elements = els;
            if !preview_only {
                ctx.write_path(ui_flow::FLOW_PATH)?;
                ui_flow::save(&ctx.worktree, &flow)?;
            }
        }
        if preview_only {
            let screen = flow.screen(id).with_context(|| format!("no screen `{id}`"))?.clone();
            let ctx = ctx.clone();
            return tokio::task::spawn_blocking(move || render_screen_proposal(&ctx, &screen)).await?;
        }
    }
    if let Some(o) = &only {
        for id in o {
            if flow.screen(id).is_none() {
                bail!("no screen `{id}`");
            }
        }
    }
    let root = ctx.worktree.clone();
    let can_write = |rel: &str| ctx.write_path(rel).is_ok();
    let report = gen::build(&root, &flow, only.as_deref(), &can_write)?;
    if let Some(idea) = ctx.idea.as_deref() {
        studio_core::forge::record_bridge_paths(&ctx.db, idea, ctx.role, &report.written)?;
    }
    let matrix_enabled = a["matrix"].as_bool().unwrap_or(true);
    let checks = if matrix_enabled {
        let r = root.clone();
        let ux = report.uxml.clone();
        tokio::task::spawn_blocking(move || matrix(&r, &ux)).await?
    } else {
        vec![]
    };
    let mut scene = Value::Null;
    if a["wireScene"].as_bool().unwrap_or(false) {
        if !report.skipped.iter().any(|p| p == gen::CONFIG_ASSET) {
            let r = ctx.bridge().call("ui_flow_build", json!({"config": gen::CONFIG_ASSET, "addToScene": true}), &ctx.bridge_opts(180)).await?;
            scene = r.into_result().unwrap_or_else(|e| json!({"error": format!("{e:#}")}));
        } else {
            scene = json!({"skipped": "only Unity Systems wires the router into a scene"});
        }
    }
    let matrix_pass = (!checks.is_empty()).then(|| checks.iter().all(|c| c["pass"] == true));
    Ok(json!({
        "report": report,
        "resolutionMatrix": checks,
        "scene": scene,
        "resolutionMatrixPass": matrix_pass,
        "next": match matrix_pass {
            Some(true) => "Screens pass the resolution matrix. Unity Systems can use wireScene:true or Build in Unity to add the UIFlowRouter.",
            Some(false) => "Review the reported layout or rendering problems and generate again.",
            None if !matrix_enabled => "The resolution matrix was turned off for this generation.",
            None => "No generated screens were available for the resolution matrix.",
        },
    }))
}

// ------------------------------------------------------------------ level_sketch

fn export_json(e: &level_sketch::Export) -> Value {
    json!({
        "summary": level_sketch::summary(e),
        "valid": e.layout.validation.ok,
        "validation": e.layout.validation,
        "pacing": e.pacing,
        "warnings": e.warnings,
    })
}

fn sketch_json(sk: &Sketch) -> Value {
    let ex = level_sketch::to_layout(sk, 0, usize::MAX);
    let mut v = json!({"name": sk.name, "file": level_sketch::rel_path(&sk.name), "width": sk.width, "height": sk.height, "ascii": sk.ascii(), "sketch": sk});
    match ex {
        Ok(e) => {
            for (k, val) in export_json(&e).as_object().unwrap() {
                v[k] = val.clone();
            }
        }
        Err(e) => v["error"] = json!(format!("{e:#}")),
    }
    v
}

fn save_sketch(ctx: &Ctx, sk: &Sketch) -> Result<Value> {
    ctx.write_path(&level_sketch::rel_path(&sk.name))?;
    level_sketch::save(&ctx.worktree, sk)?;
    let mut v = sketch_json(sk);
    v["saved"] = json!(level_sketch::rel_path(&sk.name));
    Ok(v)
}

/// `["wall","floor"]` or `{"0":"wall","#3B7DD8":"water"}` → tile per palette index.
pub fn parse_mapping(m: &Value, palette: &[studio_media::color_cluster::Cluster]) -> Result<Vec<Tile>> {
    let mut out: Vec<Tile> = palette.iter().map(|c| level_sketch::suggest_tile(c.rgb)).collect();
    match m {
        Value::Array(a) => {
            for (i, t) in a.iter().enumerate() {
                if i < out.len() {
                    out[i] = Tile::parse(t.as_str().context("mapping entries are tile names")?)?;
                }
            }
        }
        Value::Object(o) => {
            for (k, t) in o {
                let tile = Tile::parse(t.as_str().context("mapping values are tile names")?)?;
                let idx = if let Ok(i) = k.parse::<usize>() {
                    i
                } else {
                    palette.iter().position(|c| c.hex.eq_ignore_ascii_case(k.trim())).with_context(|| format!("mapping key `{k}` is neither a palette index nor one of its colours"))?
                };
                if idx >= out.len() {
                    bail!("mapping index {idx} is outside the {}-colour palette", out.len());
                }
                out[idx] = tile;
            }
        }
        Value::Null => {}
        _ => bail!("mapping must be an array or an object"),
    }
    Ok(out)
}

/// Compare the source and final tile interpretation on the same grid. Sampling
/// the sketch after marker reduction also shows which markers will survive export.
fn sketch_comparison(source: &image::RgbaImage, sketch: &Sketch) -> Result<Vec<u8>> {
    use image::{imageops, Rgba, RgbaImage};

    let cells = sketch.cells()?;
    let columns = sketch.width as u32;
    let rows = sketch.height as u32;
    let cell_size = 480 / columns.max(rows);
    let (width, height) = (columns * cell_size, rows * cell_size);
    const DIVIDER: u32 = 8;
    let mut comparison = RgbaImage::from_pixel(width * 2 + DIVIDER, height, Rgba([24, 28, 36, 255]));
    let mut source_panel = RgbaImage::from_pixel(width, height, Rgba([20, 22, 27, 255]));
    let reference = imageops::resize(source, width, height, imageops::FilterType::Triangle);
    imageops::overlay(&mut source_panel, &reference, 0, 0);
    imageops::replace(&mut comparison, &source_panel, 0, 0);

    let mapped = RgbaImage::from_fn(width, height, |x, y| {
        let cx = x / cell_size;
        let cy = y / cell_size;
        let tile = cells[(cy * columns + cx) as usize];
        let [_, r, g, b] = tile.color().to_be_bytes();
        Rgba([r, g, b, 255])
    });
    imageops::replace(&mut comparison, &mapped, i64::from(width + DIVIDER), 0);
    let (width, height) = comparison.dimensions();
    studio_media::exposure::encode_png(width, height, comparison.into_raw())
}

async fn sketch_tool(ctx: &Ctx, a: &Value) -> Result<Value> {
    let name = || s(a, "name").context("name is required");
    match s(a, "action").unwrap_or("list") {
        "list" => Ok(json!({"sketches": level_sketch::list(&ctx.worktree), "folder": level_sketch::SKETCH_DIR})),
        "get" => Ok(sketch_json(&level_sketch::load(&ctx.worktree, name()?)?)),
        "new" => {
            let n = name()?;
            if level_sketch::load(&ctx.worktree, n).is_ok() && !a["overwrite"].as_bool().unwrap_or(false) {
                bail!("sketch `{n}` exists — pass overwrite:true to replace it");
            }
            let w = a["width"].as_u64().unwrap_or(32) as usize;
            let h = a["height"].as_u64().unwrap_or(20) as usize;
            let mut sk = Sketch::new(n, w, h)?;
            sk.brief = s(a, "brief").unwrap_or_default().chars().take(2000).collect();
            save_sketch(ctx, &sk)
        }
        "set" => {
            let n = name()?;
            let rows: Vec<String> = a["rows"].as_array().context("rows is required")?.iter().map(|r| r.as_str().unwrap_or_default().to_string()).collect();
            let width = rows.iter().map(|r| r.chars().count()).max().unwrap_or(0);
            let heights: Vec<String> = a["heights"].as_array().map(|v| v.iter().map(|r| r.as_str().unwrap_or_default().to_string()).collect()).unwrap_or_default();
            let rows = rows.into_iter().map(|r| format!("{r:<width$}")).collect::<Vec<_>>();
            let sk = Sketch { version: 1, name: n.into(), width, height: rows.len(), rows, heights, brief: s(a, "brief").unwrap_or_default().chars().take(2000).collect() };
            save_sketch(ctx, &sk)
        }
        "paint" => {
            let sk = level_sketch::load(&ctx.worktree, name()?)?;
            let ops: Vec<Op> = serde_json::from_value(a.get("ops").cloned().context("ops is required")?).context("ops: [{op: paint|erase|rect|line|fill|height, x, y, …}]")?;
            if ops.len() > 2000 {
                bail!("at most 2000 ops per call");
            }
            let mut ed = SketchEditor::new(&sk)?;
            for (i, op) in ops.iter().enumerate() {
                ed.apply(op).with_context(|| format!("ops[{i}]"))?;
            }
            save_sketch(ctx, &ed.to_sketch())
        }
        "import_image" => {
            let n = name()?.to_string();
            let (abs, rel) = ctx.read_path(s(a, "image").context("image is required")?)?;
            let w = a["width"].as_u64().unwrap_or(32).clamp(level_sketch::MIN_SIZE as u64, level_sketch::MAX_W as u64) as usize;
            let h = a["height"].as_u64().unwrap_or(0) as usize;
            let k = a["colors"].as_u64().unwrap_or(5).clamp(2, studio_media::color_cluster::MAX_K as u64) as usize;
            let request_mapping = a.get("mapping").cloned().unwrap_or(Value::Null);
            let save = a["save"].as_bool().unwrap_or(false) || !request_mapping.is_null();
            let (sk, palette, png) = tokio::task::spawn_blocking(move || -> Result<_> {
                use studio_media::color_cluster;
                let source = color_cluster::load(&abs)?;
                let h = if h == 0 {
                    ((w as f32) * source.height() as f32 / source.width().max(1) as f32)
                        .round().max(level_sketch::MIN_SIZE as f32) as usize
                } else {
                    h
                };
                if !(level_sketch::MIN_SIZE..=level_sketch::MAX_H).contains(&h) {
                    bail!("the image gives a {w}×{h} grid — pass height ({}..={})", level_sketch::MIN_SIZE, level_sketch::MAX_H);
                }
                let c = color_cluster::cluster(&source, w, h, k)?;
                let mapping = parse_mapping(&request_mapping, &c.palette)?;
                let sk = level_sketch::from_clusters(&n, c.width, c.height, &c.cells, &mapping)?;
                let palette: Vec<_> = c.palette.iter().zip(&mapping).enumerate().map(|(i, (p, t))| {
                    json!({"index": i, "color": p.hex, "share": p.share, "tile": t.as_str()})
                }).collect();
                let png = sketch_comparison(&source, &sk)?;
                Ok((sk, palette, png))
            }).await??;
            let mut v = if save { save_sketch(ctx, &sk)? } else { sketch_json(&sk) };
            v["palette"] = json!(palette);
            v["image"] = json!(rel);
            v["comparison"] = json!({"left": "Source on sketch grid", "right": "Mapped tiles"});
            use base64::Engine;
            v["__image_inline"] = json!({"data": base64::engine::general_purpose::STANDARD.encode(&png), "mimeType": "image/png"});
            if let Some(idea) = ctx.idea.clone() {
                let project = ctx.project.clone();
                let worktree = ctx.worktree.clone();
                let role = ctx.role;
                match crate::gen::blocking(move || {
                    studio_core::tool_preview::write_level_sketch_preview(&project, &worktree, &idea, role, &png)
                }).await {
                    Ok(receipt) => v["previewReceipt"] = json!(receipt),
                    Err(error) => {
                        tracing::warn!(%error, "Could not save the level sketch comparison");
                        v["previewStatus"] = json!("The comparison was generated but could not be saved for Review.");
                    }
                }
            }
            if !save {
                v["next"] = json!(r#"Compare the source (left) with the mapped tiles (right). To save, call import_image again with a mapping such as {"0":"floor","1":"wall"}, or pass save:true to use the suggested mapping."#);
            }
            Ok(v)
        }
        "export" => {
            let sk = level_sketch::load(&ctx.worktree, name()?)?;
            let min = a["minPath"].as_u64().unwrap_or(0) as usize;
            let max = a["maxPath"].as_u64().map(|v| v as usize).unwrap_or(usize::MAX);
            let ex = level_sketch::to_layout(&sk, min, max)?;
            let mut v = export_json(&ex);
            v["layout"] = serde_json::to_value(&ex.layout)?;
            v["ascii"] = json!(ex.layout.grid.join("\n"));
            if let Some(p) = s(a, "save") {
                let (abs, rel) = ctx.write_path(p)?;
                if !rel.ends_with(".level.json") {
                    bail!("save path must end with .level.json (e.g. Assets/_Project/Levels/{}.level.json)", level_sketch::stem(&sk.name));
                }
                if let Some(d) = abs.parent() {
                    std::fs::create_dir_all(d)?;
                }
                std::fs::write(&abs, serde_json::to_string_pretty(&ex.layout)?)?;
                v["saved"] = json!(rel);
                v["next"] = json!(format!("unity_level_build {{layoutPath: \"{rel}\", mode: \"blockout\", scenePath: \"Assets/_Project/Scenes/Levels/{}.unity\"}}", level_sketch::stem(&sk.name)));
            }
            Ok(v)
        }
        other => bail!("unknown level_sketch action `{other}`"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use studio_core::ui_flow::Flow;

    #[test]
    fn sketch_comparison_renders_the_actual_map_beside_the_source() -> Result<()> {
        let source = image::RgbaImage::from_pixel(8, 6, image::Rgba([200, 40, 10, 255]));
        let mut sketch = SketchEditor::new(&Sketch::new("sample", 8, 6)?)?;
        sketch.paint(1, 1, Tile::Water, 1);
        let bytes = sketch_comparison(&source, &sketch.to_sketch())?;
        let frame = image::load_from_memory(&bytes)?.into_rgba8();
        assert_eq!(frame.dimensions(), (968, 360));
        assert_eq!(frame.get_pixel(90, 90).0, [200, 40, 10, 255]);
        assert_eq!(frame.get_pixel(484, 90).0, [24, 28, 36, 255]);
        assert_eq!(frame.get_pixel(578, 90).0, [59, 125, 216, 255]);
        assert_eq!(frame.get_pixel(500, 90).0, [90, 98, 112, 255]);
        Ok(())
    }

    #[test]
    fn starter_screens_pass_the_resolution_matrix() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("Assets")).unwrap();
        let r = gen::build(tmp.path(), &Flow::starter(), None, &|_| true).unwrap();
        let checks = matrix(tmp.path(), &r.uxml);
        assert_eq!(checks.len(), 6);
        for c in &checks {
            assert_eq!(c["pass"], true, "{c}");
        }
    }

    #[test]
    fn mappings_by_index_and_colour() {
        let pal = vec![
            studio_media::color_cluster::Cluster { rgb: [240, 240, 240], hex: "#F0F0F0".into(), share: 0.6 },
            studio_media::color_cluster::Cluster { rgb: [10, 10, 10], hex: "#0A0A0A".into(), share: 0.3 },
            studio_media::color_cluster::Cluster { rgb: [40, 90, 220], hex: "#285ADC".into(), share: 0.1 },
        ];
        assert_eq!(parse_mapping(&Value::Null, &pal).unwrap(), vec![Tile::Floor, Tile::Wall, Tile::Water], "suggestions");
        assert_eq!(parse_mapping(&json!(["floor", "pit"]), &pal).unwrap(), vec![Tile::Floor, Tile::Pit, Tile::Water]);
        assert_eq!(parse_mapping(&json!({"#285adc": "hazard", "0": "door"}), &pal).unwrap(), vec![Tile::Door, Tile::Wall, Tile::Hazard]);
        assert!(parse_mapping(&json!({"7": "wall"}), &pal).is_err());
        assert!(parse_mapping(&json!({"#123456": "wall"}), &pal).is_err());
    }

    #[test]
    fn role_tools_match_the_allowlists() {
        for (role, tools) in ROLE_TOOLS {
            for t in *tools {
                assert!(role.may_call(t), "{role} should be allowed {t}");
            }
        }
        assert!(!Role::AudioSound.may_call("ui_flow"));
    }
}
