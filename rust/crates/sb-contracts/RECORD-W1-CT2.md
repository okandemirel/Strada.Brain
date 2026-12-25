# Port record W1-CT2: contracts (learning, memory, RAG, vault, skills)

- Start: Fri Dec 25 02:00:14 UTC 2026

## Files and line counts

Paths are under `src/` (original) and `rust/crates/sb-contracts/src/` (port).

| Original | lines | Port | lines |
| --- | ---: | --- | ---: |
| learning/types.ts | 1040 | learning/types/{mod,ids,instinct,trajectory,verdict,artifact,stats}.rs | 774 |
| learning/error-signature.ts | 140 | learning/error_signature.rs | 177 |
| learning/chains/chain-types.ts | 387 | learning/chains/chain_types.rs | 531 |
| memory/memory.interface.ts | 727 | memory/{memory_interface,entry,query,manager}.rs | 651 |
| memory/unified/unified-memory.interface.ts | 752 | memory/unified/unified_memory_interface/*.rs | 487 |
| rag/rag.interface.ts | 722 | rag/{rag_interface,types,traits}.rs | 498 |
| rag/docs/doc-rag.interface.ts | 73 | rag/docs/doc_rag_interface.rs | 65 |
| vault/vault.interface.ts | 133 | vault/vault_interface.rs | 257 |
| vault/symbol-extractor/symbol-extractor.interface.ts | 20 | vault/symbol_extractor/symbol_extractor_interface.rs | 39 |
| skills/types.ts | 102 | skills/types.rs | 113 |

The generated modules `learning_types` and `vault_vault_interface` are gone; `traits.rs` has only
module paths edited. The declarations W1-CT3 made of `learning/types.ts` and `chain-types.ts` are
kept under the same paths. `open_union.rs` is new. No lower crate changed. `src/` and `scripts/`
are unchanged.

## How values are carried

- A string union that a later unit reads back from a stored row, a file or model output without
  checking it is an enum with `Other(String)`, made by `From<&str>`. Unions the code itself
  computes are closed. The routing unions inside a stored trajectory or artifact
  (`TrajectoryPhaseReplay`, `RuntimeArtifact.task_types`) are held as their text.
- Records kept as JSON have `read_from`: the object they were read from, with its member order
  and the members no field names. It is empty for a new record; a writer takes each named
  member's value from its field. `to_signature_error_details` sets it to the object the original
  builds, which gives the member order.
- Text of a model, a tool, a user or a file is `sb_js::JsString`. Ids, names and paths are
  `String`. The signatures of `traits.rs` keep `String`.
- A `Promise<Result<T, Error>>` is `Result<Result<T, AppError>, AppError>`: the outer error is a
  rejection, the inner one an error result.
- A method the source marks optional gives `None`. Where it is async the `None` comes from the
  call, before any future, so a presence check is the call itself; a caller that goes on to use
  the method starts the future it got.
- A memory entry is a base and the fields of its kind (`Entry<B>`); `widen` gives a
  `MemoryEntry`. A unified entry seen as a `MemoryEntry` keeps its extra state in
  `base.unified`. A chunk is a base and a body; which kind it is comes from the kind's text.
- `Record<string, ...>` is `sb_js::json::Object` or a `Vec` of pairs, in insertion order.
  `Partial<...>` updates of an entry are an `Object`, spread as the source spreads it.
- `DEFAULT_MEMORY_CONFIG` of the unified memory is `default_memory_config()`, since the type holds
  functions of one thread. `DEFAULT_LEARNING_CONFIG` is a `LazyLock`.
- `parse_llm_json_output` gives the parsed `Value`; each chain type reads it with `from_parsed`.
- `safe_stringify` cannot fail: a `Value` has nothing `JSON.stringify` throws on, so the
  original's `String(value)` path has no input.

## Exported names

Every exported name of the ten files is in the crate, except those below. Schemas are functions
in snake case; the types zod infers are structs.

## Left out, with the proof

The spans of the unit brief (A4, A5, A6, A7, A15, A16, A24) and the forward-only
`export ... from` lines (C2b). A search of the imports, `export *` lines and inline
`import("...")` types under `src/`, `scripts/` and `web-portal/src` found these uses only:

- `learning/chains/index.ts` re-exports `ChainStepMapping`, `CompensatingAction` and
  `COMPOSITE_TOOL_METADATA`; `rag/docs/index.ts` re-exports `DocIndexingConfig`.
- Test files import the types `ChainStepMapping`, `CompensatingAction` and `EmbeddingResult`.
  The first two shapes are structs here, since `ChainMetadata` and `ChainStepNode` hold them.
- `agentdb-memory.ts` imports the `DEFAULT_MEMORY_CONFIG` of the unified memory, which is ported.
- No `.rebuild(` call outside tests.

## Await points

No function of these files with a body is async, so there is none to compare. The async members
of the interfaces are trait methods without a body; each method is async in the port exactly
where the source returns a `Promise`.

## Tests and fixtures

- `rust/fixtures/sb-contracts/W1-CT2/`: record.ts, cases.json (5093 cases) and heldout.json
  (5089 cases, `SB_SEED=8831`, made after the port was written), recorded with Node 26.15.0;
  ported-tests.txt. Ids made at run time are compared by shape. No case depends on the system.
- Test files: chain_types_test, error_signature_test, learning_types_test, contract_shapes_test
  (from the review), w1_ct2_replay, w1_ct2_heldout_replay.
- Left: the three cases of `instinct-provenance.test.ts`, which run the learning pipeline and
  storage of a later unit.

## Independent review

A checker who did not write the port compared it with the original: 16,673 cases of its own
recorded from the TypeScript and replayed, a script over exported names, fields, optional marks and
literals, a reading of the interface traits and of the main load, save and parse paths of the
implementations (not exhaustive), and the ported tests against the originals. Values and error text
of the cases were equal.

Repaired:
- `UnifiedState` had a required vector beside the optional one of its base; the base field is now
  the only one (`contract_shapes_test`).
- `read_from` removed from `VerdictDimensions`, `VerdictOverrides` and `PartialTierConfig`, which
  nothing reads back (`contract_shapes_test`).
- `should_produce_v2_that_passes_the_v2_schema` now uses the migration's result.

Left as it is:
- The typed chain readers give an absent member for one set to `undefined` explicitly. JSON text
  cannot carry that, and nothing in `src/learning/chains` tells the two apart.
- For the memory unit: an entry whose stored form has none of the fields of its kind is held as
  `MemoryEntryBody::Other` with the kind's name.
- End: Fri Dec 25 02:55:43 UTC 2026
