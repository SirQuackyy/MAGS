//! Model routing per agent role (plus Quick Edit and the ideation chat) and A/B runs.
//!
//! Each Codex thread gets a model on `thread/start` and a model + reasoning effort on every
//! `turn/start` (both are "this turn and subsequent turns" overrides in the 0.177.0 schema;
//! `thread/start` has no effort field). The choice for a route is resolved per field, most
//! specific scope first:
//!
//! 1. an explicit per-idea override (an A/B arm),
//! 2. the project's `.gamedev-agent/project.toml` `[models]` table — the route's keys, then `default`,
//! 3. this machine's `config.toml` (`codex.routes`, then the legacy `codex.role_models`),
//! 4. the machine default (`codex.model` / `codex.effort`), else Codex's own default.
//!
//! Routes: the 8 roles by their folder name, `quick-edit` (falls back to `unity-systems`) and
//! `ideation-chat` (the ideation conversation; falls back to `ideation-generalist`).
//!
//! The `model/list` catalog is cached in the studio data dir so Settings can offer models (and
//! each model's supported reasoning efforts) before Codex is signed in; an effort the chosen
//! model does not advertise is dropped instead of failing the turn.

use crate::codex::protocol::ModelInfo;
use crate::config::StudioConfig;
use crate::db::Db;
use crate::roles::{Role, ALL_ROLES};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Model + reasoning effort; `None` = inherit from the next scope.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelChoice {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// `"local"` = the machine's local model server (see `crate::local_models`), `"cloud"` =
    /// Codex's own provider; `None` = inherit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
}

fn clean(v: Option<&str>) -> Option<String> {
    let v = v?.trim();
    if v.is_empty() || v.eq_ignore_ascii_case("default") || v.eq_ignore_ascii_case("inherit") {
        None
    } else {
        Some(v.to_owned())
    }
}

impl ModelChoice {
    pub fn new(model: Option<&str>, effort: Option<&str>) -> Self {
        Self { model: clean(model), effort: clean(effort), provider: None }
    }

    /// Same, with a provider (`local` / `cloud`; anything else is dropped).
    pub fn with_provider(mut self, provider: Option<&str>) -> Self {
        self.provider = clean(provider).map(|p| p.to_ascii_lowercase()).filter(|p| p == crate::local_models::LOCAL || p == crate::local_models::CLOUD);
        self
    }

    pub fn is_local(&self) -> bool {
        self.provider.as_deref() == Some(crate::local_models::LOCAL)
    }

    pub fn is_empty(&self) -> bool {
        self.model.is_none() && self.effort.is_none() && self.provider.is_none()
    }

    /// `gpt-x · high`, `gpt-x`, `effort high`, or `default` (prefixed `local · ` on the local server).
    pub fn label(&self) -> String {
        let base = match (&self.model, &self.effort) {
            (Some(m), Some(e)) => format!("{m} · {e}"),
            (Some(m), None) => m.clone(),
            (None, Some(e)) => format!("default model · {e}"),
            (None, None) => "default".into(),
        };
        if self.is_local() {
            format!("local · {base}")
        } else {
            base
        }
    }

    fn normalized(&self) -> Self {
        Self::new(self.model.as_deref(), self.effort.as_deref()).with_provider(self.provider.as_deref())
    }
}

/// Where a resolved field came from (shown next to each row in Settings → Models).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Override,
    Project(String),
    ProjectDefault,
    Machine(String),
    MachineLegacy,
    MachineDefault,
    /// Nothing configured: Codex picks (its configured / catalog default).
    Codex,
}

impl Source {
    pub fn label(&self) -> String {
        match self {
            Source::Override => "A/B override".into(),
            Source::Project(k) => format!("project.toml [models].{k}"),
            Source::ProjectDefault => "project.toml [models].default".into(),
            Source::Machine(k) => format!("this machine ({k})"),
            Source::MachineLegacy => "this machine (per-agent model)".into(),
            Source::MachineDefault => "this machine (default)".into(),
            Source::Codex => "Codex default".into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Route {
    Role(Role),
    QuickEdit,
    IdeationChat,
}

impl Route {
    /// The 10 rows of Settings → Models.
    pub fn all() -> Vec<Route> {
        let mut v: Vec<Route> = ALL_ROLES.iter().map(|r| Route::Role(*r)).collect();
        v.push(Route::QuickEdit);
        v.push(Route::IdeationChat);
        v
    }

    pub fn key(self) -> String {
        match self {
            Route::Role(r) => r.dir().to_owned(),
            Route::QuickEdit => "quick-edit".into(),
            Route::IdeationChat => "ideation-chat".into(),
        }
    }

    pub fn label(self) -> String {
        match self {
            Route::Role(r) => r.display_name().to_owned(),
            Route::QuickEdit => "Quick Edit".into(),
            Route::IdeationChat => "Ideation chat".into(),
        }
    }

    pub fn from_key(key: &str) -> Option<Route> {
        match key {
            "quick-edit" => Some(Route::QuickEdit),
            "ideation-chat" => Some(Route::IdeationChat),
            k => k.parse::<Role>().ok().map(Route::Role),
        }
    }

    /// Route keys consulted, most specific first.
    pub fn chain(self) -> Vec<String> {
        match self {
            Route::Role(r) => vec![r.dir().to_owned()],
            Route::QuickEdit => vec!["quick-edit".into(), Role::UnitySystems.dir().into()],
            Route::IdeationChat => vec!["ideation-chat".into(), Role::IdeationGeneralist.dir().into()],
        }
    }

    /// The route of a session: Quick Edit ideas and the idea-less ideation chat get their own rows.
    pub fn for_session(role: Role, idea: Option<&str>, quick_edit: bool) -> Route {
        match (role, idea) {
            (Role::IdeationGeneralist, None) => Route::IdeationChat,
            (Role::UnitySystems, Some(_)) if quick_edit => Route::QuickEdit,
            (r, _) => Route::Role(r),
        }
    }
}

// --------------------------------------------------------------- project [models]

/// `[models]` in `.gamedev-agent/project.toml`: `default` plus route keys, each either a model
/// name (`qa-telemetry = "gpt-5-mini"`) or `{ model = "…", effort = "…" }`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectModels {
    pub default: ModelChoice,
    pub routes: BTreeMap<String, ModelChoice>,
}

fn choice_from_toml(v: &toml::Value) -> Option<ModelChoice> {
    match v {
        toml::Value::String(m) => Some(ModelChoice::new(Some(m), None)),
        toml::Value::Table(t) => Some(
            ModelChoice::new(t.get("model").and_then(|v| v.as_str()), t.get("effort").and_then(|v| v.as_str())).with_provider(t.get("provider").and_then(|v| v.as_str())),
        ),
        _ => None,
    }
}

impl ProjectModels {
    pub fn from_table(t: &toml::Table) -> Self {
        let mut out = Self::default();
        for (k, v) in t {
            let Some(c) = choice_from_toml(v) else { continue };
            if c.is_empty() {
                continue;
            }
            if k == "default" {
                out.default = c;
            } else if Route::from_key(k).is_some() {
                out.routes.insert(k.clone(), c);
            }
        }
        out
    }

    pub fn to_table(&self) -> toml::Table {
        let mut t = toml::Table::new();
        let mut put = |k: &str, c: &ModelChoice| {
            let mut e = toml::Table::new();
            if let Some(m) = &c.model {
                e.insert("model".into(), toml::Value::String(m.clone()));
            }
            if let Some(x) = &c.effort {
                e.insert("effort".into(), toml::Value::String(x.clone()));
            }
            if let Some(x) = &c.provider {
                e.insert("provider".into(), toml::Value::String(x.clone()));
            }
            if !e.is_empty() {
                t.insert(k.to_owned(), toml::Value::Table(e));
            }
        };
        put("default", &self.default);
        for (k, c) in &self.routes {
            put(k, c);
        }
        t
    }

    pub fn is_empty(&self) -> bool {
        self.default.is_empty() && self.routes.values().all(ModelChoice::is_empty)
    }

    fn path(root: &Path) -> PathBuf {
        crate::capabilities::ProjectCapabilities::path(root)
    }

    /// Missing file or table → empty. A broken file is an error.
    pub fn load(root: &Path) -> Result<Self> {
        let p = Self::path(root);
        let text = match std::fs::read_to_string(&p) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e).with_context(|| format!("reading {}", p.display())),
        };
        let doc: toml::Table = toml::from_str(&text).with_context(|| format!("parsing {}", p.display()))?;
        Ok(doc.get("models").and_then(|v| v.as_table()).map(Self::from_table).unwrap_or_default())
    }

