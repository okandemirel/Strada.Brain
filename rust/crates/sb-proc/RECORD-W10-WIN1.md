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

## Compile: which file needed what

Files changed so that libraries and test targets build on Windows. Behaviour fixes are not listed.
Paths are under `rust/crates/`.

| Library file | What it needed |
|---|---|
| sb-log `node_fs.rs`, `node_fs_system.rs`, `node_process.rs`, `Cargo.toml` | what the crates above call in place of `std::os::unix` and `libc`: error names, file identity, mode, times, links, rename, unlink, `kill`, `tmpdir`; `windows-sys` features |
| sb-security `lib.rs`, sb-backup `lib.rs`, sb-browser `lib.rs`, sb-web `lib.rs` | `#![cfg(unix)]` on the whole crate taken out |
| sb-security `Cargo.toml` | its `cfg(unix)` dependency table taken out |
| sb-security `open_no_follow.rs` | `OpenOptionsExt` of each system; `O_NOFOLLOW` where `libc` has none |
| sb-security `path_guard/confinement.rs`, `path_guard/lease_redirect.rs` | `MetadataExt` (`dev`, `ino`, `mtime`, `ctime`) replaced by `node_fs::identity` and `times_ns` |
| sb-security `browser_security/system_lookup.rs` | POSIX `getaddrinfo` gated; Windows' error names |
| sb-backup `fs_safety.rs`, `restore/plan.rs`, `restore/cli.rs` | Unix modes, symlinks, `dev`/`ino` and `DirBuilderExt` through `node_fs`, or gated |
| sb-browser `browser_automation/fetch_body.rs` | `DirBuilderExt`, `OpenOptionsExt` modes gated |
| sb-acceptance `artifact/digest.rs` | `MetadataExt` times and inode through `node_fs` |
| sb-workspace `fsx.rs`, `cp_sync.rs`, `workspace_lease_manager/{seeding/mod.rs, seeding/temp_copy.rs, ownership.rs, commit/*, seed_snapshot.rs}` | `MetadataExt`, `libc` error numbers, `symlink`, `FileTypeExt`; the change time takes the path; a Windows test of whether a process is there |
| sb-proc `Cargo.toml`, `host/system.rs`, `host/windows.rs`, `host/win_spawn.rs` | a Windows spawn and kill beside the `nix` ones, where there was a stub that spawned nothing |
| sb-nodehost `Cargo.toml`, `helper/client.rs`, `helper/mod.rs`, `helper/pipes_windows.rs`, `mcp/mcp_client/{mod.rs, process.rs, cross_spawn.rs}` | named pipes for `UnixStream`; `libc` signals gated; a Windows launch of MCP servers; after the merge, the relay of the helper's streams |
| sb-web `Cargo.toml`, `web_attachment_store.rs` | `windows-sys`; a Windows positioned read; Unix modes gated, times through `node_fs` |
| sb-providers `codex_second_opinion.rs`; sb-devtools `scripts/support.rs`; sb-speech `local_stt_engine.rs`; sb-testkit `test_helpers.rs` | `unused_mut` allowed where the mode is not set |
| sb-app `main.rs`, `core/shutdown_handlers/system.rs` | imports that only the Unix code uses gated (in the merges of `feat/rust-next`) |
| sb-tools `dotnet/test_tool.rs` | `mkdtemp` and the temporary folder for Windows, the Unix ones gated |
| sb-unity `fsx.rs` | a Windows arm for file modes |
| sb-replay `lib.rs`, `shadow/{mod.rs, effects.rs, group.rs}`, `Cargo.toml` | the shadow runner's `cfg(unix)` taken out; process groups or job objects in `group.rs`; modes and links through `node_fs` |
| sb-extensions `system_info/machine_windows.rs` | a Windows `SystemMachine` (after the merge) |

| Test files | What they needed |
|---|---|
| 26 files of sb-security/tests; sb-acceptance `replay_author`; sb-instance `daemon_dashboard_client_test`, `interop`, `replay`; sb-retrieval `w10_vault_registry_test`; sb-speech `no_logger`; sb-unity `unity_generator_auto`; sb-config `strada_deps_test` | `#![cfg(unix)]` on the whole file taken out, as in many files of the rows below (some also needed what those rows say) |
| sb-acceptance `evidence_ledger`, `acceptance_files_disk`, `replay_view`, `replay_w6a`, `w6b/run`; sb-codeintel `core_extractor_test`, `meta_file_utils_test`, `replay_fs`; sb-config `config_replay`, `config_test`; sb-devtools `original_cases_test`; sb-extensions `f1_diff_skill_config`, `skill_trust_test`; sb-log `logger_replay`, `make_dirs`, `paths_replay`; sb-memory `agentdb_memory_check_replay`; sb-nodehost `plugin_loader_test`, `router_watch_test`, `tool_loader_test`; sb-prompt `replay_support/soul`; sb-retrieval `vault_discovery_test`, `vault_path_policy_test`, `vault_registry_test`, `vault_replay_world`, `w10_vault_{obsidian,policy,unity,watcher}_test`, `w4_ret2/world`, `w4_vault_unity_test`; sb-security `paths_common`, `replay`, `w2_sec2_replay`; sb-turn `common/world`; sb-unity `common`; sb-workspace `common/mod`, `lease_replay` | `std::os::unix::fs::symlink` replaced by `node_fs::symlink` |
| sb-codeintel `fw_support`, `replay_framework`; sb-devtools `developer_checks_test`, `developer_checks_held_out_test`; sb-extensions `bundled_files_test`; sb-instance `runtime_lock_test`; sb-retrieval `w4/vaults`; sb-rt `w1_files`; sb-security `w2_sec2_instance_authorization`; sb-unity `replay_w7_uni2`, `replay_w7_uni3`; sb-workspace `lease_review` | `PermissionsExt` modes replaced by `node_fs::set_mode` |
| sb-acceptance `replay_files`; sb-backup `common/{install,mod}`; sb-codeintel `analyzer_test`, `unity_guid_resolver_test`, `world`; sb-config `replay`, `w2_cfg2_replay`; sb-devtools `common`; sb-extensions `common`, `ext2`; sb-instance `common`; sb-launcher `replay_test`; sb-providers `replay`; sb-retrieval `vault_watcher_test`; sb-verify `replay`; sb-workspace `replay` | both of the above |
| sb-config `env_persistence_test`; sb-extensions `skill_config_test`; sb-workspace `lease_commit_seed`, `lease_seeded_revision`, `workspace_change_review` | `MetadataExt` inode and times through `node_fs` |
| sb-workspace `common/shop`, `lease_commit` | `libc` error numbers replaced |
| sb-proc `common/mod`, `system_test`, `bounded_process_test`, `exec_file_no_throw_test`, `process_runner_test`; sb-providers `system_spawn_test`, `common/checker_w3_prv4`; sb-unity `runner_process`, `unity_prerender`; other files in "Unix-only tests" | the cases that need a Unix shell, mode or FIFO gated one by one, and the imports only they use |
| sb-budget `replay`, `unified_budget_manager_adversarial_test` | `parent_id()` is Unix only: a child of the test stands for the other live process |
| sb-speech `replay`; sb-instance `operator_credential_test` | their `/bin/sh` fakes and mode bits gated inside the test |
| sb-nodehost `w10_node1_lifecycle_test` | device and inode of the two streams compared on Unix only |

