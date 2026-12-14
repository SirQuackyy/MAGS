//! `blender_queue_lock`: serialized proxy to the Blender MCP server.
//!
//! Every agent thread gets its own `gamedev-studio-mcp`, but Blender's add-on
//! socket (127.0.0.1:9876) handles one client at a time. Calls are therefore
//! serialized twice: a `tokio::sync::Semaphore(1)` inside this process and an
//! OS file lock shared by all processes on the machine. The proxied server is
//! started using the configured command or platform Python environment.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::{Mutex, Semaphore};

struct Conn {
    _child: Child,
    stdin: ChildStdin,
    lines: Lines<BufReader<ChildStdout>>,
}

pub struct BlenderProxy {
    command: Vec<String>,
    sem: Semaphore,
    conn: Mutex<Option<Conn>>,
    next_id: AtomicI64,
}

fn lock_path() -> std::path::PathBuf {
    std::env::temp_dir().join("gamedev-studio-blender.lock")
}

/// Cross-process exclusive lock (released when the guard drops). Shared with `blender_batch`.
pub(crate) struct MachineLock(std::fs::File);

impl MachineLock {
    pub(crate) async fn acquire(timeout: Duration) -> Result<Self> {
        let path = lock_path();
        tokio::time::timeout(
            timeout,
            tokio::task::spawn_blocking(move || -> Result<Self> {
                let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path)?;
                f.lock()?;
                Ok(Self(f))
            }),
        )
        .await
        .map_err(|_| anyhow!("timed out waiting for the Blender queue lock (another agent is using Blender)"))??
    }
}

impl Drop for MachineLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Older settings stored the Windows default even when Setup installed
/// mcp-for-blender into the studio virtual environment. Preserve custom commands.
fn proxy_command(command: Vec<String>, venv: Option<std::path::PathBuf>, mac: bool) -> Vec<String> {
    let default = command.is_empty() || (command.len() == 3
        && matches!(command[0].as_str(), "py" | "python3")
        && command[1] == "-m" && command[2] == "blender_mcp");
    if !default { return command; }
    if let Some(py) = venv.filter(|p| p.is_file()) {
        return vec![py.to_string_lossy().into_owned(), "-m".into(), "blender_mcp".into()];
    }
    if mac {
        if let Ok(cli) = which::which("mcp-for-blender") {
            return vec![cli.to_string_lossy().into_owned()];
        }
        // Existing uvx users can reuse their cached MCP without a new install.
        if let Ok(uvx) = which::which("uvx") {
            return vec![uvx.to_string_lossy().into_owned(), "--offline".into(), "mcp-for-blender==2.5.2".into()];
        }
    }
    if !command.is_empty() && !mac { return command; }
    vec![studio_proc::Tool::Python.default_program().into(), "-m".into(), "blender_mcp".into()]
}

/// Provider tokens belong to the MAGS client. Keep them out of Blender,
/// its Python environment, and any child processes started by the add-on.
pub(crate) fn remove_provider_keys(cmd: &mut tokio::process::Command) {
    for name in ["TRIPO_API_KEY", "OPENAI_API_KEY", "ELEVENLABS_API_KEY", "SKETCHFAB_API_TOKEN", "POLYPIZZA_API_KEY"] {
        cmd.env_remove(name);
    }
}

impl BlenderProxy {
    pub fn new(command: Vec<String>) -> Self {
        let venv = studio_core::config::studio_data_dir().filter(|_| !cfg!(windows)).map(|dir| dir.join("venv/bin/python3"));
        let command = proxy_command(command, venv, cfg!(target_os = "macos"));
        Self { command, sem: Semaphore::new(1), conn: Mutex::new(None), next_id: AtomicI64::new(1) }
    }