    /// Write `[models]` (or remove it when empty), keeping every other table and the file's
    /// leading comment block.
    pub fn save(&self, root: &Path) -> Result<()> {
        let p = Self::path(root);
        let text = std::fs::read_to_string(&p).unwrap_or_default();
        let mut doc: toml::Table = if text.trim().is_empty() { toml::Table::new() } else { toml::from_str(&text).with_context(|| format!("parsing {}", p.display()))? };
        if self.is_empty() {
            doc.remove("models");
        } else {
            doc.insert("models".into(), toml::Value::Table(self.to_table()));
        }
        let header: String = text.lines().take_while(|l| l.trim_start().starts_with('#') || l.trim().is_empty()).map(|l| format!("{l}\n")).collect();
        let body = toml::to_string_pretty(&doc)?;
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        crate::unity::atomic_write(&p, format!("{header}{body}").as_bytes())
    }
}

// --------------------------------------------------------------------- resolution

/// Resolve `route` with sources (see the module docs for the precedence).
pub fn resolve_explained(machine: &StudioConfig, project: &ProjectModels, route: Route, over: Option<&ModelChoice>) -> (ModelChoice, Source, Source) {
    let chain = route.chain();
    let over = over.map(ModelChoice::normalized);
    let pick = |field: fn(&ModelChoice) -> Option<String>| -> (Option<String>, Source) {
        if let Some(v) = over.as_ref().and_then(field) {
            return (Some(v), Source::Override);
        }
        for k in &chain {
            if let Some(v) = project.routes.get(k).map(ModelChoice::normalized).as_ref().and_then(field) {
                return (Some(v), Source::Project(k.clone()));
            }
        }
        if let Some(v) = field(&project.default.normalized()) {
            return (Some(v), Source::ProjectDefault);
        }
        for k in &chain {
            if let Some(v) = machine.codex.routes.get(k).map(ModelChoice::normalized).as_ref().and_then(field) {
                return (Some(v), Source::Machine(k.clone()));
            }
        }
        (None, Source::Codex)
    };
    let (mut model, mut model_src) = pick(|c| c.model.clone());
    if model.is_none() {
        let legacy = route.chain().iter().filter_map(|k| k.parse::<Role>().ok()).find_map(|r| machine.codex.role_models.get(&r).cloned());
        if let Some(m) = clean(legacy.as_deref()) {
            model = Some(m);
            model_src = Source::MachineLegacy;
        } else if let Some(m) = clean(machine.codex.model.as_deref()) {
            model = Some(m);
            model_src = Source::MachineDefault;
        }
    }
    let (mut effort, mut effort_src) = pick(|c| c.effort.clone());
    if effort.is_none() {
        if let Some(e) = clean(machine.codex.effort.as_deref()) {
            effort = Some(e);
            effort_src = Source::MachineDefault;
        }
    }
    // Provider: same precedence. A model name only makes sense on the provider it was picked
    // for, so a local route takes its model from the scope that chose `local` (None → the local
    // default model), and a model picked for a local route is never sent to the cloud.
    let (provider, provider_src) = pick(|c| c.provider.clone());
    let local = provider.as_deref() == Some(crate::local_models::LOCAL);
    let scope_is_local = |src: &Source| entry_at(machine, project, over.as_ref(), src).is_some_and(|c| c.is_local());
    if model.is_some() && model_src != provider_src && (local || scope_is_local(&model_src)) {
        model = if local { entry_at(machine, project, over.as_ref(), &provider_src).and_then(|c| c.model) } else { None };
        model_src = if model.is_some() { provider_src.clone() } else { Source::Codex };
    }
    (ModelChoice { model, effort, provider: provider.filter(|p| p == crate::local_models::LOCAL) }, model_src, effort_src)
}

/// The choice stored at one scope (what [`resolve_explained`]'s sources point at).
fn entry_at(machine: &StudioConfig, project: &ProjectModels, over: Option<&ModelChoice>, src: &Source) -> Option<ModelChoice> {
    match src {
        Source::Override => over.cloned(),
        Source::Project(k) => project.routes.get(k).map(ModelChoice::normalized),
        Source::ProjectDefault => Some(project.default.normalized()),
        Source::Machine(k) => machine.codex.routes.get(k).map(ModelChoice::normalized),
        Source::MachineLegacy | Source::MachineDefault | Source::Codex => None,
    }
}

