- Start: Fri Dec 25 21:01:16 UTC 2026

# W5-LRN3: the learning pipeline, the hooks and the ledger

Port of the TypeScript under `src/learning/` into `crates/sb-learning`.

## What was ported

| original (`src/learning/`) | port (`src/learning/`) | lines |
|---|---|---|
| pipeline/learning-pipeline.ts | pipeline/learning_pipeline/{mod, facade, repair, run_credit, lifecycle, creation, miners, feedback, maintenance, knowledge_notes} | 3650 |
| hooks/error-learning-hooks.ts | hooks/error_learning_hooks/recovery/{admission, episodes, evidence, settlement, minting, render, classify, hooks} | 1000 |
| ledger.ts | ledger/{ledger_query, ledger_commands, ledger_render} | 1170 |
| index.ts, README.md | mod.rs (re-exports; the README's notes are its module doc) | 58 |

The split of the pipeline has no queue module: nothing of the original was left for it.
`LearningPipeline` implements `LearningSink`, `ErrorLearningHooks` implements `ErrorLessons`.
No source of a lower crate changed. `Cargo.toml` gains `hashlink`. Three accessors of the pipeline
exist only with the feature `test-hooks`: `matcher`, `pending_resolution_count` and
`periodic_extraction`; `active_error_count` of the hooks likewise.

## Proof

- `tests/lrn3_replay.rs` replays `fixtures/sb-learning/W5-LRN3/pipeline.json` (96 cases, recorded
  by `pipeline-record.ts`) and `pipeline-heldout.json` (`SB_SEED=4177`): return values and errors,
  bus events, the calls made on the embedder, the note writer and the settlement barrier, and the
  tables changed after each call, on a clock only the case moves. Not compared: the factor columns
  and `evolution_proposals` (left out by W5-LRN1).
  A replay starts at the recording's time of the week, so `week_start` is compared too. Drawn ids are compared by the order in which they are first seen, so the
  order of draws is covered only where an id shows. The tables are not compared after a call that
  is started and not awaited; they are at the next call.
- `tests/lrn3_check_replay.rs` replays `check-pipeline.json` (53 cases, recorded by
  `check-record.ts`; the harness of both recorders is `pipeline-world.ts`): people judging the runs
  they asked for, whole lives of a rule, creation under a cap and under another run's provenance,
  results not waited for, each limit on both sides of its edge, and the turns each `async` call takes, with and without an
  embedder. `SB_CHECK_FIXTURE` names a recording made with `SB_SEED`, to look further.
- `tests/lrn3_ledger_replay.rs` replays `ledger.json` and `ledger-heldout.json` (`SB_SEED=77`).
- `ported-tests.txt` names the Rust counterpart of every case of the test files.

## Left out or folded

Each proof is a search over `src`, tests aside.

| entry | what | proof |
|---|---|---|
| W5-26 | `getQuarantinedInstincts`, the public `enforceMaxInstincts` (the pass creation runs is ported); of the hooks `isEnabled`, `getStats` with its counter `unjudgedExposures`, `clearActiveErrors` | `grep -rnE "getQuarantinedInstincts\|enforceMaxInstincts\|clearActiveErrors\|unjudgedExposures" src`: definitions, and the private wrapper of the eviction; `grep -rnE "[hH]ooks\??\.(isEnabled\|getStats)\(" src`: nothing |
| index.ts | its re-exports `calculateEloRating`, `wilsonScoreInterval`, `extractKeywords`, `jaccardSimilarity`, `ArtifactEvaluationVerdict`, `RuntimeArtifactMatch`, `Solution`, `EvolutionTarget`, `EvolutionProposal` | no import from `learning/index.js` names one of them |
| W5-26, not held | `disable` is ported | agents/autonomy/error-recovery.ts 282 calls it, and `ErrorLessons` has it |
| W5-X3 | `considerInstinctCreation` and `createInstinct` share `store_new_instinct`, which takes every value that differs | the replay case "every type considered and created, with and without a confidence" |
| W5-X6 | one function finds or starts a run's record | `grep -n MAX_SHOWN_RUNS`: the three bounded maps' loops |
| W5-31 | `calculateInitialConfidence` and the source boost of `recordCorrection`: every result was capped to `MAX_INITIAL`, which is the value | every confidence path ends in `Math.min(.., MAX_INITIAL)` with a base at or above it; the replay compares the stored confidence. The entry's grep (`allowedProviderNames\|getSignalForProvider\|maxProviders\|MAX_INITIAL`) hits no other writer of these |

## Where the types do not hold all the original can

- `recovery_injection` of the `ErrorLessons` offer is a `String`: a cut through a surrogate pair is
  replaced. The key of an active error is made of the same lossy 100 units.

## Await points

A function that awaits nothing in the original is a plain `fn` that does its work at the call.
Each `await` of an async function of the port is `call(..)` of it, one for one.

| function | original | port |
|---|---|---|
| `observeCorrection` | considerInstinctCreation | the same |
| `handleToolResult` | recordAutoResolution (on a repair), processObservation, detectPatternInline | the same |
| `runDetectionBatch` | processObservation per row, extractInstinctFromTrajectory per trajectory | the same |
| `considerInstinctCreation` | findSimilarInstincts | the same |
| `detectPatternInline` | createInlineInstinct (two sites) | the same |
| `createInlineInstinct` | considerInstinctCreation | the same |
| `runPeriodicExtraction` | extractInstinctFromTrajectory per trajectory | the same |
| `processObservation` | considerInstinctCreation | the same |
| `extractInstinctFromTrajectory` | considerInstinctCreation, returned | the same |
| `recordAutoResolution`, `recordCorrection` | considerInstinctCreation | the same |
| `teachExplicit` | none | plain `fn` |
| `onAfterErrorResolution` | learnFromUntrackedResolution, or handleSuccessfulResolution and recordResolutionObservation | the same |
| `handleSuccessfulResolution` | considerInstinctFromResolution | the same |
| `considerInstinctFromResolution` | considerInstinctCreation | the same |
| `learnFromUntrackedResolution` | recordResolutionObservation | the same |
| `recordResolutionObservation` | observeCorrection | the same |

The ledger has no `async` function. The cases named "turns of" in `check-pipeline.json` hold the
number of turns each of these calls takes, `findSimilarInstincts` and its `import()` included.

- End: Fri Dec 25 23:08:28 UTC 2026
