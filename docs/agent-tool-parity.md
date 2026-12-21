# Agent tool parity

Every human-facing action in the studio, what backs it, and how agents reach the same capability. Agents use studio MCP tools (role allowlists in `crates/studio-core/src/roles.rs`; the planners see the generated catalog from `crates/studio-core/src/capability_catalog.rs`). Engine work an MCP tool cannot drive directly is queued through the backlog: `studio_job` (kinds in `crates/studio-core/src/agent_jobs.rs`), `backlog` and `knowledge_remember` items run when the autopilot or the user starts them, so they never bypass the human gates.

Status: **covered** (a tool existed), **added** (new in this pass), **human-only** (deliberately not an agent tool — publishing, merges, GitHub writes, secrets, settings, installs, destructive or decision actions; agents get a read or dry-run variant where useful), **n/a** (plumbing or a pure UI surface).

`crates/studio-mcp/src/tools.rs` tests keep this file honest: every public `impl Studio` method must appear below, no row may be missing a status, and every tool named must exist.

The inventories below cover editor surfaces and engine actions. See [the editor inventory](editor/tool-workflows.md) for all 66 stable destinations.

## Tabs and surfaces

| Action | Backing function | Agent tool(s) | Status | Notes |
|---|---|---|---|---|
| Setup tab — Doctor, toolchain, starter kits, setup checklist | app/setup | `doctor_quick`, `unity_starter_kit_install`, `unity_setup_project`, `system_kits_list` | covered/added | installs stay human-only |
| Settings tab — models, budgets, voice, plugins, runners, updates, keys | app/settings | — | human-only | machine/project settings |
| Forge tab — Asset Forge (generate assets, image→3D) | app/forge | `image_generate`, `model_from_image`, `audio_generate`, `sfx_generate`, `asset_library_fetch` | covered |  |
| Backlog tab — backlog + autopilot | app/backlog | `backlog`, `studio_job`, `studio_status` | added | ordering/autopilot human-only |
| Blueprint tab — Tier-1 gate, DAG, timeline, review changes | app/blueprint | `studio_status` | covered | gate decisions human-only |
| Review tab — Tier-2 asset gate | app/review | `submit_for_review` | covered | accept/reject human-only |
| Pitches tab — ideation pitches | app/pitches | `game_context_snapshot` | covered | promote/reject human-only |
| Checkpoints tab — rewind | app/checkpoints | — | human-only |  |
| Toolchain tab — tool detection/installs | app/toolchain | `doctor_quick` | covered | installs human-only |
| Usage tab — tokens + rate limits + budgets | app/usage | `usage_report`, `studio_status` | added |  |
| Performance tab — history, perf fixer, size | app/performance | `perf_history`, `perf_audit`, `perf_fix`, `perf_verify`, `build_size_report` | added |  |
| Ship tab — builds, WebGL preview, publishing, GitHub | app/ship | `studio_job`, `publish_plan` | added | publish/GitHub/WebGL preview server human-only |
| Playtests tab — recordings, replays, AI playtester | app/playtests | `playtest_list`, `unity_input_record`, `unity_play_session`, `studio_job` | added |  |
| Heatmaps tab — heatmaps | app/heatmaps | `playtest_heatmap` | covered |  |
| Golden tab — golden-image tests | app/golden | `golden_capture`, `golden_compare`, `golden_accept`, `studio_job` | added | baseline acceptance human-only |
| Soak tab — soak tests | app/soak | `soak_report`, `studio_job` | added |  |
| Cutscenes tab — cutscenes | app/cutscenes | `cutscene_script`, `cutscene_build`, `cutscene_preview` | covered |  |
| Animator tab — animator controllers + rigging | app/animator | `animator_spec`, `animator_build`, `animator_inspect`, `rig_setup` | covered |  |
| Vfx tab — particle effects | app/vfx | `vfx_presets`, `vfx_build`, `vfx_preview` | covered |  |
| Localization tab — locales, translations, dubbing | app/localization | `unity_localization_tables`, `studio_job`, `voice_dub` | added | accepting translations human-only |
| Accessibility tab — audit | app/accessibility | `accessibility_audit`, `input_rebind_ui_create` | covered |  |
| StoreKit tab — trailer, GIFs, store images | app/storekit | — | n/a | marketing output for the user to post; agents capture with unity_screenshot |
| Balance tab — simulator + data tables | app/balance | `balance_simulate`, `data_table` | covered |  |
| Crashes tab — crash/log import, multiplayer launcher | app/crashes | `crash_list`, `backlog` | covered | importing files from the user's machine is human-only |
| Levels tab — level generator | app/levels | `level_generate`, `unity_level_build` | covered |  |
| Lighting tab — lighting moods/probes/bake | app/lighting | `lighting_presets`, `lighting_apply`, `lighting_probes`, `lighting_bake`, `lighting_snapshot` | covered |  |
| Project automation status | `project_auto_active`, `project_auto_enabled` | — | n/a | The scheduler checks both project policy and the current session before starting work. |
| Bind one-use task start authorization | `requires_dispatch_authorizer`, `enroll_dispatch_authorizer`, `set_dispatch_authorizer`, `unlink_dispatch_authorizer` (cloud_dispatch.rs) | — | n/a | The desktop host enforces the verified project binding and service decision. Agents cannot enroll, unbind or issue a grant. |
| Bind durable task admission | `requires_durable_dispatch_authorizer`, `enroll_durable_dispatch_authorizer` (durable_dispatch.rs) | — | n/a | The desktop host checks the verified project and account. Only an authorized handoff can enable this policy. |
| Confirm saved task results | `set_settlement_authorizer` (cloud_dispatch.rs), `flush_dispatch_settlements` (durable_dispatch.rs) | — | n/a | The verified incumbent can send saved receipts during a hold. Agents cannot request a grant or change the recorded outcome. |
| Desktop session state | `session_ready`, `set_session_ready`, `use_local_session` | — | n/a | The host controls the signed-in session and local operation. |
| Project storage status | `storage_notice` (slots.rs) | — | n/a | The desktop displays why new tasks are waiting for disk space or a fresh reading. The host rechecks automatically. |
| Integration recovery status | `rechecking_integration` | — | n/a | The desktop shows when it is rechecking a completed candidate. |
| Workflow dependency inspector | `simulate_workflow` (engine/dispatch.rs) | — | n/a | Read-only schedule estimate based on the current graph and measured history |
| Terrain tab — terrain builder | app/terrain | `terrain_generate`, `terrain_build`, `prop_scatter` | covered |  |
| EnemyAi tab — behaviour trees + debugger | app/enemyai | `ai_tree_check`, `ai_tree_build`, `ai_debug` | covered |  |
| FeelTuner tab — controller feel | app/feeltuner | `feel_profile` | covered |  |
| Materials tab — PBR materials + library | app/materials | `material_generate`, `material_from_textures`, `material_library` | covered |  |
| SketchLevel tab — sketch-to-level | app/sketchlevel | `level_sketch`, `unity_level_build` | covered |  |
| UiFlow tab — UI flow designer | app/uiflow | `ui_flow`, `ui_screen_generate` | covered |  |
| DesignDoc tab — living GDD | app/designdoc | `gdd_sections`, `studio_job` | added | finding decisions human-only |
| Knowledge tab — decisions, conventions, search/ask | app/knowledge | `knowledge_search`, `knowledge_remember`, `studio_job` | added | accepting conventions human-only |
| Chat tab — studio/Unity chat | app/chat | — | n/a | a human conversation surface |
| Jam tab — game jam mode | app/jam | `jam_status` | added | start/end/cuts human-only |
| Upgrades tab — Unity upgrade + dependency bot | app/upgrades | — | human-only | changes the Editor/package set |
| Tweak tab — live tweak panel + feel | app/tweak | `tweak_list`, `tweak_set`, `feel_apply` | covered | keeping play-mode changes human-only |
| Music tab — adaptive music | app/music | `music_project`, `music_analyze`, `music_fix`, `music_build`, `music_hooks` | covered |  |
| Narrative tab — ink dialogue + lip-sync | app/narrative | `dialogue_check`, `dialogue_lines`, `voice_lines_generate`, `lipsync_generate`, `lipsync_map`, `lipsync_bake` | covered |  |
| Items tab — items/crafting/loot | app/items | `items_design`, `loot_simulate`, `items_build`, `items_icons` | covered |  |
| Progression tab — quest graph | app/progression | `progression_check` | covered |  |
| Tutorial tab — tutorial generator | app/tutorial | `tutorial_mechanics`, `studio_job` | added |  |
| Cameras tab — camera rigs | app/cameras | `camera_rig`, `camera_rig_build`, `camera_rig_live`, `camera_rig_preview` | covered |  |
| Abilities tab — abilities/weapons | app/abilities | `ability_design`, `ability_balance`, `ability_build` | covered |  |
| Devices tab — Android/iOS device testing | app/devices | — | human-only | installs on the user's phone |
| CodeHealth tab — lints, unused assets | app/codehealth | `code_health` | covered | moving files to _Unused human-only |
| Devlog tab — devlog drafts | app/devlog | `studio_job` | added | export/posting human-only |
| GameCi tab — GameCI workflows | app/gameci | `game_ci_preview` | added | writing/secrets human-only |
| Licenses tab — licence audit + credits | app/licenses | `license_audit` | covered | writing credits human-only |
| Architecture tab — guardrails | app/architecture | `architecture_check`, `architecture_rules` | covered | rule changes human-only |
| Coverage tab — coverage map | app/coverage | `coverage_map`, `coverage_gaps`, `tests_generate` | covered |  |
| Difficulty tab — dynamic difficulty | app/difficulty | `difficulty_profile`, `difficulty_simulate`, `difficulty_fit` | covered |  |
| Lane(role) tab — agent lane / steer | app/lane(role) | `report_progress` | n/a | steering is the user's |
| Palette tab — command palette | app/palette | — | n/a | shortcuts to the tab actions above |
| Unity Agent Studio window tab — prompts, quick edits, fix-console, bug reports, chat, record playtest | app/unity agent studio window | `backlog`, `unity_input_record` | covered | it is a human UI inside Unity |
| Build a reviewed ability revision | `ability_build_reviewed` (abilities.rs) | `ability_build` | covered | The desktop checks the displayed revision before building. |
| Build the selected behavior tree | `ai_tree_build_selected` (ai_tree/bridge.rs) | `ai_tree_build` | covered | The desktop checks the selected source. |
| Build a camera set | `build_camera_set` (camera_rig.rs) | `camera_rig_build` | covered | Supports assigning a set to a scene. |
| Delete a reviewed devlog draft | `devlog_delete_review` (engine/devlog.rs) | — | human-only | Requires the reviewed draft revision. |
| Prepare devlog media and draft | `devlog_prepare` (engine/devlog.rs) | `studio_job` | covered | Use the devlog-draft job. Posting is manual. |
| Save a reviewed devlog draft | `devlog_save_review` (engine/devlog.rs) | — | human-only | Checks the prior revision when overwriting. |
| Repeat integration checks from Review | `check_finished_merge_from_review` (engine.rs) | — | human-only | Keeps completed task attempts and checks the integration candidate. |
| Enqueue a crash fix | `enqueue_crash_bug` (engine.rs) | `crash_list`, `backlog` | covered | Agents inspect the signature and use the backlog, subject to approval. |
| Revert a main merge | `main_merge_revert` (engine.rs) | — | human-only | Reverts a recorded integration on the project branch. |
| Preview reviewed translations | `l10n_review` (l10n.rs) | — | n/a | Shows the proposed changes ahead of acceptance. |
| Review license output | `license_review` (engine/licenses.rs) | `license_audit` | covered | The desktop additionally previews the credits output. |
| Apply reviewed credits | `license_apply_review` (engine/licenses.rs) | — | human-only | Writes the reviewed outputs after checking the revision. |
| Generate a tutorial draft | `tutorial_generate_draft` (tutorial/mod.rs) | `tutorial_mechanics` | covered | Agents use the project mechanics as input to drafting. |
| Preview narrative playback | `narrative_playback` (narrative/playback.rs) | — | n/a | The editor presents the playable dialogue preview and uses prepared audio. |
| Apply a checked tweak preset | `tweak_apply_preset_checked` (tweak.rs) | `tweak_set` | covered | The editor verifies the reviewed preset before applying. |

