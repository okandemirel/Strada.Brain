- Start: Fri Dec 25 11:39:13 UTC 2026
# sb-verify port record, unit W4-VER3: verifier pipeline and reviews

## Files and line counts

| Original, src/agents | lines | Port, rust/crates/sb-verify/src/agents | lines |
| --- | ---: | --- | ---: |
| autonomy/verifier-pipeline.ts | 998 | autonomy/verifier_pipeline/ (mod, run_ledger, evidence, draft_language, checks, policy) | 1243 |
| autonomy/verifier-pipeline-unverifiable.ts | 608 | autonomy/verifier_pipeline_unverifiable/ (mod, tooling, decision, notice, state) | 1075 |
| autonomy/completion-review.ts | 708 | autonomy/completion/ (mod, types, evidence, trigger, drift, claims), completion_review.rs | 863 |
| autonomy/completion-review-answers.ts | 181 | autonomy/completion_review_answers.rs | 239 |
| autonomy/clarification-review.ts | 281 | autonomy/clarification_review.rs | 375 |
| autonomy/visibility-boundary.ts | 324 | autonomy/visibility_boundary.rs | 369 |
| autonomy/visibility-review.ts | 185 | autonomy/visibility_review.rs | 213 |
| autonomy/own-failure-phrases.ts | 141 | autonomy/own_failure_phrases.rs | 201 |
| autonomy/failure-settlement.ts | 94 | autonomy/failure_settlement.rs | 108 |
| prompt-targets.ts | 195 | prompt_targets.rs | 187 |
| (shared by the reviews) | | autonomy/review_text.rs, review_reply.rs | 183 |

Changed outside this unit's files: the module lines in agents/mod.rs and autonomy/mod.rs. No
Cargo.toml and no lower crate changed. src/ and scripts/ are unchanged.

## Left out or folded

- W4-14, folded. The JSON candidate list and `formatList` are one implementation,
  autonomy/review_reply.rs; each review keeps its own shape check, and the plain-text verdict
  fallback stays in the visibility review alone. No other unit on the base had either function
  (`grep -rnE "fn (json_candidates|format_list)\b"` over rust/crates finds these two only).
- W4-34, left out. `recentFailureRetries`: `grep -rn recentFailureRetries src` finds it in
  completion-review.ts (declared and filled) and in verifier-pipeline-unverifiable.test.ts, nowhere
  that reads it in the product. `recentFailureAnswers` stays; the ported rows count its kinds.
- The `reviewDecision` parameter of the private `buildVerifierPipelineGate`: its one call site never
  passes it, so the part of the gate it alone adds cannot be reached.

## Differences of form

- `MUTATION_TOOL_NAMES` is the function `is_mutation_tool_name`. `AutonomyBoundaryContext`, one
  optional list of tool names, is passed as that argument. `ClarificationDecision` and
  `ClarificationBlockingType` stay the raw JSON values the reply held.
- `LEFT_UNDONE` and `UNDONE_REPORTS` are not public.
- `withToolsRoot` takes a `ToolsRootDeps` (project path, set the tools' root).
- `reset_no_work_evidence_gates` and `reset_unverifiable_state` exist only with `test-hooks`.
- The per-run module Maps are thread-local insertion-ordered maps with the same 512 limit.
- The original's objects keep a key order that no non-test code writes out (searched for
  `stringify` and for readers of the plan's `checks` and `evidence`): the Rust types have their own,
  and the replay test puts the original's order back.
- The `patterns` of those two are recorded and not compared; their effect is compared through the functions that use them.
- Paths that are compared as text keep a lone surrogate apart as a private-use character; the disk
  is asked with the same lossy text Node sends. Not carried there: a writer's target that holds a
  lone surrogate is compared with the file blocking a path in its lossy form.
- How deeply a reply's option list may nest before joining it throws is not a fixed number in Node.
  The port's limit is 3126; the check measured 4642 in a fresh process.

## Cases without a match

Reached by no recorded case: two literals of verifier-pipeline.ts that belong to the
`reviewDecision` part above; "no failure is open: there is nothing for this exit to close" (the one
caller asks only with a failure open); the gate text "Continue internally until the result is
directly usable for the user." of visibility-boundary.ts (the same classification of the same text
runs twice, and the builder returns nothing only when the first found nothing).
completion-review.test.ts imports four names that completion-review.ts no longer exports.

## Stand-ins for later units

- W7-TURN1, `recordStepResultsAndCheckReflection`, and W6-TOOL1, the `file_write` tool: the
  unverifiable-failure tests make their steps with tests/unverifiable_common. It writes on the disk,
  words the write errors (ENOTDIR, EEXIST, EISDIR, EIO) and records the input signature and target
  path with sb-contracts' functions.
- Cannot close before those two land: that the steps the real loop records, and the error text the
  real tool answers with, are the ones these tests feed the pipeline. All 85 rows run and pass
  against the stand-ins.
- `withToolsRoot` over the run loop's real deps closes with the unit that ports them.

## Await points

None. No file of the unit holds `async` or `await`, in the original or in the port.

## Proof

- Recorded cases: fixtures/sb-verify/W4-VER3/cases.json (record.ts, Node 26.15.0) replays equal in
  tests/w4ver3_replay.rs.
- Held-out inputs made after the port matched: heldout.json, the same recorder with SB_SEED=90211.
- Independent check: about 413,000 cases of its own, in UTC and Europe/Istanbul; two differences
  found and repaired (a list option holding a lone surrogate; two paths differing only in one, found
  by reading), with a test each. Its own small fixture is check.json (check.ts).
- Tests of the original: ported-tests.txt, every `it` and row of the eight test files.
- A log stamp with no zone reads as the machine's local time. No committed fixture holds one: the
  check gave the one there was a `Z`. All three fixtures, re-recorded after the merge, came out
  byte for byte the same.
- Nothing was run on macOS or Windows.

## Gates, after merging origin/feat/rust-port, Node 26.15.0

- `cargo fmt --all --check`: passes.
- `cargo clippy --workspace --all-targets -- -D warnings`: passes.
- `cargo test --workspace`: 4358 passed, 0 failed, 4 ignored.
- `npx vitest run src/tests/provider-key-literals.test.ts`: 3 passed.
- End: Fri Dec 25 13:10:18 UTC 2026
