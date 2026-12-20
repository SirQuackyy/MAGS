//! Dynamic task routing: classify a prompt and activate only the minimal set
//! of agents. This deterministic first pass decides *whether* the orchestrator
//! and worktrees are needed at all; for non-ideation work the orchestrator's
//! blueprint can refine the role set before the Tier-1 gate.

use crate::roles::Role;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;


#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TaskKind {
    /// Brainstorming / GDD questions — ideation agent only, no worktrees, no engine locks.
    Ideation,
    /// C# system work or bugfix — Unity Systems + QA.
    CodeOnly,
    /// Asset creation without new gameplay code.
    AssetOnly,
    /// Orchestrator → (Ideation) → Systems/3D/Anim/UI/Audio in parallel → QA → merge queue.
    FullFeature,
    /// Small tweak: one Unity Systems agent, no blueprint gate, compile-clean diff → Apply / Discard.
    QuickEdit,
}

impl TaskKind {
    pub fn label(self) -> &'static str {
        match self {
            TaskKind::Ideation => "Ideation",
            TaskKind::CodeOnly => "Code-Only",
            TaskKind::AssetOnly => "Asset-Only",
            TaskKind::FullFeature => "Full-Feature",
            TaskKind::QuickEdit => "Quick Edit",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Classification {
    pub kind: TaskKind,
    /// Worker roles to activate (the orchestrator is implied for every kind except Ideation).
    pub roles: BTreeSet<Role>,
    /// 0..=100
    pub confidence: u8,
    pub rationale: Vec<String>,
    /// The prompt looks like a small tweak that Quick Edit could handle (shown as a hint).
    #[serde(default)]
    pub quick_edit_suggested: bool,
}

impl Classification {
    pub fn needs_orchestrator(&self) -> bool {
        self.kind != TaskKind::Ideation
    }
    pub fn needs_worktrees(&self) -> bool {
        self.roles.iter().any(|r| r.needs_worktree())
    }
    pub fn needs_engine(&self) -> bool {
        self.roles.contains(&Role::UnitySystems) || self.roles.contains(&Role::QaTelemetry)
    }
}

struct Lexicon {
    role: Option<Role>,
    words: &'static [&'static str],
}

const IDEATION: &[&str] = &[
    "brainstorm", "ideas", "idea for", "pitch", "what if", "suggest", "concept", "lore", "worldbuilding",
    "quest ideas", "progression loop", "game design", "gdd", "design doc", "mechanic ideas", "inspire",
    "explore options", "how could", "what would", "archetype",
];

const BUILD_VERBS: &[&str] = &[
    "implement", "add ", "build", "create", "make ", "wire", "integrate", "hook up", "ship", "fix",
    "refactor", "generate", "model ", "animate", "compose", "write ",
];

const CODE: &[&str] = &[
    "bug", "fix", "crash", "exception", "nullreference", "null reference", "refactor", "c#", "script",
    "system", "controller", "save data", "savegame", "save system", "physics", "collision", "input",
    "state machine", "ai behavio", "pathfinding", "inventory", "damage", "health", "test", "performance",
    "gc alloc", "frame time", "scriptableobject", "event channel", "assembly definition", "asmdef",
    "netcode", "cooldown", "ability", "spawn",
];

const LEXICONS: &[Lexicon] = &[
    Lexicon {
        role: Some(Role::Modeling3d),
        words: &[
            "3d model", "model ", "models", "mesh", "prop", "props", "fbx", "glb", "sculpt", "texture",
            "pbr", "low-poly", "low poly", "modular", "kit piece", "weapon model", "character model",
            "collider mesh", "environment art",
        ],
    },
    Lexicon {
        role: Some(Role::AnimationRigging),
        words: &[
            "animation", "animations", "anim ", "rig", "rigging", "skeleton", "walk cycle", "run cycle",
            "idle", "attack_", "attack anim", "retarget", "mocap", "blend tree", "root motion", "keyframe",
        ],
    },
    Lexicon {
        role: Some(Role::UiDesign2d),
        words: &[
            " ui", "ui ", "hud", "menu", "button", "screen", "sprite", "icon", "uxml", "uss", "ui toolkit",
            "vfx", "effekseer", "visual effects", "concept sheet", "key art", "wireframe", "health bar", "tooltip", "inventory screen", "2d art", "atlas", "font", "localiz",
        ],
    },
    Lexicon {
        role: Some(Role::AudioSound),
        words: &[
            "sound", "sfx", "audio", "music", "footstep", "ambience", "ambient", "soundtrack", "stinger",
            "voice", "lufs", "soundbank", "whoosh", "impact sound",
        ],
    },
];

fn count_hits(text: &str, words: &[&str]) -> usize {
    words.iter().filter(|w| text.contains(*w)).count()
}

const TWEAK_VERBS: &[&str] = &[
    "make ", "change ", "increase ", "decrease ", "raise ", "lower ", "rename ", "tweak ", "adjust ", "fix ",
    "set ", "double ", "halve ", "speed up", "slow down", "reduce ", "bump ", "swap ", "flip ", "invert ",
];

/// `quick: …` / `/quick …` → the prompt without the prefix.
pub fn strip_quick_prefix(prompt: &str) -> Option<String> {
    let t = prompt.trim_start();
    let lower = t.to_ascii_lowercase();
    for p in ["/quick:", "/quick", "quick:"] {
        if let Some(rest) = lower.strip_prefix(p) {
            if p == "/quick" && !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
                continue; // e.g. "/quickly"
            }
            let body = t[p.len()..].trim().to_owned();
            return (!body.is_empty()).then_some(body);
        }
    }
    None
}

