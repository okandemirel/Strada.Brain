# W6-TOOL1: file, search and document tools

- Start: Fri Dec 25 14:11:04 UTC 2026

## Files and lines

| Original, src/agents/tools | lines | Port, src/agents/tools | lines |
| --- | ---: | --- | ---: |
| ask-user.ts | 110 | ask_user.rs | 142 |
| show-plan.ts | 64 | show_plan.rs | 83 |
| code-quality.ts | 133 | code_quality.rs | 166 |
| code-search.ts | 131 | code_search.rs | 189 |
| code-search-paths.ts | 46 | code_search_paths.rs | 112 |
| search.ts | 429 | search.rs | 532 |
| regex-line-matcher.ts | 158 | regex_line_matcher.rs | 175 |
| nearby-names.ts | 84 | nearby_names.rs | 96 |
| document-text.ts | 355 | document_text.rs | 467 |
| docx-text.ts | 132 | docx_text.rs | 199 |
| file-read.ts | 468 | file_read.rs | 544 |
| file-write.ts | 193 | file_write.rs | 249 |
| file-edit.ts | 216 | file_edit.rs | 366 |
| file-manage.ts | 466 | file_manage.rs | 578 |
| git-internals-guard.ts | 51 | git_internals_guard.rs | 54 |
| rag-index.ts | 176 | rag_index.rs | 201 |
| memory-search.ts | 123 | memory_search.rs | 193 |

Shared by the port: `js.rs` (the JavaScript coercions and the text results), `fsx.rs`
(`node:fs` calls with Node's error texts), `zlib.rs` (`node:zlib`'s two decompressions and their
error texts), `error.rs`. In all 4779 lines under `src/` and 7502 under `tests/`.

## Left out

- [W6-01] `utils/diff-formatter.ts` whole and `utils/diff-generator.ts` but its three type
  declarations. Proof: `grep -rnE "diff-formatter|diff-generator" src scripts` outside the files
  themselves and their tests gives a README and two `import type` lines (`security/dm-policy.ts`
  and its test).
- [W6-09a] `resetVaultFileReadStats` (`file-read.ts` 43-48). Proof:
  `grep -rnw resetVaultFileReadStats src scripts` gives the definition only. The two
  `tests/vault` files that call it are ported by what the counters rose by.
- `openFileInsideRoot` and `writeFileInsideRoot` are in `sb-security`.

## Changes outside the crate

- `sb-js` `jsre`: `set_thread_interrupt(flag)`. A match on a thread that set one stops when the
  flag is raised; the matcher reads it every 4096 steps. A thread that sets none behaves as
  before. It is how a runaway `grep_search` pattern is stopped, where the original terminates the
  worker.
- `sb-contracts` `IVault::reindex_file`: the optional `reindexFile`, `None` by default. A vault
  unit has to override it, or a stale file is never reindexed.
- Dependencies of the new crate: `libz-rs-sys` (`node:zlib`; `zlib.rs` calls it through
  `unsafe`), `stacker` (the recursive file count), `libc` on Unix; `Cargo.lock` follows.

## Test seams, not in the product build (`test-hooks`)

`set_safety_check_failure` (the asset-reference check throws), `set_file_id` (`stat` answers
chosen device and file numbers), `set_before_edit` (a step between `file_edit`'s path checks and
its read).

## Where the port differs, by the lower crates' types

- `ConfirmationRequest.details` is text. `ask_user` given an array as `context` hands the channel
  the array's printed form, where the original hands it the array.
- `SearchOptions.kinds` and `BaseRetrievalOptions.types` hold text. A `kind` of `code_search`, or a
  `type` of `memory_search`, that is not text is passed on as a name nothing has, where the
  original passes the value itself. Both only look for it among names, so neither finds any.
- `grep_search`'s two-second deadline bounds another regex engine. A pattern that runs past it in
  Node can finish inside it here, and the answer is then the match result, not the timeout text.
- `rag_index` of a whole project always says "(n changed)": `IndexingStats.changed_files` is a
  number. The original leaves it out for a pipeline that returns none, which its own type does
  not allow. The recorded pipeline returns one.

## Proof

