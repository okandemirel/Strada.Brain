# Port record: W1-PROC (child processes)

- Start: Thu Dec 24 22:31:09 UTC 2026

## Files and line counts

| Original | lines | Port, rust/crates/sb-proc/src | lines |
| --- | ---: | --- | ---: |
| src/agents/tools/shell-env-policy.ts | 187 | agents/tools/shell_env_policy.rs | 145 |
| src/daemon/deployment/bounded-process.ts | 194 | daemon/deployment/bounded_process.rs | 312 |
| src/utils/execFileNoThrow.ts | 54 | utils/execFileNoThrow.rs | 117 |
| src/utils/process-runner.ts | 290 | utils/process_runner.rs | 498 |
| Node's `spawn`, `execFile`, streams and `path.win32`, which they stand on | - | host/mod.rs, host/system.rs | 273, 669 |
| | | host/exec_file.rs, host/decoder.rs, host/win_path.rs | 263, 79, 396 |

With `lib.rs` and the `mod.rs` files (13 lines) the crate's sources are 2765 lines.

Left out: nothing.

Changed outside the unit's own files:

- `rust/Cargo.toml`: `thiserror = "2"` among the workspace dependencies. `Cargo.lock`.
- `sb-proc/Cargo.toml` uses tokio (`net`, `process`, `rt`): the host reads pipes and exits on the
  spine. Nothing is spawned on tokio's scheduler; the tasks are `sb_rt::detach`.
- Lower crate, additive: `sb-rt` makes `next_tick()` and `uncaught()` public. A spawn that fails
  is reported on the next tick, and is an uncaught exception when nothing listens.

## Await points

The four originals hold no `async` function and no `await`. `runProcess`, `execFileNoThrow` and
`runBoundedProcess` return a `new Promise`; their ports return an `sb_rt::Task` and are not
`async`. The only `.await`s of the crate are in `host/system.rs`, in the two tasks that deliver a
child's events (libuv's part, with no counterpart in `src`).

## Proof

Recorded with Node 26.15.0; fixtures in `rust/fixtures/sb-proc/`.

| File | cases | what |
| --- | ---: | --- |
| scenarios.json | 440 | real commands and scripted hosts |
| heldout.json | 600 | scripted, generated after the port (`SB_SEED=90210`) |
| pure.json, heldout-pure.json | 1412 each | pure calls; the second with `SB_SEED=4471` |
| linux.json | 21 | answers that are Linux's own; replayed on Linux only |

`ported-tests.txt` names the counterpart of each test of the five files. One is left: it runs on a
Windows host only.

An independent checker compared the port with the original on inputs of its own and found it
differing in ten places, now repaired: output without end, signals Node has no name for, a refused
signal, the tick a failed start is reported on, a start with no descriptor left, the bytes and the
order of the inherited environment, the size of the pipe buffers, a script without a shebang on
macOS, and the listeners left after `onSpawn` throws. `tests/system_test.rs` holds cases for them.

## Still different, or not proven

- A child inherits descriptors above 2 and the open-file limit of this process as they are. Node
  marks inherited descriptors close-on-exec and raises the limit to the hard one when it starts:
  that belongs in the application's `main`.
- macOS: nothing here has run on it. The process-group, signal and held-pipe cases, and all of
  `scenarios.json`, must be run there. A script without a shebang has no macOS recording: the port
  answers `spawn ENOEXEC`, as libuv's `posix_spawn` does. libuv also closes every other
  descriptor there; the port does not.
- The real refused-signal case needs root on Linux and returns early otherwise.
- Doubled names in the inherited environment: Node's answer was observed; no test covers the port.
- One child's events arrive in one pass, with no microtask turn between them. No case was found
  where that shows.
- Windows: there is no spawn (`ENOSYS`), and job objects are unproven. The composition root must
  give the path of `node` (`SystemHost::with_exec_path`) for npm to be found.
