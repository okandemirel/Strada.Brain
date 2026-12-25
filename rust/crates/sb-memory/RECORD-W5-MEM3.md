# W5-MEM3 port record: memory adapter, migration and the file backend

- Start: Fri Dec 25 18:29:06 UTC 2026

Crate `sb-memory`. Node 26.15.0 for every recording.

## Files

| TypeScript (lines) | Rust, under `src/memory/` (lines) |
|---|---|
| `unified/agentdb-adapter.ts` (1240) | `unified/agentdb_adapter/` (mod 280, query 369, entry_codec 344, seam 111, health 37) |
| `unified/migration.ts` (680) | `unified/migration/` (runner 477, entry_mapper 286, migration_ledger 208, mod 72, backup 52, legacy_format 19) |
| `file-memory-manager.ts` (1286) | `file_memory_manager/` (entry 288, mod 250, store 196, flush 181, retrieval 140, analysis_cache 115, stats 99, eviction 83) |

Also `js_math.rs` (`Math.log` as the engine computes it), `js_values.rs` (the JavaScript reads and `TypeError`s the files share) and `node_files.rs` (`fs` calls with Node's error texts). `README.md`: what still holds is in the module docs
(AgentDB is the backend, the file store its fallback, the two JSON files).

Proposed modules that differ: the adapter has no `mutate` or `transfer` module (all of it is left
out) and has `seam.rs`, the trait `AdaptedMemory` through which the tests put a mock behind the
adapter. The file manager has no `format` or `transfer` module.

## Changes in earlier units' files of this crate (no lower crate is changed)

| File | Change |
|---|---|
| `text_index.rs` | `idf_version`, an IDF cache and `compute_tfidf_by_length` added (the file backend's `OptimizedTextIndex` vectors); the IDF's logarithm is `js_math`'s |
| `retrieval_filters.rs` | `has_tag` is `pub(crate)`; a kept `null` or absent `tags` throws as JavaScript does |
| `unified/agentdb_memory/analysis_json.rs` | visible to the crate; `analysis_from_value` added |
| `unified/agentdb_retrieval.rs` | `slice_to` is `pub(crate)` |
| `unified/mod.rs`, `mod.rs` | module lines; `ids` is `pub(crate)` |
| `Cargo.toml` | `async-trait` moves from dev-dependencies to dependencies |

## Left out

Searched in `src` and `scripts`, tests aside. No `?.(` call of any of these names exists.

| Entry | What | Proof |
|---|---|---|
| W5-03 | the adapter's `invalidateAnalysis`, `getChatHistory`, `storeNote`, `storeError`, `resolveError`, `storeEntry`, `getEntry`, `updateEntry`, `deleteEntry`, `retrievePaginated`, `retrieveSemantic`, `archiveOldEntries`, `compact`, `export`, `import` and their helpers | the entry's grep finds only calls on other classes: `getEntry` of other stores, `storeEntry` and `retrieveSemantic` of `AgentDBMemory`, calls inside the adapter and the memory |
| W5-04 | the same of `FileMemoryManager`, and its `retrieveFromChat`, which no live method calls | same grep |
| W5-09 | `OptimizedTextIndex` is `TextIndex` | one IDF formula; the TF scaling differs and `compute_tfidf_by_length` keeps the file backend's scores bit for bit |
| W5-17 | `MemoryMigrator.rollback`, `BackwardCompatibleMemory` | only their definitions and the README name them |
| W5-17b | `generateEmbeddings`, `persistentCutoffDays`, `dryRun`, `skipExisting` | the one caller, `bootstrap-memory.ts`, passes no options |

Members of `IMemoryManager` that now panic with `unreachable!`, on both managers:
`invalidate_analysis`, `get_chat_history`, `store_note`, `store_error`, `resolve_error`,
`store_entry`, `get_entry`, `update_entry`, `delete_entry`, `retrieve_paginated`,
`retrieve_semantic`, `archive_old_entries`, `compact`, `export`, `import`; on the file manager
also `retrieve_from_chat`.

`getDecayStats` is listed as live on the adapter, but the original adapter has none: the daemon
and the dashboard call it only if it is there. The port does not override the trait's `None`.

## Await points

`ret` is an `async` function returning another's promise: the port starts it, yields once for the
adoption and awaits.

| Function | Original | Port |
|---|---|---|
| adapter `initialize`, `shutdown`, `cacheAnalysis` | ret | ret |
| adapter `retrieve` | one of `retrieveFromChat`, `retrieveHybrid`, `retrieve`, `retrieveSemantic` | the same one |
| adapter `getCachedAnalysis`, `storeConversation` | 1 | 1 |
| adapter `retrieveFromChat` | `listAllEntries`, or `agentdb.retrieve` | the same |
| adapter `listAllEntries` | `listRawEntries` | the same |
| adapter `listRawEntries` | `Promise.all` of three `getByTier` | `try_all` |
| `migrate` | `migrateMemoryEntries`, `migrateAnalysisCache` | the same two (`run` between them is inline, not a tick) |
| `migrateMemoryEntries` | `migrateSingleEntry` per entry | the same |
| `migrateSingleEntry`, `migrateAnalysisCache` | `storeEntry` | the same |
| `runAutomaticMigration` | ret `migrate` | ret |
| file `initialize` | `mkdir`, `loadPersistedMemory`, `readFile` | the same three (`load_analysis` is inline, not a tick) |
| `loadPersistedMemory` | `readFile`, ret `quarantineMemoryFile` | the same |
| `quarantineMemoryFile` | `moveAsideCorruptFile` | the same |
| file `shutdown` | `flush` if dirty | the same |
| file `cacheAnalysis` | `writeFileAtomic` | the same |
| `flush` | `chain.then(flushNow)` | awaits the chain, starts `flushNow`, one adoption tick |
| `flushNow` | `writeFileAtomic` | the same |
| `getCachedAnalysis`, `storeConversation`, `retrieve` (file) | none | run at the call, inside a ready `async` method of the trait |

## Differences

Each needs a file or a caller the program does not make.

- An entry whose `type` is none of the eight: the original's adapter turns it into `undefined`
  and can hand that on from `retrieve`; the port hands on the entry as stored. Where the original
  reads a member of it, the port fails with the same `TypeError`.
- `analysis.json` with members of `analysis` missing: the original hands out the object as read,
  the port's typed analysis has them empty.
- A `chatId` that is no text does not reach a vector chunk's metadata as it was.
- `getStatus()` of a migration under way: the original's copy shares its list of errors with the
  migrator and grows with it, the port's is as it was at the call. Nothing calls it.
- File calls are ready at once: a step that starts while the original waits for the disk finds the
  port's save done. The log line of that save then counts the entries of an earlier moment.

## On the owner list

`file-memory-manager.ts`, the file backend, is ported as it is.

## Recording

`rust/fixtures/sb-memory/W5-MEM3/record.ts`: 247 scripted worlds (file backend, adapter over the
real memory, migration), in `cases.json`; the same count from `SB_SEED=7321` in `heldout.json`,
recorded after the port. Each trace holds results, error texts, the unit's log lines, the
migration's `storeEntry` calls, stored rows and file contents.

Both directions of the file formats: `dirs/node` is a directory the original wrote (`dirs.ts`),
`dirs/port` the same written by the port (`SB_WRITE_DIRS=1 cargo test -p sb-memory --test
w5_mem3_replay writes_the_port_directory`): `memory.json`, `analysis.json` and both migration
markers. Worlds in both case files start from each, so each side reads the other's files. Every
world also compares the files it lists byte for byte with the original's.

Fixed so that the two clocks cannot differ in text that is ranked or embedded: the fake embedder
and the migrated analysis leave digits and times out of account (`record.ts` says where).

`ported-tests.txt` lists every case of the four test files. One drop goes beyond the brief's
candidates: `migration.test.ts` "should respect dry run mode", whose option nothing sets (W5-17b).

## Found while replaying

- The preview of a `memory.json` that is an array said `canMigrate: false`; the original reads
  the array's own `entries` method, of length 0.
- An `analysis.json` without `analysis` stored an empty entry; the original's store fails on it,
  with or without an embedding provider.
- Chat retrieval over a stored entry of no known type succeeded where the original fails.

## Repaired after the check

- `Math.log` in the IDF of `text_index.rs`: the library's logarithm rounds otherwise for 1098 of
  45150 quotients up to 300, so a score could differ in its last digit. `js_math.rs` computes it
  as the engine does; none of 482213 inputs differ from Node's.
- The log "Starting migration" has its `dryRun: false`.
- `entries` of `memory.json` that is no array but has a large `length`, a number or a text: the
  warning and the error are the original's ("entriesToMigrate is not iterable").
- Four ported tests asserted less than the original's: the entries saved after a quarantine, the
  second entry's `userMessage` in a chat's history, the query of a chat search, and which entries
  a limit keeps.

The recorded worlds are more, and compare more:

- Steps in flight at once (stores, retrievals, saves, shutdowns, migrations of one directory),
  each started after a number of ticks; for the adapter and the migration the order they come
  back in is compared, and for the adapter the number of ticks of each call.
- Steps started by a timer, among the two timers of the file store.
- Every member of a retrieved entry, also of entries read back from a database whose rows were
  edited, and all four sort orders.
- Files with odd times, ids and indexes, and directories where a file is expected.

Two inputs of the recorder were not what callers give: `importance` is now a list, and
`cases.json` is the recording of the default seed. Left out of the comparison, because the port's
file calls are ready at once: the order in which steps of the file store come back, and the count
in the log line of a save while a step is in flight. The recorder runs timers due in the same
millisecond in the order they were armed, the runtime by lists of one delay as the engine does; the
steps of "at" are set so that they do not fall together with a timer of another delay.

## Kept though only tests set it

`MigrationConfig`'s `tier_assignment` and `max_entries`: the program runs the defaults, and
W5-17b does not list them.

The adapter's `get_unified_stats` is what the original's `getStats()` returns beyond the trait's
`MemoryStats`.

## Checks

Linux, Node 26.15.0, after `npm ci`; run on the tree with `origin/feat/rust-port` merged. The disk allowance did not
hold a full debug build, so the gates ran with `CARGO_INCREMENTAL=0` and debug info off.

| Command | Result |
|---|---|
| `cargo fmt --all --check` | clean |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `cargo test --workspace` | 7262 passed, 0 failed, 11 ignored |
| `npx vitest run src/tests/provider-key-literals.test.ts` | 3 passed |

- End: Fri Dec 25 20:51:36 UTC 2026