/// Heuristic: a short imperative tweak that names a number or an existing
/// symbol ("increase PlayerController.jumpHeight to 7", "make the dash 20% faster").
pub fn looks_like_quick_edit(prompt: &str) -> bool {
    let t = prompt.trim();
    if t.is_empty() || t.ends_with('?') || t.split_whitespace().count() > 30 || t.lines().count() > 3 {
        return false;
    }
    let lower = format!("{} ", t.to_lowercase());
    if !TWEAK_VERBS.iter().any(|v| lower.starts_with(v) || lower.contains(&format!(" {v}"))) {
        return false;
    }
    if LEXICONS.iter().any(|lex| count_hits(&format!(" {lower}"), lex.words) > 0) || count_hits(&lower, IDEATION) > 0 {
        return false;
    }
    let has_number = t.chars().any(|c| c.is_ascii_digit());
    let has_symbol = t.split(|c: char| c.is_whitespace() || c == ',' || c == '`').any(|w| {
        let w = w.trim_matches(|c: char| !c.is_alphanumeric() && c != '.' && c != '_');
        w.ends_with(".cs")
            || (w.contains('.') && w.chars().next().is_some_and(char::is_alphabetic) && !w.ends_with('.'))
            || w.contains('_')
            || (w.len() > 3 && w.chars().skip(1).any(|c| c.is_ascii_uppercase()) && w.chars().any(|c| c.is_ascii_lowercase()))
    });
    has_number || has_symbol
}

/// Classify `prompt` (optionally with issue labels from GitHub/GitLab).
/// An explicit `quick:` / `/quick` prefix always routes to Quick Edit.
pub fn classify(prompt: &str, labels: &[String]) -> Classification {
    classify_opts(prompt, labels, false)
}

/// Rebuild the planning route from the saved workflow kind. Issue labels and
/// explicit feature requests can override what the prompt alone would suggest.
pub(crate) fn classify_saved_workflow(prompt: &str, kind: &str) -> Classification {
    let label = match kind {
        "Code-Only" => "code-only",
        "Asset-Only" => "asset",
        "Full-Feature" => "feature",
        _ => return classify(prompt, &[]),
    };
    classify(prompt, &[label.to_owned()])
}

