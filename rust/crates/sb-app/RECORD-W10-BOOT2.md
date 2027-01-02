# W10-BOOT2: composition root

- Start: Thu Dec 31 03:03:30 UTC 2026

`bootstrap` runs over the platform objects of `compose/product` (`product_host`):
`w10_boot2_boot.rs` boots it, sends a message and shuts it down. No start path outside the
tests calls it yet.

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

Lines: the originals 2806, 639, 145 and 274 (`di-container.ts`, left out). Rust: `bootstrap_wiring` 925, `shutdown_handlers` 485, `bootstrap.rs` and `bootstrap/` 6633, of which `compose/product/` 430; this unit's tests 8964.

## The composition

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
| `product_host`, the platform objects | `bootstrap/compose/product/`, `compose/host.rs` |

## Not done

- `get_framework_knowledge`: a `buildFrameworkKnowledgeSection()` that throws (the knowledge
  database failing to read) reaches the planning call in the original; here the section is
  absent. The change that closes it: `sb_goals`' `Section` has to be able to fail. That is not
  additive.
- No start path calls `bootstrap`.
- The boot recordings cover the CLI, the daemon, the daemon with agents and delegation, and a
  mid-boot failure. Other channels: only in the check below, whose inputs are not kept.
- Cases: `ported-tests.txt`. Every row is mapped to a Rust test or says why it is left out
  (the DI container's, one that checks the TypeScript test's own fixture, the dropped
  `setTierRouter` assertion, and cases other units deferred that are not the composition
  root's). Where the original case itself reads the TypeScript source, its Rust test reads the
  Rust source (`w10_boot2_source_wiring.rs`, one test of `w10_itg1_bootstrap_stages_report.rs`). W12-APP2
  removed the `w10_boot2_stages*.rs` files: their cases are the `w10_itg1_bootstrap_stages_*.rs` ones.
- No test: `hooks.enable()` in `initialize_learning`, the delegated-task orchestrator lookup of
  `compose/daemon.rs`, `ManagerFeed`, a second `close_shared`, the turn count of the skill load.
- Windows: the IPC channel of the shutdown handlers does nothing there; the signal and
  job-object proof waits for a Windows machine.

## Left out

- W10-06, the DI container. `grep -rnE "container\.(resolve|get)\b|\.container\b" src
  --include=*.ts | grep -v "test\|di-container.ts"` was run again and prints nothing: no
  production code reads a registered service.
- W10-24, the task planner and error-recovery engine of `initializeLearning`.
  `grep -rnE "learningResult\.(taskPlanner|errorRecovery)" src` finds nothing. The engine's
  `enableLearning` also turned the error-learning hooks on; that call is kept.
- `config.rag.docRag.enabled`: `grep -rn "docRag" src/config` finds the type only, so no
  configuration sets it. DocRAG is on whenever RAG is.
- W10-19, proofs run again. `grep -rn "frameworkSync" src/config`: one hit, the type.
  `grep -rnw "createChecklistTrigger\|flattenConfig\|createProviderAssigner" src`: their types and
  the calls with a `??` fallback only. `sed -n 131,140p src/core/runtime-unity-project.ts`: the
  empty-list check.
- W10-21, proofs run again. `grep -rnw "getChannel\|getRestartCount\|formatMetricsJson\|_resetWeakIdentityLog"
  src`: each definition, the tests of three of them and one README line; no production caller.
  `grep -rn "channels/web/index" src` and `grep -rn "workspace/diff" web-portal/src`: nothing.

## Await points

`bootstrap.ts` line numbers in brackets. Verified by listing every `.await` and `yield_now` of
these functions and every `await` of `bootstrapImpl`, and pairing them by reading. Turn counts
in a running test (`w10_boot2_project_vault.rs`) cover two places only: `compose_vaults` with
the vaults off and no project (12), and the session and intelligence stages of
`compose_run_dependencies`. The rest is not checked against a recording. A dynamic import is a
yield; an `await` of an async function is one turn after its end.

- `bootstrap`: `compose_all` and the turn of `return await` (562); the teardown (564).
  `compose_all` awaits the `compose_*` functions directly: they are one function there.
- `compose_providers`: provider runtime stage (738); knowledge stage (782); [RAG] the DocRAG
  import (815); ops monitoring stage (859). The framework sync is started, not awaited.
- `start_framework_sync` (detached): the module import (669); `boot_sync` (690). The watcher
  start (717) is left out with its option (W10-19).
- `compose_vaults`: the registry import (937); [no embedder] the `path` import (946) and the
  fallback's `initialize` (950); in `build_vaults`, the Unity vault import (1009); [vaults on]
  import (1036) and discovery (1037); self vault (1053, 1060, 1061); Obsidian (1073, 1074);
  `register_project`, the path-policy import (1096) and [not covered] `basename` (1105),
  `create` (1108), the stage import (1118); framework vaults (1148, 1149, 1155, 1166);
  `register_knowledge` [project] (1192, 1193, 1195, 1196, 1204); [knowledge vault] the writer
  import (1285).
- `compose_tools`: tool registry stage (1294); the skill manager import (1313); `load_all`
  (1355); `connect_external_servers` [servers] the import (1369), the connections (1370).
- `compose_run_dependencies`: session runtime stage (1411); runtime intelligence stage (1425).
- `compose_orchestrator`: tool chain stage (1642).
- `compose_tasks`: task runtime stage (1669); `open_checkpoints`, two imports (1726, 1727);
  [note writer] its import (1838). The checkpoint lookup (1753) is the handler's, not the boot's.
- `compose_daemon` (daemon only): `start_agent_core`, five imports (1916, 1917, 1918, 1920,
  1921); multi-agent stage (2012); [delegation with model intelligence] two imports (2066,
  2067); consolidation stage (2114); deployment stage (2127).
- `compose_runtime`: finalization stage (2376). The post-setup handler awaits its delay and
  delivery (2318, 2322) when a channel calls it.
- Disposers await when the teardown runs them, not during the boot.

Outside `compose_*`: `initialize_rag` has one yield in the dimension-mismatch branch and the
pipeline's `initialize` (indexing is started, not awaited); `initialize_learning` one yield
before the intervention engine; `create_supervisor_execute_node_bridge` the worker run;
`initialize_workspace_runtime` none; `BootstrapDisposables::teardown` each disposer in turn;
`create_shutdown_handler` the steps in the original's order, raced against 60 s;
`setup_shutdown_handlers` the shutdown step, then the after step; `wire_message_handler`'s
handler transcription, pre-route (multi-agent), routing.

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
- `sb-tasks`, additive, test builds only: `CampaignStatusSource::layer_for_tests`; the
  `test-hooks` feature of `sb-app` turns that of `sb-tasks` on.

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
  each such strand apart from the boot's own order. The teardown of a failed boot does not wait
  for the detached framework knowledge sync: one still running then warns "Framework knowledge
  sync failed". The failure test leaves its lines out.

## What the boot comparison leaves out

`STRADA_VAULT_SELF_ENABLED=false` on both sides. The Rust host's install root is a folder
holding only `package.json`, so the framework vault of this system's own tree does not index
the checkout (minutes in a debug build). The fetch of every host is answered by the sink.

## The independent check

The original and `product_host` were booted side by side, each in its own temporary home with a
local sink for every host. Compared: each log line with its fields, the boot report, the
terminal's text, the requests to the provider and the bodies of the chat ones, every answer of
some 40 dashboard routes, the WebSocket frames, the files left behind and the rows of the
databases.

Differences that stay, none of them this unit's:

- The `canvas:save` and `code:request_file` warnings of the web channel: W10-11 left them out.
- `/metrics`: the `nodejs_*` series and the heap and memory values of `strada_memory_usage_bytes`.
- After the shutdown the original leaves `web-identities.db-wal` and `web-identities.db-shm`
  behind; the check's Rust child does not.
- A failed boot aborts a model probe on its way: how far the request got depends on the moment.

- Channels: CLI, web, web with CLI, web with Telegram up to the connection (made to fail there).
- Settings: the three legal flag sets; daemon on and off; agents and delegation on and off; dashboard, WebSocket dashboard
  and Prometheus on, with and without a token; nearly every optional part on, nearly every one
  off; RAG over a project with a framework package and a store of other dimensions; an MCP
  server, one that does not start, a plugin; the post-setup greeting; heartbeat triggers, a
  file-watch firing and a webhook; `STRADA_HOME`, `MEMORY_DB_PATH` and the working folder each
  somewhere else.
- Failures: a folder in place of each of seven databases, an unknown flag set, a retired one, an unknown
  channel, the before-connect step; a provider that refuses, answers 500, answers nothing, or
  is still answering at the shutdown. The shutdown was called three times.

Repaired, each with a test that fails without it:

- The web channel looked for the maintenance lock in `~/.strada`, not under `STRADA_HOME`: a
  lock in the folder not in use stopped the boot (`w10_boot2_host.rs`).
- "Delegation tier unresolved" carried `spec: null`; the original's line has no such key
  (`w10_boot2_boot.rs`, `boot-delegation.json`).
- The boot recordings and their test cloned the framework packages from GitHub. `fake-git.sh`
  answers the clone with an invented package; the recordings were made again, with `.strada` and
  `.strada-memory` removed from the repository root before each. The sync no longer ends last,
  so its lines are compared as a strand of their own: both, in order.

Repaired later, found by reading and by a logging `git` rather than by the side-by-side boot:

- Other tests cloned too (`w10_boot2_project_vault.rs`), and the updater of the boot tests ran
  `git fetch` in the checkout. The fake now answers these, and `stash`, `reset` and `merge`, so
  an update the updater queues cannot change the checkout; both test files use it. Checked with
  a logging `git` on `PATH` and under `strace`.
- Speech, the updater and Slack read the process environment, not the launcher's. Test:
  `w10_boot2_host.rs`; it covers what the platform objects hand on.
- The vault range took one turn more than the original's inline code. Test: the turn count in
  `w10_boot2_project_vault.rs`.
- The session and intelligence stages took one turn less each. Test: the same file.
- The skill load was awaited through a second task, one turn more. No test of its own.

The recordings were made once more after the fake learned `fetch`, and not committed: they
differ from the committed ones in the order of concurrent lines and one chunker warning, and
`w10_boot2_boot.rs` passed against them as it does against the committed ones.

Found and left: `compose/product/watch.rs` is built and handed to the sync pipeline, but nothing
asks it to watch: W10-19 took out the one call. `FrameworkSyncPipeline::new` (sb-codeintel) requires a watcher, so taking it out
changes that crate's signature.

Not compared: Telegram, Discord, Slack and Teams once connected; the
updater's work; a deployment; Windows and macOS.

## Known on this machine

git is 2.43: `xtask --test fix_guarded_rewrite_test` (3 tests) and
`src/tests/fix-guarded.test.ts` (3 of 20) fail for that reason.

## Differences left, found by reading

- Not reachable: a failing MCP `close()` (the original's catches its own), a throwing
  `registerVaultRegistry` (nothing to subscribe before the WebSocket server is set), and an
  agent without an orchestrator of its own.

## Gates

Tested base: `origin/feat/rust-next` at 96f0889c, merged. Node 26.15.0; `claude`, `codex` and
`gh` faked first on `PATH`; no incremental builds or debug info.

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`: pass.
- `python3 ci/shard.py 0 4` to `3 4`: 3860, 4602, 4177 and 4866 tests passed. Failed: the three
  of `xtask --test fix_guarded_rewrite_test` (git, above), and two of `sb-campaign --lib`
  because the run's `TMPDIR` had a long digit run in it, which their path mask takes for a
  commit id. `cargo test -p sb-campaign` with the default `TMPDIR`: all pass.
- `npx vitest run src/tests/provider-key-literals.test.ts`: 3 of 3.
- `cargo test -p sb-app` under a CPU load of three busy loops per core: one failure,
  `w10_boot1_check_links::links_are_followed_as_the_original_s_trigger_follows_them` (another
  unit's file watch test), which passes without the load. `w10_boot2_boot` under the load: 5 of 5.
- After the last changes: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and
  `cargo check -p sb-app -p sb-tasks` pass; `cargo test -p sb-app -p sb-tasks`: 1459 passed, none
  failed; the key-literal test 3 of 3. The shards above were not run again. The two turn-count
  tests passed 20 times out of 20 under three busy loops per core. Under `strace`, with the
  proxy variables unset, no `w10_boot*` binary ran a real `git` `clone`, `fetch`, `pull`,
  `push` or `ls-remote`, or connected to an address other than loopback.
- The shards ran at 59ac3a97. Of the crates, only `sb-app` and test-only code of `sb-tasks`
  changed after it.
- The four boot recordings were made again with the final `fake-git.sh`: only the order of
  concurrent lines differs, and the chunker's cap warning (from the checkout the original
  indexes; the test leaves that line out). `w10_boot2_boot`, 5 of 5. Under three busy loops per
  core: it, `w10_boot2_stages_runtime`, `w10_boot2_project_vault` and the library tests pass.
- The updater takes its root from the module folder, as `import.meta.url` gives it, so a boot
  with updates on asks `git` in the checkout; the fake answers it.

- End: Thu Dec 31 17:04:18 UTC 2026
