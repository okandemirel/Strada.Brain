# sb-app port record: W10-BOOT1, boot stages I

- Start: Wed Dec 30 22:08:28 UTC 2026

## Files

| TypeScript (`src/core/`) | lines | Rust (`src/core/`) | lines |
|---|---|---|---|
| bootstrap-providers.ts | 642 | bootstrap_providers.rs | 923 |
| bootstrap-memory.ts | 334 | bootstrap_memory.rs | 531 |
| bootstrap-docrag.ts | 50 | bootstrap_docrag.rs | 73 |
| bootstrap-channels.ts | 200 | bootstrap_channels.rs | 315 |
| bootstrap-profile-flush.ts | 28 | bootstrap_profile_flush.rs | 70 |
| bootstrap-spend-counters.ts | 53 | bootstrap_spend_counters.rs | 140 |
| framework-store-handoff.ts | 46 | framework_store_handoff.rs | 77 |
| runtime-unity-project.ts | 163 | runtime_unity_project.rs | 173 |
| model-selection-boot.ts | 133 | model_selection_boot.rs | 326 |
| bootstrap-stages.ts, bootstrap-stages/index.ts | 11 | bootstrap_stages/{mod,index}.rs | 17 |
| bootstrap-stages/bootstrap-stages-types.ts | 575 | bootstrap_stages/bootstrap_stages_types.rs | 604 |
| bootstrap-stages/stage-providers.ts | 190 | bootstrap_stages/stage_providers.rs | 302 |
| bootstrap-stages/stage-knowledge.ts | 358 | bootstrap_stages/stage_knowledge/{mod,vaults}.rs | 652 |
| bootstrap-stages/stage-goals.ts | 234 | bootstrap_stages/stage_goals.rs | 363 |
| bootstrap-stages/stage-supervisor.ts | 312 | bootstrap_stages/stage_supervisor.rs | 380 |

Beside them: `file_watch_backend.rs` (the production `FileWatchBackend` of the daemon's file
watcher, left to this unit by W9-DMN1), and two private helpers, `promise.rs` (start now, read
later) and `app_error.rs`.

## Lower crates, additive

- `sb-contracts`: `core/bootstrap_disposables.rs`, the services the boot wiring disposes.
- `sb-toolset`: re-exports `DaemonStatusSource`, `DegradedSink`, `IdentityStateSource`,
  `ToolRegistryOptions`, `is_dotnet_cli_available` from `tool_registry`.
- `sb-web`: `channels/web/channel/hub_member.rs`, `HubMember` for `WebChannel`.
  `set_build_status_provider` downcasts to `BuildStatusProvider`, so that is what a caller passes.
- `sb-agent` and `sb-orchestrate`: two test-only doors (`planning_provider_for_tests`,
  `sub_agent_providers_for_tests`) behind `test-hooks`; `sb-orchestrate` gains that feature.
- `sb-retrieval`: `NativeBackend::following`, the native watcher with `chokidar`'s default
  `followSymlinks` and with `depth: 0`. The vault's watcher keeps its own.
- `sb-contracts`, `sb-memory`: `IMemoryManager::get_stats_view` (with a default), the whole
  object `getStats()` answers. AgentDB's has more members than `MemoryStats`.

## Lower crates, not additive: porting errors found by the check

Both change a public signature.

- `sb-web` (W10-WEB3): the dashboard server's `get_memory_stats` hands on the whole statistics
  object instead of two figures, which dropped the other members. Test: the statistics case of
  `sb-app/tests/w10_boot1_check_boot.rs`. `sb-web/tests/w10_web3_held_out.rs` follows the type.
- `sb-providers`: `FormatRefused` and `note_response_format_refused` return a `Result`, so a
  roster that cannot be written breaks the provider's call, as in the original. Tests:
  `sb-providers/tests/w3_prv4_probe_test.rs` and the roster case of `w10_boot1_check_boot.rs`.
  `sb-providers/tests/replay.rs` follows the type.