/// Like [`classify`]; with `quick_auto`, prompts that [`looks_like_quick_edit`] route to Quick Edit too.
pub fn classify_opts(prompt: &str, labels: &[String], quick_auto: bool) -> Classification {
    // Keep ordered drafts on the blueprint path, even if quick edits are automatic.
    if prompt.starts_with(crate::module_path::PREFIX) {
        return classify_full(prompt, &["feature".to_owned()]);
    }
    if strip_quick_prefix(prompt).is_some() {
        return quick(vec!["explicit quick: prefix".into()], 95, true);
    }
    let suggested = looks_like_quick_edit(prompt);
    if suggested && quick_auto && labels.is_empty() {
        return quick(vec!["looks like a small tweak (autopilot.quick_edit_auto)".into()], 70, true);
    }
    let mut c = classify_full(prompt, labels);
    if suggested {
        c.quick_edit_suggested = true;
        c.rationale.push("looks like a small tweak — prefix with `quick:` to skip the blueprint".into());
    }
    c
}

fn quick(rationale: Vec<String>, confidence: u8, suggested: bool) -> Classification {
    Classification {
        kind: TaskKind::QuickEdit,
        roles: [Role::UnitySystems].into_iter().collect(),
        confidence,
        rationale,
        quick_edit_suggested: suggested,
    }
}