## Engine actions (`impl Studio`)

| Action | Backing function | Agent tool(s) | Status | Notes |
|---|---|---|---|---|
| Inspect synced project reports | `companion_reports` (companion_reports.rs) | `usage_report`, `perf_history`, `crash_list`, `release_status`, `jam_status`, `scene_merge_status` | covered | Reports describe the last sync from the paired desktop. |
| Start or approve a desktop workflow from Companion | `companion_request` (engine.rs) | — | human-only | A signed-in owner requests an action on a specific paired desktop. |
| Open a project for review | `open_for_review` (engine.rs) | — | n/a | Loads project state for a review without taking scheduler ownership. |
| Reconcile phone workflow intake | `pending_phone_launches`, `reserve_fenced_phone_workflow`, `reserve_phone_workflow` (cloud_dispatch.rs) | — | n/a | The paired host reads pending commands and reserves their identities to make retries safe. |
| Start an authorized phone workflow plan | `plan_confirmed_phone_workflow`, `plan_fenced_phone_workflow` (engine.rs) | — | n/a | The paired host consumes a validated intake decision and keeps the Companion request tied to its reservation. |
| Register linked repair adoption | `set_review_repair_adopter` (cloud_dispatch.rs) | — | n/a | The desktop binds its repair adoption callback. |
| Retry a failed task branch | `retry_branch` (engine.rs) | — | human-only | The desktop passes the selected task and exact reviewed revision. |
| Stage a verified QA follow-up | `stage_qa_followup` (followup.rs) | — | n/a | The integration helper validates the eligible merge hold and required QA bindings. |
| Exchange hosted verification evidence | `hosted_verification_requests`, `record_hosted_verification`, `record_hosted_verification_if` (receipt.rs) | — | n/a | The host exchanges scoped receipts with the verification service and checks current ownership before applying results. |
| Prepare a scheduler handoff | `checkpoint_ready`, `try_start_checkpoint_drain` (reliability.rs) | — | n/a | The current host can drain at an idle checkpoint. |
| Show a linked repair task summary | `adopted_task_summary` (repair_draft.rs) | — | n/a | The desktop displays the summary associated with the adopted output. |
| Open a project after acquiring the scheduler lock | `open_owned` (engine.rs) | — | n/a | Internal startup and recovery share the same project lock. |
| Check integration again for a completed workflow | `check_finished_merge` (engine.rs) | — | human-only | The owner can repeat merge checks without repeating tasks. |
| Pause or resume a workflow or task | `set_paused` (pause.rs) | — | human-only | The owner controls which tasks may run on the paired desktop. |
| Cancel a workflow or remove it from the list | `end_workflow` (pause.rs) | — | human-only | The owner controls cancellation and removal of workflow history. |
| Retry failed work from Companion | `retry_failed_request` (engine.rs) | — | human-only | A retry resumes a reviewed workflow on the paired desktop. |
| Review a desktop merge from Companion | `phone_merges` (phone_merge.rs) | — | human-only | Bind the decision to the reviewed diff and both revisions. |
| Abilities: build | `ability_build` (abilities.rs) | `ability_build` | covered |  |
| Abilities tab | `ability_sets` (abilities.rs) | `ability_design`, `ability_balance` | covered |  |
| Playtest with AI | `ai_playtest` (ai_playtest.rs) | `studio_job`, `unity_play_session`, `unity_play_step` | added | job ai-playtest |
| Playtest with AI | `ai_playtest_opts` (ai_playtest.rs) | `studio_job`, `unity_play_session`, `unity_play_step` | added | job ai-playtest |
| Enemy AI: debugger | `ai_debug_list` (ai_tree/bridge.rs) | `ai_debug` | covered |  |
| Enemy AI: debugger | `ai_debug_stop` (ai_tree/bridge.rs) | `ai_debug` | covered |  |
| Enemy AI: debugger | `ai_debug_watch` (ai_tree/bridge.rs) | `ai_debug` | covered |  |
| Enemy AI: build | `ai_tree_build` (ai_tree/bridge.rs) | `ai_tree_build` | covered |  |
| Animator: build | `animator_build` (animator.rs) | `animator_build` | covered |  |
| Animator: import | `animator_inspect` (animator.rs) | `animator_inspect` | covered |  |
| Set up rig | `animator_rig` (animator.rs) | `rig_setup` | covered |  |
| Animator tab | `animator_specs` (animator.rs) | `animator_spec` | covered |  |
| Cameras: build | `camera_rig_build` (camera_rig.rs) | `camera_rig_build` | covered |  |
| Cameras: live | `camera_rig_live` (camera_rig.rs) | `camera_rig_live` | covered |  |
| Cameras: preview | `camera_rig_preview` (camera_rig.rs) | `camera_rig_preview` | covered |  |
| Cameras tab | `camera_sets` (camera_rig.rs) | `camera_rig` | covered |  |
| Cutscenes: Animator picker | `cutscene_animator` (inspection.rs) | — | n/a | Read-only parameter and transition suggestions for the desktop picker. No dedicated MCP lookup. |
| Cutscenes: build | `cutscene_build`, `cutscene_build_reviewed` (cutscene.rs) | `cutscene_build` | covered | Both recheck the current script and worktree before publishing to the attached Editor. |
| Cutscenes: contact sheet | `cutscene_preview`, `cutscene_preview_reviewed` (cutscene.rs) | `cutscene_preview` | covered | The camera frames must match the saved Timeline, script and requested samples. |
| Cutscenes tab | `cutscenes` (cutscene.rs) | `cutscene_script` | covered |  |
| Difficulty: apply | `difficulty_apply` (difficulty.rs) | `difficulty_profile` | covered |  |
| Dubbing | `dub_translations` (dubbing.rs) | `voice_dub` | covered |  |
| Dubbing: attached Dialogue preview | `dub_translations_attached` (dubbing.rs) | — | n/a | Desktop preview reads the exact attached Editor. Voice tools resolve their translation source through their own plan. |
| Lip-sync: bake | `lipsync_bake` (dubbing.rs) | `lipsync_bake` | covered |  |
| Lip-sync: mapping | `lipsync_blendshapes` (dubbing.rs) | `lipsync_map` | covered |  |
| voice library | `voice_library_build` (dubbing.rs) | `voice_dub` | covered |  |
| reorder/remove/retry backlog, autopilot stop, pause/resume all | `autopilot_clear_stop` (engine.rs) | — | human-only | the queue and the agents are the user's to steer |
| autopilot state | `autopilot_state` (engine.rs) | `studio_status` | covered | queue counts |
| Accept a set of proposed backlog items with dependencies | `enqueue_proposals` (engine/planning.rs) | — | human-only | A person selects proposals and their required dependencies before they enter the queue. |
| Backlog tab list | `backlog` (engine.rs) | `backlog` | added | action list |
| reorder/remove/retry backlog, autopilot stop, pause/resume all | `backlog_move` (engine.rs) | — | human-only | the queue and the agents are the user's to steer |
| reorder/remove/retry backlog, autopilot stop, pause/resume all | `backlog_remove` (engine.rs) | — | human-only | the queue and the agents are the user's to steer |
| reorder/remove/retry backlog, autopilot stop, pause/resume all | `backlog_retry` (engine.rs) | — | human-only | the queue and the agents are the user's to steer |
| Build (desktop) | `build_player` (engine.rs) | `studio_job` | added | job build |
| commit studio bundle / update bridge | `commit_bundle` (engine.rs) | — | human-only | setup commits |
| Paired project reports | `companion_reports` (companion_reports.rs) | `usage_report`, `perf_history`, `crash_list`, `release_status`, `jam_status`, `scene_merge_status` | covered | Individual reports follow role grants. The paired desktop report reflects the last sync. |
| Paired requests and decisions | `companion_request` (engine.rs) | — | human-only | A signed-in owner targets a paired desktop. Each request uses a durable ticket and decisions require the reviewed revision. |
| Check availability of merge verification | `can_recheck_finished_merge` (engine.rs) | — | n/a | Read-only UI check for completed, approved, unmerged workflows without unresolved reviews or holds. |
| Revert the displayed file | `review_revert_checked_file` (review_diff.rs) | — | human-only | Revalidate the displayed receipt, project, integration and file before committing on the integration branch. |
| Recheck finished merge | `check_finished_merge` (engine.rs), `rerun_merge_queue` (plugins.rs) | — | human-only | Rerun integration checks on an approved, completed, unmerged workflow. Preserve task attempts, skip automations and pin both revisions before reporting success. |
| Paired merge preview | `phone_merges` (phone_merge.rs) | — | human-only | Check the target, reviewed commit and current gate before offering a local merge. |
| Companion recovery offers | `phone_repairs` (merge_repair.rs) | — | human-only | Send bounded recovery summaries to the paired client. An offer cannot approve a change. |
| Inspect a recovery plan | `repair_view` (merge_repair.rs) | — | human-only | Show the current workflow revision, comparison and backup status in the review UI. |
| Request or apply a reviewed repair | `repair_command` (merge_repair.rs) | — | human-only | Validate the revision and active request. Agents may advise. Applying a plan needs an explicit user decision and keeps final merge approval separate. |
| engine plumbing (startup, config, sessions, reports) | `config` (engine.rs) | — | n/a | not a user action |
| Tier-1 approve/edit/reject · Tier-2 accept/reject | `decide_gate` (engine.rs) | — | human-only | human gates |
| Discard a reviewed Quick Edit | `discard_reviewed_quick` (checked_discard.rs) | — | human-only | Confirm the visible revision and protect modified or unrelated worktrees. |
| discard / undo merge / merge into project / rewind / save point | `discard` (engine.rs) | — | human-only | destructive or commits on the user's branch |
| prompt box / add to backlog | `enqueue` (engine.rs) | `backlog` | added | kind feature/quick/bug; runs through the normal gates |
| New request from desktop | `enqueue_manual` (engine.rs) | — | human-only | Records the origin of a request entered in the desktop UI. The backlog tool cannot claim this origin. |
| Connect the workflow registration service | `set_workflow_registrar` (workflow_registration.rs) | — | n/a | The desktop host installs the registrar after checking the account and project policy. |
| Retry failed tasks | `retry_failed` (engine.rs) | — | human-only | Resume failed tasks and blocked descendants after repairs |
| Retry reviewed local tasks | `retry_reviewed` (engine.rs) | — | human-only | Check the local SQLite session, failed and cancelled dependents, provider receipts, holds and exact task revision before retrying once |
| Retry from paired Companion | `retry_failed_request` (engine.rs) | — | human-only | Check the paired project, request ID and expected revision before resuming failed tasks |
| Review tool calls | `pending_tool` (engine.rs) | — | human-only | Authorize one invocation or decline it |
| Project tool confirmation preferences | `auto_accept_tools`, `set_auto_accept_tools` (engine.rs) | — | human-only | Only the user can enable or revoke automatic MCP confirmations for this project |
| engine plumbing (startup, config, sessions, reports) | `execute` (engine.rs) | — | n/a | not a user action |
| Review changes (visual diff) | `feature_diff` (engine.rs) | — | n/a | agents read diffs in their own worktree |
| engine plumbing (startup, config, sessions, reports) | `interrupt_all` (engine.rs) | — | n/a | not a user action |
| engine plumbing (startup, config, sessions, reports) | `is_quick_edit` (engine.rs) | — | n/a | not a user action |
| open PR / GitHub issues | `list_issues` (engine.rs) | — | human-only | GitHub writes with the user's auth |
| engine plumbing (startup, config, sessions, reports) | `main_merge_commit` (engine.rs) | — | n/a | not a user action |
| Inspect checked target and integration commits | `checked_merge_target` (checked_merge.rs) | — | human-only | Bind the displayed diff to an active workflow and a queue result. |
| Inspect Quick Edit compile history | `checked_merge_review` (verification.rs) | — | human-only | Read the checked target and any matching failed compile receipt. Prior failures cannot authorize a merge or replace the current check. |
| Apply the reviewed candidate | `merge_reviewed_target` (engine.rs) | — | human-only | Revalidate approval and both revisions before calling local Git. |
| discard / undo merge / merge into project / rewind / save point | `merge_to_main` (engine.rs) | — | human-only | destructive or commits on the user's branch |
| Approve the displayed desktop merge | `merge_reviewed_to_main` (engine.rs) | — | human-only | Requires the base and head from the displayed diff and current merge evidence. |
| engine plumbing (startup, config, sessions, reports) | `open` (engine.rs) | — | n/a | not a user action |
| Open in Unity | `open_in_unity` (engine.rs) | — | n/a | opens the Editor GUI |
| open PR / GitHub issues | `open_pr` (engine.rs) | — | human-only | GitHub writes with the user's auth |
| reorder/remove/retry backlog, autopilot stop, pause/resume all | `pause_all` (engine.rs) | — | human-only | the queue and the agents are the user's to steer |
| Plan backlog from GDD | `plan_backlog_from_gdd` (engine.rs) | `gdd_sections`, `backlog` | covered | ideation reads the GDD and queues items |
| Pitches: promote / reject | `promote_pitch` (engine.rs) | — | human-only | Tier-1 decision |
| Quick Edit | `quick_edit` (engine.rs) | `backlog` | added | kind quick |
| engine plumbing (startup, config, sessions, reports) | `recycle_server_if_idle` (engine.rs) | — | n/a | not a user action |
| Pitches: promote / reject | `reject_pitch` (engine.rs) | — | human-only | Tier-1 decision |
| reorder/remove/retry backlog, autopilot stop, pause/resume all | `resume_all` (engine.rs) | — | human-only | the queue and the agents are the user's to steer |
| engine plumbing (startup, config, sessions, reports) | `resume_incomplete` (engine.rs) | — | n/a | not a user action |
| Tier-1 approve/edit/reject · Tier-2 accept/reject | `review_decision` (engine.rs) | — | human-only | human gates |
| Review · Confirm compared import | `accept_reviewed_output` (engine.rs) | — | human-only | Rechecks the staged set and the displayed role-worktree destinations before moving files. |
| Review · Restore receipt | `restore_import_receipt` (engine.rs) | — | human-only | Verify the exact local Git commit and files again before restoring a lost desktop decision. |
| Open a project after acquiring the scheduler lock | `open_owned` (engine.rs) | — | n/a | Internal startup and recovery share the same project lock. |
| Workflow and task holds | `set_paused` (engine/pause.rs) | — | human-only | Persist or release a manual hold for the selected scope. |
| Cancel or remove workflow | `end_workflow` (engine/pause.rs) | — | human-only | Stop a workflow and fence subsequent task starts. |
| Review local checkpoint | `review_rewind` (rewind_review.rs) | — | human-only | Inspect the exact registered task checkout, affected files, parent, saved tree and dependent tasks without running an agent. |
| Restore reviewed checkpoint | `rewind_reviewed` (rewind_review.rs) | — | human-only | Revalidate the review, retain the prior task commit and protect untracked and ignored work. An unconfirmed restore blocks replay. |
| Restore from the active desktop | `rewind_reviewed_if` (rewind_review.rs) | — | human-only | Recheck the confirming Studio and visit after final Git preparation. An expired review cannot publish or start a task. |
| Restore local checkpoint | `rewind` (rewind_review.rs) | — | human-only | Compatibility entry point with the same worktree, task and pending-operation checks. |
| engine plumbing (startup, config, sessions, reports) | `running_count` (engine.rs) | — | n/a | not a user action |
| discard / undo merge / merge into project / rewind / save point | `save_point` (engine.rs) | — | human-only | destructive or commits on the user's branch |
| discard / undo merge / merge into project / rewind / save point | `save_point_and_approve` (engine.rs) | — | human-only | destructive or commits on the user's branch |
| Save point and approve reviewed Blueprint | `save_reviewed_and_approve` (engine.rs) | — | human-only | commits the reviewed tree, then checks the new HEAD and exact Blueprint before Tier 1 approval |
| engine plumbing (startup, config, sessions, reports) | `server` (engine.rs) | — | n/a | not a user action |
| engine plumbing (startup, config, sessions, reports) | `set_config` (engine.rs) | — | n/a | not a user action |
| engine plumbing (startup, config, sessions, reports) | `set_secret_env` (engine.rs) | — | n/a | not a user action |
| engine plumbing (startup, config, sessions, reports) | `set_skill_store` (engine.rs) | — | n/a | not a user action |
| engine plumbing (startup, config, sessions, reports) | `set_tool_env` (engine.rs) | — | n/a | not a user action |
| Background execution and safe update | `start_drain` (reliability.rs) | — | n/a | Local owner transfer only |
| Background execution and safe update | `draining` (reliability.rs) | — | n/a | Internal scheduling barrier |
| Background execution and safe update | `drained` (reliability.rs) | — | n/a | Internal checkpoint confirmation |
| Background execution and safe update | `abort_drain` (reliability.rs) | — | n/a | Restore the original scheduler after an abandoned transfer |
| engine plumbing (startup, config, sessions, reports) | `shutdown` (engine.rs) | — | n/a | not a user action |
| engine plumbing (startup, config, sessions, reports) | `skill_store` (engine.rs) | — | n/a | not a user action |
| open PR / GitHub issues | `start_issue` (engine.rs) | — | human-only | GitHub writes with the user's auth |
| Quick Edit | `start_quick_task` (engine.rs) | `backlog` | added | kind quick |
| engine plumbing (startup, config, sessions, reports) | `structured_turns` (engine.rs) | — | n/a | not a user action |
| prompt box / add to backlog | `submit` (engine.rs) | `backlog` | added | kind feature/quick/bug; runs through the normal gates |
| prompt with reference images | `submit_with_refs` (engine.rs) | `backlog` | covered | reference images stay a human input |
| discard / undo merge / merge into project / rewind / save point | `undo_merge` (engine.rs) | — | human-only | destructive or commits on the user's branch |
| engine plumbing (startup, config, sessions, reports) | `unity_project_for` (engine.rs) | — | n/a | not a user action |
| commit studio bundle / update bridge | `update_bridge` (engine.rs) | — | human-only | setup commits |
| engine plumbing (startup, config, sessions, reports) | `write_report` (engine.rs) | — | n/a | not a user action |
| budget banner / estimates | `budget_autopilot_estimate` (engine/budget_enforce.rs) | `studio_status`, `usage_report` | covered |  |
| budget banner / estimates | `budget_feature_estimate` (engine/budget_enforce.rs) | `studio_status`, `usage_report` | covered |  |
| raise cap / resume / refresh | `budget_refresh` (engine/budget_enforce.rs) | — | human-only | budget is the user's |
| raise cap / resume / refresh | `budget_resume` (engine/budget_enforce.rs) | — | human-only | budget is the user's |
| budget banner / estimates | `budget_view` (engine/budget_enforce.rs) | `studio_status`, `usage_report` | covered |  |
| Devlog: generate draft | `devlog_activity` (engine/devlog.rs) | `studio_job` | added | job devlog-draft (never posted) |
| Devlog: edit / delete / export for posting | `devlog_delete` (engine/devlog.rs) | — | human-only | posting is manual |
| Devlog: list/read drafts | `devlog_drafts` (engine/devlog.rs) | — | n/a | drafts are files in Docs/Devlog |
| Devlog: edit / delete / export for posting | `devlog_export` (engine/devlog.rs) | — | human-only | posting is manual |
| Devlog: generate draft | `devlog_generate` (engine/devlog.rs) | `studio_job` | added | job devlog-draft (never posted) |
| Devlog: list/read drafts | `devlog_media_path` (engine/devlog.rs) | — | n/a | drafts are files in Docs/Devlog |
| Devlog: list/read drafts | `devlog_read` (engine/devlog.rs) | — | n/a | drafts are files in Docs/Devlog |
| Devlog: edit / delete / export for posting | `devlog_save` (engine/devlog.rs) | — | human-only | posting is manual |
| pin ids / clear stale / finding decisions | `gdd_apply_finding` (engine/docs.rs) | — | human-only | the user decides findings |
| Check consistency | `gdd_check_consistency` (engine/docs.rs) | `studio_job` | added | job gdd-check |
| pin ids / clear stale / finding decisions | `gdd_clear_stale` (engine/docs.rs) | — | human-only | the user decides findings |
| pin ids / clear stale / finding decisions | `gdd_dismiss_finding` (engine/docs.rs) | — | human-only | the user decides findings |
| Design doc tab view | `gdd_doc` (engine/docs.rs) | `gdd_sections` | added |  |
| seed GDD | `gdd_ensure` (engine/docs.rs) | — | n/a | automatic |
| pin ids / clear stale / finding decisions | `gdd_finding_to_task` (engine/docs.rs) | — | human-only | the user decides findings |
| link sections ↔ features | `gdd_link` (engine/docs.rs) | `gdd_sections` | covered | blueprints link via gddSections |
| pin ids / clear stale / finding decisions | `gdd_pin_ids` (engine/docs.rs) | — | human-only | the user decides findings |
| edit a GDD section | `gdd_save_section` (engine/docs.rs) | `gdd_sections` | covered | ideation writes Docs/GDD.md directly |
| link sections ↔ features | `gdd_unlink` (engine/docs.rs) | `gdd_sections` | covered | blueprints link via gddSections |
| Design doc tab view | `gdd_view` (engine/docs.rs) | `gdd_sections` | added |  |
| Knowledge search / ask | `kb_ask` (engine/docs.rs) | `knowledge_search` | covered |  |
| accept/reject conventions | `kb_decide_proposal` (engine/docs.rs) | — | human-only |  |
| Distill conventions | `kb_distill_conventions` (engine/docs.rs) | `studio_job` | added | job conventions-distill |
| Knowledge search / ask | `kb_get` (engine/docs.rs) | `knowledge_search` | covered |  |
| refresh index / proposals list | `kb_proposals` (engine/docs.rs) | — | n/a | automatic |
| Knowledge search / ask | `kb_recent_decisions` (engine/docs.rs) | `knowledge_search` | covered |  |
| refresh index / proposals list | `kb_refresh` (engine/docs.rs) | — | n/a | automatic |
| Remember this | `kb_remember` (engine/docs.rs) | `knowledge_remember` | added |  |
| Knowledge search / ask | `kb_search` (engine/docs.rs) | `knowledge_search` | covered |  |
| Knowledge settings | `knowledge_settings` (engine/docs.rs) | — | human-only | settings |
| Knowledge settings | `save_knowledge_settings` (engine/docs.rs) | — | human-only | settings |
| Game CI preview | `game_ci_facts` (engine/game_ci.rs) | `game_ci_preview` | added |  |
| Game CI preview | `game_ci_generate` (engine/game_ci.rs) | `game_ci_preview` | added |  |
| write+commit workflows / secrets / run list | `game_ci_repo` (engine/game_ci.rs) | — | human-only | commits and GitHub with the user's auth |
| write+commit workflows / secrets / run list | `game_ci_runs` (engine/game_ci.rs) | — | human-only | commits and GitHub with the user's auth |
| Game CI settings | `game_ci_save` (engine/game_ci.rs) | — | human-only | settings |
| write+commit workflows / secrets / run list | `game_ci_secrets` (engine/game_ci.rs) | — | human-only | commits and GitHub with the user's auth |
| Game CI settings | `game_ci_settings` (engine/game_ci.rs) | — | human-only | settings |
| write+commit workflows / secrets / run list | `game_ci_write` (engine/game_ci.rs) | — | human-only | commits and GitHub with the user's auth |
| Measure line coverage | `measure_coverage` (engine/guardrail_gates.rs) | — | human-only | needs the Editor closed |
| Generate tests | `start_tests_task` (engine/guardrail_gates.rs) | `tests_generate` | covered |  |
| start/end jam, cut/keep scope | `end_jam` (engine/jam.rs) | — | human-only |  |
| Jam banner / tab | `jam` (engine/jam.rs) | `jam_status` | added |  |
| start/end jam, cut/keep scope | `jam_cut` (engine/jam.rs) | — | human-only |  |
| jam folder | `jam_dir` (engine/jam.rs) | — | n/a |  |
| start/end jam, cut/keep scope | `jam_dismiss` (engine/jam.rs) | — | human-only |  |
| start/end jam, cut/keep scope | `jam_set_saved` (engine/jam.rs) | — | human-only |  |
| Jam banner / tab | `jam_view` (engine/jam.rs) | `jam_status` | added |  |
| start/end jam, cut/keep scope | `start_jam` (engine/jam.rs) | — | human-only |  |
| Licenses: audit | `license_audit` (engine/licenses.rs) | `license_audit` | covered |  |
| licence merge check | `license_gate_result` (engine/licenses.rs) | — | n/a | automatic gate |
| Licenses settings / write credits | `license_save` (engine/licenses.rs) | — | human-only | commits generated files |
| Licenses settings / write credits | `license_settings` (engine/licenses.rs) | — | human-only | commits generated files |
| Licenses settings / write credits | `license_write_outputs` (engine/licenses.rs) | — | human-only | commits generated files |
| remote runners | `build_runner` (engine/runners.rs) | — | human-only | remote machines need the user's trust |
| remote runners | `cancel_runner_op` (engine/runners.rs) | — | human-only | remote machines need the user's trust |
| remote runners | `remote_build` (engine/runners.rs) | — | human-only | remote machines need the user's trust |
| remote runners | `remote_tests` (engine/runners.rs) | — | human-only | remote machines need the user's trust |
| remote runners | `runner_ops` (engine/runners.rs) | — | human-only | remote machines need the user's trust |
| task detail | `task_evidence` (engine/manifest.rs) | — | human-only | Read-only display of saved input and output receipts. Workers receive a scoped dependency handoff. |
| task detail: approved outputs | `declared_task_outputs` (engine/manifest.rs) | — | human-only | Resolves the outputs declared by the task in the approved Blueprint. |
| Workflow: inspect a recorded sprite or sheet | `recorded_sprite_task` (engine/recorded_sprite.rs) | — | human-only | Resolves the originating event, role, verified previews and declared staging targets. |
| Workflow: stage a recorded sprite or sheet | `submit_recorded_sprite` (engine/recorded_sprite.rs) | — | human-only | A desktop selection stages verified bytes for Tier 2 review. |
| Check Git inputs for a selected task | `inspect_task_inputs` (engine/manifest/inspect.rs) | — | human-only | Read-only inspection of the approved plan, recorded input commits, ancestry and upstream deliveries. It neither dispatches work nor grants merge approval. |
| remote runners | `set_task_run_on` (engine/runners.rs) | — | human-only | remote machines need the user's trust |
| remote runners | `task_run_on` (engine/runners.rs) | — | human-only | remote machines need the user's trust |
| remote runners | `tests_runner` (engine/runners.rs) | — | human-only | remote machines need the user's trust |
| resolve / discard scene conflicts | `scene_merge_apply` (engine/scene_merge.rs) | — | human-only |  |
| resolve / discard scene conflicts | `scene_merge_discard` (engine/scene_merge.rs) | — | human-only |  |
| scene-merge banner | `scene_merge_preview` (engine/scene_merge.rs) | `scene_merge_status` | added |  |
| scene-merge banner | `scene_merge_session` (engine/scene_merge.rs) | `scene_merge_status` | added |  |
| scene-merge banner | `scene_merge_sessions` (engine/scene_merge.rs) | `scene_merge_status` | added |  |
| Build for target | `build_for_target` (engine/ship.rs) | `studio_job` | added | job build |
| ship helpers | `build_root` (engine/ship.rs) | — | n/a |  |
| publish dry run + release notes | `default_publish_version` (engine/ship.rs) | `publish_plan` | added |  |
| publish dry run + release notes | `draft_release_notes` (engine/ship.rs) | `publish_plan` | added |  |
| GitHub issues sync | `github_create_issue` (engine/ship.rs) | — | human-only |  |
| GitHub issues sync | `github_import_issues` (engine/ship.rs) | — | human-only |  |
| GitHub issues sync | `github_issue_for_backlog` (engine/ship.rs) | — | human-only |  |
| ship helpers | `github_issue_for_idea` (engine/ship.rs) | — | n/a |  |
| ship helpers | `last_build_target` (engine/ship.rs) | — | n/a |  |
| publish dry run + release notes | `last_publish` (engine/ship.rs) | `publish_plan` | added |  |
| publish dry run + release notes | `last_publish_label` (engine/ship.rs) | `publish_plan` | added |  |
| publish dry run + release notes | `merged_since_last_publish` (engine/ship.rs) | `publish_plan` | added |  |
| Publish to itch.io / Steam | `publish` (engine/ship.rs) | `publish_plan` | human-only | agents get the dry run only |
| publish dry run + release notes | `publish_plan` (engine/ship.rs) | `publish_plan` | added |  |
| Ship settings / target picker | `save_ship_settings` (engine/ship.rs) | — | human-only | settings |
| Ship settings / target picker | `set_last_build_target` (engine/ship.rs) | — | human-only | settings |
| Ship settings / target picker | `ship_settings` (engine/ship.rs) | — | human-only | settings |
| Run last build | `checked_run_output` (engine/ship/run.rs) | — | human-only | Validate the recorded destination and checkout before the desktop starts a local player or preview server. |
| ship helpers | `webgl_build_dir` (engine/ship.rs) | — | n/a |  |
| team review settings / override | `save_team_settings` (engine/team.rs) | — | human-only |  |
| team review state | `team_assets` (engine/team.rs) | — | n/a | UI state |
| team review state | `team_blueprint` (engine/team.rs) | — | n/a | UI state |
| team review state | `team_error` (engine/team.rs) | — | n/a | UI state |
| team review state | `team_feature_pr` (engine/team.rs) | — | n/a | UI state |
| team review settings / override | `team_override_merge` (engine/team.rs) | — | human-only |  |
| team review settings / override | `team_refresh` (engine/team.rs) | — | human-only |  |
| team review settings / override | `team_settings` (engine/team.rs) | — | human-only |  |
| sketch: agent clean-up | `sketch_cleanup` (engine/ui_flow.rs) | `level_sketch` | covered |  |
| sketch: decorate | `sketch_decorate` (engine/ui_flow.rs) | `backlog` | covered | kind quick |
| wireframe from image | `ui_wireframe_from_image` (engine/ui_flow.rs) | `ui_screen_generate` | covered | 2D/UI agents look at images themselves |
| upgrade/update status | `dependency_runs` (engine/upgrade.rs) | — | n/a |  |
| upgrade/update status | `last_deps_check` (engine/upgrade.rs) | — | n/a |  |
| Unity upgrade / dependency updates | `queue_dependency_updates` (engine/upgrade.rs) | — | human-only | changes the Editor/package set |
| upgrade/update status | `queued_update_ids` (engine/upgrade.rs) | — | n/a |  |
| upgrade/update status | `save_deps_check` (engine/upgrade.rs) | — | n/a |  |
| Unity upgrade / dependency updates | `start_dependency_update` (engine/upgrade.rs) | — | human-only | changes the Editor/package set |
| Unity upgrade / dependency updates | `start_unity_upgrade` (engine/upgrade.rs) | — | human-only | changes the Editor/package set |
| upgrade/update status | `upgrade_report_path` (engine/upgrade.rs) | — | n/a |  |
| upgrade/update status | `upgrade_reports` (engine/upgrade.rs) | — | n/a |  |
| upgrade/update status | `upgrade_running` (engine/upgrade.rs) | — | n/a |  |
| accept baseline | `golden_accept` (golden.rs) | `golden_accept` | covered | agents only propose |
| golden capture | `golden_capture_in` (golden.rs) | `golden_capture` | covered |  |
| Golden tests tab | `golden_config` (golden.rs) | `golden_compare` | covered |  |
| golden capture | `golden_gate_run` (golden.rs) | `golden_capture` | covered |  |
| golden.toml starter | `golden_init` (golden.rs) | — | human-only | config |
| reject baseline | `golden_reject` (golden.rs) | — | human-only |  |
| golden capture | `golden_run` (golden.rs) | `golden_capture` | covered |  |
| Run golden tests | `golden_run_project` (golden.rs) | `studio_job` | added | job golden-run |
| Golden tests tab | `golden_runs` (golden.rs) | `golden_compare` | covered |  |
| Heatmaps tab | `heat_sessions` (heatmap.rs) | `playtest_heatmap` | covered |  |
| Heatmaps tab | `heatmap_capture_map` (heatmap.rs) | `playtest_heatmap` | covered |  |
| accept/reject translations | `l10n_accept` (l10n.rs) | — | human-only |  |
| localization tables export/import | `l10n_export` (l10n.rs) | `unity_localization_tables` | covered |  |
| localization tables export/import | `l10n_export_csv` (l10n.rs) | `unity_localization_tables` | covered |  |
| localization tables export/import | `l10n_import_csv` (l10n.rs) | `unity_localization_tables` | covered |  |
| translation review list | `l10n_pending` (l10n.rs) | — | n/a |  |
| pseudo-locale | `l10n_pseudo` (l10n.rs) | `studio_job` | added | job l10n-pseudo |
| accept/reject translations | `l10n_reject` (l10n.rs) | — | human-only |  |
| Translate missing strings | `l10n_translate_missing` (l10n.rs) | `studio_job` | added | job l10n-translate |
| Music: Build into Unity | `music_build` (music/studio.rs) | `music_build` | covered |  |
| Music: live panel | `music_live` (music/studio.rs) | `unity_play_session` | covered | agents verify in Play Mode |
| sync subtitles | `narrative_sync_subtitles` (narrative/mod.rs) | `dialogue_lines` | covered |  |
| Write dialogue | `narrative_write` (narrative/mod.rs) | `backlog` | covered | 2D/UI narrative mode writes ink directly |
| Perf fixer: apply | `perf_apply` (perf_fix/mod.rs) | `perf_fix` | covered |  |
| Perf fixer: audit | `perf_audit` (perf_fix/mod.rs) | `perf_audit` | covered |  |
| Fix code with agent | `perf_code_fix` (perf_fix/mod.rs) | `backlog` | covered | kind quick |
| Undo last fixes | `perf_undo_last` (perf_fix/mod.rs) | — | human-only |  |
| Perf fixer: verify | `perf_verify` (perf_fix/mod.rs) | `perf_verify` | covered |  |
| Make regression test | `make_regression_test` (playtest.rs) | `studio_job` | added | job playtest-regression |
| Record playtest | `playtest_record` (playtest.rs) | `unity_input_record` | covered |  |
| Playtests list | `playtests` (playtest.rs) | `playtest_list` | added |  |
| Replay all playtests | `replay_playtests` (playtest.rs) | `studio_job` | added | job playtest-replay-all |
| File bug from finding | `soak_file_bug` (soak.rs) | `backlog` | covered | kind bug |
| Soak tab | `soak_run` (soak.rs) | `soak_report` | covered |  |
| Soak tab | `soak_runs` (soak.rs) | `soak_report` | covered |  |
| Soak tab | `soak_samples` (soak.rs) | `soak_report` | covered |  |
| Start soak | `soak_start` (soak.rs) | `studio_job` | added | job soak, ≤ 60 min for agents |
| Tutorial: plan / build / funnel | `tutorial_build` (tutorial/mod.rs) | — | n/a | the studio's own agent turn builds it; agents use tutorial_mechanics |
| Tutorial: plan / build / funnel | `tutorial_force_armed` (tutorial/mod.rs) | — | n/a | the studio's own agent turn builds it; agents use tutorial_mechanics |
| Tutorial: plan / build / funnel | `tutorial_force_start` (tutorial/mod.rs) | — | n/a | the studio's own agent turn builds it; agents use tutorial_mechanics |
| Tutorial: plan / build / funnel | `tutorial_funnels` (tutorial/mod.rs) | — | n/a | the studio's own agent turn builds it; agents use tutorial_mechanics |
| Tutorial: plan / build / funnel | `tutorial_generate` (tutorial/mod.rs) | — | n/a | the studio's own agent turn builds it; agents use tutorial_mechanics |
| Tutorial: mechanics scan | `tutorial_mechanics` (tutorial/mod.rs) | `tutorial_mechanics` | covered |  |
| Tutorial: plan / build / funnel | `tutorial_plan` (tutorial/mod.rs) | — | n/a | the studio's own agent turn builds it; agents use tutorial_mechanics |
| Tutorial: plan / build / funnel | `tutorial_save_plan` (tutorial/mod.rs) | — | n/a | the studio's own agent turn builds it; agents use tutorial_mechanics |
| Tutorial: test with AI | `tutorial_test_ai` (tutorial/mod.rs) | `studio_job` | added | job tutorial-test-ai |
| Polish pass | `polish_pass` (tweak.rs) | `feel_apply`, `backlog` | covered |  |
| apply tweak preset | `tweak_apply_preset` (tweak.rs) | `tweak_set` | covered |  |
| keep play-mode changes | `tweak_keep` (tweak.rs) | — | human-only |  |
| Apply reviewed play-mode changes | `tweak_apply_review` (tweak.rs) | — | human-only | The desktop confirms the selected changes against the exact Git revision before applying them through Unity Undo. |
| Tweak tab | `tweak_list` (tweak.rs) | `tweak_list` | covered |  |
| keep play-mode changes | `tweak_pending` (tweak.rs) | — | human-only |  |
| Tweak slider | `tweak_set` (tweak.rs) | `tweak_set` | covered |  |
| VFX: build | `vfx_build` (vfx.rs) | `vfx_build` | covered |  |
| VFX: preview | `vfx_preview` (vfx.rs) | `vfx_preview` | covered |  |
| VFX tab | `vfx_specs` (vfx.rs) | `vfx_presets` | covered |  |
| Agent review tab | `agent_review` (agent_review.rs) | `agent_stats` | covered |  |
| Agent review: routing advice | `agent_review_routes` (agent_review.rs) | `agent_stats` | covered | applying routes is human-only |
| Agent review: before/after metrics | `agent_review_after` (agent_review.rs) | `agent_stats` | covered |  |
| Agent review: pending proposals | `agent_review_pending` (agent_review.rs) | — | human-only | proposals are reviewed by the user |
| Agent review: generate proposals | `agent_review_generate` (agent_review.rs) | — | human-only | the user starts the proposal turn |
| Agent review: accept proposal | `agent_review_accept` (agent_review.rs) | — | human-only | edits AGENT.md / GLOBAL_RULES |
| Agent review: reject proposal | `agent_review_reject` (agent_review.rs) | — | human-only |  |
| Release: go/no-go checklist | `release_checklist` (release.rs) | `release_status` | covered |  |
| Release: Run now | `release_run_check` (release.rs) | — | human-only | agents read cached results via release_status |
| Release: plan | `release_plan` (release.rs) | `release_prepare` | covered | plan only |
| Release: notes draft | `release_draft_notes` (release.rs) | `release_prepare` | covered |  |
| Release: suggested version | `release_suggested_version` (release.rs) | `release_status` | covered |  |
| Release: current version | `release_version` (release.rs) | `release_status` | covered |  |
| Release: tags | `release_tags` (release.rs) | `release_status` | covered |  |
| Release: build targets | `release_targets` (release.rs) | `release_status` | covered |  |
| Release: settings | `release_settings` (release.rs) | `release_status` | covered |  |
| Release: hotfix candidates | `release_hotfix_candidates` (release.rs) | `release_prepare` | covered |  |
| Release: hotfix plan | `release_hotfix_plan` (release.rs) | `release_prepare` | covered | plan only |
| Release: set version | `release_set_version` (release.rs) | — | human-only |  |
| Release: create branch + tag | `release_create` (release.rs) | — | human-only | local tag; pushing/publishing stays manual |
| Release: build all targets | `release_build` (release.rs) | — | human-only |  |
| Release: create hotfix | `release_hotfix_create` (release.rs) | — | human-only |  |
| Release: save settings | `release_save_settings` (release.rs) | — | human-only |  |
| Localization QA: run | `l10n_qa_run` (l10n_qa.rs) | `l10n_visual_qa` | covered |  |
| Localization QA: latest report | `l10n_qa_latest` (l10n_qa.rs) | `l10n_visual_qa` | covered |  |
| Localization QA: load run | `l10n_qa_load` (l10n_qa.rs) | `l10n_visual_qa` | covered |  |
| Localization QA: pending shortened strings | `l10n_qa_pending_shortened` (l10n_qa.rs) | — | human-only | accepted in the translation review queue |
| Localization QA: shorten / widen / font fallback | `l10n_qa_act` (l10n_qa.rs) | `backlog` | covered | agents queue the fix; the studio action is a UI click |
| 2D animation tab | `anim2d_specs` (anim2d.rs) | `sprite_frames_generate`, `spritesheet_pack` | covered |  |
| 2D animation: pack & import | `anim2d_import` (anim2d.rs) | `spritesheet_import` | covered |  |
| 2D animation: install an approved sheet | `anim2d_reviewed_install` (anim2d.rs) | — | human-only | The desktop reviews the approved atlas and manifest and confirms the clip paths in the attached Editor. |
| 2D animation: install an approved Workflow sheet | `anim2d_role_sheet_install` (anim2d.rs) | — | human-only | The desktop reviews the approved role output at its recorded revision and confirms the attached Editor's install plan. |
| 2D animation: rig | `anim2d_rig` (anim2d.rs) | `rig2d_setup` | covered |  |
| Inspect merge repair | `repair_view` (merge_repair.rs) | — | n/a | Local review state for the desktop. |
| Refresh merge checks for the selected desktop | `companion_merge_project` (companion_reports.rs) | — | n/a | The desktop refreshes bounded diagnostics for its paired devices. A report cannot approve a merge. |
| Publish merge repair reports to paired devices | `phone_repairs` (merge_repair.rs) | — | n/a | Restricted projections of local review state. |
| Act on a verified merge repair | `repair_command` (merge_repair.rs) | — | human-only | Requires a current review and an authorized user action or a configured automatic policy. |
| Queue selected blueprint proposals | `enqueue_proposals` (planning.rs) | — | human-only | The selected set must contain its required proposals. |

## Studio jobs (`studio_job`)

- `playtest-replay-all` — QA, ORC
- `playtest-regression` — QA
- `ai-playtest` — QA, ORC
- `l10n-translate` — UI, QA, ORC
- `l10n-pseudo` — UI, QA
- `golden-run` — QA
- `soak` — QA (≤ 60 min; random/idle/replay/ai)
- `devlog-draft` — ORC, IDEA
- `gdd-check` — ORC, IDEA
- `conventions-distill` — ORC
- `build` — SYS, QA, ORC
- `tutorial-test-ai` — QA, UI

Agents may have at most 15 queued items each (`backlog`, `studio_job`, `knowledge_remember`); identical queued jobs are not added twice.
