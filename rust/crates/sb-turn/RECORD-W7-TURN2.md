# Port record: W7-TURN2 (end of turn, reflection and intervention)

- Start: Sat Dec 26 14:12:57 UTC 2026

## Files

| Original (lines) | Rust, under `src/agents/` (lines) |
| --- | --- |
| `orchestrator-clarification.ts` (345) | `orchestrator_clarification.rs` (523) |
| `loop-recovery-delegation.ts` (43) | `loop_recovery_delegation.rs` (34) |
| `orchestrator-intervention-pipeline.ts` (1731) | `orchestrator_intervention_pipeline/`: `mod.rs` (153), `deps.rs` (209), `loop_recovery/{state_machine (900), delegation (376), messages (82)}.rs`, `review/{verifier (402), clarification (308), visible_draft (200)}.rs` |
| `orchestrator-loop-recovery-call.ts` (120) | `orchestrator_loop_recovery_call.rs` (130) |
| `orchestrator-loop-shared.ts` (413) | `orchestrator_loop_shared.rs` (566) |
| `orchestrator-end-turn-handler.ts` (930) | `orchestrator_end_turn_handler/`: `synthesis_routing.rs` (50), `end_turn/{pipeline (138), mode (39), outcome_recorder (45)}.rs` |
| `orchestrator-reflection-handler.ts` (1117) | `orchestrator_reflection_handler/`: `decisions.rs` (742), `gates.rs` (303), `recovery.rs` (320), `finish.rs` (174), `types.rs` (158) |

`agents/test_hooks.rs` holds what the original's tests replace with `vi.spyOn`; it and its five
call sites exist only under `cfg(any(test, feature = "test-hooks"))`.

`orchestrator_intervention_pipeline/deps.rs` is the original's `InterventionDeps` as a trait
(later units implement it). The file is named `deps` because it is what the brief's `ports`
split would have held.

## Changes to a lower crate (additive)

`sb-verify`, `agents/autonomy/execution_journal.rs`, two methods the old ones delegate to:

- `record_loop_recovery_episode_as(fingerprint, decision: &JsString, summary)`: the original passes
  the decision text through unchecked, which the old signature could not carry.
- `record_verifier_result_as(result, summary: &JsString)`: the visibility review's reason becomes
  the verifier's summary and is cut at 220 units, so it can end in half a surrogate pair.
  `VerifierIntervention.summary` and `WorkerRunCollector.verifier_summary` carry it in `sb-turn`.

`sb-budget`, `tests/billed_call_tripwire_test.rs`: one row added to the allowlist, for the
reviewer call of the intervention pipeline. The original lists that file with 2 calls; here the
two reviews call through one helper, so the count is 1.

## Left out or folded

- **ports, sink (and a separate types module for the pipeline)**: no function of their own.
  The reflection handler's `types.rs` is kept: the two end-turn entry points share it.
- **W7-02, one completion sequence**: the reflection copies serve both, with
  `end_turn/mode.rs::CompletionMode` as the parameter. The differences that stay, each in the
  recorded cases of `fixtures/sb-turn/W7-TURN2/handlers.json`: reflection advances the state,
  journals a replan and records phase `reflecting`; in the interactive pair only reflection
  records the verifier result in the journal; in the background pair only end-turn has the
  `shouldSynthesize` bypass and records an outcome for a final plan review or a terminal failure;
  a clarification question returns `done` and is saved in end-turn, and returns `blocked` in
  reflection. Cases in `handlers.json` per difference: end-turn answer awaited with `done` 7,
  reflection question `blocked` 2; end-turn finished without synthesis 4, plan review 5,
  terminal failure with an outcome 2; verifier in the journal in 224 interactive reflection cases
  and absent from 164 interactive end-turn ones; phase `reflecting` recorded 421.
- **W7-07**: end-turn 204-253 and reflection 685-708 are reflection 137-188
  (`recovery.rs::apply_bg_loop_recovery_result`), which takes the default continue state.
- **W7-23**: the interactive blocked/replan arms are one path in `decisions.rs` (the fallback
  reason is an argument); the two evaluation switches are `settle_evaluation`; the two
  not-delivered blocks are one, with the background session save around it.
- **W7-24**: one copy of what both handlers declare (`types.rs`); `BgEndTurnContext` and
  `InteractiveEndTurnContext` wrap it and add end-turn's own fields.
- **W7-25**: the two hard-cap branches hand over in one place,
  `state_machine.rs::immediate_delegation`; the limits, fingerprints and endings stay apart.
- **W7-27**: `orchestrator_clarification.rs::read_ask_user_input`. Its twin in
  `orchestrator.ts` 3194-3221 reads the same fields in the same order; a later wave calls this.
- **W7-16, constants folded**: `handle_bg_reflection_continue` has no `toolCallCount` and the
  interactive one does not look at `tool_calls`. Proof: the only callers are
  `agent-core/engine/reflection.ts:341` (passes `toolCalls: []`) and `:355` (passes `0`). The
  interactive handler's final `continue` is used and stays.

## Await points

Counted per original async function. A step that is `await f()` of an async function is
`sb_rt::start(f()).await`; `return somePromise` is `returned()` (or `start`, `yield_now`,
`await`). A plain `.await` into a helper that the split introduced adds no tick. The recorded
worlds stamp every collaborator call with the microtask it happens in, so a lost or added await
shows as a differing number.