pub fn resolve(machine: &StudioConfig, project: &ProjectModels, route: Route, over: Option<&ModelChoice>) -> ModelChoice {
    resolve_explained(machine, project, route, over).0
}

/// Catalog entry for `model` (by `model` or `id`), or the catalog default when `model` is unset.
pub fn find_model<'a>(catalog: &'a [ModelInfo], model: Option<&str>) -> Option<&'a ModelInfo> {
    match model {
        Some(m) => catalog.iter().find(|i| i.model == m || i.id == m),
        None => catalog.iter().find(|i| i.is_default),
    }
}

/// Reasoning efforts the model advertises (empty = unknown; any value is passed through).
pub fn efforts_for(catalog: &[ModelInfo], model: Option<&str>) -> Vec<String> {
    find_model(catalog, model).map(|m| m.supported_reasoning_efforts.iter().map(|e| e.reasoning_effort.clone()).collect()).unwrap_or_default()
}

/// Drop an effort the (known) model does not support; Codex would reject the turn.
pub fn sanitize(mut c: ModelChoice, catalog: &[ModelInfo]) -> (ModelChoice, Option<String>) {
    let Some(e) = c.effort.clone() else { return (c, None) };
    let supported = efforts_for(catalog, c.model.as_deref());
    if supported.is_empty() || supported.iter().any(|s| s.eq_ignore_ascii_case(&e)) {
        return (c, None);
    }
    c.effort = None;
    let who = c.model.clone().unwrap_or_else(|| "the default model".into());
    (c, Some(format!("{who} does not support reasoning effort `{e}` (supports {}) — using its default", supported.join(", "))))
}

// ------------------------------------------------------------------ catalog cache

#[derive(Debug, Default, Serialize, Deserialize)]
struct CatalogFile {
    fetched_ms: i64,
    models: Vec<ModelInfo>,
}

/// `<data dir>/models-cache.json`.
pub fn catalog_path() -> Option<PathBuf> {
    crate::config::studio_data_dir().map(|d| d.join("models-cache.json"))
}

pub fn save_catalog_to(path: &Path, models: &[ModelInfo]) -> Result<()> {
    if models.is_empty() {
        return Ok(()); // never replace a good cache with an empty answer (signed out / offline)
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let body = serde_json::to_vec_pretty(&CatalogFile { fetched_ms: crate::db::now_ms(), models: models.to_vec() })?;
    crate::unity::atomic_write(path, &body)
}

pub fn load_catalog_from(path: &Path) -> Vec<ModelInfo> {
    std::fs::read(path).ok().and_then(|b| serde_json::from_slice::<CatalogFile>(&b).ok()).map(|f| f.models).unwrap_or_default()
}

pub fn save_catalog(models: &[ModelInfo]) -> Result<()> {
    match catalog_path() {
        Some(p) => save_catalog_to(&p, models),
        None => Ok(()),
    }
}

pub fn load_catalog() -> Vec<ModelInfo> {
    catalog_path().map(|p| load_catalog_from(&p)).unwrap_or_default()
}

// ------------------------------------------------------------- per-idea overrides

fn override_key(idea: &str) -> String {
    format!("model-override:{idea}")
}

/// Meta key that keeps the autopilot from auto-merging an idea (A/B arms, forks).
pub fn no_auto_merge_key(idea: &str) -> String {
    format!("no-auto-merge:{idea}")
}

pub fn override_for(db: &Db, idea: &str) -> Option<ModelChoice> {
    db.meta_get(&override_key(idea)).ok().flatten().and_then(|s| serde_json::from_str(&s).ok())
}

/// Pin an idea to `choice` and keep it out of the autopilot's auto-merge (called before the
/// idea's first session starts).
pub fn prepare_arm(db: &Db, idea: &str, choice: &ModelChoice) -> Result<()> {
    db.meta_set(&override_key(idea), &serde_json::to_string(&choice.normalized())?)?;
    db.meta_set(&no_auto_merge_key(idea), "1")
}

pub fn auto_merge_blocked(db: &Db, idea: &str) -> bool {
    db.meta_get(&no_auto_merge_key(idea)).ok().flatten().is_some()
}

/// The model + effort for a new session of `role` on `idea` (what `Studio::spec` uses).
pub fn choice_for(cfg: &StudioConfig, root: &Path, db: &Db, role: Role, idea: Option<&str>) -> ModelChoice {
    let quick = idea.is_some_and(|i| db.meta_get(&format!("quick-edit:{i}")).ok().flatten().is_some());
    let route = Route::for_session(role, idea, quick);
    let project = ProjectModels::load(root).unwrap_or_else(|e| {
        tracing::warn!("ignoring [models] in project.toml: {e:#}");
        ProjectModels::default()
    });
    let over = idea.and_then(|i| override_for(db, i));
    let (c, why) = sanitize(resolve(cfg, &project, route, over.as_ref()), &load_catalog());
    if let Some(w) = why {
        tracing::warn!("{}: {w}", route.key());
    }
    c
}

// ------------------------------------------------------------------------- A/B runs

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbArm {
    pub idea: String,
    pub choice: ModelChoice,
}

/// Two Quick Edits of the same prompt, one per model (`ab:<id>` in meta).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AbGroup {
    pub id: String,
    pub prompt: String,
    #[serde(default)]
    pub source_idea: Option<String>,
    pub a: AbArm,
    pub b: AbArm,
    pub created_ms: i64,
    /// `"a"` / `"b"` once a side was kept.
    #[serde(default)]
    pub kept: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AbPick {
    A,
    B,
}

impl AbPick {
    pub fn letter(self) -> &'static str {
        match self {
            AbPick::A => "a",
            AbPick::B => "b",
        }
    }
}

