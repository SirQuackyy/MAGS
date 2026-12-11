//! Codex app-server v2 wire types used by the studio.
//!
//! These mirror the official `codex-app-server-protocol` crate from
//! `github.com/openai/codex` at tag `rust-v0.177.0`
//! (`codex-rs/app-server-protocol/src/protocol/{v1,v2}`). We mirror instead of
//! depending on that crate because it pulls in the whole Codex runtime graph
//! (patched `tokio-tungstenite`, `sqlx`/`libsqlite3-sys`) which collides with
//! `rusqlite`'s native SQLite link. Only the subset the studio uses is typed;
//! everything else is carried as `serde_json::Value` so unknown fields and
//! future variants never break deserialization.
//!
//! Transport: newline-delimited JSON-RPC 2.0 over stdio **without** the
//! `"jsonrpc"` member (the app-server omits it).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

// ---------------------------------------------------------------------------
// Envelope (rpc.rs)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RequestId {
    String(String),
    Integer(i64),
}

impl std::fmt::Display for RequestId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RequestId::String(s) => f.write_str(s),
            RequestId::Integer(i) => write!(f, "{i}"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonRpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// One line on the wire, classified.
#[derive(Debug, Clone)]
pub enum Incoming {
    /// Server → client request (approvals, user input, ...). Must be answered.
    Request { id: RequestId, method: String, params: Value },
    Notification { method: String, params: Value },
    Response { id: RequestId, result: Value },
    Error { id: RequestId, error: JsonRpcError },
}

impl Incoming {
    pub fn parse(line: &str) -> Result<Self, serde_json::Error> {
        let v: Value = serde_json::from_str(line)?;
        let id = v.get("id").cloned();
        let method = v.get("method").and_then(Value::as_str).map(str::to_owned);
        let params = v.get("params").cloned().unwrap_or(Value::Null);
        Ok(match (id, method) {
            (Some(id), Some(method)) => Incoming::Request {
                id: serde_json::from_value(id)?,
                method,
                params,
            },
            (None, Some(method)) => Incoming::Notification { method, params },
            (Some(id), None) => {
                if let Some(err) = v.get("error") {
                    Incoming::Error {
                        id: serde_json::from_value(id)?,
                        error: serde_json::from_value(err.clone())?,
                    }
                } else {
                    Incoming::Response {
                        id: serde_json::from_value(id)?,
                        result: v.get("result").cloned().unwrap_or(Value::Null),
                    }
                }
            }
            (None, None) => {
                return Err(serde::de::Error::custom("neither id nor method present"))
            }
        })
    }
}

pub fn encode_request(id: &RequestId, method: &str, params: &Value) -> String {
    serde_json::json!({ "id": id, "method": method, "params": params }).to_string()
}

pub fn encode_notification(method: &str, params: Option<&Value>) -> String {
    match params {
        Some(p) => serde_json::json!({ "method": method, "params": p }).to_string(),
        None => serde_json::json!({ "method": method }).to_string(),
    }
}

pub fn encode_response(id: &RequestId, result: &Value) -> String {
    serde_json::json!({ "id": id, "result": result }).to_string()
}

// ---------------------------------------------------------------------------
// Method names (common.rs)
// ---------------------------------------------------------------------------

pub mod method {
    pub const INITIALIZE: &str = "initialize";
    pub const INITIALIZED: &str = "initialized";
    pub const THREAD_START: &str = "thread/start";
    pub const THREAD_RESUME: &str = "thread/resume";
    pub const THREAD_FORK: &str = "thread/fork";
    pub const THREAD_REVERT: &str = "thread/revert";
    pub const THREAD_COMPACT_START: &str = "thread/compact/start";
    pub const TURN_START: &str = "turn/start";
    pub const TURN_STEER: &str = "turn/steer";
    pub const TURN_INTERRUPT: &str = "turn/interrupt";
    pub const ACCOUNT_READ: &str = "account/read";
    pub const ACCOUNT_RATE_LIMITS_READ: &str = "account/rateLimits/read";
    pub const ACCOUNT_LOGIN_START: &str = "account/login/start";
    pub const ACCOUNT_LOGIN_CANCEL: &str = "account/login/cancel";
    pub const ACCOUNT_LOGIN_COMPLETED: &str = "account/login/completed";
    pub const ACCOUNT_UPDATED: &str = "account/updated";
    pub const WINDOWS_SANDBOX_READINESS: &str = "windowsSandbox/readiness";
    pub const WINDOWS_SANDBOX_SETUP_START: &str = "windowsSandbox/setupStart";
    pub const WINDOWS_SANDBOX_SETUP_COMPLETED: &str = "windowsSandbox/setupCompleted";
    pub const MODEL_LIST: &str = "model/list";
    pub const SKILLS_LIST: &str = "skills/list";
    pub const SKILLS_EXTRA_ROOTS_SET: &str = "skills/extraRoots/set";

    // notifications
    pub const ERROR: &str = "error";
    pub const THREAD_STARTED: &str = "thread/started";
    pub const THREAD_TOKEN_USAGE_UPDATED: &str = "thread/tokenUsage/updated";
    pub const THREAD_COMPACTED: &str = "thread/compacted";
    pub const TURN_STARTED: &str = "turn/started";
    pub const TURN_COMPLETED: &str = "turn/completed";
    pub const TURN_DIFF_UPDATED: &str = "turn/diff/updated";
    pub const TURN_PLAN_UPDATED: &str = "turn/plan/updated";
    pub const ITEM_STARTED: &str = "item/started";
    pub const ITEM_COMPLETED: &str = "item/completed";
    pub const AGENT_MESSAGE_DELTA: &str = "item/agentMessage/delta";
    pub const COMMAND_OUTPUT_DELTA: &str = "item/commandExecution/outputDelta";
    pub const MCP_TOOL_CALL_PROGRESS: &str = "item/mcpToolCall/progress";
    pub const REASONING_SUMMARY_DELTA: &str = "item/reasoning/summaryTextDelta";
    pub const ACCOUNT_RATE_LIMITS_UPDATED: &str = "account/rateLimits/updated";
    pub const WARNING: &str = "warning";

    // server → client requests
    pub const COMMAND_APPROVAL: &str = "item/commandExecution/requestApproval";
    pub const FILE_CHANGE_APPROVAL: &str = "item/fileChange/requestApproval";
    pub const PERMISSIONS_APPROVAL: &str = "item/permissions/requestApproval";
    pub const TOOL_REQUEST_USER_INPUT: &str = "item/tool/requestUserInput";
    pub const MCP_ELICITATION: &str = "mcpServer/elicitation/request";
}

// ---------------------------------------------------------------------------
// initialize (v1.rs)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientInfo {
    pub name: String,
    pub title: Option<String>,
    pub version: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeCapabilities {
    #[serde(default)]
    pub experimental_api: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeParams {
    pub client_info: ClientInfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<InitializeCapabilities>,
}

// ---------------------------------------------------------------------------
// Shared enums (v2/shared.rs)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AskForApproval {
    #[serde(rename = "untrusted")]
    UnlessTrusted,
    OnRequest,
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SandboxMode {
    ReadOnly,
    WorkspaceWrite,
    DangerFullAccess,
}

/// `CodexErrorInfo` — externally tagged, camelCase. Unknown variants map to
/// [`CodexErrorInfo::Other`] via the custom deserializer below.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodexErrorInfo {
    ContextWindowExceeded,
    SessionBudgetExceeded,
    UsageLimitExceeded,
    RateLimitExceeded,
    ServerOverloaded,
    HttpConnectionFailed { http_status_code: Option<u16> },
    ResponseStreamConnectionFailed { http_status_code: Option<u16> },
    ResponseStreamDisconnected { http_status_code: Option<u16> },
    ResponseTooManyFailedAttempts { http_status_code: Option<u16> },
    InternalServerError,
    Unauthorized,
    BadRequest,
    SandboxError,
    Other(String),
}

impl CodexErrorInfo {
    pub fn is_rate_limit(&self) -> bool {
        matches!(
            self,
            CodexErrorInfo::UsageLimitExceeded
                | CodexErrorInfo::RateLimitExceeded
                | CodexErrorInfo::SessionBudgetExceeded
        ) || matches!(
            self,
            CodexErrorInfo::HttpConnectionFailed { http_status_code: Some(429) }
                | CodexErrorInfo::ResponseTooManyFailedAttempts { http_status_code: Some(429) }
        )
    }

    pub fn is_transient(&self) -> bool {
        matches!(
            self,
            CodexErrorInfo::ServerOverloaded
                | CodexErrorInfo::InternalServerError
                | CodexErrorInfo::HttpConnectionFailed { .. }
                | CodexErrorInfo::ResponseStreamConnectionFailed { .. }
                | CodexErrorInfo::ResponseStreamDisconnected { .. }
        )
    }
}

impl<'de> Deserialize<'de> for CodexErrorInfo {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        let status = |inner: &Value| {
            inner
                .get("httpStatusCode")
                .and_then(Value::as_u64)
                .map(|c| c as u16)
        };
        Ok(match &v {
            Value::String(s) => match s.as_str() {
                "contextWindowExceeded" => Self::ContextWindowExceeded,
                "sessionBudgetExceeded" => Self::SessionBudgetExceeded,
                "usageLimitExceeded" => Self::UsageLimitExceeded,
                "rateLimitExceeded" => Self::RateLimitExceeded,
                "serverOverloaded" => Self::ServerOverloaded,
                "internalServerError" => Self::InternalServerError,
                "unauthorized" => Self::Unauthorized,
                "badRequest" => Self::BadRequest,
                "sandboxError" => Self::SandboxError,
                other => Self::Other(other.to_owned()),
            },
            Value::Object(map) if map.len() == 1 => {
                let (k, inner) = map.iter().next().expect("len 1");
                let code = status(inner);
                match k.as_str() {
                    "httpConnectionFailed" => Self::HttpConnectionFailed { http_status_code: code },
                    "responseStreamConnectionFailed" => {
                        Self::ResponseStreamConnectionFailed { http_status_code: code }
                    }
                    "responseStreamDisconnected" => {
                        Self::ResponseStreamDisconnected { http_status_code: code }
                    }
                    "responseTooManyFailedAttempts" => {
                        Self::ResponseTooManyFailedAttempts { http_status_code: code }
                    }
                    other => Self::Other(other.to_owned()),
                }
            }
            other => Self::Other(other.to_string()),
        })
    }
}

