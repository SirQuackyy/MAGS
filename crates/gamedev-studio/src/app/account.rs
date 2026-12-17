//! Account and project identities come from the verified Cognito service.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    net::TcpListener,
    time::{Duration, Instant},
};
use url::Url;
use uuid::Uuid;

pub const API: &str = "https://5nwp0td4pi.execute-api.us-east-1.amazonaws.com";
const AUTH: &str = "https://mags-accounts-v2-080533181565.auth.us-east-1.amazoncognito.com";
const CLIENT: &str = "h93n6igd9hssnnhs6et4pgnae";
const CALLBACK: &str = "http://localhost:49843/callback";

fn nonce() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}
pub struct Login {
    listener: TcpListener,
    verifier: String,
    state: String,
    pub url: String,
}
impl Login {
    pub fn begin(create: bool) -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 49843))?;
        listener.set_nonblocking(true)?;
        let verifier = nonce();
        let state = nonce();
        let challenge = B64.encode(Sha256::digest(verifier.as_bytes()));
        let mut url = Url::parse(AUTH)?.join(if create {
            "/signup"
        } else {
            "/oauth2/authorize"
        })?;
        url.query_pairs_mut().extend_pairs([
            ("response_type", "code"),
            ("client_id", CLIENT),
            ("redirect_uri", CALLBACK),
            ("scope", "openid email mags/sync"),
            ("code_challenge_method", "S256"),
            ("code_challenge", &challenge),
            ("state", &state),
        ]);
        Ok(Self {
            listener,
            verifier,
            state,
            url: url.to_string(),
        })
    }
    fn receive(self) -> Result<Value> {
        let end = Instant::now() + Duration::from_secs(300);
        while Instant::now() < end {
            let (mut stream, peer) = match self.listener.accept() {
                Ok(v) => v,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            if !peer.ip().is_loopback() {
                continue;
            }
            stream.set_read_timeout(Some(Duration::from_secs(2)))?;
            let mut bytes = vec![];
            let mut buf = [0u8; 1024];
            while bytes.len() < 8192 && !bytes.windows(4).any(|p| p == b"\r\n\r\n") {
                let Ok(n) = stream.read(&mut buf) else { break };
                if n == 0 {
                    break;
                }
                bytes.extend_from_slice(&buf[..n]);
            }
            let Some(code) = parse_callback(&String::from_utf8_lossy(&bytes), &self.state) else {
                let _ = stream.write_all(
                    b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\nInvalid callback.",
                );
                continue;
            };
            let _=stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'\r\nConnection: close\r\n\r\n<title>MAGS</title><h1>Return to MAGS</h1><p>You can close this tab. Check your account in the desktop app.</p>");
            drop(stream);
            return exchange(&[
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("redirect_uri", CALLBACK),
                ("code_verifier", &self.verifier),
            ]);
        }
        bail!("login timed out")
    }
}
fn parse_callback(raw: &str, state: &str) -> Option<String> {
    let mut lines = raw.lines();
    let mut fields = lines.next()?.split_ascii_whitespace();
    if fields.next()? != "GET" || !lines.any(|s| s.eq_ignore_ascii_case("Host: localhost:49843")) {
        return None;
    }
    let target = fields.next()?;
    let query = target.strip_prefix("/callback?")?;
    let pairs: Vec<_> = url::form_urlencoded::parse(query.as_bytes()).collect();
    let single = |key: &str| {
        let mut xs = pairs.iter().filter(|(k, _)| k == key);
        let v = xs.next()?.1.to_string();
        (xs.next().is_none() && !v.is_empty()).then_some(v)
    };
    if single("state")? != state || pairs.iter().any(|(k, _)| k == "error") {
        return None;
    }
    single("code")
}
fn agent() -> ureq::Agent {
    #[cfg(any(windows, target_os = "macos"))]
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    #[cfg(not(any(windows, target_os = "macos")))]
    let tls = {
        let _ = rustls::crypto::ring::default_provider().install_default();
        ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::Rustls)
            .root_certs(ureq::tls::RootCerts::WebPki)
            .build()
    };
    ureq::Agent::config_builder()
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(20)))
        .tls_config(tls)
        .build()
        .into()
}
fn exchange(fields: &[(&str, &str)]) -> Result<Value> {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("client_id", CLIENT)
        .extend_pairs(fields)
        .finish();
    let mut r = agent()
        .post(format!("{AUTH}/oauth2/token"))
        .header("Content-Type", "application/x-www-form-urlencoded")
        .send(body)?;
    ensure!(r.status() == 200);
    Ok(serde_json::from_str(&r.body_mut().read_to_string()?)?)
}
fn call(access: &str, path: &str, body: Option<Value>) -> Result<Value> {
    let url = format!("{API}/{path}");
    let auth = format!("Bearer {access}");
    let mut r = match body {
        Some(v) => agent()
            .post(url)
            .header("Authorization", auth)
            .header("Content-Type", "application/json")
            .send(v.to_string())?,
        None => agent().get(url).header("Authorization", auth).call()?,
    };
    ensure!(r.status() == 200);
    Ok(serde_json::from_str(&r.body_mut().read_to_string()?)?)
}
#[derive(Default)]
pub struct ModelChoice {
    pub model: String,
    pub revision: u64,
}
#[derive(Default)]
pub struct Overview {
    pub owner: String,
    pub cloud: ModelChoice,
    pub local: ModelChoice,
    pub signed_in: bool,
    pub github: Option<String>,
    pub projects: Vec<Project>,
    pub selected: Option<String>,
    pub jobs: Vec<String>,
    pub devices: Vec<String>,
}
#[derive(Clone)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub status: String,
    pub repo: String,
}
fn projects(me: &Value) -> Result<Vec<Project>> {
    me["projects"]
        .as_array()
        .context("missing projects")?
        .iter()
        .map(|row| {
            let id = row["projectId"].as_str().context("missing id")?;
            ensure!(Uuid::parse_str(id)?.to_string() == id);
            let repo = row["repository"]["fullName"].as_str().unwrap_or_default();
            let status = row["status"].as_str().context("missing state")?;
            if status == "READY" {
                let (login, name) = repo.split_once('/').context("missing repo")?;
                ensure!(
                    login.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                        && name == format!("mags-{id}")
                );
            }
            Ok(Project {
                id: id.into(),
                name: row["name"].as_str().context("missing name")?.into(),
                status: status.into(),
                repo: repo.into(),
            })
        })
        .collect()
}
pub enum Action {
    Login(Login),
    Resume,
    Logout,
    Create(String, String, String),
    Select(String, String),
    Retry(String, String),
    SaveModel(&'static str, String, u64, String),
}
static GUARD: std::sync::Mutex<()> = std::sync::Mutex::new(());
static ACCESS: std::sync::Mutex<Option<(String, String, Instant)>> = std::sync::Mutex::new(None);
#[cfg(any(windows, target_os = "macos"))]
fn authorize(flow: Option<Login>, logout: bool) -> Result<(String, String)> {
    let key = keyring::Entry::new("studio.mags.cloud.v2", "refresh")?;
    let mut cache = ACCESS.lock().map_err(|_| anyhow::anyhow!("locked"))?;
    let saved = if flow.is_none() {
        Some(key.get_password()?)
    } else {
        None
    };
    if logout {
        key.delete_credential()?;
    }
    let fingerprint = |s: &str| B64.encode(Sha256::digest(s.as_bytes()));
    if let (Some((token, digest, until)), Some(refresh)) = (cache.as_ref(), saved.as_ref()) {
        if *until > Instant::now() && *digest == fingerprint(refresh) {
            let granted = (token.clone(), digest.clone());
            if logout {
                *cache = None;
            }
            return Ok(granted);
        }
    }
    *cache = None;
    let grant = if let Some(flow) = flow {
        flow.receive()?
    } else {
        exchange(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", saved.as_deref().context("signed out")?),
        ])?
    };
    let token = grant["access_token"]
        .as_str()
        .context("invalid grant")?
        .to_owned();
    let next = grant["refresh_token"]
        .as_str()
        .or(saved.as_deref())
        .context("missing refresh")?;
    let digest = fingerprint(next);
    if !logout {
        if saved.as_deref() != Some(next) {
            key.set_password(next)?;
        }
        let secs = grant["expires_in"]
            .as_u64()
            .unwrap_or(120)
            .min(3600)
            .saturating_sub(75);
        *cache = Some((
            token.clone(),
            digest.clone(),
            Instant::now() + Duration::from_secs(secs),
        ));
    }
    Ok((token, digest))
}

