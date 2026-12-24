- Start: Thu Dec 24 22:31:11 UTC 2026

# W1-RT port record: run-time helpers in `sb-rt`

Base: `origin/feat/rust-port` at 2c8447e. Rust paths are under `rust/crates/sb-rt/src/`.

## Files

| Original (lines) | Rust (lines) |
| --- | --- |
| `agent-core/control/clock.ts` (106) | `agent_core/control/clock.rs` (138) |
| `agents/multi/project-mutation-queue.ts` (45) | `agents/multi/project_mutation_queue.rs` (62) |
| `channels/single-flight-cache.ts` (39) | `channels/single_flight_cache.rs` (92) |
| `common/asking-a-person.ts` (63) | `common/asking_a_person.rs` (134) |
| `common/atomic-file.ts` (152) | `common/atomic_file.rs` (194), `common/rename.rs` (86, the rename the tests stand in) |
| `common/lru-cache.ts` (66) | `common/lru_cache.rs` (52) |
| `common/path-containment.ts` (46) | `common/path_containment.rs` (68) |
| `common/project-write-lock.ts` (396) | `common/project_write_lock.rs` (444) |
| `common/strada-home-entry.ts` (63) | `common/strada_home_entry.rs` (71) |
| `common/stream-reader.ts` (17) | none, see below |
| `core/process-start-time.ts` (92) | `core/process_start_time.rs` (159) |
| `learning/run-provenance.ts` (77) | `learning/run_provenance.rs` (90) |
| `memory/unified/hnsw-write-mutex.ts` (40) | `memory/unified/hnsw_write_mutex.rs` (50) |
| `vault/async-lock.ts` (51) | `vault/async_lock.rs` (74) |

## Left out

- `LRUCache.has` (lru-cache.ts 43-45) and `LRUCache.keys` (51-53), [A22]. Checked by search: the seven
  `LRUCache` instances (`providerCache` and `primaryProviderCache` in the provider manager, the
  embedding cache, `lastMonitorSnapshotByRoot` and `profileByChat` in the web channel, `tfCache` and
  `entryAccessCache` in the file memory manager) never call either.
- `common/stream-reader.ts`: falls away by language. Dropping the response body cancels it.

## Changes to lower crates (additive)

- `sb-js`: `path::relative`, and a new `path::win32` module (`is_absolute`, `resolve`, `relative`),
  following Node 26.
- `sb-log`: `node_fs` names `ENOTEMPTY` and `EXDEV`.
- Workspace dependency `thiserror`. `sb-rt` now depends on `getrandom`, `hashlink`, `sb-log`,
  `thiserror`.

## Changes to the kernel (additive)

- `all`, `try_all`: `Promise.all` over `Task`; the other tasks keep running after a failure.
- `ambient_scope`: the synchronous form of `AsyncLocalStorage.run`.
- `set_interval` and `TimerHandle` (`clear`, `unref`): a self-re-arming timer in the kernel's timer
  list. An unref'd timer does not keep a run alive.
- `use_virtual_time`, `date_now`, `process_uptime`.

## Await points

Every async function, with the original's awaits and the port's in the same order.

| Function | Original | Port |
| --- | --- | --- |
| `withProjectMutation` | `previous` (only if present), `run()` | the same |
| `whileAskingAPerson` | `ask()` | the same |
| `renameWithRetry` | `rename`, then the retry `setTimeout` | the same |
| `writeFileAtomic` | `open`, `writeFile`, `sync`, `close`, `renameWithRetry`; on failure `rm` | the same |
| `moveAsideCorruptFile` | `renameWithRetry` | the same |
| `acquireProjectWriteLock` | the poll `setTimeout` | the same |
| `HnswWriteMutex.withLock` | `previous`, `fn()` | the same |
| `AsyncLock.run` | `prev`, `holding.run(true, fn)` | the same |

`SingleFlightCache.run`, the clocks and `LRUCache` await nothing.

## Differences and limits

- The `fs/promises` calls in `atomic_file` are ready futures, as in `sb-config`: they keep their
  place among the awaits but do not yield to other work, so writers do not interleave there as they
  can in Node. `writeFileAtomic` and `moveAsideCorruptFile` await `renameWithRetry` directly, not
  through `start`.
- A failing `close` is not reported.
- `SingleFlightCache::run` takes a `produce` that returns a `Result`, which stands for a synchronous
  throw.

## Proof

- Recorder `rust/fixtures/sb-rt/record-w1.ts`, run with Node 26.15.0. `w1.json` (1472 cases) and
  `w1.linux.json` (232) were recorded before and while porting; `w1-heldout.json` (1472) and
  `w1-heldout.linux.json` (232) with `SB_SEED=5150` after the port. Replayed by
  `tests/w1_replay.rs`.
- The tests of the unit's test files are listed by name in `rust/fixtures/sb-rt/ported-tests.txt`.
  Left there with reasons: `stream-reader.test.ts` and `dist-readers.test.ts`.

## To re-run on a Mac later

- The `*.linux.json` fixtures were recorded and replayed on Linux only; record them again on macOS.
- `process-start-time` (the `ps` branch), `project-write-lock` and `path-containment` have platform
  branches that only their Linux side has run. The Windows branches have not run at all.
- `strada_home_entry_test` returns early in one case when run as root, as this session did.
- The tests use `std::os::unix` and will not build on Windows.

## Checks that fail on the base branch too

Run on an untouched checkout of the base with the same results: `sb-app` `preset_replay` (259/276),
`sb-config` replay of `env.json` (4605/4607, the session is root), `sb-grammars` `trees_replay`
(4756/4758), `sb-js` `walk.json` (2192/2291, cases recorded for macOS); clippy in
`sb-app/tests/front_door.rs`.