impl Serialize for CodexErrorInfo {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let tagged = |k: &str, c: &Option<u16>| serde_json::json!({ k: { "httpStatusCode": c } });
        let v = match self {
            Self::ContextWindowExceeded => Value::from("contextWindowExceeded"),
            Self::SessionBudgetExceeded => Value::from("sessionBudgetExceeded"),
            Self::UsageLimitExceeded => Value::from("usageLimitExceeded"),
            Self::RateLimitExceeded => Value::from("rateLimitExceeded"),
            Self::ServerOverloaded => Value::from("serverOverloaded"),
            Self::InternalServerError => Value::from("internalServerError"),
            Self::Unauthorized => Value::from("unauthorized"),
            Self::BadRequest => Value::from("badRequest"),
            Self::SandboxError => Value::from("sandboxError"),
            Self::HttpConnectionFailed { http_status_code } => {
                tagged("httpConnectionFailed", http_status_code)
            }
            Self::ResponseStreamConnectionFailed { http_status_code } => {
                tagged("responseStreamConnectionFailed", http_status_code)
            }
            Self::ResponseStreamDisconnected { http_status_code } => {
                tagged("responseStreamDisconnected", http_status_code)
            }
            Self::ResponseTooManyFailedAttempts { http_status_code } => {
                tagged("responseTooManyFailedAttempts", http_status_code)
            }
            Self::Other(o) => Value::from(o.as_str()),
        };
        v.serialize(s)
    }
}

