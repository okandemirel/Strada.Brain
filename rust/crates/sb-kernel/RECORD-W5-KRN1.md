# sb-kernel port record, unit W5-KRN1: control plane, events and health

- Start: Fri Dec 25 09:44:43 UTC 2026

## Files and line counts

| Original | lines |
| --- | ---: |
| src/agent-core/control/budget-scope.ts | 107 |
| src/agent-core/control/budget.ts | 169 |
| src/agent-core/control/capability-bindings.ts | 77 |
| src/agent-core/control/capability-guard.ts | 147 |
| src/agent-core/control/capability-registry.ts | 268 |
| src/agent-core/control/control-plane.ts | 132 |
| src/agent-core/control/failure-ledger.ts | 180 |
| src/agent-core/control/index.ts | 22 |
| src/agent-core/control/iteration-health-core-adapter.ts | 95 |
| src/agent-core/control/policy.ts | 125 |
| src/agent-core/control/run-clock.ts | 261 |
| src/agent-core/control/verdict-loop-action.ts | 86 |
| src/agent-core/engine/instinct-scope.ts | 43 |
| src/agent-core/engine/phase-write-access.ts | 136 |
| src/agent-core/events/bounded-sink.ts | 108 |
| src/agent-core/events/event-bus.ts | 142 |
| src/agent-core/events/heartbeat-guard.ts | 77 |
| src/agent-core/events/learning-bridge.ts | 45 |
| src/agents/iteration-health-tracker.ts | 161 |
| src/agents/failure-classifier.ts | 86 |
| total (1430 without blank and comment lines) | 2467 |

Declarations only, moved in from later files: `IOStrategy`, `AgentRunRequest`, `RunnerMode`,
`AgentRunEvent`, `VisibleChunk` (agent-core/runner/agent-runner.ts) and `ControlPlane`,
`OpenRunResult` (agent-core/runner/v2-agent-runner.ts).

| Port, rust/crates/sb-kernel/src | lines |
| --- | ---: |
| agent_core/control/budget.rs | 179 |
| agent_core/control/budget_scope.rs | 90 |
| agent_core/control/capability_bindings.rs | 51 |
| agent_core/control/capability_guard.rs | 178 |
| agent_core/control/capability_registry.rs | 275 |
| agent_core/control/control_plane.rs | 116 |
| agent_core/control/failure_ledger.rs | 171 |
| agent_core/control/iteration_health_core_adapter.rs | 71 |
| agent_core/control/mod.rs | 30 |
| agent_core/control/policy.rs | 131 |
| agent_core/control/run_clock.rs | 303 |
| agent_core/control/verdict_loop_action.rs | 54 |
| agent_core/engine/instinct_scope.rs | 29 |
| agent_core/engine/mod.rs | 2 |
| agent_core/engine/phase_write_access.rs | 129 |
| agent_core/events/bounded_sink.rs | 166 |
| agent_core/events/event_bus.rs | 224 |
| agent_core/events/heartbeat_guard.rs | 74 |
| agent_core/events/learning_bridge.rs | 77 |
| agent_core/events/mod.rs | 4 |
| agent_core/mod.rs | 4 |
| agent_core/runner/agent_runner.rs | 101 |
| agent_core/runner/mod.rs | 2 |
| agent_core/runner/v2_agent_runner.rs | 35 |
| agents/failure_classifier.rs | 85 |
| agents/iteration_health_tracker.rs | 177 |
| agents/mod.rs | 2 |
| lib.rs | 7 |
| math.rs | 21 |
| total (2259 without blank and comment lines) | 2788 |

Cancellation and the clock are `sb-rt`'s; `Budget`, `ChildBudget`, `TokenUsage` and
`RunClockView` are `sb-contracts`'. Nothing outside the crate changed but `rust/Cargo.lock`.
src/ and scripts/ are unchanged. The crate is not wired into the binary.

## Left out, with proof

Proof commands, run over `src` without the test files:

- `grep -rnE "\.(touchTask|accumulatedSilentMs|reArmOnConfigChange|reArm|inputTokensSeen|getStatusLevel|getTaskDurationMs|getBackoffMs)\b" src`
  finds only uses inside this unit's own left-out code (the adapter's `statusLevel` reads
  `getStatusLevel`; the run clock calls its own `reArm`).
- `grep -rnE "\.notice\b|errorCode|\.suggestion\b|\.health\b" src` over the importers of
  `verdict-loop-action`, `failure-classifier` and `failure-ledger`: the runner reads `control` and
  `backoffMs` of a loop action and nothing else; the one importer of the classifier calls
  `shouldForceReplan`; nothing reads the ledger's `health`.

The spans are the unit's entries for W5-23 and W5-31.

