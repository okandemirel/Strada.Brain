# Port record W7-ENG2 (the engine)

- Start: Sat Dec 26 22:31:40 UTC 2026

## Cluster 1: accounting, synthesis, prepare-iteration, render

Code: `src/agent_core/engine/{engine_deps,accounting,synthesis,prepare_iteration,render}.rs`. Each
TS `extends` chain is a supertrait chain declared where the TS declares the interface
(`RoutingContextSource` → `AccountingDeps`, `SynthesisDeps`, `PrepareIterationDeps`, `RenderDeps`).
Recorder `rust/fixtures/sb-engine/W7-ENG2/pure.ts`; replay `tests/replay_eng2_pure.rs`
(`SB_SEED` for the script, `SB_HELD_OUT_ENG2=<folder>` for the replay); test cases
`tests/ported_eng2.rs`, rows in `ported-tests.txt`. One case is added to the tests of `sb-turn`
(`tests/w7t2_intervention.rs`); no lower crate's product code changed.

| Function | Awaits, in order |
|---|---|
| `emit_visible_boundary` | `sendVisibleAssistantMarkdown`, only for a non-empty text |
| `port_render_interactive_budget_exceeded` | 1: the send of the notice |
| every other function of the four modules | none (synchronous) |

Not recorded, because the port's sinks answer nothing: a usage, auxiliary or consensus sink that
throws, and a rate limiter that throws out of the consensus sink. The one sink whose failure the
port carries, the ledger's run `onUsage`, is recorded throwing. `classifyAgentCoreFailure`'s
`benign` has no reader (W7-09) and is not compared.

## Files and lines

Original: the eleven files of `src/agent-core/engine/` below, 4064 lines.

| Original | Rust (`src/agent_core/engine/`) |
|---|---|
| `accounting.ts` | `accounting` |
| `agent-engine.ts` | folded (W7-03): the functions are the methods |
| `engine-deps.ts` | `engine_deps` and the deps trait chain below |
| `port.ts` | `port`, `run`, `step_prep`, `decompose`, `final_text`, `terminal` |
| `prepare-iteration.ts` | `prepare_iteration` |
| `reflection.ts` | `reflection`, `dispatch/{context,reflection,end_turn,plan_phase,boundary}` |
| `render.ts` | `render` |
| `review.ts` | `review` |
| `setup.ts` | `setup/{deps,personalization,provider_pin,prompt,run_context}`, `context_trim` |
| `synthesis.ts` | `synthesis` |
| `tool-turn.ts` | `tool_turn/{execute,loop_gate,review,history,recall,projection}` |

`EngineDeps` is a supertrait chain, one trait per TS interface: `RoutingContextSource` →
`AccountingDeps`, `SynthesisDeps`, `PrepareIterationDeps`, `RenderDeps`, `ReviewDeps` →
`ReflectionDeps` → `SetupDeps` → `ToolTurnDeps` → `PortDeps`. `create_agent_core_port(deps)` is
`new AgentEngine(deps).createPort()`.

## Left out or folded

- W7-16, the constants passed into the branches. Proof: `grep -n
  "handleInteractiveReflectionContinue(\|handleBgReflectionContinue(" src/agent-core/engine/reflection.ts`
  gives two calls, with `toolCalls: []` and `toolCallCount` 0. The interactive handler's final
  "return continue" is kept.
- W7-03, the `AgentEngine` facade (`agent-engine.ts` 75-234): every method forwards to one
  function. `emitVisibleBoundary` as a method has no caller (`grep -rn "\.emitVisibleBoundary" src`).
- W7-15, the intent acknowledgement race. The runner side is in RECORD-W7-ENG1.md: `intent_ack`
  emits `intent.ack` and yields once; the `loop-yield` heartbeat is not emitted and the turn
  numbers between `run.started` and the first port call differ. `run.ts` restarts its turn count
  at the first call after the acknowledgement and does not compare bus events.
- W7-13a, `isVerificationProgressTool` of `engine/review`. Proof: `grep -rnw
  isVerificationProgressTool src scripts`: the callers use `orchestrator-shell-review`'s copy.

