# Changelog

All notable changes to MAGS (Multi Agent Game Studio). The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). The Unity bridge package has its own
changelog in `crates/studio-templates/bundle/Packages/com.studio.agentbridge/CHANGELOG.md`.

## [Unreleased]

## [1.0.0]

- Add an opt-in dockable GPUI editor for a local Unity project with Scene and Game views, context-aware shortcuts, workspace layouts and interactive tool panels. The classic editor remains the default.
- Add staged asset and variant review, an animation sheet preview, Unity animation and Timeline tools, and explicit local drafts with ordered workflow steps.
- Bring together desktop and iPhone changes for protected workflow review, verification receipts and retry recovery. Companion build 137 is included as source.
- Support local desktop release packages when the optional hosted Companion adapter is unavailable. The original hosted deployment is being retired.
- Platform, physical device, hosted parity and sustained Scene performance evidence remain limited. The README describes what is verified and what needs a compatible environment.

## [0.6.0]

- Recover interrupted workflows and refresh task timelines while keeping approved inputs tied to their verified revision.
- Show why a blueprint is unavailable on iPhone and distinguish earlier merge checks from current results. Mac and iPhone sign in independently.
- Improve recovery after Unity Editor startup or verification failures, recover paid Tripo downloads, and handle a temporarily busy GitHub CLI without replaying writes.
- The AWS account service queues work for its assigned Unity Editor before the worker deadline starts. Waiting jobs retain their original IDs.

## [0.5.0]

- Create an account or sign in from Mac and iPhone, then choose a project from the account list. Connect personal GitHub storage and manage devices, provider keys and local or cloud model preferences.
- Restore the Companion workspace with Agent, Workflows, Review, Tools and Files. Preserve offline edits, recover interrupted work and keep unrelated decisions moving when a review is stale.
- Run Studio Codex, images and materials on AWS with the submitting account’s OpenAI API key. Cloud subscription login is disabled. Image generation uses the Images API. Material tools keep the original texture, maps and preview.
- Bring together task dependencies, workflow recovery, ownership transfer, deferred verification, preview retries and cumulative token reporting. Keep operator migration holds in force across upgrades.

## [0.4.0]

- Fixed macOS Unity launch selection. Incomplete apps and invalid signatures no longer win over a matching native Hub installation. The bridge checks project identity before recovering a killed compile or Console read. Tests and writes are never replayed on failure.
- AgentBridge 0.10.1 reports test startup errors and distinguishes dispatch, execution and waiting for the Editor. Updated Unity 6.5 API calls and managed compiler coverage.
- Fixed the missing Unity metadata in the Apple Silicon Jolt notices. Migration preserves custom packages and the previous archive.
- Recover an interrupted Tripo result download using `resumeJob` and the original arguments. Validate the provider result host without forwarding API credentials.
- Added **Settings → Project sync** for a paired service adapter. Start or stop a project session or sync once. This is opt-in. Unpaired installations continue to run locally. Hosted operations depend on the configured service and remain limited in staging.
- The stable updater accepts v0.4.0 from earlier releases on Windows x64, Apple Silicon and Linux x64.

## [0.3.0] - 2026-12-13

Desktop release for Windows x64, Apple Silicon and Linux x64. Users of v0.2.0 and the v0.3.0 beta can update through **Settings → Updates**.

- For trusted projects, **Settings → Tool approvals → Auto-accept all project tools** remembers consent on this device. Approved tools can run code, change files and consume provider credits. **Backlog → Autopilot** controls plan and asset decisions separately.
- **Workflows → Details → Retry failed tasks** retains completed work and retries the affected steps. Review any outstanding provider order before retrying it.
- Unity batch checks run serially with reduced parallelism. A killed compile or console check with no response gets one retry. Interrupted tests and edits stay visible for review.
- Includes the pinned Sculta integration, Blender MCP checks and Linux packaging for glibc 2.39 or newer. Hosted execution remains a separate staging service.

## [0.3.0-beta.1] - 2026-12-13

- Remember tool confirmation choices for trusted projects on this device. Review tool calls in Activity and turn automatic acceptance off from the top bar.
- Recover blocked dependencies, preserve successful work and show the failure reason before retrying.
- Queue Unity batch checks, bound their quiet periods and retry a killed compile or console call once with fewer workers. Failed tests and edits require explicit recovery.
- Install the verified Sculta CLI and MCP from wrong-nebula/sculta. Check Blender MCP with a running Blender instance on Linux CI.
- Add Linux setup, glibc 2.39 package checks and optional trust bundles for managed Linux networks. Hosted execution remains in development.

## [0.2.0] - 2026-12-13

- Open any tool on its own or combine modules into an ordered workflow. Add instructions to each step and review handoffs before approving the plan.
- Jump between sections, compare controls with previews on wide windows and keep project drafts separate.
- Find failed tasks and retry the affected work while preserving completed tasks.
- Improved macOS tool discovery, agent compatibility and packaging for Apple Silicon.
- Fixed stale map previews after rapid edits and a plan review issue when step notes included a previous workflow.

## [0.1.0] - early preview

- **New navigation**: a grouped sidebar (Plan & design, Build & code, Art & animation, Audio, World, QA & performance, Ship, Team & studio), pinned favourites, recent tabs and discipline workspaces.
- **Home dashboard**: what needs you (blueprints, reviews, scene conflicts, release checks) and suggested next steps with one-click jumps.
- **Global search** (Ctrl/Cmd+K): tabs, actions, features, backlog items, docs and your project's assets in one list.
- **Studio tour**: a first-run wizard (Codex sign-in, project, Doctor, starter kit, a first feature) and a short "?" guide on every tab.
- **Release manager** with a go/no-go checklist, version bumps, release tags and hotfix branches; **agent review** with per-role stats and instruction proposals.
- **Scene dressing**, **ragdolls / cloth / destruction**, **weather, day/night & water**, **vehicles**, **surface-aware audio** and a **2D animation suite**.
- **Texture upscaling**, **external model sources** with licence tracking, **localization visual QA** and a **multi-project workspace**.
- **Architecture guardrails**, **test coverage map**, **performance auto-fixer**, **dynamic difficulty**, **UI flow designer**, **sketch-to-level**, **image → 3D**, **PBR materials**, **gameplay cameras**, **abilities**, **inventory & system kits**, **lip-sync** and **voice dubbing**.
- **Adaptive music** with a full Music tab, **animator & VFX generators**, **lighting & terrain**, **enemy AI** behaviour trees, **feel tuner**, **golden-image** and **soak** tests, **Game CI**, **licence audit**, **local models**, **in-Editor chat**, **scene merge** and **devlogs**.
- Agents can use every studio capability through tools; publishing, GitHub writes, secrets and installs stay with you.
- Licensed under the Apache License 2.0.