## Unix-only tests

Each is `#[cfg(unix)]` on the test itself; no test file is switched off whole by this unit (`sb-log/tests/patient_test.rs`, which uses `std::os::fd`, came so from `feat/rust-next`; nothing on Windows checks it). Paths are under
`rust/crates/`. Unless named below, nothing on Windows checks the same behaviour.

| File | Tests | Reason |
|---|---|---|
| sb-acceptance/tests/acceptance_checkout_git.rs | `a_git_that_floods_a_stream_leaves_it_to_the_folder_on_disk`, `a_git_past_its_time_is_asked_to_end` | Unix only: every test here puts a `#!/bin/sh` stand-in for git on `PATH` |
| sb-acceptance/tests/acceptance_files_disk.rs | `a_folder_the_system_will_not_let_go_is_worded_as_rm_words_it` | Unix only: a folder made undeletable by its mode bits |
| sb-acceptance/tests/acceptance_gate.rs | `a_previous_record_the_system_will_not_let_go_is_worded_as_rm_words_it` | `rmSync` words a refusal in its own way. Root is refused nothing, so there is nothing to see |
| sb-acceptance/tests/w6b_verdict.rs | `neither_the_verdict_a_folder_nor_a_link_is_a_save` | gated before this unit |
| sb-backup/tests/backup_test.rs | `restores_the_spool_as_0700_directories_of_0600_files` | the assertions are Unix mode bits |
| sb-backup/tests/restore_test.rs | `replaces_nothing_when_a_later_destination_cannot_be_written`, `puts_back_a_database_it_had_already_replaced_when_a_later_swap_fails` | Windows' read-only attribute does not stop writes into a directory |
| sb-channels/tests/npm_check_cwd_test.rs | `without_a_configuration_it_is_the_working_directory_and_throws_where_that_is_gone` | Unix only: Windows cannot remove the current directory of a process |
| sb-codeintel/tests/analyzer_test.rs | `reports_an_unreadable_file_as_skipped_rather_than_as_analyzed` | reason: needs mode 000 (or /proc) |
| sb-codeintel/tests/api_sync_test.rs | `reuses_a_fresh_valid_clone_without_cloning`, `replaces_a_leftover_directory_that_is_not_a_checkout`, `replaces_a_clone_whose_head_does_not_resolve`, `refreshes_a_day_old_clone_and_keeps_serving_it_when_the_refresh_fails` | needs the /bin/sh fake git |
| sb-codeintel/tests/git_fallback_test.rs | `a_failed_re_clone_keeps_the_stale_cache_and_serves_it`, `the_clone_does_not_block_the_event_loop`, `a_successful_re_clone_replaces_the_cache` | needs the /bin/sh fake git |
| sb-codeintel/tests/unity_guid_resolver_test.rs | `an_unreadable_directory_blocks_the_delete_and_names_the_directory` | reason: needs mode 000 on a directory |
| sb-config/tests/interop.rs | `a_save_of_the_original_holds_off_this_one`, `a_save_of_this_port_holds_off_the_original`, `a_lock_left_by_a_killed_save_of_the_original_is_broken` | the save is held on a FIFO |
| sb-config/tests/preset_cli_test.rs | `leaves_the_env_readable_by_its_owner_only` | the assertion is the Unix mode bits |
| sb-devtools/tests/developer_checks_held_out_test.rs | `an_empty_python_is_refused_before_anything_starts`, `a_python_without_an_interpreter_line_is_run_by_sh`, `a_progress_line_of_the_fetch_is_printed_while_the_fetch_runs` | Windows refuses the weights check before it looks at `LIVE_VERIFY_PYTHON`; a script that `/bin/sh` runs for want of an interpreter line; the stand-in for `python3` is a `/bin/sh` script |
| sb-devtools/tests/live_verify_providers_test.rs | `scripts_ci_live_verify_providers_mjs_runs_when_started_by_a_symlinked_path` | gated before this unit |
| sb-devtools/tests/live_verify_weights_test.rs | `scripts_ci_live_verify_weights_mjs_runs_when_started_by_a_symlinked_path` | gated before this unit |
| sb-devtools/tests/original_cases_test.rs | `the_boot_smoke_accepts_the_overrides_the_runner_drives_it_with` | expects exit 0 after a shutdown by `SIGTERM`; Windows can only kill the daemon |
| sb-devtools/tests/recorded_tools_test.rs | `the_release_smoke_gives_the_original_verdicts` | every case drives the world's `strada`, a `/bin/sh` script |
| sb-devtools/tests/session_test.rs | `an_exit_right_after_the_awaited_text_is_told_to_the_next_wait`, `an_exit_during_a_pause_is_told_to_nobody` | runs `/bin/sh` and `/bin/sleep` |
| sb-extensions/tests/bundled_files_test.rs | `a_bundled_program_sees_the_process_environment_only` | runs a /bin/sh script |
| sb-extensions/tests/file_utils_test.rs | `names_the_files_it_could_not_read_or_that_were_over_the_size_limit`, `says_no_file_was_searched_when_every_file_was_skipped`, `never_opens_a_fifo_in_the_project` | reason: needs mode 000; reason: needs a FIFO |
| sb-extensions/tests/project_files_test.rs | `yields_regular_files_only_never_through_symlinks_never_sensitive_entries`, `reads_a_regular_file_up_to_the_limit_and_refuses_anything_else` | reason: needs a FIFO |
| sb-extensions/tests/skill_installer_test.rs | `says_the_clone_is_still_there_when_it_cannot_be_removed_after_the_enable_failed` | reason: below a file Windows says `ENOENT`, which `rm` with `force` takes for removed, so the clone is reported gone there; the other removal and cleanup tests run |
| sb-goals/tests/decomposition_failure_archive_test.rs | `an_empty_home_is_the_home` | The test runs itself again in a process whose `HOME` is empty |
| sb-instance/tests/runtime_lifecycle_test.rs | `a_live_runtime_that_chdird_to_its_config_root_is_found_and_stopped_whatever_language_its_user_speaks` | Unix only: start times are read under a Unix locale, and the holder is ended with `kill -9` |
| sb-js/tests/dir.rs | `lists_as_node_lists` | The names are not ones a file system would fold, but links need a system that has them |
| sb-js/tests/walk.rs | `walks_as_glob_walks` | Only Linux and macOS have a recording: the walk's answers are the system's own |
| sb-launcher/tests/cli_test.rs | `recorded_commands`, `held_out_commands` | Unix only: this runs `strada` as a command over `#!/bin/sh` fakes of npm and git |
| sb-launcher/tests/launcher_test.rs | `installs_user_local_wrappers_and_updates_the_detected_zsh_profile_idempotently`, `exits_non_zero_and_keeps_gits_error_off_the_terminal_when_git_cannot_answer`, `executes_a_cmd_stub_in_a_directory_with_a_space_through_the_real_shell` | gated before this unit |
| sb-launcher/tests/replay_test.rs | `recorded_functions_with_gits_words` | Unix only: the words are a `#!/bin/sh` fake git's |
| sb-launcher/tests/windows_scripts_test.rs | `the_app_is_told_the_node_that_runs_and_the_real_checkout`, `with_no_launcher_beside_it_the_windows_script_leaves_with_nodes_status` | real folder. The scripts are the Windows ones; the machine is this one; Node's answer to a file that is not there is exit status 1 |
| sb-log/tests/runtime_paths_test.rs | `resolves_relative_strada_home_against_the_launch_cwd_even_when_cwd_fallback_is_needed_elsewhere` | removed. Where the system still answers for one, the answer is that folder, not the home |
| sb-memory/src/memory/unified/agentdb_vector/index_store.rs | `says_what_rm_sync_says_of_a_path_it_cannot_remove` | reason: a link loop and the messages of Unix errors |
| sb-proc/tests/bounded_process_test.rs | `a_deploy_script_that_leaves_a_background_process_holding_stdout_still_completes`, `a_timed_out_deploy_script_is_terminated_together_with_its_process_tree`, `a_readiness_test_command_that_leaves_a_watcher_behind_still_yields_a_verdict_and_the_watcher_is_stopped`, `resolves_at_the_hard_deadline_and_reports_the_timeout` | gated before this unit |
| sb-proc/tests/exec_file_no_throw_test.rs | `carries_the_commands_real_exit_code`, `reports_a_timeout_as_124_and_says_so`, `reports_success_as_0`, `runs_in_the_given_working_directory` | Unix only: runs a real `/bin/sh -c` |
| sb-proc/tests/process_runner_test.rs | `stops_waiting_for_a_grandchild_holding_the_pipe_open`, `leaves_nothing_of_the_command_running`, `still_reports_an_ordinary_command_normally`, `carries_a_failing_commands_exit_code`, `reports_a_timeout_as_exit_code_124_even_when_the_killed_command_exits_with_a_code_of_its_own`, `answers_anyway_rather_than_waiting_on_the_pipe`, `keeps_the_head_and_the_tail_and_marks_and_counts_the_dropped_middle`, `applies_the_same_to_stderr`, `decodes_a_multi_byte_character_split_across_two_reads`, `never_cuts_an_astral_character_in_half_at_the_capture_limit`, `leaves_output_within_the_cap_untouched_and_unmarked`, `a_cancelled_command_is_killed_and_reported_as_cancelled_rather_than_as_a_timeout` | Unix only: runs a real `/bin/bash` pipeline; Unix only: mode bit, `#!/bin/bash` script and `pgrep`; Unix only: runs a real `/bin/sh -c`; Unix only: a shell `trap` on SIGTERM; Unix only: the grandchild leaves the process group with `setsid`; Unix only: `/bin/sh` running `awk`; Unix only: `/bin/sh`, and signal 0 to look for the process |
| sb-proc/tests/system_test.rs | `a_command_that_writes_without_end_waits_to_be_heard`, `the_environment_reaches_the_child_as_process_env_holds_it`, `a_run_without_descriptors_rejects_and_its_error_is_not_heard`, `nothing_hears_the_child_of_an_on_spawn_that_throws` | /bin/sh and yes; windows_spawn_test has the machine's own commands; bytes that are no UTF-8 and /usr/bin/env; on Windows see windows_spawn_test; a descriptor limit, which Windows has not; /bin/sh, head and /dev/zero |
| sb-providers/tests/system_spawn_test.rs | `spawn_sync_answers_with_the_status_and_what_was_printed`, `spawn_sync_ends_a_program_that_outlasts_its_timeout`, `spawn_sync_keeps_what_was_printed_before_the_timeout_and_then_closes_the_pipes`, `spawn_sync_stops_a_program_that_prints_more_than_the_buffer_holds`, `login_spawn_reports_both_streams_and_the_exit_code` | runs `sh`, which Windows does not have; runs the Unix program `sleep`; an `sh` script with a `TERM` trap and a broken pipe |
| sb-providers/tests/w3_prv4_codex_test.rs | `the_deadline_settles_even_when_a_descendant_keeps_the_pipes_open`, `a_process_that_ends_normally_settles_on_close_with_its_exit_code` | gated before this unit |
| sb-replay/tests/shadow.rs | `what_nobody_may_read_or_write_is_compared_and_cleared_away` | the assertions are Unix modes that shut their owner out |
| sb-retrieval/src/rag/fsx.rs | `a_refused_removal_is_worded_by_rm` | gated before this unit |
| sb-retrieval/tests/vault_watcher_test.rs | `a_touched_file_that_became_unreadable_changes_and_goes` | needs mode 000 |
| sb-retrieval/tests/w4_vault_obsidian_test.rs | `a_sync_that_cannot_read_a_note_keeps_its_rows`, `a_sync_whose_walk_cannot_read_a_directory_does_not_prune_the_notes_under_it` | reason: needs mode 000 |
| sb-retrieval/tests/w4_vault_self_test.rs | `a_sync_does_not_prune_the_files_under_a_directory_it_could_not_read` | reason: needs mode 000 |
| sb-retrieval/tests/w4_vault_unity_test.rs | `a_file_whose_read_fails_keeps_its_rows_and_reindex_file_rejects`, `a_file_whose_lstat_fails_keeps_its_rows_and_reindex_file_rejects`, `a_sync_whose_walk_cannot_read_a_directory_does_not_prune_the_files_under_it`, `a_sync_names_the_file_it_could_not_read_as_failed` | reason: needs mode bits that deny reads |
| sb-rt/tests/process_start_time_test.rs | `reads_a_start_time_whatever_language_the_shell_speaks` | The environment is the process's: each language is a child of this test's own binary |
| sb-rt/tests/strada_home_entry_test.rs | `hands_back_a_strada_entry_it_cannot_inspect_so_the_callers_own_read_fails_closed` | As the original, not run by the administrator, whom no mode keeps out |
| sb-security/src/security/browser_security/system_lookup.rs | `codes_have_their_libuv_names` | the numbers of POSIX getaddrinfo |
| sb-session/tests/manager_disk_test.rs | `a_write_that_fails_part_way_leaves_the_previous_file_intact` | fails the write. The limit is the process's, so the body runs in a child of its own |
| sb-testkit/tests/platform.rs | `says_whether_a_closed_file_can_be_read`, `a_temporary_directory_is_made_where_node_looks_for_one`, `git_is_asked_with_no_input` | gated before this unit |
| sb-unity/tests/runner_process.rs | `kills_what_the_child_started_not_just_the_child`, `a_run_that_finishes_in_time_keeps_its_exit_code_and_output` | Unix only: runs a real `sh` and `ps` |
| sb-unity/tests/unity_prerender.rs | `a_nonzero_wrapper_exit_keeps_waiting_for_frames`, `the_default_folder_keeps_the_prefabs_units`, `an_authored_frame_meta_survives_a_re_render` | Unix only: runs the `#!/bin/sh` stand-in for the Unity CLI |
| sb-verify/tests/spec_scope.rs | `stops_on_a_symlink_cycle_and_reports_a_partial_corpus` | The TypeScript skips this on win32 |
| sb-verify/tests/verifier_pipeline_unverifiable.rs | `a_linked_directory_is_not_followed_so_the_scan_is_incomplete`, `the_run_made_the_blocker_through_the_roots_real_spelling` | gated before this unit |
| sb-workspace/tests/lease_commit.rs | `a_commit_whose_ledger_cannot_be_removed_still_succeeds` | reason: a folder without its write bit keeps the ledger from being removed |
| sb-workspace/tests/lease_commit_seed.rs | `acquires_a_lease_when_one_project_directory_cannot_be_stat_walked`, `a_permission_change_that_moved_no_byte_is_not_a_conflict` | reason: a folder whose entries cannot be looked at is a mode bit; reason: the change under test is a mode bit |

