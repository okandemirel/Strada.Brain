# W6-TOOL2: the independent check

Every original file of the unit was read beside its port, and the port was compared with the
original (Node 26.15.0) on the checker's own inputs. The recorders are in
`fixtures/sb-tools/W6-TOOL2/check/`; `tests/w6t2_check_replay.rs` replays what they record.
`SB_SEED` draws other inputs, and `SB_W6T2_CHECK=<file>` with `lines_replay` replays them.

## Inputs tried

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

## What differed, and the repair

- `dotnet_build` and `dotnet_test`: the error thrown when a process cannot be started (`E2BIG`, a
  NUL in an argument), and by `dotnet_test` when the reports folder cannot be made (`ENOENT`), had
  lost its `code`. Both keep it now. Without the repair of the process error 6 cases
  of `played.json` fail, without that of the folder one ("no folder for the reports").

## Tests

- The three `ported-tests.txt` lists were compared with the files they name: every case, and every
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

## Open

- Lone surrogates: a command handed to `shell_exec` keeps them, compared. Where the lower crates
  take text (a vault id, a vault path, an argument of a process) one becomes U+FFFD, as the
  writers' record says; the check draws none there but one `dotnet_test` filter.
- Command lines were compared on Linux; cmd.exe quoting through the `cmd` option only.
- Not ported here, as they drive the orchestrator or the delegation manager and only pass through
  these tools: `src/tests/integration/error-recovery.test.ts`,
  `src/tests/integration/file-build-flow.test.ts` and
  `src/agents/multi/delegation/delegation-run-deps.test.ts`. They belong to those units.
