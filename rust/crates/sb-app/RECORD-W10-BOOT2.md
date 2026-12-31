# W10-BOOT2: composition root

- Start: Thu Dec 31 03:03:30 UTC 2026

**The unit is not finished. `bootstrap` is written and compiles, but nothing builds the platform
objects it takes (`compose/host.rs`, `BootHost`), no start path calls it and no test runs it.
The application does not start in Rust yet.** There is no End line.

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

| `bootstrap.ts` | Rust (`src/core/`) |
| --- | --- |
| `bootstrap`, its teardown, options and result | `bootstrap.rs` |
| lines 569-905 | `bootstrap/compose/providers.rs` |
| 906-1262 | `compose/vaults.rs`; `compose/placeholder_store.rs` (W10-22) |
| 1263-1560 | `compose/tools.rs`, `compose/intelligence.rs` |
| 1561-1923 | `compose/agents.rs`, `compose/tasks.rs` |
| 1924-2105 | `compose/daemon.rs` |
| 2110-2545 | `compose/runtime.rs` |
| new adapters | `bootstrap/host_orchestrator.rs`, `bootstrap/task_feed.rs` |

## Not done

Production platform objects the composition needs and no crate provides. Earlier records leave
some of them to a later unit:

- `ToolModuleImporter` (W7-EXT1, W7-EXT2): no skill's tools load, bundled or installed. An
  installed skill is JavaScript, and the Node helper's plugin import does not hand out tools.
- `RegistryFetch` (W7-EXT1), and the web-search skill's `ResponseReading` and `PlainFetch`.
- `WatchFactory` and its `PackageWatcher` (framework sync).
- `ProcessSignals` (CLI channel).
- `SttModules` (local speech-to-text imports two npm packages).
- A constructor of `BootHost` from the environment and the configuration.

Then:

- `record.ts` and `boot-cli.json` record one CLI boot and shutdown of the original. No Rust
  test reads them, so nothing was compared. Not recorded: a chat message, a failure in the
  middle of boot, the other channels, the daemon.
- No held-out inputs and no independent checker.
- Cases: `ported-tests.txt`. Leftovers that earlier units assigned to the start-up units are
  not closed.
- No test: `hooks.enable()` in `initialize_learning`, the delegated-task orchestrator lookup of
  `compose/daemon.rs`, `ManagerFeed`, a second `close_shared`.
- Windows: the IPC channel of the shutdown handlers does nothing there, and signal behaviour
  is not run.
- The four-part test run and the workspace clippy were last run before the later ranges.

## Left out

- W10-06, the DI container. `grep -rnE "container\.(resolve|get)\b|\.container\b" src
  --include=*.ts | grep -v "test\|di-container.ts"` was run again and prints nothing: no
  production code reads a registered service.
- W10-24, the task planner and error-recovery engine of `initializeLearning`.
  `grep -rnE "learningResult\.(taskPlanner|errorRecovery)" src` finds nothing. The engine's
  `enableLearning` also turned the error-learning hooks on; that call is kept.
- W10-19, proofs run again. `grep -rn "frameworkSync" src/config`: one hit, the type.
  `grep -rnw "createChecklistTrigger\|flattenConfig\|createProviderAssigner" src`: their types and
  the calls with a `??` fallback only. `sed -n 131,140p src/core/runtime-unity-project.ts`: the
  empty-list check.
- W10-21, proofs run again. `grep -rnw "getChannel\|getRestartCount\|formatMetricsJson\|_resetWeakIdentityLog"
  src`: each definition, the tests of three of them and one README line; no production caller.
  `grep -rn "channels/web/index" src` and `grep -rn "workspace/diff" web-portal/src`: nothing.

## Await points

`initialize_rag`: one yield in the dimension-mismatch branch (`await import`), the pipeline's
`initialize`. Indexing is started and not awaited.
`initialize_learning`: one yield before the intervention engine.
`create_supervisor_execute_node_bridge`: the worker run.
`initialize_workspace_runtime`: none.
`start_framework_sync`: detached; the module import, then `boot_sync`.
The `compose_*` functions: placed by reading the original, not checked against a recording.
Dynamic imports are a yield each.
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
- `sb-records`: `TaskCheckpointStore::close_shared`, additive, for the same reason.
- `sb-app/src/core/bootstrap_stages` (BOOT3): `TaskRuntimeStageResult::campaign`.
- `sb-web`, not additive: the dashboard holds the identity manager as
  `Rc<RefCell<IdentityStateManager>>`, the one the boot changes (one test helper follows).
  Additive: `DaemonContext` is `Clone`; `DashboardServer::has_identity_manager`.

## The composition against the original: what was settled

- The sanitization count is shared with every thread: `MetricsCollector::sanitized_counter`
  (sb-records, additive). Test: `w10_boot2_sanitized.rs`.
- No counterpart for these warnings, which the original cannot reach: DocRAG set-up (only
  constructors inside the `try`), DocRAG indexing (`indexFrameworkDocs` settles each package
  itself), the note-writer wiring (a constructor and a setter), MCP server loading
  (`connectMcpServers` is `allSettled`; each tool registration keeps its own warning) and the
  delegation tier derivation (two pure calls).
- The task owner resolver and the monitor broadcast are chosen by channel name. Only the web
  channel and the hub have `setTaskOwnerResolver` and `broadcastRaw`, and the condition
  (`web`, or several channels) selects exactly those two.
- "daemon event bus missing" guards an `Option` the daemon mode always fills: unreachable.
- Order of concurrent lines: the provider's start against the memory's, and the vaults'
  opening and indexing against the boot, interleave differently. `w10_boot2_boot.rs` compares
  each such strand apart from the boot's own order. After a mid-boot failure the original's
  detached framework knowledge sync had finished before the teardown; here it is still running
  and warns "Framework knowledge sync failed".

## What the boot comparison leaves out

`STRADA_VAULT_SELF_ENABLED=false` on both sides. The Rust host's install root is a folder
holding only `package.json`, so the framework vault of this system's own tree does not index
the checkout (minutes in a debug build). Skill modules are stood in for by modules with no
tools (W10-NODE1). The fetch of every host is answered by the sink.

## Known on this machine

git is 2.43: `xtask --test fix_guarded_rewrite_test` (3 tests) and
`src/tests/fix-guarded.test.ts` (3 of 20) fail for that reason.
