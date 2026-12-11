//! In-app WebGL preview: a tiny **loopback-only**, read-only static file server for one
//! WebGL build folder.
//!
//! Security properties (this is the only listening socket the studio ever opens):
//! * binds `127.0.0.1` on a random free port (never `0.0.0.0` / a LAN address), so nothing
//!   off this machine can connect;
//! * rejects requests whose `Host` header is not `127.0.0.1:<port>` / `localhost:<port>`
//!   (DNS-rebinding protection — a web page cannot read the build through its own domain);
//! * serves `GET`/`HEAD` only, read-only, from the chosen build folder: `..` segments,
//!   backslashes, NUL bytes and anything resolving (via symlinks) outside the folder are refused;
//! * stops when the preview is closed ([`PreviewServer::stop`] / drop) — the app keeps it in
//!   its UI state, so it also ends when the app exits.
//!
//! Unity WebGL builds made by the studio use `Disabled` compression (development builds) or
//! `Gzip` with decompression fallback (release builds), which any static server can host;
//! pre-compressed `*.gz` / `*.br` files are also served with the matching `Content-Encoding`.

use anyhow::{bail, Context, Result};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_CONNECTIONS: usize = 32;

pub struct PreviewServer {
    addr: SocketAddr,
    root: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl PreviewServer {
    /// Serve `root` (a WebGL build folder containing `index.html`) on `127.0.0.1:<random port>`.
    pub fn start(root: &Path) -> Result<Self> {
        let root = std::fs::canonicalize(root).with_context(|| format!("WebGL build folder {} not found — build for WebGL first", root.display()))?;
        if !root.join("index.html").is_file() {
            bail!("{} has no index.html — is it a WebGL build folder?", root.display());
        }
        // Loopback only, port chosen by the OS.
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).context("binding the WebGL preview server to 127.0.0.1")?;
        let addr = listener.local_addr()?;
        debug_assert!(addr.ip().is_loopback());
        let stop = Arc::new(AtomicBool::new(false));
        let (stop2, root2) = (stop.clone(), root.clone());
        let thread = std::thread::Builder::new().name("webgl-preview".into()).spawn(move || accept_loop(listener, root2, addr.port(), stop2))?;
        tracing::info!(%addr, root = %root.display(), "WebGL preview server started (loopback only)");
        Ok(Self { addr, root, stop, thread: Some(thread) })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/", self.addr.port())
    }

    pub fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    /// Stop accepting connections and join the server thread.
    pub fn stop(&mut self) {
        if self.stop.swap(true, Ordering::SeqCst) {
            return;
        }
        // wake the blocking accept()
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(500));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        tracing::info!(addr = %self.addr, "WebGL preview server stopped");
    }
}

impl Drop for PreviewServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn accept_loop(listener: TcpListener, root: PathBuf, port: u16, stop: Arc<AtomicBool>) {
    let active = Arc::new(AtomicUsize::new(0));
    for conn in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let Ok(mut stream) = conn else { continue };
        // defense in depth: only loopback peers (the bind already guarantees this)
        if !stream.peer_addr().map(|a| a.ip().is_loopback()).unwrap_or(false) {
            continue;
        }
        if active.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
            let _ = respond_status(&mut stream, 503, "Service Unavailable", false);
            continue;
        }
        active.fetch_add(1, Ordering::SeqCst);
        let (root, active2) = (root.clone(), active.clone());
        let spawned = std::thread::Builder::new().name("webgl-preview-conn".into()).spawn(move || {
            let closer = stream.try_clone().ok();
            let _ = handle(stream, &root, port);
            if let Some(c) = closer {
                lingering_close(c);
            }
            active2.fetch_sub(1, Ordering::SeqCst);
        });
        if spawned.is_err() {
            active.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

/// MIME type and `Content-Encoding` for a served file name.
pub fn content_type(path: &Path) -> (&'static str, Option<&'static str>) {
    let name = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let (inner, enc) = if let Some(s) = name.strip_suffix(".gz") {
        (s.to_owned(), Some("gzip"))
    } else if let Some(s) = name.strip_suffix(".br") {
        (s.to_owned(), Some("br"))
    } else {
        (name, None)
    };
    let ext = inner.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    let mime = match ext {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript",
        "wasm" => "application/wasm",
        "json" => "application/json",
        "webmanifest" => "application/manifest+json",
        "css" => "text/css; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "webp" => "image/webp",
        "txt" => "text/plain; charset=utf-8",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "wav" => "audio/wav",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        // .data, .unityweb (decompression fallback), .mem, .bundle, anything else
        _ => "application/octet-stream",
    };
    (mime, enc)
}

/// Map a request target (`/Build/x.wasm?v=1`) to a file below `root`, or `None` if it is
/// malformed or escapes the folder. `root` must be canonical.
pub fn resolve(root: &Path, target: &str) -> Option<PathBuf> {
    let path = target.split(['?', '#']).next().unwrap_or("");
    if !path.starts_with('/') {
        return None;
    }
    let decoded = percent_decode(path)?;
    if decoded.contains('\\') || decoded.contains('\0') || decoded.contains(':') {
        return None;
    }
    let mut p = root.to_path_buf();
    for seg in decoded.split('/') {
        match seg {
            "" | "." => {}
            ".." => return None,
            s => p.push(s),
        }
    }
    if p.is_dir() {
        p.push("index.html");
    }
    let canon = std::fs::canonicalize(&p).ok()?;
    (canon.starts_with(root) && canon.is_file()).then_some(canon)
}

fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn respond_status(s: &mut TcpStream, code: u16, reason: &str, head: bool) -> std::io::Result<()> {
    let body = format!("{code} {reason}\n");
    write!(
        s,
        "HTTP/1.1 {code} {reason}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\r\n",
        body.len()
    )?;
    if !head {
        s.write_all(body.as_bytes())?;
    }
    s.flush()
}

/// Graceful close: send FIN, then drain what the client still sends (bounded) before the socket
/// is dropped. Closing with unread bytes makes Windows reset the connection (RST), and the
/// client can lose the response it has not read yet.
fn lingering_close(mut s: TcpStream) {
    let _ = s.shutdown(std::net::Shutdown::Write);
    let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
    let mut buf = [0u8; 4096];
    let mut drained = 0usize;
    while drained < 64 * 1024 {
        match s.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => drained += n,
        }
    }
}

