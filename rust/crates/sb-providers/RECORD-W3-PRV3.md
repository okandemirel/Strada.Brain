- Start: Fri Dec 25 17:06:49 UTC 2026
# W3-PRV3: registry, health, failover chain, selector

## Files (TypeScript lines -> Rust, under `src/agents/`)

| Original (`src/agents/...`) | lines | Port | lines |
|---|---|---|---|
| providers/provider-registry.ts | 406 | providers/provider_registry.rs | 459 |
| providers/provider-identity.ts | 124 | providers/provider_identity.rs | 104 |
| providers/provider-health.ts | 869 | providers/provider_health/ (mod, policy, state_machine, queries, store, seat_identity, events, thinking_suppression, error_classification) | 1204 |
| providers/fallback-chain.ts | 1079 | providers/fallback_chain/ (mod, classify, attempt, probe, failover, report) | 1682 |
| providers/fallback-chain-vision.ts | 94 | providers/fallback_chain_vision.rs | 167 |
| providers/provider-call-log.ts | 202 | providers/provider_call_log.rs | 201 |
| providers/dynamic-behavioral-profiles.ts | 517 | providers/dynamic_behavioral_profiles.rs | 544 |
| providers/provider-behavioral-profiles.ts | 271 | providers/provider_behavioral_profiles.rs | 228 |
| providers/selection/chain-model-failure.ts | 370 | providers/selection/chain_model_failure.rs | 437 |
| providers/selection/model-selector.ts | 221 | providers/selection/model_selector.rs | 479 |
| providers/selection/conversation-hold.ts | 119 | providers/selection/conversation_hold.rs | 186 |
| providers/selection/trial-policy.ts | 55 | providers/selection/trial_policy.rs | 62 |
| providers/selection/seat-price.ts | 89 | providers/selection/seat_price.rs | 131 |
| providers/selection/model-pins.ts | 29 | providers/selection/model_pins.rs | 47 |
| orchestrator-phase-telemetry.ts (resolveServedIdentity only) | | orchestrator_phase_telemetry.rs | 22 |
| orchestrator-runtime-utils.ts (isEmptyProviderResponse, recordBareProviderOutcome only) | | orchestrator_runtime_utils.rs | 123 |

Types only, declared for later units: `selection/model_chooser.rs`, `selection/model_roster.rs`,
`selection/model_verdicts.rs`. Helpers of the port: `providers/js_value.rs` (property reads and
coercions over JSON values), `providers/ordered.rs` (a `Map` that keeps insertion order).

## Left out, with proof

Searched `src/` and `scripts/` outside `*.test.ts` for each name.

- A12, `getBestProviderForDimension`, `rankProvidersForWorkload`: only their definitions and two
  comments that name `rankProvidersForWorkload`.
- A16a, `ProviderHealthRegistry.isNearRateLimit`: only its definition.
- A17b, `resetTurnPace`, `clearFailureLog`: only their definitions. `resetInstance`: its
  definition and `src/tests/helpers/golden-run-harness.ts`, a test helper.
- `failuresSince` has a reader and is ported.

Test cases: `rust/fixtures/sb-providers/W3-PRV3/ported-tests.txt` lists every case of the 22
files. Of the 16 A12 candidates, 9 go with the left-out code and 7 are kept, re-pointed at the
live baselines and weights with the ranking computed in the test. Other rows without a
counterpart belong to `provider-manager.ts` (a later unit) or to
`scripts/ci/live-verify-providers.mjs`, a CI script that is not ported.

## Changes outside this unit's files (all additive)

Lower crates:
- sb-contracts `error.rs`: `AppError.class: Option<ErrorClass>` and the enum `ErrorClass`
  (`QuotaExhausted`, `FirstResponseTimeout`, `RateLimited`, `ApiStatus`), standing for the
  `instanceof` and `.status` reads of the original.
- sb-contracts `provider_interface.rs`: default methods `set_disable_thinking`, `provider_count`.
- sb-net `net/thrown.rs`: the conversion to `AppError` sets `QuotaExhausted`.
- sb-js `whatwg_url.rs`: `pathname` is public.
- sb-learning `learning_storage/mod.rs` and sb-records `daemon_storage.rs`: one `class: None,`
  line each, needed by the new field. These two crates are not in this unit's dependency list.

- sb-budget `tests/billed_call_tripwire_test.rs`: the allowlist gains `fallback_chain/attempt.rs`
  with 3 calls, as the original's lists `fallback-chain.ts` with 3.

