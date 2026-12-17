//! Account and project identities come from the verified Cognito service.
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine as _};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    time::{Duration, Instant},
};

use uuid::Uuid;

pub const API: &str = "https://5nwp0td4pi.execute-api.us-east-1.amazonaws.com";
const AUTH: &str = "https://mags-accounts-v2-080533181565.auth.us-east-1.amazoncognito.com";
const CLIENT: &str = "h93n6igd9hssnnhs6et4pgnae";
const IDP: &str = "https://cognito-idp.us-east-1.amazonaws.com/";
#[derive(Clone, Default)]
pub enum Step {
    #[default]
    SignIn,
    SignUp,
    Verify(String),
    Forgot,
    Reset(String),
    Challenge {
        session: String,
        user: String,
        secret: Option<String>,
    },
}
pub enum Next {
    Form(Step, &'static str),
    SignedIn(Login),
}
pub struct Login(Value);
fn field(data: &Value, key: &str) -> Result<String> {
    Ok(data[key]
        .as_str()
        .filter(|v| !v.is_empty())
        .context("missing field")?
        .to_owned())
}
fn cognito(action: &str, body: Value) -> Result<Value> {
    let mut r = agent()
        .post(IDP)
        .header("Content-Type", "application/x-amz-json-1.1")
        .header(
            "X-Amz-Target",
            format!("AWSCognitoIdentityProviderService.{action}").as_str(),
        )
        .config()
        .http_status_as_error(false)
        .build()
        .send(body.to_string())?;
    let status = r.status();
    let value: Value = serde_json::from_str(&r.body_mut().read_to_string()?)?;
    if status != 200 {
        let kind = value["__type"]
            .as_str()
            .unwrap_or("")
            .split('#')
            .next_back()
            .unwrap_or("");
        match kind {
            "UserNotConfirmedException" => bail!("unverified"),
            "InvalidPasswordException" => bail!("policy"),
            "CodeMismatchException" | "ExpiredCodeException" => bail!("invalid-code"),
            "TooManyRequestsException" | "LimitExceededException" => bail!("throttled"),
            _ => bail!("authorization failed"),
        }
    }
    Ok(value)
}
fn normalize(v: &Value) -> Result<Value> {
    let r = &v["AuthenticationResult"];
    let expires = r["ExpiresIn"]
        .as_u64()
        .filter(|n| (1..=3600).contains(n))
        .context("invalid lifetime")?;
    Ok(
        json!({"access_token":field(r,"AccessToken")?,"refresh_token":format!("native:{}",field(r,"RefreshToken")?),"expires_in":expires}),
    )
}
fn next(r: Value, email: &str) -> Result<Next> {
    if r.get("AuthenticationResult").is_some() {
        return Ok(Next::SignedIn(Login(normalize(&r)?)));
    }
    let session = field(&r, "Session")?;
    let user = r["ChallengeParameters"]["USERNAME"]
        .as_str()
        .or_else(|| r["ChallengeParameters"]["USER_ID_FOR_SRP"].as_str())
        .unwrap_or(email)
        .to_owned();
    match r["ChallengeName"].as_str() {
        Some("MFA_SETUP") => {
            let setup = cognito("AssociateSoftwareToken", json!({"Session":session}))?;
            Ok(Next::Form(
                Step::Challenge {
                    session: field(&setup, "Session")?,
                    user,
                    secret: Some(field(&setup, "SecretCode")?),
                },
                "Add the setup key to your authenticator, then enter the six-digit code.",
            ))
        }
        Some("SOFTWARE_TOKEN_MFA") => Ok(Next::Form(
            Step::Challenge {
                session,
                user,
                secret: None,
            },
            "Enter the six-digit code from your authenticator.",
        )),
        _ => bail!("unsupported challenge"),
    }
}
pub fn native(
    stage: Step,
    email: String,
    password: String,
    code: String,
    resend: bool,
) -> Result<Next> {
    use Step::*;
    let email = email.trim();
    match stage {
        SignUp => {
            cognito(
                "SignUp",
                json!({"ClientId":CLIENT,"Username":email,"Password":password,"UserAttributes":[{"Name":"email","Value":email}]}),
            )?;
            Ok(Next::Form(
                Verify(email.to_owned()),
                "Check your email for a verification code.",
            ))
        }
        Verify(user) => {
            if resend {
                cognito(
                    "ResendConfirmationCode",
                    json!({"ClientId":CLIENT,"Username":user}),
                )?;
                return Ok(Next::Form(Verify(user), "Check your email for a new code."));
            }
            cognito(
                "ConfirmSignUp",
                json!({"ClientId":CLIENT,"Username":user,"ConfirmationCode":code.trim()}),
            )?;
            Ok(Next::Form(
                SignIn,
                "Email verified. Sign in to set up your authenticator.",
            ))
        }
        Forgot => {
            cognito(
                "ForgotPassword",
                json!({"ClientId":CLIENT,"Username":email}),
            )?;
            Ok(Next::Form(
                Reset(email.to_owned()),
                "Enter the email code and a new password.",
            ))
        }
        Reset(user) => {
            cognito(
                "ConfirmForgotPassword",
                json!({"ClientId":CLIENT,"Username":user,"ConfirmationCode":code.trim(),"Password":password}),
            )?;
            Ok(Next::Form(SignIn, "Password updated. Sign in again."))
        }
        SignIn => {
            let r = cognito(
                "InitiateAuth",
                json!({"ClientId":CLIENT,"AuthFlow":"USER_PASSWORD_AUTH","AuthParameters":{"USERNAME":email,"PASSWORD":password}}),
            );
            match r {
                Err(e) if e.to_string() == "unverified" => Ok(Next::Form(
                    Verify(email.into()),
                    "Verify your email to continue.",
                )),
                _ => next(r?, email),
            }
        }
        Challenge {
            mut session,
            user,
            secret,
        } => {
            let mut answers = json!({"USERNAME":user});
            let name = if secret.is_some() {
                let v = cognito(
                    "VerifySoftwareToken",
                    json!({"Session":session,"UserCode":code.trim()}),
                )?;
                ensure!(v["Status"] == "SUCCESS", "invalid-code");
                session = field(&v, "Session")?;
                "MFA_SETUP"
            } else {
                answers["SOFTWARE_TOKEN_MFA_CODE"] = json!(code.trim());
                "SOFTWARE_TOKEN_MFA"
            };
            let r = cognito(
                "RespondToAuthChallenge",
                json!({"ClientId":CLIENT,"ChallengeName":name,"ChallengeResponses":answers,"Session":session}),
            )?;
            next(r, email)
        }
    }
}
#[cfg(test)]
mod native_tests {
    use super::*;
    #[test]
    fn incomplete_mfa_never_signs_in() {
        assert!(next(json!({"ChallengeName":"MFA_SETUP"}), "test").is_err());
        assert!(next(json!({"ChallengeName":"UNKNOWN","Session":"test"}), "test").is_err());
        let step = next(
            json!({"ChallengeName":"SOFTWARE_TOKEN_MFA","Session":"test"}),
            "test",
        )
        .unwrap();
        assert!(matches!(
            step,
            Next::Form(Step::Challenge { secret: None, .. }, _)
        ));
        assert!(normalize(
            &json!({"AuthenticationResult":{"AccessToken":"invalid","ExpiresIn":7200}})
        )
        .is_err());
    }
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
#[cfg(any(target_os = "linux", test))]
#[path = "credential_linux.rs"]
mod credential_linux;
#[cfg(target_os = "linux")]
use credential_linux as keyring;

static ACCOUNT_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub(super) fn epoch() -> u64 { ACCOUNT_EPOCH.load(std::sync::atomic::Ordering::Acquire) }
static GUARD: std::sync::Mutex<()> = std::sync::Mutex::new(());
static ACCESS: std::sync::Mutex<Option<(String, String, Instant)>> = std::sync::Mutex::new(None);
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn authorize(flow: Option<Login>, logout: bool) -> Result<(String, String)> {
    // The UI and independent project workers share one rotating account
    // session. Hold an OS lock across the complete read, refresh and replace.
    let dir=studio_core::config::studio_config_dir().context("configuration unavailable")?;
    std::fs::create_dir_all(&dir)?;
    let guard=std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.join("account-refresh.lock"))?;
    let started=Instant::now();
    loop {
        match guard.try_lock() {
            Ok(())=>break,
            Err(std::fs::TryLockError::WouldBlock) if started.elapsed()<Duration::from_secs(22) => {
                std::thread::sleep(Duration::from_millis(40));
            }
            Err(std::fs::TryLockError::WouldBlock) => bail!("Another project is refreshing the account. Retrying shortly."),
            Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
        }
    }
    // Invalidate outstanding commands while holding the cross-process credential
    // lock. A caller after this point cannot obtain an old cached grant.
    if flow.is_some() || logout {
        ACCOUNT_EPOCH.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }
    #[cfg(target_os = "macos")]
    let store = crate::device_session::Store::new(&dir)?;
    #[cfg(any(windows, target_os = "linux"))]
    let key = keyring::Entry::new("studio.mags.cloud.v2", "refresh")?;
    #[cfg(any(windows, target_os = "linux"))]
    let shared = keyring::Entry::new("studio.mags.cloud.v2", "access-lease")?;
    let mut cache = ACCESS.lock().map_err(|_| anyhow::anyhow!("locked"))?;
    #[cfg(target_os = "macos")]
    let (saved, lease) = if flow.is_some() {
        (None, None)
    } else if let Some(bytes) = store.read()? {
        let (refresh, lease): (String, Option<String>) = serde_json::from_slice(&bytes)?;
        (Some(refresh), lease)
    } else {
        // Only import an already authorized legacy grant. No prompts, ACL
        // changes, browser sessions, fallback accounts or plaintext storage.
        let _silent = crate::keychain::SilentAccess::begin()?;
        let refresh = keyring::Entry::new("studio.mags.cloud.v2", "refresh")?
            .get_password().map_err(|_|anyhow::anyhow!("Sign in once to save a device-bound session on this Mac"))?;
        let lease = keyring::Entry::new("studio.mags.cloud.v2", "access-lease")?.get_password().ok();
        if !logout {
            store.save(&serde_json::to_vec(&(&refresh,&lease))?)?;
        }
        (Some(refresh), lease)
    };
    #[cfg(any(windows, target_os = "linux"))]
    let (saved, lease) = if flow.is_none() {
        (Some(key.get_password()?), shared.get_password().ok())
    } else { (None, None) };
    if logout {
        #[cfg(target_os = "macos")]
        store.sign_out()?;
        #[cfg(any(windows, target_os = "linux"))]
        { key.delete_credential()?; let _=shared.delete_credential(); }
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
    let clock=||std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    if !logout {
        if let Some(refresh)=saved.as_deref(){
            if let Some((value,hash,until))=lease.and_then(|v|serde_json::from_str::<(String,String,u64)>(&v).ok()){
                let ttl=until.saturating_sub(clock());
                if hash==fingerprint(refresh) && (1..=3600).contains(&ttl){
                    *cache=Some((value.clone(),hash.clone(),Instant::now()+Duration::from_secs(ttl)));
                    return Ok((value,hash))
                }
            }
        }
    }
    let grant = if let Some(flow) = flow {
        flow.0
    } else if let Some(refresh) = saved.as_deref().and_then(|s| s.strip_prefix("native:")) {
        normalize(&cognito(
            "GetTokensFromRefreshToken",
            json!({"ClientId":CLIENT,"RefreshToken":refresh}),
        )?)?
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
        #[cfg(any(windows, target_os = "linux"))]
        if saved.as_deref() != Some(next) {
            key.set_password(next)?;
        }
        let secs = grant["expires_in"]
            .as_u64()
            .unwrap_or(120)
            .min(3600)
            .saturating_sub(75);
        let lease=serde_json::to_string(&(&token,&digest,clock()+secs))?;
        #[cfg(any(windows, target_os = "linux"))]
        let _=shared.set_password(&lease);
        #[cfg(target_os = "macos")]
        store.save(&serde_json::to_vec(&(next, Some(lease)))?)?;
        *cache = Some((
            token.clone(),
            digest.clone(),
            Instant::now() + Duration::from_secs(secs),
        ));
    }
    Ok((token, digest))
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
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
    call(access, "devices", Some(json!({"name":desktop_label()})))?;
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
                    match (j["status"].as_str(),j["editorState"].as_str(),j["providerFailure"].as_str()) {
                        (_,_,Some("unity-compile")) => "Unity compilation failed",
                        (_,_,Some("unity-tests")) => "Unity tests failed",
                        (_,_,Some("unity-evidence")) => "Test evidence incomplete",
                        (_,_,Some("unity-interrupted")) => "Unity stopped reporting progress",
                        (_,_,Some("unity-execution")) => "Unity verification unavailable",
                        (Some("RUNNING"),Some("queued"),_) => "Waiting for Unity",
                        (Some("RUNNING"),Some("running"),_) => "Unity checks in progress",
                        (Some("RUNNING"),Some("interrupted"),_) => "Unity worker interrupted",
                        (status,_,_) => status.unwrap_or("Unknown"),
                    },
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
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn perform(_: Action) -> Result<Overview> {
    bail!("secure credential store unavailable")
}

type Engine = std::sync::Arc<studio_core::engine::Studio>;
use std::path::Path;
fn binding_file(root: &Path) -> Result<std::path::PathBuf> {
    studio_core::config::account_binding_path(root).context("missing project or config")
}
pub fn has_binding(root: &Path) -> bool {
    binding_file(root)
        .map(|p| match p.symlink_metadata() {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
            _ => true,
        })
        .unwrap_or(true)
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
    ensure!(projects(me)?
        .iter()
        .any(|row| row.id == p && row.status == "READY"));
    Ok(())
}
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub fn verify(root: &Path) -> Result<()> {
    let session_epoch = epoch();
    let (a, p) = binding(root).context("Select a project on the Projects page")?;
    let (token, _) = authorize(None, false)?;
    check_project(&call(&token, "me", None)?, &a, &p)?;
    let state = call(&token, &format!("projects/{p}/studio"), None)?;
    ensure!(state["projectId"] == p && epoch()==session_epoch && binding(root)==Some((a,p)));
    Ok(())
}
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn verify(_: &Path) -> Result<()> {
    bail!("unsupported platform")
}
// Only the signed companion adapter receives an access token, over a private
// pipe. Do not pass refresh tokens, environment secrets or user-selected URLs.
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub(super) fn companion_grant(root: &Path, expected: &(String,String)) -> Result<Value> {
    let session_epoch = epoch();
    ensure!(binding(root).as_ref()==Some(expected) && !studio_core::config::account_migration_held(root));
    let (token, _)=authorize(None,false)?;
    let me=call(&token, "me",None)?;
    check_project(&me,&expected.0,&expected.1)?;
    let row=me["projects"].as_array().context("projects")?.iter()
        .find(|r| r["projectId"]==expected.1).context("unknown project")?;
    let name=row["workspace"].as_str().context("missing workspace")?;
    ensure!(super::valid_workspace(name));
    ensure!(me["devices"].as_array().context("devices")?.iter().any(|d|d["current"]==true));
    ensure!(binding(root).as_ref()==Some(expected) && !studio_core::config::account_migration_held(root));
    ensure!(session_epoch == epoch());
    Ok(json!({"owner":expected.0,"project":expected.1,"workspace":name,"access":token}))
}
fn activity_page_digest(rows: &[Value]) -> Result<String> {
    use std::collections::BTreeMap;
    // Python uses sorted field names and raw UTF-8. Do not rely on the
    // preserve_order feature of whichever serde_json the binary links.
    let canonical = rows.iter().map(|v| -> Result<BTreeMap<_,_>> {
        Ok(v.as_object().context("invalid activity row")?.iter().collect())
    }).collect::<Result<Vec<_>>>()?;
    Ok(Sha256::digest(serde_json::to_vec(&canonical)?).iter().map(|v|format!("{v:02x}")).collect())
}

fn active_rows<F>(state:&Value, mut get:F) -> Result<Vec<(u64,Value)>>
where F:FnMut(u64)->Result<Value> {
    let first=state["runs"].as_array().context("missing workflows")?;
    ensure!(state["complete"]!=false && (state["protocol"]==2 || first.len()<200),
        "A desktop needs to sync the complete activity list");
    let expected=state["active"].as_u64();
    let pages=state["pagesCount"].as_u64().unwrap_or_default();
    ensure!(pages<=1024);
    let mut result=vec![];
    for page in 0..=pages {
        let data=if page==0 {state.clone()} else {get(page)?};
        ensure!(data["projectId"]==state["projectId"] && data["target"]==state["target"]
            && data["snapshot"]==state["snapshot"] && (page==0 || data["page"]==page));
        for row in data["runs"].as_array().context("missing workflow page")? {
            if row["paused"]==false && row["running"].as_u64().context("running count")?>0 {
                result.push((page,row.clone()));
            }
        }
        if expected==Some(result.len() as u64) {break;}
    }
    ensure!(expected.is_none() || expected==Some(result.len() as u64),"Desktop activity changed");
    Ok(result)
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub fn sync(engine: Engine, rt: tokio::runtime::Handle) -> Result<()> {
    let session_epoch = epoch();
    let root = &engine.paths.root;
    let (a, p) = binding(root).context("no project")?;
    let (token, _) = authorize(None, false)?;
    let session = || -> Result<()> {
        ensure!(epoch()==session_epoch && !engine.draining() && binding(root) == Some((a.clone(), p.clone())));
        Ok(())
    };
    let mut me = call(&token, "me", None)?;
    check_project(&me, &a, &p)?;
    if !me["devices"]
        .as_array()
        .context("no devices")?
        .iter()
        .any(|d| d["current"] == true)
    {
        session()?;
        call(&token, "devices", Some(json!({"name":desktop_label()})))?;
        me = call(&token,"me",None)?;
        check_project(&me,&a,&p)?;
    }
    let path = format!("projects/{p}/studio");
    let target=me["devices"].as_array().and_then(|ds|ds.iter().find(|d|d["current"]==true))
        .and_then(|d|d["id"].as_str()).context("unregistered desktop")?;
    let state = call(&token, &path, Some(json!({"op":"inspect","target":target})))?;
    ensure!(state["projectId"] == p);
    // The old compact summary has a single writer. The complete Companion
    // protocol uses independent feed IDs, receipts and leases on each Mac.
    // Never publish over that writer or consume its outstanding request.
    if state["online"] == true && state["current"] != true {
        session()?;
        return Ok(());
    }
    let configured=engine.project_auto_enabled();
    let automatic=||engine.db.meta_get("account-auto-hold").map(|v|configured && v.as_deref()!=Some("yes"));
    let mut body = json!({"op":"publish","target":target,"revision":state["revision"],"auto":automatic()?,"autoCapable":configured});
    let held = studio_core::config::account_migration_held(root);
    let modern = state["protocol"] == 2;
    let mut receipts = vec![];
    if !held && state["current"] == true && state["online"] == true {
        let mut grant_deadline=None;
        let requests = if modern {
            let ids: Vec<_> = state["commands"].as_array().context("commands")?.iter()
                .map(|r|r["id"].clone()).take(16).collect();
            if ids.is_empty() { vec![] } else {
                session()?;
                let asked=Instant::now();
                let auth=call(&token,&path,Some(json!({"op":"authorize","target":target,
                    "revision":state["revision"],"ids":ids})))?;
                ensure!(auth["projectId"]==p && auth["target"]==target && auth["revision"]==state["revision"]);
                let commands=auth["commands"].as_array().context("invalid commands")?;
                if !commands.is_empty() {
                    let clock=auth["serverTime"].as_u64().context("server time")?;
                    let until=auth["authorizedUntil"].as_u64().context("authorization expiry")?;
                    ensure!(until>clock && until-clock<=20);
                    // Include request transit time. A slow response cannot extend authority.
                    grant_deadline=Some(asked + Duration::from_secs(until-clock));
                }
                commands.clone()
            }
        } else if state["request"]["state"]=="waiting" {
            vec![state["request"].clone()]
        } else { vec![] };
        for req in requests {
            let id=field(&req,"id")?;
            let op=field(&req,"op")?;
            let idea=field(&req,"idea")?;
            let stamp=field(&req,"stamp")?;
            ensure!(Uuid::parse_str(&id)?.to_string()==id && req["state"]=="waiting"
                && matches!(op.as_str(),"pause-workflow"|"resume-workflow"|"pause-auto"|"resume-auto"));
            if let Some(limit)=grant_deadline {
                if Instant::now()>=limit {break;}
            } else if req["expires"].as_i64().unwrap_or(0)<=studio_core::db::now_ms()/1000 { continue; }
            session()?;
            ensure!(!studio_core::config::account_migration_held(root));
            let local = if req["scoped"]==true {
                ensure!(req["writer"]==target);
                let hash=Sha256::digest(format!("studio-v2/{a}/{p}/{target}/{id}").as_bytes());
                Uuid::from_slice(&hash[..16])?.to_string()
            } else {id.clone()};
            let ticket=format!("mags-desktop-run:{local}");
            let result=if matches!(op.as_str(),"pause-auto"|"resume-auto") {
                ensure!(idea=="automation");
                if !configured {"stale".into()} else {engine.db.account_auto_request(&ticket,op=="pause-auto")?}
            } else {
                let apply=rt.block_on(engine.clone().companion_request(local,op,String::new(),idea,stamp));
                // A recorded failure must be acknowledged as well. Database
                // failures before a receipt exists remain retryable.
                if let Some(status)=engine.db.meta_get(&ticket)? {status} else {
                    apply?;
                    "failed".to_owned()
                }
            };
            ensure!(matches!(result.as_str(),"started"|"stale"|"failed"));
            receipts.push(json!({"id":id,"state":result}));
        }
        if !receipts.is_empty() {
            body["auto"]=json!(automatic()?);
            if modern {body["receipts"]=json!(receipts);}
            else {
                body["receipt"]=receipts[0]["id"].clone();
                body["state"]=receipts[0]["state"].clone();
            }
        }
    }
    let mut rows = engine.db.account_activity()?;
    if held {
        for row in &mut rows { row["controllable"] = json!(false); }
    }
    // A bounded legacy page still leads with active workflows. Upgraded
    // services stage unchanged archive pages once and atomically swap the head.
    let page_size=if modern {100} else {200};
    let runs=json!(&rows[..rows.len().min(page_size)]);
    if modern {
        let mut pages=vec![];
        for chunk in rows.chunks(page_size).skip(1) {
            let digest=activity_page_digest(chunk)?;
            let exists=state["pages"].as_array().is_some_and(|p|p.iter().any(|h|*h==digest));
            if state["refreshPages"]==true || !exists {
                session()?;
                let answer=call(&token,&path,Some(json!({"op":"stage","target":target,"runs":chunk})))?;
                ensure!(answer["digest"]==digest,"Mismatched activity page");
            }
            pages.push(digest);
        }
        body["pages"]=json!(pages);
    }
    if state["current"] == true
        && state["online"] == true
        && state["auto"]==body["auto"] && state["autoCapable"]==body["autoCapable"]
        && state["runs"] == runs
        && (!modern || (state["pages"]==body["pages"] && state["refreshPages"]!=true))
        && receipts.is_empty()
        && state["saved"].as_i64().unwrap_or(0) > studio_core::db::now_ms() / 1000 - 38
    {
        return Ok(());
    }
    body["runs"] = runs;
    session()?;
    let result = call(&token, &path, Some(body))?;
    ensure!(result["current"] == true && result["projectId"] == p);
    if modern {
        ensure!(result["target"]==target && result["total"].as_u64()==Some(rows.len() as u64));
    }
    Ok(())
}
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn sync(_: Engine, _: tokio::runtime::Handle) -> Result<()> {
    bail!("unsupported platform")
}
#[cfg(test)]
mod project_tests {
    use super::*;
    #[test]
    fn compact_pagination_checks_digests_and_scope(){
        let page=json!([{"title":"Dôme ▸ studio","idea":"m-27","paused":false,"total":4}]);
        assert_eq!(activity_page_digest(page.as_array().unwrap()).unwrap(),"e449dbaaf489656c41dfc9c24a8b503da08240e8ee87060957aa0b2e490a941d");
        let base=json!({"protocol":2,"active":1,"complete":true,"runs":[],"pagesCount":1,"projectId":"a","target":"t","snapshot":"x"});
        let server=json!({"projectId":"a","target":"t","snapshot":"x","page":1,"runs":[{"running":1,"paused":false}]});
        let rows=active_rows(&base, |_| Ok(server.clone())).unwrap();
        assert_eq!(rows.len(),1);
        let mut other=server.clone();other["target"]=json!("stale");
        assert!(active_rows(&base, |_| Ok(other.clone())).is_err());
    }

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

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub(super) fn inventory(roots:&[std::path::PathBuf])->Result<Vec<std::path::PathBuf>>{
    let session_epoch = epoch();
    let (token,_)=authorize(None,false)?;
    let me=call(&token,"me",None)?;
    let owner=me["accountId"].as_str().context("account")?;
    let mut ids=Vec::<String>::new();
    let mut local=Vec::new();
    for root in roots {
        let Some((a,p))=binding(root) else{continue};
        if a!=owner || check_project(&me,&a,&p).is_err() || ids.contains(&p) ||
           studio_core::config::account_migration_held(root) ||
           !root.join(".gamedev-studio/studio.db").symlink_metadata().is_ok_and(|s|s.is_file()) {continue}
        ids.push(p);
        local.push(root.clone());
    }
    ensure!(session_epoch == epoch());
    let label=desktop_label();
    call(&token,"devices",Some(json!({"name":label,"localProjects":ids})))?;
    Ok(local)
}

fn desktop_label() -> String {
    #[cfg(target_os="macos")]
    let candidate=std::process::Command::new("/usr/sbin/scutil").args(["--get","ComputerName"]).output().ok()
        .filter(|o|o.status.success()).map(|o|String::from_utf8_lossy(&o.stdout).into_owned());
    #[cfg(windows)]
    let candidate=std::env::var("COMPUTERNAME").ok();
    #[cfg(not(any(windows, target_os="macos")))]
    let candidate=std::fs::read_to_string("/etc/hostname").ok();
    candidate.map(|s|s.trim().chars().filter(|c|!c.is_control()).take(80).collect::<String>())
        .filter(|s|!s.is_empty()).unwrap_or_else(||format!("MAGS {}",std::env::consts::OS))
}

#[derive(Clone)]
pub struct OtherRun {
    pub name: String,
    pub project: String,
    pub target: String,
    pub task: Option<(String, String)>,
    page: u64,
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub fn competing_work(
    current: &(String, String),
    siblings: &[String],
    pause: &[OtherRun],
) -> Result<Vec<OtherRun>> {
    // Release the credential lock before waiting. Another scheduler may be
    // running on this very process and needs the same lock to acknowledge.
    let session_epoch=epoch();
    let token = {
        let _guard = GUARD.lock().map_err(|_| anyhow::anyhow!("locked"))?;
        authorize(None, false)?.0
    };
    let me = call(&token, "me", None)?;
    check_project(&me, &current.0, &current.1)?;
    let target = me["devices"].as_array().context("devices")?.iter()
        .find(|d| d["current"] == true).and_then(|d| d["id"].as_str()).context("device")?;
    let inspect = |pid: &str| call(&token, &format!("projects/{pid}/studio"),
        Some(json!({"op":"inspect","target":target})));
    for other in pause {
        ensure!(other.target == target && siblings.contains(&other.project) && other.project != current.1);
        check_project(&me, &current.0, &other.project)?;
        let state = inspect(&other.project)?;
        ensure!(state["online"] == true && state["current"] == true);
        let ticket = Uuid::new_v4().to_string();
        let mut request = json!({"op":"pause-auto","target":target,"requestId":ticket,"revision":state["revision"]});
        if let Some((id, stamp)) = &other.task {
            request["op"] = json!("pause-workflow");
            request["idea"] = json!(id);
            request["stamp"] = json!(stamp);
            request["page"]=json!(other.page);
        }
        ensure!(epoch()==session_epoch);
        let mut reply = call(&token, &format!("projects/{}/studio",other.project),Some(request))?;
        let start = Instant::now();
        loop {
            let receipt = &reply["request"];
            ensure!(receipt["id"] == ticket && start.elapsed() < Duration::from_secs(65));
            if receipt["state"] == "started" { break; }
            ensure!(receipt["state"] == "waiting");
            std::thread::sleep(Duration::from_secs(2));
            ensure!(epoch()==session_epoch);
            reply=call(&token,&format!("projects/{}/studio",other.project),
                Some(json!({"op":"inspect","target":target,"requestId":ticket})))?;
        }
    }
    let mut out = Vec::new();
    for p in projects(&me)? {
        if p.id == current.1 || !siblings.contains(&p.id) || p.status != "READY" { continue; }
        let state = inspect(&p.id)?;
        let copy = me["runners"].as_array().and_then(|all|all.iter().find(|r|r["id"]==target))
            .and_then(|r|r["copies"].as_array()).is_some_and(|cs|cs.iter().any(|c|c["project"]==p.id));
        if state["online"] != true {
            ensure!(!copy,"Runner is still connecting");
            continue;
        }
        ensure!(state["current"] == true && state["projectId"] == p.id);
        ensure!(epoch()==session_epoch);
        let describe = |name, task, page| OtherRun {name, project:p.id.clone(), target:target.into(), task, page};
        if state["auto"] == true { out.push(describe(format!("{} · Auto",p.name),None,0)); }
        let rows=active_rows(&state,|page| {
            ensure!(epoch()==session_epoch);
            call(&token,&format!("projects/{}/studio",p.id),Some(json!({
                "op":"page","target":target,"snapshot":state["snapshot"],"page":page
            })))
        })?;
        for (page,r) in rows {
            out.push(describe(format!("{} · {}",p.name,field(&r,"title")?),Some((field(&r,"idea")?,field(&r,"stamp")?)),page));
        }
    }
    ensure!(epoch()==session_epoch);
    Ok(out)
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn competing_work(_: &(String,String), _: &[String], _: &[OtherRun]) -> Result<Vec<OtherRun>> {
    bail!("unsupported platform")
}
