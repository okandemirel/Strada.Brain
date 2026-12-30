# W8-AG1 port record

- Start: Sat Dec 26 22:33:27 UTC 2026

## State

Waiting for W7-ENG2 on `origin/feat/rust-next`. Everything that does not call `AgentEngine` is ported
and recorded. There is no End line yet.

Still to port once the engine is there: `AgentCorePortRunContext`, `portOnEpochRollover`,
`renderInteractiveResilienceEvent`, the real `recordProviderUsage` / `recordExecutionTrace` /
`recordPhaseOutcome` / `recordAuxiliaryUsage` (`engine_bridge.rs` panics with "waits for the engine of
W7-ENG2" outside tests) and the engine's construction in `Orchestrator::new`.

## Files

`rust/crates/sb-agent/src` (new crate):

| original | Rust |
|---|---|
| `orchestrator.ts` 1-3301 | `agents/orchestrator/{mod,shell,tool_view,base_prompt,supervisor_admission,synthesis,run_scope,tool_breaker,recovery,path_grants,dependency_setup,multimodal}.rs` |
| `orchestrator-free-helpers.ts` | `agents/orchestrator_free_helpers.rs` |
| `orchestrator-goal-decomposition.ts` | `agents/orchestrator_goal_decomposition.rs` |
| `tool-call-cancel.ts` | `agents/tool_call_cancel.rs` |
| `liveness-hub.ts` | `agents/liveness_hub.rs` |

Also: `engine_bridge.rs` (calls into the engine), `ag2.rs` (stubs and test hooks for the second half),
`test_access.rs` (test builds only), `error.rs`.

Lower crates: no source changes. `rust/Cargo.lock` gains the new crate.

## Left out, proofs run again 2026-12-30

`NT` below is `grep -v "\.test\."`.

| item | result of the proof |
|---|---|
| W8-01 | `createStreamingProgressTimeout`: orchestrator.ts only (:603 definition, :4371 comment, :4473/:4478 the old tail). `v2-agent-runner.ts:264` still destructures `clock: runClock` as a required member. The `git log -S` step says nothing here: this clone is shallow. |
| W8-02 | `synthesizeGoalExecutionResult`: the definition and the comment in `engine/synthesis.ts:8`. |
| W8-03 | definitions, the `registerDynamicTool`/`unregisterDynamicTool` callbacks and declarations, the optional `getAgentCoreFlagSet` of `runner-factory.ts`; `agentCoreFlagSet` is stored, returned and named in comments. No caller. |
| W8-07 | `projectPathOverride`/`workingDirectoryOverride`: two interface declarations and the reads; no assignment. |
| W8-14 | `applyWriteHookToToolResult`: the definition and `tests/vault/orchestrator-write-hook.test.ts`. |
| W8-17 | `taskClassifier` is built in the field initialiser (:1090); `resolveSupervisorFallbackPath` returns `"direct_worker"`. |

## Await points

Every `await` of the original is one `.await` here (`start(..)` for an async callee); none added,
none removed. A function not listed is a plain `fn`.

| function | awaits, in order |
|---|---|
| `with_liveness_heartbeat` | the call |
| `run_proactive_goal_decomposition` | the decomposition; on a provider outage, the notice |
| `proactive` | decompose under the heartbeat, the plan message |
| `run_reactive_goal_decomposition` / `reactive` | the decomposition / decompose under the heartbeat, the plan message |
| `resolve_ask_user_clarification_intervention` | the clarification review |
| `deliver_post_setup_bootstrap` | the send, the pending-state write |
| `continue_from_checkpoint` | the load (by task id or latest), the replay |
| `dispatch_replay` | the notice; `store.clear`; the replayed run, observed through the same number of microtask turns as the original |
| `persist_checkpoint`, `save_budget_exceeded_checkpoint`, `save_rolling_checkpoint` | the store write |
| `with_task_execution_context` / `run_in_context` | the run |
| `drain_workspace_code_events` | the queued tail |
| `resolve_grounded_planning_prompt` | the planning `chat` |
| `evaluate_supervisor_admission` | grounding, the activation handler (or one yield for the absent one), `brain.execute`, the fallback announcement |
| `synthesize_user_facing_response` / `synthesize` / `synthesize_with_provider` | the synthesis `chat` |
| `hot_load_skill` | the loader |

## Release points

`releaseRunScopedState` runs where the original calls it: at the exit of the outermost
`with_task_execution_context` of a run, not on drop.

## For W8-AG2

- `agents/orchestrator/mod.rs` has `#![allow(dead_code)]` for the fields and helpers only the second
  half reads. Remove it.
- `Orchestrator::new` panics on any tool until `registerTool` is there.
- Replace every stub in `ag2.rs`: `registerTool`, `chatWriteHost`, `handleMessage`,
  `normalizeInteractiveText`, `recordAuxiliaryUsage` (engine), `recordRuntimeArtifactEvaluation`,
  `runVisibilityReview`, `executeToolCalls`, `phaseRefuses`, `buildStructuredProgressSignal`,
  `buildRunResponse`, `settleRunResponse`, `recordInRunTrajectoryCredit`, `maybeCompactSession`,
  `buildTaskAwareProvider`, `buildToolBatchProgressSignal`, `maybeUpdateUserProfileFromPrompt`,
  `emitToolResult`, `runProactiveGoalDecomposition`, `runReactiveGoalDecomposition`,
  `buildFreshRunSession`. Signatures marked `()` are placeholders.
- `ToolExecutionOptions` is the struct of `sb-turn`. The original's `goalContext`, `projectPath` and
  `sourceProjectPath` of that interface are not all in it; `ToolCallGateContext` carries
  `goal_context`.
- Cases listed as left to W8-AG2 in `ported-tests.txt`, and those earlier units left for this file:
  W5-LRN2 (correction detector, failure archive), W6-SESS (live task turn, provider failure notice),
  W7-TURN1 (failure log preview), W6-GOAL (checkpoint replay through the command handler).

## Where the Rust differs in form

- `WorkerUsageEvent` of the contracts has no `model`: the supervisor's usage event drops it.
- `onPlanningUsage` with an undefined usage cannot be expressed.
- A closed store is replayed with a store that was never initialised.
- Active provider info without a provider name cannot be built with the Rust types.

## Proof

Recorded from the original with Node 26.15.0, fixtures in `rust/fixtures/sb-agent/W8-AG1/`: world 24,
admission and synthesis 79, recovery 45, goals 24, scope and clarification 19, smaller members 36.
The system prompt and the tool definition list are compared byte for byte. Tool registration in the
replays comes from a stand-in that registers what the original recorded, until W8-AG2.
Not recorded: admission with a unified budget manager that has headroom, and
`drainWorkspaceCodeEvents` (only W8-AG2's `emitToolResult` fills the queue).
`ported-tests.txt` lists every original case.

The recordings found one porting error, fixed: a resubmitted task whose run failed was swallowed
instead of surfacing as an unhandled rejection.
