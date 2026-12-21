//! `gamedev-studio-mcp` — the studio's MCP server (stdio, newline-delimited
//! JSON-RPC 2.0). Codex spawns one instance per agent thread with
//! `--role/--idea/--worktree`, so every tool call is scoped and checked
//! against that role's allowlists. No network listener is ever opened.

mod anim_vfx_tools;
mod audio2d_tools;
mod asset3d;
mod extsrc_tools;
mod assets;
mod balance_tools;
mod batch_wait;
mod blender;
mod blender_batch;
mod design_tools;
mod env_tools;
mod flow_sketch;
mod gameplay_design;
mod gate;
mod gen;
mod plugin_tools;
mod netcode_crash;
mod knowledge;
mod narrative_tools;
mod qa_regress;
mod music_tools;
mod voice_tools;
mod health;
mod license_tools;
mod ai_feel_tools;
mod guardrail_tools;
mod perf_tools;
mod difficulty_tools;
mod items_tools;
mod dressing_physics;
mod world_tools;
mod tools;
mod accessibility;
mod tutorial_tools;
mod unity_extra;
mod unity_ai_play;
mod unity_cinematics;
mod unity_playtest;
mod unity_tweak;
mod steam;
mod studio_actions;
mod release_tools;
mod l10n_qa_tools;
mod workspace_tools;

use anyhow::Result;
use clap::Parser;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{atomic::{AtomicBool, Ordering}, Arc};
use studio_core::Role;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

pub const PROTOCOL_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

#[derive(Parser, Debug, Clone)]
#[command(name = "gamedev-studio-mcp", version, about = "MAGS MCP server (stdio)")]
pub struct Args {
    /// Main project root (holds .gamedev-studio/studio.db).
    #[arg(long, env = "STUDIO_PROJECT_ROOT")]
    pub project: PathBuf,
    /// The agent's worktree (defaults to the project root).
    #[arg(long, env = "STUDIO_WORKTREE")]
    pub worktree: Option<PathBuf>,
    /// Calling agent role (`unity-systems`, `3d-modeling`, ...).
    #[arg(long, env = "STUDIO_AGENT_ROLE", default_value = "orchestrator")]
    pub role: String,
    #[arg(long, env = "STUDIO_IDEA_ID")]
    pub idea: Option<String>,
    /// Plugin role (`<plugin>/<role>`) this thread runs as.
    #[arg(long, env = "STUDIO_PERSONA")]
    pub persona: Option<String>,
}

pub struct Ctx {
    pub project: PathBuf,
    pub worktree: PathBuf,
    pub role: Role,
    pub idea: Option<String>,
    pub db: studio_core::db::Db,
    pub cfg: studio_core::config::StudioConfig,
    pub blender: blender::BlenderProxy,
    /// Enabled + consented plugins (loaded once per server start).
    pub plugins: Vec<studio_core::plugins::Plugin>,
    pub persona: Option<String>,
}

impl Ctx {
    pub fn new(args: &Args) -> Result<Self> {
        let project = studio_core::guard::dunce_canonical(&args.project);
        let worktree = args
            .worktree
            .clone()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| studio_core::guard::dunce_canonical(&p))
            .unwrap_or_else(|| project.clone());
        let role: Role = args.role.parse().map_err(anyhow::Error::msg)?;
        let db = studio_core::db::Db::open(&project.join(".gamedev-studio").join("studio.db"))?;
        let cfg = studio_core::config::StudioConfig::default_path()
            .and_then(|p| studio_core::config::StudioConfig::load(&p).ok())
            .unwrap_or_default();
        let blender = blender::BlenderProxy::new(cfg.blender.mcp_command.clone());
        let plugins = plugin_tools::load(&project, &cfg);
        let persona = args.persona.clone().filter(|s| !s.is_empty());
        Ok(Self { project, worktree, role, idea: args.idea.clone().filter(|s| !s.is_empty()), db, cfg, blender, plugins, persona })
    }
}

fn response(id: &Value, result: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string()
}

fn error(id: &Value, code: i64, message: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}).to_string()
}

