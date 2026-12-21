//! SQLite (WAL) persistence shared by the app and every `gamedev-studio-mcp`
//! process: ideas, DAG task state, retry counters, threads, checkpoints,
//! Tier-2 review items, pitches and telemetry.

mod lane;
pub(crate) mod publication;
mod pause;
pub(crate) mod durable;
pub(crate) mod registration;
mod phone_intake;
pub use phone_intake::{
    PhoneDesktopSession, PhonePlannerLaunch, PhonePlannerReservation, PhonePlanningDecision, PhonePlanningReply, PhoneWorkflowDelivery,
    PhoneWorkflowIdentity,
};
pub(crate) mod scheduler;
mod retry;
pub use retry::RetryReview;
mod phone_receipt;
mod review_revision;
pub(crate) use review_revision::worktree_has_revision;
mod resource_wait;
pub mod retained;
pub(crate) mod retry_branch;
pub use retry_branch::BranchRetry;
mod reconcile;
pub use reconcile::Reconciliation;
mod planning;
use crate::blueprint::{AssetKind, FeatureBlueprint, GateState};
use crate::dag::{TaskNode, TaskStatus};
use crate::roles::Role;
use crate::router::Classification;
use anyhow::{Context, Result};
use parking_lot::Mutex;
use rusqlite::{params, Connection, ErrorCode, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const STUDIO_DB_BUSY_TIMEOUT: Duration = Duration::from_secs(10);

pub fn now_ms() -> i64 {
    jiff::Timestamp::now().as_millisecond()
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS dispatch_journal_v2 (
 seq INTEGER PRIMARY KEY AUTOINCREMENT, nonce TEXT NOT NULL UNIQUE,
 idea TEXT NOT NULL, task TEXT NOT NULL, binding TEXT NOT NULL,
 previous TEXT NOT NULL, instance TEXT NOT NULL, phase TEXT NOT NULL
 CHECK(phase IN ('prepared','claimed','pending','acked','denied')),
 payload TEXT NOT NULL, checksum TEXT NOT NULL, rotation INTEGER NOT NULL DEFAULT 0
);
CREATE UNIQUE INDEX IF NOT EXISTS dispatch_one_child_v2
 ON dispatch_journal_v2(idea,task,previous) WHERE phase!='denied';
CREATE INDEX IF NOT EXISTS dispatch_head_v2
 ON dispatch_journal_v2(idea,task,seq DESC);
CREATE INDEX IF NOT EXISTS dispatch_open_v2
 ON dispatch_journal_v2(idea,task) WHERE phase NOT IN ('acked','denied');
CREATE INDEX IF NOT EXISTS dispatch_outbox_v2
 ON dispatch_journal_v2(binding,phase,rotation,seq);
CREATE TABLE IF NOT EXISTS ideas (
    id TEXT PRIMARY KEY, seq INTEGER NOT NULL, title TEXT NOT NULL, prompt TEXT NOT NULL,
    kind TEXT NOT NULL, gate TEXT NOT NULL, blueprint TEXT, constraints TEXT NOT NULL DEFAULT '[]',
    source TEXT, created_ms INTEGER NOT NULL, updated_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS tasks (
    idea_id TEXT NOT NULL, task_id TEXT NOT NULL, role TEXT NOT NULL, title TEXT NOT NULL,
    detail TEXT NOT NULL, deps TEXT NOT NULL, consumes TEXT NOT NULL, status TEXT NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0, retries INTEGER NOT NULL DEFAULT 0,
    thread_id TEXT, last_turn_id TEXT, summary TEXT, updated_ms INTEGER NOT NULL,
    PRIMARY KEY (idea_id, task_id)
);
CREATE TABLE IF NOT EXISTS resource_wait (
    idea_id TEXT NOT NULL, task_id TEXT NOT NULL, resource TEXT NOT NULL,
    failures INTEGER NOT NULL, ready_ms INTEGER NOT NULL, PRIMARY KEY (idea_id,task_id)
);
-- A pre-v2 executable opening this file still executes these triggers.
-- Never commit a bypass token. The claim transaction creates one after
-- checking its preparation, and this trigger consumes it on the transition.
CREATE TABLE IF NOT EXISTS dispatch_binding_v2 (
 singleton INTEGER PRIMARY KEY CHECK(singleton=1), binding TEXT NOT NULL,
 mode TEXT NOT NULL CHECK(mode IN ('strict','detached')), last_seq INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS dispatch_permit_v2 (
 singleton INTEGER PRIMARY KEY CHECK(singleton=1), nonce TEXT NOT NULL
);
CREATE TRIGGER IF NOT EXISTS durable_enroll_v2 AFTER INSERT ON meta
 WHEN NEW.key='mags-durable-dispatch-v2' BEGIN
 INSERT INTO dispatch_binding_v2 VALUES(1,NEW.value,'strict',0)
 ON CONFLICT(singleton) DO UPDATE SET binding=NEW.value,mode='strict',last_seq=0
 WHERE mode='detached';
END;
CREATE TRIGGER IF NOT EXISTS durable_rebind_v2 AFTER UPDATE OF key,value ON meta
 WHEN NEW.key='mags-durable-dispatch-v2' BEGIN
 INSERT INTO dispatch_binding_v2 VALUES(1,NEW.value,'strict',0)
 ON CONFLICT(singleton) DO UPDATE SET binding=NEW.value,mode='strict',last_seq=0
 WHERE mode='detached';
END;
CREATE VIEW IF NOT EXISTS dispatch_required_v2 AS SELECT (
 EXISTS(SELECT 1 FROM meta WHERE key='mags-durable-dispatch-v2')
 OR EXISTS(SELECT 1 FROM dispatch_binding_v2 WHERE mode='strict')
 OR (EXISTS(SELECT 1 FROM dispatch_journal_v2) AND NOT EXISTS(
    SELECT 1 FROM dispatch_binding_v2 WHERE mode='detached'
    AND last_seq=(SELECT max(seq) FROM dispatch_journal_v2)
    AND NOT EXISTS(SELECT 1 FROM dispatch_journal_v2 WHERE phase NOT IN ('acked','denied')))
 )) AS required;
CREATE TRIGGER IF NOT EXISTS durable_worker_insert_v2 BEFORE INSERT ON tasks
 WHEN NEW.status='running' AND (SELECT required FROM dispatch_required_v2)
 BEGIN SELECT RAISE(ABORT,'Fenced task start required'); END;
CREATE TRIGGER IF NOT EXISTS durable_worker_claim_v2 BEFORE UPDATE OF status ON tasks
 WHEN NEW.status='running' AND OLD.status!='running' AND (SELECT required FROM dispatch_required_v2)
 BEGIN
 SELECT CASE WHEN NOT EXISTS (
   SELECT 1 FROM dispatch_permit_v2 p JOIN dispatch_journal_v2 j ON j.nonce=p.nonce
   JOIN dispatch_binding_v2 b ON b.binding=j.binding AND b.mode='strict'
   WHERE j.idea=NEW.idea_id AND j.task=NEW.task_id AND j.phase='claimed'
   AND (SELECT COUNT(*) FROM meta WHERE key IN ('mags-authorized-dispatch-v1','mags-durable-dispatch-v2') AND value=b.binding)=2
 ) THEN RAISE(ABORT,'Fenced task start required') END;
 DELETE FROM dispatch_permit_v2;
END;
CREATE TRIGGER IF NOT EXISTS clear_worker_wait AFTER UPDATE OF status ON tasks
WHEN NEW.status IN ('done','failed','cancelled','awaiting-review')
BEGIN DELETE FROM resource_wait WHERE idea_id=NEW.idea_id AND task_id=NEW.task_id; END;
CREATE TABLE IF NOT EXISTS threads (
    thread_id TEXT PRIMARY KEY, idea_id TEXT, task_id TEXT, role TEXT NOT NULL, cwd TEXT NOT NULL,
    started_ms INTEGER NOT NULL, last_activity_ms INTEGER NOT NULL, total_tokens INTEGER NOT NULL DEFAULT 0,
    context_window INTEGER, compactions INTEGER NOT NULL DEFAULT 0, handoff_from TEXT, retired INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS checkpoints (
    id INTEGER PRIMARY KEY AUTOINCREMENT, idea_id TEXT NOT NULL, task_id TEXT NOT NULL, step INTEGER NOT NULL,
    label TEXT NOT NULL, worktree TEXT NOT NULL, ref_name TEXT NOT NULL, commit_oid TEXT NOT NULL,
    thread_id TEXT, next_turn_id TEXT, state TEXT NOT NULL, created_ms INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS checkpoint_history ON checkpoints(idea_id,task_id,step DESC);
CREATE TABLE IF NOT EXISTS review_items (
    id INTEGER PRIMARY KEY AUTOINCREMENT, idea_id TEXT NOT NULL, asset_id TEXT, kind TEXT NOT NULL,
    role TEXT NOT NULL, worktree TEXT NOT NULL, path TEXT NOT NULL, status TEXT NOT NULL,
    auto_report TEXT NOT NULL, auto_pass INTEGER NOT NULL, notes TEXT NOT NULL DEFAULT '',
    feedback TEXT, previews TEXT NOT NULL DEFAULT '[]', sha256 TEXT NOT NULL, destination TEXT,
    revision INTEGER NOT NULL DEFAULT 1, created_ms INTEGER NOT NULL, decided_ms INTEGER
);
CREATE INDEX IF NOT EXISTS review_status ON review_items(status);
CREATE INDEX IF NOT EXISTS review_series ON review_items(idea_id,role,worktree,path,revision);
CREATE TABLE IF NOT EXISTS review_revision_turns (
    worktree TEXT PRIMARY KEY,
    review_id INTEGER NOT NULL UNIQUE
);
CREATE TABLE IF NOT EXISTS pitches (
    id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT NOT NULL, body TEXT NOT NULL, cost TEXT NOT NULL,
    status TEXT NOT NULL, reason TEXT, promoted_idea TEXT, created_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS ideation_replies (
    id INTEGER PRIMARY KEY, thread_id TEXT NOT NULL, turn_id TEXT NOT NULL, reply TEXT NOT NULL,
    pitch_ids TEXT NOT NULL DEFAULT '[]', created_ms INTEGER NOT NULL, UNIQUE(thread_id,turn_id)
);
CREATE TABLE IF NOT EXISTS telemetry (
    id INTEGER PRIMARY KEY AUTOINCREMENT, ts_ms INTEGER NOT NULL, idea_id TEXT, task_id TEXT, role TEXT,
    kind TEXT NOT NULL, value REAL, data TEXT
);
CREATE INDEX IF NOT EXISTS telemetry_by_kind_time ON telemetry(kind,ts_ms,value);
CREATE TABLE IF NOT EXISTS progress (
    id INTEGER PRIMARY KEY AUTOINCREMENT, ts_ms INTEGER NOT NULL, role TEXT NOT NULL, idea_id TEXT,
    message TEXT NOT NULL, percent INTEGER
);
CREATE TABLE IF NOT EXISTS backlog (
    id INTEGER PRIMARY KEY AUTOINCREMENT, position INTEGER NOT NULL, prompt TEXT NOT NULL,
    labels TEXT NOT NULL DEFAULT '[]', refs TEXT NOT NULL DEFAULT '[]', priority INTEGER NOT NULL DEFAULT 3,
    status TEXT NOT NULL DEFAULT 'queued', idea_id TEXT, note TEXT, created_ms INTEGER NOT NULL,
    started_ms INTEGER, finished_ms INTEGER
);
CREATE TABLE IF NOT EXISTS token_usage (
    thread_id TEXT PRIMARY KEY, idea_id TEXT, task_id TEXT, role TEXT NOT NULL, updated_ms INTEGER NOT NULL,
    input INTEGER NOT NULL DEFAULT 0, cached_input INTEGER NOT NULL DEFAULT 0, output INTEGER NOT NULL DEFAULT 0,
    reasoning INTEGER NOT NULL DEFAULT 0, total INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS perf_runs (
    id INTEGER PRIMARY KEY AUTOINCREMENT, ts_ms INTEGER NOT NULL, idea_id TEXT, scene TEXT NOT NULL,
    frames INTEGER NOT NULL, p50_ms REAL, p95_ms REAL, p99_ms REAL, gc_alloc_bytes REAL, draw_calls REAL,
    pass INTEGER NOT NULL, alert TEXT
);
CREATE INDEX IF NOT EXISTS perf_runs_scene ON perf_runs(scene, id);
CREATE TABLE IF NOT EXISTS builds (
    id INTEGER PRIMARY KEY AUTOINCREMENT, ts_ms INTEGER NOT NULL, idea_id TEXT, target TEXT NOT NULL,
    output TEXT, size_bytes INTEGER, duration_s REAL NOT NULL, ok INTEGER NOT NULL, alert TEXT
);
CREATE INDEX IF NOT EXISTS builds_target ON builds(target, id);
CREATE TABLE IF NOT EXISTS token_ledger (
    id INTEGER PRIMARY KEY AUTOINCREMENT, ts_ms INTEGER NOT NULL, thread_id TEXT NOT NULL, idea_id TEXT, task_id TEXT,
    role TEXT NOT NULL, input INTEGER NOT NULL DEFAULT 0, cached_input INTEGER NOT NULL DEFAULT 0, output INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS token_ledger_ts ON token_ledger(ts_ms);
CREATE TABLE IF NOT EXISTS thread_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT, thread_id TEXT NOT NULL, turn_id TEXT, item_id TEXT,
    ts_ms INTEGER NOT NULL, kind TEXT NOT NULL, title TEXT NOT NULL, body TEXT NOT NULL DEFAULT '',
    status TEXT, duration_ms INTEGER, tokens INTEGER, truncated INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS thread_events_thread ON thread_events(thread_id, id);
CREATE UNIQUE INDEX IF NOT EXISTS thread_events_item ON thread_events(thread_id, item_id) WHERE item_id IS NOT NULL;
CREATE TABLE IF NOT EXISTS turn_commits (
    turn_id TEXT PRIMARY KEY, thread_id TEXT, worktree TEXT NOT NULL, commit_oid TEXT NOT NULL,
    ref_name TEXT NOT NULL, ts_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS device_perf (
    id INTEGER PRIMARY KEY AUTOINCREMENT, ts_ms INTEGER NOT NULL, serial TEXT NOT NULL, model TEXT NOT NULL,
    package TEXT NOT NULL, source TEXT NOT NULL, frames INTEGER NOT NULL, p50_ms REAL, p95_ms REAL, p99_ms REAL,
    janky_pct REAL, pss_kb INTEGER, java_kb INTEGER, native_kb INTEGER, graphics_kb INTEGER
);
CREATE INDEX IF NOT EXISTS device_perf_dev ON device_perf(serial, package, id);
"#;

#[derive(Clone)]
pub struct Db {
    durable_instance: uuid::Uuid,
    conn: Arc<lane::Lane>,
    snapshot_reader: Option<Arc<lane::Lane>>,
    snapshot_spare: Option<Arc<lane::Lane>>,
    pub(crate) retrieval: Arc<crate::coordination::knowledge::Cache>,
    pub(crate) scheduler: Arc<Mutex<scheduler::Cache>>,
    path: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdeaRow {
    pub id: String,
    pub seq: i64,
    pub title: String,
    pub prompt: String,
    pub kind: String,
    pub gate: GateState,
    pub blueprint: Option<FeatureBlueprint>,
    pub constraints: Vec<String>,
    pub source: Option<String>,
    pub created_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReviewStatus {
    Pending,
    Accepted,
    Imported,
    Rejected,
    SentBack,
    Superseded,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewItem {
    pub id: i64,
    pub idea_id: String,
    pub asset_id: Option<String>,
    pub kind: AssetKind,
    pub role: Role,
    pub worktree: PathBuf,
    /// Worktree-relative path under `_Staging/<idea-id>/`.
    pub path: String,
    pub status: ReviewStatus,
    pub auto_report: serde_json::Value,
    pub auto_pass: bool,
    pub notes: String,
    pub feedback: Option<String>,
    pub previews: Vec<PathBuf>,
    pub sha256: String,
    pub destination: Option<String>,
    pub revision: i64,
    pub created_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckpointRow {
    pub id: i64,
    pub idea_id: String,
    pub task_id: String,
    pub step: i64,
    pub label: String,
    pub worktree: PathBuf,
    pub ref_name: String,
    pub commit_oid: String,
    pub thread_id: Option<String>,
    pub next_turn_id: Option<String>,
    pub state: serde_json::Value,
    pub created_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PitchRow {
    pub id: i64,
    pub title: String,
    pub body: String,
    pub cost: serde_json::Value,
    pub status: String,
    pub reason: Option<String>,
    pub promoted_idea: Option<String>,
    pub created_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BacklogStatus {
    Queued,
    Running,
    Done,
    Failed,
    Skipped,
}

impl BacklogStatus {
    pub fn is_terminal(self) -> bool {
        matches!(self, BacklogStatus::Done | BacklogStatus::Failed | BacklogStatus::Skipped)
    }
}

/// One queued request for the autopilot (prompt + routing labels + reference images).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BacklogItem {
    pub id: i64,
    pub position: i64,
    pub prompt: String,
    pub labels: Vec<String>,
    pub refs: Vec<PathBuf>,
    /// 1 (highest) … 5 (lowest); informational — the queue runs in `position` order.
    pub priority: i64,
    pub status: BacklogStatus,
    pub idea_id: Option<String>,
    pub note: Option<String>,
    pub created_ms: i64,
    pub started_ms: Option<i64>,
    pub finished_ms: Option<i64>,
}

const BACKLOG_COLS: &str = "id,position,prompt,labels,refs,priority,status,idea_id,note,created_ms,started_ms,finished_ms";

fn row_to_backlog(r: &rusqlite::Row<'_>) -> rusqlite::Result<BacklogItem> {
    Ok(BacklogItem {
        id: r.get(0)?,
        position: r.get(1)?,
        prompt: r.get(2)?,
        labels: json_parse(&r.get::<_, String>(3)?)?,
        refs: json_parse(&r.get::<_, String>(4)?)?,
        priority: r.get(5)?,
        status: enum_parse(&r.get::<_, String>(6)?)?,
        idea_id: r.get(7)?,
        note: r.get(8)?,
        created_ms: r.get(9)?,
        started_ms: r.get(10)?,
        finished_ms: r.get(11)?,
    })
}

fn enum_str<T: Serialize>(v: &T) -> String {
    serde_json::to_value(v).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default()
}

fn enum_parse<T: for<'de> Deserialize<'de>>(s: &str) -> rusqlite::Result<T> {
    serde_json::from_value(serde_json::Value::String(s.to_owned()))
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))
}

fn json_parse<T: for<'de> Deserialize<'de>>(s: &str) -> rusqlite::Result<T> {
    serde_json::from_str(s)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e)))
}

fn task_from_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<TaskNode> {
    let role: String = r.get(1)?;
    Ok(TaskNode {
        id: r.get(0)?,
        role: role.parse().map_err(|e: String| {
            rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, e.into())
        })?,
        title: r.get(2)?,
        detail: r.get(3)?,
        deps: json_parse(&r.get::<_, String>(4)?)?,
        consumes_assets: json_parse(&r.get::<_, String>(5)?)?,
        status: enum_parse(&r.get::<_, String>(6)?)?,
        attempts: r.get(7)?,
    })
}

fn enable_wal(conn: &Connection) -> Result<()> {
    // A journal mode change can return SQLITE_BUSY without invoking SQLite's
    // busy handler when two fresh connections try to upgrade at once.
    conn.busy_timeout(Duration::ZERO)?;
    let start = Instant::now();
    loop {
        match conn.query_row("PRAGMA journal_mode=WAL", [], |row| row.get::<_, String>(0)) {
            Ok(mode) => {
                anyhow::ensure!(mode.eq_ignore_ascii_case("wal"), "Unexpected journal mode: {mode}");
                conn.busy_timeout(STUDIO_DB_BUSY_TIMEOUT)?;
                return Ok(());
            }
            Err(error) if error.sqlite_error_code() == Some(ErrorCode::DatabaseBusy) => {
                let remaining = STUDIO_DB_BUSY_TIMEOUT.saturating_sub(start.elapsed());
                if remaining.is_zero() {
                    return Err(error.into());
                }
                std::thread::sleep(remaining.min(Duration::from_millis(20)));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

impl Db {
    /// Open (or create) `<project>/.gamedev-studio/studio.db` in WAL mode.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        enable_wal(&conn).context("enabling Studio database WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL").context("configuring Studio database synchronization")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        // Only the very first upgrade can attest the incoming schema.
        // Commit its narrowly scoped card origins and DDL together.
        if conn.query_row("SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='dispatch_journal_v2')", [], |r| r.get::<_,bool>(0))? {
            let tx = rusqlite::Transaction::new_unchecked(&conn, rusqlite::TransactionBehavior::Immediate)?;
            crate::engine::manifest::capture_legacy_cards(&tx)?;
            tx.execute_batch(SCHEMA)?;
            tx.commit()?;
        } else {
            conn.execute_batch(SCHEMA)?;
        }
        durable::configure(&conn)?;
        crate::coordination::store::migrate(&conn).context("migrating Studio workflow history")?;
        conn.execute_batch(include_str!("db/scheduler.sql"))?;
        conn.execute_batch(include_str!("db/registration.sql"))?;
        conn.execute_batch(include_str!("db/phone_intake.sql"))?;
        conn.execute_batch(include_str!("db/phone_planner.sql"))?;
        Self::with_scheduler_readers(conn, path)
    }

    fn with_scheduler_readers(conn: Connection, path: &Path) -> Result<Self> {
        // Setting journal_mode is a request. A VFS that cannot provide shared
        // memory may keep rollback journaling without returning an error.
        let mode: String = conn.pragma_query_value(None, "journal_mode", |r| r.get(0))?;
        // At most two read-only WAL snapshots per project. A hot workflow
        // can read while another is loading a cold graph. The writer still
        // fences every claim. Fall back to one reader or the writer as needed.
        let open_reader = || {
            let reader = lane::Lane::reader(path).ok()?;
            // Opening a read-only handle can succeed before SQLite needs its
            // WAL index. Only keep the lane if a real schema read succeeds.
            reader.lock().query_row(
                "SELECT policy FROM scheduler_epoch WHERE singleton=1",
                [], |row| row.get::<_, i64>(0),
            ).ok()?;
            Some(Arc::new(reader))
        };
        let snapshot_reader = if mode.eq_ignore_ascii_case("wal") && path.is_file() {
            open_reader()
        } else { None };
        let snapshot_spare = snapshot_reader.as_ref().and_then(|_| open_reader());
        Ok(Self { durable_instance: uuid::Uuid::new_v4(), conn: Arc::new(lane::Lane::new(conn)), snapshot_reader, snapshot_spare,
            retrieval: Arc::default(), scheduler: Arc::default(), path: path.to_path_buf() })
    }

    /// Inspect a project owned by another process without provisioning,
    /// migrating, checkpointing or changing its journal mode.
    pub fn open_read_only(path: &Path) -> Result<Self> {
        let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .with_context(|| format!("opening existing project {}", path.display()))?;
        conn.busy_timeout(std::time::Duration::from_millis(150))?;
        conn.pragma_update(None, "query_only", "ON")?;
        conn.pragma_update(None, "trusted_schema", "OFF")?;
        Ok(Self {
            durable_instance: uuid::Uuid::new_v4(),
            conn: Arc::new(lane::Lane::new(conn)),
            snapshot_reader: None,
            snapshot_spare: None,
            retrieval: Arc::default(),
            scheduler: Arc::default(),
            path: path.to_path_buf(),
        })
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(SCHEMA)?;
        durable::configure(&conn)?;
        crate::coordination::store::migrate(&conn)?;
        conn.execute_batch(include_str!("db/scheduler.sql"))?;
        conn.execute_batch(include_str!("db/registration.sql"))?;
        conn.execute_batch(include_str!("db/phone_intake.sql"))?;
        conn.execute_batch(include_str!("db/phone_planner.sql"))?;
        Ok(Self { durable_instance: uuid::Uuid::new_v4(), conn: Arc::new(lane::Lane::new(conn)), snapshot_reader: None, snapshot_spare: None, retrieval: Arc::default(), scheduler: Arc::default(), path: PathBuf::from(":memory:") })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn with<R>(&self, f: impl FnOnce(&Connection) -> rusqlite::Result<R>) -> Result<R> {
        Ok(f(&self.conn.lock())?)
    }

    pub(crate) fn with_durable_transaction<R>(
        &self, run: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<R>,
    ) -> Result<R> {
        let mut conn = self.conn.lock();
        durable::sync_writes(&conn)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let result = run(&tx)?;
        tx.commit()?;
        Ok(result)
    }

    pub fn journal_mode(&self) -> Result<String> {
        self.with(|c| c.query_row("PRAGMA journal_mode", [], |r| r.get(0)))
    }

    // ----------------------------------------------------------------- meta

    pub fn meta_get(&self, key: &str) -> Result<Option<String>> {
        self.with(|c| c.query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get(0)).optional())
    }

    pub fn meta_set(&self, key: &str, value: &str) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![key, value],
            )
            .map(|_| ())
        })
    }

    pub(crate) fn record_merge_revert(&self, merge_key: &str, revert_key: &str, revision: &str) -> Result<()> {
        self.with(|c| {
            let tx = c.unchecked_transaction()?;
            tx.execute(
                "INSERT INTO meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![revert_key, revision],
            )?;
            tx.execute("DELETE FROM meta WHERE key=?1", [merge_key])?;
            tx.commit()
        })
    }

    /// Publish both halves of the checked merge receipt in one SQLite statement.
    pub(crate) fn record_merge_checks(&self, idea: &str, checked: &str, pin: &str, proof: &str) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO meta(key,value) VALUES(?1,?2),(?3,?4),(?5,?6)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![format!("phone-merge-pin:{idea}"), format!("{checked}:{pin}"),
                        format!("merge-done:{idea}"), checked,format!("verified-v1:{idea}"),proof],
            ).map(|_| ())
        })
    }

    // ---------------------------------------------------------------- ideas

    /// Allocate `idea-<seq>-<slug>`.
    pub fn create_idea(&self, title: &str, prompt: &str, kind: &str, source: Option<&str>) -> Result<String> {
        self.create_idea_once(title, prompt, kind, source, None)?.context("missing new idea")
    }

    // The receipt and the idea commit together. A lost network acknowledgement
    // must never launch a second orchestrator, including after an app restart.
    pub(crate) fn create_idea_once(&self, title: &str, prompt: &str, kind: &str,
                                  source: Option<&str>, ticket: Option<&str>) -> Result<Option<String>> {
        self.create_linked_idea(title, prompt, kind, source, ticket, None, None)
    }

    pub(crate) fn create_linked_idea(&self, title: &str, prompt: &str, kind: &str,
            source: Option<&str>, ticket: Option<&str>, backlog: Option<i64>,
            route: Option<&Classification>) -> Result<Option<String>> {
        self.create_routed_intake_idea(title, prompt, kind, source, ticket, backlog, "legacy", route)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn create_intake_idea(&self, title: &str, prompt: &str, kind: &str,
            source: Option<&str>, ticket: Option<&str>, backlog: Option<i64>, class: &str) -> Result<Option<String>> {
        self.create_routed_intake_idea(title, prompt, kind, source, ticket, backlog, class, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn create_routed_intake_idea(&self, title: &str, prompt: &str, kind: &str,
        source: Option<&str>, ticket: Option<&str>, backlog: Option<i64>, class: &str,
        route: Option<&Classification>) -> Result<Option<String>> {
        let slug = slugify(title, 32);
        let mut conn = self.conn.lock();
        durable::sync_writes(&conn)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(key) = ticket {
            if tx.execute("INSERT OR IGNORE INTO meta(key,value) VALUES(?1,'started')", [key])? == 0 {
                return Ok(None);
            }
        }
        let seq = phone_intake::next_sequence(&tx)?;
        let now = now_ms();
        let class = if source.is_none() && ticket.is_none() { class } else { "legacy" };
        let (id,existing) = registration::allocate(&tx, class, backlog, seq, now, prompt, kind)?
            .unwrap_or_else(|| (format!("idea-{seq:04}-{slug}"), false));
        if !existing { tx.execute(
            "INSERT INTO ideas(id,seq,title,prompt,kind,gate,source,created_ms,updated_ms) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?8)",
            params![id, seq, title, prompt, kind, enum_str(&GateState::Drafting), source, now],
        )?; }
        if let Some(n) = backlog {
            anyhow::ensure!(tx.execute("UPDATE backlog SET idea_id=?2,note='Preparing blueprint' WHERE id=?1 AND status='running' AND idea_id IS NULL",params![n,id])?==1,"Planning request changed");
        }
        if let Some(route) = route.filter(|_| !existing) {
            tx.execute(
                "INSERT INTO meta(key,value) VALUES(?1,?2)",
                params![format!("workflow-route:{id}"), serde_json::to_string(route)?],
            )?;
        }
        tx.commit()?;
        Ok(Some(id))
    }

    pub(crate) fn workflow_route(&self, row: &IdeaRow) -> Result<Classification> {
        match self.meta_get(&format!("workflow-route:{}", row.id))? {
            Some(route) => Ok(serde_json::from_str(&route)?),
            None => Ok(crate::router::classify_saved_workflow(&row.prompt, &row.kind)),
        }
    }

    pub fn set_gate(&self, idea: &str, gate: GateState) -> Result<()> {
        self.with(|c| {
            c.execute("UPDATE ideas SET gate=?2, updated_ms=?3 WHERE id=?1", params![idea, enum_str(&gate), now_ms()])
                .map(|_| ())
        })
    }

    /// The repair draft, registration identity and deduplication receipt
    /// must survive or roll back together.
    pub(crate) fn create_repair_draft(
        &self, request: &str, expected: &str, link: &str, bp: &FeatureBlueprint,
    ) -> Result<Option<String>> {
        self.with_durable_transaction(|tx| {
            let key = format!("repair-draft-for:{request}");
            let queued = format!("repair-draft-queued-v1:{request}");
            if !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM meta r JOIN meta q ON q.key=?4 JOIN ideas i ON i.id=q.value
                  JOIN tasks t ON t.idea_id=i.id AND t.task_id=json_extract(r.value,'$.review')
                  WHERE r.key=?1 AND r.value=?2 AND i.gate='approved' AND t.status='failed'
                    AND json_extract(r.value,'$.reviewFailureSequence')=(
                        SELECT max(seq) FROM workflow_events WHERE idea=i.id AND task=t.task_id AND kind='task')
                    AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN
                        ('mags-cancelled:'||i.id,'mags-deleted:'||i.id,'mags-pause:'||i.id,
                         'mags-pause:'||i.id||'/'||t.task_id,'discarded:'||i.id,'main-merge:'||i.id,
                         'account-auto-hold','service-drain-v2') AND (key!='account-auto-hold' OR value='yes'))
                    AND NOT EXISTS(SELECT 1 FROM meta WHERE key=?3))",
                params![request, expected, key, queued], |r| r.get::<_, bool>(0),
            )? {
                return Ok(None);
            }

            let seq = phone_intake::next_sequence(tx)?;
            let now = now_ms();
            let id = if tx.query_row("SELECT required FROM dispatch_required_v2", [], |r| r.get::<_, bool>(0))? {
                let Some(id) = registration::allocate_repair(tx, seq, now, bp)? else {
                    // A registered checkout may lose its policy while offline.
                    // Leave the finding queued so it can get a delegated identity.
                    return Ok(None);
                };
                id
            } else {
                format!("idea-{seq:04}-producer-repair")
            };
            tx.execute("INSERT INTO ideas(id,seq,title,prompt,kind,gate,blueprint,source,created_ms,updated_ms)
                    VALUES(?1,?2,?3,?4,'Full-Feature','awaiting-approval',?5,'producer-repair',?6,?6)",
                params![id,seq,bp.title,bp.summary,serde_json::to_string(bp)?,now])?;
            tx.execute("INSERT INTO meta(key,value) VALUES(?1,?2),(?3,?4)",
                params![key,id,format!("repair-draft-link:{id}"),link])?;
            tx.execute("DELETE FROM meta WHERE key=?1", [queued])?;
            Ok(Some(id))
        })
    }

    pub fn set_blueprint(&self, idea: &str, bp: &FeatureBlueprint) -> Result<()> {
        let j = serde_json::to_string(bp)?;
        self.with(|c| {
            c.execute(
                "UPDATE ideas SET blueprint=?2, title=?3, updated_ms=?4 WHERE id=?1",
                params![idea, j, bp.title, now_ms()],
            )
            .map(|_| ())
        })
    }

    /// Claim a specific review and transition it before scheduling a replan.
    /// Concurrent approval and revision requests cannot both win.
    pub(crate) fn review_from_phone(&self, idea: &str, ticket: &str, expected: &str, change: Option<&str>) -> Result<()> {
        use sha2::{Digest, Sha256};
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (raw, constraints): (String, String) = tx.query_row(
            "SELECT blueprint,constraints FROM ideas WHERE id=? AND gate='awaiting-approval'",
            [idea], |row| Ok((row.get(0)?,row.get(1)?)))?;
        anyhow::ensure!(Sha256::digest(raw.as_bytes()).iter().map(|b|format!("{b:02x}")).collect::<String>() == expected, "The reviewed plan changed");
        let mut all: Vec<String> = serde_json::from_str(&constraints)?;
        let gate = if let Some(note) = change {
            anyhow::ensure!(!note.trim().is_empty() && note.len() <= 4000 && !note.contains('\0'), "Invalid revision note");
            all.push(note.trim().to_owned());
            "revising"
        } else { "rejected" };
        tx.execute("INSERT INTO meta(key,value) VALUES(?1,'started')", [ticket])?;
        tx.execute("UPDATE ideas SET gate=?2,constraints=?3,updated_ms=?4 WHERE id=?1",
                   params![idea,gate,serde_json::to_string(&all)?,now_ms()])?;
        tx.execute("DELETE FROM meta WHERE key=?1", [format!("mags-plan-error:{idea}")])?;
        tx.commit()?;
        Ok(())
    }

    pub fn set_constraints(&self, idea: &str, constraints: &[String]) -> Result<()> {
        let j = serde_json::to_string(constraints)?;
        self.with(|c| c.execute("UPDATE ideas SET constraints=?2 WHERE id=?1", params![idea, j]).map(|_| ()))
    }

    pub fn idea(&self, id: &str) -> Result<Option<IdeaRow>> {
        self.with(|c| {
            c.query_row(
                "SELECT id,seq,title,prompt,kind,gate,blueprint,constraints,source,created_ms FROM ideas WHERE id=?1",
                [id],
                row_to_idea,
            )
            .optional()
        })
    }

    pub fn ideas(&self) -> Result<Vec<IdeaRow>> {
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT id,seq,title,prompt,kind,gate,blueprint,constraints,source,created_ms FROM ideas WHERE NOT EXISTS(SELECT 1 FROM meta WHERE key='mags-deleted:'||ideas.id) ORDER BY seq DESC",
            )?;
            let rows = st.query_map([], row_to_idea)?;
            rows.collect()
        })
    }

    // ---------------------------------------------------------------- tasks

    pub fn upsert_tasks(&self, idea: &str, nodes: &[TaskNode]) -> Result<()> {
        self.save_tasks(idea, nodes, None)
    }

    // Tests that import synthetic history must not create a production
    // way to publish Done without the approved delivery and its receipt.
    #[cfg(test)]
    pub(crate) fn seed_fixture_tasks(&self, idea: &str, nodes: &[TaskNode]) -> Result<()> {
        let mut seed = nodes.to_vec();
        for node in &mut seed {
            if node.status == TaskStatus::Done {
                node.status = TaskStatus::Pending;
            }
        }
        self.upsert_tasks(idea, &seed)?;
        self.with(|c| {
            for node in nodes.iter().filter(|n| n.status == TaskStatus::Done) {
                c.execute("UPDATE tasks SET status='done' WHERE idea_id=?1 AND task_id=?2",
                    params![idea, node.id])?;
            }
            Ok(())
        })
    }

    // Approve exactly the blueprint reviewed on the phone. Gate, revision,
    // idempotency receipt and new DAG all change in one write transaction.
    pub(crate) fn save_tasks(&self, idea: &str, nodes: &[TaskNode], approval: Option<(&str,&str)>) -> Result<()> {
        self.install_tasks(idea, nodes, approval, None)
    }

    pub(crate) fn approve_quick(&self, idea: &str, bp:&FeatureBlueprint, nodes:&[TaskNode]) -> Result<()> {
        self.install_tasks(idea, nodes, None, Some(bp))
    }

    fn install_tasks(&self, idea: &str, nodes: &[TaskNode], approval: Option<(&str,&str)>, quick:Option<&FeatureBlueprint>) -> Result<()> {
        use sha2::{Digest, Sha256};
        let mut conn = self.conn.lock();
        if registration::reserved(idea) { durable::sync_writes(&conn)?; }
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if registration::reserved(idea) {
            anyhow::ensure!(approval.is_some() || quick.is_some(), "Use the original workflow approval to install this plan");
            anyhow::ensure!((1..=48).contains(&nodes.len())
                && nodes.iter().map(|n|&n.id).collect::<std::collections::BTreeSet<_>>().len()==nodes.len(),
                "Approval needs one complete workflow with unique tasks");
            registration::pristine(&tx, idea)?;
        }
        if let Some((ticket, revision)) = approval {
            let linked = tx.query_row(
                "SELECT source='producer-repair' OR EXISTS(SELECT 1 FROM meta WHERE key='repair-draft-link:'||id)
                 FROM ideas WHERE id=?1", [idea], |row| row.get::<_,Option<bool>>(0),
            ).optional()?.flatten().unwrap_or(false);
            if linked {
                let automatic = ticket.starts_with("autopilot-approved:");
                let current = tx.query_row(
                    "WITH link(parent,producer,review,request,commit_id) AS (
                       SELECT json_extract(value,'$.parent'),json_extract(value,'$.producer'),
                              json_extract(value,'$.review'),json_extract(value,'$.request'),
                              json_extract(value,'$.commit')
                       FROM meta WHERE key='repair-draft-link:'||?1
                     )
                     SELECT EXISTS(SELECT 1 FROM link l JOIN ideas i ON i.id=l.parent
                       JOIN meta r ON r.key=l.request
                       JOIN meta o ON o.key='output-v1:'||l.parent||':'||l.producer
                       JOIN tasks p ON p.idea_id=l.parent AND p.task_id=l.producer
                       JOIN tasks v ON v.idea_id=l.parent AND v.task_id=l.review
                       WHERE i.gate='approved' AND p.status='done' AND v.status='failed'
                         AND json_extract(o.value,'$.commit')=l.commit_id
                         AND json_extract(r.value,'$.reviewFailureSequence')=(
                             SELECT max(seq) FROM workflow_events WHERE idea=l.parent AND task=l.review AND kind='task')
                         AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN
                           ('mags-cancelled:'||l.parent,'mags-deleted:'||l.parent,'mags-pause:'||l.parent,
                            'mags-pause:'||l.parent||'/'||l.producer,'mags-pause:'||l.parent||'/'||l.review,
                            'discarded:'||l.parent,'main-merge:'||l.parent,'service-drain-v2'))
                         AND (?2=0 OR NOT EXISTS(SELECT 1 FROM meta
                           WHERE key='account-auto-hold' AND value='yes')))",
                    params![idea,automatic], |row| row.get::<_,bool>(0),
                )?;
                anyhow::ensure!(current, "The original review changed or is held. Refresh before approving the repair.");
                let mode = if automatic { "automatic" } else { "manual" };
                tx.execute("INSERT INTO meta(key,value) VALUES(?1,?2)",
                    params![format!("repair-return-approval-v1:{idea}"),format!("{mode}:{revision}")])?;
            }
        }
        // Upsert installs a DAG. It must never substitute for publication
        // of a modern completed task, including on a partially restored DB.
        if let Some(done) = nodes.iter().find(|n| n.status == TaskStatus::Done) {
            anyhow::ensure!(approval.is_none() && quick.is_none(), "Newly approved tasks cannot already be complete");
            crate::engine::manifest::check_completion(&tx, idea, &done.id, None)?;
        }
        if let Some((ticket, expected)) = approval {
            let raw: String = tx.query_row("SELECT blueprint FROM ideas WHERE id=? AND gate='awaiting-approval'",
                                         [idea], |r| r.get(0))?;
            anyhow::ensure!(Sha256::digest(raw.as_bytes()).iter().map(|b|format!("{b:02x}")).collect::<String>() == expected, "The reviewed plan changed");
            tx.execute("INSERT INTO meta(key,value) VALUES(?1,'started')", [ticket])?;
            anyhow::ensure!(tx.execute("UPDATE ideas SET gate='approved',updated_ms=?2 WHERE id=?1 AND gate='awaiting-approval'
                AND NOT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1)
                AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-cancelled:'||?1,'mags-deleted:'||?1,'mags-pause:'||?1,'discarded:'||?1))", params![idea, now_ms()])?==1,"Workflow changed or is held");
        }
        if let Some(bp) = quick {
            anyhow::ensure!(nodes.len()==1 && nodes[0].status==TaskStatus::Pending && nodes[0].attempts==0
                && bp.to_dag()?.nodes().eq(nodes.iter()), "Quick Edit plan changed");
            anyhow::ensure!(tx.execute("UPDATE ideas SET gate='approved',updated_ms=?3 WHERE id=?1 AND gate='drafting'
                AND blueprint=?2 AND EXISTS(SELECT 1 FROM meta WHERE key='quick-edit:'||?1 AND value='1')
                AND NOT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1)
                AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-cancelled:'||?1,'mags-deleted:'||?1,'mags-pause:'||?1,'discarded:'||?1))",
                params![idea,serde_json::to_string(bp)?,now_ms()])?==1,"Quick Edit changed or is held");
            anyhow::ensure!(crate::engine::manifest::is_bound(&tx, idea)?, "Quick Edit plan missing");
        }
        for n in nodes {
            tx.execute(
                "INSERT INTO tasks(idea_id,task_id,role,title,detail,deps,consumes,status,attempts,updated_ms)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)
                 ON CONFLICT(idea_id,task_id) DO UPDATE SET role=excluded.role,title=excluded.title,
                   detail=excluded.detail,deps=excluded.deps,consumes=excluded.consumes,status=excluded.status,
                   attempts=excluded.attempts,updated_ms=excluded.updated_ms WHERE tasks.status<>'done'",
                params![
                    idea,
                    n.id,
                    n.role.dir(),
                    n.title,
                    n.detail,
                    serde_json::to_string(&n.deps).unwrap(),
                    serde_json::to_string(&n.consumes_assets).unwrap(),
                    enum_str(&n.status),
                    n.attempts,
                    now_ms()
                ],
            )?;
        }
        if registration::reserved(idea) {
            registration::seal(&tx, idea, if quick.is_some() { "quick" } else { "reviewed" })?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Retry only failed nodes and the descendants cancelled by their failure.
    /// Preserve completed work, checkpoints, summaries and unrelated cancellations.
    pub fn retry_failed_tasks(&self, idea: &str) -> Result<usize> {
        self.retry_failed_revision(idea, None)
    }

    pub(crate) fn retry_revision(c: &Connection, idea: &str) -> rusqlite::Result<String> {
        use sha2::{Digest, Sha256};
        let state: String = c.query_row(
            "SELECT COALESCE(group_concat(s,'|'),'') FROM (SELECT task_id||'.'||status||'.'||attempts||'.'||updated_ms AS s FROM tasks WHERE idea_id=? ORDER BY task_id)",
            [idea], |r| r.get(0))?;
        Ok(Sha256::digest(state.as_bytes()).iter().map(|b| format!("{b:02x}")).collect())
    }

    // A direct workflow (including a repair child) has no backlog row to wake
    // its scheduler. Only rediscover explicit retries at their exact post-retry
    // revision. A later transition automatically invalidates the wakeup.
    pub(crate) fn pending_direct_retries(&self) -> Result<Vec<String>> {
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT i.id,m.value FROM meta m JOIN ideas i ON i.id=substr(m.key,length(?1)+1)
                 WHERE m.key GLOB 'direct-retry-v1:*' AND i.gate='approved'
                   AND NOT EXISTS (SELECT 1 FROM backlog WHERE idea_id=i.id)
                   AND EXISTS (SELECT 1 FROM tasks WHERE idea_id=i.id AND status IN ('pending','ready'))")?;
            let rows = st.query_map(["direct-retry-v1:"], |r| Ok((r.get::<_,String>(0)?, r.get::<_,String>(1)?)))?;
            let mut ids = Vec::new();
            for row in rows {
                let (id, revision) = row?;
                if Self::retry_revision(c, &id)? == revision {
                    ids.push(id);
                }
            }
            Ok(ids)
        })
    }

    pub fn retry_failed_revision(&self, idea: &str, request: Option<(&str, &str)>) -> Result<usize> {
        self.retry_checked(idea, request, None)
    }

    pub(crate) fn retry_checked(&self, idea: &str, request: Option<(&str, &str)>, review: Option<&RetryReview>) -> Result<usize> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if tx.query_row("SELECT EXISTS(SELECT 1 FROM meta WHERE key='mags-deleted:'||?1 OR key='mags-cancelled:'||?1)",[idea],|r|r.get::<_,bool>(0))? {return Ok(0);}
        if let Some(proof) = review {
            anyhow::ensure!(request.is_none() && self.review_matches(&tx, idea, proof)?,
                "Retry review changed or is blocked. Review the workflow again.");
        }
        if let Some((id, expected)) = request {
            let exists: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM meta WHERE key=?)",
                [format!("mags-desktop-retry:{id}")], |r| r.get(0))?;
            if exists || Self::retry_revision(&tx, idea)? != expected { return Ok(0); }
        }
        let changed = tx.execute(
            &format!("{}
             UPDATE tasks SET status='pending', retries=0, updated_ms=?2
             WHERE idea_id=?1 AND task_id IN (SELECT id FROM retry)
               AND EXISTS(SELECT 1 FROM ideas WHERE id=?1 AND gate=?3)
               AND NOT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND status NOT IN ('done','failed','cancelled'))", retry::ELIGIBLE),
            params![idea, now_ms(), enum_str(&GateState::Approved)],
        )?;
        if let Some(proof) = review {
            proof.record(&tx, changed)?;
        }
        Self::record_retry(&tx,idea,request,changed)?;
        tx.commit()?;
        Ok(changed)
    }

    pub(crate) fn record_retry(tx:&Connection,idea:&str,request:Option<(&str,&str)>,changed:usize)->Result<()> {
        if changed > 0 {
            tx.execute("UPDATE backlog SET status='running',finished_ms=NULL,note='Retrying unfinished tasks' WHERE idea_id=? AND status='failed'",[idea])?;
        }
        if let Some((id, expected)) = request.filter(|_| changed > 0) {
            tx.execute("INSERT INTO meta(key,value) VALUES(?,?)",
                params![format!("mags-desktop-retry:{id}"), format!("{idea}:{expected}")])?;
            tx.execute(
                "INSERT OR REPLACE INTO meta(key,value)
                 SELECT ?1,?2 WHERE NOT EXISTS (SELECT 1 FROM backlog WHERE idea_id=?3)",
                params![format!("direct-retry-v1:{idea}"), Self::retry_revision(tx, idea)?, idea])?;
        }
        Ok(())
    }

    pub fn set_task_status(&self, idea: &str, task: &str, s: TaskStatus) -> Result<()> {
        let update = |c: &Connection| {
            c.execute(
                "UPDATE tasks SET status=?3, updated_ms=?4 WHERE idea_id=?1 AND task_id=?2 AND NOT EXISTS(SELECT 1 FROM meta WHERE key='mags-cancelled:'||?1)",
                params![idea, task, enum_str(&s), now_ms()],
            )
            .map(|_| ())
        };
        if s != TaskStatus::Done {
            return self.with(update);
        }
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        crate::engine::manifest::check_completion(&tx, idea, task, None)?;
        update(&tx)?;
        tx.commit()?;
        Ok(())
    }

    /// Only the decision that actually releases the last review may announce
    /// completion. Account for another desktop/phone decision or cancellation
    /// between reading the DAG and trying to wake its dependents.
    #[cfg(test)]
    pub(crate) fn finish_reviewed_task(&self, idea: &str, task: &str, role: Role, isolated: Option<&Path>) -> Result<bool> {
        self.finish_reviewed_delivery(idea, task, role, isolated, None)
    }

    /// Scope the final pending check and the verified output receipt to one
    /// transaction. A concurrent review must never leave an orphan receipt.
    #[cfg(test)]
    pub(crate) fn finish_reviewed_delivery(&self, idea: &str, task: &str, role: Role,
        isolated: Option<&Path>, proof: Option<&str>) -> Result<bool> {
        self.with(|c| {
            let tx = c.unchecked_transaction()?;
            let changed = tx.execute(
                "UPDATE tasks SET status='done', updated_ms=?4
             WHERE idea_id=?1 AND task_id=?2 AND role=?3 AND status='awaiting-review'
               AND NOT EXISTS (SELECT 1 FROM meta WHERE key IN ('mags-cancelled:'||?1,'mags-deleted:'||?1))
               AND NOT EXISTS (SELECT 1 FROM review_items
                   WHERE idea_id=?1 AND role=?3 AND (?5 IS NULL OR worktree=?5)
                     AND status IN ('pending','sent-back'))
               AND NOT EXISTS (SELECT 1 FROM review_revision_turns hold
                   JOIN review_items owner ON owner.id=hold.review_id
                   WHERE owner.idea_id=?1 AND owner.role=?3 AND (?5 IS NULL OR hold.worktree=?5))",
            params![idea, task, role.dir(), now_ms(), isolated.map(|path| path.to_string_lossy())],
            )?;
            if let (1, Some(proof)) = (changed, proof) {
                tx.execute("INSERT INTO meta(key,value) VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                    params![format!("output-v1:{idea}:{task}"), proof])?;
            }
            tx.commit()?;
            Ok(changed == 1)
        })
    }

    pub fn set_task_thread(&self, idea: &str, task: &str, thread: &str, turn: Option<&str>) -> Result<()> {
        pause::record_thread(&mut self.conn.lock(), idea, task, |c| {
            c.execute(
                "UPDATE tasks SET thread_id=?3, last_turn_id=COALESCE(?4,last_turn_id), updated_ms=?5 WHERE idea_id=?1 AND task_id=?2",
                params![idea, task, thread, turn, now_ms()],
            )
            .map(|_| ())
        })
    }

    /// Current task thread and last recorded turn. The task list also exposes a
    /// worker summary, which is free-form text and cannot identify a turn.
    pub fn task_turn(&self, idea: &str, task: &str) -> Result<Option<(String, String)>> {
        self.with(|c| {
            c.query_row(
                "SELECT thread_id,last_turn_id FROM tasks
                 WHERE idea_id=?1 AND task_id=?2 AND thread_id<>'' AND last_turn_id<>''",
                params![idea, task],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
        })
    }

    /// A restart must never observe a saved successful result as a running attempt.
    pub(crate) fn finish_task(&self, idea:&str, task:&str, status:TaskStatus, summary:&str) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if status == TaskStatus::Done {
            crate::engine::manifest::check_completion(&tx, idea, task, None)?;
        }
        let n = tx.execute(
            "UPDATE tasks SET summary=?3,status=?4,updated_ms=?5 WHERE idea_id=?1 AND task_id=?2 AND status='running'",
            params![idea,task,summary,enum_str(&status),now_ms()])?;
        anyhow::ensure!(n == 1, "Attempt is no longer active");
        if matches!(status, TaskStatus::Done | TaskStatus::Cancelled) {
            durable::terminal(&tx, idea, task, enum_str(&status).as_ref(), summary, None)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// A crash may leave an unreferenced Git pin, but never a published
    /// delivery with an active task or a completed task missing its receipt.
    pub(crate) fn finish_delivery(&self, idea:&str, task:&str, expected:TaskStatus, summary:&str, receipt:Option<&str>)->Result<()> {
        self.finish_with_assets(idea,task,expected,summary,receipt,"",&[])
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn finish_with_assets(&self, idea:&str, task:&str, expected:TaskStatus, summary:&str, receipt:Option<&str>,base:&str,assets:&[(String,String)])->Result<()> {
        anyhow::ensure!(matches!(expected,TaskStatus::Running|TaskStatus::AwaitingReview),"Task is no longer active");
        let mut conn=self.conn.lock();
        let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for (path,guid) in assets {
            tx.execute("INSERT OR IGNORE INTO unity_identity_v2 VALUES(?,?,?,?,?)",params![base,path,guid,idea,task])?;
            let (other,owner,source,prior):(String,String,String,String)=tx.query_row(
               "SELECT path,idea,task,guid FROM unity_identity_v2 WHERE base=? AND (path=? OR guid=?)",params![base,path,guid],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
            anyhow::ensure!(&other==path && &prior==guid,"Unity metadata conflict for {path}. {owner}/{source} reserved {other} with GUID {prior}. Reuse that identity or choose a distinct asset path and GUID.");
        }
            let count=tx.execute("UPDATE tasks SET status='done',summary=?4,updated_ms=?5
                WHERE idea_id=?1 AND task_id=?2 AND status=?3
                AND NOT EXISTS (SELECT 1 FROM meta WHERE key IN ('mags-cancelled:'||?1,'mags-deleted:'||?1))",
                params![idea,task,enum_str(&expected),summary,now_ms()])?;
            if count==1 {
                // Validate the actual summary before publishing output-v1. A new receipt
                // must never count as evidence of a pre-existing modern plan.
                crate::engine::manifest::check_completion(&tx,idea,task,receipt)?;
                tx.execute("DELETE FROM meta WHERE key=?1", [format!("saved-verification-v1:{idea}:{task}")])?;
                tx.execute("DELETE FROM resource_wait WHERE idea_id=?1 AND task_id=?2", params![idea,task])?;
                if let Some(proof)=receipt {
                    tx.execute("INSERT INTO meta(key,value) VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                        params![format!("output-v1:{idea}:{task}"),proof])?;
                }
            }
        anyhow::ensure!(count==1,"Task changed before the result could be saved");
        durable::terminal(&tx, idea, task, "done", summary, receipt)?;
        tx.commit()?;
        Ok(())
    }

    pub fn set_task_summary(&self, idea: &str, task: &str, summary: &str) -> Result<()> {
        self.with(|c| {
            c.execute("UPDATE tasks SET summary=?3 WHERE idea_id=?1 AND task_id=?2", params![idea, task, summary])
                .map(|_| ())
        })
    }

    /// Increment and return the retry counter for a task loop.
    pub fn bump_retry(&self, idea: &str, task: &str) -> Result<i64> {
        self.with(|c| {
            c.execute("UPDATE tasks SET retries=retries+1, attempts=attempts+1 WHERE idea_id=?1 AND task_id=?2", params![idea, task])?;
            c.query_row("SELECT retries FROM tasks WHERE idea_id=?1 AND task_id=?2", params![idea, task], |r| r.get(0))
        })
    }

    pub fn tasks(&self, idea: &str) -> Result<Vec<(TaskNode, Option<String>, Option<String>)>> {
        self.with(|c| Self::task_rows(c, idea))
    }

    fn task_rows(c: &Connection, idea: &str) -> rusqlite::Result<Vec<(TaskNode, Option<String>, Option<String>)>> {
        let mut st = c.prepare(
            "SELECT task_id,role,title,detail,deps,consumes,status,attempts,thread_id,summary FROM tasks WHERE idea_id=?1 ORDER BY rowid",
        )?;
        let rows = st.query_map([idea], |r| {
            Ok((
                task_from_row(r)?,
                r.get(8)?,
                r.get(9)?,
            ))
        })?;
        rows.collect()
    }

    // -------------------------------------------------------------- threads

    pub fn record_thread(&self, thread: &str, idea: Option<&str>, task: Option<&str>, role: Role, cwd: &Path, handoff_from: Option<&str>) -> Result<()> {
        let now = now_ms();
        self.with(|c| {
            c.execute(
                "INSERT OR REPLACE INTO threads(thread_id,idea_id,task_id,role,cwd,started_ms,last_activity_ms,handoff_from)
                 VALUES(?1,?2,?3,?4,?5,?6,?6,?7)",
                params![thread, idea, task, role.dir(), cwd.to_string_lossy(), now, handoff_from],
            )
            .map(|_| ())
        })
    }

    pub fn thread_activity(&self, thread: &str, total_tokens: Option<i64>, window: Option<i64>) -> Result<()> {
        self.with(|c| {
            c.execute(
                "UPDATE threads SET last_activity_ms=?2, total_tokens=COALESCE(?3,total_tokens), context_window=COALESCE(?4,context_window) WHERE thread_id=?1",
                params![thread, now_ms(), total_tokens, window],
            )
            .map(|_| ())
        })
    }

    pub fn thread_compacted(&self, thread: &str) -> Result<i64> {
        self.with(|c| {
            c.execute("UPDATE threads SET compactions=compactions+1 WHERE thread_id=?1", [thread])?;
            c.query_row("SELECT compactions FROM threads WHERE thread_id=?1", [thread], |r| r.get(0))
        })
    }

    pub fn retire_thread(&self, thread: &str) -> Result<()> {
        self.with(|c| c.execute("UPDATE threads SET retired=1 WHERE thread_id=?1", [thread]).map(|_| ()))
    }

    // ---------------------------------------------------------- checkpoints

    #[allow(clippy::too_many_arguments)]
    pub fn insert_checkpoint(&self, idea: &str, task: &str, step: i64, label: &str, worktree: &Path, ref_name: &str, oid: &str, thread: Option<&str>, next_turn: Option<&str>, state: &serde_json::Value) -> Result<i64> {
        self.with(|c| {
            c.execute(
                "INSERT INTO checkpoints(idea_id,task_id,step,label,worktree,ref_name,commit_oid,thread_id,next_turn_id,state,created_ms)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
                params![idea, task, step, label, worktree.to_string_lossy(), ref_name, oid, thread, next_turn, state.to_string(), now_ms()],
            )?;
            Ok(c.last_insert_rowid())
        })
    }

    pub fn set_checkpoint_turn(&self, id: i64, turn: &str) -> Result<()> {
        self.with(|c| c.execute("UPDATE checkpoints SET next_turn_id=?2 WHERE id=?1", params![id, turn]).map(|_| ()))
    }

    pub fn checkpoints(&self, idea: &str) -> Result<Vec<CheckpointRow>> {
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT id,idea_id,task_id,step,label,worktree,ref_name,commit_oid,thread_id,next_turn_id,state,created_ms
                 FROM checkpoints WHERE idea_id=?1 ORDER BY id",
            )?;
            let rows = st.query_map([idea], row_to_checkpoint)?;
            rows.collect()
        })
    }

    pub fn checkpoint(&self, id: i64) -> Result<Option<CheckpointRow>> {
        self.with(|c| {
            c.query_row(
                "SELECT id,idea_id,task_id,step,label,worktree,ref_name,commit_oid,thread_id,next_turn_id,state,created_ms
                 FROM checkpoints WHERE id=?1",
                [id],
                row_to_checkpoint,
            )
            .optional()
        })
    }

    pub fn next_checkpoint_step(&self, idea: &str, task: &str) -> Result<i64> {
        self.with(|c| {
            c.query_row(
                "SELECT COALESCE(MAX(step),0)+1 FROM checkpoints WHERE idea_id=?1 AND task_id=?2",
                params![idea, task],
                |r| r.get(0),
            )
        })
    }

    // --------------------------------------------------------------- review

    #[allow(clippy::too_many_arguments)]
    pub fn insert_review_item(&self, idea: &str, asset_id: Option<&str>, kind: AssetKind, role: Role, worktree: &Path, rel_path: &str, auto_report: &serde_json::Value, auto_pass: bool, notes: &str, previews: &[PathBuf], sha256: &str) -> Result<i64> {
        let auto_report = crate::review::submission_report(worktree, rel_path, auto_report)?;
        {
            let conn = self.conn.lock();
            // Two parallel tasks may submit the same relative path. Reserve a
            // writer before reading the previous revision, even across MCP processes.
            let c = rusqlite::Transaction::new_unchecked(&conn, rusqlite::TransactionBehavior::Immediate)?;
            let series = params![idea, role.dir(), worktree.to_string_lossy(), rel_path];
            let prev_rev: i64 = c
                .query_row(
                    "SELECT COALESCE(MAX(revision),0) FROM review_items
                     WHERE idea_id=?1 AND role=?2 AND worktree=?3 AND path=?4",
                    series,
                    |r| r.get(0),
                )?;
            // A recorded tool result is a single submitted selection. Recover
            // its row on a retry before applying the ordinary revision rules.
            if let Some(selection) = auto_report.get("recordedSprite") {
                let existing: Option<(i64, Option<String>, String, String)> = c.query_row(
                    "SELECT id,asset_id,status,sha256 FROM review_items
                     WHERE idea_id=?1 AND role=?2 AND worktree=?3 AND path=?4
                     AND json_extract(auto_report,'$.recordedSprite')=json(?5)
                     ORDER BY revision DESC LIMIT 1",
                    params![idea, role.dir(), worktree.to_string_lossy(), rel_path, selection.to_string()],
                    |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)),
                ).optional()?;
                if let Some((id, recorded_asset, status, recorded_sha)) = existing {
                    anyhow::ensure!(recorded_asset.as_deref() == asset_id && recorded_sha == sha256,
                        "This recorded sprite was already submitted with another asset binding");
                    anyhow::ensure!(matches!(status.as_str(), "pending" | "imported"),
                        "This recorded sprite already has a decision. Submit a new output for review.");
                    return Ok(id);
                }
            }
            // A new submission must not orphan a committed import whose
            // confirmation is still recoverable against the pending row.
            if prev_rev > 0 {
                crate::review::require_clear_root(worktree)?;
                let previous: Option<i64> = c.query_row(
                    "SELECT id FROM review_items WHERE idea_id=?1 AND role=?2 AND worktree=?3 AND path=?4
                     AND status IN ('pending','sent-back') ORDER BY revision DESC LIMIT 1",
                    series, |r| r.get(0)).optional()?;
                if let Some(id) = previous {
                    phone_receipt::reconcile(&c, id, None)?;
                }
            }
            c.execute(
                "UPDATE review_items SET status='superseded'
                 WHERE idea_id=?1 AND role=?2 AND worktree=?3 AND path=?4 AND status IN ('pending','sent-back')",
                series,
            )?;
            c.execute(
                "INSERT INTO review_items(idea_id,asset_id,kind,role,worktree,path,status,auto_report,auto_pass,notes,previews,sha256,revision,created_ms)
                 VALUES(?1,?2,?3,?4,?5,?6,'pending',?7,?8,?9,?10,?11,?12,?13)",
                params![
                    idea,
                    asset_id,
                    enum_str(&kind),
                    role.dir(),
                    worktree.to_string_lossy(),
                    rel_path,
                    auto_report.to_string(),
                    auto_pass,
                    notes,
                    serde_json::to_string(previews).unwrap(),
                    sha256,
                    prev_rev + 1,
                    now_ms()
                ],
            )?;
            let id = c.last_insert_rowid();
            c.commit()?;
            Ok(id)
        }
    }

    pub fn review_items(&self, status: Option<ReviewStatus>) -> Result<Vec<ReviewItem>> {
        self.with(|c| {
            let sql = "SELECT id,idea_id,asset_id,kind,role,worktree,path,status,auto_report,auto_pass,notes,feedback,previews,sha256,destination,revision,created_ms FROM review_items";
            let (sql, arg) = match status {
                Some(s) => (format!("{sql} WHERE status=?1 ORDER BY id"), Some(enum_str(&s))),
                None => (format!("{sql} ORDER BY id"), None),
            };
            let mut st = c.prepare(&sql)?;
            let rows = match arg {
                Some(a) => st.query_map([a], row_to_review)?.collect(),
                None => st.query_map([], row_to_review)?.collect(),
            };
            rows
        })
    }

    pub fn latest_asset_review(&self, idea: &str, asset: &str) -> Result<Option<ReviewItem>> {
        self.with(|c| {
            Ok(c.query_row(
                "SELECT id,idea_id,asset_id,kind,role,worktree,path,status,auto_report,auto_pass,notes,feedback,previews,sha256,destination,revision,created_ms
                   FROM review_items
                  WHERE idea_id=?1 AND asset_id=?2 AND status<>?3
                  ORDER BY id DESC LIMIT 1",
                params![idea, asset, enum_str(&ReviewStatus::Superseded)],
                row_to_review,
            ).optional()?)
        })
    }

    /// A Forge catalog entry is scoped to a checkout and original source.
    /// Rejected or pending replacements do not supersede an approval.
    pub(crate) fn latest_forge_import_id(&self, idea: &str, worktree: &Path, source: &str) -> Result<Option<i64>> {
        self.with(|c| {
            c.query_row(
                "SELECT MAX(id) FROM review_items WHERE idea_id=?1 AND worktree=?2 AND json_extract(auto_report, '$.manualVariant.source') = ?3 AND status=?4",
                params![idea, worktree.to_string_lossy(), source, enum_str(&ReviewStatus::Imported)],
                |row| row.get(0),
            )
        })
    }

    pub fn review_item(&self, id: i64) -> Result<Option<ReviewItem>> {
        self.with(|c| {
            c.query_row(
                "SELECT id,idea_id,asset_id,kind,role,worktree,path,status,auto_report,auto_pass,notes,feedback,previews,sha256,destination,revision,created_ms FROM review_items WHERE id=?1",
                [id],
                row_to_review,
            )
            .optional()
        })
    }

    /// Use the same lock as desktop and phone review decisions. A run that is
    /// re-opened or superseded while a phone is reviewing it cannot be merged.
    pub(crate) fn commit_phone_merge(&self, idea:&str, title:&str, checked:i64, ticket:&str,
                                    proof:&str, pin:&str, apply:impl FnOnce()->Result<String>) -> Result<Option<String>> {
        let mut conn=self.conn.lock();
        let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let exists=|key:&str| tx.query_row("SELECT value FROM meta WHERE key=?1",[key],|r|r.get::<_,String>(0)).optional();
        if exists(ticket)?.is_some(){return Ok(None)}
        let current=exists(&format!("merge-done:{idea}"))?==Some(checked.to_string()) &&
            exists(&format!("verified-v1:{idea}"))?.as_deref()==Some(proof) &&
            exists(&format!("phone-merge-pin:{idea}"))?.as_deref()==Some(pin) &&
            exists(&format!("merge-blocked:{idea}"))?.is_none() &&
            exists(&format!("mags-pause:{idea}"))?.is_none() &&
            exists(&format!("mags-cancelled:{idea}"))?.is_none() &&
            exists(&format!("mags-deleted:{idea}"))?.is_none() &&
            exists(&format!("main-merge:{idea}"))?.is_none() &&
            exists(&format!("main-merge-undone:{idea}"))?.is_none() &&
            exists(&format!("discarded:{idea}"))?.is_none() &&
            tx.query_row("SELECT EXISTS(SELECT 1 FROM ideas WHERE id=?1 AND gate='approved')
              AND EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1)
              AND NOT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND status!='done')
              AND NOT EXISTS(SELECT 1 FROM review_items WHERE idea_id=?1 AND status IN ('pending','sent-back'))",
              [idea],|r|r.get::<_,bool>(0))?;
        if !current {
            tx.execute("INSERT INTO meta(key,value) VALUES(?1,'stale')",[ticket])?;
            tx.commit()?;
            return Ok(None)
        }
        let commit=apply()?;
        let info=serde_json::json!({"commit":commit,"title":title,"at":now_ms()}).to_string();
        tx.execute("INSERT INTO meta(key,value) VALUES(?1,?2),(?3,'started')",params![format!("main-merge:{idea}"),info,ticket])?;
        tx.commit()?;
        Ok(Some(commit))
    }


    /// Reserve a live phone ticket and re-read the complete offer while the
    /// pending row is protected from replacement by a second MCP process.
    pub(crate) fn phone_asset_decision(&self, root: &Path, id: i64, expected: &str, ticket: &str,
                                         decision: &crate::review::ReviewDecision) -> Result<Option<ReviewItem>> {
        use crate::review::ReviewDecision;
        let mut conn=self.conn.lock();
        let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if tx.query_row("SELECT 1 FROM meta WHERE key=?1",[ticket],|_|Ok(())).optional()?.is_some(){return Ok(None)}
        let row=tx.query_row("SELECT id,idea_id,asset_id,kind,role,worktree,path,status,auto_report,auto_pass,notes,feedback,previews,sha256,destination,revision,created_ms FROM review_items WHERE id=?1 AND status='pending'",[id],row_to_review).optional()?;
        let parked = phone_receipt::pending(&tx, id)?;
        let Some(mut item)=row.filter(|i|!parked && worktree_has_revision(&tx, &i.worktree).is_ok_and(|busy| !busy)
            && crate::phone_assets::assigned(&tx,i).unwrap_or(false) && crate::phone_assets::offer(root,i).is_ok_and(|s|crate::phone_assets::digest(&s)==expected)) else {
            tx.execute("INSERT INTO meta(key,value) VALUES(?1,'stale')",[ticket])?;
            tx.commit()?;
            return Ok(None)
        };
        if matches!(decision, ReviewDecision::Accept) {
            // File publication and SQL cannot commit atomically. The exact
            // bytes, private index and recovery record stay on disk until the
            // review, receipt and idempotency key have all committed together.
            let (receipt, dir, included) = match crate::phone_assets::import(root, &item, expected) {
                Ok(result) => result,
                Err(e) => {
                    let outcome = if matches!(e.downcast_ref::<crate::review::ImportFailure>(),
                        Some(crate::review::ImportFailure::Inspect))
                    { "uncertain" } else { "failed" };
                    tx.execute("INSERT INTO meta(key,value) VALUES(?1,?2)", params![ticket,outcome])?;
                    tx.commit()?;
                    return Err(e);
                }
            };
            item.status = ReviewStatus::Imported;
            item.destination = Some(receipt.destination.clone());
            let persist = (|| -> Result<()> {
                anyhow::ensure!(receipt.matches(&item), "Unexpected import receipt");
                let changed = tx.execute(
                    "UPDATE review_items SET status='imported',destination=?2,decided_ms=?3
                     WHERE id=?1 AND status='pending' AND revision=?4 AND sha256=?5",
                    params![id, receipt.destination, now_ms(), item.revision, item.sha256],
                )?;
                anyhow::ensure!(changed == 1, "Review changed during import");
                tx.execute("INSERT INTO meta(key,value) VALUES(?1,?2),(?3,'started')",
                    params![crate::review::ImportReceipt::key(id), serde_json::to_string(&receipt)?, ticket])?;
                tx.commit()?;
                Ok(())
            })();
            if persist.is_err() {
                // A failed COMMIT can have an unknown outcome. Never overwrite
                // a confirmed ticket. The worktree journal independently prevents
                // replay if SQLite remains unavailable.
                let _ = phone_receipt::park(&conn, ticket, &receipt);
                return Err(crate::review::ImportFailure::Inspect.into());
            }
            crate::review::cleanup_import(&item, &included, &dir);
            return Ok(Some(item));
        }
        let (status,note)=match decision {
            ReviewDecision::Accept=>unreachable!(),
            ReviewDecision::Reject{reason}=>(ReviewStatus::Rejected,reason),
            ReviewDecision::SendBack{feedback}=>(ReviewStatus::SentBack,feedback),
        };
        anyhow::ensure!(!note.trim().is_empty()&&note.len()<=4000&&!note.contains('\0'),"Include feedback");
        tx.execute("INSERT INTO meta(key,value) VALUES(?1,'started')",[ticket])?;
        tx.execute("UPDATE review_items SET status=?2,feedback=?3,destination=NULL,decided_ms=?4 WHERE id=?1 AND status='pending'",
            params![id,enum_str(&status),note,now_ms()])?;
        tx.commit()?;
        item.status=status;
        item.destination=None;
        item.feedback=Some(note.clone());
        Ok(Some(item))
    }

    pub fn decide_review(&self, id: i64, status: ReviewStatus, feedback: Option<&str>, destination: Option<&str>) -> Result<()> {
        let expected = if status == ReviewStatus::Pending { "sent-back" } else { "pending" };
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let root: String = tx.query_row("SELECT worktree FROM review_items WHERE id=?1",
            [id], |r| r.get(0))?;
        if expected == "pending" {
            // A concurrent import may have parked a journal since the UI's preflight.
            review_revision::require_idle(&tx, Path::new(&root))?;
            crate::review::require_clear_root(Path::new(&root))?;
            phone_receipt::reconcile(&tx, id, None)?;
        }
        let changed = tx.execute(
            "UPDATE review_items SET status=?2, feedback=COALESCE(?3,feedback), destination=COALESCE(?4,destination), decided_ms=?5 WHERE id=?1 AND status=?6",
            params![id, enum_str(&status), feedback, destination, now_ms(),expected],
        )?;
        anyhow::ensure!(changed == 1, "review changed, refresh before deciding");
        tx.commit()?;
        Ok(())
    }

    // Reserve the exact pending revision before touching files. No competing decision or
    // resubmission can interleave with the move. A failed Git operation may still require
    // manual worktree recovery and must never be retried automatically.
    pub(crate) fn import_pending(&self, item: &ReviewItem, dest: &str, recovery: Option<&crate::review::ImportReceipt>, apply: impl FnOnce() -> Result<(crate::review::ImportReceipt, PathBuf)>, cleanup: impl FnOnce(&Path)) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        review_revision::require_idle(&tx, &item.worktree)?;
        let bound: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM meta WHERE key='plan-v1:'||?1)",
            [&item.idea_id], |row| row.get(0))?;
        anyhow::ensure!(!bound || crate::phone_assets::assigned(&tx, item)?,
            "This task no longer owns the submitted artifact. Refresh the review.");
        let changed = tx.execute(
            "UPDATE review_items SET status='imported', destination=?2, decided_ms=?3
             WHERE id=?1 AND status='pending' AND revision=?4 AND sha256=?5",
            params![item.id, dest, now_ms(), item.revision, item.sha256],
        )?;
        anyhow::ensure!(changed == 1, "review changed, refresh before importing");
        // Consume only the exact parked receipt. An error below rolls back
        // the ticket transition along with the rest of the review.
        phone_receipt::reconcile(&tx, item.id, recovery)?;
        let (receipt, dir) = apply()?;
        // Once Git has committed, an unconfirmed SQLite receipt must never
        // turn into a replay. Keep the worktree journal for reconciliation.
        let persist = (|| -> Result<()> {
            tx.execute("INSERT INTO meta(key,value) VALUES(?1,?2)",
                params![crate::review::ImportReceipt::key(item.id),serde_json::to_string(&receipt)?])?;
            tx.commit()?;
            Ok(())
        })();
        persist.map_err(|_| crate::review::ImportFailure::Inspect)?;
        // Keep the connection reserved until matching staged inputs are gone.
        cleanup(&dir);
        Ok(())
    }

    /// Asset ids (blueprint manifest ids) accepted for an idea.
    pub fn accepted_assets(&self, idea: &str) -> Result<std::collections::BTreeSet<String>> {
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT DISTINCT asset_id FROM review_items WHERE idea_id=?1 AND asset_id IS NOT NULL AND status IN ('accepted','imported')",
            )?;
            let rows = st.query_map([idea], |r| r.get::<_, String>(0))?;
            rows.collect()
        })
    }

    pub fn max_review_id(&self) -> Result<i64> {
        self.with(|c| c.query_row("SELECT COALESCE(MAX(id),0) FROM review_items", [], |r| r.get(0)))
    }

    // -------------------------------------------------------------- pitches

    pub fn insert_pitch(&self, title: &str, body: &str, cost: &serde_json::Value) -> Result<i64> {
        self.with(|c| Self::insert_pitch_row(c, title, body, cost, now_ms()))
    }

    fn insert_pitch_row(
        conn: &Connection, title: &str, body: &str, cost: &serde_json::Value, created_ms: i64,
    ) -> rusqlite::Result<i64> {
        conn.execute(
            "INSERT INTO pitches(title,body,cost,status,created_ms) VALUES(?1,?2,?3,'new',?4)",
            params![title, body, cost.to_string(), created_ms],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// A completed turn and its pitches must become visible together.
    pub(crate) fn record_ideation_reply(
        &self, thread: &str, turn: &str, reply: &str,
        pitches: &[(String, String, serde_json::Value)],
    ) -> Result<Option<Vec<i64>>> {
        anyhow::ensure!(!thread.is_empty() && !turn.is_empty(), "Ideation turn identity is missing");
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let created_ms = now_ms();
        if tx.execute(
            "INSERT INTO ideation_replies(thread_id,turn_id,reply,created_ms) VALUES(?1,?2,?3,?4)
             ON CONFLICT(thread_id,turn_id) DO NOTHING",
            params![thread, turn, reply, created_ms],
        )? == 0 {
            return Ok(None);
        }
        let reply_id = tx.last_insert_rowid();
        let ids = pitches.iter()
            .map(|(title, body, cost)| Self::insert_pitch_row(&tx, title, body, cost, created_ms))
            .collect::<rusqlite::Result<Vec<_>>>()?;
        tx.execute(
            "UPDATE ideation_replies SET pitch_ids=?2 WHERE id=?1",
            params![reply_id, serde_json::to_string(&ids)?],
        )?;
        tx.commit()?;
        Ok(Some(ids))
    }

    pub fn latest_ideation_reply(&self) -> Result<Option<String>> {
        self.with(|c| c.query_row("SELECT reply FROM ideation_replies ORDER BY id DESC LIMIT 1", [], |r| r.get(0)).optional())
    }

    pub fn pitches(&self) -> Result<Vec<PitchRow>> {
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT id,title,body,cost,status,reason,promoted_idea,created_ms FROM pitches ORDER BY id DESC",
            )?;
            let rows = st.query_map([], |r| {
                Ok(PitchRow {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    body: r.get(2)?,
                    cost: json_parse(&r.get::<_, String>(3)?)?,
                    status: r.get(4)?,
                    reason: r.get(5)?,
                    promoted_idea: r.get(6)?,
                    created_ms: r.get(7)?,
                })
            })?;
            rows.collect()
        })
    }

    pub fn set_pitch_status(&self, id: i64, status: &str, reason: Option<&str>, idea: Option<&str>) -> Result<()> {
        self.with(|c| {
            c.execute(
                "UPDATE pitches SET status=?2, reason=COALESCE(?3,reason), promoted_idea=COALESCE(?4,promoted_idea) WHERE id=?1",
                params![id, status, reason, idea],
            )
            .map(|_| ())
        })
    }

    // ------------------------------------------------------------ telemetry

    pub fn telemetry(&self, idea: Option<&str>, task: Option<&str>, role: Option<Role>, kind: &str, value: Option<f64>, data: Option<&serde_json::Value>) -> Result<()> {
        self.with(|c| {
            c.execute(
                "INSERT INTO telemetry(ts_ms,idea_id,task_id,role,kind,value,data) VALUES(?1,?2,?3,?4,?5,?6,?7)",
                params![now_ms(), idea, task, role.map(|r| r.dir()), kind, value, data.map(|d| d.to_string())],
            )
            .map(|_| ())
        })
    }

    pub fn telemetry_sum(&self, kind: &str, since_ms: i64) -> Result<f64> {
        self.with(|c| {
            c.query_row(
                "SELECT COALESCE(SUM(value),0) FROM telemetry WHERE kind=?1 AND ts_ms>=?2",
                params![kind, since_ms],
                |r| r.get(0),
            )
        })
    }

    pub fn report_progress(&self, role: Role, idea: Option<&str>, message: &str, percent: Option<i64>) -> Result<i64> {
        self.with(|c| {
            c.execute(
                "INSERT INTO progress(ts_ms,role,idea_id,message,percent) VALUES(?1,?2,?3,?4,?5)",
                params![now_ms(), role.dir(), idea, message, percent],
            )?;
            Ok(c.last_insert_rowid())
        })
    }

    // -------------------------------------------------------------- backlog

    /// Append a request to the end of the backlog.
    pub fn backlog_add(&self, prompt: &str, labels: &[String], refs: &[PathBuf], priority: i64) -> Result<i64> {
        self.add_backlog_row(prompt,labels,refs,priority,false)
    }

    pub(crate) fn backlog_add_intake(&self, prompt: &str, labels: &[String], refs: &[PathBuf], priority: i64) -> Result<i64> {
        self.add_backlog_row(prompt,labels,refs,priority,true)
    }

    fn add_backlog_row(&self, prompt: &str, labels: &[String], refs: &[PathBuf], priority: i64, intake: bool) -> Result<i64> {
        let mut conn = self.conn.lock();
        if intake { durable::sync_writes(&conn)?; }
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let id = Self::backlog_insert(&tx, prompt, labels, refs, priority)?;
        if intake { registration::queue(&tx, "backlog", id)?; }
        tx.commit()?;
        Ok(id)
    }

    pub(crate) fn backlog_insert(c: &Connection, prompt: &str, labels: &[String], refs: &[PathBuf], priority: i64) -> rusqlite::Result<i64> {
        let pos: i64 = c.query_row("SELECT COALESCE(MAX(position),0)+1 FROM backlog", [], |r| r.get(0))?;
        c.execute(
            "INSERT INTO backlog(position,prompt,labels,refs,priority,status,created_ms) VALUES(?1,?2,?3,?4,?5,'queued',?6)",
            params![pos, prompt, serde_json::to_string(labels).unwrap(), serde_json::to_string(refs).unwrap(), priority.clamp(1, 5), now_ms()],
        )?;
        Ok(c.last_insert_rowid())
    }

    /// Every backlog item in queue order.
    pub fn backlog_items(&self) -> Result<Vec<BacklogItem>> {
        self.with(|c| {
            let mut st = c.prepare(&format!("SELECT {BACKLOG_COLS} FROM backlog ORDER BY position, id"))?;
            let rows = st.query_map([], row_to_backlog)?;
            rows.collect()
        })
    }

    pub fn backlog_item(&self, id: i64) -> Result<Option<BacklogItem>> {
        self.with(|c| c.query_row(&format!("SELECT {BACKLOG_COLS} FROM backlog WHERE id=?1"), [id], row_to_backlog).optional())
    }

    /// The first queued item (lowest position).
    pub fn backlog_next(&self) -> Result<Option<BacklogItem>> {
        self.with(|c| {
            c.query_row(&format!("SELECT {BACKLOG_COLS} FROM backlog WHERE status='queued' ORDER BY position, id LIMIT 1"), [], row_to_backlog)
                .optional()
        })
    }

    /// Move a queued item up (`delta < 0`) or down among the queued items.
    pub fn backlog_move(&self, id: i64, delta: i64) -> Result<bool> {
        let queued: Vec<BacklogItem> = self.backlog_items()?.into_iter().filter(|i| i.status == BacklogStatus::Queued).collect();
        let Some(ix) = queued.iter().position(|i| i.id == id) else { return Ok(false) };
        let target = ix as i64 + delta.signum();
        if target < 0 || target as usize >= queued.len() {
            return Ok(false);
        }
        let (a, b) = (&queued[ix], &queued[target as usize]);
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        tx.execute("UPDATE backlog SET position=?2 WHERE id=?1", params![a.id, b.position])?;
        tx.execute("UPDATE backlog SET position=?2 WHERE id=?1", params![b.id, a.position])?;
        tx.commit()?;
        Ok(true)
    }

    /// Remove an item that is not running.
    pub fn backlog_remove(&self, id: i64) -> Result<bool> {
        self.with(|c| c.execute("DELETE FROM backlog WHERE id=?1 AND status!='running'", [id]).map(|n| n > 0))
    }

    /// Update status (stamps started/finished times) and optionally the idea / note.
    pub fn backlog_set_status(&self, id: i64, status: BacklogStatus, idea: Option<&str>, note: Option<&str>) -> Result<()> {
        let now = now_ms();
        self.with(|c| {
            c.execute(
                "UPDATE backlog SET status=?2, idea_id=COALESCE(?3,idea_id), note=COALESCE(?4,note),
                   started_ms=CASE WHEN ?2='running' THEN COALESCE(started_ms,?5) ELSE started_ms END,
                   finished_ms=CASE WHEN ?2 IN ('done','failed','skipped') THEN ?5 WHEN ?2='queued' THEN NULL ELSE finished_ms END
                 WHERE id=?1",
                params![id, enum_str(&status), idea, note, now],
            )
            .map(|_| ())
        })
    }

    /// Meta keys with a prefix (e.g. `main-merge:`), as (key, value).
    pub fn meta_prefixed(&self, prefix: &str) -> Result<Vec<(String, String)>> {
        self.with(|c| {
            let mut st = c.prepare("SELECT key,value FROM meta WHERE substr(key,1,length(?1))=?1 ORDER BY key")?;
            let rows = st.query_map([prefix], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })
    }

    pub fn meta_delete(&self, key: &str) -> Result<()> {
        self.with(|c| c.execute("DELETE FROM meta WHERE key=?1", [key]).map(|_| ()))
    }

    /// Remove a meta value only when it still holds the supplied snapshot.
    pub fn meta_delete_matching(&self, key: &str, expected: &str) -> Result<()> {
        self.with(|c| {
            c.execute("DELETE FROM meta WHERE key=?1 AND value=?2", params![key, expected])
                .map(|_| ())
        })
    }

    /// Progress rows newer than `after_id`: (id, ts, role, idea, message, percent).
    #[allow(clippy::type_complexity)]
    pub fn progress_since(&self, after_id: i64) -> Result<Vec<(i64, i64, String, Option<String>, String, Option<i64>)>> {
        self.with(|c| {
            let mut st = c.prepare(
                "SELECT id,ts_ms,role,idea_id,message,percent FROM progress WHERE id>?1 ORDER BY id LIMIT 500",
            )?;
            let rows = st.query_map([after_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?;
            rows.collect()
        })
    }
}

fn row_to_idea(r: &rusqlite::Row<'_>) -> rusqlite::Result<IdeaRow> {
    Ok(IdeaRow {
        id: r.get(0)?,
        seq: r.get(1)?,
        title: r.get(2)?,
        prompt: r.get(3)?,
        kind: r.get(4)?,
        gate: enum_parse(&r.get::<_, String>(5)?)?,
        blueprint: match r.get::<_, Option<String>>(6)? {
            Some(s) => Some(json_parse(&s)?),
            None => None,
        },
        constraints: json_parse(&r.get::<_, String>(7)?)?,
        source: r.get(8)?,
        created_ms: r.get(9)?,
    })
}

fn row_to_checkpoint(r: &rusqlite::Row<'_>) -> rusqlite::Result<CheckpointRow> {
    Ok(CheckpointRow {
        id: r.get(0)?,
        idea_id: r.get(1)?,
        task_id: r.get(2)?,
        step: r.get(3)?,
        label: r.get(4)?,
        worktree: PathBuf::from(r.get::<_, String>(5)?),
        ref_name: r.get(6)?,
        commit_oid: r.get(7)?,
        thread_id: r.get(8)?,
        next_turn_id: r.get(9)?,
        state: json_parse(&r.get::<_, String>(10)?)?,
        created_ms: r.get(11)?,
    })
}

fn row_to_review(r: &rusqlite::Row<'_>) -> rusqlite::Result<ReviewItem> {
    let role: String = r.get(4)?;
    Ok(ReviewItem {
        id: r.get(0)?,
        idea_id: r.get(1)?,
        asset_id: r.get(2)?,
        kind: enum_parse(&r.get::<_, String>(3)?)?,
        role: role
            .parse()
            .map_err(|e: String| rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, e.into()))?,
        worktree: PathBuf::from(r.get::<_, String>(5)?),
        path: r.get(6)?,
        status: enum_parse(&r.get::<_, String>(7)?)?,
        auto_report: json_parse(&r.get::<_, String>(8)?)?,
        auto_pass: r.get(9)?,
        notes: r.get(10)?,
        feedback: r.get(11)?,
        previews: json_parse(&r.get::<_, String>(12)?)?,
        sha256: r.get(13)?,
        destination: r.get(14)?,
        revision: r.get(15)?,
        created_ms: r.get(16)?,
    })
}

pub fn slugify(s: &str, max: usize) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
        if out.len() >= max {
            break;
        }
    }
    let out = out.trim_matches('-').to_owned();
    if out.is_empty() {
        "untitled".into()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simultaneous_open_of_fresh_studio_database() {
        const CLIENTS: usize = 6;
        let root = tempfile::tempdir().unwrap();
        for attempt in 0..4 {
            let path = root.path().join(format!("attempt-{attempt}")).join("studio.db");
            let start = std::sync::Barrier::new(CLIENTS);
            std::thread::scope(|scope| {
                for client in 0..CLIENTS {
                    let path = &path;
                    let start = &start;
                    scope.spawn(move || {
                        start.wait();
                        let db = Db::open(path).unwrap();
                        assert_eq!(db.journal_mode().unwrap(), "wal");
                        db.meta_set(&format!("test-client-{client}"), "ready").unwrap();
                    });
                }
            });
            let reopened = Db::open(&path).unwrap();
            assert_eq!(reopened.meta_get("orchestration-v1").unwrap().as_deref(), Some("1"));
            for client in 0..CLIENTS {
                assert_eq!(reopened.meta_get(&format!("test-client-{client}")).unwrap().as_deref(), Some("ready"));
            }
        }
    }

    #[test]
    fn ideation_reply_and_pitches_are_atomic_and_idempotent() {
        let db = Db::open_in_memory().unwrap();
        let pitches = [
            ("Pier".into(), "Use the beacon.".into(), serde_json::json!({"scripts": 1})),
            ("Harbor".into(), "Use the old gate.".into(), serde_json::json!({"models": 1})),
        ];
        db.with(|c| c.execute_batch(
            "CREATE TRIGGER interrupt_pitch BEFORE INSERT ON pitches WHEN NEW.title='Harbor'
             BEGIN SELECT RAISE(ABORT, 'write interrupted'); END;"
        )).unwrap();
        assert!(db.record_ideation_reply("thread", "turn", "Two ideas", &pitches).is_err());
        assert!(db.pitches().unwrap().is_empty());
        assert!(db.latest_ideation_reply().unwrap().is_none());
        db.with(|c| c.execute_batch("DROP TRIGGER interrupt_pitch")).unwrap();

        let ids = db.record_ideation_reply("thread", "turn", "Two ideas", &pitches).unwrap().unwrap();
        assert_eq!(ids.len(), 2);
        assert_eq!(db.record_ideation_reply("thread", "turn", "Duplicate", &pitches).unwrap(), None);
        assert_eq!(db.latest_ideation_reply().unwrap().as_deref(), Some("Two ideas"));
        assert_eq!(db.pitches().unwrap().len(), 2);
        assert_eq!(db.record_ideation_reply("thread", "later", "No new pitch this time", &[]).unwrap(), Some(vec![]));
        assert_eq!(db.latest_ideation_reply().unwrap().as_deref(), Some("No new pitch this time"));
    }

    #[test]
    fn checked_merge_pin_timestamp_and_proof_are_atomic() {
        let db = Db::open_in_memory().unwrap();
        db.record_merge_checks("a", "1", "before", "first-proof").unwrap();
        db.with(|c| c.execute_batch(
            "CREATE TRIGGER interrupted BEFORE UPDATE ON meta WHEN NEW.key='merge-done:a'
             BEGIN SELECT RAISE(ABORT, 'write interrupted'); END;"
        )).unwrap();
        assert!(db.record_merge_checks("a", "2", "after", "lost-proof").is_err());
        assert_eq!(db.meta_get("phone-merge-pin:a").unwrap().as_deref(), Some("1:before"));
        assert_eq!(db.meta_get("merge-done:a").unwrap().as_deref(), Some("1"));
        assert_eq!(db.meta_get("verified-v1:a").unwrap().as_deref(), Some("first-proof"));
        db.record_merge_checks("b", "3", "other", "other-proof").unwrap();
        assert_eq!(db.meta_get("phone-merge-pin:b").unwrap().as_deref(), Some("3:other"));
        assert_eq!(db.meta_get("verified-v1:b").unwrap().as_deref(), Some("other-proof"));
        assert_eq!(db.meta_get("merge-done:b").unwrap().as_deref(), Some("3"));
    }

    #[test]
    fn phone_requests_changes_or_rejects_only_the_plan_that_was_reviewed() {
        use sha2::{Digest, Sha256};
        let db = Db::open_in_memory().unwrap();
        let id = db.create_idea("Test","feature","Full-Feature",None).unwrap();
        let bp = crate::blueprint::tests::sample();
        db.set_blueprint(&id, &bp).unwrap();
        db.set_gate(&id, GateState::AwaitingApproval).unwrap();
        let hash = Sha256::digest(serde_json::to_vec(&bp).unwrap()).iter().map(|b|format!("{b:02x}")).collect::<String>();
        assert!(db.review_from_phone(&id,"request","wrong",Some("adjust")).is_err());
        assert!(db.review_from_phone(&id,"request",&hash,Some(" ")).is_err());
        assert!(db.meta_get("request").unwrap().is_none());
        db.review_from_phone(&id,"request",&hash,Some("Keep the camera fixed")).unwrap();
        let updated = db.idea(&id).unwrap().unwrap();
        assert_eq!(updated.gate, GateState::Revising);
        assert_eq!(updated.constraints, vec!["Keep the camera fixed"]);
        assert!(db.save_tasks(&id,&[],Some(("approve",&hash))).is_err());
        db.set_gate(&id, GateState::AwaitingApproval).unwrap();
        assert!(db.review_from_phone(&id,"request",&hash,None).is_err());
        db.review_from_phone(&id,"decline",&hash,None).unwrap();
        assert_eq!(db.idea(&id).unwrap().unwrap().gate, GateState::Rejected);
        assert!(db.save_tasks(&id,&[],Some(("approve",&hash))).is_err());
    }

    #[test]
    fn paired_desktop_starts_and_approves_only_once() {
        use sha2::{Digest,Sha256};
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("studio.db")).unwrap();
        let start = || db.create_idea_once("Test","feature","Full-Feature",None,Some("phone1")).unwrap();
        let id = start().unwrap();
        assert!(start().is_none());
        let blueprint = crate::blueprint::tests::sample();
        db.set_blueprint(&id, &blueprint).unwrap();
        let nodes: Vec<_> = blueprint.to_dag().unwrap().nodes().cloned().collect();
        let hash = Sha256::digest(serde_json::to_vec(&blueprint).unwrap()).iter().map(|b|format!("{b:02x}")).collect::<String>();
        assert!(db.save_tasks(&id,&nodes,Some(("phone2",&hash))).is_err());
        db.set_gate(&id, GateState::AwaitingApproval).unwrap();
        assert!(db.save_tasks(&id,&nodes,Some(("phone2","stale"))).is_err());
        assert!(db.meta_get("phone2").unwrap().is_none());
        db.save_tasks(&id,&nodes,Some(("phone2",&hash))).unwrap();
        assert!(db.save_tasks(&id,&nodes,Some(("phone3",&hash))).is_err());
        assert_eq!(db.idea(&id).unwrap().unwrap().gate, GateState::Approved);
    }

    #[test]
    fn retry_restores_only_failed_chain_once() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("studio.db")).unwrap();
        let idea = db.create_idea("Test", "retry", "full-feature", None).unwrap();
        let dag = crate::blueprint::tests::sample().to_dag().unwrap();
        let mut nodes: Vec<_> = dag.nodes().cloned().collect();
        let ids: Vec<_> = nodes.iter().map(|n| n.id.clone()).collect();
        nodes[0].status = TaskStatus::Done;
        nodes[1].status = TaskStatus::Failed;
        nodes[2].status = TaskStatus::Cancelled;
        nodes[2].deps = vec![ids[1].clone()];
        nodes[3].status = TaskStatus::Cancelled;
        nodes[3].deps.clear();
        db.upsert_tasks(&idea, &nodes).unwrap();
        db.bump_retry(&idea, &ids[1]).unwrap();
        assert_eq!(db.retry_failed_tasks(&idea).unwrap(), 0);
        db.set_gate(&idea, GateState::Approved).unwrap();
        let state = db.with(|c| c.query_row("SELECT COALESCE(group_concat(s,'|'),'') FROM (SELECT task_id||'.'||status||'.'||attempts||'.'||updated_ms AS s FROM tasks WHERE idea_id=? ORDER BY task_id)", [&idea], |r| r.get::<_,String>(0))).unwrap();
        use sha2::Digest;
        let digest: String = sha2::Sha256::digest(state).iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(db.retry_failed_revision(&idea,Some(("ticket","stale"))).unwrap(),0);
        assert_eq!(db.retry_failed_revision(&idea,Some(("ticket",&digest))).unwrap(),2);
        assert_eq!(db.retry_failed_revision(&idea,Some(("ticket",&digest))).unwrap(),0);
        assert_eq!(db.meta_get("mags-desktop-retry:ticket").unwrap(),Some(format!("{idea}:{digest}")));
        assert_eq!(db.retry_failed_tasks(&idea).unwrap(), 0);
        assert_eq!(db.bump_retry(&idea, &ids[1]).unwrap(), 1);
        let statuses: Vec<_> = db.tasks(&idea).unwrap().into_iter().map(|(n, _, _)| n.status).collect();
        assert_eq!(statuses, [TaskStatus::Done, TaskStatus::Pending, TaskStatus::Pending, TaskStatus::Cancelled]);
    }

    #[test]
    fn wal_ideas_tasks_reviews() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join(".gamedev-studio/studio.db")).unwrap();
        assert_eq!(db.journal_mode().unwrap().to_lowercase(), "wal");
        let id = db.create_idea("Grapple Hook!", "add a grapple hook", "full-feature", None).unwrap();
        assert_eq!(id, "idea-0001-grapple-hook");
        let bp = crate::blueprint::tests::sample();
        db.set_blueprint(&id, &bp).unwrap();
        db.set_gate(&id, GateState::AwaitingApproval).unwrap();
        let row = db.idea(&id).unwrap().unwrap();
        assert_eq!(row.gate, GateState::AwaitingApproval);
        assert_eq!(row.blueprint.unwrap().title, "Grapple Hook");

        let dag = bp.to_dag().unwrap();
        let nodes: Vec<_> = dag.nodes().cloned().collect();
        db.upsert_tasks(&id, &nodes).unwrap();
        db.set_task_status(&id, "core", TaskStatus::Done).unwrap();
        assert_eq!(db.bump_retry(&id, "core").unwrap(), 1);
        assert_eq!(db.bump_retry(&id, "core").unwrap(), 2);
        let tasks = db.tasks(&id).unwrap();
        assert_eq!(tasks.len(), 4);
        assert_eq!(tasks[0].0.status, TaskStatus::Done);

        assert_eq!(db.task_turn(&id, "core").unwrap(), None);
        db.set_task_thread(&id, "core", "thread-1", None).unwrap();
        assert_eq!(db.task_turn(&id, "core").unwrap(), None);
        db.set_task_thread(&id, "core", "thread-1", Some("turn-2")).unwrap();
        db.set_task_summary(&id, "core", "STATUS: DONE").unwrap();
        let core = db.tasks(&id).unwrap().into_iter().find(|(node, _, _)| node.id == "core").unwrap();
        assert_eq!(core.2.as_deref(), Some("STATUS: DONE"));
        assert_eq!(db.task_turn(&id, "core").unwrap(), Some(("thread-1".into(), "turn-2".into())));
        assert_eq!(db.task_turn("other-workflow", "core").unwrap(), None);

        let r1 = db
            .insert_review_item(&id, Some("hook-model"), AssetKind::Model, Role::Modeling3d, dir.path(), "_Staging/x/models/hook.glb", &serde_json::json!({}), true, "", &[], "abc")
            .unwrap();
        let r2 = db
            .insert_review_item(&id, Some("hook-model"), AssetKind::Model, Role::Modeling3d, dir.path(), "_Staging/x/models/hook.glb", &serde_json::json!({}), true, "v2", &[], "def")
            .unwrap();
        assert_eq!(db.review_item(r1).unwrap().unwrap().status, ReviewStatus::Superseded);
        assert_eq!(db.review_item(r2).unwrap().unwrap().revision, 2);
        assert_eq!(db.latest_asset_review(&id, "hook-model").unwrap().unwrap().id, r2);
        assert!(db.latest_asset_review("unrelated-idea", "hook-model").unwrap().is_none());
        assert!(db.latest_asset_review(&id, "unsubmitted").unwrap().is_none());
        assert!(db.accepted_assets(&id).unwrap().is_empty());
        db.decide_review(r2, ReviewStatus::Accepted, None, Some("Assets/_Project/Art/Models/x/hook.glb")).unwrap();
        assert!(db.accepted_assets(&id).unwrap().contains("hook-model"));
        assert_eq!(db.latest_asset_review(&id, "hook-model").unwrap().unwrap().status, ReviewStatus::Accepted);
        assert_eq!(db.review_items(Some(ReviewStatus::Pending)).unwrap().len(), 0);
    }

    #[test]
    fn backlog_queue_order_and_status() {
        let db = Db::open_in_memory().unwrap();
        let a = db.backlog_add("add a dash", &[], &[], 2).unwrap();
        let b = db.backlog_add("quick: jump 7", &["bug".into()], &[PathBuf::from("ref.png")], 9).unwrap();
        let c = db.backlog_add("footsteps", &[], &[], 3).unwrap();
        let ids = |db: &Db| db.backlog_items().unwrap().into_iter().map(|i| i.id).collect::<Vec<_>>();
        assert_eq!(ids(&db), vec![a, b, c]);
        assert_eq!(db.backlog_item(b).unwrap().unwrap().priority, 5, "priority clamped");
        assert_eq!(db.backlog_item(b).unwrap().unwrap().refs, vec![PathBuf::from("ref.png")]);
        assert!(db.backlog_move(c, -1).unwrap());
        assert_eq!(ids(&db), vec![a, c, b]);
        assert!(!db.backlog_move(a, -1).unwrap(), "already first");
        assert_eq!(db.backlog_next().unwrap().unwrap().id, a);

        db.backlog_set_status(a, BacklogStatus::Running, None, None).unwrap();
        let ra = db.backlog_item(a).unwrap().unwrap();
        assert!(ra.started_ms.is_some() && ra.finished_ms.is_none());
        assert!(!db.backlog_remove(a).unwrap(), "running items stay");
        assert_eq!(db.backlog_next().unwrap().unwrap().id, c, "running items are skipped");
        // moving ignores non-queued neighbours
        assert!(db.backlog_move(b, -1).unwrap());
        assert_eq!(db.backlog_next().unwrap().unwrap().id, b);
        db.backlog_set_status(a, BacklogStatus::Done, Some("idea-0001-dash"), Some("merged")).unwrap();
        let ra = db.backlog_item(a).unwrap().unwrap();
        assert_eq!((ra.status, ra.idea_id.as_deref(), ra.note.as_deref()), (BacklogStatus::Done, Some("idea-0001-dash"), Some("merged")));
        assert!(ra.finished_ms.is_some() && ra.status.is_terminal());
        assert!(db.backlog_remove(c).unwrap());
        assert_eq!(ids(&db), vec![a, b]);

        db.meta_set("main-merge:x", "1").unwrap();
        db.meta_set("main-merge:y", "2").unwrap();
        db.meta_set("other", "3").unwrap();
        assert_eq!(db.meta_prefixed("main-merge:").unwrap().len(), 2);
        db.meta_delete("main-merge:x").unwrap();
        assert_eq!(db.meta_prefixed("main-merge:").unwrap(), vec![("main-merge:y".to_string(), "2".to_string())]);
    }

    #[test]
    fn slugs() {
        assert_eq!(slugify("  Grapple -- Hook v2!! ", 32), "grapple-hook-v2");
        assert_eq!(slugify("???", 32), "untitled");
    }
}
