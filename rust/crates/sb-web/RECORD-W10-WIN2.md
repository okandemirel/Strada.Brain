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
| core/local-stt-engine.ts:72 (`where`) | sb-speech/…/local_stt_engine.rs | same | none |
| channels/npm-check-command.ts:35 | sb-channels/…/npm_check_command.rs | same | none |
| skills/skill-gating.ts:51, skill-trust.ts, skill-import-scan.ts | sb-extensions/src/skills/ | same, or fixed by W10-WIN1 | sb-extensions tests |

Files opened by descriptor (point 3): the attachment store keeps its checks. Windows has no
mode bits, so the 0600 assertion is Unix only (node reports 666 for any writable file there);
reading through the descriptor uses `seek_read` in the test.

## Tests that mean something on Unix only

Each carries `#[cfg(unix)]` on itself.

| Test | Why | What checks the same on Windows |
|---|---|---|
| web_attachment_store_test: the `0600` assertion | a mode bit | nothing to check: Windows has none |
| sb-web `…web/channel/mod.rs`, sb-browser `fetch_body.rs`: the POSIX temporary folder test | reads `TMPDIR` | the `#[cfg(windows)]` test beside it |
| w6t2_shell_heldout (whole file, as it was: `target_os = "linux"`) | gated before this unit | W10-WIN2 judged command lines |

## Recorded cases that depend on the system

Read through `sb_replay::load_here` or, for the two whole-file web fixtures, beside them as
`held-out.windows.json`; recorded by `rust/ci/record-windows.mjs` from the original.

## Outside this unit's crates

- `sb-replay/src/shadow/mod.rs`: `PATIENCE` was missing on a non-Unix build after W10-CMP1.
- `rust/ci/record-windows.mjs` (shared): the recorders of this unit, a `whole` mode, the
  toolchain's `rustc` on PATH, and a drive filter that takes an input's `C:x` as naming `C:`.

## Known

- `xtask --test fix_guarded_rewrite_test` (3) and `src/tests/fix-guarded.test.ts` (3 of 20) fail
  on this machine because git is older than 2.44.

## The base branch

`origin/feat/rust-next` at c7d198c45 (W10-TMS1) is merged. `ci/windows-crates.txt` is its list with
sb-agent, sb-browser, sb-tools, sb-toolset and sb-web added.
