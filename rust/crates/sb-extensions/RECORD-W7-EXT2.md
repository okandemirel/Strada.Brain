# W7-EXT2 port record: the bundled skills and create_skill

- Start: Fri Dec 25 18:08:43 UTC 2026

## Files and line counts

| Original | lines | Port (rust/crates/sb-extensions) | lines |
| --- | ---: | --- | ---: |
| src/skills/bundled/file-utils/index.ts | 310 | src/skills/bundled/file_utils.rs | 432 |
| src/skills/bundled/github-utils/index.ts | 210 | src/skills/bundled/github_utils.rs | 380 |
| src/skills/bundled/hello-world/index.ts | 32 | src/skills/bundled/hello_world.rs | 39 |
| src/skills/bundled/json-utils/index.ts | 365 | src/skills/bundled/json_utils.rs | 528 |
| src/skills/bundled/system-info/index.ts | 152 | src/skills/bundled/system_info.rs, system_info/machine.rs | 228 + 362 |
| src/skills/bundled/unity-helpers/index.ts | 103 | src/skills/bundled/unity_helpers.rs | 141 |
| src/skills/bundled/web-search/index.ts | 254 | src/skills/bundled/web_search.rs | 362 |
| src/agents/tools/dynamic/create-skill.ts | 239 | src/agents/tools/dynamic/create_skill.rs | 365 |
| src/agents/tools/dynamic/types.ts | 31 | src/agents/tools/dynamic/types.rs | 25 |
| the seven SKILL.md | 64 | bundled/<name>/SKILL.md (byte copies, checked by a test) | 64 |

Shared by the skills: src/skills/bundled/common.rs (99) and mod.rs (11). The port is longer than
the original: node:os (machine.rs) is read directly, the inherited members of a JavaScript object
that json_query reaches are spelled out, and each collaborator is a named type.

## Left out

Nothing: every function, tool, constant and branch of the listed files has a counterpart.

## Changes outside the unit's files

- sb-js (additive): `json::parse_js_worded` in src/json/parse.rs and mod.rs. It is `parse` with the
  message as a JsString, so that a quoted lone surrogate reaches the reply as it does in the
  original. Test: crates/sb-js/tests/json_worded.rs.
- sb-extensions: `async-trait` moved from dev-dependencies to dependencies; `pub mod agents;` in
  lib.rs; `pub mod bundled;` in skills/mod.rs.
- After the independent check: sb-js `inspect_js` (`inspect_str` now goes through it); sb-proc
  `host::refused_argument` (its private `no_nul` and `invalid_value` take the value through the
  same type); sb-log `node_fs::make_dirs_async`. What existing callers get is unchanged. The last has a twin in sb-workspace's fsx.rs, left as it is
  because it is another unit's file.

## Collaborators passed in

What the original imports, and tests mock, is a value here:

| original | port |
| --- | --- |
| execFileNoThrow | `github_utils::ExecFile`; on a machine `exec_on(host)` |
| node:os | `system_info::Machine`; on a machine `SystemMachine` (Linux, macOS) |
| undici Agent and fetch, DNS | `web_search::WebWorld`: PinnedTransport, ResponseReading, BodyReader, resolver |
| global fetch | `web_search::PlainFetch`, `PlainResponse` |
| process.env, the trust store | `skills::World`, given to `CreateSkillTool::new` |

The crate is not wired into the binary. No skill has an entry file the Rust loader could import:
a later unit's ToolModuleImporter has to hand out each module's `tools(..)` for bundled/<name>.

## Await points

`await f()` of an async function is `start(f()).await`; an fs/promises call is `ready(..)`; an
async function that returns another's promise takes two yields after it.

