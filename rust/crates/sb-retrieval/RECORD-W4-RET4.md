- Start: Fri Dec 25 15:45:44 UTC 2026

# W4-RET4: the vaults

## Left out or folded, with proof
- W4-03: query, stats, listBacklinks, the edge cache, readCanvas, delete, readFile, canvas
  serialization and the embed helper exist once (`vault_core`, `unity_project_vault`), used by
  both vaults. Kept per vault: findCallers id matching, what an embedding failure leaves, when the
  hash is committed, whether extractor errors are rethrown, path canonicalisation, wikilinks,
  canvas error validation and redaction.
- W4-10: ObsidianVault rebuild/writeNote/deleteNote, ObsidianClient ObsidianNote/getNote/deleteNote/
  listFiles/getActiveNote, UnityProjectVault rebuild/listSymbolsForTest.
  `grep -rnE "\.(rebuild|writeNote|deleteNote|getNote|getActiveNote|hasFactory)\(" src scripts`
  (tests excluded) finds only `obsidian-vault.ts:443` (inside the left-out deleteNote) and
  DevKnowledgeWriter's own writeNote interface (`dev-knowledge-writer.ts:240`,
  `learning-pipeline.ts:2732`). `IVault` declares no rebuild, so nothing is stubbed.
- W4-33: UnityProjectVault imports the watcher directly; the import await, the second guard and the
  "not available" error are gone. SelfVault keeps its own awaits and double check.
- Obsidian client: the non-string body branch (JSON.stringify) is unreachable, every body is text.

## Changes to lower crates
- sb-contracts `vault_interface.rs`: `VaultSyncResult.canvas` (new field: a struct literal of
  another unit would need it at merge), `VaultCanvasStatus`, `VaultNoteWriteResult`,
  trait `DevKnowledgeNoteWriter`, optional `IVault` methods `start_watch`,
  `append_note`, `append_to_heading`, `search_obsidian` (default `None`; the tools duck-type them).
  `reindex_file` is the one W6-TOOL1 declared on the base; this unit implements it.
- sb-net: `Client::agent_with_ca`, `Client::close_agent` (test `tests/w4_agent_ca.rs`).

## Differences
- A vector hit's `chunkId` is taken only when it is a string. Unreachable otherwise: the one writer
  of the store is the embedding adapter, with `{ chunkId: string }` (`embedding-adapter.ts:147`).
- `IVault` takes `String`, so a lone surrogate cannot arrive through query text or paths.
- The file calls of a canvas write and of a note read are synchronous here. When two `sync` calls
  overlap, the original's order of events (which call reports the change, whether an `embed` or the
  first call's update comes first) depends on the disk's speed; the port gives one of those orders
  every time.
- The Obsidian client's TLS is rustls: the plugin's self-signed certificate is accepted when it is
  the configured one and names the host. The text and code of a refused certificate in the `cause`
  of a logged request are `sb-net`'s, which approximates them.
- A request that times out fails with an `AppError` without a `code`, which holds text only: the
  original's is the number 23. The log has the number.

## Files and lines
| original | lines | Rust (under `src/vault/`) | lines |
| --- | --- | --- | --- |
| `unity-project-vault.ts` | 713 | `unity_project_vault/` (8 modules and `mod.rs`) | 1312 |
| `obsidian-vault.ts` | 898 | `obsidian_vault/` (6 modules) | 901 |
| (shared by the two, W4-03) | | `vault_core.rs` | 183 |
| `obsidian-client.ts` | 244 | `obsidian_client.rs` | 367 |
| `self-vault.ts` | 295 | `self_vault.rs` | 342 |
| `dev-knowledge-vault.ts` | 22 | `dev_knowledge_vault.rs` | 16 |
| `dev-knowledge-writer.ts` | 294 | `dev_knowledge_writer.rs` | 446 |
| `framework-vault-targets.ts` | 103 | `framework_vault_targets.rs` | 161 |

## Awaits, original beside the port
`await f()` of an async function is `start(f()).await`; a plain `.await` of a Rust helper that is
not a function of the original adds nothing. A `?` marks a conditional await.

