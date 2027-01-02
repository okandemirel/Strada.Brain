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

Each carries `#[cfg(unix)]` on itself.

| Test | Why | What checks the same on Windows |
|---|---|---|
| web_attachment_store_test: the `0600` assertion | a mode bit | nothing to check: Windows has none |
| sb-web `…web/channel/mod.rs`, sb-browser `fetch_body.rs`: the POSIX temporary folder test | reads `TMPDIR` | the `#[cfg(windows)]` test beside it |
| w6t2_shell_heldout (whole file, as it was: `target_os = "linux"`) | gated before this unit | W10-WIN2 judged command lines |
| xtask check_test: the empty `TMPDIR` case | its stand-in for `node` is a script | the Windows temporary folder test in `xtask/src/support.rs` |
| xtask replay_test: `integrity-odd-names` (left out on Windows) | a file named with `"` | the other `test-integrity` cases |
| xtask ratchet_replay_test: `read_publishable_text-211` (left out on Windows) | reads `nul.zst`, a device's name | cases 207 to 210 |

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

`origin/feat/rust-next` at c7d198c45 (W10-TMS1) is merged, and is the base every check here ran
on. It moved to 8a8b4f72c (W10-BACK1) during the last gates; that touches no file changed here
and is not merged. `ci/windows-crates.txt` is its list with
sb-agent, sb-browser, sb-tools, sb-toolset and sb-web added.

Two things on the base, not changed here:

- sb-testkit's golden runs (`golden_run*`) hold the day they were recorded, 2027-01-01, and fail
  on any other day. With the date moved in the fixtures all 22 pass on this branch.
- The base moved `ws` to 8.23.4 after W10-WEB1 was recorded. The original now sends `Allow: GET`
  with ws's 405 (`h connections` differs when recorded again); the port and the fixture do not.

## Checks on Linux (Node 26.15.0)

- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`: clean.
- `python3 ci/shard.py 0 4` to `3 4`. Part 1: 3634 passed at first, one sb-app program failed
  beside others and passed alone. Parts 3 and 4: 5034 and 4899 passed, none failed. Part 2: the
  golden runs above, fix-guarded below, and two ratchets this unit had tripped, since fixed and
  run again (`file_size_ratchet_test`, `path_containment_ratchet_test`, sb-js, sb-tools).
- `src/tests/provider-key-literals.test.ts`: 4 of 4.
- Every recording of this unit made again under 50 busy loops on 4 cores: all equal.

## Windows runs (rust-windows.yml)

- [53231875493](https://github.com/okandemirel/strada.brain/actions/runs/53231875493), commit
  cd62f8eea, the whole list: the workspace compiles, and every test program passes but sb-testkit's
  four golden runs (the fixed day, see "The base branch").
- [53245494013](https://github.com/okandemirel/strada.brain/actions/runs/53245494013), commit
  0406a83ac, sb-testkit alone with the fixtures' day moved to that day: all pass. The commit is
  reverted. No code differs between the two runs.

## One Windows case the original does not always answer alike

sb-browser W6-BRW timed, `drawn 11 45`: two downloads under way at once write one file `d`, and
the size the first reports depends on which wrote last. Three recordings on Windows agreed with
the committed answer, a fourth (in run 53231875493) did not. The port passed against it in every
run. It may fail now and then there.

## Known

- `xtask --test fix_guarded_rewrite_test` (3) and `src/tests/fix-guarded.test.ts` (3 of 20) fail
  on this machine because git is older than 2.44.
