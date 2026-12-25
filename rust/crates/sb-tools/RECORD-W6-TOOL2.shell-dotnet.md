# W6-TOOL2, shell and dotnet half: shell_exec, its path guard, dotnet_build, dotnet_test

- End: Fri Dec 25 22:24:04 UTC 2026

## Files and lines

| Original | Lines | Port (`src/agents/tools/`) | Lines |
| --- | --- | --- | --- |
| shell-exec.ts | 477 | shell_exec.rs | 640 |
| shell-sensitive-paths.ts | 677 | shell_sensitive_paths.rs; shell_guard/{mod,prepare,bindings,expand,glob_fs,judge}.rs | 143 + 1566 |
| dotnet-tools.ts | 741 | dotnet_tools.rs; dotnet/{mod,runner,ledger,shell,msbuild,trx,verdict,build_tool,test_tool}.rs | 9 + 1440 |

The project and configuration code of `dotnet_build` and `dotnet_test` (original lines 345-362 and
612-629, compared with `diff` of the two `sed -n` extracts: the same) is one function,
`runner::project_and_configuration`; it takes the verb (`build`, `test`). What differs around it
(`restore`, `filter`, `no_build`) stays in each tool. The failed-build record and `shell_dotnet`
are ported.

## Left out

- `redirectSourceProjectPath` and `redirectSourceWorkingDirectory` (shell-exec.ts 91-117): already
  `redirect_source_project_path` and `redirect_source_working_directory` of `sb-security`, which
  `shell_exec.rs` calls.
- The shell environment policy and the shell lexer: already in `sb-proc` and `sb-security`.

## Changes outside these files

- No lower crate changed.
- `sb-tools/Cargo.toml`: one added dev-dependency line, `sb-verify`, for the counterparts that ask
  `SelfVerification` what a run settled (and its line in `Cargo.lock`).

## Test seams

- `ShellExecTool::with_host`, `DotnetBuildTool::with_host`, `DotnetTestTool::with_host`: the machine
  (platform, environment, clock, processes).
- `reset_failed_builds` (`test-hooks`): empties the failed-build record.
- `SensitiveScanOptions` is the original's own parameter.

## Where the port differs, by the lower crates' types

- The command reaches the guard and the lexer as UTF-8. A lone surrogate is carried through them as a
  private-use character and put back in everything shown or started (`shell_guard::Carried`). A
  command that holds both a lone surrogate and that same private-use character shows the surrogate in
  both places.
- Paths are UTF-8: a file name or a working directory with a lone surrogate reaches the disk as the
  replacement character, and the "working directory does not exist" text shows that character where
  the original shows the surrogate. The recorded case with a missing working directory of that kind
  therefore names one below a folder that does not exist (`no\ud800/x`) in place of `\ud800`.
- `path` is the POSIX one, as in the rest of the crate; `tmpdir()` and `mkdtemp` are the machine's
  through `libc`. Windows was not run.

## Proof

Fixtures in `rust/fixtures/sb-tools/W6-TOOL2/shell-dotnet/`, recorded from the original with Node
26.15.0. `dotnet` and `git` are a stand-in script first on PATH; no real external tool starts.

- `scenarios.json` (406 cases) and `scenarios.linux.json` (11, words of this system's shell and
  tools): tool metadata, the exit-code predicate, the path scan, the two parsers, and sequences of
  tool calls with their answers, the processes started and the files left.
  `tests/w6t2_shell_replay.rs`.
- `heldout.json` (1560 cases), seeded random, drawn after the port was written: command lines through
  the path scan, the predicate and `shell_exec` under an aborted signal, so that nothing generated
  runs (the Rust test asserts no spawn), and random sequences of the three tools.
  `tests/w6t2_shell_heldout.rs`; Linux only (the disk tells case apart).
- Further seeds of the same recorder (`SB_SEED=<seed>:<lines>:<sequences>`, replayed with
  `SB_W6T2_HELDOUT`), not committed: seeds 1 and 11 with 60000 lines and 600 sequences, seed 2 with
  60000 lines, all equal.
- Counterparts: `ported-tests.txt`; `tests/w6t2_shell_exec_test.rs`,
  `w6t2_shell_sensitive_paths_test.rs`, `w6t2_dotnet_tools_test.rs`. The one added test there checks
  the two tools' time limits under virtual time.
- macOS: not run.

## Await points

`await f()` of an `async` function is `start(f()).await`; `ready(..)` stands where the original
awaits a `node:fs` promise; a helper that only factors inline code is awaited directly, which adds no
turn.

| Function | Original awaits, in order | Port |
| --- | --- | --- |
| `ShellExecTool.execute` | `validatePath` (with `working_directory`); `shellDotnet`; `runProcess`; `dotnet?.settle` (`undefined` when there is none) | `validate`; `start(shell_dotnet)`; `run_process_with`; `start(settle)` or `yield_now` |
| `shellDotnet` | none when the line has no `dotnet`; `workspaceKey`; `dotnetCommandsIn` | the same: `start(workspace_key)`, `start(dotnet_commands_in)` |
| `dotnetCommandsIn` | `realpath` per `dotnet` command | `ready(real_path)` |
| `settle` | none | none |
| `workspaceKey` | `realpath` | `ready(real_path)` |
| `DotnetBuildTool.execute` | `validatePath` (with `project`); `run`; `workspaceKey` | `project_and_configuration` (holds `validate`); `run`; `start(workspace_key)` |
| `DotnetTestTool.execute` | `validatePath` (with `project`); `workspaceKey`; `mkdtemp`; `run`; `readTrxReports`; `rm` | `project_and_configuration`; `start(workspace_key)`; `ready(mkdtemp)`; `run_and_read` (holds `run`, `start(read_trx_reports)`); `ready(remove)` |
| `readTrxReports` | `readdir`; `readFile` per report | `ready(read_dir_recursive)`; `ready(read_utf8)` |
