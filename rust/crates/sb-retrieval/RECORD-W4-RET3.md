- Start: Fri Dec 25 09:44:54 UTC 2026

## What was ported

`src/vault` (TypeScript, lines) to `src/vault` of this crate:

| original | lines | here |
|---|---|---|
| sqlite-vault-store.ts | 728 | sqlite_vault_store/{mod, schema_migrations, file_chunk_repo, fts_index, symbol_graph_repo, note_meta_repo, vector_map_repo, reindex_unit_of_work}.rs |
| schema.sql | 114 | sqlite_vault_store/schema.sql (byte for byte; a test compares them) |
| path-policy.ts | 486 | path_policy/{policy, safe_fs, redact}.rs; `canonicalVaultPath` is in sb-security |
| chunker.ts, hash.ts | 105, 34 | chunker.rs, hash.rs |
| env-helpers.ts, discovery.ts | 27, 100 | env_helpers.rs, discovery.rs |
| fts-query.ts, glob-match.ts | 81, 110 | fts_query.rs, glob_match.rs |
| ppr.ts, query-pipeline.ts | 72, 66 | ppr.rs, query_pipeline.rs |
| embedding-adapter.ts | 186 | embedding_adapter.rs |
| canvas-generator.ts | 374 | canvas_generator.rs |
| watcher.ts | 261 | watcher/{mod, native}.rs |
| write-hook.ts, symbol-summarizer.ts | 32, 46 | write_hook.rs, symbol_summarizer.rs |
| vault-registry.ts | 281 | vault_registry.rs (`VaultDirectory`); `VaultInitState` is in sb-contracts |

`node.rs` and `error.rs` hold the `node:path`/`node:fs` calls and the thrown values they share.

## Left out, with proof

Another unit's (W4-RET4 and the store writers with no production caller):

- `VaultRegistry.query`, `VaultRegistry.hasFactory`, `listIndexableFiles`, `ObsidianVault`'s writers.
- `upsertSymbol`, `upsertEdge`, `upsertWikilink`, `markWikilinkResolved` (with its statement),
  `listTableNamesForTest`. `upsertChunk` is ported: `scripts/bench/retrieval-quality.mjs:271`
  calls it.

