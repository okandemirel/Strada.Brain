- Start: Fri Dec 25 09:15:17 UTC 2026

# W5-MEM1: vectors, SQLite, consolidation and profiles

Crate `sb-memory` (new). Node 26.15.0 for every recording.

## Files

| TypeScript (lines) | Rust, under `src/memory/` (lines) |
|---|---|
| `text-index.ts` (200) | `text_index.rs` (281) |
| `retrieval-filters.ts` (277) | `retrieval_filters.rs` (397) |
| `unified/agentdb-sqlite.ts` (574) | `unified/agentdb_sqlite/` (mod 467, row 509, entry_map 87, schema.sql 38) |
| `unified/agentdb-time.ts` (26) | `unified/agentdb_time.rs` (33) |
| `unified/agentdb-vector.ts` (857) | `unified/agentdb_vector/` (provenance 78, embedder 89, index_store 513, reembed_job 499, mod 23) |
| `unified/consolidation-types.ts` (137) | `unified/consolidation_types.rs` (107) |
| `unified/consolidation-engine.ts` (1157) | `unified/consolidation_engine/` (mod 199, ownership 151, cluster_planner 280, merge_executor 621, repository 172, cycle_runner 163) |
| `unified/user-profile-store.ts` (451) | `unified/user_profile_store.rs` (566) |
| `unified/task-execution-store.ts` (134) | `unified/task_execution_store.rs` (190) |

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
| `resolveAutonomousModeWithDefault` | setAutonomousMode (69), returned `isAutonomousMode` | the same two; the returned promise takes its two extra microtasks |
| `setAutonomousMode` | none | `fn`, ready value |
| `isAutonomousMode` | setAutonomousMode (381), expired case only | one, same case |
| `loadEntriesWithoutHnsw` | none | none |
| `embedWithProvenance` | provider (200) | one |
| `openAgentDbHnswStore` | createHNSWVectorStore (287), returned createHNSWVectorStore after the removal | the same two; the returned promise as above |
| `rebuildHnswIndex` | mutex reset (382), create (385), load (394), mutex upsert (422), embed (428), mutex upsert (441) | the same six, same order (`rebuild_hnsw_index`, `rebuild_one`, `upsert_locked`) |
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
  seven files: 193 ported, 7 left with their reason.
- Recorded worlds: `fixtures/sb-memory/W5-MEM1/record.ts` runs scripted worlds on the original
  (consolidation timelines on a pinned clock with every collaborator call, log line, event, table and
  index state in order; re-embed passes; index rebuilds; store operation sequences; `memory.db` files written by
  Node, current and pre-consolidation schema; pure functions; histogram vectors).
  `tests/replay.rs` runs the same worlds on the port: `cases.json` (386) equal.
- Held out: `heldout.json` (386) is the same script with `SB_SEED=7041`, recorded after the port was
  written: equal.
- Checked: `odd.ts` stores rows whose members have another JSON type or a lone surrogate and takes
  them through load, filters, ownership, persist, decay, consolidation and undo; runs two calls at
  once with a change of rows or schema between their microtasks; and counts the microtasks of every
  async function. `odd.json` (213) equal. It does not count `openAgentDbHnswStore`, whose store
  opens files.
- Members a typed field cannot hold stay in `base.read_from`; filters, ownership and consolidation
  ask there first.
- Differences left, all for stored values no writer makes: a filter on `tags` stored as a number or
  an object matches nothing where the original throws; `summarizeWithLLM` gets `""` for a content
  that is no text; an id list in `consolidation_log` that nests an array restores under the
  inner id; the vector entry's `filePath` is well-formed text.
- Seen by reading only, not run: a `created_at` that is no number, a NULL profile `language`, and
  ids that are no text in the histogram-merge listing may come out differently.
- Not replayed: a re-embed pause above zero (the recording's clock does not move, the replay's
  does; `tests/agentdb_vector_test.rs` covers the pause).
- A `patterns` table of an old database is neither read nor changed. With `pattern_key` in it, the
  original also removes its duplicate keys and adds a unique index. Without `pattern_key` or
  `confidence`, the original's index statements fail and it falls back to a database in memory,
  where the port opens the file. `db/old.db` holds the current shape of the table.

## Test hooks

Behind `test-hooks` only: `agentdb_time::set_now_fn`, `ids::set_random_source`,
`agentdb_sqlite::fail_next_opens`.

## Gates

Linux, Node 26.15.0, `origin/feat/rust-port` at 50154a8 merged in: `cargo fmt --all --check`,
`cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` pass
(3472 passed, 0 failed, 4 ignored). After that run one test of this crate was added and an unused
dependency removed; fmt, clippy and the crate's tests pass with both. Not run on macOS.
- End: Fri Dec 25 11:17:14 UTC 2026
