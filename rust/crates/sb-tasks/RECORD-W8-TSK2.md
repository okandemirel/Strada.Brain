- Start: Wed Dec 30 18:04:02 UTC 2026

# W8-TSK2: the background executor

## Files

`src/tasks/background-executor.ts`, 3366 lines, is `sb_tasks::tasks::background_executor`:

| file | lines | what |
| --- | ---: | --- |
| scheduler.rs | 672 | the queue and its slots, the inactivity watchdog, timers, shutdown |
| task_run.rs | 1436 | one run from admission to result, lease publication |
| lease_publication.rs | 17 | the integration branches that exist before a run |
| branch_integration.rs | 288 | post-delivery branch integration |
| run_budget.rs | 193 | reservation, usage recording, the budget wall |
| goal_projection.rs | 484 | progress, narrative, monitor, canvas and goal events |
| supervision.rs | 253 | watchdog aborts, the lost-workspace and stuck-task reapers |
| mission_recovery.rs, lineage.rs | 972, 181 | replay, replan, keep-alive, re-arm after a restart |
| ports.rs | 362 | the collaborators as traits, and the ported types behind each |
| log.rs | 65 | the local logger getter |
| mod.rs | 32 | module lines |
| test_hooks.rs | 131 | tests only |

Changes to lower crates, additive only:

- `sb-contracts`, `IOrchestrator::supervisor_admission`: a provided method that answers `None`.
  A host with `evaluateSupervisorAdmission` returns `admission_hook(..)`.
- `sb-rt`, `AbortSignal::ptr_eq`.

`sb-tasks` has a `test-hooks` feature, on only for its own tests: what the ported cases and
recordings reach that the product never calls. `sb-agent` and `sb-tasks` itself are
dev-dependencies with that feature.

## Left out or folded, each proof run again

| item | what | proof |
| --- | --- | --- |
| W8-06 | `buildSubstepLabel`, `setPhase`, `setNodeProgress`, `emitSubstep`, `isConversationPaused`; options `aiProvider`, `channel`, `learningEventBus`, `workspaceBus` | the first grep finds only the declarations and the contract line `orchestrator-contract.ts:73`; no `.emitSubstep(`; the constructor reads none of the three options, and the one product construction (`stage-runtime.ts`) passes no `workspaceBus` |
| - | the `updated` text of `buildGoalProgressSignal`, the `nodeId` of `emitGoalNarrative`, `seenChats` of the re-arm | every caller of the first two leaves the argument out, and the set is written but never read |
| W8-10 | the local logger getter is the lower crate's, with its console fallback kept | `function getLoggerSafe` |
| W8-13 | the inline admission parameter type is `SupervisorAdmissionRequest` | the two ranges name the same fields |
| W8-17 | `hasRichInput` and its arm | the orchestrator always builds its `taskClassifier`; length alone still does not start the supervisor |
| W8-20 | one worker-run parameter struct plus `workspace_lease_retained` | `executeWorkerRun(` has one caller |

`isConversationPaused` exists only to satisfy the Rust trait. (A task's `estimatedCostUsd` is read
since the follow-up.)

## Where the port differs

- A failure of `recordCost` inside a usage sink: the original throws into the caller of
  `onUsage`; the Rust sink (`sb-engine`, `sb-agent`) returns nothing, so the port logs
  `A run's cost could not be recorded` and goes on.

## Await points

