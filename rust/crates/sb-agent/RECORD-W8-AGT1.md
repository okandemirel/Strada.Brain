# W8-AGT1: orchestrator.test.ts lines 1-5160

- Start: Wed Dec 30 17:03:08 UTC 2026

The case list is `rust/fixtures/sb-agent/W8-AGT1/ported-tests.txt`.

## State found on the base

W8-AG1 and W8-AG2 had already ported 64 of the 66 cases. This unit did not write them a
second time. The one added case (TS 773) was until now only claimed by a bulk replay with
other data. The checker read the 64 bodies against their Rust tests and restored assertions.

## Result

| Cases | State |
| --- | --- |
| 60 | ported |
| 4 | build the original's `CommandHandler`, so they wait for W8-TSK3, the unit this unit's brief names. Verified: no `struct CommandHandler` in any crate; `sb-contracts/src/tasks/command_handler.rs` holds only the gate's types. Their orchestrator half runs with a stand-in `CommandGate`; the handler's refusal wording and the `/goal` submission are not tested. |
| 2 | TS 619 and 670, left as W8-02 (`rust/plan/slim/wave-W8.md`): `synthesizeGoalExecutionResult` has no product caller. `grep -rn synthesizeGoalExecutionResult src web-portal/src scripts \| grep -v "\.test\."` finds the definition and one comment in `engine/synthesis.ts`. No unit unblocks them. |

W8-KIT1, W8-AG1 and W8-AG2 are on the base. No product code changed: no case showed a
porting error. No case in the range asserts a whole prompt or request body for equality
(the `toEqual` checks on messages are `arrayContaining`) and none reads source text, so no
new recording was made. The `ported-tests.txt` files of earlier units
left nothing else in this range: the rows W8-AG1 left were closed by W8-AG2, and the one
sb-web left for this file is past line 5160.

## Files

| File | Lines | Change |
| --- | --- | --- |
| `tests/ported_agt1.rs` | 94 | new, TS 773 |
| `tests/ported_admission.rs` | 723 | check: assertions and inputs of TS 1467, 1637, 1740, 1969 |
| `tests/ported_ag2_main_flow.rs` | 1061 | check: TS 3851 |
| `tests/ported_ag2_main_memory.rs` | 1365 | check: TS 2067, 2807 |

`tests/ag2_main_support` is the shared support module for the helpers of TS 1-345.

## Where the port differs from the original's mocks

- TS 2537: the original mocks the section builder; the Rust test runs the real one.
- Cases that stub the task classifier run the real one with longer prompts.
- TS 2807: every prompt of the run is checked, the last included.
- TS 3851: `user_id` is a plain string, so the chat id stands in for "no user" (same policy key).

## Await points

No product function was added. The one added test awaits `synthesize_for_tests` once, as
the original awaits `synthesizeUserFacingResponse`.

The same notes stand on the rows of `ported-tests.txt`.

## Held-out inputs

The checker's own, run on both sides (throwaway scripts, not committed); final outputs
were identical.

- 56 function-level rows (38 prompts, 9 drafts each run both ways): names, personas,
  autonomy phrases with Turkish casing, negation and questions, exact literals, emoji,
  unusual spaces, the synthesis fallback.
- 16 whole turns: 7 messages through the orchestrator and 9 synthesis runs with a
  throwing, empty or marker-only model.

## Commands run (Linux, Node 26.15.0, `npm ci` under it)

| Command | Result |
| --- | --- |
| `cargo fmt --check` | clean |
| `cargo clippy --all-targets -- -D warnings` | clean |
| `cargo test --workspace --no-fail-fast` (with `CARGO_INCREMENTAL=0` and `CARGO_PROFILE_DEV_DEBUG=0`, `CARGO_PROFILE_TEST_DEBUG=0`: the default build did not fit the disk) | exit 0; summary lines add to 15022 passed, 0 failed, 13 ignored (after the last merge) |
| `npx vitest run src/tests/provider-key-literals.test.ts` | 3 passed |
| `cargo test -p sb-agent --test ported_agt1` without `/tmp/test-project` | 1 passed |

`origin/feat/rust-next` was merged last with W8-DEL2 and W9-CAM2, without conflicts, and the
gates above ran on that tree. Not run: macOS.

- End: Wed Dec 30 19:55:02 UTC 2026
