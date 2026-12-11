# Plugins

A plugin is a folder with a `plugin.toml` that adds any mix of:

| kind | what it does |
|---|---|
| `[[role]]` | a specialist **persona** on top of a built-in role (its sandbox, write allowlist, worktree and model) with its own instructions and tool list. The orchestrator may assign blueprint tasks to it. |
| `[[tool]]` | an **MCP tool** backed by a command: JSON arguments on stdin, one JSON result on stdout. `gamedev-studio-mcp` offers it to the roles it lists. |
| `[[gate]]` | a **merge gate**: a command that must exit 0 in each matching role worktree before the merge queue merges a feature. |
| `[[skill]]` | a **Codex skill** folder (with `SKILL.md`) attached for the roles it lists. |

A worked example lives in [`examples/plugins/lint-gate`](../examples/plugins/lint-gate): a
TODO/`Debug.Log` scanner tool, a no-`Debug.Log` merge gate, a read-only C# reviewer role and a
house-style skill.

## Where plugins live

* **Project** — `<project>/.gamedev-agent/plugins/<name>/`, committed with the game so the whole
  team gets the same roles, tools and gates.
* **This machine** — `<studio data dir>/plugins/<name>/` (`%LOCALAPPDATA%\gamedev-studio\plugins`,
  `~/Library/Application Support/gamedev-studio/plugins`), installed once and usable by every
  project.

A project copy shadows a machine copy with the same name. Either way a plugin is **active in a
project only when it is enabled there**: `.gamedev-agent/project.toml` →

```toml
[plugins]
enabled = ["lint-gate"]
```

Settings → Plugins lists every plugin found, toggles it per project, and adds plugins with
"+ Folder…" / "+ Zip…" (local files only — the studio never downloads plugins). A zip may contain
the plugin at its root or inside one top-level folder. Re-adding a plugin replaces the old copy.

## Consent

Tools and gates run **as you, outside the Codex sandbox**. A plugin that declares any `[[tool]]`
or `[[gate]]` therefore stays inactive until you click "Review commands & allow…", which shows
the exact command lines, timeouts and environment variables it will use. Consent is stored per
machine in the studio config as `plugin name → content hash` of every file in the plugin
folder: **any change to the plugin (a script, the manifest, an instruction file) deactivates it
until you review and allow it again.** Roles and skills alone run nothing and need no consent.
"Revoke on this machine" withdraws it.

What a plugin child gets:

* cwd = the calling agent's worktree (gates: each role worktree);
* a **cleared environment**: only `PATH`, temp/home/profile folders, locale and the Windows
  system variables, plus the variable names the tool/gate lists in `env`, plus
  `STUDIO_PLUGIN_DIR`, `STUDIO_PLUGIN`, `STUDIO_PROJECT_ROOT`, `STUDIO_WORKTREE`,
  `STUDIO_AGENT_ROLE`, `STUDIO_IDEA_ID`, `STUDIO_PERSONA`, and `PYTHONDONTWRITEBYTECODE=1`
  (no `__pycache__` appears in the plugin folder, which would change its hash);
* a timeout (`timeout_sec`, 1–900) after which it is killed, and capped output (1 MB stdout,
  64 KB stderr).

Secrets: a tool that needs an API key lists its name in `env` (for example `env =
["OPENAI_API_KEY"]`) and you store the key in Toolchain → API keys (Credential Manager /
Keychain); it is never written to plugin or project files.

## `plugin.toml` reference

```toml
name = "lint-gate"          # 2–40 chars a-z 0-9 '-', unique
version = "1.0.0"           # default 0.1.0
description = "…"
author = "…"

[[tool]]
name = "csharp_todo_scan"    # 3–48 chars a-z 0-9 '_'; must not collide with a built-in tool
description = "…"            # agents read this
command = ["python", "{plugin}/tools/todo_scan.py"]
timeout_sec = 30             # default 60
env = ["SOME_TOKEN"]         # extra variables passed through
roles = ["unity-systems", "qa-telemetry"]   # built-in role ids, "*", or persona ids
[tool.input_schema]          # JSON Schema of the arguments (or input_schema_file = "schema.json")
type = "object"

[[gate]]
name = "no-debug-log"
command = ["python", "{plugin}/gates/no_debug_log.py"]
timeout_sec = 60             # default 300
roles = ["unity-systems"]    # role worktrees it runs in; empty = every role with a worktree

[[role]]
id = "reviewer"              # persona id becomes "lint-gate/reviewer"
title = "C# Code Reviewer"
base = "qa-telemetry"        # default unity-systems
agent_md = "roles/reviewer.md"
tools = ["csharp_todo_scan", "unity_compile", "unity_console"]
worktree = false             # false = read-only advisor (read-only sandbox, never edits)
description = "…"            # shown to the orchestrator

[[skill]]
path = "skills/csharp-house-style"   # folder containing SKILL.md
roles = ["unity-systems", "reviewer"] # empty = every role
```

Commands: `{plugin}`, `{worktree}` and `{project}` are substituted in every argument; a
relative program path containing a slash is resolved inside the plugin folder; `python` /
`python3` resolve to whichever of `python3`, `python`, `py` is on PATH (the Windows Store alias
stub is skipped), so the same manifest works on Windows and macOS.

Validation (shown in Settings → Plugins, and the plugin stays inactive): unknown fields, bad
names, empty commands, out-of-range timeouts, paths that leave the plugin folder, a tool not
offered to any role, unknown role or tool references, a persona listing a built-in tool its base
role may not call, and symlinks anywhere in the plugin.

## Tool protocol

```
stdin : the tool arguments as one JSON object
stdout: one JSON value (the result); if other lines are printed, the last line that is JSON wins
exit  : 0 = success; non-zero = error (stderr, or stdout, is returned to the agent)
```

The result is returned as MCP `structuredContent` (objects) plus a pretty-printed text copy.
Tools appear to agents as `[plugin <name>] <description>`.

## Personas in blueprints

When the project has active plugin roles, the orchestrator's drafting prompt lists them and the
blueprint schema gains a `persona` field per task (`""` or a persona id). A persona task runs as
its base role — same worktree branch, write allowlist and merge order — but in its own Codex
thread with the persona's AGENT.md appended to the instructions, its skills attached, and a
tool list narrowed to what the persona names (common tools such as `memory_append` always stay;
built-ins never exceed the base role's allowlist). `worktree = false` personas get a read-only
sandbox. Unknown persona ids in a draft are dropped.

## Gates

After all tasks finish, the merge queue runs every enabled gate in each matching role
worktree (stdin: `{"role","idea","worktree","project"}`). If any gate fails, nothing is merged:
the feature card shows "Merge queue needs attention" with the failing gate and the tail of its
output (results are kept per feature). Fix the code (or the gate) and re-run the merge queue.
