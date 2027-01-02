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

Changed outside the unit's own files (the Linux repairs further down have their own list):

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

The extra proof of this unit, by case name in `scenarios.json`:

- A timeout signals the group, waits, then kills: `run:` and `bounded: timeout escalates to
  SIGKILL`, `run:` and `bounded: timeout kills the whole group`.
- A held pipe is abandoned at the same deadline: `run: timeout reaches a grandchild holding the
  pipe`, `run: a process outside the group is abandoned`, `bounded: hard deadline past a process
  outside the group`.
- Caps count UTF-16 units: `run: output cap <n> on astral characters`, `bounded: astral character
  cut at the cap`.
- `kill_on_drop` is never set (no occurrence in the crate).

`bounded-process.test.ts` also imports the deployment executor, its types and the readiness
checker. Its three cases about them run `run_bounded_process` with the options those callers pass,
and assert the verdict the caller would draw from the result; the callers themselves belong to a
later unit. No case of this file is left.

## Still different, or not proven

- A child inherits descriptors above 2 and the open-file limit of this process as they are. Node
  marks inherited descriptors close-on-exec and raises the limit to the hard one when it starts:
  that belongs in the application's `main`.
- macOS: nothing here has run on it. The process-group, signal and held-pipe cases, and all of
  `scenarios.json`, must be run there. A script without a shebang has no macOS recording: the port
  answers `spawn ENOEXEC`, as libuv's `posix_spawn` does. libuv also closes every other
  descriptor there; the port does not.
- The real refused-signal case needs root on Linux and returns early otherwise. It was run as root
  on Linux on 2 January 2027 (W12-APP1) and passed.
- Doubled names in the inherited environment: Node's answer was observed; no test covers the port.
- One child's events arrive in one pass, with no microtask turn between them. No case was found
  where that shows.
- Windows: there is no spawn (`ENOSYS`), and job objects are unproven. The composition root must
  give the path of `node` (`SystemHost::with_exec_path`) for npm to be found.

Unit W1-PROC finished: Fri Dec 25 00:10:50 UTC 2026

## After the unit: checks that failed on Linux

Each has its own commit. None of the macOS recordings changed; none of this was run on macOS.

| Check | Cause | Platform-dependent | Repair |
| --- | --- | --- | --- |
| clippy, `sb-app/tests/front_door.rs` | `libc::TIOCSCTTY` already has the argument's type on Linux, not on macOS | the types | the lint is allowed on that line |
| `sb-grammars` `trees_replay` | for alias symbols in the last large state, the next state is read past the end of the parse table: what lies there is the linker's choice | **the port** (the native build). The recording is not: the original on Linux gave the macOS hashes | those cells (3 in C#, 7 in TypeScript) are not compared, in the test and the recorder; the two hashes are of the masked tables. No case is left out |
| `sb-app` `preset_replay`, 17 cases | the Perl helper of the full-pipe cases warned that `en_US.UTF-8` is not installed | neither: the machine's locales | `PERL_BADLANG=0` for those cases. The original recorded on Linux then equals `preset.json` byte for byte |
| `sb-config` `replay`, 2 cases | they need a mode that refuses, which does not refuse root; the original as root answers as the port | neither: the user id | on Linux the replay's thread gives up the override |
| `sb-js` `walk`, 99 cases | `glob` and the port take the host's platform and file system: case matters on Linux | the recording (and the port follows) | `walk-linux.json`, the original recorded on Linux, chosen by `cfg(target_os)`; all 2291 cases, none taken as read |

In this session `trees_replay` had 2 failing cases of 4758 before the repair, not the 83 of 4692
the task counted. 4692 is the case count of `grammars.json` as of b102f75; e907cc5 recorded it
again with 4758.

Besides test files and fixtures, these repairs add a Linux-only `libc` dev-dependency to
`sb-config/Cargo.toml` (and `Cargo.lock`).

The case `walk 2242 "/dev"` answers otherwise when the temporary directory is under `/dev`.

## Gates

On Linux, after merging `origin/feat/rust-port` at 509e9ef, with Node 26.15.0 first on PATH and
`node_modules` installed with it: `cargo fmt --all --check` clean, `cargo clippy --workspace
--all-targets -- -D warnings` clean, `cargo test --workspace` 747 passed, 0 failed, 0 ignored.
With the container's Node 22 two tests of `sb-records` `interop` fail, on the base branch as
well.

The Linux repairs finished: Fri Dec 25 00:29:35 UTC 2026
- End: Fri Dec 25 00:43:58 UTC 2026
