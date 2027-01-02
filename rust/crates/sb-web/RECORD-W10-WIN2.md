# W10-WIN2: Rust on Windows, the web, the tools and the agent

- Start: Fri Jan  1 15:41:37 UTC 2027

## The original's win32 branches (point 2)

Paths: TypeScript under `src/`, Rust under `rust/crates/`. Rows marked "upper" in
`sb-proc/RECORD-W10-WIN1.md` that belong to this unit's crates, and what node does differently
on Windows where this unit found the port not doing it.

| TS or node | Rust | State | What checks it on Windows |
|---|---|---|---|
| agents/tools/shell-exec.ts:413 (`cmd.exe`, `COMSPEC` in any case) | sb-tools/…/shell_exec.rs `resolve_platform_shell` | fixed | W6-TOOL2/shell-dotnet and W10-WIN2 recordings; w6t2_shell_exec_test |
| agents/tools/shell-sensitive-paths.ts:125,472,615 (`cmd` reading, separators) | sb-tools/…/shell_guard/{judge,glob_fs}.rs | fixed | W10-WIN2 judged command lines |
| dashboard/workspace-routes.ts:187,205 (native realpath; only `EACCES` is 403) | sb-web/…/dashboard/workspace_routes.rs | fixed | w10_web2_ws_workspace_routes_test, W10-WIN2 routes |
| channel.ts verify command (`shell: true`: `cmd.exe /d /s /c`, verbatim) | sb-web/…/verify_runner.rs | fixed | channel_verify_spawn_test |
| channel.ts static files (`path.sep`) | sb-web/…/http/static_files.rs | fixed: every file was refused | channel_http_test, W10-WIN2 static |
| web-attachment-store.ts (`fs.realpathSync`) | sb-web/…/web_attachment_store.rs | fixed | web_attachment_store_test, W10-WIN2 spool |
| `os.tmpdir()` (TEMP, TMP, SystemRoot) | sb-web/…/web/channel/mod.rs, sb-browser/…/fetch_body.rs | fixed | `*_temporary_*` tests |
| `stat().mtimeMs` | sb-tools/…/fsx.rs | fixed | W6-TOOL1 recordings |
| names ending in a dot, `EISDIR` on reading a folder, paths in error texts | sb-tools, sb-web, sb-extensions, sb-speech | fixed (checker) | W10-WIN2 recordings, `#[cfg(windows)]` tests |
| core/local-stt-engine.ts:72 (`where`) | sb-speech/…/local_stt_engine.rs | same | **none**: no test asserts the program asked for on Windows (not done) |
| channels/npm-check-command.ts:35 | sb-channels/…/npm_check_command.rs | same | the `win32` cases of sb-channels W3-CH1; channel_verify_spawn_test |
| skills/skill-gating.ts:51, skill-trust.ts, skill-import-scan.ts | sb-extensions/src/skills/ | same, or fixed by W10-WIN1 | sb-extensions tests |

Files opened by descriptor (point 3): the attachment store keeps its checks. Windows has no
mode bits, so the 0600 assertion is Unix only (node reports 666 for any writable file there);
reading through the descriptor uses `seek_read` in the test. The other places that open by
descriptor: sb-extensions `project_files.rs` and the file writer go through sb-security's
`open_no_follow` (link refused by `lstat` before and after, as the original does where there is no
`O_NOFOLLOW`).

## Tests that mean something on Unix only

A test carries `#[cfg(unix)]` on itself; the other rows are cases a replay leaves out on Windows,
and one file gated as a whole before this unit.

| Test | Why | What checks the same on Windows |
|---|---|---|
| web_attachment_store_test: the `0600` assertion | a mode bit | nothing to check: Windows has none |
| sb-web `…web/channel/mod.rs`, sb-browser `fetch_body.rs`: the POSIX temporary folder test | reads `TMPDIR` | the `#[cfg(windows)]` test beside it |
| w6t2_shell_heldout (whole file, as it was: `target_os = "linux"`) | gated before this unit | W10-WIN2 judged command lines |
| xtask check_test: the empty `TMPDIR` case | its stand-in for `node` is a script | the Windows temporary folder test in `xtask/src/support.rs` |
| xtask replay_test: `integrity-odd-names` (left out on Windows) | a file named with `"` | the other `test-integrity` cases |
| xtask ratchet_replay_test: `read_publishable_text-211` (left out on Windows) | reads `nul.zst`, a device's name | cases 207 to 210 |

Besides these, some helpers come in two forms, one for each system, and the tests run on both:
the stand-ins of sb-agent `ported_ag2_main_plans` and `ported_ag2_turns_messages`, sb-browser
`driver_environment`, sb-toolset `batch_resolver_test` (`kill`), sb-tools `w6t2_shell_support`,
and the links of xtask `replay_test` and `ratchet_replay_test`.

