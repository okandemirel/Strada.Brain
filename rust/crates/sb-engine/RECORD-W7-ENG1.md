# Port record W7-ENG1 (the runner)

- Start: Sat Dec 26 17:56:00 UTC 2026

New crate `sb-engine`. No lower crate was changed.

## Files

| Original (lines) | Rust |
|---|---|
| `agent-core/runner/agent-runner.ts` (350) | `agent_core::runner::agent_runner` |
| `agent-core/runner/assemble-step-context.ts` (42) | `agent_core::runner::assemble_step_context` |
| `agent-core/runner/flags.ts` (176) | `agent_core::runner::flags` |
| `agent-core/runner/index.ts` (60) | `agent_core::runner` |
| `agent-core/runner/orchestrator-port.ts` (610) | `agent_core::runner::orchestrator_port::{setup, iteration, accounting, checkpoints, phases, tools, limits, terminal}` |
| `agent-core/runner/runner-factory.ts` (72) | `agent_core::runner::runner_factory` |
| `agent-core/runner/setup-input.ts` (33) | `agent_core::runner::setup_input` |
| `agent-core/runner/v2-agent-runner.ts` (1329) | `agent_core::runner::v2_agent_runner::{run_lifecycle, step_loop, arbitration, phases::execute, epoch, checkpoints, waits, helpers}` |
| `agent-core/engine/budget.ts` (157) | `agent_core::engine::budget` |
| `agents/orchestrator-supervisor-budget.ts` (40) | `agents::orchestrator_supervisor_budget` |

The proposed modules `model_step` and `phases::{plan, reflect, end_turn}` were not carved out:
the original has no function of its own for them, so `step_loop` holds those bodies.

`ParentRunScope` implements `sb_contracts::traits::ParentRun`.

## Left out or folded

- W7-06, flag-set matrix folded to `id`, `capability_registry` and `stream_visible_tokens`.
  Proof: `grep -rnE "agentCoreFlagSet\??\.[a-zA-Z]+" src` reads `id` and `capabilityRegistry`
  only (other hits are comments); `resolveLegalFlagSet` is used only by the runner index export
  and tests. Kept: the three legal ids, the deprecated ids, rejection of unknown ids.
- W7-14, the done, ask_user and retry arms of the gate. Proof: the gate's input has
  `lastStepFailed: false` and `modelProposedDone: false`, and the ledger returns those
  decisions only when one of the two is true. The ledger condition and `handle_yield` are
  ported for the failure site.
- W7-09, parameters and request fields the engine ignores. Proof: no `.benign` reader in
  `src`; `engine/synthesis.ts` reads none of the dropped projection parameters.
- W7-15, the intent acknowledgement race. Proof: `engine/port.ts` `classifyIntent` is
  `async (prompt) => firstClause(prompt)`, the same text as the race's other arm.
  `classify_intent` is not on the port.
- W7-17, `deliverFinal`. Proof: every implementation in `src` is empty.
- `debugRunContext`, a test seam of the port implementation.

## Await points

Each row: the async function of the original, its awaits, and the Rust awaits in the same order.
`start(f()).await` is `await f()`.

