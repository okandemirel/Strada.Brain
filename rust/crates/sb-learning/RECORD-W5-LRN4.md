- Start: Fri Dec 25 19:23:48 UTC 2026

# W5-LRN4: tool chains

Ported: `src/learning/chains/` to `sb_learning::learning::chains`. `src/` is unchanged. The crate
is not wired into a binary.

## Files and line counts

| Original | lines | Port, rust/crates/sb-learning/src/learning/chains/ | lines |
| --- | ---: | --- | ---: |
| chain-detector.ts | 127 | chain_detector.rs | 146 |
| chain-manager.ts | 309 | chain_manager.rs | 442 |
| chain-rollback.ts | 184 | chain_rollback.rs | 160 |
| chain-synthesizer.ts | 496 | chain_synthesizer.rs | 654 |
| chain-validator.ts | 221 | chain_validator.rs | 214 |
| composite-tool.ts | 650 | tool.rs, plan.rs, executor.rs, mapping.rs, events.rs | 149, 98, 452, 160, 40 |
| index.ts | 44 | mod.rs | 24 |
| | | storage.rs, support.rs (new) | 38, 91 |

## Left out

- [W5-26] `ChainManager.activeCount` (chain-manager.ts 305-308). Proof:
  `grep -rnE "getQuarantinedInstincts|enforceMaxInstincts|tierFromAction|clearActiveErrors|unjudgedExposures|\.activeCount\b" src`
  outside test files finds `.activeCount` only in `src/dashboard/templates/dashboard.js`, a
  field of the agents' API answer. The other names are other units'.
- The `AbortController` of `executeDAG` as an object, and the check of its signal after a branch's
  await: a wave is aborted only once a batch has settled, when no branch is under way. The check
  before a branch starts is ported as a flag of the wave: after a failed step whose id is `""` the
  later batches of the wave do run on, and their steps are cancelled.

Ported as it is, on the owner list: chain rollback, `executeDAG` and the rollback branch,
`handleToolRemoved`.

## Changes to lower crates (additive)

- sb-contracts `core/event_bus.rs`: `ChainStepOutcome.step_id` (the original's step records carry
  `stepId`); one literal in `tests/chain_types_test.rs` gained the field.
- sb-contracts `agents/tools/tool_interface.rs`: trait `ChainToolShape` (`tool_sequence`,
  `contains_tool`, `as_any`) and `ITool::as_chain`, `None` by default. A later unit reaches
  `planned_operations` by downcasting through `as_any` to `CompositeTool`.

sb-learning now depends on sb-budget and sb-verify.

## Shapes

- What the original takes by structural type is a trait: `ToolRegistry`, `ChainStorage`,
  `Detect`, `Synthesize`, `ValidatePostSynthesis`, `UpdateConfidence`, `ChainToolHost`.
- Event payload names and `ITool::name` are `String` in sb-contracts: a lone surrogate in a
  stored chain's name is replaced there. The synthesizer's schema allows no such name. The same
  holds for a tool's `description`, for `AppError::message` (a DAG error naming step ids) and for
  `PlannedOperation`'s `tool` and `unresolved` in sb-verify.
- The sb-js object has no prototype: a value assigned to a step input's key `__proto__` is not
  kept.

## Await points

Returning another async method's promise from an async method takes two more ticks; the port
spells that `returned()` (start, one yield, await).

| Async function | Original | Port |
| --- | --- | --- |
| executeRollback | `Promise.race` per compensation | `race` per compensation |
| ChainManager.start | none | `fn` |
| ChainManager.runDetectionCycle | `synthesize` | the same one |
| ChainSynthesizer.synthesize | `callLLM` per candidate | `call_llm` per candidate |
| ChainSynthesizer.callLLM | `billedChat` | `billed_chat` |
| CompositeTool.execute | returns executeDAG, V2 or V1 | `returned` of the same |
| executeSequentialV1 | `registry.execute` per step | `run_tool` per step |
| executeSequentialV2 | `registry.execute` per step, returns handleFailure | `run_tool` per step, `returned(handle_failure)` |
| executeDAG | `allSettled` per batch, each branch `registry.execute`; returns handleFailure | `all` per batch, each branch one await; `returned(handle_failure)` |
| handleFailure | `executeRollback` when rolling back | the same one |

The other methods are synchronous in both.

## Proof

- `tests/lrn4_replay.rs` replays 740 recorded cases (`scenarios.json`, seed 20261225) and 740
  held-out ones (`heldout.json`, `SB_SEED=731905`, recorded after the port was written): calls on
  the collaborators in order, events, log lines, results and error text. Recorded with Node
  26.15.0 by `rust/fixtures/sb-learning/W5-LRN4/record.ts`.
- The 115 cases of the eight test files are ported (`ported-tests.txt`), none dropped.
- `tests/lrn4_edge_test.rs`: a branch count that is not a number, a failed step with the id `""`,
  and a compensation of a step without an output; expected values taken from the original.
- Independent check: 23,200 further cases from a generator of its own (step ids and parameter names
  such as `""` and `__proto__`, lone surrogates, zero, negative, fractional and NaN settings,
  malformed replies and stored actions, chains that run chains, repeated `start`) replay equal,
  except for the lone surrogates replaced as listed under Shapes.

## Gates

On Linux with Node 26.15.0 and `npm ci` run under it, after merging `origin/feat/rust-port`:

- `cargo fmt --all --check`: clean.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo test --workspace`: 7292 passed, 0 failed, 11 ignored.
- `npx vitest run src/tests/provider-key-literals.test.ts`: 3 passed.

Not done: the tests were not run on macOS. No case of this unit depends on the file system.
- Not done: the usage case runs against a stand-in for the process ledger, which is a later unit.

- End: Fri Dec 25 21:00:09 UTC 2026
