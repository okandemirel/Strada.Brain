- Start: Fri Dec 25 18:56:21 UTC 2026

# sb-instance port record

## Files and lines

| Original, `src/core` | lines | Port, `rust/crates/sb-instance/src/core` | lines |
| --- | ---: | --- | ---: |
| daemon-dashboard-client.ts | 339 | daemon_dashboard_client.rs | 489 |
| daemon-mode.ts | 23 | daemon_mode.rs | 17 |
| operator-credential.ts | 106 | operator_credential.rs | 175 |
| runtime-lifecycle.ts | 249 | runtime_lifecycle.rs | 450 |
| runtime-lock.ts | 564 | runtime_lock.rs, runtime_lock/disk.rs, runtime_lock/hooks.rs | 959 |
| shutdown-exit-code.ts | 22 | shutdown_exit_code.rs | 13 |

`src/` and `scripts/` are unchanged. The crate is not wired into the binary.

## Left out or folded

- [B1] `isPidAlive` of runtime-lock.ts is `sb_log::node_process::process_is_alive`. Proof: its
  body is that of `isProcessAlive` in common/setup-env-persistence.ts, which sb-log ports.
  `isProcessAlive` of runtime-lifecycle.ts answers true for every error but ESRCH and is ported
  as it is.
- `core/setup-env-persistence.ts` is a re-export: `sb_config::env_file::remove_lock_if_unchanged`.
- Start times, the atomic write and channel specs are the ports sb-rt and sb-values already have.

Nothing else is left out.

## Shapes that differ

- **The transport is an argument.** `fetchImpl` is optional in the original; its default is
  undici's `fetch` with a direct agent, which ignores the environment's proxy. No allowed crate
  offers a direct client (sb-net has no public one and is not an allowed dependency), so
  `FetchLike` is required. The unit that wires the client must pass a direct one; the test of
  the proxy is left to it.
- The logger of the lock is `Option<&'static sb_log::logger::Logger>`.
- `publishOperatorCredential` writes `baseUrl`, `pid`, `token`, the order of its one caller
  (dashboard/server.ts).
- `post_json` returns `Err` where `JSON.stringify` of the body would throw.
- `Pick<Config, …>` is `DashboardConfig`.
- Text that is only printed (a credential's `baseUrl`, the command and host lines of the
  lifecycle) is a `String`; the original would print a lone surrogate as U+FFFD too.
- `isTcpPortBusy` takes two `next_tick`s for the turns Node's lookup and events take; the
  original has no `await` and settles from those events. It does no IDNA of a host name, and
  every failed lookup but an over-long name is `ENOTFOUND`.
- The `fs/promises` calls are ready futures, awaited where the original awaits, as in sb-rt and
  sb-config: `sb_rt` cannot run them off the spine yet.
- Windows: paths are joined and resolved as POSIX, as `sb_js::path` is, and `process.kill` has
  no stand-in (`system_signal`, `sb_log::node_process`). The tests are Unix only.
- `AbortSignal::timeout` of sb-rt does not `unref` its timer as Node's does.

## Await points

`await f()` of an async function is `start(f()).await` on both sides of every row.

| Function | original | port |
| --- | --- | --- |
| readLockRaw | readFile | same |
| readLockState | readLockRaw, stat | same |
| claimExclusive | open, writeFile, close | same |
| claim | writeFile, beforePublish, link, claimExclusive, unlink | same |
| tryClaim | claim | same |
| refreshIfOurs | readFile, utimes | same |
| readRuntimeLockHolder | readLockState (per path) | same |
| acquireRuntimeLock | readLockState, claimLock, claimLock, release (mirror threw), release (mirror refused) | same (`acquire_with` is its `try` block, awaited without a tick) |
| release of acquireRuntimeLock | primary.release, mirror.release | same |
| claimLock | readLockState, afterJudging, mkdirSafe, tryClaim, takeOverStale, waitForRecovery, readLockState (recovery), readLockState (end) | same; an absent pause still takes its tick |
| takeOverStale | tryClaim, readLockState, removeLockIfUnchanged, tryClaim, unlink | same |
| waitForRecovery | sleep, readLockRaw | same |
| release of ownedLock | removeLockIfUnchanged | same |
| mkdirSafe | mkdir | same |
| publishOperatorCredential | mkdir, writeFileAtomic | same |
| withdrawOperatorCredential | none (returns the promise: two ticks) | none of its own (`yield_now`, then the removal: the same two ticks) |
| readOperatorCredential | readFile | same |
| send | fetchImpl, response.text | same |
| resolveDaemonOperatorClient | readOperatorCredential | same |
| isTcpPortBusy | none | two `next_tick`, see above |
| waitForPortFree | isTcpPortBusy, sleep | same |
| waitForProcessExit | delayMs | same |
| stopRuntimeProcesses | waitForProcessExit, waitForProcessExit | same |

## Changes to lower crates (additive)

