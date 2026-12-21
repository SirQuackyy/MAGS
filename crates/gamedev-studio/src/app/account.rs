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

#[path = "registration_inspect.rs"]
mod registration;
#[path = "account_recovery.rs"]
pub mod recovery;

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
pub struct Login(Value, Clock);

#[derive(Debug)]
pub(super) struct SignInRequired;

impl std::fmt::Display for SignInRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Your saved sign-in expired or was revoked. Sign in again to reconnect.")
    }
}

impl std::error::Error for SignInRequired {}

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
    if status.as_u16() == 429 {
        return Err(ProbeAgain::Throttled.into());
    }
    if matches!(status.as_u16(), 408 | 500..=599) {
        return Err(ureq::Error::StatusCode(status.as_u16()).into());
    }
    let value: Value = serde_json::from_str(&r.body_mut().read_to_string()?)?;
    if status != 200 {
        let kind = value["__type"]
            .as_str()
            .unwrap_or("")
            .split('#')
            .next_back()
            .unwrap_or("");
        match kind {
            "NotAuthorizedException" if action == "GetTokensFromRefreshToken" => {
                return Err(SignInRequired.into());
            }
            "UserNotConfirmedException" => bail!("unverified"),
            "InvalidPasswordException" => bail!("policy"),
            "CodeMismatchException" | "ExpiredCodeException" => bail!("invalid-code"),
            "TooManyRequestsException" | "LimitExceededException" => return Err(ProbeAgain::Throttled.into()),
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
        return Ok(Next::SignedIn(Login(normalize(&r)?, Clock::now())));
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
        .config()
        .http_status_as_error(false)
        .build()
        .send(body)?;
    let status = r.status().as_u16();
    if status != 200 {
        if status == 400 {
            let details = r.body_mut().with_config().limit(4096).read_to_string()?;
            let error = serde_json::from_str::<Value>(&details).ok();
            if error.as_ref().and_then(|v| v["error"].as_str()) == Some("invalid_grant") {
                return Err(SignInRequired.into());
            }
        }
        return Err(ureq::Error::StatusCode(status).into());
    }
    Ok(serde_json::from_str(&r.body_mut().read_to_string()?)?)
}
fn call_once<T>(
    access: &AccessGrant,
    now: Clock,
    session: u64,
    send: impl FnOnce() -> std::result::Result<T, ureq::Error>,
    reject: impl FnOnce(&LeaseId) -> Result<bool>,
) -> Result<T> {
    ensure!(access.id.epoch == session, "Account changed");
    if !access.valid(now) {
        reject(&access.id)?;
        return Err(ProbeAgain::Expired.into());
    }
    match send() {
        Err(ureq::Error::StatusCode(401)) => {
            // A delayed reply must not clear another project's newer grant.
            // Never resubmit the call, even if a refresh would now succeed.
            if reject(&access.id)? && access.cached {
                return Err(ProbeAgain::RejectedCache.into());
            }
            Err(ureq::Error::StatusCode(401).into())
        }
        other => Ok(other?),
    }
}

fn call(access: &AccessGrant, path: &str, body: Option<Value>) -> Result<Value> {
    Ok(serde_json::from_str(&call_text(access, path, body)?)?)
}

pub(super) fn build_post(path: &str, auth: String, body: Value)
    -> (ureq::RequestBuilder<ureq::typestate::WithBody>, String) {
    let post = agent()
        .post(format!("{API}/{path}"))
        .header("Authorization", auth)
        .header("Content-Type", "application/json");
    (post, body.to_string())
}

fn call_text(access: &AccessGrant, path: &str, body: Option<Value>) -> Result<String> {
    let auth = format!("Bearer {}", access.token);
    let task = body.as_ref().is_some_and(|v|matches!(v["op"].as_str(),
        Some("admit-task" | "start-task-v2" | "settle-task-v2" | "fence-task-v2" | "check-task-v2" | "register-workflow-v2" | "register-phone-workflow-v2" | "claim-phone-planning-v1" | "claim-phone-planning-v2" | "start-phone-planner-v2")));
    let phone_poll = body.as_ref().is_some_and(|v| v["op"] == "poll-phone-start-v1");
    let adoption = body.as_ref().is_some_and(|v| v["op"] == "adopt-review-repair-v1");
    let inspect = body.as_ref().is_some_and(|v| v["op"] == "inspect");
    let mut r = call_once(access, Clock::now(), epoch(), || match body {
        Some(v) => {
            let (post, text) = build_post(path, auth, v);
            post.send(text)
        }
        None => agent().get(format!("{API}/{path}")).header("Authorization", auth).call(),
    }, reject_access)?;
    ensure!(r.status() == 200);
    if inspect {
        use std::io::Read;
        let mut raw = String::new();
        r.body_mut().as_reader().take(8_388_609).read_to_string(&mut raw)?;
        ensure!(raw.len() <= 8_388_608, "Oversize desktop inspection");
        return Ok(raw);
    }
    if path.ends_with("/comparison") {
        use std::io::Read;
        let mut raw = String::new();
        let limit = recovery::comparison::MAX_BYTES;
        r.body_mut().as_reader().take(limit as u64).read_to_string(&mut raw)?;
        ensure!(raw.len() < limit, "Oversize comparison");
        return Ok(raw);
    }
    if phone_poll {
        use std::io::Read;
        let mut raw = String::new();
        r.body_mut().as_reader().take(65_537).read_to_string(&mut raw)?;
        ensure!(raw.len() <= 65_536, "Oversize phone delivery");
        return Ok(raw);
    }
    if task || adoption {
        // Read only the small, strict UTF-8 decision. Never trust a large or
        // malformed reply from a gateway as proof that a launch was rejected.
        use std::io::Read;
        let mut raw = String::new();
        let limit = if adoption { 4096 } else { 2048 };
        r.body_mut().as_reader().take(limit as u64 + 1).read_to_string(&mut raw)?;
        ensure!(raw.len()<=limit, "Oversize task receipt");
        return Ok(raw);
    }
    Ok(r.body_mut().read_to_string()?)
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
    pub jobs: recovery::View,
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
#[derive(Debug)]
enum ProbeAgain {
    Busy,
    Expired,
    RejectedCache,
    Throttled,
}

impl std::fmt::Display for ProbeAgain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Busy => "Another project is refreshing the account. Retrying shortly.",
            Self::Expired => "The account access window expired. Recheck the connection.",
            Self::RejectedCache => "A saved access token expired. Recheck the connection.",
            Self::Throttled => "throttled",
        })
    }
}

