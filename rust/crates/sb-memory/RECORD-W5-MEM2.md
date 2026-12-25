- Start: Fri Dec 25 12:27:07 UTC 2026

# W5-MEM2: AgentDB memory

Crate `sb-memory`. Node 26.15.0 for every recording.

## Files

| TypeScript (lines) | Rust, under `src/memory/unified/` (lines without blanks) |
|---|---|
| `agentdb-memory.ts` (1838) | `agentdb_memory/` (mod 272, entry_store 355, write_pipeline 389, analysis_json 163, embedding_index 212, maintenance 474, retrieval 47, stats 159) |
| `agentdb-retrieval.ts` (637) | `agentdb_retrieval.rs` (643) |
| `agentdb-tiering.ts` (272) | `agentdb_tiering.rs` (345) |
| `session-summarizer.ts` (225) | `session_summarizer.rs` (317) |

Also `memory_store.rs`: what the memory asks of the vector store beyond what unit W5-MEM1's
`MemoryVectorStore` has. `analysis_json.rs` is `JSON.stringify` of a `StradaProjectAnalysis`.

`AgentDbMemory` has inherent methods and does not implement the `IUnifiedMemory` trait of
`sb-contracts`: that trait still names the left-out methods. The one consumer outside the adapter
(`migration.ts`) calls `storeEntry`, `retrieve` and `retrieveSemantic` only.

## Lower crates

`sb-retrieval`, `rag/vector_math.rs`: `dot_and_norms` added; `dense_cosine_similarity` uses it,
with the same result.

## Left out

| Entry | What | Proof (searched in `src`, `scripts`, tests aside) |
|---|---|---|
| W5-06 | the spans of `agentdb-memory.ts` the task lists (`ownershipFields`, `storeConversation`, `storeNote`, `storeEntries`, `retrieveByEmbedding`, `getChatHistory`, `getById`, `updateImportance`, `persistEntry`, `touch`, `compact`, `delete`, `getMigrationStatus`, `optimizeIndex`, `storePattern`, `getPatterns`, `createAgentDBMemory`, `isHashBasedEmbedding`, the second import block 125-132), `calculateImportanceScore` | the task's grep finds only the definitions, same-named methods of other classes, and `agentdb-adapter.ts`. |

The adapter's uses are `getById` (450, 927) and `persistEntry` (749, 754, 943): all inside
`getEntry`, `archiveOldEntries`, `getRawEntry` and `persistMutableEntry` (the last two serve
`resolveError` and `updateEntry` alone), which W5-03 removes (unit W5-MEM3). Its `delete` and `compact` calls are in `deleteEntry` and `compact`, also W5-03,
with no caller. `invalidateAnalysis`, which writes `cachedAnalysis` through a cast, is W5-03 too,
so no accessor for it is given. `migrationStatus` is only read by the left-out getter.

## Folded

- W5-32: the cosine of `agentdb-retrieval.ts` 565-578 is `dot_and_norms` with this caller's own
  guard against division by zero.
- W5-X5, confirmed by reading `agentdb-memory.ts` 224-293: the vector and tiering contexts are the
  SQLite context plus trait methods; only the SQLite context holds the two health flags, and tiering
  only reads the index.

## Await points

`T` is one tick. `return helper()` from an `async` method that hands on a promise is two ticks
(`start`, `yield_now`, then the await). An `async` method that awaits nothing is a `fn` returning a
ready value, or an `async` block run with `start` where the caller awaits it.

