# W10-BOOT2: composition root

- Start: Thu Dec 31 03:03:30 UTC 2026

**The unit is not finished. `bootstrap` itself is not ported, so the application does not
build and start in Rust yet.** There is no End line.

## Ported and tested

| Source | Rust (`src/core/`) |
| --- | --- |
| `bootstrap-wiring.ts` | `bootstrap_wiring.rs`, `bootstrap_wiring/` |
| `shutdown-handlers.ts` | `shutdown_handlers.rs`, `shutdown_handlers/` |
| `bootstrap.ts`: auth, RAG and learning initializers | `bootstrap/initializers.rs` |
| `bootstrap.ts`: `createSupervisorExecuteNodeBridge` | `bootstrap/node_bridge.rs` |
| `bootstrap.ts`: `initializeWorkspaceRuntime` | `bootstrap/workspace_runtime.rs` |
| `bootstrap.ts`: framework sync and prompt generator wiring | `bootstrap/framework_sync.rs` |

W10-33: the message handler has one implementation, with the routing step passed in.

## Ported, compiles, no test runs it

| `bootstrap.ts` lines | Rust (`src/core/bootstrap/`) |
| --- | --- |
| 569-905 | `compose/providers.rs` |
| 906-1193 | `compose/vaults.rs`; `compose/placeholder_store.rs` (W10-22) |
| 1195-1560 | `compose/tools.rs` |
| new: `IOrchestrator` over the product orchestrator | `host_orchestrator.rs` |

In the third range the dependency record for the orchestrators (`sharedOrchestratorDeps`) is
only begun: `with_skills` fills its two skill fields. The calls between the goal context and
the flag set (session runtime, runtime intelligence, supervisor stages) are not composed.

`compose/host.rs` (`BootHost`) is what the composition takes from the process. Nothing builds
a product value of it.

## Not done

- `bootstrap.ts` lines 1220-1560 as far as named above, and 1561-2544: the orchestrator,
  checkpoints, command handler, daemon stores, budgets, daemon, Agent Core (W9-DMN3),
  notifications, multi-agent, consolidation, deployment, message pipeline, web, shutdown.
  With them: the project history recorder, the usage ledger at boot, the bundled-tools
  loader, `TaskOrchestrator` for the product orchestrator.
- `bootstrap`, `BootstrapOptions`, `BootstrapResult`. The application does not start in Rust,
  and no start path routes `start` to Rust.
- W10-BOOT1's wirings: the file-watch backend (`NativeFileWatchBackend` implements the
  daemon trigger's trait, so it goes to `FileWatchTrigger`; the vaults take their own
  watcher), the router's channel name, the guardian's task control and unsubscribe, the
  deployment stage. All four sit in the unported daemon range. The framework handoff case is
  closed.
- `record.ts` and `boot-cli.json` record one CLI boot and shutdown of the original. No Rust
  test reads them, so nothing was compared. Not recorded: a chat message, a failure in the
  middle of boot, the other channels, the daemon.
- No held-out inputs and no independent checker.
- Cases: `ported-tests.txt`. Leftovers that earlier units assigned to the start-up units are
  not closed.
- `hooks.enable()` in `initialize_learning` has no test.
- Windows: the IPC channel of the shutdown handlers does nothing there, and signal behaviour
  is not run.

## Left out

- W10-06, the DI container. `grep -rnE "container\.(resolve|get)\b|\.container\b" src
  --include=*.ts | grep -v "test\|di-container.ts"` reads no registered service.
- W10-24, the task planner and error-recovery engine of `initializeLearning`.
  `grep -rnE "learningResult\.(taskPlanner|errorRecovery)" src` finds nothing. The engine's
  `enableLearning` also turned the error-learning hooks on; that call is kept.
- W10-19 (`watchEnabled` branch) and W10-21 belong to the unported ranges. Leaving out the
  watcher branch will remove one await, to be named then.

## Await points

`initialize_rag`: one yield in the dimension-mismatch branch (`await import`), the pipeline's
`initialize`. Indexing is started and not awaited.
`initialize_learning`: one yield before the intervention engine.
`create_supervisor_execute_node_bridge`: the worker run.
`initialize_workspace_runtime`: none.
`start_framework_sync`: detached; the module import, then `boot_sync`.
`compose_providers`, `compose_vaults`, `compose_tools`: the original's awaits, one for one by
reading; see the last section.
`BootstrapDisposables::teardown`: each disposer in turn.
`create_shutdown_handler`: the steps in the original's order, raced against 60 s.
`setup_shutdown_handlers`: the shutdown step, then the after step.
`wire_message_handler`'s handler: transcription, pre-route (multi-agent), routing.

## Changes outside this unit

- Merged `claude/rust-port-boot-stages-ieh9mi` and `claude/boot-stages-ii-rust-port-c82kpm`.
  Conflicts in `sb-tasks/tests/ported_executor_main_{recovery,routing}.rs` (kept the
  `feat/rust-next` side) and `sb-app/Cargo.toml` (kept the added dev-dependencies).
- `sb-app/Cargo.toml`: `sb-speech` and `sb-nodehost` are dependencies; `sb-verify` is put
  back, which W10-BOOT1 had dropped as unused.
- `sb-retrieval`: `NativeBackend::new`, the vaults' watcher, polls binary paths every 300 ms
  as chokidar does (`tests/w10_boot2_vault_binary_poll.rs` failed before the change).
- `sb-app/tests/w10_boot3_stage_model_choice.rs`: the statistics callback answers a `Result`
  now; the test follows the new signature.
- `StdConsole` of the shutdown handlers writes through `sb_log::patient`.
- `sb-devtools`: `NODE_CHANNEL_FD` is added to the environment audit's Rust-only names; the
  shutdown handlers read it, and the audit's own case failed without the entry.
- `sb-goals`: `GoalStorage::close_shared`, additive, for a holder that shares the storage.

## Differences in the composition ranges, to settle before they run

- The sanitization counter is reached through a thread local, so a redaction on another
  thread is not counted.
- The DocRAG wrapper has no `try`: its Rust constructors cannot fail.
- The await points of the composition ranges were placed by reading and are not checked
  against a recording.

## Known on this machine

git is 2.43: `xtask --test fix_guarded_rewrite_test` (3 tests) and
`src/tests/fix-guarded.test.ts` (3 of 20) fail for that reason.
