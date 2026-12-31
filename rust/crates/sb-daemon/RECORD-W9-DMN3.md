# RECORD W9-DMN3

- Start: Wed Dec 30 19:46:56 UTC 2026

## Files

Under `rust/crates/sb-daemon/src/agent_core/`, one per original of the same name under
`src/agent-core/`.

| original | lines | Rust | lines |
|---|---|---|---|
| agent-core.ts | 825 | agent_core.rs | 1249 |
| agent-core-types.ts | 61 | agent_core_types.rs | 177 |
| observation-engine.ts | 145 | observation_engine.rs | 156 |
| observation-types.ts | 64 | observation_types.rs | 87 |
| priority-scorer.ts | 91 | priority_scorer.rs | 125 |
| reasoning-prompt.ts | 233 | reasoning_prompt.rs | 286 |
| observers/build-state-observer.ts | 113 | observers/build_state_observer.rs | 137 |
| observers/git-state-observer.ts | 185 | observers/git_state_observer.rs | 382 |
| observers/trigger-observer.ts | 73 | observers/trigger_observer.rs | 133 |
| observers/user-activity-observer.ts | 55 | observers/user_activity_observer.rs | 82 |
| observers/index.ts | 8 | observers/index.rs | 10 |
| agent-notifier.ts (W9-03) | 107 | agent_notifier.rs | 119 |
| observers/file-watch-observer.ts (W9-03) | 57 | observers/file_watch_observer.rs | 115 |
| observers/test-result-observer.ts (W9-03) | 52 | observers/test_result_observer.rs | 109 |

Also `mod.rs`, `observers/mod.rs`, `log.rs`, and one module line in `lib.rs`.

W9-03 (written and never wired) is three modules of its own and the marked blocks in `mod.rs`,
`observers/mod.rs` and `observers/index.rs`; removing them cuts nothing else.

## Left out (W9-05)

`isTickInFlight`, `getRuntimeOverrides`, `ObservationEngine.getDeferredCount`. Proof, run again:
`grep -rnwE "resetTrigger|unregister|getLastDigestTime|fallbackChatId|getLastError|isTickInFlight|getRuntimeOverrides|getDeferredCount" src --include=*.ts | grep -v test`
shows definitions only for the three; the other hits are `unregister` of unrelated registries.

The `taskId` fallback for a task without a title is not there: `Task.title` is not optional in
`sb-contracts`.

## Changes outside this unit's files

- `sb-contracts` `traits.rs`: `TaskControl` gained three provided methods, `list_tasks` (default:
  empty), `count_active_foreground_tasks` (default: `None`, a manager that has none) and
  `submit_text` (default: `submit` with the text made well-formed).
- `sb-tasks` `tasks/task_manager/traits.rs`: the three implemented over `TaskManager`.
- `sb-daemon` `Cargo.toml`: depends on `sb-kernel`, `sb-learning`, `sb-verify` (was dev only);
  a `test-hooks` feature (gates `GitStateObserver::refresh_now`); dev-dependencies for the tests.
- `sb-daemon` `tests/common/world.rs` (W9-DMN1): `task` is now `pub`.

## Shape

- Nothing constructs `AgentCore` in the product yet: the wiring is `core/bootstrap.ts`, not part
  of this unit. `AgentCore` implements the `AgentCoreLoop` the heartbeat takes.
- What the original reaches as process globals is passed in: the provider health registry
  (`AgentCoreParts.health`), the git runner, the build state reader.
- `MaterializingManager` is the part of `ProviderManager` the loop asks.
- A goal is submitted through `TaskControl::submit_text`, which keeps a lone surrogate.

## Await points

In the order of the original; a call that is `start(f()).await` is an `await f()`.

- `tick`: `run`, once. `AgentCoreLoop::tick`: `tick`.
- `run`: `deliver_held_for_operator` (only with a held message and a known chat); `score_all`;
  the retriever's `get_insights_for_task` (with a retriever); the billed reasoning call;
  `send_to_operator` in the `notify` arm and in the `escalate` arm (each only when not put off).
- `send_to_operator`: `channel.send_text` (only with a chat known).
- `deliver_held_for_operator`: `send_to_operator`, once per held message.
- the unparsed-reasoning warning: `send_to_operator`, started and not awaited.
- the outcome check: not async. The learning metrics are recorded after the ticks of the
  original's dynamic `import()`, detached; each `record_outcome` is started, its failure logged
  by a detached reader.
- `PriorityScorer::score_all`: the retriever, once per observation, in order.
- git observer: `collect` starts `refresh` and does not wait; `refresh` awaits the git run. The
  next refresh may start two microtasks after one ends (`.catch().finally()`).
  `refresh_now` (test-hooks) awaits `refresh`.
- notifier: `notify_action` / `notify_observation` await `send`, which starts `send_text` and
  awaits it.
- git observer, after the run: the in-flight flag clears one microtask later (`.catch().finally()`).
- `ObservationEngine`, the other observers, the prompt and the parser are synchronous.

## Tests

- `tests/agent_core_replay.rs`: the cases recorded from the original in
  `rust/fixtures/sb-daemon/W9-DMN3/cases.json` (1112 cases: scripted ticks with the prompt's wire
  bytes, log lines, submissions and messages; parser, git, growth, policy and prompt cases).
  `SB_AGENT_CORE_CASES` points it at another recording; `record.ts` takes `SB_SEED`.
- `tests/agent_core_order_replay.rs`: the order of everything a tick does, against a chain of
  microtasks beside it, recorded by `record-order.ts` in `order.json` (47 worlds: sends, replies,
  the retriever and git held open, two ticks at once, the real router, selector and retriever).
  `SB_AGENT_CORE_ORDER` points it at another recording; the script takes `SB_SEED` and `SB_DRAWN`.
- `record.ts` is run directly (`node --import tsx`), not through `sb-replay/node/record.mjs`:
  its provider is the original's real client against a local sink that it listens on.
- The original's cases by name: `rust/fixtures/sb-daemon/W9-DMN3/ported-tests.txt`.
- The default git runner is run once, on a repository made for the test.

## Checker

An independent check on held-out inputs found three differences, repaired with tests: the cut goal
at `submit`, one missing await around the notifier's `send_text`, and the git refresh freeing its
flag one microtask early. Not checked: the adapters over the real `ProviderManager`,
`BudgetTracker` and `TriggerRegistry` beyond reading them; the microtask count of the original's
`import()` under plain Node (the port keeps the documented count under tsx).

- End: Thu Dec 31 00:25:38 UTC 2026
