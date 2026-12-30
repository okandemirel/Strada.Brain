- Start: Wed Dec 30 10:18:29 UTC 2026

# W8-TSK1: the task system front

Crate `sb-tasks`: task manager, message router, intent parser, progress reporter, auto-resume and
the small task modules. `tasks/command-handler.ts` is not ported: the router reaches it through
`sb_contracts::traits::CommandGate`.

## Files

| Original (`src/tasks/`) | lines | Rust (`src/tasks/`) | lines |
|---|---|---|---|
| auto-resume.ts | 227 | auto_resume.rs | 261 |
| autonomous-command.ts | 149 | autonomous_command.rs | 247 |
| block-announcement.ts | 54 | block_announcement.rs | 88 |
| budget-wait.ts | 7 | budget_wait.rs | 6 |
| index.ts | 40 | only module lines (`lib.rs`, `mod.rs`) | 25 |
| lineage-state.ts | 47 | lineage_state.rs | 105 |
| message-router.ts | 454 | message_router.rs | 620 |
| mission-wake.ts | 30 | mission_wake.rs | 39 |
| node-outcome-summary.ts | 42 | node_outcome_summary.rs | 55 |
| orchestrator-intent-parser.ts | 334 | orchestrator_intent_parser.rs | 337 |
| pending-question.ts | 80 | pending_question.rs | 121 |
| prior-progress.ts | 12 | prior_progress.rs | 36 |
| progress-reporter.ts | 428 | progress_reporter.rs, progress_reporter/narrative.rs | 604 |
| provider-bench-notice.ts | 83 | provider_bench_notice.rs | 133 |
| recovery-phrasing.ts | 80 | recovery_phrasing.rs | 195 |
| replan-context.ts | 19 | replan_context.rs | 37 |
| task-manager.ts | 1100 | task_manager/{mod, lifecycle, events, submission, continuation, replay_prompt, recovery, queries, traits}.rs | 1756 |
| terminal-message.ts | 69 | terminal_message.rs | 62 |

Also `heartbeat_loop_ref.rs` (30): `HeartbeatLoopRef`, declared in the original's
`command-handler.ts`; the unit that ports that file uses this one. `error.rs`, `js.rs`, `lib.rs`: 174.

The owner-list item W8-18 (skipping the heartbeat after a narrative; nothing connects it) is in
`progress_reporter/narrative.rs`, plus the `last_narrative_at` field and its one use in
`maybe_send_live_status`.

## Left out

Nothing of the 18 files.

## Changes to lower crates (additive)

- `sb-rt`, `NodeEmitter::emit_each`: calls every listener and hands each error to a closure, for
  `TaskManager.emitTerminal` (`rawListeners`).
- `sb-contracts`, two provided methods on `CommandGate`: `try_handle_implicit_recovery` (default
  `false`) and `handle_object_member` (default does nothing; the detector's `constructor` and
  `__proto__`). The command handler's unit overrides both.

## Where the port differs in form

- The contract's `ProgressSink` returns nothing, so an `addProgress` that throws inside the sink
  ends there; in the original it reaches the caller of the sink.
- `ReplayTasks` reads that cannot return an error log one debug line and give `None`; the `try_`
  reads beside them (W8-TSK3) return it.
- `get_logger_safe` stands where the original calls `getLogger()`.
- `setMaxListeners(20)` (only a warning) and "listeners are called with the emitter as `this`"
  have nothing to port.
- `ITaskManager` of `orchestrator_contract` is not implemented for `TaskManager`: only a test uses
  it on this base. The orphan rule leaves that impl to this crate; a unit that needs a
  `TaskManager` behind that trait adds it here or wraps the manager.
- The router and the autonomous command take `chatWorkStore()` as a closure (`ChatWork`) given at
  construction.

## Await points

Every other function is synchronous, as in the original. `void f()` is `detach`, or a `start`
whose task is dropped. A call on a port is awaited through `js::awaited`, which adds the tick
`await` takes after a settled promise.

- `runAutonomousCommand`: the one `sendText` of each branch; `resolveAutonomousModeWithDefault`
  (status); `setAutonomousMode` before the reply (on, off).
- `MessageRouter.preRoute`: `route` (command), `tryHandleIncoming`, then the returned
  `tryImplicitRecovery`.
- `MessageRouter.route`: `sendStartupNotice`; command: `flushPendingChat`, `commandHandler.handle`;
  else `tryHandleIncoming` (then `flushPendingChat`), `tryImplicitRecovery` (then
  `flushPendingChat`).
- `tryImplicitRecovery`: `tryHandleImplicitRecovery`. `sendStartupNotice`: `sendMarkdown`.
- `flushPendingChat`: itself for each sender's batch, or `sendBurstOrQueueNotice`, which awaits
  `sendChannelNotice`.
- `ProgressReporter.maybeSendLiveStatus`: `sendStreamingStatus` or `sendChannelNotice`.
  `sendStreamingStatus`: `sendChannelNotice`, or `startStreamingMessage` (then
  `sendChannelNotice` without an id), `updateStreamingMessage`, and `sendChannelNotice` after a
  failure.
- `announceCredentialBench`: `sendChannelNotice`, once a chat.
- `TaskManager`: no async function; `pauseTask` detaches the checkpoint save.

## Proof

- `tests/replay_pure.rs`: 2239 cases from `record-pure.ts` (`SB_SEED` draws others).
- `tests/replay_world.rs`: the scenarios of `scenarios.json`, recorded by `record-world.ts`; per
  operation the events, calls, return values and log lines, at the end the database rows; an
  operation with `ticks` also records on which microtask each of them happened. A
  checker adds scenarios to that file and records again.
- `tests/task_control.rs`: the manager behind `TaskControl`.
- A limit of the recorder: its fake clock runs timers due at the same millisecond in the order
  they were set, where Node goes by timer list. No committed scenario depends on the difference.
- One await has no test that can see it: the last one of the progress reporter's failure
  fallback, after which nothing runs.
- Start-up recovery on a recorded database: `recovery-input.db`, written by the original classes,
  in the scenario "recovery on a recorded database".

## Checks

An independent checker ran inputs of its own on both sides; what differed is repaired, each with
a case or test of its own.

After merging `feat/rust-next`, in `rust/` on Linux with Node 26.15.0: `cargo fmt --check` and
`cargo clippy --all-targets -- -D warnings` clean, `cargo test` 14350 passed, 0 failed, 13 ignored
(none of them of this crate). `provider-key-literals.test.ts` passes. The recordings came out the
same when made again with 50 busy processes, and the crate's tests passed under that load.

The three workspace gates were run again after the last tests were added and the base merged again:
`cargo test` 14369 passed, 0 failed, 13 ignored; this crate 140 passed. The one base commit merged
after that changes a test of `sb-app`, which was run alone (47 passed).

Not run: macOS. Not ported: `tasks/command-handler.ts` and the cases `ported-tests.txt` lists as
left.

- End: Wed Dec 30 14:48:51 UTC 2026
