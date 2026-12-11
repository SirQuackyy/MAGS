# Token budgets

Settings → **Token budgets** (also at the top of the **Usage** tab) caps how many tokens agents may
spend. Every cap is off until you set it.

| Cap | Scope | When it is reached |
|---|---|---|
| Per feature | All threads of one feature (drafting, critique, role tasks, review turns) | That feature's running task turns are interrupted and its tasks are marked *paused*. Other features keep going. |
| Per day | All agents of the project, local calendar day | Every agent stops. No new turn starts anywhere until local midnight or until you resume. |
| Per autopilot run | Features launched by the current autopilot session | Those features pause and the autopilot launches nothing new. |
| Rate-limit threshold | Any Codex rate-limit window ≥ X % used | Every agent stops until that window resets or you resume. |

- **What counts:** spend is input + output tokens. Cached input tokens are excluded by default (they are much cheaper). Turn on *Count cached input tokens* to include them.
- **Warnings:** at 80 % of a cap (`warn_pct`) you get one toast and one log line per scope.
- **When a cap is hit:**
  - Only agent turns are interrupted, via `turn/interrupt`. Merges and gates spend no tokens and are never interrupted. Ideation and drafting turns finish the turn they are on.
  - Interrupted tasks are paused, not failed, so no retry is used up. They stay paused across an app restart.
- **The banner** offers three ways out:
  - **Raise cap** multiplies the cap by 1.5. For the rate-limit threshold it adds 5 %.
  - **Resume once** gives 20 % of the cap as extra headroom (`resume_once_pct`), then pauses again.
  - **Resume** stops enforcing this scope until the next day, autopilot run or rate-limit window.
  - The top-bar **Resume** button counts as *Resume once*.
- **Estimates:** the Tier-1 gate and the Backlog tab show an estimated cost next to *Approve* and *Start autopilot*, plus how much of each cap is left.
  - Feature estimate: for each role, the median spend of that role's tasks in features you finished, times the number of tasks in the blueprint.
  - Autopilot estimate: the median finished-feature spend times the number of queued items.
  - With no finished features yet, it says "no history yet".

## Per-project override

`.gamedev-agent/project.toml` can override any field. The project value wins over the machine
config. Saving capabilities in the app keeps this table.

```toml
[budget]
feature_cap = 2000000        # tokens
daily_cap = 10000000
autopilot_run_cap = 20000000
rate_limit_stop_pct = 90     # 1–100
count_cached_input = false
warn_pct = 80
resume_once_pct = 20
```

Caps set here can't be raised from the banner; edit the file or use *Resume*.
