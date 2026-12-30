# W8-AG1 port record

- Start: Sat Dec 26 22:33:27 UTC 2026

## Files

`rust/crates/sb-agent/src` (new crate):

| original | Rust |
|---|---|
| `orchestrator.ts` 1-3301 | `agents/orchestrator/{mod,shell,tool_view,base_prompt,supervisor_admission,synthesis,run_scope,tool_breaker,recovery,path_grants,dependency_setup,multimodal}.rs` |
| `orchestrator-free-helpers.ts` | `agents/orchestrator_free_helpers.rs` |
| `orchestrator-goal-decomposition.ts` | `agents/orchestrator_goal_decomposition.rs` |
| `tool-call-cancel.ts` | `agents/tool_call_cancel.rs` |
| `liveness-hub.ts` | `agents/liveness_hub.rs` |

Also: `engine_shell.rs` (what the constructor hands to `AgentEngine`), `engine_bridge.rs` (the class's
own forwards into the engine and `portOnEpochRollover`), `ag2.rs` (stubs and test hooks for the
second half), `test_access.rs` (test builds only), `error.rs`. `AgentCorePortRunContext` is
`sb-engine`'s `EngineRunContext`.

Lower crates: two additive changes, and the type of `sb-prompt`'s
`ContextBuilderDeps.active_goal_trees`, now a `LinkedHashMap` (see Check; `sb-prompt` gains the
`hashlink` dependency). `sb-engine`'s `SetupDeps` gains `live_tool_read_only`, a default
method that returns `None` (made by the check below), and the allowlist of `sb-budget`'s billed-call
tripwire test lists the two direct provider calls of this crate, as the original's lists those of
`orchestrator.ts`. `rust/Cargo.lock` gains the new crate.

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

The option `dmPolicyConfig` is left out too: only orchestrator.ts names it (:1180 declaration, :1278
read), and `DMPolicy::new()` of the lower crate takes no settings.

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
| `EngineShell::clear_run_checkpoint` | the store's clear, then the two turns an `async` arrow takes to adopt it |
| `EngineShell::with_task_execution_context` | the run |

## Release points

`releaseRunScopedState` runs where the original calls it: at the exit of the outermost
`with_task_execution_context` of a run, not on drop.

## The engine's dependencies

`new AgentEngine({ .. })` (orchestrator.ts:1356-1484) is `EngineShell`: one trait method for each
key, under the key's name in snake case. The class holds no port and no shell, so no `Rc` cycle.
Keys that differ in form:

| key | Rust |
|---|---|
| `runResponse`, `settleRunResponse` | `run_response`, `settle_run_response` |
| `unifiedBudgetManager`, `taskConfig`, `maxIterations`, `streamInitialTimeoutMs`, `streamStallTimeoutMs` | `budget_deps` |
| the eight `loop*` thresholds | `loop_thresholds` |
| `consensusManager` | `consensus_manager`, `consensus_mode` |
| `clearRunInstinctCredits`, `noteGuidanceShown`, `clearRunCheckpoint`, `emitPlainLoopStep` | written out in `engine_shell.rs`, as the closures of the constructor |
| `createGateway` | `create_gateway`, a stub: `silentStream` is the second half's |

The port also asks for `random_uuid`, `chat_work` (the original's `chatWorkStore()`, here the store
of `chatWriteHost`) and the provider manager's `get_catalog_snapshot` (the options now take a
`dyn EngineProviderManager`).

## For W8-AG2

- `agents/orchestrator/mod.rs` has `#![allow(dead_code)]` for the fields and helpers only the second
  half reads. Remove it.
- `Orchestrator::new` panics on any tool until `registerTool` is there.
- Replace every stub in `ag2.rs`: `registerTool`, `chatWriteHost`, `handleMessage`,
  `normalizeInteractiveText`, `recordAuxiliaryUsage` (one forward to
  `accounting::record_auxiliary_usage`), `recordRuntimeArtifactEvaluation`, `runVisibilityReview`,
  `executeToolCalls`, `phaseRefuses`, `buildStructuredProgressSignal`, `buildRunResponse`,
  `settleRunResponse`, `recordInRunTrajectoryCredit`, `maybeCompactSession`,
  `buildTaskAwareProvider`, `buildToolBatchProgressSignal`, `maybeUpdateUserProfileFromPrompt`,
  `emitToolResult`, `runProactiveGoalDecomposition`, `runReactiveGoalDecomposition`,
  `buildFreshRunSession`, and `create_gateway` over `silentStream`.
