//! Builds each agent's developer instructions from the `.gamedev-agent/`
//! bundle in its worktree: harness contract + GLOBAL_RULES + STYLE_BIBLE (art
//! roles) + role AGENT.md + role MEMORY.md.

use crate::guard::WriteGuard;
use crate::roles::{Role, COMMON_TOOLS, GLOBAL_DENY};
use std::path::Path;

const MEMORY_BEGIN: &str = "<!-- studio:memory:begin -->";
const MEMORY_END: &str = "<!-- studio:memory:end -->";

fn read_or_default(root: &Path, rel: &str, fallback: Option<&'static str>) -> String {
    std::fs::read_to_string(root.join(rel))
        .ok()
        .or_else(|| fallback.map(str::to_owned))
        .unwrap_or_default()
}

pub fn read_memory(root: &Path, role: Role) -> String {
    read_or_default(root, &format!(".gamedev-agent/{}/MEMORY.md", role.dir()), studio_templates::memory_seed(role.dir()))
}

fn harness_contract(role: Role, idea: Option<&str>, worktree: &Path) -> String {
    let guard = WriteGuard::new(role, idea);
    let mut tools: Vec<&str> = COMMON_TOOLS.to_vec();
    tools.extend_from_slice(role.tools());
    format!(
        "# HARNESS CONTRACT — MAGS\n\
         You are the **{name}** agent (`{dir}`){idea_line}.\n\
         Working directory (your git worktree): `{wt}`. Never commit to main; the harness commits and merges for you.\n\
         \n\
         **You may write only:** {allow}{mailbox}\n\
         **Never write (raw Unity YAML / harness files):** {deny}\n\
         Scene, prefab, material, animator and ScriptableObject-asset changes go through `unity_prefab_wire` or `unity_live_eval`.\n\
         Writes outside the allowlist are reverted automatically and reported.\n\
         \n\
         **Studio MCP tools available to you:** {tools}\n\
         Generated assets go to `_Staging/{staging}/<kind>/` and must be submitted with `submit_for_review` \
         (it runs the automated budget/style gate before the human Tier-2 review). Unity may not wire an asset until it is accepted.\n\
         Call `report_progress` at meaningful milestones. Before finishing, record reusable conventions, pitfalls or \
         decisions with `memory_append` (Memory Hygiene Rule).\n\
         \n\
         For an assigned read-only handoff review, use STATUS: NEEDS_REPAIR when a concrete failed check requires the producer to change its output. Use BLOCKED for missing tools, access or owner decisions.\n\
         **End every turn** with a short summary block:\n\
         ```\nSTATUS: DONE | BLOCKED | NEEDS_REVIEW | NEEDS_REPAIR\nCHANGED: <files>\nSUBMITTED: <review items or none>\nNOTES: <1-3 lines>\n```\n",
        name = role.display_name(),
        dir = role.dir(),
        idea_line = idea.map(|i| format!(" working on idea `{i}`")).unwrap_or_default(),
        wt = worktree.display(),
        allow = guard.allow_patterns().iter().map(|p| format!("`{p}`")).collect::<Vec<_>>().join(", "),
        mailbox = if role.needs_worktree() && idea.is_some() {
            ". For local parallel work only, you may also write `Library/MAGS-Team/outbox.txt` when the scheduler assigns it. The inbox is read-only"
        } else { "" },
        deny = GLOBAL_DENY.iter().take(8).map(|p| format!("`{p}`")).collect::<Vec<_>>().join(", "),
        tools = tools.iter().map(|t| format!("`{t}`")).collect::<Vec<_>>().join(", "),
        staging = idea.unwrap_or("<idea-id>"),
    )
}

/// Full developer instructions for a role in `worktree`.
pub fn developer_instructions(worktree: &Path, role: Role, idea: Option<&str>, extra: Option<&str>) -> String {
    let mut s = harness_contract(role, idea, worktree);
    s += "\n---\n# GLOBAL_RULES.md\n";
    s += &read_or_default(worktree, ".gamedev-agent/GLOBAL_RULES.md", Some(studio_templates::global_rules()));
    if role.uses_style_bible() {
        s += "\n---\n# STYLE_BIBLE.md\n";
        s += &read_or_default(worktree, ".gamedev-agent/style-bible/STYLE_BIBLE.md", Some(studio_templates::style_bible()));
    }
    s += &format!("\n---\n# {}/AGENT.md\n", role.dir());
    s += &read_or_default(worktree, &format!(".gamedev-agent/{}/AGENT.md", role.dir()), studio_templates::agent_md(role.dir()));
    if crate::capability_catalog::for_role(role) {
        s += "\n---\n";
        s += &crate::capability_catalog::markdown();
    }
    s += &format!("\n---\n# {}/MEMORY.md (your memory)\n{MEMORY_BEGIN}\n", role.dir());
    s += &read_memory(worktree, role);
    s += &format!("\n{MEMORY_END}\n");
    if let Some(x) = extra {
        s += "\n---\n";
        s += x;
    }
    s
}

/// Re-read MEMORY.md into an existing instruction string (fresh-worker handoff).
pub fn refresh_memory_section(instructions: &str, worktree: &Path, role: Role) -> String {
    match (instructions.find(MEMORY_BEGIN), instructions.find(MEMORY_END)) {
        (Some(a), Some(b)) if b > a => format!(
            "{}{MEMORY_BEGIN}\n{}\n{}",
            &instructions[..a],
            read_memory(worktree, role),
            &instructions[b..]
        ),
        _ => instructions.to_owned(),
    }
}

/// Task prompt for a DAG node.
pub fn task_prompt(idea_title: &str, blueprint_md: &str, task_title: &str, task_detail: &str, upstream_notes: &[String]) -> String {
    let mut p = format!(
        "TASK: {task_title}\n\n{task_detail}\n\nThis task is part of the approved feature **{idea_title}**. \
         The approved Feature Blueprint Card follows; stay inside its scope.\n\n{blueprint_md}\n"
    );
    if !upstream_notes.is_empty() {
        p += "\nNOTES FROM UPSTREAM TASKS:\n";
        for n in upstream_notes {
            p += &format!("- {n}\n");
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composes_bundle_and_refreshes_memory() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::create_dir_all(d.join(".gamedev-agent/3d-modeling")).unwrap();
        std::fs::write(d.join(".gamedev-agent/3d-modeling/MEMORY.md"), "- grid 2m\n").unwrap();
        let s = developer_instructions(d, Role::Modeling3d, Some("idea-0002-crate"), None);
        assert!(s.contains("_Staging/idea-0002-crate/models/**"));
        assert!(s.contains("- grid 2m"));
        assert!(s.contains("STYLE_BIBLE"));
        assert!(s.contains("mesh_budget_and_rig_auditor"));
        assert!(!s.contains("# Studio capabilities"), "only planners get the catalog");
        let o = developer_instructions(d, Role::Orchestrator, None, None);
        assert!(o.contains("# Studio capabilities") && o.contains("studio_job") && o.contains("Human-only"));
        std::fs::write(d.join(".gamedev-agent/3d-modeling/MEMORY.md"), "- grid 4m\n").unwrap();
        let r = refresh_memory_section(&s, d, Role::Modeling3d);
        assert!(r.contains("- grid 4m") && !r.contains("- grid 2m"));
        let sys = developer_instructions(d, Role::UnitySystems, None, None);
        assert!(!sys.contains("# STYLE_BIBLE.md"));
    }
}