fn classify_full(prompt: &str, labels: &[String]) -> Classification {
    let text = format!(" {} {} ", prompt.to_lowercase(), labels.join(" ").to_lowercase());
    let mut rationale = vec![];

    let ideation_hits = count_hits(&text, IDEATION);
    let build_hits = count_hits(&text, BUILD_VERBS);
    let code_hits = count_hits(&text, CODE);
    let is_question = prompt.trim_end().ends_with('?');

    let mut asset_roles = BTreeSet::new();
    for lex in LEXICONS {
        let hits = count_hits(&text, lex.words);
        if hits > 0 {
            if let Some(r) = lex.role {
                rationale.push(format!("{} asset signals: {hits}", r.display_name()));
                asset_roles.insert(r);
            }
        }
    }

    let label_kind = labels.iter().find_map(|l| match l.to_lowercase().as_str() {
        "code-only" => Some(TaskKind::CodeOnly),
        "bug" | "type:bug" | "kind/bug" if !asset_roles.is_empty() && [
            "produce ", "create ", "draw ", "model a ", "animate ", "compose ", "author ", "generate ", "design a ",
        ].iter().any(|w| text.contains(w)) => Some(TaskKind::FullFeature),
        "bug" | "type:bug" | "kind/bug" => Some(TaskKind::CodeOnly),
        "idea" | "design" | "brainstorm" => Some(TaskKind::Ideation),
        "art" | "audio" | "asset" => Some(TaskKind::AssetOnly),
        "feature" | "enhancement" => Some(TaskKind::FullFeature),
        _ => None,
    });

    let kind = if let Some(k) = label_kind {
        rationale.push(format!("issue label → {}", k.label()));
        k
    } else if ideation_hits > 0 && (build_hits == 0 || (is_question && build_hits <= 1)) {
        rationale.push(format!("ideation signals: {ideation_hits}, build verbs: {build_hits}"));
        TaskKind::Ideation
    } else if is_question && build_hits == 0 && code_hits == 0 && asset_roles.is_empty() {
        rationale.push("open question with no build intent".into());
        TaskKind::Ideation
    } else if asset_roles.is_empty() {
        rationale.push(format!("code signals: {code_hits}, no asset signals"));
        TaskKind::CodeOnly
    } else if code_hits == 0 {
        rationale.push("asset signals only".into());
        TaskKind::AssetOnly
    } else {
        rationale.push(format!("code ({code_hits}) + assets ({})", asset_roles.len()));
        TaskKind::FullFeature
    };

    let mut roles = BTreeSet::new();
    match kind {
        TaskKind::Ideation => {
            roles.insert(Role::IdeationGeneralist);
        }
        TaskKind::CodeOnly => {
            roles.insert(Role::UnitySystems);
            roles.insert(Role::QaTelemetry);
        }
        TaskKind::AssetOnly => {
            roles.extend(asset_roles.iter().copied());
            if roles.is_empty() {
                roles.insert(Role::Modeling3d);
            }
        }
        TaskKind::FullFeature => {
            roles.insert(Role::UnitySystems);
            roles.insert(Role::QaTelemetry);
            roles.extend(asset_roles.iter().copied());
        }
        TaskKind::QuickEdit => {
            roles.insert(Role::UnitySystems);
        }
    }

    let signal = ideation_hits + code_hits + asset_roles.len() + build_hits;
    let confidence = if label_kind.is_some() { 90 } else { (40 + signal * 10).min(95) as u8 };
    Classification { kind, roles, confidence, rationale, quick_edit_suggested: false }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brainstorm_is_ideation_only() {
        let c = classify("Brainstorm three enemy archetypes for the swamp biome", &[]);
        assert_eq!(c.kind, TaskKind::Ideation);
        assert_eq!(c.roles.iter().copied().collect::<Vec<_>>(), vec![Role::IdeationGeneralist]);
        assert!(!c.needs_worktrees());
        assert!(!c.needs_engine());
    }

    #[test]
    fn bugfix_is_code_only() {
        let c = classify("Fix the NullReferenceException in SaveManager when loading slot 2", &[]);
        assert_eq!(c.kind, TaskKind::CodeOnly);
        assert!(c.roles.contains(&Role::UnitySystems) && c.roles.contains(&Role::QaTelemetry));
        assert_eq!(c.roles.len(), 2);
    }

    #[test]
    fn sound_only_is_asset_only() {
        let c = classify("Make footstep sounds for grass and stone", &[]);
        assert_eq!(c.kind, TaskKind::AssetOnly);
        assert_eq!(c.roles.iter().copied().collect::<Vec<_>>(), vec![Role::AudioSound]);
    }

    #[test]
    fn full_feature_activates_parallel_roles() {
        let c = classify(
            "Implement a grapple hook ability with a hook prop model, a throw animation, a HUD cooldown icon and a whoosh sound",
            &[],
        );
        assert_eq!(c.kind, TaskKind::FullFeature);
        for r in [Role::UnitySystems, Role::Modeling3d, Role::AnimationRigging, Role::UiDesign2d, Role::AudioSound, Role::QaTelemetry] {
            assert!(c.roles.contains(&r), "missing {r}");
        }
    }

    #[test]
    fn quick_edit_prefix_and_heuristic() {
        assert_eq!(strip_quick_prefix("quick: make jump 7").as_deref(), Some("make jump 7"));
        assert_eq!(strip_quick_prefix("  /quick  rename Foo to Bar").as_deref(), Some("rename Foo to Bar"));
        assert_eq!(strip_quick_prefix("/quickly add a boss"), None);
        assert_eq!(strip_quick_prefix("quick:"), None);
        let c = classify("quick: increase jump height", &[]);
        assert_eq!(c.kind, TaskKind::QuickEdit);
        assert_eq!(c.roles.iter().copied().collect::<Vec<_>>(), vec![Role::UnitySystems]);

        assert!(looks_like_quick_edit("Increase PlayerController.jumpHeight to 7"));
        assert!(looks_like_quick_edit("make the dash cooldown 0.5s"));
        assert!(looks_like_quick_edit("rename EnemyAI to EnemyBrain"));
        assert!(!looks_like_quick_edit("Implement a grapple hook ability with rope physics"));
        assert!(!looks_like_quick_edit("make 3 footstep sounds for grass"), "asset work is not a quick edit");
        assert!(!looks_like_quick_edit("what if the jump was higher?"));
        assert!(!looks_like_quick_edit("make it better"), "needs a number or a symbol");

        // suggestion only, unless autopilot.quick_edit_auto
        let c = classify("Increase PlayerController.jumpHeight to 7", &[]);
        assert_ne!(c.kind, TaskKind::QuickEdit);
        assert!(c.quick_edit_suggested);
        assert_eq!(classify_opts("Increase PlayerController.jumpHeight to 7", &[], true).kind, TaskKind::QuickEdit);
        assert_eq!(classify_opts("Implement a grapple hook", &[], true).kind, TaskKind::CodeOnly);
    }

    #[test]
    fn labels_override() {
        let c = classify("Grapple hook", &["bug".into()]);
        assert_eq!(c.kind, TaskKind::CodeOnly);
    }
}
