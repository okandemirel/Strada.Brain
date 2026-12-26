- Start: Sat Dec 26 10:24:48 UTC 2026

# W7-TURN1: turn helpers, write gate and supervisor routing

## Files (TypeScript lines -> module of `sb_turn::agents`)

| TypeScript (under `src/agents/`) | lines | Rust |
|---|---|---|
| orchestrator-runtime-utils.ts | 682 | orchestrator_runtime_utils/{step_error, reflection/decision, providers/health_recording, tools/result_sanitizer} |
| orchestrator-phase-telemetry.ts | 237 | orchestrator_phase_telemetry |
| orchestrator-loop-utils.ts | 414 | orchestrator_loop_utils |
| orchestrator-tool-execution.ts | 388 | orchestrator_tool_execution/{mod, failure_text, worker_result} |
| tool-args-record.ts | 91 | tool_args_record |
| orchestrator-write-gate.ts | 510 | orchestrator_write_gate/{mod, scope, gate, confirmation} |
| orchestrator-autonomy-tracker.ts | 165 | orchestrator_autonomy_tracker |
| orchestrator-interaction-policy.ts | 365 | orchestrator_interaction_policy |
| orchestrator-supervisor-routing.ts | 827 | orchestrator_supervisor_routing/{supervisor/{types, assign, strategy, role_prompt, consensus}, accounting, text/markers} |
| providers/selection/reviewer-choice.ts | 54 | providers/selection/reviewer_choice |
| providers/selection/chosen-provider.ts | 138 | providers/selection/chosen_provider |
| providers/selection/clarification-review-assignment.ts | 49 | providers/selection/clarification_review_assignment |
| orchestrator-supervisor-fallback.ts | 48 | orchestrator_supervisor_fallback |
| orchestrator-consensus.ts | 191 | orchestrator_consensus |

Symbols that live elsewhere and are used from there: QUOTA_LIMIT_RE, TEST_FAILURE_RE,
holdsNoAnswer, stripInternalDecisionMarkers (sb-values); StepErrorCategory (sb-contracts);
isEmptyProviderResponse, recordBareProviderOutcome, resolveServedIdentity (sb-providers).

## Left out, with proof

- `replaceSection`, `PROVIDER_FAILURE_LIMIT`, `checkProviderFailureCircuitBreaker`,
  `evaluateProviderFailure` [W7-10]. `grep -rnwE "replaceSection|checkProviderFailureCircuitBreaker|evaluateProviderFailure" src`
  finds only their definitions, their tests and one comment; `PROVIDER_FAILURE_LIMIT` is read
  only inside `checkProviderFailureCircuitBreaker`. `recordProviderHealthFailure` and
  `isSingleProviderChain` have callers and are ported.
- `toPhaseOutcomeStatus` [W7-13b]. `grep -rnw toPhaseOutcomeStatus src scripts` finds its
  definition and its test only.

`getPinnedToolTurnAssignment` is on the owner list and is ported as it is.

## Changes outside the crate (additive)

- `sb-contracts`, `IAIProvider::as_structured_streaming`: a default method returning `None`, so
  a holder of `Rc<dyn IAIProvider>` can reach `chatStreamStructured`.
- `sb-budget/tests/billed_call_tripwire_test.rs`: one allowlist entry for
  `chosen_provider.rs` (five pass-through calls), as the original's tripwire has for
  `chosen-provider.ts`.

## Await points (TypeScript -> Rust, equal in number and order)

| function | TypeScript awaits | Rust |
|---|---|---|
| processReflectionPreamble | `import(learning-metrics)` | IMPORT_TICKS `yield_now` (RECORD-W4-RET1) |
| announceSupervisorFallback | `reportUpdate?.`, `sendChannelNotice` | the same two |
| runConsensusVerification | `consensusManager.verify` | `start(verify)` |
| ruleOnChatWrite | isAutonomousSender, canonical, judge, return of whileAskingAPerson | `start(..)`, `start(canonical)`, `judge()`, `start`+`yield_now`+await |
| the question (closure in whileAskingAPerson) | judge, requestWriteConfirmation | `judge()`, `start(request_write_confirmation)` |
| oneAtATime | `mine` (`then(work, work)`) | previous or one tick, `start(work)`+`yield_now`, await |
| answerOrNone | `Promise.resolve().then(question).then(settle, ..)` | `yield_now`, `start(question)`+`yield_now`+await, `yield_now` |
| `ran` of a ruling | ownedContent | `start(owned_content)` |
| canonical | `realpath` | one `set_immediate` (below) |
| isAutonomousSender | resolveAutonomousModeWithDefault, isAutonomousMode | the same two |
| requestWriteConfirmation | answerOrNone | the same |

The other ported functions await nothing.

## Choices a reader should know

- `processReflectionPreamble` and `announceSupervisorFallback` log through `getLogger()`: with
  no logger created they return `NotInitialized` where the original throws (`tests/no_logger.rs`).