fn handle(stream: TcpStream, root: &Path, port: u16) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    stream.set_write_timeout(Some(Duration::from_secs(60)))?;
    let mut out = stream.try_clone()?;
    let mut reader = BufReader::new(stream.take(MAX_HEADER_BYTES as u64));
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let mut host = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return respond_status(&mut out, 400, "Bad Request", false);
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("host") {
                host = Some(v.trim().to_ascii_lowercase());
            }
        }
    }
    let mut parts = request_line.split_whitespace();
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let head = method == "HEAD";
    if method != "GET" && !head {
        return respond_status(&mut out, 405, "Method Not Allowed", false);
    }
    let allowed = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    if !host.as_ref().is_some_and(|h| allowed.contains(h)) {
        return respond_status(&mut out, 403, "Forbidden", head);
    }
    let Some(file) = resolve(root, target) else {
        return respond_status(&mut out, 404, "Not Found", head);
    };
    let Ok(mut f) = std::fs::File::open(&file) else {
        return respond_status(&mut out, 404, "Not Found", head);
    };
    let len = f.metadata()?.len();
    let (mime, enc) = content_type(&file);
    let mut hdr = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {len}\r\nConnection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nCross-Origin-Opener-Policy: same-origin\r\nCross-Origin-Embedder-Policy: require-corp\r\nCross-Origin-Resource-Policy: same-origin\r\n"
    );
    if let Some(e) = enc {
        hdr.push_str(&format!("Content-Encoding: {e}\r\n"));
    }
    hdr.push_str("\r\n");
    out.write_all(hdr.as_bytes())?;
    if !head {
        std::io::copy(&mut f, &mut out)?;
    }
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site() -> (tempfile::TempDir, PathBuf) {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("WebGL");
        std::fs::create_dir_all(root.join("Build")).unwrap();
        std::fs::write(root.join("index.html"), "<html>game</html>").unwrap();
        std::fs::write(root.join("Build/game.wasm"), b"\0asm").unwrap();
        std::fs::write(root.join("Build/game.framework.js.gz"), b"gz").unwrap();
        std::fs::write(root.join("Build/game.data.br"), b"br").unwrap();
        std::fs::write(root.join("Build/game.data.unityweb"), b"uw").unwrap();
        std::fs::write(t.path().join("secret.txt"), "top secret").unwrap();
        (t, root)
    }

    fn get(addr: SocketAddr, raw: &str) -> String {
        let mut s = TcpStream::connect(addr).unwrap();
        s.write_all(raw.as_bytes()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn mime_types_and_encodings() {
        assert_eq!(content_type(Path::new("a/index.html")), ("text/html; charset=utf-8", None));
        assert_eq!(content_type(Path::new("x.wasm")), ("application/wasm", None));
        assert_eq!(content_type(Path::new("x.wasm.gz")), ("application/wasm", Some("gzip")));
        assert_eq!(content_type(Path::new("x.framework.js.br")), ("application/javascript", Some("br")));
        assert_eq!(content_type(Path::new("x.data")), ("application/octet-stream", None));
        assert_eq!(content_type(Path::new("x.data.unityweb")), ("application/octet-stream", None));
        assert_eq!(content_type(Path::new("x.JSON")), ("application/json", None));
    }

    #[test]
    fn resolve_blocks_traversal() {
        let (_t, root) = site();
        let root = std::fs::canonicalize(root).unwrap();
        assert_eq!(resolve(&root, "/"), Some(root.join("index.html")));
        assert_eq!(resolve(&root, "/Build/game.wasm?x=1#y"), Some(root.join("Build").join("game.wasm")));
        assert_eq!(resolve(&root, "/Build/%67ame.wasm"), Some(root.join("Build").join("game.wasm")));
        for bad in ["/../secret.txt", "/%2e%2e/secret.txt", "/Build/../../secret.txt", "/..%2fsecret.txt", "/..\\secret.txt", "/%5c..%5csecret.txt", "secret.txt", "/C:/x", "/%00", "/%zz", "/missing.js"] {
            assert_eq!(resolve(&root, bad), None, "{bad}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.parent().unwrap().join("secret.txt"), root.join("link.txt")).unwrap();
            assert_eq!(resolve(&root, "/link.txt"), None, "symlinks out of the folder are refused");
        }
    }

    #[test]
    fn serves_loopback_only_and_stops() {
        let (_t, root) = site();
        let mut srv = PreviewServer::start(&root).unwrap();
        let addr = srv.addr();
        assert_eq!(addr.ip(), std::net::IpAddr::V4(Ipv4Addr::LOCALHOST), "binds 127.0.0.1 only");
        assert_eq!(srv.url(), format!("http://127.0.0.1:{}/", addr.port()));
        let host = format!("Host: 127.0.0.1:{}\r\n", addr.port());

        let r = get(addr, &format!("GET / HTTP/1.1\r\n{host}\r\n"));
        assert!(r.starts_with("HTTP/1.1 200"), "{r}");
        assert!(r.contains("Content-Type: text/html") && r.ends_with("<html>game</html>"), "{r}");

        let r = get(addr, &format!("GET /Build/game.framework.js.gz HTTP/1.1\r\n{host}\r\n"));
        assert!(r.contains("Content-Type: application/javascript") && r.contains("Content-Encoding: gzip"), "{r}");
        let r = get(addr, &format!("GET /Build/game.wasm HTTP/1.1\r\n{host}\r\n"));
        assert!(r.contains("Content-Type: application/wasm"), "{r}");

        let r = get(addr, &format!("GET /../secret.txt HTTP/1.1\r\n{host}\r\n"));
        assert!(r.starts_with("HTTP/1.1 404") && !r.contains("top secret"), "{r}");
        let r = get(addr, &format!("GET /%2e%2e/secret.txt HTTP/1.1\r\n{host}\r\n"));
        assert!(r.starts_with("HTTP/1.1 404") && !r.contains("top secret"), "{r}");

        let r = get(addr, &format!("POST / HTTP/1.1\r\n{host}Content-Length: 0\r\n\r\n"));
        assert!(r.starts_with("HTTP/1.1 405"), "{r}");
        let r = get(addr, "GET / HTTP/1.1\r\nHost: evil.example:80\r\n\r\n");
        assert!(r.starts_with("HTTP/1.1 403"), "DNS-rebinding hosts are refused: {r}");
        let r = get(addr, &format!("HEAD / HTTP/1.1\r\nHost: localhost:{}\r\n\r\n", addr.port()));
        assert!(r.starts_with("HTTP/1.1 200") && !r.contains("<html>"), "{r}");

        srv.stop();
        srv.stop(); // idempotent
        assert!(!srv.is_running(), "server thread joined → listener dropped");
        // nothing of ours answers any more (the OS may hand the freed port to another test's listener)
        if let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_millis(300)) {
            let _ = s.set_read_timeout(Some(Duration::from_millis(300)));
            let _ = s.write_all(format!("GET / HTTP/1.1\r\n{host}\r\n").as_bytes());
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
            assert!(!out.contains("<html>game</html>"), "stopped server still serving: {out}");
        }
    }

    #[test]
    fn refuses_folders_without_index() {
        let t = tempfile::tempdir().unwrap();
        assert!(PreviewServer::start(t.path()).is_err());
        assert!(PreviewServer::start(&t.path().join("nope")).is_err());
    }
}
