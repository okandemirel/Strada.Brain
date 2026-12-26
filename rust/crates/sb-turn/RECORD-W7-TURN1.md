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

## Lower-crate change (additive)

`sb-contracts`, `IAIProvider::as_structured_streaming`: a default method returning `None`, so a
holder of `Rc<dyn IAIProvider>` can reach `chatStreamStructured`.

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
| canonical | `realpath` | ready value (below) |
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
- `realpath` is read at the call and returns a ready value, as sb-verify's write judge does.
- `metadata.workerResult` is read into the typed `WorkerRunResult`. Where the original passes
  whatever object is there, a missing or foreign field reads as empty here.
- Collaborators the tests stand in for are traits (`PlanTracking`, `Verifying`, `Conforming`,
  `Recovering`, `BatchJournal`, `Consulting`, `AutonomyPolicy`, the routing traits).
