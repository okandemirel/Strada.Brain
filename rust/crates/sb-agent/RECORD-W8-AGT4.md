# RECORD W8-AGT4: orchestrator tests (lifecycle, recovery, supervisor admission)

- Start: Wed Dec 30 19:54:07 UTC 2026

## What this unit is

A port of tests: the orchestrator cases about lifecycle, recovery, retries and supervisor admission.
Case by case: `rust/fixtures/sb-agent/W8-AGT4/ported-tests.txt` (168 rows for 166 cases; one file's
two table cases have four rows from W8-AG2). Rows ending in `[unit]` point at an earlier unit's port.
No porting error was found in the product code.

## Files

| file (under `rust/crates/`) | lines |
|---|---|
| sb-agent/tests/ported_agt4_dispose.rs | 145 |
| sb-agent/tests/ported_agt4_provider_failover.rs | 304 |
| sb-agent/tests/ported_agt4_pure.rs | 242 |
| sb-agent/tests/ported_agt4_recovery_learning.rs | 298 |
| sb-agent/tests/ported_agt4_retry_ownership.rs | 346 |
| sb-agent/tests/ported_agt4_run_contract.rs | 532 |
| sb-agent/tests/ported_agt4_tool_context.rs | 124 |
| sb-prompt/tests/ported_agt4_vault_usage_hint.rs | 62 |
| sb-verify/tests/ported_agt4_write_tool.rs | 60 |

The sb-agent files use `tests/ag2_turns_support/` unchanged.

## Changes to product crates (all additive, for tests)

- sb-agent: `agents/orchestrator/test_access_agt4.rs` (`is_provider_refusal_for_tests`, behind
  `test-hooks`); `is_provider_refusal` in `turn_call.rs` is `pub(crate)`; two dev-dependencies
  (sb-engine and sb-rt with `test-hooks`).
- sb-rt: a `test-hooks` feature with `pending_timer_count()` and `Timers::len()`.
- sb-engine: `create_observed_agent_core_port` and `RunContextProbe`, behind `test-hooks`;
  `create_agent_core_port` and it share one builder.

No async function is added or changed, so there are no await points to list.

## Left out

- "stays silent for a bare boolean caller": the Rust function takes counts or nothing; a bare
  boolean does not type-check.
- The two `bootstrap.ts` source-text cases: no product code builds the orchestrator's dependency
  struct with a learning pipeline, nothing outside tests calls `ErrorLearningHooks::new`, and there is
  no counterpart of `initializeLearning` (checked separately, by search). Due with the root boot.
- Rows left by W8-AG1 and W8-AG2 (no classifier stub or absent classifier; the v1 stream and its
  watchdog arm, W8-01): their reasons are in the case list.

## Recordings

None. The cases state their expected values themselves; nothing needed a fixture from the original.

## Independent check (Opus)

- 93 held-out inputs run on both sides (provider refusal, write-tool names and schemas, usage hints,
  authorized-path seeding, resubmitting a blocked task, continuing from a checkpoint): all equal.
  The throwaway scripts are not committed.
- Cases tightened where they could pass whatever the code did, each shown to fail under a deliberate
  breakage of the product code (commits `2e9f03b64`, `b5d271481`, `57276a1dd`, `7831d0640`); the port
  builder was de-duplicated (`7fef8f8a8`).
- The checker was stopped at its last step (waiting on a permission prompt to delete its own scratch
  files), before its written report. The one item without a trace, the `bootstrap.ts` rows, went to a
  second, read-only checker, which confirmed both.

## Gates

Linux, Node 26.15.0, on `6bf87ee84`: this branch with `feat/rust-next` at `f9d40ec36` merged.
Only this record changed afterwards. `CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
CARGO_PROFILE_TEST_DEBUG=0`; fake `claude`, `codex` and `gh` first on PATH.

| command | result |
|---|---|
| `cargo fmt --check` | pass |
| `cargo clippy --all-targets -- -D warnings` | pass |
| `python3 ci/shard.py 0 4` | 3590 passed, 0 failed, 7 ignored |
| `python3 ci/shard.py 1 4` | 4012 passed, 0 failed |
| `python3 ci/shard.py 2 4` | 3526 passed, 0 failed, 4 ignored |
| `python3 ci/shard.py 3 4` | 4088 passed, 0 failed, 2 ignored |
| `npx vitest run src/tests/provider-key-literals.test.ts` | 3 passed |

No test program had to be run again. macOS was not run here. `feat/rust-next` has moved since; it
was not merged again.

- End: Wed Dec 30 23:59:01 UTC 2026