#[cfg(any(windows, target_os = "macos"))]
pub fn perform(action: Action) -> Result<Overview> {
    let _guard = GUARD.lock().map_err(|_| anyhow::anyhow!("locked"))?;
    let logout = matches!(&action, Action::Logout);
    let (flow, op) = match action {
        Action::Login(flow) => (Some(flow), Action::Resume),
        other => (None, other),
    };
    let (token, _) = authorize(flow, logout)?;
    let access = token.as_str();
    if logout {
        call(access, "logout", Some(json!({})))?;
        return Ok(Overview::default());
    }
    let mut me = call(access, "me", None)?;
    let owner = me["accountId"]
        .as_str()
        .context("missing subject")?
        .to_owned();
    call(access, "devices", Some(json!({"name":"MAGS desktop"})))?;
    let link = call(access, "github", None)?;
    let github = link["login"]
        .as_str()
        .filter(|_| link["connected"] == true)
        .map(str::to_owned);
    let mut selected = None;
    let mut jobs = vec![];
    match op {
        Action::Create(name, id, expected) => {
            ensure!(github.is_some() && expected == owner);
            let result = call(
                access,
                "projects",
                Some(json!({"name":name,"requestId":id})),
            )?;
            ensure!(result["projectId"] == id);
            me = call(access, "me", None)?;
            if result["status"] == "READY" {
                selected = Some(id);
            }
        }
        Action::Select(id, expected) | Action::Retry(id, expected) => {
            ensure!(
                github.is_some() && expected == owner && projects(&me)?.iter().any(|p| p.id == id)
            );
            let result = call(
                access,
                &format!("projects/{id}/repository"),
                Some(json!({})),
            )?;
            ensure!(result["projectId"] == id && result["status"] == "READY");
            me = call(access, "me", None)?;
            selected = Some(id);
        }
        Action::SaveModel(mode, model, revision, expected) => {
            ensure!(expected == owner && matches!(mode, "api" | "local"));
            call(
                access,
                &format!("models/{mode}"),
                Some(json!({"model":model,"revision":revision})),
            )?;
            me = call(access, "me", None)?;
        }
        _ => {}
    }
    if let Some(id) = &selected {
        let records = call(access, &format!("projects/{id}/jobs"), None)?;
        jobs = records["jobs"]
            .as_array()
            .context("missing jobs")?
            .iter()
            .take(8)
            .map(|j| {
                format!(
                    "{} · {} · {}",
                    j["kind"].as_str().unwrap_or("Job"),
                    j["status"].as_str().unwrap_or("Unknown"),
                    j["jobId"]
                        .as_str()
                        .unwrap_or("")
                        .chars()
                        .take(8)
                        .collect::<String>()
                )
            })
            .collect();
    }
    let choice = |mode: &str| -> Result<ModelChoice> {
        let data = &me["models"][mode];
        Ok(ModelChoice {
            model: data["model"].as_str().context("missing model")?.to_owned(),
            revision: data["revision"]
                .as_u64()
                .context("missing model revision")?,
        })
    };
    let names = |id: &str| {
        me[id]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r["name"].as_str().map(str::to_string))
            .collect()
    };
    Ok(Overview {
        owner: me["accountId"]
            .as_str()
            .context("missing account")?
            .to_owned(),
        cloud: choice("api")?,
        local: choice("local")?,
        signed_in: true,
        github,
        projects: projects(&me)?,
        selected,
        jobs,
        devices: names("devices"),
    })
}
#[cfg(not(any(windows, target_os = "macos")))]
pub fn perform(_: Action) -> Result<Overview> {
    bail!("secure credential store unavailable")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn callback_binds_host_path_nonce_and_unique_code() {
        let ok = "GET /callback?state=abc&code=xyz HTTP/1.1\r\nHost: localhost:49843\r\n\r\n";
        assert_eq!(parse_callback(ok, "abc").as_deref(), Some("xyz"));
        for invalid in [
            "state=q",
            "state=abc&state=q",
            "state=abc&code=spoof",
            "state=abc&error=bad",
        ] {
            assert!(parse_callback(&ok.replace("state=abc", invalid), "abc").is_none());
        }
        assert!(parse_callback(&ok.replace("localhost", "example.org"), "abc").is_none());
        assert!(parse_callback(&ok.replace("callback", "other"), "abc").is_none());
    }
}