| Function | Original | Port |
|---|---|---|
| `initialize` | `openAgentDbHnswStore`, `loadEntries` | the same two |
| `shutdown` | `sizeRebuild`, `allSettled(reEmbedPasses)`, `saveEntries`, `hnswStore.shutdown` | the same four |
| `cacheAnalysis` | `storeEntry` | the same |
| `getCachedAnalysis` | none | `fn`, ready |
| `storeEntry` | `embedWithProvenance`; `writeMutex` upsert; `rebuildIndex`; `writeMutex` remove; `enforceTierLimits` | the same five |
| `retrieve` | none (returns a helper's promise) | ready, or `retrieve_semantic` |
| `retrieveSemantic`, `retrieveHybrid` | return the helper's promise | two ticks |
| `getByTier`, `promoteEntry`, `demoteEntry` | none | `fn`, ready |
| `autoTieringSweep`, `enforceTierLimits` | return the helper's promise | two ticks |
| `cleanupExpired` | `writeMutex` remove, per entry | the same |
| `rebuildIndex` | `writeMutex` replaceAll | the same |
| `loadEntries` | `embedWithProvenance` per row without a vector; `writeMutex` replaceAll | the same |
| `saveEntries` | none | run with `start` by `shutdown` |
| `hasMigrationMarker`, `setMigrationMarker` | none | `fn`, ready |
| `reEmbedHashEntries` | `pass` | the same |
| `retrieveSemantic` (helper) | `embedWithProvenance`; `hnswStore.search` | the same two |
| `retrieveHybrid` (helper) | `Promise.all` | `try_all` |
| `enforceTierLimits` (helper) | `demoteEntry`; itself; `writeMutex` with `store.remove` inside | the same |
| `autoTieringSweep` (helper) | `promoteEntry`, `demoteEntry`, `enforce` | the same three |
| `summarize` | `billedChat` | the same |
| `summarizeAndUpdateProfile` | `summarize` | the same |
| `adoptEmbeddingSize`, whose promise `shutdown` awaits | `rebuildHnswIndex(..).catch(..).finally(..)`: the member is cleared one tick after `.catch` settles, the promise settles two ticks later | the same |

The timer callbacks (`void this.autoTieringSweep(...)`, decay with `cleanupExpired`) start their
work and do not wait, in both.

## Recording

`fixtures/sb-memory/W5-MEM2/record.ts` drives `AgentDBMemory` over its public surface (and
`decaySweep`, the private sweep and the summarizer): every step's logged lines, its calls of the
embedder and the vector store, its result and the `memories` table. `cases.json` (seed 1) and
`heldout.json` (`SB_SEED=5903`, recorded after the port was committed). `db/memory.db` is written by
the original with seed 1: a row without a vector, one without provenance, a promoted persistent row,
decayed rows and a `patterns` table with a row. Both sides open a copy; run the recorder with seed 1
before another seed.

Recorded with hnswlib-node hidden (`_simulateMissingHnswForTests`), so that both sides search
exactly. Not compared: the vector store's own log lines, its estimate of its memory
(`memoryUsedBytes` and the two figures computed from it) and the measured search time. Those are
unit W4-RET1's, or the clock's.

`check.ts` and `check.json` are a second recording, by the checker of this port, replayed by
`tests/agentdb_memory_check_replay.rs`: calls that run at once with the tick of every line, a store
and an embedder that fail or take their time, timers, starts that fail, stored rows of odd shapes,
odd limits, the index's files after a shutdown, 60 drawn worlds (300 with an `SB_SEED`) and the
summarizer. Left out of it: the empty `quantizedVectors` of `metadata.json` (unit W4-RET1), and a
limit of `NaN` together with a tier filter.

## Repaired after the check

- The index entry of `storeEntry` takes the chat the caller named, else `memory`; not `default`.
- The chunks of `metadata.json` keep the member order of the original.
- `rebuildIndex` with an entry that has no vector gets as far as the original, with its error.
- Stored content, chat, tags and scores of another type than declared: the vector made at load, the
  chunk, the filters' `TypeError`, the averages of `getStats` and `getDecayStats`, and the re-embed
  pass (single and array form) follow the original.
  The port's provider takes texts only, so the refusal of the wired one (`EmbeddingCache` hashes the
  text; `agentDbEmbeddingConfig` awaits it: two ticks) is made in `agentdb_vector/`, not called.
- `retrieveHybrid`: when the text half throws, a failure of the other half is an unhandled rejection.
- The promise of a size rebuild settles two ticks after its `.finally` callback, not one.

## Checks

On the merged tree (Linux, Node 26.15.0): `cargo fmt --all --check`, `cargo clippy --workspace
--all-targets -- -D warnings` and `cargo test --workspace` (4997 passed, 0 failed) pass, as does
`src/tests/provider-key-literals.test.ts`. In one earlier, interrupted run
`sb-app`'s `front_door::a_kill_ends_the_process_with_that_signal_and_leaves_nothing_running`
(not this unit's) failed once; it passed in the full rerun and three times alone.

- End: Fri Dec 25 14:51:34 UTC 2026
