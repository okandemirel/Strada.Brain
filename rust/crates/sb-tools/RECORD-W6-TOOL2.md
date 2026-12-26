# W6-TOOL2: shell, git, dotnet, vault and self-report tools

- Start: Fri Dec 25 21:19:48 UTC 2026

One unit in four parts: the three writers' and the independent check's. The counterpart list of
the whole unit is `fixtures/sb-tools/W6-TOOL2/ported-tests.txt`.

## W6-TOOL2, shell and dotnet half: shell_exec, its path guard, dotnet_build, dotnet_test

### Files and lines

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

### Left out

- `redirectSourceProjectPath` and `redirectSourceWorkingDirectory` (shell-exec.ts 91-117): already
  `redirect_source_project_path` and `redirect_source_working_directory` of `sb-security`, which
  `shell_exec.rs` calls.
- The shell environment policy and the shell lexer: already in `sb-proc` and `sb-security`.

### Changes outside these files

- No lower crate changed.
- `sb-tools/Cargo.toml`: one added dev-dependency line, `sb-verify`, for the counterparts that ask
  `SelfVerification` what a run settled (and its line in `Cargo.lock`).

### Test seams

- `ShellExecTool::with_host`, `DotnetBuildTool::with_host`, `DotnetTestTool::with_host`: the machine
  (platform, environment, clock, processes).
- `reset_failed_builds` (`test-hooks`): empties the failed-build record.
- `SensitiveScanOptions` is the original's own parameter.

### Where the port differs, by the lower crates' types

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

### Proof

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
- Counterparts: `fixtures/sb-tools/W6-TOOL2/ported-tests.txt`; `tests/w6t2_shell_exec_test.rs`,
  `w6t2_shell_sensitive_paths_test.rs`, `w6t2_dotnet_tools_test.rs`. The one added test there checks
  the two tools' time limits under virtual time.
- macOS: not run.

### Await points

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

## W6-TOOL2, git and self-report tools

### Files and line counts

Originals under `src/agents/tools`, ports under `rust/crates/sb-tools/src/agents/tools`.

| Original | Lines | Port | Lines |
| --- | ---: | --- | ---: |
| git-tools.ts | 790 | git_tools.rs (re-exports) | 6 |
| | | git/mod.rs | 14 |
| | | git/runner.rs | 145 |
| | | git/args.rs | 35 |
| | | git/policy.rs | 110 |
| | | git/inspect.rs | 307 |
| | | git/commit.rs | 224 |
| | | git/remote_branch.rs | 281 |
| | | git/stash.rs | 223 |
| agent-status.ts | 164 | agent_status.rs | 254 |
| learning-stats.ts | 109 | learning_stats.rs | 171 |
| introspection-helpers.ts | 69 | introspection_helpers.rs | 83 |
| personality-context.ts | 48 | personality_context.rs | 52 |
| switch-personality.ts | 75 | switch_personality.rs | 114 |
| create-personality.ts | 185 | create_personality.rs | 270 |

### Left out

`resetToolRateLimit`: `grep -rnw resetToolRateLimit src` finds its definition in
`introspection-helpers.ts` and an import and a call in `agent-status.test.ts`, nothing else.
The seam in its place is `reset_rate_limits` (test-hooks).

### Proof

- `tests/w6t2_git_report_replay.rs`: 339 recorded cases and 1270 held-out (seeded) cases from
  `rust/fixtures/sb-tools/W6-TOOL2/git-report/` replay equal.
- Counterparts: the unit's `ported-tests.txt`. They run on the machine's git, on local
  repositories only.
- `w6t2_git_tools_test::runs_repository_hooks_without_this_process_s_secrets` is unix only
  (it needs an executable hook).

### Lower-crate changes (additive)

- `sb-contracts` `tool_core_interface.rs`: `ToolContext::soul_loader` and
  `user_profile_store`; traits `SoulLoaderLike`, `SoulLoaderWithPersistence`,
  `UserProfileStoreLike`. A loader with only `get_profiles` returns `None` from
  `persistence`. No struct literal in the workspace needed a change.
- `sb-memory` `user_profile_store.rs`: `impl UserProfileStoreLike for UserProfileStore`.
- `sb-tools` `Cargo.toml`: dependency `sha2`, dev-dependency `sb-sqlite`.

`SoulLoader` itself belongs to W6-PRM. The tests stand it in behind the trait
(`persona-flow` keeps its profiles as files); the user profile store there is the real one.

