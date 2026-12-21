//! Tier-1 gate: the Feature Blueprint Card and its adversarial critique.

use crate::dag::{Dag, DagError, TaskNode, TaskStatus};
use crate::roles::Role;
use crate::router::TaskKind;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AssetKind {
    Model,
    Animation,
    Sprite,
    Ui,
    Audio,
    /// Real-time VFX (Effekseer `.efkefc`/`.efk` + their textures).
    Vfx,
}

impl AssetKind {
    pub fn staging_dir(self) -> &'static str {
        match self {
            AssetKind::Model => "models",
            AssetKind::Animation => "animations",
            AssetKind::Sprite => "sprites",
            AssetKind::Ui => "ui",
            AssetKind::Audio => "audio",
            AssetKind::Vfx => "vfx",
        }
    }
    pub fn destination_dir(self) -> &'static str {
        match self {
            AssetKind::Model => "Assets/_Project/Art/Models",
            AssetKind::Animation => "Assets/_Project/Art/Animations",
            AssetKind::Sprite => "Assets/_Project/Art/Sprites",
            AssetKind::Ui => "Assets/_Project/UI",
            AssetKind::Audio => "Assets/_Project/Audio",
            AssetKind::Vfx => "Assets/_Project/Art/VFX",
        }
    }
    pub fn owner(self) -> Role {
        match self {
            AssetKind::Model => Role::Modeling3d,
            AssetKind::Animation => Role::AnimationRigging,
            AssetKind::Sprite | AssetKind::Ui => Role::UiDesign2d,
            AssetKind::Audio => Role::AudioSound,
            AssetKind::Vfx => Role::UiDesign2d,
        }
    }
    pub fn from_path(path: &str) -> Option<Self> {
        let lower = path.to_ascii_lowercase();
        let ext = lower.rsplit('.').next().unwrap_or_default();
        Some(match ext {
            "fbx" | "glb" | "gltf" | "obj" | "blend" if lower.contains("/animations/") => AssetKind::Animation,
            "fbx" | "glb" | "gltf" | "obj" | "blend" => AssetKind::Model,
            "png" | "tga" if lower.contains("/vfx/") => AssetKind::Vfx,
            "png" | "tga" | "psd" | "jpg" | "jpeg" if lower.contains("/ui/") => AssetKind::Ui,
            "png" | "tga" | "psd" | "jpg" | "jpeg" => AssetKind::Sprite,
            "uxml" | "uss" => AssetKind::Ui,
            "wav" | "ogg" | "mp3" | "flac" => AssetKind::Audio,
            "efkefc" | "efk" | "efkmat" | "efkmodel" => AssetKind::Vfx,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClassSpec {
    pub name: String,
    /// `pure-csharp` | `monobehaviour` | `scriptable-object` | `event-channel` | `editor`
    pub kind: String,
    pub responsibility: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModuleSpec {
    pub name: String,
    pub namespace: String,
    pub asmdef: String,
    pub classes: Vec<ClassSpec>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Architecture {
    pub modules: Vec<ModuleSpec>,
    pub event_channels: Vec<String>,
    pub save_data_impact: String,
    pub integration_points: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetSpec {
    pub id: String,
    pub kind: AssetKind,
    pub name: String,
    pub description: String,
    /// e.g. "Prop < 3k tris", "-18 LUFS, < 1.5 s", "loop, in-place, 30 fps"
    pub budget: String,
    /// For animations: clip names (`Idle`, `Walk`, `Attack_01`...). Empty otherwise.
    pub clips: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestSpec {
    pub name: String,
    /// Unity suites bind by NUnit identity. Other kinds use a review or capture.
    pub kind: String,
    pub asserts: String,
}

impl TestSpec {
    pub(crate) fn full_unity_suite(&self) -> bool {
        matches!((self.kind.as_str(), self.name.as_str()),
            ("edit-mode", "EditMode tests") | ("play-mode", "PlayMode tests"))
    }
}

/// Declared before approval. A scope restricts the role's own guard and
/// never grants a path that the project would otherwise protect.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct TaskContract {
    /// Whole-workflow start revision. Only the first root may declare it.
    /// Empty is the historical current-project behavior and serializes identically.
    #[serde(default, skip_serializing_if="String::is_empty")]
    pub execution_base: String,
    #[serde(default,skip_serializing_if="Vec::is_empty")] pub methods:Vec<String>,
    #[serde(default,skip_serializing_if="Vec::is_empty")] pub steps:Vec<uuid::Uuid>,
    #[serde(default,skip_serializing_if="Vec::is_empty")] pub outputs:Vec<contracts::Output>,
    #[serde(default,skip_serializing_if="Vec::is_empty")] pub inputs:Vec<contracts::Input>,
    /// Reviewed cross-workflow inputs, separate from local DAG edges.
    #[serde(default,skip_serializing_if="Vec::is_empty")] pub wait_for:Vec<String>,
    #[serde(default,skip_serializing_if="Vec::is_empty")] pub rules:Vec<conditions::Dependency>,
    #[serde(default,skip_serializing_if="no")] pub handoff_review:bool,
    #[serde(default,skip_serializing_if="no")] pub read_only:bool,
    #[serde(default)] pub targets:Vec<String>,
    #[serde(default)] pub required_files:Vec<String>,
    #[serde(default)] pub checks:Vec<String>,
}
impl TaskContract{
    fn empty(&self)->bool {self==&Self::default()}
    pub fn allows(&self,p:&str)->bool{
        if self.read_only{return false}
        self.targets.is_empty() || self.targets.iter().any(|t|p==t || (t.ends_with('/') && p.starts_with(t)) || p.strip_suffix(".meta")==Some(t))
    }
    fn validate(&self)->bool{
        self.targets.iter().chain(self.required_files.iter()).all(|p|!p.is_empty() && p.len()<=512
            && !p.contains(['\\',':','*','?']) && !p.chars().any(char::is_control)
            && p.trim_end_matches('/').split('/').all(|c|!matches!(c,""|"."|".."|".git"|".gamedev-studio")))
        && self.required_files.iter().all(|p|!p.ends_with('/') && self.allows(p))
        && self.checks.iter().all(|c|matches!(c.as_str(),"changed-files"|"compile"|"edit-mode"|"play-mode"|"independent-peers"|"rendering"|"console"|"owner-review"))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlueprintTask {
    #[serde(default,skip_serializing_if="TaskContract::empty")]
    pub contract: TaskContract,
    pub id: String,
    pub role: Role,
    pub title: String,
    pub detail: String,
    pub deps: Vec<String>,
    pub consumes_assets: Vec<String>,
    /// Stable manifest IDs authored in this checkout. Old cards omit this field.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub produces_assets: Vec<String>,
    /// Plugin role (`<plugin>/<role>`) that runs this task on top of `role` — see `plugins`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopeEstimate {
    pub scripts: u32,
    pub models: u32,
    pub animations: u32,
    pub ui_screens: u32,
    pub sfx: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CritiqueFinding {
    #[serde(default,skip_serializing_if="String::is_empty")]
    pub owner:String,
    #[serde(default,skip_serializing_if="String::is_empty")]
    pub start_gate:String,
    pub role: Role,
    /// `blocker` | `major` | `minor`
    pub severity: String,
    pub title: String,
    pub detail: String,
    pub suggestion: String,
}

/// The Feature Blueprint Card shown at the Tier-1 gate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeatureBlueprint {
    pub title: String,
    pub summary: String,
    pub activated_agents: Vec<Role>,
    pub architecture: Architecture,
    pub assets: Vec<AssetSpec>,
    pub test_plan: Vec<TestSpec>,
    pub tasks: Vec<BlueprintTask>,
    pub risks: Vec<String>,
    pub scope: ScopeEstimate,
    #[serde(default)]
    pub critique: Vec<CritiqueFinding>,
    #[serde(default)]
    pub constraints: Vec<String>,
    /// Docs/GDD.md section ids this feature implements or changes (living design doc links).
    #[serde(default)]
    pub gdd_sections: Vec<String>,
    /// Approaches the orchestrator considered and rejected, with the reason (decision log).
    #[serde(default)]
    pub alternatives: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GateState {
    Drafting,
    Critiquing,
    AwaitingApproval,
    Revising,
    Approved,
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "kebab-case")]
pub enum GateDecision {
    Approve,
    EditConstraints { constraints: Vec<String> },
    Reject { reason: String },
}

mod assignments;
pub mod conditions;
pub mod contracts;
pub mod methods;
fn no(v:&bool)->bool{!*v}
impl FeatureBlueprint {
    /// Only check new agent drafts. Stored plans, built-in coverage jobs and
    /// reviewed bindings keep their original evidence requirements.
    pub(crate) fn validate_draft_tests(&self) -> anyhow::Result<()> {
        for test in &self.test_plan {
            anyhow::ensure!(!test.name.trim().is_empty(), "Give each testPlan check a name");
            if !matches!(test.kind.as_str(), "edit-mode" | "play-mode") || test.full_unity_suite() {
                continue;
            }
            // NUnit embeds display text in arguments. Only inspect the identity
            // before them, as the XML verifier compares that to methodname.
            let identity = test.name.split_once('(').map_or(test.name.as_str(), |(name, _)| name);
            anyhow::ensure!(
                identity.split('.').all(|part| !part.is_empty())
                    && !identity.chars().any(char::is_whitespace)
                    && !identity.contains(['—', '–', ':', '/']),
                "testPlan entry {:?} needs an exact NUnit method for {}. Put the scenario in asserts. \
                 Keep required executable checks. For static human review use owner-review and retain the review criteria.",
                test.name, test.kind
            );
        }
        Ok(())
    }

    /// The initial checkout for the entire workflow, fixed at approval.
    pub(crate) fn execution_base(&self) -> Option<&str> {
        self.tasks.first().map(|t| t.contract.execution_base.as_str()).filter(|s| !s.is_empty())
    }

    /// Validate and convert the task list into a schedulable DAG.
    /// Also enforces that the QA role runs last and that asset ids exist.
    pub fn to_dag(&self) -> Result<Dag, DagError> {
        if self.execution_base().is_some() && self.tasks.iter()
            .flat_map(|t| &t.contract.wait_for).any(|edge| !edge.starts_with("read:"))
        {
            return Err(DagError::Asset("Exact checkouts allow only read-only workflow references".into()));
        }
        for (index, task) in self.tasks.iter().enumerate() {
            let pin = &task.contract.execution_base;
            if !pin.is_empty() && (index != 0 || !task.deps.is_empty() || pin.len() != 40
                || !pin.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
            {
                return Err(DagError::Asset("executionBase must be a full Git commit on the first root task only".into()));
            }
        }
        let asset_ids: std::collections::BTreeSet<&str> = self.assets.iter().map(|a| a.id.as_str()).collect();
        for t in &self.tasks {
            if !t.contract.validate() || t.consumes_assets.iter().any(|a|!asset_ids.contains(a.as_str())){
                return Err(DagError::Asset(format!("{} has invalid scope, check or unknown asset input",t.id)));
            }
        }
        let nodes: Vec<TaskNode> = self
            .tasks
            .iter()
            .map(|t| TaskNode {
                id: t.id.clone(),
                role: t.role,
                title: t.title.clone(),
                detail: t.detail.clone(),
                deps: t.deps.clone(),
                consumes_assets: t
                    .consumes_assets
                    .iter()
                    .filter(|a| asset_ids.contains(a.as_str()))
                    .cloned()
                    .collect(),
                status: TaskStatus::Pending,
                attempts: 0,
            })
            .collect();
        let mut nodes = nodes;
        self.resolve_rules(&mut nodes)?;
        self.bind_inputs(&mut nodes)?;
        self.attach_producers(&mut nodes)?;
        Dag::from_nodes(nodes)
    }

    pub fn has_blockers(&self) -> bool {
        self.critique.iter().any(|c| c.severity == "blocker")
    }

    /// Markdown rendering (PR bodies, logs, clipboard).
    pub fn to_markdown(&self) -> String {
        let mut s = format!("# {}\n\n{}\n\n## Activated agents\n", self.title, self.summary);
        for r in &self.activated_agents {
            s += &format!("- {}\n", r.display_name());
        }
        s += "\n## C# architecture\n";
        for m in &self.architecture.modules {
            s += &format!("- **{}** (`{}`, asmdef `{}`)\n", m.name, m.namespace, m.asmdef);
            for c in &m.classes {
                s += &format!("  - `{}` [{}] — {}\n", c.name, c.kind, c.responsibility);
            }
        }
        if !self.architecture.event_channels.is_empty() {
            s += &format!("- Event channels: {}\n", self.architecture.event_channels.join(", "));
        }
        s += &format!("- Save-data impact: {}\n", self.architecture.save_data_impact);
        s += "\n## Asset & animation manifest\n";
        for a in &self.assets {
            s += &format!("- `{}` {:?} **{}** — {} _(budget: {})_", a.id, a.kind, a.name, a.description, a.budget);
            if !a.clips.is_empty() {
                s += &format!(" clips: {}", a.clips.join(", "));
            }
            s += "\n";
        }
        s += "\n## Task contracts\n";
        if let Some(pin) = self.execution_base() {
            s += &format!("Workflow starting commit · `{pin}`\n\n");
        }
        for t in &self.tasks {
            s += &format!("- **{}** · {} · {}\n",t.id,t.role.display_name(),t.title);
            if t.contract.read_only{s+="  - Read-only handoff review\n";}
            if !t.contract.methods.is_empty(){s+=&format!("  - Required tool receipts · {}\n",t.contract.methods.join(", "));}
            for input in &t.contract.inputs{s+=&format!("  - {} input · {}/{} v{} ({})\n",if input.optional{"Optional"}else{"Required"},input.producer,input.output,input.version,input.media);}
            for out in &t.contract.outputs{s+=&format!("  - Output · {} v{} ({}) · {}\n",out.id,out.version,out.media,out.path);}
            for rule in &t.contract.rules{s+=&format!("  - {:?} input · {} · requires {:?} · excludes {:?}\n",rule.kind,rule.task,rule.all,rule.none);}
            for (key,values) in [("Workflow inputs",&t.contract.wait_for),("Depends on",&t.deps),("Consumes",&t.consumes_assets),("Produces",&t.produces_assets),("Writable paths",&t.contract.targets),("Required files",&t.contract.required_files),("Checks",&t.contract.checks)]{
                if !values.is_empty(){s+=&format!("  - {key} · {}\n",values.join(", "));}
            }
        }
        s += "\n## UTF test plan\n";
        for t in &self.test_plan {
            s += &format!("- [{}] {} — {}\n", t.kind, t.name, t.asserts);
        }
        if !self.alternatives.is_empty() {
            s += "\n## Alternatives considered\n";
            for a in &self.alternatives {
                s += &format!("- {a}\n");
            }
        }
        if !self.gdd_sections.is_empty() {
            s += &format!("\n## Design doc sections\n{}\n", self.gdd_sections.iter().map(|g| format!("`{g}`")).collect::<Vec<_>>().join(", "));
        }
        if !self.critique.is_empty() {
            s += "\n## Adversarial critique\n";
            for c in &self.critique {
                s += &format!("- **{}** ({}) {} — {} → {}\n", c.severity, c.role, c.title, c.detail, c.suggestion);
            }
        }
        s
    }
}

/// Task id of the single Unity Systems task of a Quick Edit.
pub const QUICK_EDIT_TASK: &str = "quick-edit";

/// Minimal blueprint for a Quick Edit: one Unity Systems task, no assets, no
/// critique — stored like any blueprint so the scheduler, checkpoints and the
/// merge queue work unchanged.
pub fn quick_edit_blueprint(prompt: &str) -> FeatureBlueprint {
    let first = prompt.lines().next().unwrap_or(prompt).trim();
    let title: String = first.chars().take(60).collect();
    let detail = format!(
        "QUICK EDIT requested by the developer:\n\n{prompt}\n\n\
         Rules for a quick edit:\n\
         - Make the smallest change that does exactly what is asked. No refactors, no renames beyond the request, no new assets, no new packages.\n\
         - Call gdd_and_symbol_indexer to find the code first; edit existing files rather than adding new systems.\n\
         - After every C# edit call unity_compile and fix errors until it reports 0 errors (if the Editor is offline, say so in your summary).\n\
         - If an EditMode test covers the code you touched, run unity_run_tests for it.\n\
         - Finish with a short summary: files changed, what changed, how to verify it in Play Mode. If the request is ambiguous or too large for a quick edit, reply `STATUS: BLOCKED` with the reason instead of guessing."
    );
    FeatureBlueprint {
        title: if title.is_empty() { "Quick edit".into() } else { format!("Quick edit: {title}") },
        summary: prompt.to_owned(),
        activated_agents: vec![Role::UnitySystems],
        architecture: Architecture { modules: vec![], event_channels: vec![], save_data_impact: "none expected".into(), integration_points: vec![] },
        assets: vec![],
        test_plan: vec![],
        tasks: vec![BlueprintTask { contract: Default::default(),
            id: QUICK_EDIT_TASK.into(),
            role: Role::UnitySystems,
            title: if title.is_empty() { "Quick edit".into() } else { title },
            detail,
            deps: vec![],
            produces_assets: vec![],
            consumes_assets: vec![],
            persona: None,
        }],
        risks: vec![],
        scope: ScopeEstimate { scripts: 1, models: 0, animations: 0, ui_screens: 0, sfx: 0 },
        critique: vec![],
        constraints: vec!["Quick Edit: minimal change, compile-clean".into()],
        gdd_sections: vec![],
        alternatives: vec![],
    }
}

pub fn strict_object(props: Value) -> Value {
    let required: Vec<String> = props.as_object().unwrap().keys().cloned().collect();
    json!({ "type": "object", "additionalProperties": false, "properties": props, "required": required })
}

fn str_array() -> Value {
    json!({ "type": "array", "items": { "type": "string" } })
}

fn role_enum() -> Value {
    json!({ "type": "string", "enum": crate::roles::ALL_ROLES.iter().map(|r| r.dir()).collect::<Vec<_>>() })
}

/// JSON Schema for `turn/start.outputSchema` (OpenAI strict-structured-output compatible:
/// every object closed, every property required).
pub fn blueprint_schema() -> Value {
    let class = strict_object(json!({
        "name": {"type":"string"},
        "kind": {"type":"string","enum":["pure-csharp","monobehaviour","scriptable-object","event-channel","editor"]},
        "responsibility": {"type":"string"}
    }));
    let module = strict_object(json!({
        "name": {"type":"string"}, "namespace": {"type":"string"}, "asmdef": {"type":"string"},
        "classes": {"type":"array","items": class}
    }));
    let architecture = strict_object(json!({
        "modules": {"type":"array","items": module},
        "eventChannels": str_array(),
        "saveDataImpact": {"type":"string"},
        "integrationPoints": str_array()
    }));
    let asset = strict_object(json!({
        "id": {"type":"string"},
        "kind": {"type":"string","enum":["model","animation","sprite","ui","audio","vfx"]},
        "name": {"type":"string"}, "description": {"type":"string"}, "budget": {"type":"string"},
        "clips": str_array()
    }));
    let test = strict_object(json!({
        "name": {"type":"string"},
        "kind": {"type":"string","enum":["play-mode","edit-mode","input-replay","profiler","independent-peers","rendering","console","owner-review"]},
        "asserts": {"type":"string"}
    }));
    let task = strict_object(json!({
        "id": {"type":"string"}, "role": role_enum(), "title": {"type":"string"}, "detail": {"type":"string"},
        "deps": str_array(), "consumesAssets": str_array(), "producesAssets": str_array(),
        "contract":strict_object(json!({"executionBase":{"type":"string"},"waitFor":str_array(),"handoffReview":{"type":"boolean"},
            "rules":{"type":"array","items":strict_object(json!({"task":{"type":"string"},"kind":{"type":"string","enum":["conditional","optional","advisory"]},"all":str_array(),"none":str_array()}))},
            "steps":str_array(),"methods":str_array(),"targets":str_array(),"requiredFiles":str_array(),
            "outputs":{"type":"array","items":strict_object(json!({"id":{"type":"string"},"path":{"type":"string"},"media":{"type":"string","enum":contracts::TYPES},"version":{"type":"integer","minimum":1}}))},
            "inputs":{"type":"array","items":strict_object(json!({"producer":{"type":"string"},"output":{"type":"string"},"media":{"type":"string","enum":contracts::TYPES},"version":{"type":"integer","minimum":1},"optional":{"type":"boolean"}}))},
            "checks":{"type":"array","items":{"type":"string","enum":["changed-files","compile","edit-mode","play-mode","independent-peers","rendering","console","owner-review"]}}}))
    }));
    let scope = strict_object(json!({
        "scripts": {"type":"integer"}, "models": {"type":"integer"}, "animations": {"type":"integer"},
        "uiScreens": {"type":"integer"}, "sfx": {"type":"integer"}
    }));
    strict_object(json!({
        "title": {"type":"string"},
        "summary": {"type":"string"},
        "activatedAgents": {"type":"array","items": role_enum()},
        "architecture": architecture,
        "assets": {"type":"array","items": asset},
        "testPlan": {"type":"array","items": test},
        "tasks": {"type":"array","items": task},
        "risks": str_array(),
        "scope": scope,
        "gddSections": str_array(),
        "alternatives": str_array()
    }))
}

/// Schema for one critique pass (`unity-systems` / `qa-telemetry`).
pub fn critique_schema() -> Value {
    let finding = strict_object(json!({
        "owner":{"type":"string"}, "startGate":{"type":"string","enum":["advisory","fix-before-start","dependency","external"]},
        "severity": {"type":"string","enum":["blocker","major","minor"]},
        "title": {"type":"string"}, "detail": {"type":"string"}, "suggestion": {"type":"string"}
    }));
    strict_object(json!({ "findings": {"type":"array","items": finding} }))
}

#[derive(Debug, Clone, Deserialize)]
pub struct CritiqueOutput {
    pub findings: Vec<RawFinding>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawFinding {
    #[serde(default,rename="startGate")]
    pub start_gate:String,
    #[serde(default)]
    pub owner: String,
    pub severity: String,
    pub title: String,
    pub detail: String,
    pub suggestion: String,
}

/// Extract a JSON object from an agent message (raw JSON, fenced ```json, or
/// the first balanced `{...}` block).
pub fn extract_json(text: &str) -> Option<Value> {
    if let Ok(v) = serde_json::from_str::<Value>(text.trim()) {
        return Some(v);
    }
    if let Some(start) = text.find("```") {
        let rest = &text[start + 3..];
        let rest = rest.strip_prefix("json").unwrap_or(rest);
        if let Some(end) = rest.find("```") {
            if let Ok(v) = serde_json::from_str(rest[..end].trim()) {
                return Some(v);
            }
        }
    }
    let bytes = text.as_bytes();
    let start = text.find('{')?;
    let (mut depth, mut in_str, mut esc) = (0i32, false, false);
    for (i, &b) in bytes.iter().enumerate().skip(start) {
        if in_str {
            match (esc, b) {
                (true, _) => esc = false,
                (false, b'\\') => esc = true,
                (false, b'"') => in_str = false,
                _ => {}
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return serde_json::from_str(&text[start..=i]).ok();
                }
            }
            _ => {}
        }
    }
    None
}

/// Prompt used to draft (or revise) a blueprint.
pub fn drafting_prompt(request: &str, kind: TaskKind, suggested: &[Role], constraints: &[String], previous: Option<&FeatureBlueprint>) -> String {
    let mut p = format!(
        "Draft a Feature Blueprint Card for this request (classified as {}).\n\nREQUEST:\n{request}\n\n\
         Router suggestions (audit each discipline against the deliverables, including specialists missed by routing): {}.\n\
         Call game_context_snapshot first, and gdd_and_symbol_indexer to reuse existing C# systems.\n\
         Plan by deliverable. Assign authored geometry to 3d-modeling, rigs and clips to animation-rigging, \
         concepts, sprites, icons, UI layouts, localization and Effekseer to 2d-ui-design, music and SFX to audio-sound. \
         Give unity-systems the gameplay code, editor blockout and accepted runtime wiring. Use the orchestrator for design decisions. \
         Separate reusable contracts, early specialist preproduction, production, integration and final independent QA. \
         When the request explicitly requires working on an exact Git revision, copy the requested commit ID (12-40 hex digits) \
         into contract.executionBase on the first root task only. It fixes the starting checkout for the entire workflow. \
         Use the empty string everywhere else, including comparisons to a historical reference on the current project. \
         Never guess the ID or import another workflow's files into an exact baseline. \
         For each edit-mode or play-mode testPlan entry use an exact NUnit method name, preferably fully qualified. \
         Put the scenario and expected behavior in asserts. Identify the existing test or assign its implementation. \
         For a full suite use exactly EditMode tests or PlayMode tests. Preserve every required named case. \
         Use owner-review for static art or document reviews, and keep their criteria and evidence in QA. \
         Keep console, rendering, independent-peers, input-replay and profiler checks under their own kinds. \
         Do not invent deliverables for code-only, reuse-only or greybox work. Explicitly honor exclusions. \
         Copy each requested module step UUID into contract.steps on one task. Only for explicit required-method steps, put the requested tool name in contract.methods and assign a role permitted to call it. Otherwise use [] for these fields. Give implementation tasks a contract with concrete writable targets (exact relative paths or directories ending in /), requiredFiles and changed-files. Use compile, edit-mode and play-mode for required executable checks. Use independent-peers, rendering, console and owner-review only when that evidence is required. Declare each required produced file in contract.outputs as {{id, path, media, version}}, also include path in requiredFiles. A consumer names producer task ID, output ID, identical media and positive integer version in contract.inputs. A required input adds a dependency. Optional inputs never block and may not replace required work. Use empty arrays for non-applicable fields. Never invent existing paths. \
         Assign producesAssets exactly once to the owning specialist task which actually calls submit_for_review, including when submission follows drafting and specialist review. Use consumesAssets only for accepted inputs. Earlier draft reviewers and the submit task depend on task IDs and check the same staged path and SHA-256, never consume or submit an unaccepted draft. Require a new review after any change. \
         Non-producing tasks use []. Split work by character, screen, cue family or independent file set. \
         Give each task distinct paths, input revisions and handoff evidence. Keep unrelated siblings independent. \
         Use contract.waitFor for prerequisites from a different workflow, e.g. [\"#12/core-types\",\"#8/rig\"] on the first task actually consuming them. Use read:#12/core-types to inspect and verify a contract without importing its files when another producer owns the implementation. Declare both producers and identify the single implementation to check out for overlapping ownership. Use source:#12/core-types only for a source-only implementation dependency with disjoint declared write targets. It permits starting while the producer is being verified. Never use it for QA, handoff reviews, assets or runtime requirements. Use #12 alone only for a required project merge. Use exact queue numbers and task IDs from the supplied context, never guess. Use [] if none. Run independent tasks first. Use contract.rules only for conditional prerequisites or nonblocking optional and advisory hints. Use all and none arrays of task/ID, asset/ID or role/slug facts. Use [] by default. Set handoffReview true only when a separate read-only review of a risky producer is needed before consumers. Schedule shared contracts and foundations early. Use only true producer-consumer edges. \
         Independent tasks run concurrently, so name ownership boundaries and shared interfaces. Respect all \
         external prerequisites, locks, budgets, acceptance criteria and previous decisions. \
         Rules: task ids are short kebab-case; asset-producing tasks come before the unity-systems wiring \
         task that `consumesAssets` them; exactly one qa-telemetry task depends on all implementation tasks; \
         every asset has a budget per .gamedev-agent/GLOBAL_RULES.md; animations list individual clips; \
         `gddSections` lists the Docs/GDD.md section ids this feature implements or changes (see DESIGN DOC SECTIONS \
         in your instructions; empty if none); `alternatives` lists approaches you considered and rejected, each with \
         the reason (one line each; empty if the approach is obvious).\n\
         Respond ONLY with JSON matching the output schema.",
        kind.label(),
        suggested.iter().map(|r| r.dir()).collect::<Vec<_>>().join(", ")
    );
    if !constraints.is_empty() {
        p += &format!("\n\nHUMAN CONSTRAINTS (must be honoured):\n- {}", constraints.join("\n- "));
    }
    if let Some(prev) = previous {
        p += &format!(
            "\n\nPREVIOUS DRAFT (revise it; address every critique finding):\n{}",
            serde_json::to_string_pretty(prev).unwrap_or_default()
        );
    }
    p
}

pub fn critique_prompt(role: Role, bp: &FeatureBlueprint) -> String {
    let focus = match role {
        Role::UnitySystems => "save-data compatibility breaks, physics/update-order race conditions, \
            MonoBehaviour coupling, missing event channels, asmdef cycles, serialization pitfalls, scope bloat",
        Role::QaTelemetry => "untestable acceptance criteria, scenario titles used as NUnit method names, \
            static reviews incorrectly assigned to Unity test suites, missing Play Mode / input-replay coverage, \
            frame-time / draw-call / GC risks, flaky timing, missing localization keys, scope bloat",
        Role::Modeling3d => "geometry and reference readiness, scale, LOD, sockets, collision budgets, reuse and license provenance",
        Role::AnimationRigging => "rig and socket versions, root motion, timing and per-character clip ownership",
        Role::UiDesign2d => "visual references, screen and effect ownership, accessibility, localization, readability and asset budgets",
        Role::AudioSound => "cue ownership, loop boundaries, mixing headroom, reuse rights and confirmed playback events",
        _ => "edge cases and scope bloat",
    };
    format!(
        "ADVERSARIAL CRITIQUE PASS (fast, read-only). Review this Feature Blueprint as the {} agent. \
         Focus on: {focus}. Report only remaining actionable defects in this exact plan. Do not repeat \
         a resolved finding or demand implementation evidence at design time. Return an empty list if clean. \
         Never waive required gates. Use owner = self for issues fixable here. For a deliverable owned by a \
         declared prerequisite, use its exact workflow reference as owner and name the required contract. \
         Use owner = external for decisions requiring human authority. startGate is independent of severity. \
         advisory means implementation or QA can handle it safely in scope. Use fix-before-start only for \
         an actual launch hazard. Use dependency for a missing prerequisite and external for a necessary \
         decision, missing permission or protected action. Never clear an explicit dependency or hard safety check. Report at most 6 findings; use `blocker` only for things that would break \
         the build, save data or the frame budget. Respond ONLY with JSON matching the output schema.\n\n{}",
        role.display_name(),
        serde_json::to_string_pretty(bp).unwrap_or_default()
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn sample() -> FeatureBlueprint {
        serde_json::from_value(json!({
            "title": "Grapple Hook",
            "summary": "Traversal ability.",
            "activatedAgents": ["unity-systems","3d-modeling","qa-telemetry"],
            "architecture": {"modules":[{"name":"Traversal","namespace":"Game.Traversal","asmdef":"Game.Traversal",
                "classes":[{"name":"GrappleSolver","kind":"pure-csharp","responsibility":"rope physics"}]}],
                "eventChannels":["OnGrappleFired"],"saveDataImpact":"none","integrationPoints":["PlayerController"]},
            "assets":[{"id":"hook-model","kind":"model","name":"Hook","description":"metal hook","budget":"Prop < 3k tris","clips":[]}],
            "testPlan":[{"name":"GrappleAttaches","kind":"play-mode","asserts":"attaches within 0.2s"}],
            "tasks":[
                {"id":"core","role":"unity-systems","title":"Solver","detail":"","deps":[],"consumesAssets":[]},
                {"id":"hook","role":"3d-modeling","title":"Hook model","detail":"","deps":[],"consumesAssets":[]},
                {"id":"wire","role":"unity-systems","title":"Prefab wiring","detail":"","deps":["core","hook"],"consumesAssets":["hook-model"]},
                {"id":"qa","role":"qa-telemetry","title":"Verify","detail":"","deps":["wire"],"consumesAssets":[]}
            ],
            "risks":["rope jitter"],
            "scope":{"scripts":3,"models":1,"animations":0,"uiScreens":0,"sfx":0}
        }))
        .unwrap()
    }

    #[test]
    fn draft_flags_review_titles_before_approval_without_changing_stored_plans() {
        let mut bp = sample();
        for (kind, name) in [
            ("edit-mode", "Animation and socket handoff"),
            ("play-mode", "E01 — Canonical hash and compatibility"),
            ("edit-mode", "PlayMode tests"),
            ("play-mode", "Fixture..Method"),
            ("owner-review", "  "),
        ] {
            bp.test_plan[0].kind = kind.into();
            bp.test_plan[0].name = name.into();
            let saved = bp.clone();
            assert!(bp.validate_draft_tests().is_err(), "{kind} {name}");
            assert_eq!(bp.test_plan, saved.test_plan);
            assert!(bp.to_dag().is_ok());
        }
    }

    #[test]
    fn draft_accepts_nunit_identities_suites_and_external_reviews() {
        let mut bp = sample();
        for (kind, name) in [
            ("edit-mode", "EditMode tests"),
            ("play-mode", "PlayMode tests"),
            ("play-mode", "GrappleAttaches"),
            ("edit-mode", "Game.Tests.Fixture+Cases.Rule(1, \"label with spaces\")"),
            ("owner-review", "Animation and socket handoff"),
            ("input-replay", "Existing combat input regression"),
            ("independent-peers", "Recovery before timeout"),
        ] {
            bp.test_plan[0].kind = kind.into();
            bp.test_plan[0].name = name.into();
            bp.validate_draft_tests().unwrap();
        }
    }

    #[test]
    fn unknown_asset_cannot_disappear_from_a_task() {
        let mut bp=sample();
        bp.tasks[2].consumes_assets.push("ghost".into());
        assert!(bp.to_dag().is_err());
    }
    #[test]
    fn blueprint_to_dag_binds_declared_assets() {
        let bp = sample();
        let mut bp2 = bp.clone();
        bp2.tasks[2].deps = vec!["core".into()]; // forgot to depend on the modeling task
        let dag = bp2.to_dag().unwrap();
        assert_eq!(dag.get("wire").unwrap().consumes_assets, vec!["hook-model"]);
        assert!(dag.get("wire").unwrap().deps.contains(&"hook".to_string()), "implicit dep on the producing role");
        assert!(bp.to_markdown().contains("Grapple Hook"));
    }

    #[test]
    fn quick_edit_blueprint_is_one_systems_task() {
        let bp = quick_edit_blueprint("Increase PlayerController.jumpHeight to 7");
        let dag = bp.to_dag().unwrap();
        let nodes: Vec<_> = dag.nodes().collect();
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].role, Role::UnitySystems);
        assert_eq!(nodes[0].id, QUICK_EDIT_TASK);
        assert!(nodes[0].detail.contains("unity_compile"));
        assert!(bp.title.starts_with("Quick edit: Increase"));
        assert!(!bp.has_blockers());
    }

    #[test]
    fn schema_is_strict() {
        let s = blueprint_schema();
        fn walk(v: &Value) {
            if v.get("type") == Some(&json!("object")) {
                assert_eq!(v["additionalProperties"], json!(false));
                let props = v["properties"].as_object().unwrap();
                let req: Vec<&str> = v["required"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
                for k in props.keys() {
                    assert!(req.contains(&k.as_str()), "{k} not required");
                }
                props.values().for_each(walk);
            }
            if let Some(items) = v.get("items") {
                walk(items);
            }
        }
        walk(&s);
        walk(&critique_schema());
    }

    #[test]
    fn extracts_json_from_chatter() {
        let v = extract_json("Sure!\n```json\n{\"a\": 1}\n```\nDone").unwrap();
        assert_eq!(v["a"], 1);
        let v = extract_json("prefix {\"a\": {\"b\": \"}\"}} suffix").unwrap();
        assert_eq!(v["a"]["b"], "}");
    }
}
