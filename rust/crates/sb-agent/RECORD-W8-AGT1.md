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
| 4 | wait for W8-TSK3 (`tasks/command-handler.ts`, not ported on the base). Their orchestrator half runs with a stand-in `CommandGate`; the handler's refusal wording and the `/goal` submission are not tested. |
| 2 | TS 619 and 670, left as W8-02 (`rust/plan/slim/wave-W8.md`): `synthesizeGoalExecutionResult` has no product caller. `grep -rn synthesizeGoalExecutionResult src web-portal/src scripts \| grep -v "\.test\."` finds the definition and one comment in `engine/synthesis.ts`. No unit unblocks them. |

W8-KIT1, W8-AG1 and W8-AG2 are on the base. No product code changed: no case showed a
porting error. No whole prompt or request body is asserted in the range and no case reads
source text, so no new recording was made. The `ported-tests.txt` files of earlier units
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
- TS 2807 looks at every prompt of the run, the original at the last one.
- TS 3851: `user_id` is a plain string, so the chat id stands in for "no user" (same policy key).

## Await points

No product function was added. The one added test awaits `synthesize_for_tests` once, as
the original awaits `synthesizeUserFacingResponse`.