| Original function | awaits | Rust, awaits in the same order |
| --- | --- | --- |
| `executeLoopRecoveryDelegation` | 1: executeToolCalls | `delegation.rs`, same |
| `resolveLoopRecoveryReview` | 1: provider.chat | `resolve_loop_recovery_review` (chat started inside `ask`) |
| `reviewClarification` | 1: provider.chat | `review_clarification` (same `ask`) |
| `handleBackgroundLoopRecovery` | 1: decide | `handle_background_loop_recovery`, same |
| `decideBackgroundLoopRecovery` | 8: delegation ×2 (hard caps), assessment, delegation ×3, review, delegation | `immediate_delegation` 1 (both hard caps, W7-25), `assess_progress` 3 (assessment, two delegations), `safety_net` 3 (delegation, review, delegation) |
| `resolveVerifierIntervention` | 3: prepare, runVisibilityReview, runVisibilityReviewGate | same three |
| `resolveDraftClarificationIntervention` | 1: reviewClarification | same |
| `resolveVisibleDraftDecision` | 1: synthesize | same |
| `runBgLoopRecovery` | 0, returns a promise | `run_bg_loop_recovery`: `start`, `yield_now`, `await` |
| `runInteractiveLoopRecovery` | 0, returns a promise or `null` | `run_interactive_loop_recovery`: `None` without a tracker, else awaits the above |
| `executeAndTrackTools` | 1: executeToolCalls | same |
| `refreshMemoryIfNeeded` | 2: shouldRefresh, refresh | same two |
| `runConsensusIfAvailable` | 1: verification | same |
| `handleBgEndTurn` | 13: draft review, recovery, save, recovery, save, verifier, recovery, recovery, synthesize, recovery, save ×3 | draft review, verifier, synthesize: `gates.rs` (3); recoveries: `recovery.rs` through `apply_bg_reflection_loop_recovery` / `apply_bg_verifier_replan`; saves: `finish.rs` (`complete_bg_question` 1, `complete_bg_done` 3) |
| `handleInteractiveEndTurn` | 6: draft review, recovery, verifier, recovery, visible draft, recovery | `decisions.rs::complete_interactive`, the same six |
| `completeBgReflectionDone` | 2: save ×2 | `finish.rs::complete_bg_done` (with end-turn's third save) |
| `applyBgReflectionLoopRecovery` | 1: recovery | `recovery.rs`, same |
| `applyBgVerifierReplan` | 1: recovery | `recovery.rs`, same |
| `evaluateBgReflectionCompletion` | 3: draft review, verifier, synthesize | `gates.rs::evaluate_bg_completion`, same |
| `handleBgReflectionDone` | 1: evaluate | same |
| `handleBgReflectionContinue` | 2: evaluate, recovery | same |
| `handleInteractiveReflectionDone` | 6 | `complete_interactive`, the same six |
| `handleInteractiveReflectionContinue` | 2: visible draft, recovery | same |

`orchestrator-clarification.ts` and `loop-recovery-delegation.ts` have no await.

## Proof

- `fixtures/sb-turn/W7-TURN2/handlers.ts` / `handlers.json` (1838 worlds): both loops' end-turn
  and reflection handlers, the intervention chain and loop recovery, over scripted providers. A
  trace is every call into a collaborator in order (provider requests, tool calls, gate
  messages), stamped with its microtask turn, then the result, the session, the journal and the
  collector. These are the unit's scripted-provider turns. Replayed by `tests/replay_handlers.rs`.
  The worlds from 1500 on go round after round through the recovery, ask for a plan, and break
  each collaborator in turn; they also record the options each tool run gets. A provider request
  is compared by a hash over the UTF-16 units of the system prompt and of every message.
- `loops.ts` / `loops.json` (480 cases): `executeAndTrackTools`, `refreshMemoryIfNeeded` and
  `runConsensusIfAvailable`, traced the same way. Replayed by `tests/replay_loops.rs`.
- `surfaces.ts` / `surfaces.json` (4407 cases): the exported clarification, delegation and
  shared-loop helpers. Replayed by `tests/replay_surfaces.rs`.
- Held out: the recorders with another `SB_SEED`, generated after the port, replayed with
  `SB_HELD_OUT_TURN2=<folder>`; all equal.
- Tests: `fixtures/sb-turn/W7-TURN2/ported-tests.txt`, 132 cases. Two are left (W7-16). Some
  `parent-run` assertions need units not yet ported (delegation manager, metrics storage) and are
  named there. The test binaries are `tests/w7t2_*.rs`.
- Independent check (another writer, inputs of its own): it added the worlds from 1500 on and
  `loops.ts`, and found one porting error, a surrogate pair split in the verifier's summary. A
  later held-out seed found the same value lost in the worker's collector. Both are repaired, with
  recorded `cut reason` worlds that fail without the repair.
- Gates: Node 26.15.0, Linux. `cargo test --workspace` and clippy ran with
  `CARGO_INCREMENTAL=0` and no debug info, to fit the disk. macOS was not run.
- End: Sat Dec 26 17:52:34 UTC 2026