### Test seams

- `with_host(Rc<dyn Host>)` on each git tool: the process host.
- `set_introspection_clock`, `reset_rate_limits` (test-hooks): the process-wide limiter and the
  time it reads.
- The collaborators of `AgentStatusTool` and `LearningStatsTool` are passed in:
  `SnapshotSource` (implemented for `MetricsCollector`), `LearningStatsSource`
  (`LearningStorage`), `AggregationSource` (`MetricsStorage`).

### Differences forced by lower crates' types

- `AppError::message` is a `String`: a lone surrogate in a message a collaborator throws
  becomes U+FFFD. The held-out generator puts `?` there.
- `IdentityState::agent_name` is a `String`: the same for a lone surrogate in the name.
- `LearningStats` fields are `f64`: a source cannot omit one. The original prints `undefined`
  for a field its source omits, as the mock of `learning-stats.test.ts` does for some.
- An `Error` passed as log metadata carries no stack.
- Where the original starts the staged diff and the untracked listing together, the order of
  their two log lines is made canonical by the recorder (`git-world.ts`, `ordered`).

### Await points

`return promise` in an async function of the original is `start(..).await` here: the same one
await point, not an added one. A function that is not async and returns a promise returns the
future.

| Function | Original | Port |
| --- | --- | --- |
| runGit | runProcess | the same |
| top level of the repository | runGit | the same |
| diffNames | none (returns runGit's promise) | returns the future |
| notACommitRange | runGit, runGit (conditional) | the same |
| GitStatusTool | runGit | the same |
| GitDiffTool | notACommitRange, top level, diffNames, diffNames (recheck), runGit | the same |
| GitLogTool | runGit | the same |
| GitCommitTool | top level, all[diffNames, ls-files], check-ignore, add, diffNames (index), reset, diff --quiet, commit | the same |
| listBranches | runGit | the same |
| GitBranchListTool | returns listBranches' promise | the same |
| GitBranchTool | list: returns listBranches' promise; create: runGit; checkout: runGit | the same |
| GitPushTool | check-ref-format, remote, push | the same |
| readStash | top level, runGit | the same |
| GitStashTool | push: readStash, runGit, readStash; pop, drop: readStash, runGit; list: readStash | the same |
| AgentStatusTool, LearningStatsTool, SwitchPersonalityTool | none | none |
| CreatePersonalityTool | saveProfile, getProfileContent | the same |

## W6-TOOL2, vault and Obsidian tools

### Files and lines

| Original, src/agents/tools | lines | Port, src/agents/tools | lines |
| --- | ---: | --- | ---: |
| vault-graph-explore-tool.ts | 163 | vault_graph_explore_tool.rs | 316 |
| vault-init-tool.ts | 60 | vault_init_tool.rs | 102 |
| vault-not-found.ts | 11 | vault_not_found.rs | 20 |
| vault-search-tool.ts | 432 | vault_search_tool.rs | 520 |
| vault-status-tool.ts | 34 | vault_status_tool.rs | 114 |
| vault-sync-tool.ts | 37 | vault_sync_tool.rs | 78 |
| vault-write-note-tool.ts | 222 | vault_write_note_tool.rs | 319 |
| obsidian-append-tool.ts | 97 | obsidian_append_tool.rs | 137 |
| obsidian-search-tool.ts | 95 | obsidian_search_tool.rs | 267 |
| (shared) | | vault_shared.rs | 116 |

1151 original lines, 1989 port lines.

### Folded into one

- The vault pick of the two Obsidian tools: `vault_shared::obsidian_vaults`. Proof:
  `diff <(sed -n 60,73p obsidian-append-tool.ts) <(sed -n 41,54p obsidian-search-tool.ts)`
  is empty.
- The registry and query checks of graph-explore and search: `vault_shared::registry_and_query`.
  `diff <(sed -n 59,72p vault-graph-explore-tool.ts) <(sed -n 116,129p vault-search-tool.ts)`
  gives one line, the length test: `!rawQuery` against `rawQuery.length < MIN_QUERY_LEN`. The
  minimum and the refusal's text are the caller's.
- The two empty answers of search: `Notes::reply`.
  `diff <(sed -n 319,326p vault-search-tool.ts) <(sed -n 330,337p vault-search-tool.ts)` is
  empty; they differ in the first line.
- `resolve_untyped` (in `vault_status_tool.rs`) is what `registry.resolve` does with a `vaultId`
  that is not text; status and sync share it.

The spans the unit was given were dotnet-tools 612-629, obsidian-search 41-53 and vault-search
116-129 and 328-335; the line numbers above are those `diff` matched.

Nothing is left out. `vault-search-tool.ts`'s trailing type re-exports have no counterpart.

### Lower crates

No change. `sb-tools` gains the dev-dependencies `sb-net` and `sb-sqlite` (`Cargo.lock` follows).

### Test seams

None added. The clock is `sb_rt::date_now`, frozen in the tests by `sb_rt::use_virtual_time`.

### Where the port differs, by the lower crates' types

- `VaultDirectory::resolve`, `VaultRegistry::get`, `VaultQuery::focus_files` and `lang_filter`,
  `IVault::write_file`, `reindex_file`, `append_note` and `append_to_heading` take a `String` or
  `&str` path or id: a lone surrogate there reaches the vault as U+FFFD.
  `VaultNoteWriteResult::reindex_error` is a `String`, with the same effect on the text shown.
  The held-out draws put no lone surrogate in those places.
- The manifest is read as UTF-8 text and compared with the content's lossy form.
- The constructor tools (init, status, sync, both Obsidian) hold `sb_retrieval`'s
  `VaultRegistry`, as the original holds its class; the others take `ToolContext`'s
  `VaultDirectory`.

### Await points

`x` is `start(x()).await`. An `await x?.()` or a guarded call that makes no `await` when the
method is absent is `if_there`.

| Function | Original awaits, in order | Port, in order |
| --- | --- | --- |
| graph-explore `execute` | per vault: `vault.query`; `vault.readCanvas?.()` | the same two; the second takes its turn without the method too |
| init `execute` | `registry.createAndRegister` (root only); `init`; `vault.startWatch()` (if there) | the same three |
| search `execute` | `Promise.allSettled` | `all` |
| search, the mapped arrow | `v.query` | `query_one`: `query` |
| status `execute` | per vault: `v.stats()` | `stats` |
| sync `execute` | `v.sync()` | `sync` |
| write-note `execute` | per vault: `noteWriteRefusal`; then per vault: `writeFile` (if there); `reindexFile` (if there); `regenerateCanvas` (if there) | the same four; the last two in `refresh`, awaited in place |
| `noteWriteRefusal` | `readFile(...).catch` (manifest only) | `ready` read |
| obsidian-append `execute` | `appendToHeading` or `appendNote` (none if absent) | the same |
| obsidian-search `execute` | per vault: `searchObsidian` (none if absent); on failure `vault.query` | the same; the second in `fallback_lines`, awaited in place |

`vault_status`, `vault_not_found` and the other helpers are synchronous in both.

### Proof

- `fixtures/sb-tools/W6-TOOL2/vault/scenarios.json`: recorded calls of the eight tools over a
  real registry of fake vaults: the answer or what was thrown, every call of a vault and of the
  context's registry in order, warnings, registry ids and init states, the tree afterwards;
  names, descriptions and schemas. The log carries a mark for every turn of the microtask queue,
  so a missing or added `await` shows. Off where real files are read (`ticks: false`: creating a
  vault, the manifest).
- `heldout.json`: seeded random calls drawn after the port was written (seed 20261225; seeds 1,
  9, 77 and 4242 also replayed equal, not kept).
- Recorded with Node 26.15.0 on Linux. Both sides name the temporary folder by its real path.
  The cases with links need Unix.
- The unit's `ported-tests.txt`: every case by name, with those of `vault-search-lease.test.ts`. The
  obsidian-append API cases run a real `ObsidianVault` over a fake transport.

## W6-TOOL2: the independent check

Every original file of the unit was read beside its port, and the port was compared with the
original (Node 26.15.0) on the checker's own inputs. The recorders are in
`fixtures/sb-tools/W6-TOOL2/check/`; `tests/w6t2_check_replay.rs` replays what they record.
`SB_SEED` draws other inputs, and `SB_W6T2_CHECK=<file>` with `lines_replay` replays them.

### Inputs tried

| Recorder | What it draws | Committed | Compared with other seeds |
| --- | --- | --- | --- |
| `record-lines.ts` | command lines: protected and ordinary names written as quotes, escapes, brackets, classes, braces, ranges, extglobs, parameters, substitutions, line continuations; assignments, loops, `eval`, `read`, `declare`, `printf -v`, `shopt`; characters dropped, doubled and put in, half characters, lines past the 200 units a refusal shows. Several folders (one missing, one with links and a loop), environments, homes, glob budgets, cmd.exe quoting | 600 | 410,000 (seeds 11 to 15, 21, 31 to 34 and 41; the half characters from 21 on, the long lines in 41) |
| `record-played.ts` | sequences of `shell_exec`, `dotnet_build`, `dotnet_test`, and calls of the git tools, on a machine whose processes are played: reports in nested and linked folders, reports that are no text, spawns that throw, programs not there, signals, split characters, long output, long commands cut inside a character, workspaces under two names, 257 failed builds | 285 | 36,268 (seeds 4 to 7) |
| `record-vaults.ts` | vault and Obsidian calls: factory vaults, note paths that climb, turn or name a manifest, links, near misses of ids, failing collaborators | 90 | 20,000 (seeds 1 to 4) |
| the writers' three `record-heldout.ts` | their own draws | theirs | 60,900 shell and dotnet, 15,240 git and report, 4,800 vault |

Compared: the answer or the thrown error (name and message, for played cases also the code), the
arguments, folder and environment of every process, the calls of the collaborators in order
(vault calls with the turns of the microtask queue between them), the project's tree and the
temporary folder afterwards.

No generated command ran. `sensitiveCommandPaths` and `predicateExitCodes` start nothing;
`shell_exec` got a signal already aborted, and the replay asserts that nothing was spawned; the
played machine replaces `spawn`.

### What differed, and the repair

- `dotnet_build` and `dotnet_test`: the error thrown when a process cannot be started (`E2BIG`, a
  NUL in an argument), and by `dotnet_test` when the reports folder cannot be made (`ENOENT`), had
  lost its `code`. Both keep it now. Without the repair of the process error 6 cases
  of `played.json` fail, without that of the folder one ("no folder for the reports").

### Tests

- The writers' three lists (now one `ported-tests.txt`) were compared with the files they name: every case, and every
  row of every `it.each`, has its row and its function, and no function is ignored. Pairs with fewer
  assertions than the original were picked out by count. 36 of them, all of
  `shell-sensitive-paths.test.ts` and the tables of `shell-exec.test.ts` were read side by side:
  the rest of the assertions was in shared helpers and tables, and none was weaker. The other pairs
  were compared by count only.
- Three test files of the unit were in no list: `tests/vault/vault-search-tool.test.ts`,
  `vault-search-tool.scoping.test.ts` and `vault-tools.test.ts`. Their 22 cases are ported in
  `tests/w6t2_vault_tools_outer_test.rs` and listed. All passed without a change to the port.
- Two cases of `src/security/path-guard-credential-stores.test.ts` judge a shell command. W2-SEC1
  had left them for the unit of the shell scan, and that unit's lists did not name them. They are
  in `tests/w6t2_shell_credential_stores_test.rs`, listed, and passed as they are.
- `with_host` of the git tools is for tests only, and is now built only for them, like that of the
  shell and dotnet tools.

### Open

- Lone surrogates: a command handed to `shell_exec` keeps them, compared. Where the lower crates
  take text (a vault id, a vault path, an argument of a process) one becomes U+FFFD, as the
  writers' record says; the check draws none there but one `dotnet_test` filter.
- Command lines were compared on Linux; cmd.exe quoting through the `cmd` option only.
- Not ported here, as they drive the orchestrator or the delegation manager and only pass through
  these tools: `src/tests/integration/error-recovery.test.ts`,
  `src/tests/integration/file-build-flow.test.ts` and
  `src/agents/multi/delegation/delegation-run-deps.test.ts`. They belong to those units.

## Gates on the merged tree

Node 26.15.0 after `npm ci`.

- `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`: pass.
- `cargo test --workspace`: 4334 passed, 1 failed, 7 ignored. The failure was
  `sb-app`, `front_door`, `a_signal_sent_to_the_process_reaches_node` ("Text file busy"), a
  crate this unit does not change; that test file then passed 14 of 14 three times alone.
- `npx vitest run src/tests/provider-key-literals.test.ts`: 3 passed.

## Still to be run elsewhere

macOS (shell differences and the recordings), Windows, and the dotnet tools against a real .NET
SDK.

- End: Sat Dec 26 01:22:16 UTC 2026
