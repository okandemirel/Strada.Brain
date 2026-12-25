- Start: Fri Dec 25 22:49:14 UTC 2026

## Files

| Original | lines | Port, rust/crates/sb-verify/src/agents | lines |
| --- | ---: | --- | ---: |
| autonomy/error-recovery.ts | 773 | autonomy/error_recovery.rs, recovery/{mod,categories,parsers,render,exposures}.rs | 855 |
| autonomy/execution-journal.ts | 493 | autonomy/execution_journal.rs | 576 |
| autonomy/loop-recovery-review.ts | 130 | autonomy/loop_recovery_review.rs | 170 |
| autonomy/control-loop-tracker.ts | 586 | autonomy/control_loop_tracker.rs, loop/{mod,gates,stall,policy}.rs | 660 |
| autonomy/progress-assessment.ts | 331 | autonomy/progress_assessment.rs | 423 |
| autonomy/task-planner.ts | 522 | autonomy/task_planner.rs | 454 |
| autonomy/interaction-policy.ts | 136 | autonomy/interaction_policy.rs | 202 |
| autonomy/index.ts | 86 | the module lines of autonomy/mod.rs | |
| providers/selection/run-evidence.ts | 46 | providers/selection/run_evidence.rs | 54 |

Changed outside the unit's own files: sb-verify's `agents/mod.rs` and `agents/autonomy/mod.rs`
(module lines), its `Cargo.toml` (sb-providers, getrandom; async-trait for tests) and
`Cargo.lock`. No lower crate changed. src/ and scripts/ are unchanged. No recovery/pattern_memory
module exists: all of it is left out.

## Left out or folded, with the proof checked

- W4-13, the pattern memory of error-recovery: `grep -rn "recordResolution(" src` shows the
  definition and one internal caller, which always passes `derivation: "observed-success"`; the
  cache branch excludes that. The lookup therefore always returns an empty string.
- W4-27, incrementTextOnlyGate, getStallEpisodes, disableLearning (ErrorRecovery): the grep of
  the names over src and scripts finds only definitions (the `hasTouchedFiles` in
  scripts/release/mock-kimi-hook.mjs is an unrelated local). The two tracker methods exist under
  the `test-hooks` feature only, for the tests that used them.
- W4-21, TaskPlanner disableLearning and recordCorrection: the only other `recordCorrection` is
  the learning pipeline's own, called by the orchestrator.
- W4-28, TaskPlanner.enableLearning: bootstrap.ts calls it on an instance nothing reads; live
  planners get the pipeline through startTask.
- W4-14: the reply's JSON candidates and formatList are `review_reply` of W4-VER3. Each file keeps
  its own check of the object.

## Differences of form

- ErrorLearningHooks, LearningPipeline and IAIProvider are the traits of sb-contracts
  (`ErrorLessons`, `LearningSink`, `IAIProvider`).
- `usageHandler` and `recordAuxiliaryUsage` of runProgressAssessment are one closure.
- The journal's provider and model arguments are not taken (ToolBatch keeps its two fields):
  they were stored on entries that nothing reads back.
- `LearningSink` and `ErrorLessons` hold some texts as `String`: a task description, a replay
  fingerprint and phase telemetry reach the sink with a lone surrogate as U+FFFD, where the
  original hands the unit on. The contract's ErrorAnalysis has no `signature`; no hook reads it.
  The recorder applies both to what the original hands over.
- The recorder reports successful resolutions as "observed-success" only (W4-13).

## Await points

| Function | original | port |
| --- | --- | --- |
| flushLearning | 1: learningWork | 1: `work.await` |
| recordResolution | 1: onAfterErrorResolution (none when learning is off) | 1: `start(on_after_error_resolution).await` |
| the chain of reportObservedResolution | `.then(record).catch()` | `earlier.await`; one tick for adopting the returned promise; `record.await`; one tick for `catch` |
| runProgressAssessment | 1: provider.chat | 1: `start(chat).await` |
| recordCorrection | 1 | left out (W4-21) |

No other function of the unit is async or awaits.

## Recorded and replayed

`fixtures/sb-verify/W4-VER4/record.ts`, run by record.mjs under Node 26.15.0.

- cases.json: 4082 cases (seed 4404), all equal.
- heldout.json: 4082 cases, all equal. An earlier held-out set (seed 90311) found the learning
  chain settling one tick before the original, which is repaired; it also showed two faults of
  the harness. The committed set (seed 58231) was made after those repairs and matched on the
  first run.

The original's test cases: `fixtures/sb-verify/W4-VER4/ported-tests.txt`.
