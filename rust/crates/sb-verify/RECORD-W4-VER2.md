# sb-verify port record, unit W4-VER2: conformance and self-verification

## Files and line counts

| Original | lines | Port, rust/crates/sb-verify/src | lines |
| --- | ---: | --- | ---: |
| src/agents/autonomy/strada-conformance.ts | 2206 | agents/autonomy/strada_conformance/mod.rs | 617 |
| | | ../project_fs.rs, ../run_facts.rs | 593, 287 |
| | | ../rules/mod.rs, module_shape.rs, assets.rs, delivery.rs | 5, 422, 492, 139 |
| src/agents/autonomy/self-verification.ts | 1063 | agents/autonomy/self_verification/mod.rs, shell_classifier.rs, verdict.rs | 17, 230, 325 |
| | | ../mutation_detector.rs, debt_state.rs, gate_prompt.rs, build_board.rs | 141, 424, 166, 84 |
| src/agents/autonomy/constants.ts | 218 | agents/autonomy/constants.rs | 260 |
| src/agents/autonomy/executed-tools.ts | 143 | agents/autonomy/executed_tools.rs | 150 |
| src/agents/autonomy/verifier-pipeline-project-checks.ts | 322 | agents/autonomy/verifier_pipeline_project_checks.rs | 492 |
| src/agents/autonomy/node-tool-offer.ts | 88 | agents/autonomy/node_tool_offer.rs | 126 |
| src/agents/not-delivered-report.ts | 39 | agents/not_delivered_report.rs | 30 |

Changed outside this unit's files: sb-verify/src/re.rs (`Pattern::split`, additive),
sb-verify/src/text.rs (`read_bytes`, with `read_utf8` going through it, and the test-only record of
reads), the module
lines in agents/mod.rs and agents/autonomy/mod.rs, sb-verify/Cargo.toml (sb-config, sb-contracts,
sb-values, thiserror; a `test-hooks` feature that only the crate's tests turn on) and Cargo.lock. No lower crate changed. `OTHER_TREE_NOTE_PREFIX` comes from
sb-values. src/ and scripts/ are unchanged.

## Left out or folded

- W4-15, folded. The walker at strada-conformance.ts 66-92 is `TreeSnapshot::replay` of
  project_walk (W4-VER1) with `follow_links: false`, the walk's own budget and a 60,000 visit cap.
  Checked by reading both bodies: same order, same visit counting, same two truncation reports.
  project_walk is not edited.
- W4-27, left out. `SelfVerification` reset (301-320), getUnityConsoleErrors (562-565),
  getUnityErrorAttempts (567-570), hasTouchedFiles (622-624).
  `grep -rnwE "getUnityConsoleErrors|getUnityErrorAttempts|hasTouchedFiles" src scripts` finds the
  three definitions, tests, and an unrelated local variable of the same name in
  scripts/release/mock-kimi-hook.mjs. The only `reset()` caller of a SelfVerification is
  self-verification-reset.test.ts. The proof holds.

Test cases that used left-out code, each confirmed by the independent check:

- console-errors-read, line 13 (getUnityConsoleErrors): reads `get_state().unity_console_errors`.
- self-verification-reset, line 9 (reset): the live half only; the failing run arms the gate.
- self-verification, line 151 (hasTouchedFiles): reads `get_state().touched_files`.

## Differences of form

- The guard's methods take `&self` (its state is in cells), so that `prepare` can run on an `Rc`
  while other calls read the guard, as the original's object allows.
- Behind `test-hooks` only: a record of the synchronous file reads (the census cases spy on
  readFileSync) and `spec_scope_prompt_after_a_write` (a case calls the private rule).
- A design document that cannot be read is `None`; every caller of the original treats the error
  as no text.

## Await points (original -> port, equal in number and order)

| Function | Original | Port |
| --- | --- | --- |
| knownGuidCensusAsync | fsp.access (non-assets base); snapshotTree; forEachFileText | metadata; snapshot_tree; for_each_file_text |
| StradaConformanceGuard.prepare | fsp.access; snapshotTree; forEachFileText (sources); forEachFileText (assets); knownGuidCensusAsync | metadata; snapshot_tree; for_each_file_text; for_each_file_text; known_guid_census_async |

The other files of this unit have no async function.

## Proof

- fixtures/sb-verify/W4-VER2/record.ts records the original at the public surface with Node 26.15.0:
  shell and verdict readers, tool-name sets, path helpers, batch results, the node tool offer,
  SelfVerification step sequences and its shared build board, the project checks over real trees,
  and the conformance guard over generated projects (prompts, unmet conditions, the not-delivered
  report, prepare, the renderer census). Paths are masked; the recording clock is pinned for the
  verifiers.
- cases.json: 3250 cases, all equal. heldout.json: 3250 cases of another seed, recorded after the
  port matched, all equal. A copy with one expected value changed per operation fails in exactly
  those cases.
- review.json: 367 cases of a second recorder, all equal: links, unreadable files, the census clock,
  a tool call during `prepare`, injected collaborators, the order of reads, the age of a published
  build, and the SelfVerification calls the original's own suites make.
- ported-tests.txt: 291 rows over 33 test files (the 31 of the unit, conformance-design-doc and
  module-completeness). 284 have a Rust counterpart. Left, with the reason on the row: three cases
  of csharp-source (sb-codeintel), two of createAutonomyBundle, two that read the TypeScript source
  of setup.ts and stage-runtime.ts.

## Independent check

A second writer read every original against its port and compared with inputs of their own (three
seeds of about 14,700 cases, the census clock, injected collaborators, links, walk limits and the
SelfVerification calls of the original's suites).

Found and repaired (1): `toolReportsVerdict` made the content of a failed result a text before it
looked at the metadata, so a timed-out result whose content cannot become text threw instead of
saying "no verdict". Seven cases of review.json fail without the repair.

Confirmed: the four left-out methods, the folded walker, the seven rows without a counterpart.

## Not done

- The recorder of review.json is not committed; cases.json and heldout.json have record.ts.
- Other test files of the original also use this unit and are not on its list (for example
  global-build-state, generator-tools-count, unmeasured-verdicts, mutation-classifier). They have
  no Rust counterparts here.
- Nothing was run on macOS, and a case-insensitive filesystem could not be mounted here. W4-VER1
  found 9 recorded worlds that differ there; this unit's recordings may have such worlds too.
  The crate's tests do pass with TMPDIR a long path behind a symlink on tmpfs.

## Gates

On the branch with origin/feat/rust-port merged, Linux, Node 26.15.0 for `npm ci` and the recorder:

- `cargo fmt --all --check`: passes.
- `cargo clippy --workspace --all-targets -- -D warnings`: passes.
- `cargo test --workspace`: 3276 passed, 0 failed, 4 ignored (none in sb-verify).


- Start: Fri Dec 25 08:25:13 UTC 2026
- End: Fri Dec 25 10:02:25 UTC 2026
- macOS: the original recorded there answers differently in one review case (`review.macos.json`): in a
  folder link to its own parent macOS follows 32 links, Linux 40. `record-review.ts` records them.