impl AbGroup {
    pub fn arm(&self, p: AbPick) -> &AbArm {
        match p {
            AbPick::A => &self.a,
            AbPick::B => &self.b,
        }
    }
    pub fn other(&self, p: AbPick) -> &AbArm {
        match p {
            AbPick::A => &self.b,
            AbPick::B => &self.a,
        }
    }
    pub fn pick_of(&self, idea: &str) -> Option<AbPick> {
        if self.a.idea == idea {
            Some(AbPick::A)
        } else if self.b.idea == idea {
            Some(AbPick::B)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AbState {
    Running,
    Ready,
    Failed,
    Discarded,
    Kept,
}

impl AbState {
    pub fn label(&self) -> &'static str {
        match self {
            AbState::Running => "running",
            AbState::Ready => "ready",
            AbState::Failed => "failed",
            AbState::Discarded => "discarded",
            AbState::Kept => "kept",
        }
    }
}

/// One side of an A/B comparison as the UI shows it.
#[derive(Debug, Clone)]
pub struct AbSide {
    pub pick: AbPick,
    pub idea: String,
    pub choice: ModelChoice,
    pub state: AbState,
    pub tokens: Option<i64>,
    pub elapsed_ms: Option<i64>,
    pub diff: Option<crate::gitops::DiffSummary>,
    pub summary: Option<String>,
}

fn group_key(id: &str) -> String {
    format!("ab:{id}")
}

fn member_key(idea: &str) -> String {
    format!("ab-of:{idea}")
}

/// Add the latest cumulative total once for each Codex thread owned by this idea.
pub fn idea_tokens(db: &Db, idea: &str) -> Option<i64> {
    crate::usage::idea_total(db, idea).ok().flatten()
}
/// Both arms must differ, or the comparison says nothing.
pub fn validate_arms(a: &ModelChoice, b: &ModelChoice) -> Result<()> {
    let (a, b) = (a.normalized(), b.normalized());
    if a == b {
        bail!("A and B use the same model and effort ({}) — pick two different settings", a.label());
    }
    Ok(())
}

impl crate::engine::Studio {
    /// Run `prompt` as two Quick Edits — model A and model B — in separate worktrees/branches.
    /// Neither side is ever auto-merged; keep one with [`Self::ab_keep`].
    pub fn start_ab(self: &Arc<Self>, prompt: &str, source_idea: Option<&str>, a: ModelChoice, b: ModelChoice) -> Result<AbGroup> {
        validate_arms(&a, &b)?;
        let id = format!("ab-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        // Capture once before either worker can run. A project advance
        // between arm creation calls cannot change the comparison baseline.
        let base=git2::Repository::open(&self.paths.root)?.head()?.peel_to_commit()?.id();
        let idea_a = self.start_quick_edit_opts(prompt, Some(format!("{id}:A")), Some(&a),Some(base))?;
        let idea_b = match self.start_quick_edit_opts(prompt, Some(format!("{id}:B")), Some(&b),Some(base)) {
            Ok(i) => i,
            Err(e) => {
                self.log(crate::events::Level::Warn, "a/b", format!("{id}: side B did not start ({e:#}); side A ({idea_a}) keeps running as a normal Quick Edit"));
                return Err(e);
            }
        };
        let g = AbGroup {
            id: id.clone(),
            prompt: prompt.to_owned(),
            source_idea: source_idea.map(str::to_owned),
            a: AbArm { idea: idea_a.clone(), choice: a.normalized() },
            b: AbArm { idea: idea_b.clone(), choice: b.normalized() },
            created_ms: crate::db::now_ms(),
            kept: None,
        };
        self.db.meta_set(&group_key(&id), &serde_json::to_string(&g)?)?;
        self.db.meta_set(&member_key(&idea_a), &id)?;
        self.db.meta_set(&member_key(&idea_b), &id)?;
        self.log(crate::events::Level::Info, "a/b", format!("{id}: A = {} ({idea_a}), B = {} ({idea_b})", g.a.choice.label(), g.b.choice.label()));
        Ok(g)
    }

    pub fn ab_group(&self, id: &str) -> Option<AbGroup> {
        self.db.meta_get(&group_key(id)).ok().flatten().and_then(|s| serde_json::from_str(&s).ok())
    }

    /// The A/B group an idea is an arm of.
    pub fn ab_group_of(&self, idea: &str) -> Option<AbGroup> {
        let id = self.db.meta_get(&member_key(idea)).ok().flatten()?;
        self.ab_group(&id)
    }

    /// A/B runs started from `idea`'s card (newest first).
    pub fn ab_groups_from(&self, idea: &str) -> Vec<AbGroup> {
        let mut v: Vec<AbGroup> = self
            .db
            .meta_prefixed("ab:")
            .unwrap_or_default()
            .into_iter()
            .filter_map(|(_, s)| serde_json::from_str::<AbGroup>(&s).ok())
            .filter(|g| g.source_idea.as_deref() == Some(idea))
            .collect();
        v.sort_by_key(|g| std::cmp::Reverse(g.created_ms));
        v
    }

    pub fn ab_side(&self, g: &AbGroup, pick: AbPick) -> AbSide {
        let arm = g.arm(pick);
        let idea = arm.idea.as_str();
        let meta = |k: String| self.db.meta_get(&k).ok().flatten();
        let done_ms = meta(format!("merge-done:{idea}")).and_then(|v| v.parse::<i64>().ok());
        let created = self.db.idea(idea).ok().flatten().map(|r| r.created_ms);
        let tasks = self.db.tasks(idea).unwrap_or_default();
        let failed = tasks.iter().any(|(n, _, _)| matches!(n.status, crate::dag::TaskStatus::Failed | crate::dag::TaskStatus::Cancelled));
        let state = if g.kept.as_deref() == Some(pick.letter()) {
            AbState::Kept
        } else if meta(format!("discarded:{idea}")).is_some() {
            AbState::Discarded
        } else if done_ms.is_some() && self.has_current_proof(idea) {
            AbState::Ready
        } else if failed || meta(format!("merge-blocked:{idea}")).is_some() {
            AbState::Failed
        } else {
            AbState::Running
        };
        let diff = if matches!(state, AbState::Ready | AbState::Kept) { self.feature_diff(idea).ok() } else { None };
        AbSide {
            pick,
            idea: idea.to_owned(),
            choice: arm.choice.clone(),
            state,
            tokens: idea_tokens(&self.db, idea),
            elapsed_ms: match (created, done_ms) {
                (Some(c), Some(d)) => Some((d - c).max(0)),
                (Some(c), None) => Some((crate::db::now_ms() - c).max(0)),
                _ => None,
            },
            diff,
            summary: tasks.into_iter().next().and_then(|(_, _, s)| s),
        }
    }

    /// Merge the winner into your branch, then discard the other side (worktrees + branches).
    pub fn ab_keep(&self, group: &str, pick: AbPick) -> Result<String> {
        let mut g = self.ab_group(group).context("A/B run not found")?;
        if g.kept.is_some() {
            bail!("this A/B run was already decided");
        }
        let (win, lose) = (g.arm(pick).clone(), g.other(pick).clone());
        if !self.has_current_proof(&win.idea) {
            bail!("side {} is not ready yet", pick.letter().to_uppercase());
        }
        let msg = self.merge_to_main(&win.idea)?;
        g.kept = Some(pick.letter().into());
        self.db.meta_set(&group_key(&g.id), &serde_json::to_string(&g)?)?;
        let discarded = match self.discard(&lose.idea) {
            Ok(()) => format!("discarded {}", lose.idea),
            Err(e) => format!("could not discard {} ({e:#}) — discard it from its card", lose.idea),
        };
        self.log(crate::events::Level::Info, "a/b", format!("{}: kept {} ({}) — {msg}; {discarded}", g.id, pick.letter().to_uppercase(), win.choice.label()));
        Ok(format!("{msg}; {discarded}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codex::protocol::ReasoningEffortOption;

    fn machine() -> StudioConfig {
        let mut c = StudioConfig::default();
        c.codex.model = Some("gpt-machine".into());
        c.codex.effort = Some("medium".into());
        c.codex.role_models.insert(Role::QaTelemetry, "gpt-legacy-qa".into());
        c.codex.routes.insert("unity-systems".into(), ModelChoice::new(Some("gpt-sys"), Some("high")));
        c.codex.routes.insert("quick-edit".into(), ModelChoice::new(None, Some("low")));
        c
    }

    #[test]
    fn precedence_override_project_machine_default() {
        let m = machine();
        let empty = ProjectModels::default();
        // machine route + machine default effort
        assert_eq!(resolve(&m, &empty, Route::Role(Role::UnitySystems), None), ModelChoice::new(Some("gpt-sys"), Some("high")));
        // legacy per-role model, machine default effort
        assert_eq!(resolve(&m, &empty, Route::Role(Role::QaTelemetry), None), ModelChoice::new(Some("gpt-legacy-qa"), Some("medium")));
        // nothing for the role: machine defaults
        assert_eq!(resolve(&m, &empty, Route::Role(Role::AudioSound), None), ModelChoice::new(Some("gpt-machine"), Some("medium")));
        // quick edit: own effort, model falls back to the unity-systems route
        let (c, ms, es) = resolve_explained(&m, &empty, Route::QuickEdit, None);
        assert_eq!(c, ModelChoice::new(Some("gpt-sys"), Some("low")));
        assert_eq!((ms, es), (Source::Machine("unity-systems".into()), Source::Machine("quick-edit".into())));

        // project beats machine: route key first, then the project default
        let mut p = ProjectModels::default();
        p.routes.insert("unity-systems".into(), ModelChoice::new(Some("gpt-proj-sys"), None));
        p.default = ModelChoice::new(None, Some("xhigh"));
        let (c, ms, es) = resolve_explained(&m, &p, Route::Role(Role::UnitySystems), None);
        assert_eq!(c, ModelChoice::new(Some("gpt-proj-sys"), Some("xhigh")));
        assert_eq!((ms, es), (Source::Project("unity-systems".into()), Source::ProjectDefault));
        assert_eq!(resolve(&m, &p, Route::Role(Role::QaTelemetry), None).model.as_deref(), Some("gpt-legacy-qa"));

        // an A/B override wins per field; unset fields still inherit
        let over = ModelChoice::new(Some("gpt-b"), None);
        assert_eq!(resolve(&m, &p, Route::QuickEdit, Some(&over)), ModelChoice::new(Some("gpt-b"), Some("xhigh")));
        // "default"/"inherit"/blank never count as a value
        let blank = ModelChoice { model: Some(" default ".into()), effort: Some("".into()), provider: None };
        assert_eq!(resolve(&m, &empty, Route::Role(Role::UnitySystems), Some(&blank)), ModelChoice::new(Some("gpt-sys"), Some("high")));
        // a clean machine: Codex decides
        let (c, ms, es) = resolve_explained(&StudioConfig::default(), &empty, Route::IdeationChat, None);
        assert!(c.is_empty());
        assert_eq!((ms, es), (Source::Codex, Source::Codex));
    }

    #[test]
    fn local_routes_keep_their_own_model() {
        use crate::local_models::{CLOUD, LOCAL};
        let mut m = machine();
        m.codex.routes.insert("qa-telemetry".into(), ModelChoice::new(Some("gpt-oss:20b"), None).with_provider(Some(LOCAL)));
        m.codex.routes.insert("ideation-chat".into(), ModelChoice::new(Some("llama3.2:3b"), None).with_provider(Some("LOCAL")));
        let empty = ProjectModels::default();
        let qa = resolve(&m, &empty, Route::Role(Role::QaTelemetry), None);
        assert_eq!((qa.model.as_deref(), qa.provider.as_deref(), qa.effort.as_deref()), (Some("gpt-oss:20b"), Some(LOCAL), Some("medium")));
        assert!(qa.is_local() && qa.label().starts_with("local · gpt-oss:20b"));
        // a cloud route is untouched (provider None = Codex's own)
        assert_eq!(resolve(&m, &empty, Route::Role(Role::UnitySystems), None).provider, None);

        // a project's cloud model name is never sent to this machine's local server …
        let mut p = ProjectModels::default();
        p.routes.insert("qa-telemetry".into(), ModelChoice::new(Some("gpt-5-mini"), None));
        let (c, ms, _) = resolve_explained(&m, &p, Route::Role(Role::QaTelemetry), None);
        assert_eq!((c.model.as_deref(), c.provider.as_deref()), (Some("gpt-oss:20b"), Some(LOCAL)));
        assert_eq!(ms, Source::Machine("qa-telemetry".into()));
        // … and a project that pins `cloud` wins over the machine's local route without
        // inheriting the local model name.
        p.routes.insert("ideation-chat".into(), ModelChoice::default().with_provider(Some(CLOUD)));
        let c = resolve(&m, &p, Route::IdeationChat, None);
        assert_eq!(c.provider, None, "cloud is the default provider");
        assert_ne!(c.model.as_deref(), Some("llama3.2:3b"));
        assert_eq!(ModelChoice::default().with_provider(Some("ollama")).provider, None, "only local/cloud are providers");

        // project.toml round trip
        let mut t = toml::Table::new();
        t.insert("qa-telemetry".into(), toml::Value::Table(toml::toml! { model = "qwen2.5-coder:7b"
        provider = "local" }));
        let pm = ProjectModels::from_table(&t);
        assert!(pm.routes["qa-telemetry"].is_local());
        assert_eq!(ProjectModels::from_table(&pm.to_table()), pm);
        // the binding only exists when the machine enabled its local server
        let mut lm = crate::local_models::LocalModelsConfig::default();
        assert!(lm.binding_for(qa.provider.as_deref()).is_none());
        lm.enabled = true;
        assert_eq!(lm.binding_for(qa.provider.as_deref()).unwrap().base_url, "http://127.0.0.1:11434/v1");
    }

    #[test]
    fn session_routes() {
        assert_eq!(Route::for_session(Role::IdeationGeneralist, None, false), Route::IdeationChat);
        assert_eq!(Route::for_session(Role::IdeationGeneralist, Some("idea-1"), false), Route::Role(Role::IdeationGeneralist));
        assert_eq!(Route::for_session(Role::UnitySystems, Some("idea-1"), true), Route::QuickEdit);
        assert_eq!(Route::for_session(Role::UnitySystems, Some("idea-1"), false), Route::Role(Role::UnitySystems));
        assert_eq!(Route::all().len(), 10);
        for r in Route::all() {
            assert_eq!(Route::from_key(&r.key()), Some(r));
        }
        assert_eq!(Route::IdeationChat.chain(), vec!["ideation-chat".to_string(), "ideation-generalist".into()]);
    }

    #[test]
    fn project_table_round_trip_keeps_other_tables() {
        let dir = tempfile::tempdir().unwrap();
        let p = crate::capabilities::ProjectCapabilities::path(dir.path());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "# header line\n\n[capabilities.recast]\nenabled = true\n\n[models]\nqa-telemetry = \"gpt-mini\"\nnot-a-route = \"x\"\n").unwrap();
        let mut m = ProjectModels::load(dir.path()).unwrap();
        assert_eq!(m.routes.get("qa-telemetry"), Some(&ModelChoice::new(Some("gpt-mini"), None)));
        assert!(!m.routes.contains_key("not-a-route"));
        m.routes.insert("quick-edit".into(), ModelChoice::new(Some("gpt-fast"), Some("low")));
        m.save(dir.path()).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.starts_with("# header line\n"));
        let back = ProjectModels::load(dir.path()).unwrap();
        assert_eq!(back.routes.get("quick-edit"), Some(&ModelChoice::new(Some("gpt-fast"), Some("low"))));
        let caps = crate::capabilities::ProjectCapabilities::load(dir.path()).unwrap();
        assert!(caps.is_enabled("recast"), "capabilities survive a [models] save");
        // the capabilities writer keeps [models] too
        caps.save(dir.path()).unwrap();
        assert_eq!(ProjectModels::load(dir.path()).unwrap(), back);
        ProjectModels::default().save(dir.path()).unwrap();
        assert!(ProjectModels::load(dir.path()).unwrap().is_empty());
        assert!(crate::capabilities::ProjectCapabilities::load(dir.path()).unwrap().is_enabled("recast"));
    }

    fn info(model: &str, efforts: &[&str], default: bool) -> ModelInfo {
        ModelInfo {
            id: model.into(),
            model: model.into(),
            display_name: model.into(),
            description: String::new(),
            hidden: false,
            default_reasoning_effort: efforts.first().map(|e| e.to_string()),
            supported_reasoning_efforts: efforts.iter().map(|e| ReasoningEffortOption { reasoning_effort: e.to_string(), description: String::new() }).collect(),
            is_default: default,
        }
    }

    #[test]
    fn unsupported_effort_is_dropped_and_catalog_is_cached() {
        let cat = vec![info("gpt-a", &["low", "medium", "high"], true), info("gpt-mini", &["minimal", "low"], false)];
        let (c, why) = sanitize(ModelChoice::new(Some("gpt-mini"), Some("high")), &cat);
        assert_eq!(c, ModelChoice::new(Some("gpt-mini"), None));
        assert!(why.unwrap().contains("minimal, low"));
        // default model is checked when no model is set; unknown models pass through
        assert!(sanitize(ModelChoice::new(None, Some("minimal")), &cat).1.is_some());
        assert!(sanitize(ModelChoice::new(Some("gpt-unknown"), Some("ultra")), &cat).1.is_none());
        assert_eq!(efforts_for(&cat, Some("gpt-a")), vec!["low", "medium", "high"]);

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("models-cache.json");
        save_catalog_to(&path, &cat).unwrap();
        save_catalog_to(&path, &[]).unwrap(); // an empty answer never wipes the cache
        assert_eq!(load_catalog_from(&path), cat);
        assert!(load_catalog_from(&dir.path().join("missing.json")).is_empty());
    }

    #[test]
    fn arms_must_differ_and_overrides_block_auto_merge() {
        assert!(validate_arms(&ModelChoice::new(Some("x"), None), &ModelChoice::new(Some("x"), Some("default"))).is_err());
        assert!(validate_arms(&ModelChoice::new(Some("x"), None), &ModelChoice::new(Some("x"), Some("high"))).is_ok());
        let db = Db::open_in_memory().unwrap();
        assert!(!auto_merge_blocked(&db, "idea-1"));
        prepare_arm(&db, "idea-1", &ModelChoice::new(Some("gpt-b"), Some("inherit"))).unwrap();
        assert!(auto_merge_blocked(&db, "idea-1"));
        assert_eq!(override_for(&db, "idea-1"), Some(ModelChoice::new(Some("gpt-b"), None)));
    }

    #[test]
    fn ab_tokens_use_one_cumulative_total_per_owned_thread() {
        use crate::codex::protocol::{ThreadTokenUsage, TokenUsageBreakdown};
        let db = Db::open_in_memory().unwrap();
        let record = |thread, idea, total, last| {
            let breakdown = |n| TokenUsageBreakdown {
                total_tokens: n, input_tokens: n, cached_input_tokens: 0, output_tokens: 0,
                reasoning_output_tokens: 0,
            };
            crate::budget::record_spend(&db, thread, idea, Some("task"), Role::UnitySystems,
                &ThreadTokenUsage { total: breakdown(total), last: breakdown(last), model_context_window: None }).unwrap();
        };
        record("a1", Some("idea-a"), 460, 460);
        record("a1", Some("idea-a"), 900, 440);
        record("a1", Some("idea-a"), 900, 440); // rate-limit update repeats the last snapshot
        record("a1", None, 460, 460); // delayed snapshot must not shrink or detach the known thread
        record("b1", Some("idea-b"), 1200, 1200);
        record("unrelated-chat", None, 5000, 5000);
        db.telemetry(Some("idea-a"), None, None, "tokens", Some(1340.0), None).unwrap();
        assert_eq!(idea_tokens(&db, "idea-a"), Some(900));
        assert_eq!(idea_tokens(&db, "idea-b"), Some(1200));
        assert_eq!(idea_tokens(&db, "no-usage"), None);
        record("zero", Some("reported-zero"), 0, 0);
        assert_eq!(idea_tokens(&db, "reported-zero"), Some(0));
        record("a2", Some("idea-a"), 240, 240); // a retry in a new thread also counts
        record("a2", Some("idea-a"), 240, 240);
        assert_eq!(idea_tokens(&db, "idea-a"), Some(1140));

        // Local provider accounting is stored separately. If a snapshot landed
        // before the provider was marked, the same thread must still count once.
        record("local", Some("idea-local"), 90, 90);
        crate::local_models::mark_thread(&db, "local", Some("fixture-local")).unwrap();
        record("local", Some("idea-local"), 290, 200);
        record("local", Some("idea-local"), 290, 200);
        crate::local_models::mark_thread(&db, "local-retry", Some("fixture-local")).unwrap();
        record("local-retry", Some("idea-local"), 150, 150);
        assert_eq!(idea_tokens(&db, "idea-local"), Some(440));
        assert_eq!(idea_tokens(&db, "idea-a"), Some(1140));
    }

    // ---- wire shapes against the vendored official schema (codex rust-v0.177.0) ----

    const SCHEMA_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/codex-schema-0.177.0");

    fn schema(name: &str) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(Path::new(SCHEMA_DIR).join(name)).unwrap()).unwrap()
    }

    pub(crate) fn assert_valid(v: &jsonschema::Validator, what: &str, x: &serde_json::Value) {
        let errs: Vec<String> = v.iter_errors(x).map(|e| format!("{e} at {}", e.instance_path())).collect();
        assert!(errs.is_empty(), "{what} does not match the official schema:\n{}\n{x:#}", errs.join("\n"));
    }

    fn v2_validator(name: &str) -> jsonschema::Validator {
        let bundle = schema("codex_app_server_protocol.schemas.json");
        let s = serde_json::json!({"$schema": "http://json-schema.org/draft-07/schema#", "definitions": bundle["definitions"], "$ref": format!("#/definitions/v2/{name}")});
        jsonschema::validator_for(&s).unwrap()
    }

    #[tokio::test]
    async fn routed_requests_and_model_list_match_official_schema() {
        use crate::codex::agent::{AgentSpec, McpBinding};
        use crate::codex::client::fake::pair;
        use crate::codex::protocol::{AskForApproval, SandboxMode, TurnStartParams, UserInput};
        let requests = jsonschema::validator_for(&schema("ClientRequest.json")).unwrap();
        let (client, mut fake) = pair();

        // model/list follows nextCursor; both pages are valid requests, the reply decodes into ModelInfo
        let page1 = serde_json::json!({"data": [{"id": "gpt-a", "model": "gpt-a", "displayName": "GPT A", "description": "fast", "hidden": false, "isDefault": true,
            "defaultReasoningEffort": "medium", "supportedReasoningEfforts": [{"reasoningEffort": "low", "description": "l"}, {"reasoningEffort": "medium", "description": "m"}]}],
            "nextCursor": "page-2"});
        let page2 = serde_json::json!({"data": [{"id": "gpt-b", "model": "gpt-b", "displayName": "GPT B", "description": "deep", "hidden": false, "isDefault": false,
            "defaultReasoningEffort": "high", "supportedReasoningEfforts": [{"reasoningEffort": "high", "description": "h"}, {"reasoningEffort": "xhigh", "description": "x"}]}]});
        let responses = v2_validator("ModelListResponse");
        assert_valid(&responses, "model/list page 1", &page1);
        assert_valid(&responses, "model/list page 2", &page2);
        let c = client.clone();
        let h = tokio::spawn(async move { c.models().await.unwrap() });
        let r1 = fake.recv().await;
        fake.reply(&r1, page1).await;
        let r2 = fake.recv().await;
        fake.reply(&r2, page2).await;
        let models = h.await.unwrap();
        assert_valid(&requests, "model/list", &r1);
        assert_valid(&requests, "model/list (cursor)", &r2);
        assert_eq!(r2["params"]["cursor"], "page-2");
        assert_eq!(models.len(), 2);
        assert!(models[0].is_default);
        assert_eq!(efforts_for(&models, Some("gpt-b")), vec!["high", "xhigh"]);

        // a routed Quick Edit session: thread/start carries the model, turn/start model + effort
        let mut cfg = StudioConfig::default();
        cfg.codex.routes.insert("quick-edit".into(), ModelChoice::new(Some("gpt-b"), Some("xhigh")));
        let choice = sanitize(resolve(&cfg, &ProjectModels::default(), Route::QuickEdit, None), &models).0;
        assert_eq!(choice, ModelChoice::new(Some("gpt-b"), Some("xhigh")));
        let tmp = tempfile::tempdir().unwrap();
        let spec = AgentSpec {
            role: Role::UnitySystems,
            idea: Some("idea-0002-jump".into()),
            task: Some("quick-edit".into()),
            cwd: tmp.path().to_path_buf(),
            sandbox: SandboxMode::WorkspaceWrite,
            approval: AskForApproval::OnRequest,
            model: choice.model.clone(),
            effort: choice.effort.clone(),
            developer_instructions: "rules".into(),
            mcp: Some(McpBinding { exe: PathBuf::from("/opt/studio/gamedev-studio-mcp"), project_root: tmp.path().to_path_buf(), persona: None }),
            extra_mcp: vec![],
            local: None,
        };
        let (c, p) = (client.clone(), spec.thread_params());
        let h = tokio::spawn(async move { c.thread_start(&p).await });
        let ts = fake.recv().await;
        fake.reply(&ts, serde_json::json!({"thread": {"id": "t1"}, "model": "gpt-b"})).await;
        h.await.unwrap().unwrap();
        assert_valid(&requests, "thread/start", &ts);
        assert_eq!(ts["params"]["model"], "gpt-b");
        let turn = TurnStartParams {
            thread_id: "t1".into(),
            input: vec![UserInput::text("increase jumpHeight to 7")],
            cwd: Some(spec.cwd.clone()),
            approval_policy: Some(spec.approval),
            model: spec.model.clone(),
            effort: spec.effort.clone(),
            output_schema: None,
        };
        let c = client.clone();
        let h = tokio::spawn(async move { c.turn_start(&turn).await });
        let ts = fake.recv().await;
        fake.reply(&ts, serde_json::json!({"turn": {"id": "u1", "items": [], "status": "inProgress"}})).await;
        h.await.unwrap().unwrap();
        assert_valid(&requests, "turn/start", &ts);
        assert_eq!((ts["params"]["model"].as_str(), ts["params"]["effort"].as_str()), (Some("gpt-b"), Some("xhigh")));
    }

    /// Same prompt, two models, two worktrees; neither side auto-merges; "Keep A" merges A and
    /// discards B.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn ab_run_end_to_end() {
        use crate::events::StudioEvent;
        use serde_json::json;
        let repo = crate::worktree::tests::init_repo();
        let root = repo.path().to_path_buf();
        std::fs::write(root.join(".gitignore"), "/worktrees/\n/Library/\n/_Staging/\n/.gamedev-studio/\n").unwrap();
        std::fs::create_dir_all(root.join(".gamedev-agent")).unwrap();
        std::fs::write(root.join(".gamedev-agent/GLOBAL_RULES.md"), "rules").unwrap();
        std::fs::create_dir_all(root.join("Packages/com.studio.agentbridge")).unwrap();
        std::fs::write(root.join("Packages/com.studio.agentbridge/package.json"), "{}").unwrap();
        crate::worktree::commit_all(&root, "bundle").unwrap();
        let mut cfg = StudioConfig::default();
        cfg.harness.notifications = false;
        cfg.autopilot.auto_merge_to_main = true;
        cfg.codex.routes.insert("quick-edit".into(), ModelChoice::new(Some("gpt-route"), Some("medium")));
        let (tx, rx) = crate::events::channel();
        let studio = crate::engine::Studio::open(&root, cfg, tx).await.unwrap();
        let (client, mut fake) = crate::codex::client::fake::pair();
        studio.inject_server(client).await;

        assert!(studio.start_ab("x", None, ModelChoice::new(Some("m"), None), ModelChoice::new(Some("m"), None)).is_err());
        let g = studio.start_ab("increase Dash speed", None, ModelChoice::new(Some("gpt-a"), None), ModelChoice::new(Some("gpt-b"), Some("high"))).unwrap();
        assert_eq!(studio.ab_group_of(&g.b.idea).unwrap(), g);
        let pin=|arm:&str|->String{
            let raw=studio.db.meta_get(&format!("plan-v1:{arm}")).unwrap().unwrap();
            serde_json::from_str::<serde_json::Value>(&raw).unwrap()["base"].as_str().unwrap().to_owned()
        };
        assert_eq!(pin(&g.a.idea),pin(&g.b.idea));
        let mut threads = std::collections::HashMap::new(); // idea → (thread, worktree)
        // both arms run concurrently: A's turn/start can arrive before B's thread/start
        let (mut starts, mut turns) = (0, 0);
        while starts + turns < 4 {
            let r = fake.recv().await;
            match r["method"].as_str().unwrap() {
                "thread/start" => {
                    starts += 1;
                    let cwd = r["params"]["cwd"].as_str().unwrap().to_owned();
                    let (idea, want) = if cwd.contains(&g.a.idea) { (&g.a.idea, "gpt-a") } else { (&g.b.idea, "gpt-b") };
                    assert_eq!(r["params"]["model"], want, "each arm runs its own model");
                    let th = format!("th-{want}");
                    fake.reply(&r, json!({"thread":{"id": th},"model": want})).await;
                    threads.insert(idea.clone(), (th, PathBuf::from(cwd)));
                }
                "turn/start" => {
                    turns += 1;
                    let th = r["params"]["threadId"].as_str().unwrap().to_owned();
                    // A inherits the route's effort; B's own effort wins
                    let effort = if th == "th-gpt-a" { "medium" } else { "high" };
                    assert_eq!(r["params"]["effort"], effort);
                    fake.reply(&r, json!({"turn":{"id": format!("u-{th}"),"items":[],"status":"inProgress"}})).await;
                }
                other => panic!("unexpected request {other}"),
            }
        }
        for (idea, (th, wt)) in &threads {
            let v = if *idea == g.a.idea { 7 } else { 8 };
            std::fs::write(wt.join("Assets/_Project/Scripts/A.cs"), format!("class A {{ float speed = {v}f; }}\n")).unwrap();
            fake.send(json!({"method":"turn/completed","params":{"threadId": th,"turn":{"id": format!("u-{th}"),"items":[],"status":"completed"}}})).await;
        }
        let mut ready = std::collections::HashSet::new();
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            while ready.len() < 2 {
                if let StudioEvent::DiffReady { idea, .. } = rx.recv().await.unwrap() {
                    ready.insert(idea);
                }
            }
        })
        .await
        .expect("both arms finish");
        let (a, b) = (studio.ab_side(&g, AbPick::A), studio.ab_side(&g, AbPick::B));
        assert_eq!((a.state.clone(), b.state.clone()), (AbState::Ready, AbState::Ready));
        assert!(a.diff.is_some() && a.elapsed_ms.is_some());
        assert!(studio.main_merge_commit(&g.a.idea).is_none() && studio.main_merge_commit(&g.b.idea).is_none(), "A/B arms never auto-merge");

        for (_, checkout) in threads.values() {
            assert!(!checkout.join("Library/MAGS-Team/inbox.json").exists(),
                "a single-task arm must stay free of scheduler mailbox files");
        }
        let msg = studio.ab_keep(&g.id, AbPick::A).unwrap();
        assert!(msg.contains("discarded"), "{msg}");
        assert!(std::fs::read_to_string(root.join("Assets/_Project/Scripts/A.cs")).unwrap().contains("7f"));
        assert_eq!(studio.ab_side(&studio.ab_group(&g.id).unwrap(), AbPick::A).state, AbState::Kept);
        assert_eq!(studio.ab_side(&studio.ab_group(&g.id).unwrap(), AbPick::B).state, AbState::Discarded);
        assert!(!threads[&g.b.idea].1.exists());
        assert!(studio.ab_keep(&g.id, AbPick::B).is_err(), "decided once");
        studio.shutdown().await;
    }
}