// ---------------------------------------------------------------------------
// Threads & turns (v2/thread.rs, v2/turn.rs, v2/thread_data.rs)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadStartParams {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval_policy: Option<AskForApproval>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<SandboxMode>,
    /// Dotted-path config overrides, e.g. `mcp_servers.gamedev-studio.env.STUDIO_AGENT_ROLE`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config: Option<HashMap<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_instructions: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub developer_instructions: Option<String>,
    /// Configured provider id for this thread (the studio's local server: `studio-local`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_provider: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRef {
    pub id: String,
    #[serde(flatten)]
    pub rest: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadStartResponse {
    pub thread: ThreadRef,
    pub model: String,
    #[serde(default)]
    pub model_provider: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadResumeParams {
    pub thread_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadRevertParams {
    pub thread_id: String,
    /// Turn excluded from the replacement history, together with every later turn.
    pub before_turn_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadCompactStartParams {
    pub thread_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum UserInput {
    Text {
        text: String,
        #[serde(default)]
        text_elements: Vec<Value>,
    },
    LocalImage {
        path: std::path::PathBuf,
    },
    /// Explicit skill invocation (`SkillUserInput`): Codex loads `path` (a SKILL.md) for this turn.
    Skill {
        name: String,
        path: std::path::PathBuf,
    },
}

impl UserInput {
    pub fn text(t: impl Into<String>) -> Self {
        UserInput::Text { text: t.into(), text_elements: vec![] }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnStartParams {
    pub thread_id: String,
    pub input: Vec<UserInput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<std::path::PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval_policy: Option<AskForApproval>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// JSON Schema constraining the final assistant message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnSteerParams {
    pub thread_id: String,
    pub input: Vec<UserInput>,
    /// Required by the app-server: the turn being steered.
    pub expected_turn_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnInterruptParams {
    pub thread_id: String,
    pub turn_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TurnStatus {
    Completed,
    Interrupted,
    Failed,
    InProgress,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnError {
    pub message: String,
    #[serde(default)]
    pub codex_error_info: Option<CodexErrorInfo>,
    #[serde(default)]
    pub additional_details: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Turn {
    pub id: String,
    #[serde(default)]
    pub items: Vec<Value>,
    pub status: TurnStatus,
    #[serde(default)]
    pub error: Option<TurnError>,
    #[serde(default)]
    pub duration_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnStartResponse {
    pub turn: Turn,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TurnNotification {
    pub thread_id: String,
    pub turn: Turn,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorNotification {
    pub error: TurnError,
    pub will_retry: bool,
    pub thread_id: String,
    pub turn_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsageBreakdown {
    pub total_tokens: i64,
    pub input_tokens: i64,
    pub cached_input_tokens: i64,
    pub output_tokens: i64,
    #[serde(default)]
    pub reasoning_output_tokens: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadTokenUsage {
    pub total: TokenUsageBreakdown,
    pub last: TokenUsageBreakdown,
    #[serde(default)]
    pub model_context_window: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadTokenUsageUpdatedNotification {
    pub thread_id: String,
    pub turn_id: String,
    pub token_usage: ThreadTokenUsage,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentMessageDeltaNotification {
    pub thread_id: String,
    pub turn_id: String,
    pub item_id: String,
    pub delta: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemNotification {
    pub item: Value,
    pub thread_id: String,
    pub turn_id: String,
}

/// Lightweight typed view over a `ThreadItem` JSON value
/// (`{"type": "...", "id": ..., ...}` — internally tagged, camelCase).
#[derive(Debug, Clone, PartialEq)]
pub enum ItemView {
    AgentMessage { id: String, text: String },
    CommandExecution { id: String, command: String, aggregated_output: String, exit_code: Option<i64> },
    FileChange { id: String, paths: Vec<String> },
    McpToolCall { id: String, server: String, tool: String, status: String },
    Reasoning { id: String },
    Other { kind: String, id: String },
}

impl ItemView {
    pub fn from_value(v: &Value) -> Self {
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_owned();
        let id = s("id");
        match v.get("type").and_then(Value::as_str).unwrap_or_default() {
            "agentMessage" => ItemView::AgentMessage { id, text: s("text") },
            "commandExecution" => ItemView::CommandExecution {
                id,
                command: match v.get("command") {
                    Some(Value::String(c)) => c.clone(),
                    Some(Value::Array(a)) => a
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" "),
                    _ => String::new(),
                },
                aggregated_output: v.get("aggregatedOutput").or_else(|| v.get("aggregated_output")).and_then(Value::as_str).unwrap_or_default().to_owned(),
                exit_code: v.get("exitCode").or_else(|| v.get("exit_code")).and_then(Value::as_i64),
            },
            "fileChange" => ItemView::FileChange {
                id,
                paths: v
                    .get("changes")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .flat_map(|c| {
                                let mut out = vec![];
                                if let Some(p) = c.get("path").and_then(Value::as_str) {
                                    out.push(p.to_owned());
                                }
                                // PatchChangeKind::Update { move_path } serializes snake_case
                                if let Some(mp) = c
                                    .get("kind")
                                    .and_then(|k| k.get("move_path").or_else(|| k.get("movePath")))
                                    .and_then(Value::as_str)
                                {
                                    out.push(mp.to_owned());
                                }
                                out
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
            },
            "mcpToolCall" => ItemView::McpToolCall {
                id,
                server: s("server"),
                tool: s("tool"),
                status: v
                    .get("status")
                    .map(|x| x.as_str().map(str::to_owned).unwrap_or_else(|| x.to_string()))
                    .unwrap_or_default(),
            },
            "reasoning" => ItemView::Reasoning { id },
            other => ItemView::Other { kind: other.to_owned(), id },
        }
    }
}

/// Harness "no" for each server→client request type (shapes differ per method).
pub fn decline_response(method_name: &str) -> Value {
    match method_name {
        method::MCP_ELICITATION => serde_json::json!({ "action": "decline" }),
        method::PERMISSIONS_APPROVAL => serde_json::json!({ "permissions": {}, "scope": "turn" }),
        method::TOOL_REQUEST_USER_INPUT => serde_json::json!({ "answers": {} }),
        _ => serde_json::json!({ "decision": "decline" }),
    }
}

// ---------------------------------------------------------------------------
// Rate limits (v2/account.rs)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimitWindow {
    pub used_percent: i32,
    #[serde(default)]
    pub window_duration_mins: Option<i64>,
    /// Unix seconds.
    #[serde(default)]
    pub resets_at: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateLimitSnapshot {
    #[serde(default)]
    pub limit_id: Option<String>,
    #[serde(default)]
    pub limit_name: Option<String>,
    #[serde(default)]
    pub primary: Option<RateLimitWindow>,
    #[serde(default)]
    pub secondary: Option<RateLimitWindow>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountRateLimitsUpdatedNotification {
    pub rate_limits: RateLimitSnapshot,
}

// ---------------------------------------------------------------------------
// Account / login / Windows sandbox / models (v2/account.rs, windows_sandbox.rs, model.rs)
// ---------------------------------------------------------------------------

/// `account/read` → which login the app-server is using.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum AccountState {
    ChatGpt { email: Option<String>, plan: String },
    ApiKey,
    SignedOut,
    Other(String),
}

impl AccountState {
    pub fn from_value(v: &Value) -> Self {
        match v.get("account") {
            None | Some(Value::Null) => AccountState::SignedOut,
            Some(a) => match a.get("type").and_then(Value::as_str) {
                Some("chatgpt") => AccountState::ChatGpt {
                    email: a.get("email").and_then(Value::as_str).map(str::to_owned),
                    plan: a.get("planType").map(|p| p.as_str().map(str::to_owned).unwrap_or_else(|| p.to_string())).unwrap_or_default(),
                },
                Some("apiKey") => AccountState::ApiKey,
                Some(other) => AccountState::Other(other.to_owned()),
                None => AccountState::Other(a.to_string()),
            },
        }
    }
    pub fn is_subscription(&self) -> bool {
        matches!(self, AccountState::ChatGpt { .. })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatGptLogin {
    pub login_id: String,
    pub auth_url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WindowsSandboxReadiness {
    Ready,
    NotConfigured,
    UpdateRequired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WindowsSandboxSetupMode {
    Elevated,
    Unelevated,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub id: String,
    pub model: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub hidden: bool,
    /// `defaultReasoningEffort` (v2 `Model`).
    #[serde(default)]
    pub default_reasoning_effort: Option<String>,
    /// `supportedReasoningEfforts` — the only values `turn/start.effort` accepts for this model.
    #[serde(default)]
    pub supported_reasoning_efforts: Vec<ReasoningEffortOption>,
    #[serde(default)]
    pub is_default: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ReasoningEffortOption {
    pub reasoning_effort: String,
    #[serde(default)]
    pub description: String,
}

/// `thread/fork` (v2 `ThreadForkParams`): copy a thread's history through `last_turn_id`
/// (inclusive) into a new thread, optionally with a new cwd / model / per-thread config.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadForkParams {
    pub thread_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_turn_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval_policy: Option<AskForApproval>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<SandboxMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config: Option<HashMap<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub developer_instructions: Option<String>,
    /// Return only metadata (history stays server-side; we never need it in the client).
    pub exclude_turns: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_provider: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadForkResponse {
    pub thread: ThreadRef,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
}

// ---------------------------------------------------------------------------
// Approvals (v2 item/*/requestApproval)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandExecutionRequestApprovalParams {
    pub thread_id: String,
    pub turn_id: String,
    pub item_id: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChangeRequestApprovalParams {
    pub thread_id: String,
    pub turn_id: String,
    pub item_id: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub grant_root: Option<std::path::PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ApprovalDecision {
    Accept,
    AcceptForSession,
    Decline,
    Cancel,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalResponse {
    pub decision: ApprovalDecision,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_wire_lines() {
        let n = Incoming::parse(r#"{"method":"turn/started","params":{"threadId":"t","turn":{"id":"u","items":[],"status":"inProgress"}}}"#).unwrap();
        assert!(matches!(n, Incoming::Notification { ref method, .. } if method == "turn/started"));
        let r = Incoming::parse(r#"{"id":3,"result":{"ok":true}}"#).unwrap();
        assert!(matches!(r, Incoming::Response { id: RequestId::Integer(3), .. }));
        let e = Incoming::parse(r#"{"id":"a","error":{"code":-32600,"message":"bad"}}"#).unwrap();
        assert!(matches!(e, Incoming::Error { .. }));
        let q = Incoming::parse(r#"{"id":9,"method":"item/fileChange/requestApproval","params":{}}"#).unwrap();
        assert!(matches!(q, Incoming::Request { .. }));
    }

    #[test]
    fn codex_error_info_round_trip() {
        let e: TurnError = serde_json::from_str(
            r#"{"message":"limit","codexErrorInfo":"usageLimitExceeded"}"#,
        )
        .unwrap();
        assert!(e.codex_error_info.as_ref().unwrap().is_rate_limit());
        let e: TurnError = serde_json::from_str(
            r#"{"message":"x","codexErrorInfo":{"httpConnectionFailed":{"httpStatusCode":429}}}"#,
        )
        .unwrap();
        assert!(e.codex_error_info.unwrap().is_rate_limit());
        let e: TurnError =
            serde_json::from_str(r#"{"message":"x","codexErrorInfo":"brandNewThing"}"#).unwrap();
        assert_eq!(e.codex_error_info, Some(CodexErrorInfo::Other("brandNewThing".into())));
    }

    #[test]
    fn user_input_and_policies_serialize_like_upstream() {
        let s = serde_json::to_value(UserInput::text("hi")).unwrap();
        assert_eq!(s, serde_json::json!({"type":"text","text":"hi","text_elements":[]}));
        assert_eq!(serde_json::to_value(AskForApproval::UnlessTrusted).unwrap(), "untrusted");
        assert_eq!(serde_json::to_value(AskForApproval::OnRequest).unwrap(), "on-request");
        assert_eq!(serde_json::to_value(SandboxMode::WorkspaceWrite).unwrap(), "workspace-write");
    }

    #[test]
    fn account_states() {
        let v = serde_json::json!({"account":{"type":"chatgpt","email":"a@b.c","planType":"plus"},"requiresOpenaiAuth":true});
        assert_eq!(AccountState::from_value(&v), AccountState::ChatGpt { email: Some("a@b.c".into()), plan: "plus".into() });
        assert_eq!(AccountState::from_value(&serde_json::json!({"account":null,"requiresOpenaiAuth":true})), AccountState::SignedOut);
        let l: ChatGptLogin = serde_json::from_value(serde_json::json!({"type":"chatgpt","loginId":"x","authUrl":"https://auth.openai.com/..."})).unwrap();
        assert_eq!(l.login_id, "x");
        assert_eq!(serde_json::to_value(WindowsSandboxSetupMode::Unelevated).unwrap(), "unelevated");
    }

    #[test]
    fn item_view_extracts_file_paths() {
        let v = serde_json::json!({"type":"fileChange","id":"i1","status":"completed","changes":[
            {"path":"Assets/_Project/Scripts/A.cs","kind":{"type":"add"},"diff":""},
            {"path":"old.cs","kind":{"type":"update","move_path":"Assets/Scenes/Main.unity"},"diff":""}]});
        let ItemView::FileChange { paths, .. } = ItemView::from_value(&v) else { panic!() };
        assert_eq!(paths, vec!["Assets/_Project/Scripts/A.cs", "old.cs", "Assets/Scenes/Main.unity"]);
    }
}