type Engine = std::sync::Arc<studio_core::engine::Studio>;
use std::path::Path;
fn binding_file(root: &Path) -> Result<std::path::PathBuf> {
    let dir = studio_core::config::studio_config_dir()
        .context("missing config")?
        .join("account-projects");
    let root = root.canonicalize()?;
    Ok(dir.join(B64.encode(Sha256::digest(root.as_os_str().as_encoded_bytes()))))
}
pub fn has_binding(root:&Path)->bool{
    binding_file(root).map(|p|match p.symlink_metadata(){
        Err(err) if err.kind()==std::io::ErrorKind::NotFound=>false,
        _=>true
    }).unwrap_or(true)
}
pub fn binding(root: &Path) -> Option<(String, String)> {
    let path = binding_file(root).ok()?;
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 100 {
        return None;
    }
    let data = std::fs::read_to_string(path).ok()?;
    let (a, p) = data.split_once('/')?;
    if Uuid::parse_str(a).ok()?.to_string() != a || Uuid::parse_str(p).ok()?.to_string() != p {
        return None;
    }
    Some((a.to_owned(), p.to_owned()))
}
pub fn bind(root: &Path, owner: &str, id: &str) -> Result<()> {
    ensure!(Uuid::parse_str(owner)?.to_string() == owner && Uuid::parse_str(id)?.to_string() == id);
    let path = binding_file(root)?;
    std::fs::create_dir_all(path.parent().context("bad config path")?)?;
    let tmp = path.with_extension(Uuid::new_v4().to_string());
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    file.write_all(format!("{owner}/{id}").as_bytes())?;
    file.sync_all()?;
    let result = std::fs::hard_link(&tmp, &path);
    let _ = std::fs::remove_file(&tmp);
    result?;
    Ok(())
}
pub fn unbind(root: &Path, owner: &str, id: &str) -> Result<()> {
    ensure!(binding(root) == Some((owner.into(), id.into())));
    std::fs::remove_file(binding_file(root)?)?;
    Ok(())
}
fn check_project(me: &Value, a: &str, p: &str) -> Result<()> {
    ensure!(me["accountId"].as_str() == Some(a));
    ensure!(
        projects(me)?
            .iter()
            .any(|row| row.id == p && row.status == "READY")
    );
    Ok(())
}
#[cfg(any(windows, target_os = "macos"))]
pub fn verify(root: &Path) -> Result<()> {
    let _guard = GUARD.lock().map_err(|_| anyhow::anyhow!("locked"))?;
    let (a, p) = binding(root).context("Select a project on the Projects page")?;
    let (token, _) = authorize(None, false)?;
    check_project(&call(&token, "me", None)?, &a, &p)?;
    let state = call(&token, &format!("projects/{p}/studio"), None)?;
    ensure!(state["projectId"] == p && (state["online"] == false || state["current"] == true));
    Ok(())
}
#[cfg(not(any(windows, target_os = "macos")))]
pub fn verify(_: &Path) -> Result<()> {
    bail!("unsupported platform")
}
#[cfg(any(windows, target_os = "macos"))]
pub fn sync(engine: Engine, rt: tokio::runtime::Handle) -> Result<()> {
    let _guard = GUARD.lock().map_err(|_| anyhow::anyhow!("locked"))?;
    let root = &engine.paths.root;
    let (a, p) = binding(root).context("no project")?;
    let (token, _) = authorize(None, false)?;
    let session = || -> Result<()> {
        ensure!(!engine.draining() && binding(root) == Some((a.clone(), p.clone())));
        Ok(())
    };
    let me = call(&token, "me", None)?;
    check_project(&me, &a, &p)?;
    if !me["devices"]
        .as_array()
        .context("no devices")?
        .iter()
        .any(|d| d["current"] == true)
    {
        call(&token, "devices", Some(json!({"name":"MAGS desktop"})))?;
    }
    let path = format!("projects/{p}/studio");
    let state = call(&token, &path, None)?;
    ensure!(state["projectId"] == p && (state["online"] == false || state["current"] == true));
    let mut body = json!({"op":"publish","revision":state["revision"]});
    let req = &state["request"];
    if state["current"] == true && state["online"] == true && req["state"] == "waiting" {
        let take = |key: &str| -> Result<String> {
            Ok(req[key].as_str().context("invalid command")?.into())
        };
        let id = take("id")?;
        let op = take("op")?;
        let idea = take("idea")?;
        let stamp = take("stamp")?;
        ensure!(
            Uuid::parse_str(&id)?.to_string() == id
                && matches!(op.as_str(), "pause-workflow" | "resume-workflow")
        );
        ensure!(req["expires"].as_i64().unwrap_or(0) > studio_core::db::now_ms() / 1000);
        session()?;
        rt.block_on(
            engine
                .clone()
                .companion_request(id.clone(), op, String::new(), idea, stamp),
        )?;
        body["receipt"] = json!(id);
        body["state"] = json!(
            engine
                .db
                .meta_get(&format!("mags-desktop-run:{id}"))?
                .unwrap_or_else(|| "failed".into())
        );
    }
    let runs = json!(engine.db.account_activity()?);
    if state["current"] == true
        && state["online"] == true
        && state["runs"] == runs
        && body.get("receipt").is_none()
        && state["saved"].as_i64().unwrap_or(0) > studio_core::db::now_ms() / 1000 - 38
    {
        return Ok(());
    }
    body["runs"] = runs;
    session()?;
    let result = call(&token, &path, Some(body))?;
    ensure!(result["current"] == true && result["projectId"] == p);
    Ok(())
}
#[cfg(not(any(windows, target_os = "macos")))]
pub fn sync(_: Engine, _: tokio::runtime::Handle) -> Result<()> {
    bail!("unsupported platform")
}
#[cfg(test)]
mod project_tests {
    use super::*;
    #[test]
    fn selected_project_uses_subject_and_id_not_name() {
        let id = Uuid::new_v4().to_string();
        let a = Uuid::new_v4().to_string();
        let mut me = json!({"accountId":a,"projects":[{"projectId":id,"status":"READY","name":"Heartjack","repository":{"fullName":format!("owner/mags-{id}")}}]});
        assert!(check_project(&me, &a, &id).is_ok());
        assert!(check_project(&me, "other", &id).is_err());
        assert!(check_project(&me, &a, "Heartjack").is_err());
        me["projects"][0]["repository"]["fullName"] = json!("other/repo");
        assert!(check_project(&me, &a, &id).is_err());
        me["projects"][0]["projectId"] = json!("../me");
        assert!(projects(&me).is_err());
    }
}
