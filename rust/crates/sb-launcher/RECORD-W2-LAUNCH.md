# sb-launcher port record (unit W2-LAUNCH)

- Start: Fri Dec 25 00:56:20 UTC 2026

## Files and line counts

| Original | lines |
| --- | ---: |
| scripts/source-launcher.mjs | 1525 |
| strada | 12 |
| strada.js | 6 |
| strada.cmd | 128 |
| strada.ps1 | 169 |

| Port, rust/crates/sb-launcher/src | lines |
| --- | ---: |
| bin/sb-launcher.rs | 5 |
| lib.rs | 5 |
| scripts/mod.rs | 3 |
| scripts/source_launcher/bindings/mod.rs | 5 |
| scripts/source_launcher/bindings/posix.rs | 25 |
| scripts/source_launcher/bindings/windows.rs | 79 |
| scripts/source_launcher/bindings/windows_text.rs | 114 |
| scripts/source_launcher/commands.rs | 619 |
| scripts/source_launcher/context.rs | 166 |
| scripts/source_launcher/mod.rs | 13 |
| scripts/source_launcher/path.rs | 71 |
| scripts/source_launcher/path_env.rs | 358 |
| scripts/source_launcher/purge.rs | 529 |
| scripts/source_launcher/roots.rs | 84 |
| scripts/source_launcher/supervise.rs | 493 |
| strada.rs | 586 |
| strada_ps1.rs | 292 |
| total | 3446 |

`scripts/source_launcher` is split as the unit asked: `roots`, `bindings::{posix,windows}`,
`path_env`, `purge`, `commands`, `supervise`, plus `context` (what the module takes from its
process) and `path` (the host's `node:path`). `windows_text` holds the two generated wrapper
texts; it was produced from the output of the original's builder functions, not typed by hand.

Tests in the crate: 3243 lines.

The crate is not wired into the main binary. Its own `sb-launcher` program stands for
`strada` and `strada.js`, told apart by the name it is run under.

## Left out or folded

- `getSafeCurrentWorkingDirectory`, `resolveLaunchCwd`, `explicitSourceCheckout`: taken from
  `sb_log::runtime_paths` (B2). `record-fold.ts` records them through the launcher's exports,
  every spelling of the source-checkout flag against every launch folder: 840 cases in
  `fold.json`, all equal. These are this unit's own cases, not the 360,432 of the plan's proof.
  A removed current folder is recorded as a command, run from `strada` and `strada.js`, in
  `cli-linux.json`.
- `resolveStradaHome` and `parseDotenvFile` differ from the runtime-paths ones and are ported
  as they are.
- `isDirectExecution`: no counterpart. It only tells an import of the module from a run of it,
  and the Rust program is a binary.
- `shouldRunFromSource` exists in sb-app as a private function and sb-app is not an allowed
  dependency, so this crate has its own.

## Async functions and await points

The original has no `async` function, no `await` and no `.then` in any of the five files
(searched). The port has none either: zero await points on both sides.

## Changed outside the crate

- `sb-log/src/runtime_paths.rs`: `explicit_source_checkout` is now `pub`.
- `sb-proc` is taken by path in the crate's manifest; the workspace manifest is not edited.
- `rust/Cargo.lock`.

## Where the port is not the original

- An uncaught error prints `Error: <message>` only. Node also prints the source line and stack.
- The launcher runs in the Rust process. The original is interpreted by `node`, so there a
  broken `node` stops every command, and here only those that start the app.
- When `node` on the path is a `#!` script, or a link to a program of another name, the port asks it for `process.execPath`, which is
  one process the original does not start.
- With `PATH` unset bash still finds `node` in its default folders; the port does not copy
  that, nor bash's own error lines, `SHLVL` and `_`.
- `sb_log::node_fs::make_dirs` (not this crate) never returns under `/proc`, for example with
  `XDG_BIN_HOME` there; Node answers ENOENT. Not changed here.
- The error text of the `[int]` conversion in `strada.ps1` was written from knowledge of
  PowerShell 5.1, not recorded.

## Recorded and replayed

Fixtures in `rust/fixtures/sb-launcher/`, recorded with Node 26.15.0:

| fixture | recorder | cases |
| --- | --- | ---: |
| functions.json | record.ts | 2075 |
| functions-git.json | record-system.ts | 18 |
| cli.json | record-cli.ts | 102 |
| cli-linux.json | record-system-cli.ts | 6 |
| fold.json | record-fold.ts | 840 |
| heldout-functions.json | record.ts, `SB_SEED=7340981` | 2076 |
| heldout-cli.json | record-cli.ts, `SB_SEED=7340981` | 51 |

`cli-linux.json` holds the cases whose answer is the system's own (Linux signal numbers, a
removed current folder) and is replayed on Linux only. `functions-git.json` holds the cases
with git's words.
`SIGUSR1` is not among the drawn signals: the Node child answers it by opening its debugger,
whose text carries a random id.