`ChannelHost` (this crate) takes `hub_owners`; the product passes `OwnerStoreOption::Default`.

Merged into the base for this unit: `claude/dashboard-server-rust-port-3ua5o3` (W10-WEB3) and
`claude/background-executor-rust-itv1so` (W8-TSK2). Changes to W10-WEB3 are named above.

## Left out

- W10-19: the `frameworkSync` option, `createChecklistTrigger`, `flattenConfig`,
  `createProviderAssigner`, and the empty-list check in `runtime-unity-project.ts`. Proof run
  again: `frameworkSync` has one hit in `src/config`, its type; the three factory names have
  their types and the `??` fallbacks only.
- W10-21: `_resetWeakIdentityLog`. The "logs once" behaviour is tested in a binary of its own.
- W10-24: the task planner and error-recovery engine of the learning result.

## Choices a reader should know

- `verify_embedding_provider_connection` hands the transient check the message only, which is all
  the original's check reads.
- A cached embedding provider's model is read from its name after the first `:`.
- The supervisor stage asks the primary provider's capabilities where the original does, but the
  port's `DecompositionContext` has no context window to put it in.
- `onDegraded` cannot throw.
- W10-31 (owner list): the plugin count is never filled; `get_plugins_stats: None` is marked in
  `stage_knowledge/mod.rs`.
- A configuration naming Teams is refused at channel start: the channel is not ported.

## Await points

- `initialize_ai_provider`: each preflight (configured, additional, detected chain), the health
  check, then the model catalog's creation. The catalog refresh is started and not awaited.
- `resolve_and_cache_embeddings`: resolving, then the cache's `initialize`.
- `initialize_memory`: the store's `initialize` and finalization; on failure its `shutdown`, then
  file memory. Legacy migration and hash re-embedding are started and not awaited.
- `trigger_legacy_migration`: the migration. `initialize_file_memory`: opening the store.
- `index_framework_docs`: the pipeline's `initialize`, then each package.
- `initialize_channel`: each member of a list; for Slack and Teams one tick for the original's
  `import`. `initialize_dashboard`: the server's `start`.
- `initialize_provider_runtime_stage`: embeddings, verification, then provider, memory and
  channel started in that order and awaited together; on failure memory's shutdown, then the
  channel's disconnect.
- `initialize_knowledge_stage`: retrieval, then learning.
- `initialize_ops_monitoring_stage`: the dashboard; for each enabled listener one tick for the
  original's `import`, then its `start`; on failure the stop of all started, together.
- `initialize_tool_registry_stage`: the registry's creation and initialization.
- `initialize_tool_chain_stage`: the chain manager's start, then one tick.
- `init_vaults_from_bootstrap`: root discovery. `index_in_background` (started): `init`, then
  `afterInit`, or one tick without it.
- `initialize_goal_context_stage`, `initialize_supervisor_stage`, `start_model_selection`, the
  framework, self and Obsidian vault functions: none, as in the original.

## Tests

`fixtures/sb-app/W10-BOOT1/ported-tests.txt` lists every original case. `boot.json` there holds
cases recorded from the original by `record.ts`, replayed by `tests/w10_boot1_replay.rs`.
`check.json` holds more, recorded by `record-check.ts`: links under the file watcher, the turns
of the stages' disposals, process tables, memory statistics and a roster that cannot be written.
`tests/w10_boot1_check_links.rs` and `tests/w10_boot1_check_boot.rs` replay it.
The "reads each seat's own model" free-seats case, left by W8-SUP1, is ported here.

## Repaired after merging the base

`feat/rust-next` at f89ce76c did not pass clippy: two cases in
`sb-tasks/tests/ported_executor_main_{recovery,routing}.rs` ignored the `Result` that
`OnGoalDecomposed` returns. The base has since fixed both, and the two lines here now read as its
fix does, so that they merge without a conflict.

## Gates

Linux, Node 26.15.0, on the branch with `feat/rust-next` at f89ce76c merged in. The base moved on
while they ran and was not merged again.

