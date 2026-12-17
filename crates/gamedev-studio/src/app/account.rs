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
    let row=me["projects"].as_array().context("projects")?.iter()
        .find(|r| r["projectId"]==expected.1).context("unknown project")?;
    let name=row["workspace"].as_str().context("missing workspace")?;
    ensure!(super::valid_workspace(name));
    ensure!(me["devices"].as_array().context("devices")?.iter().any(|d|d["current"]==true));
    ensure!(binding(root).as_ref()==Some(expected) && !studio_core::config::account_migration_held(root));
    Ok(json!({"owner":expected.0,"project":expected.1,"workspace":name,"access":token}))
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
    ensure!(state["projectId"] == p);
    // The old compact summary has a single writer. The complete Companion
    // protocol uses independent feed IDs, receipts and leases on each Mac.
    // Never publish over that writer or consume its outstanding request.
    if state["online"] == true && state["current"] != true {
        session()?;
        return Ok(());
    }
    let mut body = json!({"op":"publish","revision":state["revision"]});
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
        body["state"] = json!(engine
            .db
            .meta_get(&format!("mags-desktop-run:{id}"))?
            .unwrap_or_else(|| "failed".into()));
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