Ported as they are (owner list): `toolTurnAffinity`, `projectWorldFingerprint`.

## Lower crates (additive)

- `sb-budget`, `billed_call_tripwire_test`: the original's own allowlist row for this file
  (`billed-call-tripwire.test.ts`: `"agent-core/engine/review.ts": { calls: 2 }`). `review.rs`
  calls the provider directly twice and bills each reply with `record_auxiliary_usage`, as
  `review.ts` does. The count stays exact.
- `sb-contracts`: `WorkerUsageEvent::model` (a run's own calls carry it to the run's `onUsage`).
- `sb-turn`: `ToolExecutionOptions::goal_context` (the original passes `goalContext` to tools);
  the test helper `common_w7t2::provider_of` and one test case.
- In this crate, `BudgetManagerView::subscribe_config` (default: no subscription) and the
  `test-hooks` feature, which gates `debug_run_context`.

## Await points

`start(f()).await` is `await f()`; `yield_now` is one microtask turn. Functions not listed await
nothing in either.

| Original | Original awaits, in order | Rust |
|---|---|---|
| `emitVisibleBoundary` | send | same |
| `portRenderInteractiveBudgetExceeded` | send | same |
| `runVisibilityReview` | `streamOrChatText` | `run_visibility_review`: same |
| `reviewShellCommandWithProvider` | `streamOrChatText` | `review_shell_command_with_provider`: same |
| `computeVaultContext` | `buildVaultProjectContext` | `compute_vault_context`: same |
| `resolvePersonaContent` | `getProfileContent`, only with an active persona | same |
| `loadRunPersonalization` | profile update; autonomous mode; embed; persona | `load_run_personalization`: same four, same conditions |
| `setupAgentCoreRun` | pin; dynamic import; personalization; vault context; system prompt; instincts | `setup_agent_core_run`: `resolve_provider_pin`, the import is one `yield_now` there, then the same |
| `portParseReflectionDecision` | `processReflectionPreamble` | same |
| `settleVisibleBoundary` | the send | `settle_visible_boundary`: the send, or one turn and the settled answer |
| `portDispatchReflection` | write rejection boundary; handler (DONE, CONTINUE); reactive decomposition; boundary | `port_dispatch_reflection`: same |
| `portDispatchEndTurn` | write rejection boundary; end-turn handler; boundary (one of two) | `port_dispatch_end_turn`: same |
| `portHandlePlanPhase` | proactive decomposition | `port_handle_plan_phase`: same |
| `portExecuteToolTurn` | `executeAndTrackTools`; consensus; memory refresh | `port_execute_tool_turn`: same |
| `createPort.setupRun` | `setupAgentCoreRun` | `run::setup_run`: same |
| `createPort.withRunTaskContext` | none of its own (returns the scope's promise) | hands the deps' future on |
| `createPort.saveRollingCheckpoint` | none (returns the promise) | hands it on |
| `createPort.decomposeGoalsIfPlanning` | none (returns the decomposition's promise) | `decompose_goals_if_planning`: start, one `yield_now`, await |
| `createPort.executeToolCalls` | none (`async` returning a promise) | start, one `yield_now`, await |
| `createPort.persistTerminal` | `clearRunCheckpoint?.().catch`; `persistSessionToMemory` | `terminal::persist`: the call and one turn for `catch`, or one turn for `await undefined`; the persist |

The task-context scope: `with_task_execution_context` is the `PortDeps` implementor's. It must
behave as the orchestrator's `async` method and not settle at the call (the awaits that
RECORD-W7-ENG1.md leaves to the implementor); the unit that implements `PortDeps` owes them.

## Differences that remain

- In the dispatch, a journal write that is still pending when a handler reads it costs one more
  microtask turn than in the original.
- `recordExecutionTrace` takes a phase text: an unknown one is an error here, "unknown execution
  phase {phase}"; the original stores any text. No caller passes another.
- A port method that is called before `setupRun` returns a failed future; the original throws at
  the call.
- `build_reflection_core_context` fails without an execution strategy; the original builds the
  context. Setup always makes one. Making it optional changes a `sb-turn` type.
- `touchedFiles` that is not a list of texts is not representable.
- An unknown default language becomes English; the original passes the text on (the port's
  language is an enum, `sb-goals`).
- `is_not_text` does not throw on a null block; the blocks are those the session built.
- The consensus usage sink swallows a rate limiter's error: the sink's type returns nothing
  (`sb-turn`).
- `PortDeps::random_uuid` is new: the original calls `randomUUID` itself.

## Left open by earlier units

- Settled: the W7-ENG1 integration cases marked `left (W7-ENG2)`, the text-consensus cases and
  the two shared-loop cases (`tests/ported_eng2_integration.rs`).
- Not settled: the two parent-run cases of W7-TURN2 (they need `DelegationManager` and the
  metrics storage, not on the base); `tool.started` with an id that is no text (needs a changed, not added, type in
  `sb-contracts`); `ReplayStorage` for `LearningStorage` (the unit that wires the phase router).

## Proof

Fixtures in `rust/fixtures/sb-engine/W7-ENG2/`, Node 26.15.0.

- `pure.ts`: accounting, synthesis, prepare-iteration, render.
- `dispatch.ts`: the reflection, end-turn and plan-phase dispatch.
- `run.ts`: 300 whole runs of the real runner over the real port with a scripted model: every
  stream request (hashes of prompt and messages, tool names), tool call, shell collaborator call,
  log line and the final session, each with its microtask turn.
- `ported-tests.txt`; `SB_HELD_OUT_ENG2=<folder>` replays further recordings.
- `check.ts`, `review.ts`, `check-with-taught.ts`, `check-no-logger.ts`: the independent check's
  worlds (setup and provider pin, shell and visibility review, instincts and personas, a process
  with no logger), replayed by `tests/check_eng2.rs` and `tests/check_eng2_no_logger.rs`.
- The committed `run.json` is `run.ts` with `SB_SEED=1`.
- Not compared: unlimited epochs with auto-continue; exact turns across the provider pin's
  dynamic import and in the persona and instinct runs (order and content only); the
  error-learning hooks (read only).

## Where a ported case differs from the original's

- Orchestrator code is stood in by mocks behind the deps traits (tool execution, the run session,
  the task-context scope, the phase write access), and `consensus-real-path` counts shell and
  reviewer calls in the tool executor.
- The instinct retriever is a real one over a temporary store: "called with the prompt" reads as
  "the instinct the prompt triggers is in the run's set". "`getProfile` was called" is the Turkish
  final text.
- Handlers are the real ones, steered by hooks: "handler not called" is a hook count; "handler
  recorded nothing" uses an empty answer; lease and run scope are read where loop recovery takes
  them; `isWriteCapable` is read from whether a later success clears a refused write.
- The trim recall pads the history with 200 turn pairs, as the trim is real. A read-only streak is
  produced by real reads. The shared-loop pair runs as whole runs. The delegated billing case runs
  in worker mode, as the request's `mode` is never read. `pairing` uses a disagreeing reviewer
  where the original mocks a module. The notice budget's figure is read from the run context.

## Gates

On the branch with `feat/rust-next` at 47deafd7 (with W8-KIT1 and W10-WEB2) merged, Node 26.15.0:

- `cargo fmt --all --check`: clean.
- `cargo clippy --workspace --all-targets -- -D warnings`: exit 0.
- `cargo test --workspace --no-fail-fast`: 13789 passed, 0 failed, 13 ignored.
- One case of `sb-channels --test edges_w3_ch3` (`socket an ack after the server asks to
  reconnect`, "0s" against "1s") had failed in an earlier run, also on bd3aad54 without this
  branch; it passed in this one, so it depends on timing.
- Later heads of `feat/rust-next` (which holds this unit) were not merged back or run here.
- `npx vitest run src/tests/provider-key-literals.test.ts`: 3 passed.
- Held-out recordings, replayed after the merge: `run` (`SB_SEED=4242`) 300 of 300, `dispatch`
  900 of 900, `pure` passed.
- All seven recorders gave byte-identical fixtures again under 50 busy loops on 4 cores
  (`run` with `SB_SEED=1`, the others with no seed set).
- End: Wed Dec 30 12:22:42 UTC 2026
