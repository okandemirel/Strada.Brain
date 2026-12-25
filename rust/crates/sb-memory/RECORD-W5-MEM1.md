- Start: Fri Dec 25 09:15:17 UTC 2026

# W5-MEM1: vectors, SQLite, consolidation and profiles

Crate `sb-memory` (new). Node 26.15.0 for every recording.

## Files

| TypeScript (lines) | Rust, under `src/memory/` (lines) |
|---|---|
| `text-index.ts` (200) | `text_index.rs` (281) |
| `retrieval-filters.ts` (277) | `retrieval_filters.rs` (337) |
| `unified/agentdb-sqlite.ts` (574) | `unified/agentdb_sqlite/` (mod 461, row 352, entry_map 87, schema.sql 38) |
| `unified/agentdb-time.ts` (26) | `unified/agentdb_time.rs` (33) |
| `unified/agentdb-vector.ts` (857) | `unified/agentdb_vector/` (provenance 78, embedder 89, index_store 472, reembed_job 488, mod 23) |
| `unified/consolidation-types.ts` (137) | `unified/consolidation_types.rs` (107) |
| `unified/consolidation-engine.ts` (1157) | `unified/consolidation_engine/` (mod 190, ownership 103, cluster_planner 289, merge_executor 666, repository 172, cycle_runner 140) |
| `unified/user-profile-store.ts` (451) | `unified/user_profile_store.rs` (562) |
| `unified/task-execution-store.ts` (134) | `unified/task_execution_store.rs` (188) |

Also `unified/ids.rs` (random ids, `Math.random`/`randomUUID`) and `unified/store_error.rs`.

No lower crate was changed.

## Left out

| Entry | What | Proof (searched in `src`, `scripts`, tests aside) |
|---|---|---|
| W5-06 | patterns table, its two indexes and statements, `migratePatternDedup` and its two calls, the two pattern functions (`agentdb-sqlite.ts` 41-47, 58-59, 93-99, 147-170, 228, 247, 305-321) | `storePattern`/`getPatterns` have no caller. An old database with the table opens (`fixtures/.../db/old.db`). |
| W5-18 | `generateEmbedding` (212-222), `detectAndHandleDimensionMismatch` (303-344) of `agentdb-vector.ts` | the mismatch function has no caller; `stage-agents.ts` has a local `generateEmbedding` and imports neither. `rebuildHnswIndex` is ported. |
| W5-30 | `TextIndex.rebuild`, `getDocumentCount` | no `.rebuild(` or `.getDocumentCount(` call. |
| W5-31 | consolidation option `agentId` (269, 288, 321) | only stored, never read; `stage-agents.ts` does not pass it. |

W5-06's grep also lists `getById` and `persistEntry` calls in `agentdb-adapter.ts`; those
are the W5-03 callers, another unit's. `persistEntry` of `agentdb-sqlite.ts` is a free
function with live callers and is ported, with its test cases.

## Folded

- W5-32: the vector entry built at `agentdb-vector.ts` 443-457 and 795-809 is one function
  (`vector_entry_of`).
- W5-X2: `loadEntriesWithoutHnsw` and `loadEntries` of agentdb-memory share one row reader
  (`agentdb_sqlite::row`); only `embeddingProvenance` is left to the caller, as the entry says
  (confirmed by comparing 503-535 with agentdb-memory 1556-1589).

## Await points

Every `async` function of the originals, in the original's order. A line number is the TS `await`.

| Function | TS awaits | Rust |
|---|---|---|
| `resolveAutonomousModeWithDefault` | setAutonomousMode (69), returned `isAutonomousMode` | the same two |
| `setAutonomousMode` | none | `fn`, ready value |
| `isAutonomousMode` | setAutonomousMode (381), expired case only | one, same case |
| `loadEntriesWithoutHnsw` | none | none |
| `embedWithProvenance` | provider (200) | one |
| `openAgentDbHnswStore` | createHNSWVectorStore (287) | one |
| `rebuildHnswIndex` | mutex reset (382), create (385), load (394), mutex upsert (422), embed (428), mutex upsert (441) | 314, 323, 332, `upsert_locked`, 455, `upsert_locked` of `index_store.rs`, same order |
| `embedRows` / `embedOneByOne` | single (601), batch (620), one-by-one (616, 630) | single, batch, one call for both one-by-one paths |
| `reEmbedHashEntries` | hasMarker (692), pause (709), embedRows (733), mutex upsert (788, 793), setMarker (835) | the same five, same order |
| `findClusters` | search (480) | one per seed |
| `findAllClusters` | findClusters (1138) | one per tier |
| `processCluster` | summarize (576), embed (579), mutex or plain finalize (768, 770) | the same |
| `doHnswAndFinalize` | remove (724), upsert (730) | `index_and_finalize`, the same two |
| `runCycle` | findAllClusters (806), processCluster (841) | the same |
| `preview` | findAllClusters (876) | one |
| `undo` | mutex or plain restore (1032) | the same |
| `doUndoHnsw` | remove (1010), upsert (1016) | `undo_index`, the same two |

## Proof

- Test counterparts: `rust/fixtures/sb-memory/W5-MEM1/ported-tests.txt` lists all 200 cases of the
  seven files: 186 ported, 14 left with their reason.
- Recorded worlds: `fixtures/sb-memory/W5-MEM1/record.ts` runs scripted worlds on the original
  (consolidation timelines on a pinned clock with every collaborator call, log line, event, table and
  index state in order; re-embed passes; store operation sequences; `memory.db` files written by
  Node, current and pre-consolidation schema; pure functions; histogram vectors).
  `tests/replay.rs` runs the same worlds on the port: `cases.json` (346) equal.
- Held out: `heldout.json` (346) is the same script with `SB_SEED=7041`, recorded after the port was
  written: equal.
- Not replayed: a re-embed pause above zero (the recording's clock does not move, the replay's does;
  `tests/agentdb_vector_test.rs` covers the pause) and `rebuildHnswIndex` (covered by its tests).

## Test hooks

Behind `test-hooks` only: `agentdb_time::set_now_fn`, `ids::set_random_source`,
`agentdb_sqlite::fail_next_opens`.
