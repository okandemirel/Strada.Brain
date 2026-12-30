# W8-TSK3: chat command handler

- Start: Wed Dec 30 18:11:38 UTC 2026

# Port record: W8-TSK3, the chat command handler

## Files

`src/tasks/command-handler.ts` (2,134 lines) is `sb_tasks::tasks::command_handler`:

| file | holds |
| --- | --- |
| `mod.rs` | module lines and the public names |
| `access.rs` | who the caller is, which tasks they may act on, the refusals |
| `commands/dispatch.rs` | the handler, its wiring, the one dispatch, `/help` |
| `commands/tasks.rs` | task, daemon, agent and run commands |
| `commands/model_routing.rs` | `/model`, `/routing` |
| `commands/autonomy.rs`, `persona.rs`, `vault_shell.rs`, `campaign.rs` | the commands of those names |
| `recovery.rs` | `/retry`, `/continue`, recovery phrases, checkpoint resume |
| `budget_parse.rs`, `format.rs` | token budgets, task texts |
| `ports.rs` | the slices of lower services the handler calls, so a test can stand in |

Lines of each Rust file: `mod.rs` 21, `access.rs` 407, `commands/mod.rs` 11, `commands/dispatch.rs` 319, `commands/tasks.rs` 574, `commands/model_routing.rs` 504, `commands/autonomy.rs` 112, `commands/persona.rs` 144, `commands/vault_shell.rs` 178, `commands/campaign.rs` 207, `recovery.rs` 453, `budget_parse.rs` 58, `format.rs` 134, `ports.rs` 490; 3,612 together.

`ChatCaller` and `ChatCommandGate` are sb-contracts' own; `CommandHandler` implements its `CommandGate`.
The fixed paragraph of `/agent` (W8-11, on the owner list) is in a marked block of its own.

## Left out or folded (W8-10)

`hasStartWatch` (command-handler.ts 259-261) is folded into `IVault::start_watch`, which already answers
whether the vault can watch. The proof, run again on this branch:
`grep -rn "function hasStartWatch" src --include=*.ts` names `tasks/command-handler.ts:259` and
`agents/tools/vault-init-tool.ts:58`, the same test. Nothing else of this unit is left out.

## Changes outside this unit

- `sb-acceptance`: feature `test-hooks`, with `MilestoneStatusSnapshot::bare` behind
  `cfg(any(test, feature = "test-hooks"))`; a dev-dependency of sb-tasks turns it on.
- `sb-tasks`: dev-dependencies on `sb-engine` and `sb-orchestrate` (tests build a real orchestrator and agent manager)
  and on `sb-agent` with `test-hooks`, whose test support `owner_rule_orchestrator_test` includes by path;
  `tasks/message_router.rs` gained a `#[cfg(test)]` module line for the one case that reads the router's
  cooldown map.
- `sb-goals` (additive): `ReplayTasks::try_get_status`, `try_find_lineage_root_id`,
  `try_find_latest_lineage_task`, `TaskEvents::try_on`, `try_latest_attempt` and `try_running_attempt`. Their
  defaults call the methods that were there; the crate's own replay functions use the new ones, so that what
  throws there reaches the command, as in the original. `TaskManager` overrides them.
- `sb-tasks`, not additive: `start`, `stop` and `get_daemon_status` of `HeartbeatLoopRef` return a `Result`, for
  the same reason.

## Proof

- Recording: `rust/fixtures/sb-tasks/W8-TSK3/` (`record-world.ts`, `scenarios.json`, `world.json`), replayed by
  `tests/command_handler_replay.rs`, which also holds the table test over `TaskCommand::ALL`.
- `held-scenarios.json` and `held.json` there: odd arguments, a service that throws at each call, and commands run at
  the same time, with the turns of the queue each takes. Every scenario of both starts at one fixed date.
- The two `await import()` name modules that are already loaded and take seven turns, on both sides.
- Ported and closed cases: `rust/fixtures/sb-tasks/W8-TSK3/ported-tests.txt`.
- `held.json` runs a real `sh` for `/run`, with builtins only (`echo`, `true`, `exit`).
- No case depends on the platform.

## Await points

