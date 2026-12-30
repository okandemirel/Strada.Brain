# sb-testkit port record, W8-KIT1

- Start: Sat Dec 26 22:33:13 UTC 2026

The test doubles later units stand on. Nothing here ships in the product.

## Files

| Original | Lines | Port (`src/` mirrors the path) | Lines |
|---|---|---|---|
| src/test-helpers.ts | 231 | test_helpers.rs | 602 |
| tests/helpers/mock-provider.ts | 630 | tests/helpers/mock_provider.rs | 546 |
| tests/helpers/mock-channel.ts | 425 | tests/helpers/mock_channel.rs | 500 |
| tests/helpers/local-fixtures.ts | 48 | tests/helpers/local_fixtures.rs | 62 |
| tests/helpers/fake-key.ts | 16 | tests/helpers/fake_key.rs | 6 |
| tests/helpers/decoy-home.ts | 24 | tests/helpers/decoy_home.rs | 16 |
| tests/helpers/probe-endpoint.ts | 78 | tests/helpers/probe_endpoint.rs | 279 |
| tests/helpers/open-handles.ts | 54 | tests/helpers/open_handles.rs | 40 |
| tests/helpers/permission-faults.ts | 31 | tests/helpers/permission_faults.rs | 58 |
| tests/helpers/usage-ledger-harness.ts | 118 | tests/helpers/usage_ledger_harness.rs | 316 |
| tests/helpers/campaign-billing-assertions.ts | 38 | tests/helpers/campaign_billing_assertions.rs | 61 |
| tests/integration/nunit-results.ts | 39 | tests/integration/nunit_results.rs | 42 |
| dashboard/test-support/mock-http.ts | 136 | dashboard/test_support/mock_http.rs | 227 |

Also `spy.rs` (109, the `vi.fn` stand-in: recorded calls, call order across spies, answers that may
come late or never) and `error.rs` (25). Tests: `tests/{replay,ported,doubles,platform}.rs`.

## Left out

`mock-provider.ts` 29-32, 171-176, 370-375, 384-396, 416-436, 497-510, 520-530, 532-603, 616-630;
`mock-channel.ts` 126-128, 221-232, 306-312, 397-410, 412-425; `test-helpers.ts` 15-25.

Proof: `grep -rnwl <name> . --include=*.ts --exclude-dir=node_modules --exclude-dir=dist` names only
the helper file for MockResponseSequence, unregisterResponseHandler, getLastInteraction,
getErrorInteractions, assertMessageSent, waitForInteractions, createScenarioMockProvider,
createMockResponseSequence, setHealthy, simulateConfirmation, getLastMessage, createMockCliChannel
and createMockSlackChannel. `createStreamingMockProvider` also appears in
`src/goals/goal-decomposer.test.ts`, which defines its own. `createMockLogger` also appears in six
`src/core/bootstrap*` test files; each defines its own and none imports `test-helpers`.
No product code calls any of them.

`leakedEntriesMessage` belongs to `tests/helpers/checkout-runtime-entries.ts`, which is not a file
of this unit.

## Shape differences

- A spy keeps clones of its arguments, where the original holds references to the caller's values.
- A spy of an async function answers with a `Promised` value; a test reprograms it with
  `mock_resolved_value`. A spy that throws synchronously, instead of rejecting, takes one tick more
  than the original's. No original test does that to these doubles.
- The ported `IVault` has no `rebuild`, so the fake vault has none.
- A test that assigns a new member (`healthCheck`, `listModels`, `chatStream`) onto a stub provider
  needs a wrapper type of its own here.
- No ported trait describes a dashboard request or response. `MockRes` implements
  `sb_security`'s `HostRefusalResponse` on `&MockRes`.
- The channel's `Math.random` is passed in (`set_random`); `Date.now` is `sb_rt::date_now`.
- `expect_billed_as_campaign_work` panics where the original's `expect` fails.

