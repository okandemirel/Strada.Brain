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

No difference is known.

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
  same-millisecond timer pair or a limit of the harness as it stood then: the player kept the
  stand-in runner's own `wait` timers across a restart (it still does), and commit ids were not
  masked (they are now, on both sides). The `resultLength` log field is dropped in the scenarios that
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

Left open then: the failed cost record, closed in the next section.

Checks: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`: pass. Workspace tests in
four shards (`ci/shard.py`), all pass: 1338 suites, 15673 passed, 0 failed, 13 ignored. The key
test passes. After those runs only the recording switch for a failing `recordCost` and the
`unrecorded-cost/` files were added; fmt, clippy of `sb-tasks` and the replay pass with them.

Follow-up end: Thu Dec 31 01:07:23 UTC 2026

## Second follow-up

Base: `feat/rust-next` at `cdc11496`, merged once at the start (the first follow-up's base was
`215fbcb1`). Linux, Node 26.15.0. `sb-turn` and `sb-kernel` were opened for this.

Closed: a cost record that fails reaches the caller of the usage sink as far as the original lets
it through.

- `background-executor.ts` 2394 and 2409: the wallet and the daemon budget each fail the run. Two
  scenarios in `world.json`; `unrecorded-cost/` is gone, its case is among them. The log line
  `A run's cost could not be recorded` is removed.
- `agent-manager.ts` 885 and 893: the unified and the per-agent ledger each fail the request. Two
  scenarios in `sb-orchestrate` `W8-DEL2`.
- `delegation-manager.ts` 696: the delegation fails. 720: a refused estimate replaces the timeout;
  the port already did this. Two scenarios in `W8-DEL1`.

The refusing ledger is a SQLite trigger on `budget_entries`, the same on both sides.

Signatures changed, not additive: `sb-turn` `UsageHandler` and the task `on_usage` in
`sb-contracts` return `Result<(), AppError>`; the worker sink has a new type,
`OnWorkerUsage`, used by `sb-kernel`. `sb-engine`'s `ProviderUsageLedger` no longer holds a failure
aside.

No test of its own fails for these links of the chain: the consensus sink, the supervisor's
worker adapter, the supervisor verification sink, `record_auxiliary_usage` and the ledger's run
sink.

Left open then: the failed cost record of a goal planning or decomposition call, closed in the
next section. What stood here said the original lets that failure through; it does not, see
there.

Test files of other units, changed so they compile with the new signatures: in the tests of
`sb-agent` (W8-AG1, W8-AG2, W8-AGT1), `sb-engine` (ENG2 and the common runner), `sb-orchestrate`
(W8-DELT1, W8-SUP1) and `sb-turn`. The `W8-DEL1` and `W8-DEL2` recorders, players and recordings
were extended for the four new scenarios.

Checks: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`: pass. The key test
passes. Workspace tests in four shards: shards 0 to 2 pass; shard 3 has one failing program,
`xtask` `fix_guarded_rewrite_test` (3 tests), which fails the same way on `cdc11496` without this
change. The test runs the gate's printed `git rebase --autosquash` without `-i`; git 2.43.0 here
leaves the fixup commit in place when run so (tried in a scratch repository), and the gate then
still counts the fix as unguarded. In total 1380 suite results, 16073 passed, 13 ignored; the 6
failed in that count are those 3 tests, run twice by `ci/shard.py`.

Second follow-up end: Thu Dec 31 02:36:18 UTC 2026

## Third follow-up

Base: `feat/rust-next` at `9707a58b`, merged once at the start. Linux, Node 26.15.0. `sb-budget`
and `sb-goals` were opened for this.

What the original does with a cost record that fails on a goal planning or decomposition call:
`goal-decomposer.ts` 585 (a failed attempt) and 631 (a reply) are both inside the `try` of
`callLLMForDecomposition`, whose `catch` (696) warns `Goal decomposition LLM call failed` with
the ledger's words and answers `null`. The reply is dropped; at 585 the ledger's error replaces
the provider's and no further round is tried. Only words that `isProviderOutageError` knows get
past it, as `GoalDecompositionProviderError`. Then, by caller:

- the proactive root plan: `null` leads to the second attempt, then the single-node tree;
- a sub-goal (depth 2): `null` leaves it unexpanded; the outage error ends the expanding (418);
- a replan: `null` is logged as a skipped decomposition;
- `orchestrator-goal-decomposition.ts`, proactive: the outage error is logged, the user is told,
  the episode ends failed and it is thrown on; reactive: the `catch` logs
  `Reactive goal decomposition failed`;
- `supervisor-brain.ts` (409): the pipeline's `catch` answers `Task execution failed: ...`.

Recorded: eleven fixed cases after the seeded ones in `W6-GOAL` `decomposer.json`; the 411
earlier cases are unchanged. With the port still ignoring the error those eleven failed and the
others passed. A twelfth was added after the checks: outage words on a failed attempt's cost (585),
which had been recorded for a reply's cost only.

Changed: `ServedUsageSink` returns `Result<(), AppError>`; `report_served_usage`,
`report_failed_call_usage` and `RecordProviderUsage` hand the failure on. The line
`Provider usage was not recorded`, which the original does not have, is gone, and so is the
`let _` on the supervisor's plan calls.

One case each for the links that had none, each seen failing with only its link broken: the
consensus sink, `record_auxiliary_usage` and the ledger's run sink (`sb-engine`
`cost_record_links.rs`), the worker adapter and the plan calls' sink (`sb-agent`
`cost_record_admission.rs`), the verification sink (`sb-orchestrate`
`cost_record_verification.rs`). The shell turn's `record_provider_usage` closure has no case of
its own.

Test files of other units, changed so they compile: `sb-tasks` `ported_executor_main_*.rs`
(W8-TSKT1, for the second follow-up's worker sink), `sb-agent` `ported_admission.rs`,
`replay_admission.rs`, `replay_goals.rs`, `sb-budget` `replay.rs`, `sb-goals`
`goal_decomposer_usage_test.rs`. The `W6-GOAL` recorder and player were extended.

Checks on `420e1455`: `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` pass;
the four test shards ran 16451 tests with no failure but the known one, the three cases of
`xtask` `fix_guarded_rewrite_test` on this machine's old git (shard 3, both runs); the key test
passes (3 of 3).

After adding the twelfth case (423 cases in all): the `sb-goals` tests pass.

Third follow-up end: Thu Dec 31 04:37:04 UTC 2026
