- Start: Fri Dec 25 23:39:06 UTC 2026

# W4-RET2: RAG pipeline, embeddings and framework docs

## Files

| original (`src/rag/`) | lines | port (`src/rag/`) |
|---|---|---|
| `rag-pipeline.ts` | 649 | `rag_pipeline/{mod,indexer,retriever,context_format,store_factory}.rs` |
| `docs/composite-rag-pipeline.ts` | 292 | `docs/composite_rag_pipeline.rs` |
| `docs/doc-chunker.ts` | 252 | `docs/doc_chunker.rs` |
| `docs/doc-rag-pipeline.ts` | 252 | `docs/doc_rag_pipeline.rs` |
| `docs/framework-reranker.ts` | 112 | `docs/framework_reranker.rs` |
| `docs/index.ts` | 19 | `docs/mod.rs` |
| `docs/version-tagger.ts` | 72 | `docs/version_tagger.rs` |
| `embeddings/embedding-cache-codec.ts` | 113 | `embeddings/embedding_cache_codec.rs` |
| `embeddings/embedding-cache.ts` | 302 | `embeddings/embedding_cache.rs` |
| `embeddings/embedding-resolver.ts` | 238 | `embeddings/embedding_resolver.rs` |
| `embeddings/hash-embeddings.ts` | 87 | `embeddings/hash_embeddings.rs` |
| `embeddings/ollama-embeddings.ts` | 127 | `embeddings/ollama_embeddings.rs` |
| `embeddings/openai-embeddings.ts` | 116 | `embeddings/openai_embeddings.rs` |
| `README.md` | 102 | module docs |

`docs/chunk_members.rs` and `embeddings/shared.rs` hold what several files of the port share.

Changes outside the files of this unit, all additive:

- `rag/mod.rs`: three module lines.
- `rag/reranker.rs`: `extract_query_terms` and `compute_keyword_score` are `pub(crate)`.
- `rag/vector_store/flat_store.rs`: `FileVectorStore::store_path`.
- `Cargo.toml`: dependencies `sb-providers` and `sb-values`.
- `sb-contracts`, `rag/traits.rs`: `EmbeddingReply` and `IEmbeddingProvider::embed_reply`, which has
  a default. The cache asks with it, so that a vector the provider's answer lacks is told from an
  empty one; OpenAI and Ollama answer it.

## Left out or folded

Each proof was checked with a search over `src` and `scripts`.

- W4-24: `RagPipeline.getStats` and `getHNSWStats`, `CompositeRagPipeline.getStats`, the cache's
  `CacheStats`, `getCacheStats` and counters, `HashEmbeddings.embedOne`, the doc pipeline's
  `chunkCount` with `indexedChunkCount`, `hasVersionChanged` and its re-export. `getCacheStats`,
  `embedOne`, `hasVersionChanged` and `chunkCount` have definitions, re-exports and tests only
  (`vault` has an unrelated `chunkCount`); the `getStats` call of `bootstrap.ts` is on the learning
  pipeline.
- **`sb-contracts`' `IRAGPipeline` still declares `get_stats` as required.** The code pipeline
  answers with the last walk's statistics, the composite forwards to it, and
  `sb-tools::code_search_paths` forwards it too.
- W4-16: the three HNSW start-up branches are one call with one of three log lines;
  `forceMigration` is only declared and read in `rag-pipeline.ts`.
- W4-30: the framework reranker uses `extract_query_terms` and `compute_keyword_score` of
  `reranker.rs`.

## Await points

An `await` of an async function of the original is `start(f()).await`. "Turn" is a `set_immediate`
standing for file system work that leaves the loop.

