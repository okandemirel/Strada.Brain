# W4-RET1 port record: sb-retrieval (vector stores, chunking, file patterns)

- Start: Fri Dec 25 06:39:08 UTC 2026

## Files

Original (read only), 3809 lines:

| original | lines | port under `src/rag/` |
|---|---|---|
| `hnsw/hnsw-vector-store.ts` | 1447 | `hnsw/hnsw_vector_store/`: `mod` (store facade), `exact_index`, `catalog`, `compaction`, `search`, `writer`, `persist/{sidecar,legacy}`, `config`, `js_map` |
| `hnsw/quantization.ts` | 414 | `hnsw/quantization` (type names and the length of a copy) |
| `vector-store.ts` | 933 | `vector_store/`: `flat_store`, `simmath`, `store_files`, `flush_scheduler` (no `hnsw_graph`: W4-01) |
| `vector-math.ts` | 66 | `vector_math` |
| `file-pattern.ts` | 438 | `file_pattern` |
| `chunker.ts` | 401 | `chunker` |
| `reranker.ts` | 110 | `reranker` |

Added for the port: `chunk_json` (a stored chunk keeps the object it came from, so it is written
back with the same members in the same order), `error` (`StoreError`, whose text is the original's),
`fsx` (the file calls with Node's error text).

Lower crates: no change. `Cargo.lock` gains this crate. Dependencies: sb-js, sb-rt, sb-log,
sb-contracts, sb-codeintel, async-trait, sha2, thiserror.

## Left out, with the proof checked

Searches ran over `src` and `scripts`, tests excluded.

| entry | left out | check |
|---|---|---|
| W4-01 | the graph inside `FileVectorStore`, and its `exactScanMaxFloats` option | the only other users of `HNSWIndex`/`exactScanMaxFloats` are tests of `vector-store.ts` |
| W4-05 | the scalar copies themselves, their fallback in a rebuild, their sidecar field and reload | `quantizationType` outside the store belongs to the memory layer's own config; the store reads the copies only for the statistics, which are computed from a length per vector |
| W4-06 | `ProductQuantizationConfig`, `ProductQuantizer`, `computeQuantizationStats`, `getRecommendedQuantization` | no use outside `quantization.ts` |
| W4-23 | `vectorNorm`, `dotProduct`, `normalizeVector` of vector-math | every import of `vector-math` takes `denseCosineSimilarity` |
| W4-25 | `searchFiltered`, `isExactSearch`, `_simulateMissingHnswForTests` | the one other mention is a comment in `hnsw-write-mutex.ts` |

With one index there is also no path for a missing library: `is_hnsw_available` is always true, the
"not available" error and the exact-search warning do not exist, and the calls only the native
index has (`resizeIndex`, `setEf`, `readIndex`) are not ported.

The error "Product quantizer required for product quantization" stays: a config can ask for it.

## Await points

`await f()` of an async function is `start(f()).await`. An async function that awaits nothing is a
`fn`; a caller's await of it is one `yield_now` where it stands between other steps.

| function | original | Rust |
|---|---|---|
| `initialize` | `loadIndex`; `migrateFromLegacy` | the same two (`open_store`) |
| `shutdown` | `saveIndex` | `save_index` |
| `upsert` | wait loop; `applyUpsert` | `wait_for_index`; `apply_upsert` |
| `applyUpsert` | per update `import(quantization)`; `insertEntries` | 7 `yield_now`; `insert_entries` |
| `upsertBatch` | wait loop; `insertEntries` | the same |
| `insertEntries` | `yieldToEventLoop` per slice; `import(quantization)` | `set_immediate`; 7 `yield_now` |
| `replaceAll` | wait loop; `insertEntries` | the same |
| `remove`, `removeByFile` | wait loop | `wait_for_index` |
| compaction task | `rebuildIndex`; detached `withLock`; `setImmediate` | the same, detached `start`; `set_immediate` |
| `rebuildIndex` | wait loop; `rebuild` | the same |
| `rebuildFromLiveChunks` | `insertEntries` | the same |
| `saveIndex` | wait loop; `save` (`drainWrites().then(writeIndexFiles)`) | the same chain, with one `yield_now` for the tick in which `then` adopts the second promise |
| `drainWrites` | `yieldToEventLoop` | `set_immediate` |
| `writeIndexFiles` | `writeIndex` (async, awaits nothing) | `yield_now` |
| `loadIndex` | `import(quantization)`; `readIndex` (native only) | 7 `yield_now` |
| `migrateFromLegacy` | `saveIndex` | `save_index` |
| `createHNSWVectorStore` | `initialize` | `initialize` |
| flat `upsert` | per batch `upsertBatch` (async, awaits nothing) | `yield_now` |
| flat `removeByFile` | `remove` (async, awaits nothing) | `yield_now` |
| flat `initialize`, `shutdown`, `remove`, `search`; hnsw `search` | none | `fn` |

The count of 7 for an `import()` of a module that is already loaded was measured in Node 26.15.0
under tsx, the recorder's loader; a recorded case that reads the statistics during a background
rebuild depends on it. The product runs built output, where a probe with plain Node counted 6.

## Where the port's form differs

- A rejected `chunk` value of a stored file (no object) is kept and written back as it was; an id
  such a chunk lacks is written as `null`.
- `glob_pattern_problem` answers in text, so a lone surrogate quoted in a refusal is replaced.
- The chunk key order written for a producer other than the chunker is that of `read_from`; such a
  producer sets it.
- Stored members of another JSON type than the original writes (an index as text, an id as an
  object, a chunk of the flat store without an id) are read as a number or as text, where the
  original keeps the odd value as it is.
- `getMemoryUsage` and `getHNSWStats` return a `Result`: on a stored chunk without text the
  original throws there.

## Recording

Node 26.15.0, `npm ci` run under it. `record-pure.ts` (3243 cases) and `record-stores.ts` (186
scenarios) through `sb-replay/node/record.mjs`. Held out, drawn after the port with `SB_SEED` 9001
and 5551: 150 scenarios and 3240 cases per seed, all equal on the first run.

Checked afterwards with inputs of another hand: 16,600 cases of the pure functions, 480 scenarios of
calls that run at once and 1,400 of stored files that do not fit. Repaired, each with a recorded case
or a test: `null` among the `deletedIndices` of a file, the bits of a NaN in the vector file, chunks
without an id, and the error texts of `rmSync` and of a read or write that fails after the open.
Not repaired: the stored members of another JSON type named above. The recorded `overlap-*`
scenarios keep the await order checked.

Store files both ways: `tests/interop.rs` with `fixtures/sb-retrieval/W4-RET1/driver.ts` (original
with hnswlib, original with its exact index, flat store with its manifest).

## Benchmark

`cargo test --release -p sb-retrieval --test bench -- --ignored --nocapture`, 4 cores, 100,000
vectors, search on one thread, 100 queries for the top 10:

| dimensions | add | search median / p95 / max | save | open | reported memory |
|---|---|---|---|---|---|
| 384 | 0.81 s | 110 / 125 / 131 ms | 1.3 s | 1.5 s | 194,355,600 B |
| 1536 | 1.86 s | 299 / 346 / 403 ms | 2.1 s | 2.6 s | 655,155,600 B |

The search is a full scan and a sort. The original with hnswlib answers from a graph, so a large
store searches more slowly here; that follows from having the one exact index.

## Tests

`fixtures/sb-retrieval/W4-RET1/ported-tests.txt` lists every case of the ten test files with its
Rust counterpart, or why it is dropped or left. The time limits are the originals'; the three large
benchmarks of `hnsw-performance` are `#[ignore]`d.

Two switches exist for tests only, behind the `test-hooks` feature, which no product build
enables: `pretend_case_insensitive_platform` and `hold_index_writes`.
`hnsw_exact_fallback_test.rs` holds the live cases of `hnsw-exact-fallback.test.ts`.

`cargo test --release -p sb-retrieval --test hnsw_performance_test -- --ignored`: the 10,000 and
100,000 vector cases pass within the original's limits (debug too). The 1,000,000 vector case is
`it.skip` in the original; here the process is killed for lack of memory on a 16 GB machine, so it
has not passed.

Beyond the task's candidate list, these have no counterpart: four quantization cases of the scalar
copies (W4-05), the graph-visit bound of `hnsw-performance`, the lockfile case of `file-pattern`
and the two cases of `watch-inside-dot-dir` (no Rust watcher on this base). Re-pointed cases no
longer assert reconstruction error, `Math.random` draws or visited graph nodes.

## Gates, after merging `origin/feat/rust-port`

Node 26.15.0. `cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings`
pass; `cargo test --workspace`: 2688 passed, 0 failed, 4 ignored.

## Not done

- The stored members of another JSON type (see "Where the port's form differs"), including a
  chunk without `filePath` (listed as `""`) and `dimensions` that are text, null or a fraction.
- Nothing was run on macOS or Windows.


- End: Fri Dec 25 08:22:20 UTC 2026