- `createAgentCorePort` is `create_agent_core_port(Rc::new(EngineShell(self)))`.
- `ToolExecutionOptions` is the struct of `sb-turn`. The original's `goalContext`, `projectPath` and
  `sourceProjectPath` of that interface are not all in it; `ToolCallGateContext` carries
  `goal_context`.
- Cases listed as left to W8-AG2 in `ported-tests.txt`, and those earlier units left for this file:
  W5-LRN2 (correction detector, failure archive), W6-SESS (live task turn, provider failure notice),
  W7-TURN1 (failure log preview), W6-GOAL (checkpoint replay through the command handler).

## Where the Rust differs in form

- `renderInteractiveResilienceEvent` returns the engine's error where a message cannot be built.
- The worker tool list of the context builder and the system prompt handed to the engine answer with
  a fallback (an empty list, the prompt as last built) where the original would throw: with no
  logger, or with an identity time that cannot be written.
- `onPlanningUsage` with an undefined usage cannot be expressed.
- A closed store is replayed with a store that was never initialised.
- Active provider info without a provider name cannot be built with the Rust types.

## Proof

Recorded from the original with Node 26.15.0, fixtures in `rust/fixtures/sb-agent/W8-AG1/`: world 24,
admission and synthesis 79, recovery 45, goals 24, scope and clarification 19, smaller members 36,
the wired engine 20 (no stand-in for any usage, trace or outcome record; the epoch rollover over
continued or not, strategy or none, three loop-tracker states).
The system prompt and the tool definition list are compared byte for byte. Tool registration in the
replays comes from a stand-in that registers what the original recorded, until W8-AG2.
`renderInteractiveResilienceEvent` forwards to the engine's function, which `W7-ENG2` records.
Not recorded: a whole run of the port (it needs `silentStream`), admission with a unified budget manager that has headroom, and
`drainWorkspaceCodeEvents` (only W8-AG2's `emitToolResult` fills the queue).
`ported-tests.txt` lists every original case.

The recordings found one porting error, fixed: a resubmitted task whose run failed was swallowed
instead of surfacing as an unhandled rejection.

## Check

Compared: 201 inputs of the check's own, recorded from the original and replayed by this crate's
tests in place of the committed ones: recovery 44, admission and synthesis 54, world 23, scope 15,
smaller members 31, goals 16, the wired engine 18. All replay equal. Two replay helpers were widened
for that run only (the MCP fields of the dependency status, a framework section with a lone
surrogate), and the times written into the checkpoint rows were set to a date already past. All of
the original in scope was read against the Rust.

Found by reading, and repaired, each with a test in `tests/live_tools_test.rs`:

- The run's control-loop tracker asked a copy of the tool metadata taken at setup. The original asks
  the live map, so a `unity_*` writer added during a run ends a read-only streak.
- The intervention dependencies held a copy of the clarification context's tool metadata; the
  original's holds the live map.

Removed: `AgentError::to_js_string`, which nothing called.

Found the same way and repaired: `ContextBuilderDeps.active_goal_trees` was a copy made when the
context was built. The original passes its live map and reads it after the memory layers were
awaited. The field of `sb-prompt` is now the `Rc<RefCell<LinkedHashMap>>` the class shares with
`sb-session` (the owner allowed this change of type in a lower crate). Test:
`live_tools_test::open_tasks_show_the_goal_tree_held_when_the_section_is_written`.

## Gates

Linux, Node 26.15.0, the workspace after the merge of `origin/feat/rust-next` at `a7b61211`, with
`claude`, `codex`, `gh` and `npm` faked on PATH (the fake `npm` passes on `--version` and `root`):

- `cargo fmt --check`: clean.
- `cargo clippy --all-targets -- -D warnings`: clean.
- `cargo test --no-fail-fast`: 14214 passed, 1 failed, 13 ignored.

The failure is not this unit's and is open: `sb-channels`, `edges_w3_ch3::the_edges_are_the_originals`,
case 39 ("socket an ack after the server asks to reconnect"), the original gave `closed 1000 0s`,
Rust gave `closed 1000 1s`. It failed the same way three times when run alone. It passed in the
earlier workspace runs of the same day; since then nothing under `sb-channels` or its fixtures
changed, and no crate of this unit is among its dependencies. The cause was not looked for.

The seven recordings of this unit replayed to identical bytes on the original under a loaded
machine; `provider-key-literals.test.ts` passes. Nothing was run on macOS.

- End: Wed Dec 30 14:56:15 UTC 2026
