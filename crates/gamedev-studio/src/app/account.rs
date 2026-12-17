//! The AWS account is independent of open repositories and legacy service profiles.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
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
    pub projects: Vec<String>,
    pub devices: Vec<String>,
}
pub enum Action {
    Login(Login),
    Resume,
    Logout,
    Create(String),
    SaveModel(&'static str, String, u64, String),
}
#[cfg(any(windows, target_os = "macos"))]
pub fn perform(action: Action) -> Result<Overview> {
    // Separate Keychain service. Studio providers and subprocesses never receive this token.
    let key = keyring::Entry::new("studio.mags.cloud.v2", "refresh")?;
    let login = matches!(&action, Action::Login(_));
    let logout = matches!(&action, Action::Logout);
    let name = if let Action::Create(ref n) = action {
        Some(n.clone())
    } else {
        None
    };
    let change = match &action {
        Action::SaveModel(mode, model, revision, owner) => {
            Some((*mode, model.clone(), *revision, owner.clone()))
        }
        _ => None,
    };
    let grant = if let Action::Login(flow) = action {
        flow.receive()?
    } else {
        let saved = key.get_password()?;
        if logout {
            key.delete_credential()?
        }
        exchange(&[("grant_type", "refresh_token"), ("refresh_token", &saved)])?
    };
    let access = grant["access_token"]
        .as_str()
        .context("invalid authorization")?;
    if logout {
        call(access, "logout", Some(json!({})))?;
        return Ok(Overview::default());
    }
    if let Some(t) = grant["refresh_token"].as_str() {
        key.set_password(t)?
    } else {
        ensure!(!login)
    }
    call(access, "devices", Some(json!({"name":"MAGS desktop"})))?;
    let link = call(access, "github", None)?;
    let github = link["login"]
        .as_str()
        .filter(|_| link["connected"] == true)
        .map(str::to_owned);
    if let Some(name) = name {
        ensure!(github.is_some());
        call(
            access,
            "projects",
            Some(json!({"name":name,"requestId":Uuid::new_v4().to_string()})),
        )?;
    }
    let mut me = call(access, "me", None)?;
    if let Some((mode, model, revision, owner)) = change {
        ensure!(
            matches!(mode, "api" | "local") && me["accountId"].as_str() == Some(owner.as_str())
        );
        call(
            access,
            &format!("models/{mode}"),
            Some(json!({"model":model,"revision":revision})),
        )?;
        me = call(access, "me", None)?;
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
        projects: names("projects"),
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