Spawning real commands, which `sb-proc`'s Unix tests do with `/bin/sh`, is checked on Windows by
`sb-proc/tests/windows_spawn_test.rs`.

## Cases left out on Windows

Played everywhere else; left out of the list on Windows because they run a `/bin/sh` stand-in, or for the reason in the row.

| Test | Operations | Cases |
|---|---|---|
| sb-speech/tests/replay.rs | `local`, `incoming`, `ticks` | 612 |
| sb-unity/tests/replay_w7_uni2.rs | `setup` | 36 |
| sb-unity/tests/replay_w7_uni3.rs | `prerender` | 32 |
| sb-acceptance/tests/replay_files.rs | tree cases with a file or folder Windows cannot make (`a[1] *?\b`) | 17 |
| sb-acceptance/tests/replay_c.rs | `disk-parent-is-a-file` (`ENOENT` on Windows, `ENOTDIR` on Linux) | 1 |
| sb-acceptance/tests/replay_view.rs | `frame` cases whose newest frames share a time and sort differently without case, which NTFS does; `visual_conformance.rs` checks the choice of a frame, not the tie | 4 |
| sb-acceptance/tests/replay_w6b.rs | `verdict 30`, `66`, `57`, `129` (`saves\slot.bin` names the save on Windows), `paths 32` (`path.win32` resolves `/` onto a drive), and `paths` cases whose root has no drive and whose candidate names the drive the run is on (inside there, for the original too); `w6b_verdict.rs::inside_root_accepts_windows_paths` checks the Windows rules | 5, and by the drive (6 on `D:`) |
| sb-config/tests/w2_cfg2_replay.rs | "world" cases (`git`, `npm`, `which`) | 415 of 417 |
| sb-devtools/tests/recorded_tools_test.rs | boot and acceptance cases (signals, modes, `npm`) | 13 of 24 boot, all but 5 acceptance |
| sb-backup/tests/scenario_replay.rs | `manifest relative climbs by backslash` (`\` is a separator), `a database still open` (no rename over an open file), `a full disk under the manifest` (`/dev/full`), `random 3` (ENOTDIR below a file); `restore_cli_test` checks the open database on Windows | 4 of 157 |
| sb-devtools/tests/developer_checks_test.rs | weights cases without `--phase` past `bad-argument`, `missing-value`, `no-dist`: the runs need `/bin/sh` fakes, and on Windows the original refuses every such run (its venv layout is POSIX); `bad-argument`, `missing-value`, `no-dist` and the nine `adopt-` cases run there | 15 of 27 |
| sb-providers/tests/w3_prv4_checker_replay.rs | `process` cases of `checker.json` that run a `bash` script (signals, traps), and `not a program`, `a file as directory`, whose recorded wording is Unix's. `tests/w3_prv4_codex_test.rs` covers which program Windows starts and its quoting; a real child's output and deadline are covered nowhere on Windows | 10 of 722 |
| sb-proc/tests/scenario_replay.rs | cases that run a real command | see the test |
| sb-records/tests/checkpoint_replay.rs | `path is a directory` (SQLite's Windows layer says `SQLITE_CANTOPEN_ISDIR`), `trailing space` (Windows drops it from a file name); `checkpoint_store_test` covers the store | 2 of 519 |
| sb-verify/tests/replay.rs | worlds that call `judge`: the `git` calls are written down by a `/bin/sh` stand-in; `write_judge.rs` covers the judge. Also the worlds that ask for `docs/design.md` where `Docs/` is, which a Windows folder finds: `world-1`, `-11`, `-14`, `-20`, `-22`, `-25` of `cases.json`, `world-13`, `-17`, `-30` of `heldout.json` | 66 of 2393, 63 of 2387 |
| sb-retrieval/tests/replay_pure.rs | 13 file-pattern cases with `\` in the pattern: on Windows it separates (the original's answers there match the port's); `file_pattern_test` covers the filter | 13 of 3243 |
| sb-retrieval/tests/vault_replay_world.rs | `file-32` (`ENOENT`, not `ENOTDIR`), `file-39` (no `ENAMETOOLONG`), 4 `allowed` cases of the root `/` (one drive only on Windows); `vault_path_policy_test` covers the policy | 6 of 389 |
| sb-retrieval/tests/w4_ret2_replay.rs | `cache-dir-in-the-way` (`ENOENT`, not `ENOTDIR`, of which the cache logs nothing) | 1 of 463 |
| sb-retrieval/tests/w4_vaults_replay_world.rs | the whole replay (`ignore` on Windows): the walk's order (`readdir` sorts on Unix only), a name with `\`, and `rename` onto a folder are the system's; `w4_vault_self_test`, `w4_vault_unity_test` and `w4_vault_obsidian_test` cover the vaults | all 49 |
| sb-retrieval/tests/vault_replay_pure.rs | 7 `writeRel` cases of `C:` paths: absolute on Windows, refused as escaping (as the original does there) | 7 of 2155 |
| sb-config/tests/config_replay.rs | inputs naming `<pipe>` (a FIFO), `validate project root` (`/` as a project), `validate project long name` and `project long name` (Linux's name limit); `config_test.rs` checks project validation on Windows | 20 of 901 |
| sb-config/tests/replay.rs | persist cases that record mode bits, or a lock held by pid `-1` (no such process id on Windows); the other persist and lock cases run | 4 of 4607 |
| sb-codeintel/tests/replay_{framework,pipeline,sync}.rs | worlds answered by the `/bin/sh` fake git (a `.githash` file, a clone, git fallback on); the worlds without one and `drift.json` run, as do `sync_pipeline_test.rs` and `framework_store_test.rs`; nothing covers the git commit, clone and fallback paths on Windows | world 14 of 14, check_world 14 of 54, pipeline 11 of 15, check_pipeline 14 of 21, sync 6 of 8, check_sync 15 of 19 |
| sb-codeintel/tests/replay_fs.rs | the step of `guid` on a file named with a backslash (`Assets\t.png`), a separator on Windows; the rest of the case runs | 1 step |
| sb-sqlite/tests/sqlite_replay.rs | `open "$T"`, `open "$T/dir/a: b"`, `open with nul "$T/\u0000"` (SQLite on Windows says a folder is `SQLITE_CANTOPEN_ISDIR`), `lock 22`, `lock 24` (pids `1` and `-1` are no process there) | 5 |
| sb-rt/tests/w1_replay.rs | home cases with `STRADA_HOME` absent or blank (the default home is under `%LOCALAPPDATA%`); atomic cases that write or move onto a folder or below a file (`EPERM`, `ENOENT` for `EISDIR`, `ENOTDIR`); mode bits of the atomic cases are not compared | see `answers_by_the_system` |
| sb-log/tests/logger_replay.rs | broken cases lying in a file or a link to one, and names ending "name too long" (Windows says `ENOENT`) | see the test |
| sb-log/tests/paths_replay.rs | `a checkout that is a file`, `a home at 9` to `a home at 12`; separators and the current drive are folded on both sides | 5 |
| sb-replay/tests/shadow.rs | the planted `mode` effect of the shadow run (Windows has no mode bits) | 1 plant |
| sb-security/tests/replay.rs | answers that depend on the system (`answered_by_the_system`): `ENOTDIR`; `ftruncate` refusals; `userpaths` messages with `file:`, `:/` or `\`; paths with `\`; lease root `$W/rootowner` (owner checkout `/`); `open`, `write`, `open-inside` answers with `EISDIR` (`windows_live_test` asks the Node of the machine what it says of a folder opened with these flags); `lease` of `Scripts` and `Scripts/keys/../.` (the checkout has `scripts`, whose spelling a Windows folder answers with, as `realpathSync.native` does); Separators and drive letters are folded on both sides | see the test |
| sb-security/tests/w2_sec3_replay.rs | `tls` answers with `ENOTDIR` (a path below a file; Windows says `ENOENT`) | see the test |
| sb-security/tests/w2_sec2_replay.rs | the `corrupted-after` and `deleted-after` worlds (Windows lets nobody overwrite or delete the open database); `w2_sec2_instance_authorization.rs` checks an unreadable database there | see the test |
| sb-extensions/tests/replay.rs | cases answered by the `/bin/sh` `git` and `which` (`gates` naming `sb-yes`; scenarios with a git log or `bins:`), and `hashes` (where a limit stops the walk depends on `readdir` order, sorted on Unix only); `skill_gating_test`, `skill_installer_test`, `skill_pin_git_test` and `skill_trust_test` cover them | see the test |
| sb-extensions/tests/w7_ext2_replay.rs | `gh` and `df` cases answered by a `/bin/sh` stand-in, and `create-225` (below a file Windows says `ENOENT`, so Node names the file); `create_skill_test` covers creation; nothing else covers the recorded `gh` and `df` answers on Windows | see the test |
| sb-extensions/tests/f1_diff_skill_config.rs | `file/sub`, `file/a/b` (`ENOENT` below a file, so Node names the file) and the two long names (no `ENAMETOOLONG` on Windows, as for `vault_replay_world`); `skill_config_test` covers the write failures | 4 of 12 |
| sb-unity/tests/replay_w7_uni3.rs | `path #74` (`\` in a given path is a separator) and `home store #426` (the app home is under `AppData`); `unity_mesh` and `unity_link` cover the tools | 2 |

Recordings read back differently on Windows, where libuv or the file system answers otherwise:

- sb-config `config_replay.rs`, `replay.rs`: `ENOTDIR` is `ENOENT`; a writable file's mode is
  `0o666`; the recorded `$HOME/.strada/` of the dotenv cases is `%LOCALAPPDATA%/Strada/`.
- sb-codeintel replays: `ENOTDIR` of `realpath` and `ENAMETOOLONG` are `ENOENT`; separators are
  read back as `/`.
- sb-codeintel `replay_fs.rs`, the `analyze` and `random-analyze-*` worlds: the analyzer meets the
  files in NTFS order, so reports are compared by path, without `topIssues`, `worstFiles` and the
  printed text. The exact order and those lists are checked on Linux and macOS only.
- sb-codeintel `replay_framework.rs`, `odd TypeScript`: classes from folders named outside ASCII
  are listed in another order, so it is compared with the classes and the prompt's lines sorted
  and without the content hash. Exact order and hash are checked on Linux and macOS only.
- sb-codeintel replays: the name in a `Skipping …` line is `path.relative`'s, read with `\`.
- sb-retrieval `w4_ret2_replay.rs`, `s-composite`: an example is titled
  `filePath.split("/").pop()`, so by its whole path on Windows; that one title is read so.
- sb-devtools `recorded_tools_test.rs`, boot `health-500`: what is left in the temporary folder is
  not compared. The daemon is killed and the folder removed at once, as in the original, and
  Windows may still hold its files then. The original's `rmSync` would throw there, where the
  port passes over it; neither was measured.
- sb-devtools `original_cases_test.rs` puts the `tar` of Windows first on `PATH` there: the one of
  Git's shell takes `C:` for a host.
- sb-backup `scenario_replay.rs` makes a folder before the link to it when a later step writes
  below it: Windows settles at the making of a link whether it is a folder's.
- sb-config `interop.rs`, saves of both at once: Windows refuses (`EPERM`) a rename over a file
  somebody has open and neither side tries again, so only the saves reported done must be there.
- sb-values `tests/replay/mod.rs`, `guidance`: compared with `\` read as `/`.
- sb-acceptance replays: a path under the case's folder is compared with `\` read as `/`
  (`tests/slashed/mod.rs`), and `replay_files.rs` reads every recorded mode as a new file's.
- sb-acceptance `replay_w6a.rs`, `controls` cases whose file names sort differently without case:
  NTFS order decides which files are read, so `calls` is not compared; what they found is.
- sb-acceptance `replay_author.rs`, such `checkout` cases: the calls to the code index are compared
  in either order.

## sb-workspace, sb-learning and sb-memory on Windows

The original names a commit's files with `relative()` and walks a folder in the system's order,
so the ported tests read those lists with `/` there (`Slashed`), and the replays compare paths
with `/`. `lease_replay.rs` also puts the lists of a commit and the lines of a file in one order
there, on both sides; the order itself is checked on Linux and macOS. No test is `#[cfg(unix)]`
for this.

Cases left out on Windows (played everywhere else):

| Test | Cases | Reason | Cases |
|---|---|---|---|
| sb-workspace/tests/replay.rs (`only_unix`) | `root-git-changed` | a file name with a newline | 2 |
| sb-memory/tests/w5_mem3_replay.rs | four renames onto a directory, in both files | Windows says `EPERM`, not `EISDIR` | 8 |
| sb-memory/tests/agentdb_memory_check_replay.rs | `no database` | SQLite takes a 1-byte file for empty on Unix only | 1 |

## sb-nodehost, sb-net, sb-goals, sb-testkit, sb-speech, sb-instance, sb-launcher and sb-session on Windows

No test of these is `#[cfg(unix)]` for this. Where Windows answers in another spelling (separators,
a drive, file modes, a lock with no recorded start time, the error of a path through a file) the
test reads the recorded answer as Windows gives it. `sb-nodehost`'s `mcp_client_test` expects
`Connection closed` of a server that cannot start, as the original's SDK says there.

Cases left out on Windows (played everywhere else):

| Test | Cases | Reason | Cases |
|---|---|---|---|
| sb-nodehost/tests/runtime_replay_test.rs | `server list fails and stays` | a child ends at `SIGTERM` there, so it is waited for once; the other server cases cover the close | 1 |
| sb-net/tests/w2_net_wire.rs | pinned requests to port 80, only where something listens on `127.0.0.1:80` | the recording has nothing listening there | 2 |
| sb-goals/tests/replay_pure.rs | `signal` cases with `\` in a changed file's name | `path.basename` splits there; nothing else covers them | 4 |
| sb-testkit/tests/replay.rs | `isAtOrUnder` finding a `/` path below its root | the original tests with `path.sep` | 8 |
| sb-speech/tests/replay.rs | messages with a path `util.inspect` cut short | the cut counts this system's drive and `\` | 2 |
| sb-instance/tests/replay.rs | locks of pid `1` and `-1` | no such process there; nothing else covers them | 9 |
| sb-instance/tests/replay.rs | roots spelled from the working directory (`$REL`) | no relative path between two drives | 2 |
| sb-instance/tests/replay.rs | runtimes matched by `cwd` to `//r/.` | a network share there | 6 |
| sb-instance/tests/replay.rs | port probe `probe 2` | a wildcard listen succeeds beside a listener on `127.0.0.1` | 1 |
| sb-launcher/tests/replay_test.rs | a POSIX install finding its folder on a `PATH` | `split(":")` cuts at the drive's colon | 13 |

## Merge of origin/feat/rust-next

- The helper's printed streams, which the base now pipes and relays, are relayed on Windows too
  (`sb-nodehost/src/helper/client.rs`).
- `system-info` needed a Windows `SystemMachine`: `GetTickCount64`, zero load average, the
  registry's processor names, `GlobalMemoryStatusEx` and `GetAdaptersAddresses`, as libuv reads
  them (`sb-extensions/src/skills/bundled/system_info/machine_windows.rs`).
- `w10_node1_lifecycle_test`: the comparison of the two streams' device and inode is Unix only,
  as Windows gives a pipe no number of its own. That a skill's output comes out of this process
  is checked on both.

## The failures of the Windows CI run at 8da831ce

Product changes: `exists` in `sb-backup/src/fs_safety.rs` and the exists check of
`create_skill` ask of a link itself, as libuv's `access` does; a refused connection carries
libuv's `errno` (`sb-net`); the launcher's purge unlinks a link to a folder, as `rm` does.

Test changes, each on Windows only. None has run on real Windows yet.

- `sb-nodehost` (`unmask_recorded`): the recorded joined paths have `\`, and a root inside a JSON
  text is escaped as JSON writes it; a module's `function <path>` reads as recorded.
- `sb-backup` `scenario_replay`: `tar`'s own words are left out of both sides, and the case of a
  copy that fails through a link expects the copy Windows keeps (reasoned, not seen).
- `sb-config` `replay`: the count of cases asserted no longer counts those left out.
- `sb-sqlite` `sqlite_replay`: NTFS takes `a: b.db` for the stream ` b.db` of a file `a`.
- `sb-net` `w2_net_wire`: the recorded `errno` -111 is libuv's -4078.
- `sb-instance`: a link's relative target is stored with `\` (Node turns the `/`).
- `sb-acceptance` `replay_c`: a path through a file is `ENOENT`, not `ENOTDIR`.
- `sb-extensions` trust tests: a module is named by a `file:///C:/` URL, and `node` is given
  `SystemRoot`, without which it cannot seed its random numbers.
- `sb-extensions` `replay`: found paths are compared with `/`.
- `sb-extensions` `w7_ext2_replay`: a name with a newline is no Windows name (`files-1729`);
  `mkdir` names the file in the way, and a path through a file is `ENOENT`.
- `sb-verify` `w4ver2_replay`: recorded paths are compared with `/`. `w4ver3_replay`: a link's
  target folder is made first, so that the link is one to a folder.
- `sb-security` `replay`: Win32 takes `..` away before it follows a link.
- `sb-unity` and `sb-workspace` `replay`: `%SystemRoot%` stands in for `/usr` as a folder outside.
  `sb-workspace` also reads an absolute target `$T/../x`, which Node stores resolved.
- `sb-workspace` `lease_acceptance`: a link to a folder is taken away by `unlink`.
- `sb-workspace` `lease_uncommitted_state`: git commands get 300 s, on the supposition that
  `git add` of 2,100 files ran past the 30 s default. The assertion now shows what git refused.

## After the run of `f329de18`

Product: `sb-workspace` hands its paths to the system through `toNamespacedPath`, as Node does (a
separator at the end of a path says nothing): `preview.rs`, `model.rs`, `fsx.rs`.

Adjusted on Windows only (`cfg!(windows)` in the test, or a `<name>.windows.json` beside the
fixture, which `sb_replay::load_here` reads there only):

| What | Value | Reason |
|---|---|---|
| sb-backup `restore_cli_test`, `scenario_replay` (`common/systems_tar.rs`) | `%SystemRoot%\System32` first on the test's `PATH` | the CI step runs under `bash`, whose GNU tar reads `C:` as a remote host; the port looks `tar` up as libuv does, so it takes the same program as the original on that `PATH` |
| sb-instance `replay`, `roots $T/install $T/to-f` | the refused `mkdir` is `'$T/to-f'` | `MKDirpAsync` names the directory it climbed to (asked of Node 26 under wine) |
| sb-net `w2_net_wire` | a port 0 connect is `EADDRNOTAVAIL` (-4090), not `ECONNREFUSED` | `WSAEADDRNOTAVAIL`; not verified on Node (wine passes the Linux error through) |
| sb-extensions `w7_ext2_replay`, `create-226` | the skill "already exists" | `access` is true for a link that leads nowhere |
| the same, `files-1731` | `a.unity` is found before the limit | `opendir` gives the file system's order |
| sb-extensions `replay`, `projectFiles` | `a.txt` is in the truncated result | the same |
| sb-security `replay`, `heldout.json` `lease 11752`, `validate 11749` | `/out/config/` | `//out/config` names a share (Node 26 under wine). The three `as_win32_climbs` names are those of `cases.json` and are now applied to it only |
| sb-verify `w4ver2_replay`, `review.windows.json` (7 cases) | reads and lists in NTFS order | the original, recorded on Linux with its listings sorted as NTFS sorts them |
| sb-verify `w4ver2_replay` `set_age` | opens a folder to age it | test world only |
| sb-verify `w4ver3_replay`, `cases.windows.json` (`pipeline-177`), `heldout.windows.json` (`pipeline-118`) | the walk meets the linked folder first | the same kind of recording |
| the same, `check.windows.json` (13 `path-` cases) | `\` separates; `blockedBy` has `\` | recorded from the original with Node 26 under wine, which makes no links: `$T/link` was a copy of `$T/p`, and the world's folder, left unmasked in 5 strings, was written back as `$T` |
| sb-verify `w4ver3_replay` `world` | `$T/link` is made on Windows too | test world only: the Unix-only link left every `link` project without one |
| sb-workspace `replay`, `WINDOWS_WORDS` | `mkdir`, `staging` and four `rename` error words | libuv's Windows codes and the names Node gives |
| the same, `odd-discard-1` | `rmSync` through a link to itself: "The name of the file cannot be resolved by the system." | inferred from Win32 error 1921 and `rmSync`'s wording of it; not verified, wine makes no links |
| the same, `cases.windows.json` (31), `heldout.windows.json` (35) | `odd-undo` outcomes with a separator at the end | the original, recorded on Linux with that separator taken off every `node:fs` call; not recorded on Windows |

Not verified. The tests list every differing case by name.

- wine makes no symbolic links: cases with links were not run as Windows runs them, here or in the
  `heldout.json` and `checker.json` files, which the failed run did not reach.
- The order of the runner's `PATH`, and port 0 on Node on Windows.
- `w2_net_wire`: CI counted seven edge cases; three are port 0, four are not identified.
- `sb-extensions` under wine still differs from `heldout.json` (`gates-1589`, `-1591`, `-1671`,
  `-1681`) and `checker.json` (`cycle-and-missing`, `variables-the-system-refuses`) of W7-EXT1;
  these were taken for wine's own (`where`, loading a bundled skill), not proved. The failed run did
  not reach either file.
- `files-1731` and `projectFiles` follow from NTFS order; the original was not recorded there.
- `sb-backup` was not run under wine.
- Seen, not changed: Node words an `rmSync` refusal with its own text (`Permission denied` for
  access denied, under wine), where `fsx::rm_error` gives the system's.

## Lower crates, after the check

- `processStartTime` finds `powershell.exe` in libuv's order; `std_command`, `is_file` and `search_path` moved to `sb-log::win_program` (`sb-proc` re-exports), as `sb-rt` lies below `sb-proc`.
- The CLI logins' `shell: true` takes `env.comspec || 'cmd.exe'`, with `/d /s /c` and verbatim arguments only for `cmd`.
- Clippy for the Windows target: the `return` in `listen_reason` is gone.
- `mtimeMs` of the env file, the runtime lock and the project write lock is `sec * 1e3 + nsec / 1e6`, as Node rounds it.
- `sb-devtools` takes real paths without `\\?\` (`main`, `link_end`).
- `mtimeMs`/`atimeMs` off Unix are now `sec * 1e3 + nsec / 1e6` (Node's formula) in sb-retrieval (vault node, watcher), sb-unity and sb-acceptance too. Times read through code shared with Linux (codeintel sync, skill cache age, session expiry) keep their formula: it may differ from Node in the last digit on every platform.

## Merge of `feat/rust-next` (`08d9aab9`: W10-ENV1, W10-SWT1, W10-BOOT2, W11-FIX1)

- Environment reads added for Windows go through `sb_log::runtime_paths`; `win_program::std_command` gives its child `apply_env`. `sb-app/src/index/mod.rs` (upstream) asked `std::env` for `STRADA_NODE_PATH`, which upstream's own `w10_env1_reads` refuses: it takes the startup value now.
- On Windows the names of what is laid over the environment are matched without letter case (`runtime_paths::same_name`), and a `.env` does not override a name that differs only in case (`sb-app`, `overlay_dotenv`), as `process.env` has it; `reload_env_after_setup` does the same on the process's own map. Not run on Windows.
- The Windows fixtures and `path-win32.json`, `cross-spawn.json` are stored packed (`pack.mjs`).
- No upstream test was made Unix-only.
- Correction from the real machine: `existsSync` of a link that leads nowhere is false on Windows too (the live test of `sb-log`; Wine had said true). `node_fs::exists` follows links again. `better-sqlite3`'s backup and `create_skill` ask `access`, which keeps its own answer (`node_fs::access`).

## The run on `a2be5632`

Product: `sb-net` closes a socket on Windows as libuv does (the send side shut first). The plain
close reset the connection, and a request cut short by its own `content-length` never reached the
server (`short tls`, where it fills more than one TLS record).

Recorded values that are the system's, each under `cfg(windows)`:

| Where | Value | Reason |
| --- | --- | --- |
| sb-backup `scenario_replay`, `random 18` | the restore's error is the refusal for root `"  "` | ENOENT, not ENOTDIR, below a file: `rmSync`'s `force` passes it over |
| the same, `random 60` | the error is `EEXIST … mkdir` while staging, and `new/home` is there | `throwIfNoEntry` passes it over too, so the restore goes on to the lock folder and the staging |
| the same, `random 21` | `home/trusted-skills.db-wal` is left | SQLite follows no link on Windows: the sidecar is beside the link |
| sb-extensions `w7_ext2_replay`, `create-2036`, `-2037` | the path in the message has `\\` | `util.inspect` of Windows' joined path (Node 26 under wine) |
| sb-verify `w4ver2_replay`, `g-414` | the walk goes round the link as often as this system follows one, asked at test time | Linux stops at 40 links, Windows later |
| sb-verify `w4ver3_replay`, `check.windows.json` | `path-3`, `-15`, `-21` taken out, so the original's own recording stands; `path-9` added and `path-33` redone from it, with `\` in `path-9`'s failed path as given and in `blockedBy` | those were recorded with `$T/link` as a copy, where a real link makes both writes one project |

Not verified on Windows itself: `short tls` (wine neither resets nor differs), `random 21` (worked out
from SQLite's `winFullPathname`; CI had only the name), `g-414`'s count and the link-only lines of the
other cases (wine makes no links). The `path-` values are derived, not recorded: under wine they pass
with the project named directly. `scenario_replay` now prints every differing case's own difference.
- `sb-config` `interop`, `saves_of_both_at_once_lose_nothing` (Windows only): a save may also fail with `EPERM` on opening `.env.lock` while the other side's removal of it is pending. The original throws every code but `EEXIST` from that open, so the save fails there too.

## The original recorded on the real Windows

The run of `2a54734e` (the first clean one: 1004 test programs, 11462 passed, 0 failed, 7
ignored) also recorded W4-WS1, W4-VER2 and W4-VER3 from the original on the runner
(`rust/ci/record-windows.mjs`). Those files replace the ones made under Linux and Wine.

What the real recordings corrected:

- `sb-workspace`, `remove_tree`: `rmSync` with `force` says nothing of a path through a link that
  never ends. The port threw "The name of the file cannot be resolved by the system", as the
  Wine recording did (`odd-discard-1`, which covers it).
- `sb-verify/tests/w4ver3_replay.rs` joins the world's paths as the recorder does (`path.join`).
- `sb-workspace/tests/replay.rs` no longer leaves out `deletion` of a name with `\`, the
  `copyfile` and `"bytes":4096` answers, or `seeded-revision` over `/` names: the recording
  holds Windows' own answers for them.

Not recorded on Windows: W4-VER2 `heldout.json` (its seed is not written down) and
`root-git-changed`.

## Second merge of `feat/rust-next` (W10-ITG2, the golden runs)

- `sb-testkit`'s golden-run harness runs on Windows: folders canonicalised without `\\?\`,
  `.cmd` stand-ins for `claude`, `codex`, `gh`, `npm` and `dotnet`, `TEMP`, `PATHEXT` and
  `COMSPEC` passed to the child.
- The golden runs were recorded on Linux. On Windows the mask (`golden_support/mask.rs`) reads the
  `\` below a run folder, and in a `review.json` name, as `/`. They are not recorded on Windows.
- Unix only, as W10-ITG2 marked it: the golden run
  `a_program_a_node_made_through_shell_exec_in_its_lease_…` (its commands are POSIX shell). On
  Windows `shell_exec` is covered by `sb-proc`'s spawn tests; nothing runs this whole path there.
- The recording names its machine (`owner_host`, `vm`). The mask reads that name and this
  machine's own as one; any other value still differs.

## Independent check

An Opus checker that had written none of the port compared with the original on inputs of its
own, and one round of repairs followed. Its inputs for path, quoting and kill run against the
original's Node on the Windows machine itself, in `sb-js/tests/path_win32_live.rs`,
`sb-proc/tests/windows_live_test.rs`, `sb-log/tests/windows_live_test.rs`,
`windows_files_live_test.rs` and `sb-security/tests/windows_live_test.rs`; all passed in the run
below.

## Proof

- Windows (GitHub, MSVC, Node 26.15.0), run 53135898122 of `29d5ca5a`: the workspace compiles;
  1012 test results, 11490 passed, 0 failed, 7 ignored. The recording step of the same run
  gives the same W4-WS1, W4-VER2 and W4-VER3 Windows cases as the committed files, which an
  earlier run recorded.
- Linux: `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` clean at
  `29d5ca5a`. The four test parts ran on `841459f8`: part 0 4003 passed, part 2 4718, part 3
  3964, all without a failure; part 1 5155 passed, its one failing program
  `xtask --test fix_guarded_rewrite_test` (3 tests). `29d5ca5a` changes only the golden runs'
  mask, whose crate (`sb-testkit`) was tested again.
- `src/tests/fix-guarded.test.ts` fails 3 of 20 here. Both are the known failures of a git older
  than 2.44.
- `src/tests/provider-key-literals.test.ts`: 4 of 4 passed.
- `path-win32.json` and `cross-spawn.json`, recorded again here with 50 busy loops on 4 cores
  beside them: the same. The Windows recordings were not played under added load; two runs of
  the runner agree.

Base tested: `origin/feat/rust-next` as merged in `841459f8`; it had nothing newer at the end.

## Not done

- The crates above this unit's are not tested on Windows (W10-WIN2). Known there: raw `std::fs`
  calls and their error texts; raw `canonicalize` in `sb-app`, `sb-campaign` and `sb-web`; the
  `sb-tools` tests do not compile; `sb-app` and `golden_run_recovery` warn of unused items.
- The CLI launch in `cli_process` looks a program up in Rust's order, not Node's.
- Some times read through code shared with Linux keep `as_secs_f64` (see "Lower crates, after the
  check").
- `formatLauncherInvocation` is not ported.
- Some Windows values in `sb-backup`, `sb-extensions` and `sb-net` are derived, not recorded;
  those crates, `sb-instance` and `sb-security` have no recording step.
- W4-VER2 `heldout.json`, `root-git-changed` and the golden runs are not recorded on Windows.
- `sb-log/tests/patient_test.rs` is Unix only, and nothing checks the same on Windows.

- End: Fri Jan  1 13:54:56 UTC 2027
