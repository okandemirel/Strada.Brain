# W8-TSKT1: port of background-executor.test.ts

- Start: Wed Dec 30 22:09:38 UTC 2026

# What this unit is

The 127 cases of `src/tasks/background-executor.test.ts` (118 in the task's count; vitest runs
127, with each `it.each` row as its own case), run against the Rust executor. 124 are ported and
pass, 1 is written and waits for a repair, 2 are left.

## Files

| file | lines | cases |
| --- | ---: | ---: |
| tests/ported_executor_main_routing.rs | 1224 | 28 |
| tests/ported_executor_main_results.rs | 1559 | 38 |
| tests/ported_executor_main_recovery.rs | 1092 | 25 |
| tests/ported_executor_main_git.rs | 387 | 8 |
| tests/ported_executor_main_settle.rs | 1114 | 26 |
| tests/bg/mod.rs (the shared mocks) | 668 | - |
| fixtures/sb-tasks/W8-TSKT1/ported-tests.txt | 130 | the 127 |

The task asks for no new recordings: the cases are the record.

## Left

`draws the board and its completion for the owner only` and `draws a failed board for the
owner only` run the executor together with the monitor bridge and a `WebChannel`. Both are in
`sb-web`, which this crate may not depend on. They wait with W10-WEB1 and W10-WEB2; the
`ported-tests.txt` of both, and W8-TSK2's, list them as left.

## Waiting for a W8-TSK2 repair

`(c) a task's own estimate wins over the configured default, and an agent task reserves on the
agent` is written and `#[ignore]`d: the executor does not read a task's `estimatedCostUsd`, and a
`Task` has no field for it. W8-TSK2's session repairs that. The repair then gives the case's task
`estimated_cost_usd` 1.5 and drops the `ignore`. No case fails for the other three repairs that
session has open (a failed attach of the goal root, a failed cost record, the empty-string check
after branch merges).

The repair reached `feat/rust-next` while this unit's last gates ran, as `Task::estimated_cost_usd`
(conflict-free with this branch). On a trial merge with `8e459f9a`, adding
`t.estimated_cost_usd = Some(1.5);` and dropping the `ignore` makes the case pass, and the other
cases of the five binaries pass too. The trial is not committed. The repair brings its own port of
the same case, `tests/ported_executor_task_estimate.rs`, so after the merge this unit's ignored one
can be enabled or removed.

## Changes to the product code

One porting error this unit's cases show: `emitGoalNarrative` had no `nodeId`. `emit_narrative`
takes it again; the product passes none. `RECORD-W8-TSK2.md` lists the argument as left out; it
is back because a case here asserts it. Test:
`stamps_the_conversation_scope_the_board_was_emitted_under`.

Test hooks only (`test_hooks.rs`, not in the product build): more `MethodStubs` fields and
accessors for the private members the cases reach; the cfg-gated places that read the stubs are in
`lineage.rs`, `branch_integration.rs` and `mission_recovery.rs`; `find_next_runnable_index`
(`scheduler.rs`) and `emit_narrative` are visible to the module.

The shutdown case counts timers with `sb_rt::pending_timer_count` (`sb-rt`'s `test-hooks`
feature, which `sb-tasks` turns on as a dev-dependency only). Another unit on the base added the
same function, so this unit changes no lower crate.

In W8-TSK2's test support, `executor_fakes` now records `touch`: without that, a case's "no
`touch`" assertion could not fail.

## Independent check

An Opus checker compared all 127 cases with the original, broke the product 85 times (67 turned a
ported case red) and ran 60 scenarios of its own on both sides through the W8-TSK2 record and replay harness:
all 60 equal, after four of its own inputs were corrected. It found no difference in the product.
It repaired two cases that could not fail or never reached their gate, and tightened four checks.

## Where a ported case stands in differently

- `shouldDecompose` answering true: the real `GoalDecomposer` with a prompt long enough.
- `decomposeProactive` not called: a counting provider behind the real decomposer sees no call.
- `reason: "fallback"`: no such admission reason exists; `Unavailable` is used.
- `integration never blocks the event loop with synchronous git` reads the Rust executor module
  and the `sb-workspace` git sources.
- `routes top-level complex tasks through supervisor...`: the real decomposer answers yes where the
  original's mock answers no; no lease manager is set there.
- The unfinished merge and rebase cases strip `GIT_*` from the test's own git calls only; a
  Rust test cannot remove them from its own process.
- `does not merge without the project write lock` waits out the real 15 s lock timeout.

## macOS

`ported_executor_main_git.rs` needs `git`, runs on the real clock and resolves the links of its
temp folder. It has run on Linux only. No case depends on `process.platform`.

## Await points

No async function was added or changed.

## Gates

On `e87c1d96`, this branch with `feat/rust-next` at `7d20e523` merged, Linux, Node 26.15.0, git
2.43.0:

- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` pass.
- `python3 ci/shard.py 0..3 4`: 16193 tests passed, one program failed twice:
  `xtask --test fix_guarded_rewrite_test` (3 tests). Not this unit's, and this branch does not
  touch `xtask`. This machine has git 2.43.0; the unit that added the test ran git 2.51.0.
- `src/tests/provider-key-literals.test.ts` passes. `src/` and `scripts/` are not changed by this
  unit.

- End: Thu Dec 31 02:04:25 UTC 2026
