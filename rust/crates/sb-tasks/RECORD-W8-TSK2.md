- Start: Wed Dec 30 18:04:02 UTC 2026

# W8-TSK2: the background executor

## Files

`src/tasks/background-executor.ts`, 3366 lines, is `sb_tasks::tasks::background_executor`:

| file | what |
| --- | --- |
| scheduler.rs | the queue and its slots, the inactivity watchdog, timers, shutdown |
| task_run.rs | one run from admission to result, lease publication |
| lease_publication.rs | the integration branches that exist before a run |
| branch_integration.rs | post-delivery branch integration |
| run_budget.rs | reservation, usage recording, the budget wall |
| goal_projection.rs | progress, narrative, monitor, canvas and goal events |
| supervision.rs | watchdog aborts, the lost-workspace and stuck-task reapers |
| mission_recovery.rs, lineage.rs | replay, replan, keep-alive, re-arm after a restart |
| ports.rs | the collaborators as traits, and the ported types behind each |
| log.rs | the local logger getter |

Changes to lower crates, additive only:

- `sb-contracts`, `IOrchestrator::supervisor_admission`: a provided method that answers `None`.
  A host with `evaluateSupervisorAdmission` returns `admission_hook(..)`.
- `sb-rt`, `AbortSignal::ptr_eq`.

`sb-tasks` has a `test-hooks` feature, on only for its own tests: what the ported cases and
recordings reach that the product never calls.

## Left out or folded, each proof run again

| item | what | proof |
| --- | --- | --- |
| W8-06 | `buildSubstepLabel`, `setPhase`, `setNodeProgress`, `emitSubstep`, `isConversationPaused`; options `aiProvider`, `channel`, `learningEventBus`, `workspaceBus` | the first grep finds only the declarations and the contract line `orchestrator-contract.ts:73`; no `.emitSubstep(`; the constructor reads none of the three options, and the one product construction (`stage-runtime.ts`) passes no `workspaceBus` |
| - | the `updated` text of `buildGoalProgressSignal`, the `nodeId` of `emitGoalNarrative`, `seenChats` of the re-arm | every caller of the first two leaves the argument out, and the set is written but never read |
| W8-10 | the local logger getter is the lower crate's, with its console fallback kept | `function getLoggerSafe` |
| W8-13 | the inline admission parameter type is `SupervisorAdmissionRequest` | the two ranges name the same fields |
| W8-17 | `hasRichInput` and its arm | the orchestrator always builds its `taskClassifier`; length alone still does not start the supervisor |
| W8-20 | one worker-run parameter struct plus `workspace_lease_retained` | `executeWorkerRun(` has one caller |

`isConversationPaused` exists only to satisfy the Rust trait. A task's `estimatedCostUsd` is not
read: the Rust `Task` has no such field, and only `background-executor.test.ts` writes it.

## Where the port differs

- A failure of `recordCost` inside a usage sink: the original throws into the caller of
  `onUsage`; the Rust sink (`sb-engine`, `sb-agent`) returns nothing, so the port logs
  `A run's cost could not be recorded` and goes on.
- A failure inside `onGoalDecomposed` (the goal root could not be attached to its task): the
  original throws into `SupervisorBrain.execute`, which stops before any node runs and answers a
  partial result, `Task execution failed: ...`. The Rust sink (`Rc<dyn Fn(GoalTree)>` in
  `sb-contracts`) returns nothing, so the nodes run and then the run fails with that error.
  Its type would have to change in three lower crates.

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
| `integrate_milestone_branches` | branch_integration.rs | 5 |
| `collect_integrable` | branch_integration.rs | 2 |
| `merge_ledger` | branch_integration.rs | 5 |
| `index_merged` | branch_integration.rs | 5 |
| `shutdown` | scheduler.rs | 2 |

## Proof

- `fixtures/sb-tasks/W8-TSK2/record-world.ts` drives the original executor behind its real task
  manager and stores; `tests/executor_replay.rs` plays the same operations on the port:
  96 scenarios. The engine is replaced at the runner seam, so there is no provider sink (the
  executor makes no provider call of its own), and the wallet, leases, monitor and buses are
  scripted and record every call; one
  scenario has the real wallet and daemon budget. Two timers due in the same millisecond fire
  in the order they were set in the recorder and in the order of Node's timer lists in `sb-rt`,
  so no scenario depends on such a pair. Nor does one restart with a run in flight:
  the recorder drops every timer there, the port's side only the executor's own. The `resultLength` log field is dropped in the scenarios that
  remove a lease folder (it measures this machine's temp path; the text itself is compared).
- `tests/executor_faults.rs`: cancel, reap and shutdown after each of 40 microtasks at three
  points of a direct and a supervisor run. Each run ends once; a reaped run emits `failed` and
  then `blocked`, as the original does (recorded).
- `tests/executor_crash.rs`: each side killed before and after every durable write of three
  task runs, and taken over by both. Needs `node` 26 on `PATH`.