The held-out files were drawn after the port and its review and are replayed with the rest;
all cases are equal.

`ported-tests.txt` lists every `it` of `source-launcher.test.ts` with its counterpart or the
reason it is left, and the cases of `entry-guard-symlink.test.ts`.

## Corrections after the first delivery

- A `strada` with no `scripts/source-launcher.mjs` beside it, as one linked from another
  folder, now hands Node that missing file as the original does: Node's text and exit status.
  `strada.cmd` and `strada.ps1` do the same (only the status is tested).
- `git`'s output is bounded as `execFileSync` bounds it: past 1 MB on both streams together it
  gets `SIGTERM` and the answer is `spawnSync git ENOBUFS`, or git's first line if it said one.
- The removed current folder is a recorded case. Bash's two lines about it are taken out of
  the recording.
- Stand-in installs in the tests now hold `scripts/source-launcher.mjs`, as a real one does.

## Fixtures on macOS

A run on macOS failed two test targets, both by the fixtures.

- Freshness followed from the order files were written in. Every file a world writes now has a
  set modification time, in the recorders and the tests, and source older than, as old as and
  newer than the build are cases of their own.
- Git's words were the installed git's. A world with no usable repository now has a fake git of
  fixed words on `PATH`, on both sides; worlds with a repository use the real one. The cases
  that moved from `cli-linux.json` to `cli.json` for this now run on macOS too.

The other recorders and fixtures were checked for both. The repaired fixtures have not been run
on macOS.

## Waiting

- `strada.ps1`, `strada.cmd` and the Windows wrapper builders never ran. Their flow is tested
  on a stand-in machine (`windows_scripts_test.rs`). The crate and its tests were linted for
  `x86_64-pc-windows-gnu`, not run. That build shows one unused-import warning in `sb-proc`.
- macOS: PATH and shell-profile behaviour, and a run of the tests there.
- The portable Node download (needs the network).
- The one original test that runs the generated wrappers under `cmd.exe` and PowerShell.

## Independent review

A second writer who had not seen the port compared it with the original on inputs of its own
(about 9,700 install, refresh, uninstall and purge cases, 750 app starts, all signals, links
and `PWD`, typed answers, broken git, npm and streams), and read the Windows scripts line
against line. One round of repairs, each with a test: the real folder of a linked checkout or
`strada.js`; the name `strada` was found by on `PATH`; the shell's `PWD`; exit 1, not a
panic, with no Node and unwritable output; environment bytes that are not UTF-8; and on
Windows the `\\?\` prefix, `PATHEXT` and the current folder in the search for Node, and three
points of `strada.ps1`. One ported test that ran a stand-in app was made to run the real one
again. The command fixtures were recorded again so that the listed cases are replayed, with
link cases added. `inherit_env` was removed as unused.

## Gates

Linux, after merging `origin/feat/rust-port`, Node 26.15.0:

- `cargo fmt --all --check`: passes.
- `cargo clippy --workspace --all-targets -- -D warnings`: passes.
- `cargo test --workspace --no-fail-fast`: 995 passed, 0 failed, 0 ignored.

- End: Fri Dec 25 03:09:55 UTC 2026