impl std::error::Error for ProbeAgain {}

// This classifies a future read-only probe. It never authorizes replay of a
// request, and a failed refresh or a rejected fresh token must fail closed.
pub(crate) fn transient(error: &anyhow::Error) -> bool {
    use std::io::ErrorKind;
    if error.is::<ProbeAgain>() {
        return true;
    }
    match error.downcast_ref::<ureq::Error>() {
        Some(ureq::Error::StatusCode(408 | 429 | 500..=599)
             | ureq::Error::Timeout(_) | ureq::Error::HostNotFound | ureq::Error::ConnectionFailed) => true,
        Some(ureq::Error::Io(err)) => matches!(err.kind(),
            ErrorKind::ConnectionRefused | ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted
            | ErrorKind::TimedOut | ErrorKind::NotConnected | ErrorKind::BrokenPipe
            | ErrorKind::UnexpectedEof | ErrorKind::NetworkDown | ErrorKind::NetworkUnreachable
            | ErrorKind::HostUnreachable | ErrorKind::Interrupted | ErrorKind::WouldBlock),
        _ => false,
    }
}

#[derive(Clone, Copy)]
struct Clock {
    wall: Duration,
    monotonic: Instant,
}

impl Clock {
    fn now() -> Self {
        Self {
            monotonic: Instant::now(),
            wall: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default(),
        }
    }

    fn follows(self, earlier: Self) -> bool {
        self.wall >= earlier.wall && self.monotonic >= earlier.monotonic
    }

    fn within(self, start: Self, ttl: Duration) -> bool {
        self.follows(start)
            && self.wall - start.wall < ttl
            && self.monotonic.duration_since(start.monotonic) < ttl
    }
}

fn fingerprint(value: &str) -> String {
    B64.encode(Sha256::digest(value.as_bytes()))
}

// Keep the three-field lease readable by older project hosts. Its identity
// includes the exact token, refresh fingerprint and absolute expiry. Neither
// the identity nor the grant implements Debug.
#[derive(Clone, PartialEq, Eq)]
struct LeaseId {
    epoch: u64,
    digest: String,
}

impl LeaseId {
    fn new(serialized: &str, epoch: u64) -> Self {
        Self { epoch, digest: fingerprint(serialized) }
    }
}

#[derive(Clone)]
struct AccessGrant {
    token: String,
    id: LeaseId,
    observed: Clock,
    ttl: Duration,
    cached: bool,
}

impl AccessGrant {
    fn valid(&self, now: Clock) -> bool {
        now.within(self.observed, self.ttl)
    }
}

fn shared_value(saved: &str, lease: &str) -> Option<(String, u64)> {
    let (token, hash, until): (String, String, u64) = serde_json::from_str(lease).ok()?;
    (hash == fingerprint(saved) && !token.is_empty()).then_some((token, until))
}

const RENEW_EARLY: u64 = 75;

// The timestamp in the persisted lease is authoritative as an upper bound.
// Cognito's unverified JWT claims can only shorten this local window. The
// API still validates every token. Reject impossible clocks after restart.
fn access_ttl(token: &str, until: u64, observed: Clock) -> Option<Duration> {
    let payload = token.split('.').nth(1)?;
    let claims: Value = serde_json::from_slice(&B64.decode(payload).ok()?).ok()?;
    let issued = claims["iat"].as_u64()?;
    let expires = claims["exp"].as_u64()?;
    if issued >= expires || observed.wall.as_secs().saturating_add(RENEW_EARLY) < issued {
        return None;
    }
    let until = until.min(expires.checked_sub(RENEW_EARLY)?);
    let ttl = Duration::from_secs(until).checked_sub(observed.wall)?;
    (!ttl.is_zero() && ttl <= Duration::from_secs(3600 - RENEW_EARLY)).then_some(ttl)
}

fn renewed_ttl(token: &str, until: u64, observed: Clock, now: Clock) -> Result<Duration> {
    let lifetime = Duration::from_secs(until)
        .checked_sub(observed.wall)
        .filter(|t| !t.is_zero())
        .context("Invalid account access lifetime")?;
    // A refresh issued before suspend can finish with a new refresh credential
    // and an already-expired access window. Retain the former and don't send
    // the latter, even if the issuer clock now differs from the request clock.
    if !now.within(observed, lifetime) {
        return Err(ProbeAgain::Expired.into());
    }
    let ttl = access_ttl(token, until, observed).context("Invalid account access window")?;
    if !now.within(observed, ttl) {
        return Err(ProbeAgain::Expired.into());
    }
    Ok(ttl)
}

#[derive(Default)]
struct AccessCache {
    live: Option<(AccessGrant, Clock)>,
    blocked: Option<LeaseId>,
    rejected_refresh: Option<String>,
}

impl AccessCache {
    // Each probe still reads the shared store under the credential lock. A
    // sign-in in another process can therefore unblock the very next probe.
    fn renew(&mut self, saved: &str, send: impl FnOnce() -> Result<Value>) -> Result<Value> {
        let digest = fingerprint(saved);
        if self.rejected_refresh.as_ref() == Some(&digest) {
            return Err(SignInRequired.into());
        }
        let result = send();
        self.rejected_refresh = result.as_ref().is_err_and(|e| e.is::<SignInRequired>())
            .then_some(digest);
        result
    }

    fn reject(&mut self, id: &LeaseId) {
        if self.live.as_ref().is_some_and(|(live, _)| &live.id == id) {
            self.live = None;
            self.blocked = Some(id.clone());
        }
    }

