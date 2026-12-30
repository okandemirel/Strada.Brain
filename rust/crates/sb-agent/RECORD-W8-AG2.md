# W8-AG2: orchestrator shell, second half

- Start: Wed Dec 30 12:06:53 UTC 2026

Scope: `src/agents/orchestrator.ts` lines 3302-6490 into `sb_agent::agents::orchestrator`.

## Where each split landed

The split's `intake::turn_pipeline` and `run::interactive_driver` are flat modules, as the
first half's are.

| Rust file | Members |
| --- | --- |
| `shell_turn.rs` | handleMessage, chatWriteHost, dispose, cleanupSessions, maybeUpdateUserProfileFromPrompt, directiveRefused, goalDecompositionDeps, the two goal decompositions, the vault write hook (extractWriteToolPath is `write_tool_path`), getAgentCoreClock, createAgentCorePort, buildFreshRunSession |
| `turn_pipeline.rs` | processMessage, recordInRunTrajectoryCredit |
| `interactive_driver.rs` | isSelfManagedInteractiveMode to buildTrajectoryReplayContext: the write review, progress signals, interactive tool calls (reviewShellCommandWithProvider is `review_shell_command`) |
| `tool_execution.rs` | executeToolCalls, executeSingleToolCall, the gate chain, isParallelSafeToolCall, phaseRefuses, isWriteOperation |
| `feedback.rs` | recordRuntimeArtifactEvaluation (getRuntimeArtifactMatchKey is `sb_prompt`'s `match_key`), emitToolResult |
| `compaction.rs` | maybeCompactSession, compactSessionAfterHardTimeout, normalizeSessionForCall, withCompactionSummary |
| `turn_call.rs` | classifySilentStreamResponse, isProviderRefusal, silentStreamFallback, silentStream |
| `run_scope.rs` | buildRunResponse, settleRunResponse, noteRunWarning |
| `dependency_setup.rs` | handleDepsSetup, handleModulesPrompt, the engine shell's forwards |
| `synthesis.rs` | recordAuxiliaryUsage, buildTaskAwareProvider |
| `tool_view.rs` | registerTool |

`findModuleTwin` is `sb-workspace`'s; no second copy.

W8-19 (the orchestrator's side of trajectory-level credit) is
`record_in_run_trajectory_credit` in `turn_pipeline.rs`, marked there.

## Left out, with the proof run again on this branch

- W8-01, the old stream watchdog and the arm without a run clock; the run clock is required.
  `grep -rn createStreamingProgressTimeout src web-portal/src scripts | grep -v "\.test\."`
  finds `orchestrator.ts` only; `grep -n "clock: runClock"
  src/agent-core/runner/v2-agent-runner.ts` finds :264. The `git log -S` step says nothing: the
  clone is shallow. A hung stream still ends at the clock's ceiling (`replay_turn`, case "a
  hung stream ends").
- W8-02, goal-result synthesis and resolvePersonaContent. `grep -rn
  synthesizeGoalExecutionResult src web-portal/src scripts | grep -v test` finds the definition
  and one comment.
- W8-03, dead members: tryRouteThroughSupervisor, getProviderManager, getCapabilityRegistry,
  agentCoreFlagSet, the registerDynamicTool/unregisterDynamicTool callbacks, two comment
  banners. The `grep -rnE` of those names over `src` (tests aside) finds only their
  definitions, the two callbacks and their optional fields in `tool-core.interface.ts`.
- W8-21, runVisibilityReview is one forward to the engine's: `sed -n 5051,5066p
  src/agents/orchestrator.ts`; its one use is the callback at :3175.

## Folded or not expressible

- `requiresBridge` of a tool's intrinsic metadata stays false: the Rust `ToolMetadata` has no
  such field and no tool in `src` declares it.
- `IOStrategy::deliver_final` is not called (W7-17), and the recorded background runs skip
  `heartbeat` and `intent.ack` events (W7-15): one heartbeat fewer in the engine port moves the
  acknowledgement to another turn.

## Changes outside this unit's files (all additive)

| Crate | Change |
| --- | --- |
| `sb-contracts` | `Channel::can_request_confirmation`, default `None` |
| `sb-channels` | `HubChannel` answers it from its own method (another unit's file) |
| `sb-turn` | `result_sanitizer::metadata_object` is public |
| `sb-verify` | re-export of `user_explicitly_asked_for_plan` |
| `sb-engine` | `progress_language` is public; `EngineProviderManager::task_aware_seats`, default none |
| `sb-prompt` | artifact ledger `match_key` is public and re-exported |
| `sb-rt` | `Task::ptr_eq` |
| `sb-budget` | a tripwire row for `turn_call.rs` (two model-turn calls; the original's list covers them) |

`sb-agent` depends now also on `sb-tools`, `sb-workspace`, `sb-sqlite` and `async-trait`.

In the first half's files: `Orchestrator` lost two fields it only held
(`re_retrieval_config`, `pending_resume_trees`) and gained `env`, `chat_work` and
`vault_write_hook`; `OrchestratorOptions` gained `env` and `chat_work`; the module's
`allow(dead_code)` is gone; its stand-in test hooks went with the members they stood for.

## Recorded cases

`fixtures/sb-agent/W8-AG2/turn.ts` records whole turns of the original; `tests/replay_turn.rs`
replays them. A case holds what reached the channel, each provider call, the tools run, events,
the workspace events, the log lines at debug, what memory was given, the session file and, where
asked, the trajectory and metric rows. Masked: ids, instants, the run's folder and what follows
its length. A call's messages are kept as a hash in the long runs. A session file is not
compared where two messages are sent together: the original's two writes race.

`fixtures/sb-agent/W8-AG2/held.ts` is a second set, chosen apart from the first, replayed by
`tests/replay_held.rs`: 93 cases over the same world (`world.ts`). `gates` drives
`executeToolCalls` directly, `awaits` calls single methods, `turns` runs whole messages. Among
the turns is a session large enough for a hard timeout to compact it. Most `gates` and all
`awaits` cases record microtask counts. An async function that returns a promise settles one tick
after that promise when it was still pending, two when it had settled: `returned` in
`orchestrator/mod.rs`.
