- Start: Fri Dec 25 19:23:48 UTC 2026

# W5-LRN4: tool chains

Ported: `src/learning/chains/` to `sb_learning::learning::chains`. `src/` is unchanged. The crate
is not wired into a binary.

## Files and line counts

| Original | lines | Port, rust/crates/sb-learning/src/learning/chains/ | lines |
| --- | ---: | --- | ---: |
| chain-detector.ts | 127 | chain_detector.rs | 160 |
| chain-manager.ts | 309 | chain_manager.rs | 442 |
| chain-rollback.ts | 184 | chain_rollback.rs | 160 |
| chain-synthesizer.ts | 496 | chain_synthesizer.rs | 654 |
| chain-validator.ts | 221 | chain_validator.rs | 214 |
| composite-tool.ts | 650 | tool.rs, plan.rs, executor.rs, mapping.rs, events.rs | 149, 98, 450, 160, 40 |
| index.ts | 44 | mod.rs | 24 |
| | | storage.rs, support.rs (new) | 38, 76 |

## Left out

- [W5-26] `ChainManager.activeCount` (chain-manager.ts 305-308). Proof:
  `grep -rnE "getQuarantinedInstincts|enforceMaxInstincts|tierFromAction|clearActiveErrors|unjudgedExposures|\.activeCount\b" src`
  outside test files finds `.activeCount` only in `src/dashboard/templates/dashboard.js`, a
  field of the agents' API answer. The other names are other units'.
- The `AbortController` of `executeDAG` and its `signal.aborted` branches: the signal is read
  only inside a batch and aborted only after that batch has settled, and each batch has a new
  one. No branch can see it aborted.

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
  stored chain's name is replaced there. The synthesizer's schema allows no such name.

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