Each async function, with the number of places it suspends (`.await` and the ticks the
original's `await` of a settled value takes).

| function | file | awaits |
| --- | --- | ---: |
| `execute_task` | task_run.rs | 2 |
| `run_admitted` | task_run.rs | 4 |
| `resolve_top_level_admission` | task_run.rs | 1 |
| `execute_worker_run` | task_run.rs | 1 |
| `run_direct_worker` | task_run.rs | 1 |
| `run_worker_envelope` | task_run.rs | 4 |
| `publish` | task_run.rs | 9 |
| `release_lease` | task_run.rs | 3 |
| `finish_run` | task_run.rs | 5 |
| `snapshot_integration_baseline` | lease_publication.rs | 1 |
| `integrate_milestone_branches` | branch_integration.rs | 9 |
| `collect_integrable` | branch_integration.rs | 2 |
| `merge_ledger` | branch_integration.rs | 5 |
| `shutdown` | scheduler.rs | 2 |

## Durable writes of a task run

In the order the crash run sees them (27), for three tasks:

- completes: insert `tasks`; status; insert `task_progress`; `updated_at`; `verification_json`;
  delete `chat_task_use`; result and status; delete `task_checkpoints`.
- builds a goal tree through the supervisor: insert `tasks`; status; `task_progress`;
  `updated_at`; `goal_root_id`; `task_progress`; `updated_at`; upsert `goal_trees`; replace
  `goal_nodes`; delete `chat_task_use`; result and status; delete `task_checkpoints`;
  `goal_trees` status.
- ends blocked: insert `tasks`; status; `task_progress`; `updated_at`; `verification_json`;
  result and status.

Killed before and after each, and recovered by either side: the same rows.

## Proof

- `fixtures/sb-tasks/W8-TSK2/ported-tests.txt`: the cases of the twelve test files named by the
  task (each `it.each` row is its own case) and the source-reading cases W8-TSK1 left; two
  `sb-web` cases are left there, with the reason. The `BackgroundExecutor` cases of
  `orchestrator-integration.test.ts` were already ported by W8-AG2.
- `fixtures/sb-tasks/W8-TSK2/record-world.ts` drives the original executor behind its real task
  manager and stores; `tests/executor_replay.rs` plays the same operations on the port:
  102 scenarios. The engine is replaced at the runner seam, so there is no provider sink (the
  executor makes no provider call of its own), and the wallet, leases, monitor and buses are
  scripted and record every call; one
  scenario has the real wallet and daemon budget. Two timers due in the same millisecond fire
  in the order they were set in the recorder and in the order of Node's timer lists in `sb-rt`,
  so no scenario depends on such a pair.
  The recordings were made again under load and came out byte for byte the same.
- Held-out inputs of the independent check: 190 of 193 written scenarios equal (the other three
  were the goal root item, closed in the follow-up); 670 of 690 random ones, and each of the other 20 is a
  same-millisecond timer pair or one of the two harness limits just named. The `resultLength` log field is dropped in the scenarios that
  remove a lease folder (it measures this machine's temp path; the text itself is compared).
- `tests/executor_faults.rs`: cancel, reap and shutdown after each of 40 microtasks at three
  points of a direct and a supervisor run. Each run ends with one terminal state; the reaped
  runs assert the recorded events.
- `tests/executor_crash.rs`: each side killed before and after every durable write of three
  task runs, and taken over by both. Needs `node` 26 on `PATH`.

The git scenarios need `git` and use folders under `/tmp`, which they remove. They have run on
Linux only. Because `/tmp` is a link on macOS, the replay was also run twice with each project
folder a link to another place: it passed.

## Checks

Base: `feat/rust-next` at `f9d40ec3`, merged in `978b8840`. Linux, Node 26.15.0, without debug
info (for disk).

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`: pass.
- `cargo test --no-fail-fast`, whole workspace, crash matrix included: 1315 suites, 15263 passed,
  0 failed, 13 ignored.
- `src/tests/provider-key-literals.test.ts`: passes. `src/` and `scripts/` are unchanged.
- With 50 busy processes, on the base before the last merge (the port's sources are the same):
  replay and fault injection pass, and a new recording came out identical.

An earlier run had one failure each in `tree_change_index_tripwire` (it named
`integrate_milestone_branches`; the index update is back inside that function) and in `sb-app`
`front_door` (`Text file busy` on starting a copied program; passed three times alone and in the
last run).

- End: Wed Dec 30 23:35:09 UTC 2026

## Follow-up

Base: `feat/rust-next` with W8-TSK2 merged, merged once at the start. Linux, Node 26.15.0.

Closed, each recorded from the original and seen failing first:

- A goal root that cannot be attached stops the supervisor run before any node
  (`record-goal-attach.ts`, `goal-attach.json`, `sb-orchestrate/tests/goal_root_attach_failure.rs`,
  three scenarios).
- A task's own `estimatedCostUsd` is what its run reserves
  (`tests/ported_executor_task_estimate.rs`, two scenarios).
- A head that git answers with nothing before delivered branches are merged: `silent-head/`, a
  fake `git` and a recording the replay runs in its own process. It fails with an empty-string
  check added to the port.
- A restart while runs are in progress: one scenario. The test-only `abandon_timers` now drops the
  run watchdogs too.

Changes to lower crates, not additive:

- `sb-contracts`: `OnGoalDecomposed` returns `Result<(), AppError>` (was `Fn(GoalTree)`);
  `Task` has a new field `estimated_cost_usd: Option<f64>`, so every `Task` literal names it.
- `sb-agent` (`supervisor_admission`) and `sb-orchestrate` (`supervisor_brain/pipeline.rs`) follow
  the callback type.

Open: the `recordCost` item under "Where the port differs". The sink types that would have to
return the error are declared in `sb-turn` and `sb-kernel`, outside the crates the follow-up may
change; the estimate is 300 to 450 changed lines, counted and not compiled. The original's
behaviour is recorded in `fixtures/sb-tasks/W8-TSK2/unrecorded-cost/`. No test runs it: the port
fails it. To see the difference:
`SB_FIXTURE_DIR=$PWD/fixtures/sb-tasks/W8-TSK2/unrecorded-cost cargo test -p sb-tasks --test
executor_replay the_executor_does` (from `rust/`).

Checks: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`: pass. Workspace tests in
four shards (`ci/shard.py`), all pass: 1338 suites, 15673 passed, 0 failed, 13 ignored. The key
test passes. After those runs only the recording switch for a failing `recordCost` and the
`unrecorded-cost/` files were added; fmt, clippy of `sb-tasks` and the replay pass with them.

Follow-up end: Thu Dec 31 01:07:23 UTC 2026