| Original | spans | left out |
| --- | --- | --- |
| run-clock.ts | 34, 43-45, 48, 119-121, 123-131, 199-203, 205-207, 233-242 | `touchTask`, `accumulatedSilentMs` (kept as test-only code), `reArmOnConfigChange`, `reArm`, `CallScope.registerInFlight` (the cancel token's stays) |
| budget.ts | 35-36, 59, 81-83, 86 | nothing: `inputTokensSeen` is **ported**, see below |
| failure-ledger.ts | 30-31, 72, 89-95 | `FailureLedger.health`; `statusLevel`, `failureRate` of `HealthCore` |
| iteration-health-core-adapter.ts | 84-90 | the adapter's `statusLevel`, `failureRate` |
| iteration-health-tracker.ts | 55, 57-59, 104-109, 126-130, 132-134 | `getTaskDurationMs` and its `taskStartedAt`; `getStatusLevel`, `getBackoffMs` (both kept as test-only code) |
| verdict-loop-action.ts | 40-49, 52 | the verdict notice |
| failure-classifier.ts | 14-15, 21, 28, 33, 38, 43, 48, 52, 59, 62-63, 70-71 | `errorCode`, `suggestion` |

`inputTokensSeen` has no caller, but the `Budget` trait of the lower crate `sb-contracts` declares
it, and lower crates take additive changes only. It is ported and answers truthfully. A later
change to the trait can remove it.

## Test-only code

`features = ["test-hooks"]` (turned on by the crate's own dev-dependency) or `cfg(test)`:
`RunClock::accumulated_silent_ms`, `IterationHealthTracker::{get_backoff_ms, get_status_level}`,
`StatusLevel`.

## Await points

Every async function of the original, its awaits in order, beside the port's.

| Original | await points | Port | await points |
| --- | --- | --- | --- |
| guardExecute (capability-guard.ts) | `adapter.revive().catch()` when there is an adapter; `run()` | `guard_execute` | the same two, the first only with an adapter |
| safeFlush (bounded-sink.ts) | `opts.flush(batch)`, none if it throws at the call | `Sink::safe_flush` | one: the flush's task, or one turn for a value |
| pump | `safeFlush(batch)` in a loop | the loop started by `Sink::pump` | `safe_flush` in the same loop |
| close (bounded sink) | `safeFlush(b)` when a batch is queued | `Sink::close` | the same |
| close (event-bus.ts) | `Promise.allSettled` of the sinks' closes, unless closed | `Bus::close` | `all` of the same, unless closed |
| guardedSleep (heartbeat-guard.ts) | `sleep()` when `ms > 0` | `guarded_sleep` | `sleep` when `ms > 0` |

The other files have no async function. The doubles' own async functions are in the tests.

## Recorded and replayed

`rust/fixtures/sb-kernel/W5-KRN1/`, made with Node 26.15.0:

- `record.ts` drives the original at its public surface with the clock and `Date.now` pinned.
- `cases.json`: 2089 cases (seed 20260301). The verdict-precedence and run-clock tables are in it.
- `heldout.json`: 2089 cases drawn with `SB_SEED=918273` after the port was written.

`tests/replay.rs` replays each file on a thread of its own, as the cost model warns once per
provider and each file was recorded in a process of its own.

## Independent check

A checker who did not write the port read every file against the original, replayed four more
seeds of `record.ts`, and recorded cases of its own: `check.ts`, `check.json` (751
cases), `tests/check.rs` (reentry, late settling, overlapping guarded calls, budgets across
awaits, odd numbers, surrogate-pair cuts). No behaviour difference was found. Two ported tests
asserted less than their originals and were tightened.

## Where the port's types cannot follow the original

- `run`, `revive`, `emit_heartbeat`, `cancel_reason` and a sink's `close` cannot throw at the
  call. A `run` that fails hands back a settled error task, which `guard_execute` takes one
  microtask later than the original takes a synchronous throw. No built-in caller throws there.
- `AgentRunEventBus::log` hands out a snapshot where the original hands out the live array. No
  caller outside tests reads it.
- `AppError`'s name and message are `String`s (`sb-contracts`), so they hold no lone surrogate.

## Ported tests

`ported-tests.txt`: 183 cases of the 15 test files. 171 are in this crate's tests, 8 are `sb-rt`'s
`cancel_token_test`, 4 are left (three read the TypeScript sources of later units, one exercises
left-out code alone). Changed in the porting:

- what a case read off the verdict notice is read off the verdict's decision;
- `errorCode` assertions are gone with the field;
- the ledger's `health` counters are read off the tracker under the adapter;
- the left-call-scope case cannot read the task token's private child set; it asserts that a late
  task cancel reaches none of the left scopes;
- an `EmittableEvent` has no envelope fields, so "overwrites caller-supplied seq" asserts that the
  bus's envelope is the one that lands;
- there is no unhandled rejection to catch: a flush answers with a value;
- the default task-inactivity ceiling (600000 ms, `config/config.ts`, a later unit) stands in as a
  constant in the two files that import it. No case is left open by it.

## Results specific to one system

None.
- End: Fri Dec 25 10:33:22 UTC 2026
