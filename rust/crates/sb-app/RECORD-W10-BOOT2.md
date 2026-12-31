# W10-BOOT2: composition root

- Start: Thu Dec 31 03:03:30 UTC 2026

**The unit is not finished. `bootstrap` itself is not ported, so the application does not
build and start in Rust yet.** There is no End line.

## Ported

| Source | Rust (`src/core/`) | Lines |
| --- | --- | --- |
| `bootstrap-wiring.ts` | `bootstrap_wiring.rs`, `bootstrap_wiring/` | 925 |
| `shutdown-handlers.ts` | `shutdown_handlers.rs`, `shutdown_handlers/` | 480 |
| `bootstrap.ts`: auth, RAG and learning initializers | `bootstrap/initializers.rs` | 470 |
| `bootstrap.ts`: `createSupervisorExecuteNodeBridge` | `bootstrap/node_bridge.rs` | 616 |
| `bootstrap.ts`: `initializeWorkspaceRuntime` | `bootstrap/workspace_runtime.rs` | 192 |
| new: `IOrchestrator` over the product orchestrator | `bootstrap/host_orchestrator.rs` | 51 |

W10-33: the message handler has one implementation, with the routing step passed in.

## Not done

- `bootstrapImpl` (`bootstrap.ts` 569-2544), all five compose ranges, `bootstrap`,
  `BootstrapOptions` and `BootstrapResult`. With it: the product values of the stage
  dependencies, `TaskOrchestrator` for the product orchestrator, the orchestrator's
  construction, the W9-DMN3 wiring, the project history recorder, the usage ledger at boot,
  the bundled-tools loader, the file-watch adapter, the consolidation service of the daemon
  context, the W10-22 placeholder store.
- No start path routes `start` to Rust.
- No recordings under `rust/fixtures/sb-app/W10-BOOT2/`, so nothing above was compared with a
  run of the original. No held-out inputs, no independent checker.
- Cases: `ported-tests.txt` lists what is ported and what is left. The leftovers that earlier
  units assigned to the start-up units are not closed.
- `HostOrchestrator` compiles and no test runs it.
- `hooks.enable()` (see below) has no test: the hooks expose no way to read the flag.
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
`BootstrapDisposables::teardown`: each disposer in turn.
`create_shutdown_handler`: the steps in the original's order, raced against 60 s.
`setup_shutdown_handlers`: the shutdown step, then the after step.
`wire_message_handler`'s handler: transcription, pre-route (multi-agent), routing.

## Changes outside this unit

- Merged `claude/rust-port-boot-stages-ieh9mi` and `claude/boot-stages-ii-rust-port-c82kpm`.
  Conflicts in `sb-tasks/tests/ported_executor_main_{recovery,routing}.rs` (kept the
  `feat/rust-next` side) and `sb-app/Cargo.toml` (kept the added dev-dependencies).
- `sb-app/Cargo.toml`: `sb-speech` and `sb-nodehost` are dependencies.

## Known on this machine

git is 2.43: `xtask --test fix_guarded_rewrite_test` (3 tests) and
`src/tests/fix-guarded.test.ts` (3 of 20) fail for that reason.