| function | original | port |
| --- | --- | --- |
| Unity `init` | joined run, or `initOnce` | the same |
| Unity `initOnce` | mkdir, fullIndex | make_dirs (in `prepare`), full_index |
| Unity `waitForInit` | initInFlight (also when null) | running, or `ready` |
| Unity `sync` | waitForInit, reindexChanged | wait_for_init, reindex_changed |
| Unity `query` | adapter.search? | the same |
| Unity `stats` | stat | stat |
| `readFile` | resolve, readFile | the same |
| `writeFile` (Unity) | prepare, writeFile | the same |
| Unity `startWatch` | import (folded, W4-33), watcher.start | watcher start |
| `stopWatch` | watcher.stop? | the same |
| `stop` | dispose | dispose |
| Unity `dispose` | waitForInit, stopWatch | the same |
| `reindexFile` | writeLock.run | the same |
| Unity `reindexFileInternal` | fileInfo, readFile, extract?, upsertBatch? | the same |
| `listBacklinks` | findCallers per symbol | the same |
| `regenerateCanvas` (Unity) | canvasLock.run, writeFileAtomic? | the same |
| `readCanvas` | readFile | readFile |
| Unity `fullIndex`, `reindexChanged` | scanFiles, reindexFile per file, writeLock.run per deletion, regenerateCanvas | the same |
| Unity `scanFiles` | scanIndexableFiles | the same |
| watcher batch | reindexFile per path, regenerateCanvas? | the same |
| Obsidian `init` | joined run, or `initOnce` | the same |
| Obsidian `initOnce` | mkdir, healthCheck?, fullIndex? | the same |
| Obsidian `sync` | writeLock.run { reindexChangedInternal, resolveWikilinks?, regenerate? } | the same |
| Obsidian `fullIndex` | writeLock.run { runIndexPass, resolveWikilinks, regenerate } | the same |
| Obsidian `reindexChangedInternal` | returns runIndexPass's promise | index_pass |
| Obsidian `runIndexPass` | scan, reindexFileInternal per file | the same |
| Obsidian `reindexFileInternal` | fileInfo, readFile, extract?, upsertBatch? | the same |
| Obsidian `writeFile` | putNote, prepare?, writeFile? | the same |
| Obsidian `appendNote`, `appendToHeading` | client call, returns reindexAfterWrite | the same |
| `reindexAfterWrite` | reindexFile | the same |
| Obsidian `dispose` | initInFlight, client.close | wait_for_init, close |
| Obsidian `regenerateCanvas` | regenerateCanvasWithStatus (canvasLock.run) | the same |
| client `close` | dispatcher.close, or `await undefined` | close, or `ready` |
| client `request` | send, text? / text? / json? | the same |
| client `putNote`, `appendNote`, `appendToHeading`, `search`, `healthCheck` | request | the same |
| SelfVault `startWatch` | import, lstat per root, watcher.start | yield, lstat per root, watcher start |
| SelfVault `sync` | waitForInit, discoverFiles, processFiles | the same |
| SelfVault `initOnce` | import, mkdir, discoverFiles, processFiles? | yield, make_dirs, discover, process |
| SelfVault `walk` | readdir, walk per folder, lstat per file | the same |
| SelfVault `discoverFiles` | lstat per root, walk per folder | the same |
| SelfVault `processFiles` | reindexFile per file, writeLock.run per deletion, regenerateCanvas | the same |
| SelfVault `reindexFileInternal` | returns the base's promise? | reindex_as_unity? |
| `fireDevKnowledgeCompletionNote` | not awaited; writeNote? | detached; the same |
| `writeNote` (knowledge writer) | writeFile, reindexFile? | the same |

`findCallers`, `findSymbolsByName` and `resolveWikilinks` are async and await nothing.

## Tests
`rust/fixtures/sb-retrieval/W4-RET4/ported-tests.txt` lists every case by name. Left: the six
`dev-knowledge-bridge` cases (the learning pipeline is not on this base), the two
`framework-vault-targets` cases that read `bootstrap.ts` as text, and the rows that call only
left-out methods. The `listFiles` candidates are kept: `listFiles` of a vault is live.

- A SQL write that fails is made by a trigger on the index, where the original spies on the store.
- Extractor errors: the extractors cannot be replaced, so neither the rethrow of the Obsidian vault
  nor the warning of the Unity vault is exercised by a case or a recording.
- `w4::vaults::keep_warnings` starts the log: without a logger the ring buffer is empty, and a check
  that nothing was warned of proves nothing.
- The `test-hooks` feature gives the tests the spy on `reindexFile` and the `searchFts` limits.

## For the macOS run
- SelfVault starts and stops one watcher per root in the order the system gives their events; the
  world replay sorts consecutive watch and close events by path.
- Cases that lock a file with `chmod` return early where permissions do not bind (root).
  The cloud session is root, so its unity, obsidian and self test binaries were also run once as
  an unprivileged user, where permissions bind: all passed.
- No Obsidian application was used; the API is scripted.

- End: Fri Dec 25 18:03:03 UTC 2026