## Changes outside the unit

- `sb-js/src/number.rs`: added `fraction_digits_36` (additive).
- `sb-acceptance/src/campaign/ids.rs`: its private copy of that function is removed and it calls
  the shared one (not additive). The `sb-acceptance` campaign tests passed.
- Merged `origin/claude/engine-rust-port-lnuxmq` (W7-ENG2, not yet finished) for
  `create_provider_usage_ledger`, and `origin/feat/rust-next`.

Billing tests that other units ported with a ledger stand-in of their own (`sb-acceptance`,
`sb-budget`, `sb-unity`) are not changed.

## Await points

An async spy makes its answer at the call; the method that stands for it then awaits that promise.

| Function | Awaits |
|---|---|
| stub and fake methods of `test_helpers` (channel, provider, tool, vault) | the spy's promise |
| `with_temp_dir` | `set_immediate` after making the folder, the started body, `set_immediate` after removing it |
| mock provider `chat` | the started `chat` spy |
| mock provider `chat_stream` | 1 ms sleep for each word, then the started stream spy |
| mock channel `connect`, `disconnect` | none |
| mock channel `send_*`, typing, attachment, confirmation, start, update, finalize | the started spy |
| `simulate_incoming_message` | the started handler |
| scripted provider `chat`, `chat_stream` | the spy's promise |
| `flush_async` | `set_immediate` |
| `wait_for_response` | the started `flush_async`, at most 50 times |
| `MockReq::next_chunk` | `set_immediate` |
| request delivery (started, not awaited) | `next_tick` |

`install_usage_ledger_harness`, `expect_billed_as_campaign_work` and the other helpers are
synchronous.

## Tests and recordings

- `record.ts` runs the original doubles; `cases.json` has seed 20260808, `heldout.json` seed 771234.
  171 cases each.
- `ported-tests.txt`: 8 cases of the original tests, all ported; none left. The other units' lists
  name no case as left for these files.
- `tests/platform.rs` holds what depends on the system: the open-descriptor count, permission
  enforcement, where the temporary folder is made, and the input `git` is given.

## Independent check

An Opus checker replayed further seeds with no difference, then found nine differences by reading
the original beside the port, in paths no recording reached: late or unresolved async spies, provider
and channel options not passed to spies, a reprogrammed response still writing, handlers registered
during delivery, the temporary-folder choice, cleanup when a file replaced the folder, probe status
wrapping, and `git`'s input. All are repaired with tests (commit `00f0948c`).

## Gates

On Linux, Node 26.15.0, after merging `origin/feat/rust-next` (the one commit merged after this run
adds a macOS fixture only):

- `cargo fmt --check`: clean.
- `cargo clippy --all-targets -- -D warnings`: clean.
- `cargo test --no-fail-fast`: 13396 passed, 1 failed, 13 ignored.
- `npx vitest run src/tests/provider-key-literals.test.ts`: 3 passed.
- Both recordings, made again under heavy load on 3 cores, are byte-identical; the 29 `sb-testkit`
  tests passed under the same load.

The one failure is not in this unit's files:
`sb-budget --test billed_call_tripwire_test`,
`no_file_outside_the_allowlist_calls_a_provider_directly`, names lines 273 and 529 of
`sb-engine/src/agent_core/engine/review.rs`. That file came with the merge of the unfinished W7-ENG2
branch and is left as it was there.

The gates ran with `origin/feat/rust-next` at `3a1c7dc0` and the engine branch merged at
`da3e0032`, without debug info or incremental builds (disk allowance). The engine branch has moved
on since and is not merged further; `review.rs` and the tripwire test are the same there as here.

`sb-replay/node/escape-keys.ts` does not load under plain `node`; run through `tsx` on both
recordings it changes nothing.

Not run: macOS, and `scripts/` gates beyond the ones above.

- End: Wed Dec 30 08:50:42 UTC 2026