pub async fn handle(ctx: Arc<Ctx>, msg: Value) -> Option<String> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(Value::as_str).unwrap_or_default().to_owned();
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let id = id?; // notifications get no response
    Some(match method.as_str() {
        "initialize" => {
            let requested = params.get("protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL_VERSIONS[0]);
            let version = if PROTOCOL_VERSIONS.contains(&requested) { requested } else { PROTOCOL_VERSIONS[0] };
            response(
                &id,
                json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": {"name": "gamedev-studio", "title": "MAGS", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": format!(
                        "Studio tools for the {} agent. Paths are relative to your worktree. Raw .unity/.prefab/.mat/.anim/.controller/.asset YAML edits are forbidden: use unity_prefab_wire / unity_live_eval. Unity batch requests share one FIFO slot. A queued tool can wait up to 45 minutes before creating its Editor log. Wait for its result and do not launch a duplicate.",
                        ctx.role.display_name()
                    ),
                }),
            )
        }
        "ping" => response(&id, json!({})),
        "tools/list" => {
            let mut tools = plugin_tools::filter_builtin(&ctx, tools::list(ctx.role));
            tools.extend(plugin_tools::list(&ctx));
            response(&id, json!({ "tools": tools }))
        }
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or_default().to_owned();
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            response(&id, tools::call(ctx, &name, args).await)
        }
        "resources/list" => response(&id, json!({"resources": []})),
        "prompts/list" => response(&id, json!({"prompts": []})),
        other => error(&id, -32601, &format!("method not found: {other}")),
    })
}

fn main() -> Result<()> {
    #[cfg(target_os = "macos")]
    studio_proc::extend_macos_path();
    run_server()
}

#[tokio::main]
async fn run_server() -> Result<()> {
    // stdout is the protocol channel: logs go to %LOCALAPPDATA%\gamedev-studio\logs\mcp-<role>.log (or stderr).
    let args = Args::parse();
    let filter = tracing_subscriber::EnvFilter::try_from_env("STUDIO_MCP_LOG").unwrap_or_else(|_| "info".into());
    // ureq logs raw request headers (API keys) at TRACE: cap the HTTP stack at DEBUG whatever STUDIO_MCP_LOG says
    let filter = ["ureq=debug", "ureq_proto=debug", "rustls=info"].iter().fold(filter, |f, d| f.add_directive(d.parse().expect("static directive")));
    let log_file = studio_core::config::logs_dir().and_then(|d| {
        std::fs::create_dir_all(&d).ok()?;
        std::fs::OpenOptions::new().create(true).append(true).open(d.join(format!("mcp-{}.log", args.role))).ok()
    });
    match log_file {
        Some(f) => tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false).with_writer(std::sync::Mutex::new(f)).init(),
        None => tracing_subscriber::fmt().with_writer(std::io::stderr).with_env_filter(filter).init(),
    }
    tracing::info!(role = %args.role, idea = ?args.idea, "gamedev-studio-mcp starting");
    let ctx = Arc::new(Ctx::new(&args)?);
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        let mut out = tokio::io::stdout();
        while let Some(line) = rx.recv().await {
            if out.write_all(line.as_bytes()).await.is_err() || out.write_all(b"\n").await.is_err() {
                break;
            }
            let _ = out.flush().await;
        }
    });
    let mut pending = batch_wait::Pending::default();
    let disconnected = Arc::new(AtomicBool::new(false));
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let _ = tx.send(error(&Value::Null, -32700, &format!("parse error: {e}")));
                continue;
            }
        };
        if msg["method"] == "notifications/cancelled" && msg.get("id").is_none() {
            pending.cancel(&msg["params"]["requestId"]);
            continue;
        }
        let cancelled = pending.register(&msg);
        let closed = disconnected.clone();
        let ctx = ctx.clone();
        let tx = tx.clone();
        tokio::spawn(async move {
            let reply = if let Some(cancelled) = cancelled {
                let report = batch_wait::reporter(&msg, tx.clone());
                // Do not start a delayed scene mutation after the worker has left.
                let stop = move |queued: bool| cancelled.load(Ordering::Acquire)
                    || (queued && closed.load(Ordering::Acquire));
                studio_core::unity::observe_batch_wait(stop, report, handle(ctx, msg)).await
            } else {
                handle(ctx, msg).await
            };
            if let Some(resp) = reply {
                let _ = tx.send(resp);
            }
        });
    }
    disconnected.store(true, Ordering::Release);
    drop(tx);
    let _ = writer.await;
    Ok(())
}
