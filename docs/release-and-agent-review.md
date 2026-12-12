# Release manager & agent review

## Release tab

### Go / no-go checklist

One line per quality system the studio already runs, each **pass / warn / fail / not
configured**, with how old the answer is and an **Open** button to the tab that owns it:

| check | from | fails when | refresh |
|---|---|---|---|
| Tests | last `unity_run_tests` on the project (or Run now: EditMode, then PlayMode) | any test failed | Unity |
| C# compiles | last `unity_compile` on the project | compiler errors | Unity |
| Golden images | newest project run in `.gamedev-studio/golden/` | a view differs from its baseline | Golden tests tab |
| Soak test | soak runs of the last `soak_days` (14) | a High finding or a crashed run | Soak tab |
| Performance budget | newest profiler capture per scene | p95 above `perf_p95_budget_ms` (16.7) or the gate failed | — |
| Build size | newest build per target vs the median of the previous ones | the last build failed (warn above `build_size_warn_pct`, 10 %) | — |
| Licenses | license audit | errors (GPL in the build, NC in a commercial game…) | offline |
| Accessibility | static accessibility audit | errors | offline |
| Crash reports | open crash groups | a group from the version being released | — |
| Save compatibility | Tests/Saves snapshots vs the current save type | a shipped version can't migrate | offline |
| Localization | exported string tables vs `[localization] locales` | — (missing strings warn) | Unity |
| Store settings | Ship tab | — (warns when neither itch.io nor Steam is set up) | — |
| Code health | full analysis | high-severity findings or assembly cycles | offline |
| Architecture rules | `.gamedev-agent/architecture.toml` | `block` violations | offline |
| Test coverage | static reference coverage | — (untested public API warns) | offline |

The verdict is **NO-GO** with any fail, **GO (with warnings)** with any warn, else **GO**.
Settings live in `[release]` of `.gamedev-agent/project.toml` (`soak_days`,
`tests_max_age_days`, `perf_p95_budget_ms`, `build_size_warn_pct`,
`require_publish_settings`, `targets`, `disabled = ["coverage", …]`).

### Version, notes, tag

- **Version**: Patch / Minor / Major bump PlayerSettings `bundleVersion` and also raise the
  Android version code and iOS build number. With the Editor open the bridge
  (`release_version`, 0.10.0) sets PlayerSettings; otherwise `ProjectSettings.asset` is edited.
- **Draft notes**: features the studio merged since the latest `v*` tag (or the commit subjects).
- **Plan release** shows exactly what happens; **Create release branch + tag…** (confirmed;
  failing checks need an explicit "release anyway") prepends the notes to `Docs/CHANGELOG.md`
  (committed on its own), then creates `release/<version>` and the annotated tag `v<version>`
  at that commit. **Nothing is pushed.** Build the targets from the same screen, then publish from
  the Ship tab (every upload is confirmed there).

### Hotfix

Pick an older release tag, tick the commits to bring over, **Plan hotfix**, then **Create
hotfix branch…**: `hotfix/<patch-bumped version>` is created from the tag and the commits are
cherry-picked (`-x`) in a temporary worktree under `.gamedev-studio/hotfix/`, so your own
checkout is never touched. A conflict rolls everything back and names the commit.

## Agent review tab

Per role: task success rate (done ÷ finished) with an 8-week sparkline, retries, attempts,
merge-gate failures by gate, Tier-1 blueprint rejections / constraint edits (orchestrator),
Tier-2 asset rejections, tokens and minutes per task, and the role's current model route.

- **Failure patterns** — review feedback, rejection reasons and gate messages grouped by their
  strongest shared keyword (TF-IDF), with examples.
- **Routing advice** — cheaper (≥ 90 % success, ≥ 1.5× the median tokens per task at high
  effort → one effort step down) or stronger (< 60 % success → one effort step up, or back to the
  cloud model from a local one); needs ≥ 5 finished tasks. **Apply** changes Settings → Models.
- **Improvement proposals** — *Propose instruction improvements* asks the Ideation agent
  (read-only) for up to three find/replace edits to that role's `AGENT.md` or `GLOBAL_RULES.md`,
  validated against the current file. They show as diffs; **Accept…** writes the file and commits
  only it (refused if the file changed since), **Reject** records it. Accepted proposals show
  their before → after numbers once new tasks finish.

Agents read the stats (`agent_stats`) but never change instructions or routing.