- The four shards ran on commit 77756888. After them came only the two `sb-tasks` test lines
  above, the removal of an unused `sb-verify` dependency from `sb-app`, and `load_here` in the link
  test. Those were checked with fmt, workspace clippy, `cargo test -p sb-app` (653 passed) and the
  two `sb-tasks` test programs, not with the shards.
- `xtask fix-guarded` over this branch flags 82e9f209 (a `fix(rust)` commit holding the recorder
  `record-check.ts` and no vitest test). Rewording it needs a rewrite of pushed history, which was
  not done.
- `cargo fmt --check` and `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `ci/shard.py 0..3 4`: 4127, 4237, 4091 and 4158 tests passed, none failed for good.
  `sb-app`'s `front_door` failed once beside others ("Text file busy") and passed alone.
- `src/tests/provider-key-literals.test.ts`: 3 passed.
- `record.ts` and `record-check.ts` re-recorded under heavy load: identical to the fixtures.

## Gate notes

`xtask`'s `fix_guarded_rewrite_test` needs git 2.44 or later (`git rebase --autosquash` without
`-i`). It fails on git 2.43 and passes on 2.48.1.

## Not done, and limits of the tests

- A linked file changed through another hard link is not noticed.
- Nothing was run on macOS; the link-following code for kqueue has not been exercised.
- The `check.json` case ending "a link to the folder it is in" depends on the system and runs on
  Linux only. The polling test has a 150 s bound.
- A 5 ms delay before a notified folder is read stands in for `chokidar`'s several turns, so a
  new file is reported as added, not changed. The link test fails without it.

## Wiring left to the unit that writes the bootstrap

Nothing here is wired into the binary. It has to:

- pass `NativeFileWatchBackend` to the daemon's `FileWatchTrigger`;
- give the notification router the channel's name, give the guardian a `TaskControl` that reaches
  the task manager, and unsubscribe the guardian before `stop()` (W9-DMN2);
- wire the deployment stage of the daemon start (W9-DMN4).

The last two are built by `bootstrap.ts` and the daemon stage, which are not files of this unit.

- End: Thu Dec 31 03:40:31 UTC 2026

## Follow-up

Two differences listed earlier are gone, and are no longer under "Not done".

- Memory statistics that throw now reach the caller: `/api/memory`, `/api/metrics` and
  `/api/tools` answer 500, and the WebSocket server's metrics interval raises
  `uncaughtException` and goes on. `sb-web`'s `websocket_server::GetMemoryStats` returns a
  `Result` (a change of a public signature; the `sb-web` tests that build it follow). Tests:
  `a_memory_that_cannot_count_itself_fails_the_dashboard_s_requests` in
  `sb-app/tests/w10_boot1_check_boot.rs`, committed failing first, and
  `memory_statistics_that_throw_in_the_metrics_interval_are_uncaught` in
  `sb-web/tests/w10_web4_ported.rs`, which fails when the error is dropped.
- When polling, paths with a binary extension, folders included, are looked at every 300 ms and
  the rest every `interval` (100, or `CHOKIDAR_INTERVAL`). Nothing in the port needed 100 for
  them. In `sb-retrieval`: `vault/watcher/binary_paths.rs` (the original's list) and two timers in
  `NativeBackend::following`. Test: `sb-retrieval/tests/w10_boot1_binary_poll.rs`, on virtual
  time, committed failing first.

Left as they are:

- A linked file changed through another hard link is not noticed.
- The 5 ms delay before a notified folder is read.

Seen and not changed: the vault's watcher (`NativeBackend::new`, not a file of this unit) still
polls binary files at its own poll interval, where `chokidar` there uses 300 ms as well.

Checks: `cargo fmt --check` and workspace clippy with `--all-targets` clean; `cargo test` of
`sb-app` (654 passed), `sb-web` (1106) and `sb-retrieval` (802); the key test (3 passed). The four
shards were not run again.

Follow-up end: Thu Dec 31 04:01:25 UTC 2026