- `with_chat_work` and `in_chat_lineage` poll what `run` returns inside their own task, which
  stands for the one async function `run` calls. A `run` that hands back a `Task` adds a tick.
- `ChatWriteHost` carries `chat_work` (`chatWorkStore()`, a closure, since sb-turn does not
  depend on sb-sqlite), `random_uuid` and `can_request_confirmation` (the hub's per-chat answer);
  its channel is `Rc<dyn Channel>`.
- `note_waiting_person` takes the task's fields and returns nothing; the caller keeps the task.
- Node's `realpath` and file reads finish on a later turn of the event loop; the port reads at
  the call. `canonical` and each `judge` of the gate take one `set_immediate` for that, so a
  call queued behind another is judged in the original's order.
- `processReflectionPreamble` rejects with `LoopError` and `announceSupervisorFallback` with
  `SupervisorFallbackError`, so that a missing logger is reported.
- `metadata.workerResult` is read into the typed `WorkerRunResult`. Where the original passes
  whatever object is there, a missing or foreign field reads as empty here.
- Collaborators the tests stand in for are traits (`PlanTracking`, `Verifying`, `Conforming`,
  `Recovering`, `BatchJournal`, `Consulting`, `AutonomyPolicy`, the routing traits).

## Where the port is not equal

- A lone surrogate in a written path is stored in the ledger as U+FFFD (paths are `String` in
  the lower crates); the original keeps the surrogate.
- `with_chat_work` nested directly in `with_chat_work` or `in_chat_lineage` takes one more
  microtask per layer. No TypeScript caller nests them directly.
- The order of two judgements that both read files depends on I/O timing in the original; the
  recorded worlds overlap only calls that read none.
- Phase telemetry records are structs here; their recorded cases compare with keys sorted.

## Proof

Node 26.15.0 (`npm ci` under it). Fixtures in `rust/fixtures/sb-turn/W7-TURN1/`:

| script | replay test | cases |
|---|---|---|
| pure.ts | replay_pure | 2141 |
| extras.ts | replay_extras | 1900 |
| routing.ts | replay_routing | 410 |
| flows.ts | replay_flows | 320 |
| gate.ts (gate-world.ts) | replay_gate | 84 |
| turns.ts (scripted-provider turns) | replay_turns | 80 |

Record a set, then escape the key-shaped invented strings before committing:

    node rust/crates/sb-replay/node/record.mjs rust/fixtures/sb-turn/W7-TURN1/<name>.ts rust/fixtures/sb-turn/W7-TURN1/<name>.json
    sed -i 's/sk-p/sk-\\u0070/g' rust/fixtures/sb-turn/W7-TURN1/*.json

(On macOS `sed -i ''`.) Held-out inputs: record with `SB_SEED` into a folder and replay with
`SB_HELD_OUT_TURN1=<folder>`. The independent check replayed all 4934 cases equal for each of
the seeds 777, 4242 and 90210.

Ported tests: `rust/fixtures/sb-turn/W7-TURN1/ported-tests.txt`. Gates:
`cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
`cargo test --workspace`, `npx vitest run src/tests/provider-key-literals.test.ts`.

## Gate worlds and the speed of the machine

Both drivers waited 3 s for a state and let 150 ms or 20 ms of real time pass between steps. On a
slow or busy machine calls still waiting for `git` or a file read were given up on, or met the
next step early. Now:

- every step waits up to 60 s;
- a world goes on only from rest: no child process, no file request and no new trace line, several
  looks in a row (`rest` in `gate-world.ts` and `tests/common/world.rs`, which asks `ps`). The
  steps that paused for a time wait for this too, and so does each answer and abort.

Recorded with the earlier driver (only the patience raised), three times idle and five times with
16 busy processes on 4 cores and a `git` that sleeps first, three cases differed: "side by side
Yes Yes Yes", "side by side Yes No" and "eight nodes deleting at once".
Six earlier loaded recordings with the 3 s limit, leaving out the runs of a case that gave up,
also showed "abort of the one in the queue", "trust after three", "a deny takes it back",
"earlier attempts share the outcome" and "ten large yeses" differing, each missing lines.

Against the earlier recording, 78 cases are unchanged. In the four "side by side" cases the same
lines stand in another order: the third call is judged before the first answer. "booked while
open" now books the small batch while the big question is open; the order it recorded before (the
big one granted, not yet booked, when the small one is judged) is the added world "granted, not yet
booked". No world keeps an answer racing a judgement still under way.

Ten recordings and ten replays idle, and ten of each under that load, were all equal to the
committed file. `SB_SEED=4711` recorded idle and under load gives one file, which replays. With
two neighbouring lines of case 20 swapped the replay fails at that case. The longest single wait of
the port under load was 29 s. turns, flows, extras, routing and pure wait for no length of real
time and never give up on a count. turns starts `git`, one call after the other; the other four
start none. Each was recorded three times under the load, equal to its file, and each replays
under it.

- End: Sat Dec 26 20:33:25 UTC 2026