    fn reuse(&mut self, saved: &str, lease: &str, epoch: u64, now: Clock) -> Option<AccessGrant> {
        if self.rejected_refresh.as_ref().is_some_and(|digest| *digest == fingerprint(saved)) {
            return None;
        }
        let id = LeaseId::new(lease, epoch);
        if self.blocked.as_ref() == Some(&id) {
            return None;
        }
        let (token, until) = shared_value(saved, lease)?;
        if let Some((grant, last)) = self.live.as_mut().filter(|(g, _)| g.id == id) {
            if !grant.valid(now) || !now.follows(*last) {
                // Do not manufacture a fresh monotonic window for this same
                // shared lease on a clock regression or after expiry.
                self.reject(&id);
                return None;
            }
            *last = now;
            let mut cached = grant.clone();
            cached.cached = true;
            return Some(cached);
        }
        let Some(ttl) = access_ttl(&token, until, now) else {
            self.blocked = Some(id);
            return None;
        };
        let grant = AccessGrant { token, id, observed: now, ttl, cached: true };
        self.live = Some((grant.clone(), now));
        Some(grant)
    }
}

static ACCESS: std::sync::Mutex<AccessCache> = std::sync::Mutex::new(AccessCache {
    live: None,
    blocked: None,
    rejected_refresh: None,
});

pub(super) fn sign_in_required() -> bool {
    // A network request may hold this lock. Never wait for it on the UI thread.
    ACCESS.try_lock().is_ok_and(|cache| cache.rejected_refresh.is_some())
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn credential_lock() -> Result<(std::path::PathBuf, std::fs::File)> {
    // The UI and independent project workers share one rotating account
    // session. Hold an OS lock across the complete read, refresh and replace.
    let dir=studio_core::config::studio_config_dir().context("configuration unavailable")?;
    std::fs::create_dir_all(&dir)?;
    let guard=std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.join("account-refresh.lock"))?;
    let started=Clock::now();
    loop {
        match guard.try_lock() {
            Ok(())=>break,
            Err(std::fs::TryLockError::WouldBlock) if Clock::now().within(started,Duration::from_secs(22)) => {
                std::thread::sleep(Duration::from_millis(40));
            }
            Err(std::fs::TryLockError::WouldBlock) => return Err(ProbeAgain::Busy.into()),
            Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
        }
    }
    Ok((dir, guard))
}