| Original | Original awaits | Rust |
|---|---|---|
| `run` | `withRunTaskContext` | `run`: the started task. No await when the prologue throws at the call, as in the original |
| `runInner`, prologue | `setupRun`; `intentAck` | `run_loop`: `setup_run`; `intent_ack` |
| `runInner`, `saveBudgetStop` | `saveBudgetExceededCheckpoint` | `Loop::save_budget_stop` returns a started task with that one await |
| `runInner`, gate | `saveBudgetStop`; `renderInteractiveBudgetExceeded`; `handleYield` (health ask) | `step`: same three (the yield is the failure site's after W7-14) |
| `runInner`, model call | `keepAliveWhile` | `step`: `keep_alive_while` |
| `runInner`, failed step | `handleYield` | `failed_step` |
| `runInner`, plan | `handlePlanPhase`; `handlePlanYield`; `decomposeGoalsIfPlanning` | `plan_step`, same order |
| `runInner`, tool turn after planning | `executeTools` | `tool_turn` |
| `runInner`, reflecting | `parseReflectionDecision`; `saveBudgetStop`; `dispatchReflection`; `saveBudgetStop` | `reflect_step`, `stop_at_boundary`, same order |
| `runInner`, executing and end turn | `executeTools`; `dispatchEndTurn` | `step`, same order |
| `runInner`, epoch boundary | `onEpochRollover` (stop); `onEpochRollover`; `saveRollingCheckpoint`; `guardedSleep` | `run_loop`, same order. A port without a checkpoint store answers a ready future (the original calls `?.` and awaits `undefined`) |
| `runInner`, finally | `persistTerminal`; `bus.close` | `run_inner`, same order |
| `handleYield` | `guardedSleep` (retry); `guardedSleep` (interactive ask) | `handle_yield`, same |
| `handlePlanYield` | `guardedSleep` (show_plan); `guardedSleep` (interactive ask) | `handle_plan_yield`, same |
| `intentAck` | the race of `classifyIntent` against a beat and a sleep | `intent_ack`: emits `intent.ack` and yields once (W7-15) |
| `keepAliveWhile` | `pending` | `keep_alive_while`: `pending` |
| `executeTools` | `keepAliveWhile` | `execute_tools` |
| `SupervisorRunBudget.within` | none of its own | `within` |

`onEpochRollover` is declared `Promise<void> | void` and the orchestrator's is synchronous, so
`LimitPort::on_epoch_rollover` answers `Result<LocalFuture, AppError>`: a throw at the call
has no await before it.

### What W7-15 changes in the order

The acknowledgement costs one turn where the original spent several, and the run emits one
event fewer (the `loop-yield` heartbeat ahead of `intent.ack`). The channel's sink drains in
batches, so when the terminal persist fails at once, the bus can close with a batch still
draining and `run` then settles two turns earlier or later than the original. With the extra
event and turns put back both orders agreed (tried on the two cases that showed it). The
recording and the replay leave the turn number off the result line in that one shape.

## Conventions a later unit needs

- A port method the original declares `Promise<..>` returns a future that the spine starts.
- The gateway receives the run clock as `Rc<dyn Any>` holding `Rc<dyn RunClock>`, and the
  session as `Rc<dyn Any>` holding the `SessionRef`'s cell.
- A run id without a task run id is `run-<time>-<six base-36 characters>`; the characters come
  from the operating system, so they are not reproducible, as in the original.
- A flag-set id is a Rust string: a lone surrogate, which an environment variable cannot hold,
  is not representable.

- `withRunTaskContext`: the orchestrator's implementation goes through an `async` function
  (`withTaskExecutionContext`), so the unit that implements the port owes the awaits of that
  scope, on success and on a throw. The runner skips its own await only when the returned
  task is already settled at the call and the prologue did not finish; a port that stands for
  an `async` function must therefore not settle at the call.

## Left open by W7-TURN2

Not closed here. The two parent-run cases need `DelegationManager` and metrics; the two
shared-loop cases that read `executeOptions` need the port implementation (W7-ENG2), and this
unit only hands the run scope over as an argument; the two reflecting-turn tool-call cases
belong to `engine/reflection.ts` (W7-ENG2).

## Proof

Fixtures in `rust/fixtures/sb-engine/W7-ENG1/`, recorded with Node 26.15.0.

- `runner.ts` / `runner.json`: whole runs over the real control plane and model gateway with a
  scripted port: every port call and bus event, on its driver round and microtask turn.
  Includes a collaborator that throws at a given call, and a cancel at every call of eight
  scenarios.
- `surfaces.ts` / `surfaces.json`: budget and limit functions (with the manager calls, in order,
  and the warning), supervisor run budget, flag ids, the factory's refusal.
- `ported-tests.txt`: the existing tests, by name.
- `tests/budget_manager_view.rs`: the limits read through the real `UnifiedBudgetManager`, and a
  storage error passing through with its name and code.
- `SB_HELD_OUT_ENG1=<folder>` replays further recordings. The test support also reads the inputs
  a checking recording adds: the request parts setup hands on, a task token cancelled for any
  reason, named errors, a rejecting rollover, a throwing channel, and `exact`, for a recording
  whose original folds the acknowledgement race too and so keeps every turn number.

## Not this unit's

The runner does not wire the phase router, so no `ReplayStorage` for `LearningStorage` is
implemented here.

## Since F3-DIFF

A tool call's id is a value. `tool.started` carries a text (`sb-contracts`, not widened here): a
text id passes as it is, any other value is written as its JSON text and an absent one as empty.
No reader of that event on this base looks at the id. The port's trace row id is a text too;
filling it is for the unit that implements the port.

## Differences that remain

- A tool call id that is no text (null, a number, absent): the original puts it on
  `tool.started` as it is; here it is written as text, as above. Closing it needs the id of the
  event and of the trace row widened in `sb-contracts`, which is not an additive change.

## Gates

After the last merge of `feat/rust-next` (with F3-DIFF):

- `cargo fmt --all --check`: clean.
- `cargo clippy --workspace --all-targets -- -D warnings`: exit 0.
- `cargo test --workspace --no-fail-fast`: 13030 passed, 0 failed, 13 ignored (built with
  `CARGO_PROFILE_DEV_DEBUG=0` and `CARGO_PROFILE_TEST_DEBUG=0` to fit the disk).
- `npx vitest run src/tests/provider-key-literals.test.ts`: 3 passed.

Held-out recordings, all equal, replayed again after the merge: two other seeds (798 and 763
runs, 507 surface cases each) and the checker's (1040 runs of its own worlds, 724 runs of a
fresh seed, 507 surface cases). Both committed recorders gave byte-identical fixtures again
under a load of 24.

## Existing tests

The cases that call `inputTokensSeen` and `accumulatedSilentMs` are ported, not dropped. What
could not close is named row by row in `ported-tests.txt`: integration cases whose subject is
W7-ENG2, W5-LRN3 or W10; six flag cases (W7-06); one text-consensus case
(`engine/reflection.ts`); and, in part, the run-budget cases and the other text-consensus case,
whose auxiliary calls a mock port makes.

- End: Sat Dec 26 22:28:58 UTC 2026