`grep -rnE "\.(rebuild|writeNote|deleteNote|getNote|getActiveNote|hasFactory)\(" src scripts` hits
only `obsidian-vault.ts:443` (that class's own `deleteNote`) and `DevKnowledgeWriter`'s own
`writeNote` (`dev-knowledge-writer.ts:240`, `learning-pipeline.ts:2732`).
`grep -rnwE "upsertSymbol|upsertEdge|upsertWikilink|markWikilinkResolved" src scripts` finds the
definitions and no caller outside tests; `listIndexableFiles` and `listTableNamesForTest` are only
defined. The vault trait of sb-contracts declares no `rebuild`, so there is nothing to stub.

Ported as asked (the owner's list): frontmatter and tag statements, methods and the transaction
section, tables `vault_frontmatter` and `vault_tags`.

## Await points

`ready(..).await` stands for one `await` of an `fs/promises` call, `start(f()).await` for `await`
of an async function. `void f()` is `start` without `.await`.

| function | original | here |
|---|---|---|
| getIndexableFileInfo | lstat, hasSymlinkAncestor, realRelPathInside, isLikelyBinaryFile | the same four (judge_file) |
| hasSymlinkAncestor | lstat per segment | the same |
| isLikelyBinaryFile | import, open, read, close | the same four |
| resolveSafeVaultReadPath | hasSymlinkAncestor, lstat, assertRealpathInside | the same |
| prepareSafeVaultWritePath | hasSymlinkAncestor, mkdir, assertRealpathInside, lstat, assertRealpathInside | the same |
| resolveExistingVaultRoot | lstat, realpath, stat | the same |
| isVaultRootAllowed | resolve root, resolve each allowed | the same |
| realRelPathInside / assertRealpathInside | Promise.all of two realpaths / one | one ready of both / one |
| discoverUnityRoots | access per required path | the same |
| scanIndexableFiles (walk) | readdir per directory, stat per file | the same, as one iterative walk |
| afterWrite | race; void catch | race; started catch |
| upsertBatch | embed per sub-batch | the same |
| search (adapter) | embed | the same |
| summarizeSymbol | readFile, billedChat | the same |
| trackInit | then | a started task awaiting the init task |
| register / unregister | void dispose | started dispose |
| createAndRegister | resolveExistingVaultRoot, isVaultRootAllowed, createVault | the same |
| disposeAll | allSettled | all of started disposes |
| VaultWatcher.start | lstat, waitForReady | the same |
| shouldIngest / enqueue | hasSymlinkAncestor / shouldIngest | the same |
| drain | onBatch | the same |
| stop | watcher.close, drain | the same |

The store's methods are synchronous in the original; here each runs as one job of the database
thread, which the caller blocks on.

## Changes below this crate

sb-sqlite: added `run_named` (`@name` parameters, as better-sqlite3 binds an object). Nothing else
of a lower crate changed. New dependency of this crate: `notify`.

## Differences from the original

- The file watcher: `chokidar` is replaced by `watcher/native.rs`, which takes the system's
  notices and reads what happened off a tracked tree. It keeps what the watcher can see of
  `chokidar`: the `ignored` rule, unfollowed links, unreadable files left out, editors' scratch
  files and the delayed `unlink` with native events, polling, `CHOKIDAR_USEPOLLING` and
  `CHOKIDAR_INTERVAL`, errors of a refused watch. The 50 ms throttle of repeated `change` events is
  not reproduced (the watcher collects paths in a set).
- `VaultInitState.error` is a `String` in sb-contracts: where the 200-unit cut splits a surrogate
  pair, the original keeps the half and here it becomes U+FFFD.
- `Math.max(1, ...counts)` in the canvas throws a `RangeError` past about 120 thousand arguments;
  here it does not.

## Proof

Fixtures, `rust/fixtures/sb-retrieval/W4-RET3/`, recorded from the original with Node 26.15.0:

- `record-pure.ts` / `pure.json` (2155 cases): `tests/vault_replay_pure.rs`.
- `record-store.ts`, `store-driver.ts` / `store.json` (45 scenarios, each with the final rows):
  `tests/vault_replay_store.rs`, which also passes one database file back and forth between the
  original in Node and the port, both orders.
- `record-world.ts` / `world.json` (389 cases: file checks, discovery, write hook, adapter,
  summarizer, registry, watcher with a scripted event source): `tests/vault_replay_world.rs`.

Held-out inputs, generated after the port with other seeds (`SB_SEED`), all equal: pure 7, 99;
store 5, 41, 1234; world 3, 77, 500. The test reads another fixture through `SB_W4_RET3_PURE`,
`_STORE`, `_WORLD`.

## To run again on macOS

The fixtures were recorded on Linux. `tests/vault_watcher_test.rs` (real file system events),
`tests/vault_replay_world.rs` (file and folder cases) and `tests/vault_path_policy_test.rs` are the
ones whose behaviour can differ there (FSEvents, letter case, links in temporary paths).

## Test counterparts

`rust/fixtures/sb-retrieval/W4-RET3/ported-tests.txt` names one Rust test for each of the 203 cases
of the listed files. Left: the two cases of `vault-registry.test.ts` that only exercise `query()`
(another unit). The `vault-registry` case that also calls `hasFactory` keeps its rejection
assertion, and `discovery.test.ts` calls `scan_indexable_files(..).files`.

Test-only hooks (feature `test-hooks`): a fixed home folder for redaction, a fixed `realpath`
answer, the watcher's poll variable, a refused watch, and the watcher's private dirty set, drain
schedule and watched tree.