fn clear_if_rejected(
    id: &LeaseId,
    session: u64,
    refresh: &str,
    lease: Option<&str>,
    clear: impl FnOnce() -> Result<()>,
) -> Result<bool> {
    let Some(raw) = lease else {return Ok(false)};
    if id.epoch != session || *id != LeaseId::new(raw, session)
        || shared_value(refresh, raw).is_none() {
        return Ok(false);
    }
    clear()?;
    Ok(true)
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn reject_access(id: &LeaseId) -> Result<bool> {
    if epoch() != id.epoch {
        return Ok(false);
    }
    // Same lock ordering as authorize. Even if the secure store is temporarily
    // unavailable, this process must not reactivate the rejected lease.
    let locked = credential_lock();
    ACCESS.lock().map_err(|_| anyhow::anyhow!("locked"))?.reject(id);
    let (_dir, _guard) = locked?;
    if epoch() != id.epoch {
        return Ok(false);
    }
    #[cfg(target_os = "macos")]
    {
        let store = crate::device_session::Store::new(&_dir)?;
        let Some(bytes) = store.read()? else {return Ok(false)};
        let (refresh, lease): (String, Option<String>) = serde_json::from_slice(&bytes)?;
        clear_if_rejected(id, epoch(), &refresh, lease.as_deref(), || {
            // Preserve the sealed refresh grant. Never import a legacy session
            // or remove a logout tombstone while handling an HTTP failure.
            store.save(&serde_json::to_vec(&(&refresh, None::<String>))?)?;
            Ok(())
        })
    }
    #[cfg(any(windows, target_os = "linux"))]
    {
        let key = keyring::Entry::new("studio.mags.cloud.v2", "refresh")?;
        let shared = keyring::Entry::new("studio.mags.cloud.v2", "access-lease")?;
        let refresh = key.get_password()?;
        let lease = shared.get_password()?;
        clear_if_rejected(id, epoch(), &refresh, Some(&lease), || {
            shared.delete_credential()?;
            Ok(())
        })
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn reject_access(_: &LeaseId) -> Result<bool> {
    bail!("secure credential store unavailable")
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn authorize(flow: Option<Login>, logout: bool) -> Result<(AccessGrant, String)> {
    let (_dir, _guard) = credential_lock()?;
    // Invalidate outstanding commands while holding the cross-process credential
    // lock. A caller after this point cannot obtain an old cached grant.
    if flow.is_some() || logout {
        ACCOUNT_EPOCH.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }
    #[cfg(target_os = "macos")]
    let store = crate::device_session::Store::new(&_dir)?;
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
    let session = epoch();
    if let (Some(refresh), Some(lease)) = (saved.as_deref(), lease.as_deref()) {
        if let Some(granted) = cache.reuse(refresh, lease, session, Clock::now()) {
            cache.rejected_refresh = None;
            if logout {
                *cache = AccessCache::default();
            }
            return Ok((granted, fingerprint(refresh)));
        }
    }
    cache.live = None;
    // Include network and storage time even if the process sleeps while a
    // refresh is in flight. A rotated refresh grant must still be saved.
    let observed = flow.as_ref().map_or_else(Clock::now, |f| f.1);
    let grant = if let Some(flow) = flow {
        cache.rejected_refresh = None;
        flow.0
    } else {
        let saved = saved.as_deref().context("signed out")?;
        cache.renew(saved, || {
            if let Some(refresh) = saved.strip_prefix("native:") {
                normalize(&cognito(
                    "GetTokensFromRefreshToken",
                    json!({"ClientId":CLIENT,"RefreshToken":refresh}),
                )?)
            } else {
                exchange(&[("grant_type", "refresh_token"), ("refresh_token", saved)])
            }
        })?
    };
    let token = field(&grant, "access_token")?;
    let next = grant["refresh_token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or(saved.as_deref())
        .context("missing refresh")?;
    let digest = fingerprint(next);
    let secs = grant["expires_in"]
        .as_u64()
        .unwrap_or(120)
        .min(3600)
        .saturating_sub(RENEW_EARLY);
    let until = observed.wall.as_secs().saturating_add(secs);
    let lease = serde_json::to_string(&(&token, &digest, until))?;
    let id = LeaseId::new(&lease, session);
    let ttl = renewed_ttl(&token, until, observed, Clock::now());
    let reusable = ttl.is_ok() && cache.blocked.as_ref() != Some(&id);
    if !logout {
        #[cfg(any(windows, target_os = "linux"))]
        {
            if saved.as_deref() != Some(next) {
                key.set_password(next)?;
            }
            // Absence of the shared slot also invalidates other hosts' RAM caches.
            if reusable {
                shared.set_password(&lease)?;
            } else if let Ok(current) = shared.get_password() {
                clear_if_rejected(&id, session, next, Some(&current), || {
                    shared.delete_credential()?;
                    Ok(())
                })?;
            }
        }
        #[cfg(target_os = "macos")]
        store.save(&serde_json::to_vec(&(next, reusable.then_some(&lease)))?)?;
    }
    let now = Clock::now();
    let ttl = ttl?;
    if !reusable || !now.within(observed, ttl) {
        cache.blocked = Some(id);
        return Err(ProbeAgain::Expired.into());
    }
    let access = AccessGrant { token, id, observed, ttl, cached: false };
    if !logout {
        cache.live = Some((access.clone(), now));
        cache.blocked = None;
    }
    Ok((access, digest))
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn account_summary(
    register: bool,
    mut request: impl FnMut(&str, Option<Value>) -> Result<Value>,
) -> Result<(Value, String, Option<String>)> {
    let me = request("me", None)?;
    let owner = field(&me, "accountId")?;
    if register {
        request("devices", Some(json!({"name":desktop_label()})))?;
    }
    let link = request("github", None)?;
    let github = link["login"]
        .as_str()
        .filter(|_| link["connected"] == true)
        .map(str::to_owned);
    Ok((me, owner, github))
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub fn perform(action: Action) -> Result<Overview> {
    perform_account(action, true)
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub(super) fn recover_overview() -> Result<Overview> {
    perform_account(Action::Resume, false)
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub(super) fn recover_overview() -> Result<Overview> {
    bail!("secure credential store unavailable")
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn perform_account(action: Action, register: bool) -> Result<Overview> {
    let _guard = GUARD.lock().map_err(|_| anyhow::anyhow!("locked"))?;
    let logout = matches!(&action, Action::Logout);
    let (flow, op) = match action {
        Action::Login(flow) => (Some(flow), Action::Resume),
        other => (None, other),
    };
    let (token, _) = authorize(flow, logout)?;
    let access = &token;
    if logout {
        call(access, "logout", Some(json!({})))?;
        return Ok(Overview::default());
    }
    let (mut me, owner, github) = account_summary(register, |path, body| call(access, path, body))?;
    let mut selected = None;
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
        Action::Select(id, expected) => {
            // Opening a ready project's history is read-only. Only explicit
            // setup retries should call the repository provisioning route.
            ensure!(expected == owner && projects(&me)?.iter().any(|p| p.id == id && p.status == "READY"));
            selected = Some(id);
        }
        Action::Retry(id, expected) => {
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
        jobs: Default::default(),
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
    let (token, _) = authorize(None, false).context("Renewing the saved MAGS sign-in")?;
    let account = call(&token, "me", None).context("Reading the MAGS account")?;
    check_project(&account, &a, &p).context("Checking the linked cloud project")?;
    let state = call(&token, &format!("projects/{p}/studio"), None)
        .context("Checking the project’s cloud connection")?;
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
    let repository=projects(&me)?.into_iter().find(|row|row.id==expected.1).context("unknown project")?.repo;
    let row=me["projects"].as_array().context("projects")?.iter()
        .find(|r| r["projectId"]==expected.1).context("unknown project")?;
    let name=row["workspace"].as_str().context("missing workspace")?;
    ensure!(super::valid_workspace(name));
    ensure!(me["devices"].as_array().context("devices")?.iter().any(|d|d["current"]==true));
    ensure!(binding(root).as_ref()==Some(expected) && !studio_core::config::account_migration_held(root));
    ensure!(session_epoch == epoch());
    Ok(json!({"owner":expected.0,"project":expected.1,"workspace":name,"access":token.token,"repository":repository}))
}

#[cfg(any(target_os = "macos", windows))]
fn verifier_entry(account:Uuid,project:Uuid,feed:Uuid) -> Result<keyring::Entry> {
    Ok(keyring::Entry::new("studio.mags.verifier.v1",&format!("{account}/{project}/{feed}"))?)
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn read_verifier_key(account:Uuid,project:Uuid,feed:Uuid) -> Option<studio_core::engine::VerifierKey> {
    let _guard=GUARD.lock().ok()?;
    #[cfg(target_os = "macos")]
    let _silent=crate::keychain::SilentAccess::begin().ok()?;
    let record=zeroize::Zeroizing::new(verifier_entry(account,project,feed).ok()?.get_secret().ok()?);
    studio_core::engine::VerifierKey::from_record(&record).ok()
}

#[cfg(any(target_os = "macos", windows))]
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
    #[cfg(target_os = "macos")]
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

#[derive(Clone, PartialEq, Eq)]
pub(super) struct RegistrationProof {
    pub(super) account: String,
    pub(super) project: String,
    pub(super) binding: String,
    pub(super) policy: Option<studio_core::engine::RegistrationPolicy>,
}

/// Fingerprint of the exact grant used by the verified project inspection.
/// No access or refresh token is retained in the UI or scheduler callback.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct DispatchProof {
    pub(super) registration: Option<RegistrationProof>,
    pub(super) phone_planner_v2: bool,
    lease: LeaseId,
    pub(super) scope: String,
    pub(super) durable: bool,
    pub(super) starts: bool,
    pub(super) target: String,
    pub(super) draining: bool,
}

fn task_proof(me: &Value, project: &str, target: &str, state: &Value, lease: &LeaseId)
    -> Option<DispatchProof> {
    let draining = state["taskAdmissionDraining"] == true;
    if state["projectId"] != project || state["target"] != target || state["current"] != true
        || (state["online"] != true && !(draining && state["online"] == false))
        || (draining && (state["taskAdmission"] != "v2" || state["taskAdmissionReady"] != false
            || state.get("reason").is_some())) {
        return None;
    }
    let mut rows = me["projects"].as_array()?.iter().filter(|r| r["projectId"] == project);
    let row = rows.next()?;
    let name = row["workspace"].as_str()?;
    if rows.next().is_some() || row["status"] != "READY" || !super::valid_workspace(name) {
        return None;
    }
    let scope = primary_scope(name);
    let registration = registration::proof(me, row, target, state, &scope, std::time::SystemTime::now());
    let phone_planner_v2 = state["phonePlanner"] == "v2" && registration.as_ref().is_some_and(|r| r.policy.is_some());
    Some(DispatchProof { lease: lease.clone(), scope, registration, phone_planner_v2,
        target: target.to_owned(), draining,
        durable: state["taskAdmission"] == "v2", starts: state["taskAdmissionReady"] == true })
}

#[cfg(test)]
pub(super) fn test_hold_proof(scope: &str) -> DispatchProof {
    DispatchProof {lease: LeaseId::new("fixture", 3), scope: scope.into(), registration: None, phone_planner_v2:false,
        target: "00000000-0000-4000-8000-0000000000dd".into(),
        durable: true, starts: false, draining: true}
}

// Use the authenticated primary workspace, never a linked folder's scope.
pub(super) fn primary_scope(name: &str) -> String {
    let digest = Sha256::digest(format!("mags-workspace-v1/{name}").as_bytes());
    digest[..20].iter().map(|b| format!("{b:02x}")).collect()
}

fn control_window(clock: u64, until: u64) -> Result<Duration> {
    ensure!(until > clock && until - clock <= 20);
    // serverTime is truncated to whole seconds. If it was sampled just
    // before rollover, the final advertised second is already unavailable.
    Ok(Duration::from_secs(until - clock - 1))
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub(super) fn admit_task(
    proof: &DispatchProof,
    path: &str,
    body: Value,
    current: impl Fn() -> bool,
) -> Result<String> {
    ensure!(current() && epoch() == proof.lease.epoch, "Task ownership changed");
    let (grant, _) = authorize(None, false)?;
    // Credential access can outlive the callback's deadline. A changed lease
    // must be inspected before it can be used for a new task.
    ensure!(grant.id == proof.lease && current(), "Task authorization expired");
    call_text(&grant, path, Some(body))
}

fn inspect_request(target: &str) -> Value {
    // Existing services still negotiate v1. Only the authenticated project
    // inspection can opt a desktop into durable task decisions.
    json!({"op":"inspect","target":target,"taskAdmission":"v1","taskAdmissionV2":true})
}

pub(super) fn task_authority(
    state: &Value,
    required: bool,
    durable: bool,
    enroll: impl FnOnce(bool) -> Result<()>,
) -> Result<bool> {
    let version = state.get("taskAdmission");
    let ready = state.get("taskAdmissionReady");
    let v2 = version.is_some_and(|v| v == "v2");
    let draining = state.get("taskAdmissionDraining");
    if required || durable || version.is_some() || ready.is_some() || draining.is_some() {
        // A previously durable binding must never be reset by a missing,
        // malformed or older service reply, even before the first heartbeat.
        enroll(durable || v2)?;
    }
    ensure!(!durable || v2, "Durable task admission is unavailable. Check the project deployment.");
    if let Some(drain) = draining {
        // Only a registered, original writer under an explicit project hold
        // can drain. Expiry of an active writer is a normal reconnect instead.
        ensure!(drain == true && v2 && state["taskAdmissionReady"] == false
            && state["current"] == true && state["online"].is_boolean()
            && state.get("reason").is_none(), "Unsupported task handoff response");
    }
    match (version, ready) {
        (None, None) => Ok(false),
        (Some(v), Some(Value::Bool(ready))) if v == "v1" || v2 => Ok(*ready),
        _ => bail!("Unsupported task admission response"),
    }
}

// A freeze can race the last authorize/stage/publish after a ready inspect.
// Confirm the hold with a fresh read. Never retry or infer the outcome of
// that write, and do not keep a session from the 409 status alone.
fn studio_write_result(
    state: &Value,
    result: Result<Value>,
    inspect_hold: impl FnOnce() -> Result<bool>,
) -> Result<Option<Value>> {
    match result {
        Ok(reply) => Ok(Some(reply)),
        Err(error) => {
            if state["taskAdmission"] == "v2" && state["taskAdmissionReady"] == true
                && matches!(error.downcast_ref::<ureq::Error>(), Some(ureq::Error::StatusCode(409)))
                && inspect_hold()? {
                return Ok(None);
            }
            Err(error)
        }
    }
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub(super) fn sync(
    engine: Engine,
    rt: tokio::runtime::Handle,
    mut inspected: impl FnMut(&Value, Option<DispatchProof>) -> Result<()>,
) -> Result<()> {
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
    let state = registration::inspect(target, |request| {
        session()?;
        call_text(&token, &path, Some(request))
    })?;
    ensure!(state["projectId"] == p);
    session()?;
    // The session host serializes enrollment with explicit unlink. Check
    // here even if another desktop owns the legacy summary or we are held.
    let proof = task_proof(&me, &p, target, &state, &token.id);
    let settle_only = proof.as_ref().is_some_and(|p| p.durable && !p.starts);
    inspected(&state, proof)?;
    // A held incumbent can report results without publishing a new heartbeat.
    // Only an already confirmed in-memory adapter can use this proof. A normal
    // expired lease (no explicit hold) must re-establish its Studio writer.
    if settle_only { return session(); }
    // The old compact summary has a single writer. The complete Companion
    // protocol uses independent feed IDs, receipts and leases on each Mac.
    // Never publish over that writer or consume its outstanding request.
    if state["online"] == true && state["current"] != true {
        session()?;
        return Ok(());
    }
    let mut write=|body:Value| -> Result<Option<Value>> {
        session()?;
        studio_write_result(&state,call(&token,&path,Some(body)),|| {
            session()?;
            let held=call(&token,&path,Some(inspect_request(target)))?;
            session()?;
            let Some(proof)=task_proof(&me,&p,target,&held,&token.id)
                .filter(|proof|proof.draining) else {return Ok(false)};
            inspected(&held,Some(proof))?;
            Ok(true)
        })
    };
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
                let asked=Clock::now();
                let Some(auth)=write(json!({"op":"authorize","target":target,
                    "revision":state["revision"],"ids":ids}))? else {return session()};
                ensure!(auth["projectId"]==p && auth["target"]==target && auth["revision"]==state["revision"]);
                let commands=auth["commands"].as_array().context("invalid commands")?;
                if !commands.is_empty() {
                    let clock=auth["serverTime"].as_u64().context("server time")?;
                    let until=auth["authorizedUntil"].as_u64().context("authorization expiry")?;
                    // Include request transit time. A slow response cannot extend authority.
                    grant_deadline=Some((asked, control_window(clock,until)?));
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
            session()?;
            ensure!(!studio_core::config::account_migration_held(root));
            let local = if req["scoped"]==true {
                ensure!(req["writer"]==target);
                let hash=Sha256::digest(format!("studio-v2/{a}/{p}/{target}/{id}").as_bytes());
                Uuid::from_slice(&hash[..16])?.to_string()
            } else {id.clone()};
            let ticket=format!("mags-desktop-run:{local}");
            if let Some((asked, ttl))=grant_deadline {
                if !Clock::now().within(asked, ttl) {break;}
            } else if req["expires"].as_i64().unwrap_or(0)<=studio_core::db::now_ms()/1000 { continue; }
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
                let Some(answer)=write(json!({"op":"stage","target":target,"runs":chunk}))? else {return session()};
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
    let Some(result)=write(body)? else {return session()};
    ensure!(result["current"] == true && result["projectId"] == p);
    if modern {
        ensure!(result["target"]==target && result["total"].as_u64()==Some(rows.len() as u64));
    }
    Ok(())
}
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub(super) fn sync(_: Engine, _: tokio::runtime::Handle,
    _: impl FnMut(&Value, Option<DispatchProof>) -> Result<()>) -> Result<()> {
    bail!("unsupported platform")
}
#[cfg(test)]
mod wake_tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn rejected_refresh_waits_for_a_new_credential_while_transient_failures_retry() {
        let mut cache = AccessCache::default();
        for saved in ["legacy", "native:rotated"] {
            let error = cache.renew(saved, || Err(ureq::Error::StatusCode(503).into())).unwrap_err();
            assert!(transient(&error));
            assert!(cache.rejected_refresh.is_none());
            let rejected = cache.renew(saved, || Err(SignInRequired.into())).unwrap_err();
            assert!(!transient(&rejected));
            let repeated = cache.renew(saved, || panic!("replayed rejected refresh")).unwrap_err();
            assert!(repeated.is::<SignInRequired>());
            let stale = fixture(saved, "stale", 10_300);
            assert!(cache.reuse(saved, &stale, 3, base()).is_none());
            let replacement = fixture("replacement", "fresh", 10_300);
            assert!(cache.reuse("replacement", &replacement, 3, base()).is_some());
        }
        let fresh = cache.renew("new-session", || Ok(json!({"expires_in": 3600}))).unwrap();
        assert_eq!(fresh["expires_in"], 3600);
        assert!(cache.rejected_refresh.is_none());
    }

    #[test]
    fn task_admission_requires_primary_workspace_live_on_current_desktop() {
        let me=json!({"projects":[{"projectId":"p","status":"READY","workspace":"test-project"}]});
        let head=json!({"projectId":"p","target":"d","online":true,"current":true});
        let check=|m:&Value,s:&Value|task_proof(m,"p","d",s,&LeaseId::new("sample",3));
        assert_eq!(check(&me,&head).unwrap().scope,"2e77a9966ece9e52caa649429af55edc03aca330");
        for ready in [false,true] {
            let mut v2=head.clone();
            v2["taskAdmission"]=json!("v2");
            v2["taskAdmissionReady"]=json!(ready);
            let proof=check(&me,&v2).unwrap();
            assert!(proof.durable);
            assert_eq!(proof.starts,ready);
            v2["online"]=json!(false);
            assert!(check(&me,&v2).is_none());
        }
        for (field,value) in [("target",json!("other")),("projectId",json!("q")),
            ("online",json!(false)),("current",json!(false))] {
            let mut other=head.clone();
            other[field]=value;
            assert!(check(&me,&other).is_none());
        }
        let mut invalid=me.clone();
        invalid["projects"][0]["workspace"]=json!("../other");
        assert!(check(&invalid,&head).is_none());
        let duplicated=json!({"projects":[me["projects"][0],me["projects"][0]]});
        assert!(check(&duplicated,&head).is_none());
    }

    #[test]
    fn task_admission_settlement_after_lease_expiry_requires_explicit_current_hold() {
        let me=json!({"projects":[{"projectId":"p","status":"READY","workspace":"workspace"}]});
        let state=json!({"projectId":"p","target":"d","online":false,"current":true,
            "taskAdmission":"v2","taskAdmissionReady":false,"taskAdmissionDraining":true});
        let check=|s:&Value|task_proof(&me,"p","d",s,&LeaseId::new("sample",3));
        for online in [true,false] {
            let mut view=state.clone();
            view["online"]=json!(online);
            assert!(!task_authority(&view,true,true,|d|{assert!(d);Ok(())}).unwrap());
            let proof=check(&view).unwrap();
            assert!(proof.durable && proof.draining && !proof.starts);
            assert_eq!(proof.target,"d");
        }
        for (key,value) in [("taskAdmission",json!("v1")),("taskAdmissionReady",json!(true)),
                ("taskAdmissionDraining",json!("yes")),("taskAdmissionDraining",json!(false)),
                ("online",json!(null)),("current",json!(false)),("reason",json!("repository-changed"))] {
            let mut bad=state.clone();
            bad[key]=value;
            assert!(task_authority(&bad,true,true,|_|Ok(())).is_err());
            assert!(check(&bad).is_none());
        }
        let mut inactive=state.clone();
        inactive.as_object_mut().unwrap().remove("taskAdmissionDraining");
        assert!(check(&inactive).is_none());
        for key in ["target","projectId"] {
            let mut bad=state.clone();
            bad[key]=json!("other");
            assert!(check(&bad).is_none());
        }
    }

    #[test]
    fn task_admission_racing_hold_is_checked_once_without_replaying_publish() {
        let ready=json!({"taskAdmission":"v2","taskAdmissionReady":true});
        let conflict=||Err(ureq::Error::StatusCode(409).into());
        let probes=Cell::new(0);
        assert!(studio_write_result(&ready,conflict(),||{
            probes.set(probes.get()+1);Ok(true)
        }).unwrap().is_none());
        assert_eq!(probes.get(),1);
        assert!(studio_write_result(&ready,conflict(),||Ok(false)).is_err());
        assert!(studio_write_result(&ready,conflict(),||bail!("unverified")).is_err());
        for old in [json!({}),json!({"taskAdmission":"v1","taskAdmissionReady":true}),
                json!({"taskAdmission":"v2","taskAdmissionReady":false})] {
            assert!(studio_write_result(&old,conflict(),||panic!("unexpected probe")).is_err());
        }
        for code in [401,403,429,500] {
            assert!(studio_write_result(&ready,Err(ureq::Error::StatusCode(code).into()),
                ||panic!("unexpected probe")).is_err());
        }
        assert_eq!(studio_write_result(&ready,Ok(json!({"ok":true})),||panic!("unexpected probe"))
            .unwrap(),Some(json!({"ok":true})));
    }

    #[test]
    fn integer_second_control_grants_do_not_claim_partial_final_second() {
        let t=base();
        assert!(!t.within(t,control_window(100,101).unwrap()));
        let ttl=control_window(100,120).unwrap();
        assert!(advance(t,18,18).within(t,ttl));
        assert!(!advance(t,19,19).within(t,ttl));
        assert!(control_window(100,100).is_err());
        assert!(control_window(100,121).is_err());
    }

    #[test]
    fn task_admission_enrolls_before_readiness_and_never_downgrades_on_omission() {
        assert_eq!(inspect_request("d"),json!({"op":"inspect","target":"d",
            "taskAdmission":"v1","taskAdmissionV2":true}));
        assert!(!task_authority(&json!({}),false,false,|_|panic!("legacy enrollment")).unwrap());
        for ready in [false,true] {
            for durable in [false,true] {
                let version=if durable{"v2"}else{"v1"};
                let reply=json!({"taskAdmission":version,"taskAdmissionReady":ready});
                let pinned=Cell::new(None);
                assert_eq!(task_authority(&reply,false,false,|v|{pinned.set(Some(v));Ok(())}).unwrap(),ready);
                assert_eq!(pinned.get(),Some(durable));
                assert!(task_authority(&reply,true,false,|_|bail!("binding changed")).is_err());
                assert_eq!(task_authority(&reply,true,true,|v|{assert!(v);Ok(())}).is_ok(),durable);
            }
        }
        assert!(!task_authority(&json!({}),true,false,|d|{assert!(!d);Ok(())}).unwrap());
        assert!(task_authority(&json!({}),true,true,|d|{assert!(d);Ok(())}).is_err());
        for invalid in [json!({"taskAdmission":"v3","taskAdmissionReady":true}),
            json!({"taskAdmission":"v1"}),json!({"taskAdmissionReady":true}),
            json!({"taskAdmission":"v2","taskAdmissionReady":"true"}),
            json!({"taskAdmission":"v1","taskAdmissionReady":1}),json!({"taskAdmission":null})] {
            let pinned=Cell::new(None);
            assert!(task_authority(&invalid,false,false,|d|{pinned.set(Some(d));Ok(())}).is_err());
            assert_eq!(pinned.get(),Some(invalid["taskAdmission"]=="v2"));
        }
    }

    fn base() -> Clock {
        Clock { wall: Duration::from_secs(10_000), monotonic: Instant::now() }
    }

    fn advance(start: Clock, wall: u64, mono: u64) -> Clock {
        Clock {
            wall: start.wall + Duration::from_secs(wall),
            monotonic: start.monotonic + Duration::from_secs(mono),
        }
    }

    fn fixture(refresh: &str, name: &str, until: u64) -> String {
        let body = B64.encode(br#"{"iat":10000,"exp":13600}"#);
        serde_json::to_string(&(format!("test.{body}.{name}"), fingerprint(refresh), until)).unwrap()
    }

    fn cached() -> (AccessCache, AccessGrant, String) {
        let raw = fixture("fixture", "old", 10_300);
        let mut cache = AccessCache::default();
        let grant = cache.reuse("fixture", &raw, 3, base()).unwrap();
        (cache, grant, raw)
    }

    #[test]
    fn either_clock_expires_access_and_the_same_shared_lease_stays_blocked() {
        for (wall, mono) in [(300, 1), (1, 300), (301, 301)] {
            let (mut cache, grant, raw) = cached();
            let start = grant.observed;
            assert!(grant.valid(advance(start, 299, 299)));
            assert!(cache.reuse("fixture", &raw, 3, advance(start, wall, mono)).is_none());
            assert!(cache.reuse("fixture", &raw, 3, advance(start, 5, 5)).is_none());
            assert!(cache.live.is_none());
        }
    }

    #[test]
    fn backward_clock_rejects_an_existing_lease_and_a_rolled_back_new_process() {
        let (mut cache, grant, raw) = cached();
        let start = grant.observed;
        assert!(cache.reuse("fixture", &raw, 3, advance(start, 100, 100)).is_some());
        assert!(cache.reuse("fixture", &raw, 3, advance(start, 85, 101)).is_none());
        let rolled = Clock { wall: start.wall - Duration::from_secs(76), ..start };
        assert!(AccessCache::default().reuse("fixture", &raw, 3, rolled).is_none());
        assert!(!rolled.within(start, Duration::from_secs(20)));
        assert!(!advance(start, 20, 1).within(start, Duration::from_secs(20)));
    }

    #[test]
    fn cross_host_lease_needs_refresh_binding_and_jwt_cannot_extend_expiry() {
        let (_, grant, raw) = cached();
        let start = grant.observed;
        assert!(AccessCache::default().reuse("different", &raw, 3, start).is_none());
        let mut other = AccessCache::default();
        let imported = other.reuse("fixture", &raw, 3, advance(start, 290, 0)).unwrap();
        assert_eq!(imported.ttl, Duration::from_secs(10));
        assert!(!imported.valid(advance(start, 300, 1)));
        assert_eq!(access_ttl(&grant.token, 11_000, start), Some(Duration::from_secs(1000)));
        assert_eq!(access_ttl(&grant.token, 98_000, start), Some(Duration::from_secs(3525)));
        assert_eq!(access_ttl("invalid", 10_300, start), None);
    }

    #[test]
    fn exact_401_discards_only_access_and_next_probe_requires_refresh() {
        let (mut cache, grant, raw) = cached();
        let persisted = Cell::new(true);
        let sends = Cell::new(0);
        let rejection = call_once(&grant, grant.observed, 3, || {
            sends.set(sends.get()+1);
            Err::<(),_>(ureq::Error::StatusCode(401))
        }, |id| {
            cache.reject(id);
            clear_if_rejected(id, 3, "fixture", Some(&raw), || {
                persisted.set(false);
                Ok(())
            })
        }).unwrap_err();
        assert!(transient(&rejection));
        assert_eq!(sends.get(), 1);
        assert!(!persisted.get());
        assert!(cache.reuse("fixture", &raw, 3, grant.observed).is_none());
        let next = fixture("fixture", "renewed", 10_301);
        assert!(cache.reuse("fixture", &next, 3, grant.observed).is_some());
    }

    #[test]
    fn delayed_rejection_cannot_clear_a_new_lease_refresh_or_login() {
        let (mut cache, old, raw) = cached();
        let renewed = fixture("fixture", "new", 10_300);
        let newer = cache.reuse("fixture", &renewed, 3, old.observed).unwrap();
        cache.reject(&old.id);
        assert!(cache.live.as_ref().is_some_and(|(g, _)| g.id == newer.id));
        for (generation, saved, shared) in [
            (3, "fixture", Some(renewed.as_str())),
            (3, "changed", Some(raw.as_str())),
            (4, "fixture", Some(raw.as_str())),
            (3, "fixture", None),
            (3, "fixture", Some("malformed")),
        ] {
            assert!(!clear_if_rejected(&old.id, generation, saved, shared, || panic!("newer grant")).unwrap());
        }
        assert!(call_once::<()>(&old, old.observed, 4, || panic!("session changed"), |_| panic!("new session")).is_err());
    }

    #[test]
    fn ambiguous_response_and_fresh_rejection_never_replay_a_mutation() {
        let (_cache, mut grant, _) = cached();
        grant.cached = false;
        for (status, retryable) in [(401,false), (403,false), (408,true), (409,false), (429,true), (503,true)] {
            let mut attempts = 0;
            let mut rejected = false;
            let error = call_once(&grant, grant.observed, 3, || {
                attempts += 1;
                Err::<(),_>(ureq::Error::StatusCode(status))
            }, |_| {
                rejected = true;
                Ok(true)
            }).unwrap_err();
            assert_eq!(attempts, 1);
            assert_eq!(rejected, status == 401);
            assert_eq!(transient(&error), retryable);
        }
        let lost = call_once(&grant, grant.observed, 3,
            || Err::<(),_>(ureq::Error::Io(std::io::ErrorKind::ConnectionReset.into())),
            |_| panic!("ambiguous result")).unwrap_err();
        assert!(transient(&lost));
        assert!(transient(&anyhow::Error::new(ProbeAgain::Busy)));
        assert!(!transient(&anyhow::anyhow!("signed out")));
        assert!(!transient(&anyhow::anyhow!("HTTP 503")));
        let expired = call_once::<()>(&grant, advance(grant.observed, 500, 0), 3,
            || panic!("expired access"), |_| Ok(true)).unwrap_err();
        assert!(transient(&expired));
    }

    #[test]
    fn wake_during_renewal_keeps_rotated_refresh_without_reusing_late_access() {
        let (_, grant, raw) = cached();
        let now = advance(grant.observed, 301, 1);
        let ttl = renewed_ttl(&grant.token, 10_300, grant.observed, now);
        assert!(transient(ttl.as_ref().unwrap_err()));
        let saved = serde_json::to_vec(&("rotated", ttl.is_ok().then_some(&raw))).unwrap();
        let restored: (String, Option<String>) = serde_json::from_slice(&saved).unwrap();
        assert_eq!(restored, ("rotated".into(), None));
        assert!(!transient(&renewed_ttl("invalid", 10_300, grant.observed, grant.observed).unwrap_err()));
    }

    #[test]
    fn automatic_overview_only_uses_gets() {
        let mut paths = Vec::new();
        let (_me, owner, github) = account_summary(false, |path, body| {
            assert!(body.is_none());
            paths.push(path.to_owned());
            Ok(match path {
                "me" => json!({"accountId":"fixture"}),
                "github" => json!({"connected":true,"login":"test-login"}),
                _ => panic!("Unexpected route"),
            })
        }).unwrap();
        assert_eq!(paths, ["me", "github"]);
        assert_eq!(owner, "fixture");
        assert_eq!(github.as_deref(), Some("test-login"));
    }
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
        Some(inspect_request(target)));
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
        let start = Clock::now();
        loop {
            let receipt = &reply["request"];
            ensure!(receipt["id"] == ticket && Clock::now().within(start, Duration::from_secs(65)));
            if receipt["state"] == "started" { break; }
            ensure!(receipt["state"] == "waiting");
            std::thread::sleep(Duration::from_secs(2));
            ensure!(epoch()==session_epoch);
            let mut inspect=inspect_request(target);
            inspect["requestId"]=json!(ticket);
            reply=call(&token,&format!("projects/{}/studio",other.project),Some(inspect))?;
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