The two `w10_win2_replay.rs` (sb-tools, sb-web) are gated as whole files on `not(macos)`: they
are checks of Windows answers with no macOS recording.

## Recorded cases that depend on the system

`rust/ci/record-windows.mjs` records them from the original on Windows. Each is laid beside its
fixture as `<name>.windows.json` and read through `sb_replay::load_here`:

- sb-agent W8-AG1 world, W8-AG2 turn and held.
- sb-browser W6-BRW scenarios, heldout (recorded again from its own inputs: its seed was not
  written down) and timed.
- sb-toolset W7-SET; sb-tools W6-TOOL1, W6-TOOL2 shell-dotnet and vault, W10-WIN2.
- sb-web W10-WIN2; W10-WEB1 `h targets` alone (`GET /..\x` leaves the static folder on Windows).
- sb-web W10-WEB3, W10-WEBT2 and W10-WEBT3 held-out: the whole file, which those tests read
  themselves.

Inputs name the project's own drive `$V`, so that `$V:x` means the same on any machine; `Q:` is a
drive the project is not on. Where the original starts a program by its bare name, the Windows
stand-ins are compiled (`git`, `node`, `dotnet`).

## xtask

`xtask` is not in the list of the other session, so it is this unit's. Six of its test files were
`#![cfg(unix)]` as a whole; none is now. Four tests that were gated one by one before this unit
stay so: two start the program through a symbolic link, one stands in for `node` with a script
(batch_policy_test), and check_test's empty `TMPDIR` case. Ported from what node does on Windows: the gates, the
build and the audit run through `cmd.exe /d /s /c` as `shell: true` does (so a missing program is
an exit status and a `--base` with no value is handed on as nothing); `os.tmpdir()`; `realpath`
without `\\?\`; a program is looked for in the given `PATH` alone; `EISDIR`, `ENOTDIR` and `EPERM`
where libuv says them; a folder's names in the file system's order; `stat` of a name with a
trailing separator. Its recordings W11-GATE1 and W11-GATE3 are recorded from the original on
Windows (`fixtures/xtask/windows.ts` gives the fake programs a `.cmd`). Not compared there: node's
own `DEP0190` warning about `shell: true` (the recorder removes it), and in `batches-hangup` and
`batches-user-signal` the trace of the vitest child, which goes to the terminal and not through the
command. Its first Windows run, before the fakes could be found by Windows, started the machine's
`npm audit`, which Node ended with an abort in that run's emptied environment. One later run, in a
test change since reverted, started this repository's own vitest suite from a test until the time
limit stopped it.

A second agent, which did not write the port, compared it with the original on its own inputs
(`fixtures/xtask/W10-WIN2`, 50 cases, 42 of them answered otherwise on Windows; replayed by
`windows_check_test`). Before its fixes 24 of them differed there. Fixed: names of the
environment in another case; exit codes over a byte or below zero; a `git.exe` in the working
folder; a `ComSpec` that is gone or no `cmd`; the project's name for `audit-gate` through a link or in another case; a hook copied read-only; the
junction of fix-guarded's worktree; the paths in errors; names that end in a dot or a space.

`gates` on Windows hands the shell Node's full path (the `node` on `PATH`) without quotes, as the
original does with its own, so a path with a space is cut there in the port as in the original:
repo map, test integrity and fix guarded then run what `cmd` reads. Without a space the two checks
of commits are this program's, as before. Cases: `gates-node-in-a-folder-with-a-space`,
`gates-node-cut-at-the-space`, `gates-shell-not-cmd`.

Its limits:

- The rules of the contracts' detectors and `test_integrity` beyond the lookup of git were not
  compared again, nor were shares (`\\server\share`) and short names (`RUNNER~1`).
- In the library's tests the program runs in the test's own process, whose folder is not the
  world's; only the gates, test-integrity and verify-installed-shrinkwrap are the built program.
- `windows_check_test` is not run on macOS.
- Where Node's path holds no space but another mark of `cmd` (`&`), only repo map follows the
  original; the two checks of commits still run.
- A temporary folder that cannot be made is named `…XXXXXX` by Node on Linux too, where the port
  still gives the name it tried. Linux was not to change.

## The checker

A second agent, which did not write the port, compared it with the original on its own inputs
(sb-tools/W10-WIN2 and sb-web/W10-WIN2) and fixed what it found, each with a test. Its limits:

- The two replays are not run on macOS.
- Two `rag_index` cases and the URL `\..\secret.txt` were left out.
- Some plain file calls keep the std forms: actions.rs, local_stt_engine.rs, trust/store.rs,
  create_skill.rs, rag_index.rs, skill_registry_client.rs.

## Outside this unit's crates

- `sb-replay`: `shadow::PATIENCE` was missing on a non-Unix build after W10-CMP1.
- `sb-js` glob walk: names are asked for as node does on Windows, and a literal part is split at
  either separator there (`glob/mod.rs`, `glob/walk.rs`).
- `rust/ci/record-windows.mjs` (shared): the recorders of this unit, a `whole` mode, the
  toolchain's `rustc` on PATH, and a drive filter that takes an input's `C:x` as naming `C:`.

## The base branch

`origin/feat/rust-next` at c910b38a1 (W10-CMP3, with W10-BACK1) is merged, and is the base of the
last gates. It has since moved (71ef97b10 and on), which is not merged. `ci/windows-crates.txt` is its list with sb-agent, sb-browser, sb-tools, sb-toolset,
sb-web and xtask added.

One thing on the base, not changed here: the base moved `ws` to 8.23.4 after W10-WEB1 was
recorded. The original now sends `Allow: GET` with ws's 405 (`h connections` differs when recorded
again); the port and the fixture do not.

## Checks on Linux (Node 26.15.0), on daab9e73e (the last code of this branch)

- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`: clean.
- `python3 ci/shard.py 0 4` to `3 4`: 3470, 4663, 4993 and 4884 passed at first. Parts 2 to 4:
  nothing failed. Part 1 ran three programs again:
  - `xtask fix_guarded_rewrite_test` failed for good (below).
  - `sb-app w10_back1` failed for good. It is another unit's, and on the base c910b38a1 alone it
    fails the same way, 20 differences of the stores at step 1.
  - `sb-app w10_cmp1_shadow` (another unit's) failed once beside other programs and passed alone.
- `src/tests/provider-key-literals.test.ts`: 4 of 4.
- Recordings made again under 50 busy loops on 4 cores, all equal: this unit's before the merge
  of c910b38a1, and the three of xtask after it.

## Windows runs (rust-windows.yml)

- [53231875493](https://github.com/okandemirel/strada.brain/actions/runs/53231875493), commit
  cd62f8eea, the whole list of that time: the workspace compiles; only sb-testkit's golden runs
  failed (recorded for one day; the base has since changed them).
- [53275303298](https://github.com/okandemirel/strada.brain/actions/runs/53275303298), commit
  dd617de53, xtask alone: 27 programs, 201 passed, none failed.
- [53279144787](https://github.com/okandemirel/strada.brain/actions/runs/53279144787), commit
  36c176ac5, the whole list: success. The workspace compiles; 14187
  passed, none failed, 14 ignored.
- The check of xtask, xtask alone each time:
  [53295417836](https://github.com/okandemirel/strada.brain/actions/runs/53295417836) (recording),
  [53297911240](https://github.com/okandemirel/strada.brain/actions/runs/53297911240) (the port
  before the fixes: red, as meant),
  [53299836055](https://github.com/okandemirel/strada.brain/actions/runs/53299836055) (seven cases
  still red) and
  [53302752332](https://github.com/okandemirel/strada.brain/actions/runs/53302752332), commit
  d76b67380: success, 207 passed, none failed. Then, with two cases more,
  [53307105022](https://github.com/okandemirel/strada.brain/actions/runs/53307105022), commit
  9cef37a77: success, 207 passed, none failed.
- Node behind a space, xtask alone:
  [53311217068](https://github.com/okandemirel/strada.brain/actions/runs/53311217068) (recording,
  the port before the fix: red, as meant) and
  [53313735368](https://github.com/okandemirel/strada.brain/actions/runs/53313735368), commit
  2fc9cd79d: success, 207 passed, none failed.
- [53317680344](https://github.com/okandemirel/strada.brain/actions/runs/53317680344), commit
  daab9e73e, the whole list, the last code of this branch: success. 14189 passed, none failed,
  14 ignored. After it one change to code: the xtask recorders, listed twice in
  `ci/record-windows.mjs`, are listed once.

## One Windows case the original does not always answer alike

sb-browser W6-BRW timed, `drawn 11 45`: two downloads under way at once write one file `d`, and
the size the first reports depends on which wrote last. Three recordings on Windows agreed with
the committed answer, a fourth (in run 53231875493) did not. The port passed against it in every
run. It may fail now and then there. The committed Windows answer is the Linux one but for the
path separators.

## Known

- `xtask --test fix_guarded_rewrite_test` (3) and `src/tests/fix-guarded.test.ts` (3 of 20) fail
  on this machine because git is older than 2.44.

- End: Sat Jan  2 17:28:11 UTC 2027