    async fn rpc(&self, conn: &mut Conn, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let line = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}).to_string();
        conn.stdin.write_all(line.as_bytes()).await?;
        conn.stdin.write_all(b"\n").await?;
        conn.stdin.flush().await?;
        let fut = async {
            while let Some(l) = conn.lines.next_line().await? {
                let Ok(v) = serde_json::from_str::<Value>(&l) else { continue };
                if v.get("id").and_then(Value::as_i64) == Some(id) {
                    if let Some(e) = v.get("error") {
                        bail!("blender mcp error: {e}");
                    }
                    return Ok(v.get("result").cloned().unwrap_or(Value::Null));
                }
            }
            bail!("Blender MCP stopped. In Setup, install the Blender MCP package and enable the add-on, or check blender.mcp_command in config.toml.")
        };
        tokio::time::timeout(timeout, fut).await.map_err(|_| anyhow!("blender mcp `{method}` timed out"))?
    }

    async fn ensure(&self) -> Result<tokio::sync::MutexGuard<'_, Option<Conn>>> {
        let mut g = self.conn.lock().await;
        if g.is_none() {
            let (prog, rest) = self.command.split_first().context("empty blender mcp command")?;
            let mut cmd = studio_proc::tokio_command(prog);
            remove_provider_keys(&mut cmd);
            cmd.args(rest)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null());
            let mut child = cmd.spawn().with_context(|| format!("starting `{}`", self.command.join(" ")))?;
            let stdin = child.stdin.take().context("stdin")?;
            let stdout = child.stdout.take().context("stdout")?;
            let mut conn = Conn { _child: child, stdin, lines: BufReader::new(stdout).lines() };
            self.rpc(
                &mut conn,
                "initialize",
                json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"gamedev-studio-blender-proxy","version":env!("CARGO_PKG_VERSION")}}),
                Duration::from_secs(30),
            )
            .await?;
            let note = json!({"jsonrpc":"2.0","method":"notifications/initialized"}).to_string();
            conn.stdin.write_all(note.as_bytes()).await?;
            conn.stdin.write_all(b"\n").await?;
            *g = Some(conn);
        }
        Ok(g)
    }

    pub async fn list_tools(&self) -> Result<Value> {
        let _p = self.sem.acquire().await?;
        let mut g = self.ensure().await?;
        let conn = g.as_mut().unwrap();
        let result = self.rpc(conn, "tools/list", json!({}), Duration::from_secs(30)).await;
        if result.is_err() { *g = None; }
        result
    }

    /// Serialized `tools/call` on the Blender MCP server.
    pub async fn call(&self, tool: &str, arguments: Value, timeout: Duration) -> Result<Value> {
        let _p = self.sem.acquire().await?;
        let _machine = MachineLock::acquire(Duration::from_secs(600)).await?;
        let mut g = self.ensure().await?;
        let conn = g.as_mut().unwrap();
        let r = self.rpc(conn, "tools/call", json!({"name": tool, "arguments": arguments}), timeout).await;
        if r.is_err() {
            *g = None; // restart the child next time
        }
        r
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn linux_and_mac_reuse_setup_python_but_preserves_explicit_commands() {
        let py = tempfile::NamedTempFile::new().unwrap();
        let path = Some(py.path().to_owned());
        let default = vec!["py".into(), "-m".into(), "blender_mcp".into()];
        let cmd = proxy_command(default.clone(), path.clone(), true);
        assert_eq!(cmd[0], py.path().to_string_lossy());
        assert_eq!(proxy_command(default.clone(), path.clone(), false), cmd);
        assert_eq!(proxy_command(default.clone(), None, false), default);
        let custom = vec!["/opt/my python".into(), "-m".into(), "blender_mcp".into()];
        assert_eq!(proxy_command(custom.clone(), path, true), custom);
    }

    /// A fake MCP server in shell+python that echoes tool calls.
    #[tokio::test]
    async fn serializes_and_proxies() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("fake_blender_mcp.py");
        std::fs::write(
            &script,
            r#"import sys, json, time
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m: continue
    if m["method"] == "initialize": r = {"protocolVersion": "2025-06-18", "capabilities": {}, "serverInfo": {"name": "fake"}}
    elif m["method"] == "tools/list": r = {"tools": [{"name": "get_scene_info"}]}
    else:
        time.sleep(0.05)
        r = {"content": [{"type": "text", "text": json.dumps(m["params"])}]}
    print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}), flush=True)
"#,
        )
        .unwrap();
        let proxy = std::sync::Arc::new(BlenderProxy::new(vec!["python3".into(), "-I".into(), script.to_string_lossy().into()]));
        let tools = proxy.list_tools().await.unwrap();
        assert_eq!(tools["tools"][0]["name"], "get_scene_info");
        let t0 = std::time::Instant::now();
        let a = { let p = proxy.clone(); tokio::spawn(async move { p.call("get_scene_info", json!({"n":1}), Duration::from_secs(5)).await }) };
        let b = { let p = proxy.clone(); tokio::spawn(async move { p.call("get_scene_info", json!({"n":2}), Duration::from_secs(5)).await }) };
        let (a, b) = (a.await.unwrap().unwrap(), b.await.unwrap().unwrap());
        assert!(a["content"][0]["text"].as_str().unwrap().contains("\"n\": 1"));
        assert!(b["content"][0]["text"].as_str().unwrap().contains("\"n\": 2"));
        assert!(t0.elapsed() >= Duration::from_millis(100), "calls were serialized");
    }
}