Earlier units' files in sb-providers: `Cargo.toml` (sb-budget),
`claude/sdk.rs` (sets `ApiStatus`), `openai/mod.rs` (`set_disable_thinking`), `claude/mod.rs`
(the capability cell, `build_request` returns a `Result`, `output_config` only when
`structured_output` is true), `selection/model_shape.rs` (`make_live`, `Live` are crate-visible).

## Await points (original -> port, in order)

`return promise` inside an `async` function (an adoption) is `start`, one `yield_now`, `await`.

| Async function | Original | Port |
|---|---|---|
| chain `chat`, `chatStream` | return `tryWithFallback` (adopted) | `run`: start, yield_now, await |
| stream attempt `.catch` | a failure takes two more turns | two yield_now, on failure only |
| chain `healthCheck` | await each member's `healthCheck` | start, await, per member |
| chain `listModels` | await each member's `listModels` | start, await, per member |
| `runAttemptWithTimeout`, no budget | return `attempt(..)` (adopted) | yield_now, await |
| `runAttemptWithTimeout`, budget | await the timer promise, fed by `.then().catch()` | await `result`, fed by a started task; a failure yields once more |
| `attemptSurvivingOneStall` | await attempt; await `sleep`; return second attempt (adopted) | start+await; `pause`; start, yield_now, await |
| `tryWithFallback` | await recovery `sleep` | `pause` |
| | await the probe in flight, or race with the abort | `probe.await` or `race` |
| | await race of probe and abort | `race` |
| | await `attemptSurvivingOneStall` | start+await |
| | await empty-response `sleep` | `pause` |
| | await `runAttemptWithTimeout` | start+await |
| probe closure | await `billedChat` | `asked.await` |
| profile store `initialize` | await `persist.load` | `persist.load().await` |
| profile store `flush` | await `persist.save` | `persist.save(..).await` |

`turn` and `pause` are Rust helpers awaited in place (no `start`), so they add no turn. Every other
function of the unit is synchronous in both.

## Differences the language forces

- `AppError` has no `cause`; nothing reads one.
- `AbortReason` cannot carry an `Error` object, so `abort(new Error(..))` has no counterpart.
- A health file with a status outside the known names reads as `degraded` from `get_status`,
  which returns an enum.
- A logger failure inside the chain is ignored.
- A log call whose extra fields reuse the name of an earlier field (`model`, say) places it
  differently. No caller here does.
- A seat named `constructor` with a base URL and a key: the original's class table yields the
  built-in `Object`, so it returns a boxed string that is no provider. The port builds the
  generic OpenAI-compatible provider. (`__proto__` throws the same `TypeError` in both.)
- `describe_cooling_chain` returns a Rust string (it becomes an error message), so a cut in the
  middle of a surrogate pair gives U+FFFD where the original keeps half the pair.
- Entries, profiles and snapshots are handed out as copies, where the original hands out the
  object itself or a frozen one.
- Process globals of the original (failure log, warned model mismatches) belong to the logic
  thread.

## Proof

- `cases.json` (990 cases recorded from the original with `record.ts`, Node 26.15.0): chain calls,
  health operation sequences, profile store, and the pure functions; results, order of calls on
  the members, notices, health entries, the persisted file and every log line.
  `tests/w3_prv3_replay.rs`.
- `heldout.json`: the same generator with seed 918273, run after the port was written; all equal
  on the first run. `tests/w3_prv3_replay_heldout.rs`.
- `checker.json` (908 cases, recorded with `checker.ts` by the independent check): two to four
  overlapping calls of one chain with the microtask turn of every step, shared recovery probes,
  cancels and stalls, odd budgets; image requests; odd health files with the real environment
  knobs; providers and chains built from a configuration; the model selector; the call log; bare
  providers. `tests/w3_prv3_checker_test.rs`.
- Timelines on the injected clock (the `timeline` cases): the budget armed, extended by a 429
  wait, disarmed by the first chunk; a member benched, probed and restored.
- The replayer moves absolute times to the recording's epoch, because the virtual clock starts
  at the real time.
- Ported tests: `tests/w3_prv3_chain_*.rs`, `tests/w3_prv3_health_*.rs`,
  `tests/w3_prv3_registry_*.rs`.
- End: Fri Dec 25 19:18:48 UTC 2026
