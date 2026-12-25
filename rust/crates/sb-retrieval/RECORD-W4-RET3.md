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
| watcher.ts | 261 | watcher/{mod, native, gate}.rs |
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
| scanIndexableFiles (walk) | walk and readdir per directory, stat per file | the same, as one iterative walk with a tick where each walk ends |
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
  `chokidar`: the `ignored` rule, unfollowed links (reported during the initial scan too),
  unreadable files left out, editors' scratch files, polling and what a poll reports,
  `CHOKIDAR_USEPOLLING` and `CHOKIDAR_INTERVAL`, errors of a refused watch. `watcher/gate.rs` keeps
  the delayed `unlink`, the `add` that turns into a `change`, and the limits on repeated `change`
  events and removals, all with native events and with polling.
- With native events `chokidar` also has a watch on each file, which follows the inode; here only
  directories are watched. So these give no event under the watched name: a new hard link to a
  file, a write through a hard link outside the tree, a write to the target of a link that took a
  file's place. The original's reading of a directory also takes longer, so names that exist for a
  few milliseconds only can be reported by one and not by the other.
- A store row whose number column holds text (written by another program) reads as `NaN`; the
  original hands the text on.
- `VaultInitState.error` is a `String` in sb-contracts: where the 200-unit cut splits a surrogate
  pair, the original keeps the half and here it becomes U+FFFD.
- At very large inputs (about 120 thousand groups) the canvas has no argument-count limit; the
  original's limit comes from the JavaScript engine.
- With native events, for a directory replaced by a link the original can also report files under
  the link's path; the port does not.
- A root deleted while another process still has it open can be reported again by the port.
- A lone surrogate cannot be held in a `String` field: it becomes U+FFFD.

## Not covered

- macOS with FSEvents delivering normally: the original's native events were not measured in
  that state.
- The repair for a directory whose watch is refused (`EACCES`) has no permanent test: it needs a
  process without root's file rights. It was checked once by hand.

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

An independent check afterwards ran the original `VaultWatcher` with the real `chokidar` and the
port on the same file operations (116 scenarios; native and polling 100 ms; debounce 20 and
210 ms) and compared the batches. What it changed has tests in `vault_watcher_test.rs` (last
section), `watcher/gate.rs`, and the last test of `vault_canvas_test.rs`, `vault_store_test.rs` and
`vault_discovery_test.rs`.

## To run again on macOS

The fixtures were recorded on Linux. `tests/vault_watcher_test.rs` (real file system events),
`tests/vault_replay_world.rs` (file and folder cases) and `tests/vault_path_policy_test.rs` are the
ones whose behaviour can differ there (FSEvents, letter case, links in temporary paths).

## Test counterparts

`rust/fixtures/sb-retrieval/W4-RET3/ported-tests.txt` names one Rust test for each of the 203 cases
of the listed files. Left: the two cases of `vault-registry.test.ts` that only exercise `query()`
(another unit). Not in the list: `vault-id-resolution.test.ts` (its first seven cases call
`VaultRegistry.resolve`) and `watch-inside-dot-dir.test.ts` (reads the text of `watcher.ts`). The `vault-registry` case that also calls `hasFactory` keeps its rejection
assertion, and `discovery.test.ts` calls `scan_indexable_files(..).files`.

Test-only hooks (feature `test-hooks`): a fixed home folder for redaction, a fixed `realpath`
answer, the watcher's poll variable, a refused watch, and the watcher's private dirty set, drain
schedule and watched tree. One short-name case is adapted: it writes the file before the lookup,
because it uses the real file system where the original mocks it.

## Gates, on the tree merged with origin/feat/rust-port

- `cargo fmt --all --check`: clean.
- `cargo clippy --workspace --all-targets -- -D warnings`: clean.
- `cargo test --workspace` (Node 26.15.0 on PATH; fake `claude`, `codex`, `gh`, `npm` first, the
  `npm` one answering only `--version`): 3771 passed, 0 failed, 4 ignored.
- `npx vitest run src/tests/provider-key-literals.test.ts`: 3 passed.

## macOS

- Events: `watcher/kqueue.rs` holds one `kqueue` watch per tracked directory and file, as
  `fs.watch` does, and replaces `notify`'s FSEvents watcher there. It raises the process's
  descriptor limit, as Node does (checked by hand: 5000 files from a soft limit of 256). Files
  are watched themselves there; the three cases of the first difference in the list above were
  not run there.
- A file written right after `ready` is reported; the original's native events often gave no
  `add` for it on the machine named below.
- A notice of a watched file looks at that file alone. A name whose letter case changed reports
  `change` under the old name too.
- `a_touched_file_that_became_unreadable_changes_and_goes` has its own macOS expectation: the
  file stays tracked. The last four cases of `vault_watcher_test.rs` run on macOS only.
- Measured with Node 26.15.0 and `chokidar` 5.0.0 on a loaded machine whose FSEvents delivered
  notices of a folder seconds late or not at all. What the original does on a file's own events
  was measured there; what depends on a folder's notice is expected from the tests and from the
  original's polling.
- Gates on macOS: `cargo fmt --all --check`, `cargo clippy -p sb-retrieval --all-targets
  -- -D warnings` and `cargo test -p sb-retrieval` are clean.

- Linux check of the macOS watcher changes (2026-12-25): one repair, a root that is a link is not read as a folder once a folder takes its place (test `what_takes_the_place_of_a_linked_root_is_not_read`; on macOS too, where the original with native events gave nothing in two runs); then fmt and clippy clean, sb-retrieval 390 passed, 0 failed, 4 ignored, `vault_watcher_test` 15 of 15.

- End: Fri Dec 25 12:18:40 UTC 2026