| Function | original, in order | port, in order |
| --- | --- | --- |
| findFilesWithSizes | walk (for await), lstat | files.next, ready(symlink_metadata) |
| collectSearchableText | walk, readRegularFile | files.next, start(read_regular_file) |
| file_stats | resolveProjectPath, readRegularFile | the same two |
| file_find_large | resolveProjectPath, findFilesWithSizes | the same two |
| file_line_search | resolveProjectPath, collectSearchableText, searchLinesInWorker | the same three |
| findFilesByExtension | walk | files.next |
| listFilesByExtension | resolveProjectPath, findFilesByExtension | the same two |
| unity tools (execute) | return listFilesByExtension | start, then two yields |
| runGh | execFileNoThrow | the same one |
| gh tools (execute) | return runGh | start, then two yields |
| system_uptime, system_network | none | none |
| system_resources | execFileNoThrow | the same one |
| json_format, json_query, json_diff, hello | none | none |
| readBodyCapped | reader.read (each), reader.cancel | the same |
| web_fetch_url | fetchWithPolicy, then discardBody or readBodyCapped, then dispose | the same |
| web_search | fetch, response.text | the same two |
| create_skill | access, mkdir, writeFile, approveWorkspaceSkillInjection, onSkillCreated | the same five |

## Recorded and replayed

rust/fixtures/sb-extensions/W7-EXT2: world.ts (the fake gh and df, a mocked node:os, a scripted
undici, fetch and DNS; no network), inputs.ts (seeded inputs), record.ts. Node 26.15.0.

- cases.json: 1883 cases, all equal.
- heldout.json: 1620 cases of another seed (SB_SEED=20261225), recorded after the port was written,
  all equal.
- checker.json: 2075 cases of the independent check (checker.ts), written against the original.

Compared: content, isError or what was thrown, the trace of network calls, the arguments of each
run of the fake gh and df, the calls of onSkillCreated, and the files create_skill leaves. The
blocks of file_line_search are compared sorted: their order is the order the file system lists.
Cases with a time limit run on virtual time.

Found by replay and repaired: gh and df inherited the operating system's environment instead of
process.env; the text of a JSON error lost a lone surrogate.

Found by the independent check and repaired, with tests except for the macOS line at the end:

- a refused regular expression and a refused gh argument quoted U+FFFD for a lone surrogate;
- system_network listed interfaces whose names are numbers in the system's order;
- create_skill worded a failed mkdir as the synchronous call does, and a path with a NUL in it
  as an unknown system error;
- SystemMachine: load averages and uptime come from /proc as they stand there; CPUs and memory
  that cannot be read are an empty list and the kernel's own count, not errors; an
  IPv4-compatible IPv6 address ends in its IPv4 part; the wording of a refused
  networkInterfaces; on macOS free memory counts the speculative pages (type-checked only).

A url with a lone surrogate reaches the transport with U+FFFD in its place, which is what undici
makes of it before it sends; checker.ts leaves that input out.

Every `it` of the seven test files is listed in ported-tests.txt (155 rows). One differs in its
input: "handles null interface values gracefully" gives an interface an empty list, because
`Machine` cannot say null (os.networkInterfaces gives no such value).

## System-dependent results

- tests/system_machine_test.rs compares SystemMachine with `node` on the machine the test runs on.
  Run on Linux only; on macOS machine.rs was type-checked (`cargo check --target
  aarch64-apple-darwin` of the file with stand-ins for its two types), not run.
- The two file_utils cases about unreadable files return early where the user can read them anyway
  (root), as the original's skip does. Run once as a non-root user (setpriv): both passed in full.

## Not proven

- Nothing was run on macOS. machine.rs, the free-memory line of the check included, was
  type-checked for it only, and system_machine_test.rs has not run there.
- CPU model names on ARM Linux: machine.rs reads only "model name" of /proc/cpuinfo, and whether
  Node names them from "CPU part" there is unverified. system_machine_test may differ on ARM.
- json_format of JSON nested some thousands of levels: the port's limit is a fixed depth, the
  original's is what its stack holds.

- End: Fri Dec 25 19:38:06 UTC 2026
