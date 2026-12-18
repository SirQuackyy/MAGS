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
static GUARD: std::sync::Mutex<()> = std::sync::Mutex::new(());
static ACCESS: std::sync::Mutex<Option<(String, String, Instant)>> = std::sync::Mutex::new(None);
#[cfg(any(windows, target_os = "macos"))]
fn authorize(flow: Option<Login>, logout: bool) -> Result<(String, String)> {
    // All project workers share the same rotating grant. Serialize read,
    // refresh and atomic publication, including the one-time legacy import.
    let dir=studio_core::config::studio_config_dir().context("configuration unavailable")?;
    std::fs::create_dir_all(&dir)?;
    let guard=std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.join("account-refresh.lock"))?;
    guard.lock()?;
    #[cfg(target_os = "macos")]
    let store = crate::device_session::Store::new(&dir)?;
    #[cfg(windows)]
    let key = keyring::Entry::new("studio.mags.cloud.v2", "refresh")?;
    #[cfg(windows)]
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
    #[cfg(windows)]
    let (saved, lease) = if flow.is_none() {
        (Some(key.get_password()?), shared.get_password().ok())
    } else { (None, None) };
    if logout {
        #[cfg(target_os = "macos")]
        store.sign_out()?;
        #[cfg(windows)]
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
        #[cfg(windows)]
        if saved.as_deref() != Some(next) {
            key.set_password(next)?;
        }
        let secs = grant["expires_in"]
            .as_u64()
            .unwrap_or(120)
            .min(3600)
            .saturating_sub(75);
        let lease=serde_json::to_string(&(&token,&digest,clock()+secs))?;
        #[cfg(windows)]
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
#[cfg(any(windows, target_os = "macos"))]
pub fn verify(root: &Path) -> Result<()> {
    let _guard = GUARD.lock().map_err(|_| anyhow::anyhow!("locked"))?;
    let (a, p) = binding(root).context("Select a project on the Projects page")?;
    let (token, _) = authorize(None, false)?;
    check_project(&call(&token, "me", None)?, &a, &p)?;
    let state = call(&token, &format!("projects/{p}/studio"), None)?;
    ensure!(state["projectId"] == p);
    Ok(())
}
#[cfg(not(any(windows, target_os = "macos")))]
pub fn verify(_: &Path) -> Result<()> {
    bail!("unsupported platform")
}
// Only the signed companion adapter receives an access token, over a private
// pipe. Do not pass refresh tokens, environment secrets or user-selected URLs.
#[cfg(target_os = "macos")]
pub(super) fn companion_grant(root: &Path, expected: &(String,String)) -> Result<Value> {
    let _guard = GUARD.lock().map_err(|_| anyhow::anyhow!("locked"))?;
    ensure!(binding(root).as_ref()==Some(expected) && !studio_core::config::account_migration_held(root));
    let (token, _)=authorize(None,false)?;
    let me=call(&token, "me",None)?;
    check_project(&me,&expected.0,&expected.1)?;
    let repository=projects(&me)?.into_iter().find(|row|row.id==expected.1).context("unknown project")?.repo;
    let row=me["projects"].as_array().context("projects")?.iter()
        .find(|r| r["projectId"]==expected.1).context("unknown project")?;
    let name=row["workspace"].as_str().context("missing workspace")?;
    ensure!(super::valid_workspace(name));
    ensure!(me["devices"].as_array().context("devices")?.iter().any(|d|d["current"]==true));
    ensure!(binding(root).as_ref()==Some(expected) && !studio_core::config::account_migration_held(root));
    Ok(json!({"owner":expected.0,"project":expected.1,"workspace":name,"access":token,"repository":repository}))
}

#[cfg(target_os = "macos")]
fn verifier_entry(account:Uuid,project:Uuid,feed:Uuid) -> Result<keyring::Entry> {
    Ok(keyring::Entry::new("studio.mags.verifier.v1",&format!("{account}/{project}/{feed}"))?)
}

#[cfg(target_os = "macos")]
pub(super) fn read_verifier_key(account:Uuid,project:Uuid,feed:Uuid) -> Option<studio_core::engine::VerifierKey> {
    let _guard=GUARD.lock().ok()?;
    let _silent=crate::keychain::SilentAccess::begin().ok()?;
    let record=zeroize::Zeroizing::new(verifier_entry(account,project,feed).ok()?.get_secret().ok()?);
    studio_core::engine::VerifierKey::from_record(&record).ok()
}

#[cfg(target_os = "macos")]
pub(super) fn install_verifier_key(root:&Path,account:Uuid,project:Uuid,feed:Uuid,record:&[u8]) -> Result<()> {
    let expected=(account.to_string(),project.to_string());
    let parsed=studio_core::engine::VerifierKey::from_record(record)?;
    let grant=companion_grant(root,&expected)?;
    ensure!(grant["owner"].as_str()==Some(expected.0.as_str()));
    drop(grant);
    let _guard=GUARD.lock().map_err(|_|anyhow::anyhow!("locked"))?;
    let enrollment=studio_core::config::studio_config_dir().context("Configuration unavailable")?
        .join("verifier-key-enrollment.lock");
    let lock=std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(enrollment)?;
    lock.lock()?;
    ensure!(binding(root).as_ref()==Some(&expected) && !studio_core::config::account_migration_held(root),
            "Project account changed during enrollment");
    let _silent=crate::keychain::SilentAccess::begin()?;
    let entry=verifier_entry(account,project,feed)?;
    match entry.get_secret() {
        Ok(previous) => {
            let previous=zeroize::Zeroizing::new(previous);
            let current=studio_core::engine::VerifierKey::from_record(&previous)?;
            if previous.as_slice()==record {return Ok(())}
            ensure!(parsed.revision>current.revision,"Verifier enrollment would reuse a key revision");
        }
        Err(keyring::Error::NoEntry) => {}
        Err(error) => return Err(error.into()),
    }
    entry.set_secret(record)?;
    Ok(())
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
    let mut me = call(&token, "me", None)?;
    check_project(&me, &a, &p)?;
    if !me["devices"]
        .as_array()
        .context("no devices")?
        .iter()
        .any(|d| d["current"] == true)
    {
        call(&token, "devices", Some(json!({"name":"MAGS desktop"})))?;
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
    let req = &state["request"];
    let held = studio_core::config::account_migration_held(root);
    if !held && state["current"] == true && state["online"] == true && req["state"] == "waiting" {
        let take = |key: &str| -> Result<String> {
            Ok(req[key].as_str().context("invalid command")?.into())
        };
        let id = take("id")?;
        let op = take("op")?;
        let idea = take("idea")?;
        let stamp = take("stamp")?;
        ensure!(
            Uuid::parse_str(&id)?.to_string() == id
                && matches!(op.as_str(), "pause-workflow" | "resume-workflow" | "pause-auto" | "resume-auto")
        );
        ensure!(req["expires"].as_i64().unwrap_or(0) > studio_core::db::now_ms() / 1000);
        session()?;
        if matches!(op.as_str(),"pause-auto"|"resume-auto"){
            ensure!(idea=="automation" && configured);
            engine.db.meta_set("account-auto-hold", if op=="pause-auto" {"yes"} else {"no"})?;
            body["receipt"]=json!(id);
            body["state"]=json!("started");
            body["auto"]=json!(automatic()?);
        }else{
        rt.block_on(
            engine
                .clone()
                .companion_request(id.clone(), op, String::new(), idea, stamp),
        )?;
        body["receipt"] = json!(id);
        body["state"] = json!(engine
            .db
            .meta_get(&format!("mags-desktop-run:{id}"))?
            .unwrap_or_else(|| "failed".into()));
        }
    }
    let mut rows = engine.db.account_activity()?;
    if held {
        for row in &mut rows {
            row["controllable"] = json!(false);
        }
    }
    let runs = json!(rows);
    if state["current"] == true
        && state["online"] == true
        && state["auto"]==body["auto"] && state["autoCapable"]==body["autoCapable"]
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

#[cfg(target_os="macos")]
pub(super) fn inventory(roots:&[std::path::PathBuf])->Result<Vec<std::path::PathBuf>>{
    let _guard=GUARD.lock().map_err(|_|anyhow::anyhow!("locked"))?;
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
    let label=std::process::Command::new("/usr/sbin/scutil").args(["--get","ComputerName"]).output().ok()
        .filter(|o|o.status.success()).map(|o|String::from_utf8_lossy(&o.stdout).trim().chars().take(80).collect::<String>())
        .filter(|s|!s.is_empty()).unwrap_or_else(||"Mac".into());
    call(&token,"devices",Some(json!({"name":label,"localProjects":ids})))?;
    Ok(local)
}

#[derive(Clone)]
pub struct OtherRun {
    pub name: String,
    pub project: String,
    pub target: String,
    pub task: Option<(String, String)>,
}

#[cfg(any(windows, target_os = "macos"))]
pub fn competing_work(
    current: &(String, String),
    siblings: &[String],
    pause: &[OtherRun],
) -> Result<Vec<OtherRun>> {
    // Release the credential lock before waiting. Another scheduler may be
    // running on this very process and needs the same lock to acknowledge.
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
        }
        let mut reply = call(&token, &format!("projects/{}/studio",other.project),Some(request))?;
        let start = Instant::now();
        loop {
            let receipt = &reply["request"];
            ensure!(receipt["id"] == ticket && start.elapsed() < Duration::from_secs(65));
            if receipt["state"] == "started" { break; }
            ensure!(receipt["state"] == "waiting");
            std::thread::sleep(Duration::from_secs(2));
            reply = inspect(&other.project)?;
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
        let describe = |name, task| OtherRun {name, project:p.id.clone(), target:target.into(), task};
        if state["auto"] == true { out.push(describe(format!("{} · Auto",p.name),None)); }
        for r in state["runs"].as_array().context("runs")? {
            if r["paused"] == true || r["running"].as_u64().unwrap_or(0)==0 { continue; }
            out.push(describe(format!("{} · {}",p.name,field(r,"title")?),Some((field(r,"idea")?,field(r,"stamp")?))));
        }
    }
    Ok(out)
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn competing_work(_: &(String,String), _: &[String], _: &[OtherRun]) -> Result<Vec<OtherRun>> {
    bail!("unsupported platform")
}