| function | original | port |
|---|---|---|
| `initialize` / `open` | `initializeHNSW` or `vectorStore.initialize` | the same |
| `initializeHNSW` | `createHNSWVectorStore`; `vectorStore.initialize` on failure | the same |
| `shutdown` | the active store's `shutdown` | the same |
| `indexFile` | returns `inTurn`'s promise | one microtask, then the turn's task |
| `inTurn` | `previous.then(update)`, `run.then`, `settled.then` | reactions in the same order |
| `indexContent` | `removeByFile`, `embed`, `upsert` | the same |
| `removeFile` | `inTurn`; inside, `removeByFile` | the same |
| `removeByFile` | store's `removeByFile` | the same, one promise deeper as the original |
| `indexProject` | `glob`; per file `inTurn` of `readFile` + `indexContent`; per gone file `inTurn` of `removeByFile` | the same; `glob` and `readFile` take a turn |
| `search` | `embed`, store `search` | the same |
| composite `initialize`, `shutdown` | `allSettled` of the two | `all` of two tasks that drop errors |
| composite `indexFile`, `removeFile` | returns the code pipeline's promise | task, one microtask, await |
| composite `indexProject` | code `indexProject`; `indexPackage` per root | the same |
| composite `search` | `embed`; returns code `search` (two places) or awaits it; doc `search` | the same |
| doc `initialize`, `shutdown` | store's | the same |
| doc `indexPackage` | three times `glob` and, per file, `index*File`; `removeStaleChunks` | the same; `glob` takes a turn |
| doc `removeStaleChunks` | `remove` | the same |
| doc `index*File` | `readFile`, `storeSourceChunks` | the same |
| `storeSourceChunks` | `embedAndStore` | the same |
| `embedAndStore` | `embed`, `upsert` | the same |
| doc `search` | returns the store's promise | task, one microtask, await |
| cache `initialize` | `readPersisted` | the same, ready at the call |
| cache `readPersisted` | `readFile` (binary, then legacy) | blocking reads: a `fn` |
| cache `shutdown` | `mkdir`, `writeFile` | blocking calls, each a ready value |
| cache `embed` | `inner.embed` | the same, as `embed_reply` |
| OpenAI `embed` | `embedBatchWithRetry` per batch | the same |
| `embedBatchWithRetry` | `fetchWithRetry`, `response.json` | the same |
| Ollama `embed` | batch endpoint; returns the sequential one's promise | the same, with its microtask |
| batch / sequential endpoint | `fetch`, `response.text` or `response.json` | the same |
| hash `embed` | none | none |

The cache's file reads and writes are blocking calls, as elsewhere in `rust/`; glob and `readFile`
of the two indexers take a turn of the loop because calls made meanwhile go ahead of them.

## Replay

`fixtures/sb-retrieval/W4-RET2/record.ts` records the original with Node 26.15.0;
`tests/w4_ret2_replay.rs` replays `cases.json`, 463 cases over 14 operations, with the order of
embed, store, fetch and log calls. Seven held-out seeds (101 to 707, 1,480 cases each) match;
`SB_W4_RET2_CASES` names such a recording. Providers answer from a scripted `fetch` that records the
request bytes; there was no live provider and no local Ollama.

Checked afterwards with inputs of another hand, eight seeds of 6,450 cases: odd names, folders and
links among the files, stores that throw, calls that run at once, damaged and odd cache files, and
providers asked through the cache. The original ran with one file system thread
(`UV_THREADPOOL_SIZE=1`). Repaired, each with a recorded case: an answer without a vector or without `embeddings` behind
the cache (`openai-cached-*`, `ollama-cached-*`), a legacy cache entry without a key, which keeps its
place (`cache-legacy-no-key`), and which entry a refused save names
(`cache-legacy-short-row-first`). The size a cache with negative dimensions is refused for was
repaired after that (`encode-negative-size`).

Not compared in the recordings:

- The lines of `[HNSWVectorStore]`, and scores beyond six decimals: the store is unit W4-RET1's,
  whose index is exact where the original's is the HNSW library.
- Vectors with elements that are no numbers, which the port holds as the numbers they stand for.
- The order between two walks running at once: the random scenarios ask for at most one at a time.

## Differences that remain

- `EmbeddingBatch` holds no `undefined` or `null`: from `embed` of a provider that is not behind the
  cache, an answer without a vector or without `embeddings` gives an empty list, and a vector that
  is `null` or no list is an empty one everywhere.
- Members of a stored documentation chunk of another JSON type than the original writes (a title
  that is a number) are read as missing, as RECORD-W4-RET1.md says of the stores.
- A legacy JSON cache with an `embedding` that is no array holds an empty vector.
- A package or MCP version that is not a string is held as its text.
- `frameworkOnly` and `projectOnly` reach the composite pipeline through `search_framework` only:
  the trait's `SearchOptions` cannot carry them, and no caller in `src` sets them.
- An OpenAI batch size of zero or less ends the list. No configuration sets one.
- End: Sat Dec 26 02:27:10 UTC 2026