Each async function of the original with the number of its awaits and what each waits for, in order. The port
keeps each as a `.await` (or a `yield_now` where the original awaits something that is ready).

- `refusedForCaller` (1): sendText
- `handle` (23): refusedForCaller, handleStatus, handleCancel, handleTasks, handleDetail, handleHelp, handlePause, handleResume, handleModel, handleGoal, handleAutonomous, handlePersona, handleDaemon, handleAgent, handleRouting, handleToken, handleRetry, handleContinue, handleVault, handleCampaign, handleMeasure, handleGuardian, handleRun
- `handleStatus` (5): sendText, sendMarkdown x2, sendText, sendMarkdown
- `handleCancel` (4): sendText x4
- `handleTasks` (2): sendText, sendMarkdown
- `handleDetail` (3): sendText x2, sendMarkdown
- `handleGoal` (4): sendText, handleTasks, handleCancel, sendText
- `handleHelp` (1): sendMarkdown
- `handleVault` (4): handleVaultStatus, handleVaultSync, handleVaultInit, sendText
- `getVaultRegistryOrNotify` (1): sendText
- `handleVaultStatus` (4): getVaultRegistryOrNotify, sendText, vault.stats, sendMarkdown
- `handleVaultSync` (4): getVaultRegistryOrNotify, sendText, vault.sync, sendMarkdown
- `handleVaultInit` (7): getVaultRegistryOrNotify, sendText, registry.createAndRegister, init, vault.startWatch, sendText x2
- `handleRun` (7): sendText x2, requestWriteConfirmation, sendText, tool.execute, sendMarkdown x2
- `handlePause` (4): sendText x4
- `handleResume` (7): sendText x7
- `handleModel` (16): sendText, sendMarkdown x2, sendText x2, import, sendMarkdown, sendText, sendMarkdown, sendText, applyProviderSelection, sendMarkdown x2, sendText, applyProviderSelection x2
- `applyProviderSelection` (3): sendText x2, sendMarkdown
- `handleAutonomous` (1): runAutonomousCommand
- `handlePersona` (14): sendText, sendMarkdown x2, sendText x2, sendMarkdown, sendText x4, soulLoader.deleteProfile, sendMarkdown, sendText x2
- `handleDaemon` (12): sendText, sendMarkdown, sendText x8, sendMarkdown, sendText
- `handleAgent` (2): sendMarkdown, sendText
- `handleRouting` (6): sendMarkdown, sendText x3, sendMarkdown, sendText
- `handleToken` (6): sendText x4, sendMarkdown x2
- `handleRetry` (1): replayLastCheckpoint
- `handleContinue` (1): replayLastCheckpoint
- `replayLastCheckpoint` (11): sendText, replayableCheckpoint, sendText x2, refuseWhileRunning, sendText, orchestratorRef.resubmitBlockedTask, sendText, refuseWhileRunning, replayByHand, sendMarkdown
- `tryHandleImplicitRecovery` (9): replayableCheckpoint, refusedForCaller, sendMarkdown x3, triggerCheckpointResume, refuseWhileRunning, sendMarkdown, triggerCheckpointResume
- `triggerCheckpointResume` (3): refuseWhileRunning, replayByHand, sendMarkdown
- `refuseWhileRunning` (1): sendText
- `handleCampaign` (12): handleMeasure, sendText, campaignStatusSource.cancelByCommand, campaignStatusSource.reviveByCommand, sendText x3, campaignStatusSource.waiveByCommand, sendText, sendMarkdown, sendText, sendMarkdown
- `handleMeasure` (4): sendText, import, sendText, sendMarkdown
- `handleGuardian` (2): sendText, sendMarkdown

The port's helpers carry these awaits: `dispatch` and `handle_command` those of `handle`; `run_shell` the
`tool.execute` of `handleRun`; `init_vault` those of `handleVaultInit` from `createAndRegister` on;
`find_checkpoint`, `resubmit_blocked` and `replay` those of `replayLastCheckpoint`; `implicit_recovery` those of
`tryHandleImplicitRecovery`; `say`, `say_js`, `markdown` and `markdown_js` the sends.

- End: Wed Dec 30 22:03:42 UTC 2026
