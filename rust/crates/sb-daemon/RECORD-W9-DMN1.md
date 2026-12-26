# RECORD W9-DMN1

- Start: Sat Dec 26 14:13:17 UTC 2026

## Files and line counts

| Original (src/daemon) | lines | Port (rust/crates/sb-daemon/src/daemon) | lines |
| --- | ---: | --- | ---: |
| dedup/trigger-deduplicator.ts | 207 | dedup/trigger_deduplicator.rs | 146 |
| heartbeat-loop.ts | 1137 | heartbeat_loop/{mod, scheduler, budget_gate, gates, fire, breakers, jobs, events_and_state}.rs | 16, 573, 169, 215, 298, 86, 6, 286 |
| heartbeat-parser.ts | 530 | heartbeat_parser.rs | 403 |
| resilience/circuit-breaker.ts | 151 | resilience/circuit_breaker.rs | 112 |
| security/approval-queue.ts | 245 | security/approval_queue.rs | 284 |
| security/daemon-security-policy.ts | 153 | security/daemon_security_policy.rs | 102 |
| trigger-registry.ts | 76 | trigger_registry.rs | 50 |
| triggers/checklist-trigger.ts | 297 | triggers/checklist_trigger.rs | 292 |
| triggers/cron-trigger.ts | 133 | triggers/cron_trigger.rs | 114 |
| triggers/file-watch-trigger.ts | 336 | triggers/file_watch_trigger.rs | 397 |
| triggers/trigger-utils.ts | 39 | triggers/trigger_utils.rs | 26 |
| triggers/webhook-trigger.ts | 319 | triggers/webhook_trigger.rs | 244 |

Also `error.rs`, and `src/croner/{mod, pattern, date}.rs` (85, 540, 474): the parts of the
`croner` 10.0.1 npm package that the daemon calls.

Changed outside the crate, all additive, in sb-contracts:
- `daemon_types.rs`: `ITrigger` provided methods `pending_file_events`, `due_items`.
- `daemon_events.rs`: `ChecklistDueItem` fields `checked`, `schedule`, `multiline_description`.
- `traits.rs`: `TaskControl` provided methods `has_active_foreground_tasks`, `on`, `off`; type
  `TaskListener`; trait `AgentCoreLoop` (stands for `agent-core/agent-core.ts`).

Dev-dependencies: sb-retrieval is used by the real-watcher test only and is not in the unit's
list of allowed workspace dependencies. sb-turn, sb-verify, sb-config (autonomy scenario),
sb-sqlite, sb-replay and sb-records with `test-hooks` are.

## Not wired

The crate is not wired into the binary. The product has no `FileWatchBackend`; the adapter in
`tests/file_watch_trigger_real_watcher_test.rs` shows the mapping onto `sb_retrieval`'s
`NativeBackend`, which has no depth option, so `recursive: false` needs one when it is wired.
The budget tracker's storage trait is implemented over `sb_records`' `DaemonStorage` only in
the tests (`tests/common/world.rs`).

## Left out

