# W10-WIN1: Rust on Windows, the foundation

- Start: Thu Dec 31 03:26:23 UTC 2026

## The original's win32 branches (point 6)

Paths: TypeScript under `src/`, Rust under `rust/crates/`. "upper" is a crate of the next
unit (W10-WIN2). "fixed here" is a branch whose Rust side differed and was changed by this
unit. "none" under Test means no test drives the Windows arm.

Test "none" means no test drives the Windows arm. A `cfg!(windows)`-only arm cannot be driven from a Linux test run.

| TS | Rust | State | Test |
|---|---|---|---|
| campaign/gdd-platform.ts:282,472 | sb-acceptance/src/campaign/gdd_platform.rs:489,721 | same | tests/gdd_platform.rs::only_a_proven_mismatch_is_a_host_that_cannot_run_the_artifact |
| campaign/playthrough-verdict.ts:364-370 | sb-acceptance/…/playthrough_verdict.rs:347,384 | same (`realpath_js`) | tests/w6b_verdict.rs::inside_root_accepts_windows_paths |
| campaign/evidence-ledger.ts:523-546, device-run.ts:326 | artifact/layout.rs:37, device_run.rs:715 | same (native) | none |
| campaign/acceptance-files.ts:1446 | acceptance_files/unity_project.rs:79 | same (native) | none |
| campaign/acceptance-files.ts:1418,1897 | acceptance_files/store_sync.rs:280 | fixed here | none |
| campaign/campaign-manager.ts:10519 | upper | not checked | — |
| campaign/campaign-manager.ts:11281-11283 | sb-campaign/…/project_repo.rs:60 | upper; uses `std::fs::canonicalize` | none |
| campaign/campaign-manager.ts:11308-11384 | sb-campaign/…/gdd_repository.rs:239 | upper; drive check same | — |
| skills/skill-gating.ts:51 | sb-extensions/src/skills/skill_gating.rs:104 | same | none |
| skills/skill-trust.ts:450-451,473 | skills/trust/identity.rs:24, trust/scan.rs:95 | fixed here | none |
| skills/skill-import-scan.ts:166-183 | skills/skill_import_scan.rs:272-309 | fixed here | none |
| skills/project-files.ts:43,103 | skills/project_files.rs:54,162 | appends `/`; harmless, the blocklist accepts both | none |
| gateway/daemon.ts:98 | sb-app/src/gateway/daemon.rs:225 | upper; same condition | sb-app/tests/unit_daemon.rs |
| index.ts:896 (`warnIfWindows`) | — | not found (upper) | — |
| agents/autonomy/project-shell-allowlist.ts:62-81,246-249,331,416 | sb-verify/…/project_shell_allowlist.rs:25-60,625 | Win32 arm same; Posix arm fixed here | tests/project_shell_allowlist.rs::does_not_pre_approve_under_a_windows_root, ::approves_the_hub_editor_on_windows_against_this_project, ::does_not_approve_on_windows |
| agents/review/codex-second-opinion.ts:70,102,111,384 | sb-providers/…/codex_second_opinion.rs:102,225,238,791 | same | tests/w3_prv4_codex_test.rs::runs_the_npm_shims_script_…, ::prefers_a_native_codex_exe_…, ::on_windows_the_quotes_count_… |
| agents/tools/shell-sensitive-paths.ts:125,472,615 | sb-tools/…/shell_sensitive_paths.rs:63 | upper | — |
| agents/tools/shell-exec.ts:413-414 | sb-tools/…/shell_exec.rs:542 | upper; looks up `COMSPEC` case-sensitively (Windows usually spells it `ComSpec`) | none |
| config/strada-deps.ts:791 | sb-config/…/strada_deps/install.rs:47 | plan same; execution fixed here | tests/strada_deps_test.rs::runs_npm_cmd_through_a_shell_… (plan only) |
| config/strada-deps.ts:299 | strada_deps/mcp.rs:66 → config/paths.rs:120 | fixed here | none |
| config/config.ts:673 | config/config/paths.rs:120,179 | fixed here | none |
| rag/file-pattern.ts:44-45,193 | sb-retrieval/src/rag/file_pattern.rs:74-105,244 | same | tests/file_pattern_test.rs::win32 (case rule only) |
| daemon/deployment/bounded-process.ts:52,106-110 | sb-proc/…/bounded_process.rs:55-125,272 | same | tests/bounded_process_test.rs::runs_a_bare_npm_or_npx_… |
| channels/npm-check-command.ts:35 | sb-channels/…/npm_check_command.rs:38 | same | none |
| common/openai-subscription-auth.ts:67 | sb-providers/…/openai_subscription_auth.rs:115 | same | tests/openai_subscription_auth_test.rs::uses_the_windows_user_profile_when_home_is_unset |
| common/claude-cli-login.ts:28,47,104 | claude_cli_login.rs:24,48,206 | same (`cli_process.rs:94` passes separate argv, Node one string) | tests/claude_cli_login_test.rs::uses_claude_cmd_on_windows |
| common/claude-subscription-auth.ts:39,42 | claude_subscription_auth.rs:67,78 | same | tests/claude_subscription_auth_test.rs::uses_the_windows_claude_cli_command_with_shell_execution |
| common/openai-codex-login.ts:26,70,82,125,206 | openai_codex_login.rs:23,60,83,122,373 | same | tests/openai_codex_login_test.rs::probes_codex_cmd_…, ::spawns_codex_cmd_… |
| common/launcher-guidance.ts:5,43,51 | sb-values/src/common/launcher_guidance.rs:7-85 | same | tests/values (`guidance` replay) |
| common/launcher-guidance.ts:66 | — | not ported; no caller found in src or scripts | — |
| common/runtime-paths.ts:88 | sb-log/src/runtime_paths.rs:154 | same | tests/runtime_paths_test.rs::uses_localappdata_strada_for_packaged_installs_on_windows |
| common/path-containment.ts:9,22 | sb-rt/src/common/path_containment.rs | same | tests/path_containment_test.rs::judges_windows_paths_by_windows_rules_… |
| common/atomic-file.ts:13,21 | sb-rt/src/common/atomic_file.rs:20 | same codes | tests/atomic_file_test.rs::retries_a_rename_that_fails_transiently_windows_eperm_ebusy |
| common/project-write-lock.ts:123,255 | sb-rt/…/project_write_lock.rs:103,248 | same | none |
| common/setup-env-persistence.ts:253 | sb-config/src/env_file/lock.rs:81 | same | none |
| assets-local/local-model-runner.ts:148,489,614,687 | sb-unity/…/local_model_runner/ (fetch_weights.py:11, hf_cache.rs:143, env.rs:96, process_tree.rs:215) | same | tests/runner_install.rs (~200, env only) |
| dashboard/workspace-routes.ts:187,205 | sb-web/…/workspace_routes.rs:154,169 | upper | — |
| learning/error-signature.ts:71 | sb-contracts/…/error_signature.rs:64 | same | tests/error_signature_test.rs::drops_absolute_windows_drive_and_unc_paths |
| core/bootstrap-stages/stage-runtime.ts:733 | — | not found (only the `PlayerRunSpec` type) | — |
| core/strada-mcp-project-boundary.ts:34,44 | sb-nodehost/…/strada_mcp_project_boundary.rs:34,61 | same | tests/tool_loader_test.rs (~454, `path_key_on`) |
| core/strada-mcp-tool-loader.ts:293 | sb-nodehost/…/path_guard.rs:22 | same | none |
| core/terminal-wizard.ts:167,608-1051 | sb-app/src/core/terminal_wizard/ | upper; `answers.rs:106` uses `canonicalize`, should be `realpath_js` | — |
| core/auto-updater.ts:309-2074 | sb-app/src/core/auto_updater/ | upper | — |
| core/local-stt-engine.ts:72 | sb-speech/…/local_stt_engine.rs:327 | same | none |
| core/runtime-unity-project.ts:42,58-59 | — | not ported | — |
| core/runtime-lock.ts:107-188,130,410 | sb-instance/…/runtime_lock.rs:43-45,128,480 | same | none (`cfg!`-only) |
| core/process-start-time.ts:31 | sb-rt/…/process_start_time.rs:36 | same | none (`cfg!`-only) |
| core/database-backup.ts:435,553,613,1196 | sb-backup/src/fs_safety.rs:89 | fixed here | none |
| core/database-backup.ts:1084,1282 | sb-backup/src/manifest.rs:157, sb-sqlite/src/maintenance.rs:97 | same | none |
| core/daemon-dashboard-client.ts:318 | sb-instance/…/daemon_dashboard_client.rs:466 | same | none |
| utils/process-runner.ts:58,159 | sb-proc/src/utils/process_runner.rs:62,454 | same | tests/process_runner_kill_test.rs (all four win32 tests) |
| security/path-guard.ts:156-160,286-429 | sb-security/…/path_guard/{confinement,lease_redirect}.rs | same | tests/path_guard_normalize_test.rs::maps_an_absolute_in_project_windows_path_to_a_relative_one (normalize only) |
| security/shell-lexer.ts:97 | shell_lexer.rs:183 | same | tests/shell_lexer_test.rs |
| security/dm-policy.ts:541 | dm_policy/shell_risk.rs:478 | same | tests/dm_policy_test.rs::on_windows_reviews_a_line_cmd_would_split_differently |
| security/framework-package-path.ts:20-47,101 | framework_package_path.rs:23,128 | same (`path::posix`) | none |
| agents/multi/workspace-lease-manager.ts:391 | workspace_lease_manager/path_filter.rs:41 | fixed here | none |
| …:1045-1069 | replay.rs:105,226,298 | fixed here | none |
| agents/multi/lease-seed-revision.ts:69,103 | lease_seed_revision.rs:93,146 | fixed here | none |
| agents/multi/workspace-change-review.ts:1079,1156 | workspace_change_review/undo.rs:398,685 | fixed here | none |
| agents/multi/system-owned-path.ts:204 and `insideAcceptanceDir` | system_owned_path.rs:237,253 | fixed here | tests/system_owned_path.rs (no Windows arm) |
| agents/multi/system-owned-path.ts:214, lease-repository-top.ts:12 | lease_repository_top.rs:11 (and native helpers) | same | none |
| agents/multi/delegation/delegation-manager.ts:1576 | sb-orchestrate/…/delegation_run.rs:266 | same (upper) | none |
| agents/autonomy/built-as-specified.ts:858,1163,1460 | sb-verify/…/report.rs:968,1051,1290 | fixed here | none |
| agents/write-judge.ts:202 | sb-verify/src/agents/write_judge.rs:346 | fixed here | none |
| agents/autonomy/completion-review-answers.ts:103-159 | completion_review_answers.rs:115-215 | fixed here | none |
| agents/orchestrator.ts:794 | sb-workspace/src/agents/orchestrator.rs:29 | fixed here | none |
| agents/soul/soul-loader.ts:208-220 | sb-prompt/…/soul_loader.rs:315 | fixed here | none |
| agents/tools/unity/meta-file-utils.ts:147-222 | sb-codeintel/…/meta_file_utils.rs:265,295 | fixed here | tests/meta_file_utils_test.rs (no Windows arm) |
| agents/tools/unity/generated-asset-guard.ts:29,37 | sb-unity/…/generated_asset_guard.rs:35,54 | fixed here | none |
| agents/tools/strada/module-create.ts:610 | module_create/sources.rs:61 | same | none |
| agents/tools/dynamic/create-skill.ts:147 | sb-extensions/…/create_skill.rs:276 | same effect (name regex) | none |
| agents/tools/speech-to-text.ts:173 | sb-speech/…/speech_to_text.rs:451 | fixed here | none |
| agents/context/strada-knowledge.ts:839 | prompt_sections/deps.rs:33 | same | none |
| agents/tools/file-manage, file-write, git-internals-guard, search, code-search-paths | sb-tools (file_write also sb-security/…/file_write.rs:58, same) | upper | — |
| intelligence/unity-guid-resolver.ts:262 | sb-codeintel/…/unity_guid_resolver.rs:225 | fixed here | none |
| intelligence/framework/framework-sync-pipeline.ts:65 | framework_sync_pipeline.rs:66 | same | none |
| rag/docs/doc-rag-pipeline.ts:132 | doc_rag_pipeline.rs:188 | same | none |
| vault/self-vault.ts:56 | sb-retrieval/src/vault/self_vault.rs:63 | fixed here | none |
| vault/self-vault.ts (`pathSep`), vault-registry.ts:221, path-policy.ts:181,338,403,428 | self_vault.rs:72, vault_registry.rs:344, path_policy/safe_fs.rs:118-334 | same | none |
| vault/obsidian-vault.ts:135 | obsidian_vault/mod.rs:86 | fixed here | none |
| channels/web/*, daemon/deployment/validate-script-path, daemon/triggers/file-watch-trigger, core/setup-wizard, budget liveness | sb-web / sb-daemon / sb-app; sb-budget/…/owner.rs:77 | upper; budget same | — |
| bench/bounded-command.ts:44, swe-sharp-dataset.ts:147, swe-sharp-runner.ts:1079-1107 | — | not ported | — |
| scripts/source-launcher.mjs:40,112,273-276,428 | sb-launcher/…/supervise.rs:75-110, path_env.rs:26, runtime_paths | same | sb-launcher/tests/launcher_test.rs (npm tests ~1449-1528; ::uninstalls_windows_wrappers_…) |
| scripts/ci/{gates,audit-gate,dist-build}.mjs | rust/xtask/src (`npm_tool`, support.rs:357) | tooling; `.cmd` handled, not audited further | — |
| scripts/ci/live-verify-weights.mjs:388 | sb-devtools/…/live_verify_weights.rs:833 | tooling; has the branch, not compared | — |
| scripts/build-package.mjs, eval/north-star-scorecard.mjs | — | not ported | — |

Not path behaviour: the `sep` / "delimiter" matches in csharp-source, orchestrator-session-manager, browser-automation, module-templates, slack/app, rag.interface, the terminal-wizard banner, server-system-routes, logger, prompt-injection, and dm-policy.ts:316.
