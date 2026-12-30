# W8-DELT1: the delegation manager tests

- Start: Wed Dec 30 19:48:17 UTC 2026
- Base: feat/rust-next. Branch: claude/delegation-manager-tests-port-17bfc9.

## Result

119 original cases in the six files (`vitest list`; all pass under Node 26.15.0):
113 ported, 6 left. Case by case:
`rust/fixtures/sb-orchestrate/W8-DELT1/ported-tests.txt`. No recordings: the cases
are the record. No porting error in product code was found.

## Files (lines)

Under `rust/crates/sb-orchestrate/`:

| file | lines |
| --- | --- |
| tests/ported_delegation_manager.rs | 4 |
| tests/delt1_manager/mod.rs (harness) | 622 |
| tests/delt1_manager/basics.rs | 375 |
| tests/delt1_manager/budget.rs | 191 |
| tests/delt1_manager/leases.rs | 722 |
| tests/delt1_manager/lifecycle.rs | 211 |
| tests/delt1_manager/providers.rs | 334 |
| tests/delt1_manager/within_run.rs | 344 |
| tests/ported_delegation_learning_wiring.rs | 403 |
| tests/ported_delegation_instinct_owner.rs | 492 |
| tests/ported_delegation_run_deps.rs | 833 |
| tests/ported_delegation_rag_measure.rs | 731 |
| tests/ported_delegation_root_deps_measure.rs | 1033 |
| tests/delt1_runs/mod.rs (harness) | 759 |
| tests/delt1_runs/learning.rs | 88 |
| src/agents/multi/delegation/delegation_manager/slot_tests.rs (from W8-DEL1, changed) | 147 |

`rust/fixtures/sb-orchestrate/W8-DELT1/ported-tests.txt`: 119.

The manager tests sit under `tests/`, not `src/`: the source scans of
`sb-budget` (billed calls) and `sb-workspace` (tree-changing lock holders) read
every file under `src/`.

## Changes outside the tests

- Lower crate, additive: `sb-security` `security/dm_policy/approval_policy.rs`
  gains `session_keys_for_tests`, behind `test-hooks`.
- `sb-orchestrate/Cargo.toml`: dev-dependency on `sb-security` with `test-hooks`.
- No product async function is added or changed, so there are no new await
  points. Every async function of this unit is test code.

## Left, with proof

| case | proof |
| --- | --- |
| the `delegateAsync` case | only the manager's own source names it (decided in W8-15) |
| four "bootstrap's shared orchestrator deps (tripwire)" cases | they read the text of `src/core/bootstrap.ts`; nothing under `rust/crates/sb-app` builds `SharedOrchestratorDeps` |
| "bootstrap hands the delegation manager the unified budget manager" | same file text; nothing under `rust/crates/sb-app` builds `DelegationManager` |

Cases earlier units left for these files: W8-DEL1's slot cases, closed in
`slot_tests.rs`; `delegation-run-deps`, noted by W6-TOOL2, covered here.

## Differences in method

- The retrieval pipeline is a stand-in (`Index`), since `sb-retrieval` is not an
  allowed dependency. The prompt text it produces matched the original's on the
  checker's hive-limit task.
- The memory manager is watched through a delegating wrapper.
- Instinct retrieval requests are counted by the metric each one writes; the
  refresher case reads cross-session hit counts, not the user id it passes.
- The hooks case compares the options handed to the orchestrator, not fields it
  holds.
- The run-deps shell review is checked by its verdict.
- The RAG measurement runs on the real clock (the search tool's 2 s limit fires
  at once under virtual time).
- The supervisor threshold case passes `Complex` where the original passes
  `'simple'`, which the original reads as complex.
- DM policy owner state is seeded with `init_from_profile`.
- Not ported: the live-provider mode (`RAG_LIVE_MEASURE`) and the report files
  (`RAG_MEASURE_OUT`, `DELEGATE_DEPS_MEASURE_OUT`). The root-deps measurement
  numbers were not compared between the two sides.

## Independent check

- Opus, with its own inputs: the W8-DEL1 recorders at seeds 9001 and 9002 and
  880 own scenarios (220 per seed, 9001-9004) matched. Two early differences
  were limits of the replay harness (custom token counts ignored; an empty
  thrown string).
- No behaviour difference found. Some of the first ported assertions let faults
  pass (chain order, lease in the run request, slot release with a sibling,
  a whole swarm refused); they were tightened and now fail on them.
- Not checked: custom token counts in replays.

## Gates

On the tree with feat/rust-next merged up to 7e4a4fb7c:

- `cargo fmt --all --check`: pass.
- `cargo clippy --all-targets -- -D warnings`: pass.
- `cargo test --no-fail-fast`: 15278 passed, 0 failed, 13 ignored.
- `npx vitest run src/tests/provider-key-literals.test.ts`: 3 passed.
- Under load (50 busy loops on 4 cores, before the last two merges): the six
  delegation test targets three times, 110 passed each time; the slot cases, 3
  passed; the six original files, 119 passed.

Not run: macOS. feat/rust-next moved again during the last gate run; that later
part is not merged here.