- sb-config: the feature `test-hooks` and `env_file::hooks` (`after_next_rename`, `clear`), with
  one gated call in `env_file/disk.rs`. It is the seam of the original's test that runs a third
  starter the moment a lock is renamed away. No product build has it.
- sb-log: `node_fs::make_dirs_promised` and the name of `ENOSYS` in `node_fs::reason`.

## Test seams of this crate (`test-hooks` only)

`runtime_lock::hooks`: a directory nobody may write to, and a boot start for a pid. The pauses of
`acquireRuntimeLock` are passed in, as in the original.

## Proof

Recorded with Node 26.15.0, in `rust/fixtures/sb-instance/`:

- cases.json (record.ts): 232 hand-written cases: lock scenarios with their logger calls and the
  files left, credential files, dashboard exchanges with every call of the transport, stops with
  every `kill` and `delay`, and the pure functions. All equal.
- heldout.json (record-heldout.ts): 840 cases drawn at random after the port was written. All
  equal. One further seed was replayed without being committed.
- ports.json (ports.ts, plain Node, loopback only, because the recording sandbox refuses
  `listen`): the port probe, `waitForPortFree` and the real `process.kill`. **The system decides
  these answers.**
- interop.rs with peer.ts: Node holds and Rust is refused and the reverse, at both lock paths,
  each identifying the other's start; takeover of a killed Node's and of a killed Rust's locks;
  the credential published, read and withdrawn across the two. The `.env` save lock between the
  two is sb-config's tests/interop.rs.
- check.json (record-check.ts): the 569 cases of the independent check, below. All equal.
- ported-tests.txt: every case of the six test files. One is left (the proxy, above).
  `runtime-lifecycle.test.ts` needs no mock: of core/auto-updater.ts it takes types only, which
  sb-contracts has.

Found by the writer's held-out inputs and repaired: none in the port; one in the recorder (a JSON
round trip turned Infinity into null). The independent check's repairs are below.

Gates on the finished branch: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets
-- -D warnings` and `cargo test --workspace` pass, as does
`npx vitest run src/tests/provider-key-literals.test.ts`.
Last run after merging `feat/rust-port`: 7245 tests passed, none failed. The merge needed no
repair. The test run was built without debug symbols, to fit the session's disk.

## To run again on macOS and Windows

- cases.json and heldout.json were recorded on Linux. Elsewhere the replay takes the pid
  namespace and the boot start out of the recorded answers (`without_linux_identity`); that path
  has a test of its own but has **not** run on macOS. Re-record there with record.mjs into
  `<name>.macos.json` if a difference is the system's.
- cases whose lock names this host and no pid namespace are left out of the replay off Linux.
- ports.json: the system decides these, the `listen` errors (cases `probe 10` to `probe 12`) and
  possibly the empty host on a busy port.
- Lock and process inspection: interop.rs, runtime_lock_test and runtime_lifecycle_test (start
  times come from `ps` there, not `/proc`).

## Independent check

Compared: the six originals with the port, line by line: every branch, message, await and
persisted field, and what the port takes from lower crates (`removeLockIfUnchanged`, the
recursive `mkdir`, error codes, the pid probe, the atomic write).

Recorded: `record-check.ts` into `check.json`, 569 cases: links to a live lock, a stale one,
nothing, themselves and a folder at each lock path; links and files where state folders belong;
25 spellings of the two roots (relative, `..`, doubled and trailing slashes, linked, too long,
under a file); pids and start times at the edges; bytes that are no UTF-8; 100,000 nested lists;
URLs, links and folders at the credential; 96 dashboard answers; 240 channel texts; and 40
scenarios of starts inside the pauses of starts, up to four deep. A second draw (seed 5150) was
replayed and not committed. All equal after the repairs.

Found and repaired:

- `mkdir` of `fs/promises` is not `mkdirSync`: its error names the directory it stopped at, and a
  parent that links to nothing is `ENOTDIR`, not `ENOENT`. So an install root that links to
  nothing skips the mirror and starts; the port refused the start. `sb_log::node_fs` has
  `make_dirs_promised` for it (additive), used by the lock and the credential.
- `ENOSYS` had no name in `sb_log::node_fs::reason`, so a file system that answers `link` with it
  never reached the `O_EXCL` write.
- `withdrawOperatorCredential` returns the removal's promise, two ticks the port did not have
  (found after the check, on review);
  `a_withdrawal_settles_two_ticks_after_the_removal_it_returns` fails without them.
- Tests: a lock of this host without a pid namespace is another container's on Linux and this
  system's own elsewhere, so those cases are left out of the replay off Linux
  (`names_no_namespace`). A listing orders two claims in the making by what they hold, because
  their names differ by chance.

Left: file permissions, which root ignores (`runtime_lock::hooks` stands in for them); a real
file system without hard links; macOS and Windows, neither of which this check ran on.

- End: Fri Dec 25 21:17:49 UTC 2026