- `fixtures/sb-tools/W6-TOOL1/scenarios.json` (and `.linux.json`, for a disk that tells `a` from
  `A`): recorded calls of every tool with the text it answered, what it asked of its
  collaborators, in order, and the project tree afterwards; names, descriptions and schemas.
  `heldout.json`: seeded random calls drawn after the port was written.
- Recorded with Node 26.15.0, `glob` pinned to one thread (its order is the order threads finish
  in).
- `ported-tests.txt`: every case of the unit's test files by name.
- The independent check replayed about 22,000 further calls of its own, not committed, and its
  four repairs have cases or tests.
- The recordings are equal on ext4 and tmpfs.
- Limits: the held-out and case-telling-disk replays are Linux only; code of units not ported
  yet (RAG pipeline, AgentDB, project vault, lease manager) is stood in; two
  `framework-manifest-lines` cases are left for the lease manager; cases that lock a folder with
  chmod return early under root, as the original's do (run once as an unprivileged user).
- Not run: Windows paths and macOS case-insensitive names.

## Await points

`ready(..)` stands where the original awaits a `node:fs` or library promise; `start(..).await`
where it awaits an `async` function.

| Function | Original awaits, in order | Port |
| --- | --- | --- |
| AskUserTool.execute | channel.requestConfirmation | same |
| ShowPlanTool.execute | none | none |
| CodeQualityTool.execute | none (returns a promise) | the two modes, started |
| analyzeFileMode | validatePath; readFile | same |
| analyzeProjectMode | analyzeProject | same |
| CodeSearchTool.execute | rag.search | same |
| ragPipelineForRun search | target.search | same |
| globInsideProject | glob | same |
| GlobSearchTool.execute | globInsideProject | same |
| GrepSearchTool.execute | globInsideProject; per file validatePath, stat, readFile, matcher.match; matcher.close | same |
| ListDirectoryTool.execute | validatePath; readdir; per file stat; nearbyNames | same |
| WorkerLineMatcher.match | the worker's start; its answer or the deadline | same |
| WorkerLineMatcher.close | worker.terminate | same |
| nearbyNames | readdir | same |
| sameNameElsewhere | readdir per folder | same |
| FileReadTool.execute | validatePath; realpath, readAuthorizedFile; missHelp; vaultFileRead; stat; readFile; missHelp | same |
| vaultFileRead | stat; findSymbolsByName; readFile | same |
| scheduleReindexIfStale, scheduleReindex | not awaited (`void`) | detached |
| readAuthorizedFile | stat; readFile | same |
| missHelp | sameNameElsewhere; nearbyNames | same |
| FileWriteTool.execute | validatePath; isGitInternalsPath; manifestWriteRefusal; pathExists; mkdir; writeFileInsideRoot; writeFileInsideRoot (.meta); indexRunFileChanges; sameNameElsewhere | same |
| pathExists | stat | same |
| FileEditTool.execute | validatePath; isGitInternalsPath; lockPathForEdit; readFile; manifestWriteRefusal; writeFileInsideRoot; indexRunFileChanges | same |
| lockPathForEdit | the previous edit | same |
| toProjectRelative | realpath | same |
| FileDeleteTool.execute | validatePath; isGitInternalsPath; manifestWriteRefusal; toProjectRelative; checkSafeToDelete; unlink; unlink (.meta); indexRunFileChanges | same |
| FileRenameTool.execute | validatePath twice; isGitInternalsPath twice; stat twice; manifestWriteRefusal; (readFile, manifestWriteRefusal); mkdir; realpath twice together; rename; rename (.meta); indexRunFileChanges | same |
| FileDeleteDirectoryTool.execute | validatePath; toProjectRelative; isGitInternalsPath; stat; countFiles; rm; indexRunFileChanges | same |
| countFiles | readdir; countFiles per folder | same |
| canonical | realpath per parent | same |
| isGitInternalsPath | canonical twice | same |
| RAGIndexTool.execute, indexSingleFile, indexProject | validatePath; readFile; rag.indexFile; rag.indexProject | same |
| MemorySearchTool.execute | memory.retrieve | same |

- End: Fri Dec 25 15:41:01 UTC 2026