W9-05: `reset`, `resetTrigger` (deduplicator), `unregister`, `clear` (registry), `getLastError`
(file watch), `getPendingEvents` (webhook; the file watcher's one stays, the loop calls it).
The proof was run again:
`grep -rnwE "resetTrigger|unregister|getLastDigestTime|fallbackChatId|getLastError|isTickInFlight|getRuntimeOverrides|getDeferredCount" src --include=*.ts | grep -v test`
shows definitions, comments and the `unregister` of other registries only.

Seven cases go with them; `rust/fixtures/sb-daemon/W9-DMN1/ported-tests.txt` names each.

## Owner list

W9-06, checklist hot reload, is ported as its own block in `checklist_trigger.rs`.

## Await points

- `HeartbeatLoop::tick`: the agent core's tick (`start(core.tick()).await`), only with an agent
  core set. Gates, fire and submit are synchronous.
- The timer callback of the loop: the tick. `consolidation cycle` and `deployment readiness
  check` are started at once and their outcomes handled detached, with one `yield_now` for each
  promise step of the original's chain.
- `HeartbeatLoop::shutdown`: all trigger disposals together (`sb_rt::all`); none with no trigger.
- `FileWatchTrigger::dispose`: the watcher's close.
- `ChecklistTrigger::dispose`, `WebhookTrigger::dispose`: await nothing; the work is done at the
  call and a ready value returned.

No other function of the unit is async in the original.

## Durable writes and crash matrix

All are single statements of daemon.db, outside any transaction of this unit. The writes of a
start, two approval requests, one approval, two task outcomes and three ticks (the first fires
both triggers, the second has its submission fail, in the third the other approval expires), in
the order `cargo test -p sb-daemon --test crash -- --nocapture` prints them:

1. replace daemon_state
2. insert approval_queue
3. insert approval_queue
4. update approval_queue
5. insert audit_log
6. delete approval_queue
7. delete trigger_fire_history
8. delete notification_history
9. delete deployment_log
10. delete budget_entries
11. replace daemon_state
12. insert trigger_fire_history
13. replace daemon_state
14. insert trigger_fire_history
15. replace circuit_breaker_state
16. replace circuit_breaker_state
17. delete approval_queue
18. delete trigger_fire_history
19. replace daemon_state
20. replace circuit_breaker_state
21. insert trigger_fire_history
22. update approval_queue
23. insert audit_log
24. delete approval_queue
25. delete trigger_fire_history
26. replace daemon_state
27. replace circuit_breaker_state
28. insert trigger_fire_history

The test kills each side before and after each of the 28 writes and lets the other side and
itself take over what is left, against the original doing both. All end with the same rows.
One difference is skipped on purpose: the original creates a `digest_state` table that nothing
uses and W4-REC1 left out. The random ids of approvals are blanked.

## Recorded and replayed

`rust/fixtures/sb-daemon/W9-DMN1`: `cron.json` (3741 cases, zone given per case),
`tick.json` (12 scenarios of the loop, 4 of them a week long, on an injected clock: decisions,
events, task submissions and daemon rows), `parser.json` (1961 cases), `loop_paths.json` (60
random worlds with restarts, consolidation, deployment checks, the agent core, both budget walls,
file bursts and failing writes, and one interrupted consolidation; made from the independent
check's harness).

`heartbeat-loop.test.ts` runs with W9-DMN2 and is not in `ported-tests.txt`;
`heartbeat-loop.shipped-triggers.test.ts` is not in this unit's list and is not ported. The
loop's paths are covered here by the two recordings above.

## Independent check

A checker who did not write the port compared both sides on inputs of its own (cron 19,959,
parser 15,000, loop worlds 2,600, triggers, webhook and dedup 29,040) and found no difference
that the daemon reaches in normal use. Differences that remain, none repaired:
- `croner` given no time zone at all: 5 cases around Lord Howe's half-hour clock change. No
  product path asks for that: `CronTrigger` and `ChecklistTrigger` always pass a name, the
  resolved one when none is configured (`timezone ?? Intl...timeZone`). The port's triggers did
  not do that until this session's last fix, which `tests/process_zone_test.rs` holds: under
  `TZ=""` the name is `Etc/Unknown`, which `croner` refuses. That file's outcome is the
  system's own.
- A cron time in the year 99 in New York is another instant.
- Approval `params` stored as a JSON array (written only by hand, `enqueue` takes an object)
  reads back as an object with number keys.
- A lone surrogate in HEARTBEAT.md cannot be held: the file is read as UTF-8 text.

Not compared on inputs of its own: the security policy (read, and its tests) and the real
file watcher (the three Linux cases).

## What waits

- macOS and Windows: the three cases of `file_watch_trigger_real_watcher_test.rs`. On Linux
  the original's three and the port's three pass. The watcher's events themselves are not
  recorded from the original on any platform.

## Gates

On Linux with Node 26.15.0, after the last merge of origin/feat/rust-next: `cargo fmt --check`,
`cargo clippy --all-targets -- -D warnings`, `cargo test --no-fail-fast` (12771 passed, 0 failed)
and the provider-key-literals test pass. Before that merge `sb-turn --test replay_gate` failed in
this session ("eight nodes deleting at once"), also with the base's `sb-contracts` of the time.

The time-zone fix came after that run and touches `sb-daemon` only, which no crate depends on:
fmt, clippy over the workspace, `cargo test -p sb-daemon` (296 passed; also 292 under
`TZ=Pacific/Chatham` before the fix) and the literals test pass after it.

Run with `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0` to fit the machine's disk.
