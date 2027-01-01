# Port record: W10-CMP1 (shadow run of both daemons)

- Start: Fri Jan  1 00:36:58 UTC 2027

**The unit is not complete.** What is listed under "Not done" is still to do, so this record has
no End line.

## What there is

Both daemons run in turn on the same invented home, project and install, with a provider sink,
a cleared environment and the fakes `claude`, `codex`, `gh`, `npm`, `dotnet` and `git` first on
`PATH`. The original runs `src/index.ts`, the port runs the test binary, which then is the
daemon (`sb_app::index::run`).

Clock and ids are **not pinned**. Timestamps, ids, pids and durations are replaced by named
rules (`tests/w10_cmp1/normal.rs`, `RULES`) before the two are compared. The comparison runs the
original live; no recording of it is committed.

Compared: exit, web frames, provider requests, database definitions and rows, files written, the
log lines of standard output and of `strada-brain.log`.

Five scripts (`tests/w10_cmp1_shadow.rs`):

| script | start | steps |
|---|---|---|
| `chat` | a fresh home | one web message and its answer |
| `written` | a home the original wrote (one turn), copied for each side | one more message and its answer |
| `project` | a fresh home, a 400-file project with Strada.Core | one message and its answer |
| `cancel` | a fresh home | a message whose answer the provider holds, `/cancel`, the late answer |
| `delegation` | a fresh home, multi-agent and delegation on | one message; the model calls `delegate_analysis` (refused once while planning) and gets its answer |

All five compare equal apart from what follows, quiet and (three runs in a row) with 40 busy
processes on 4 cores. Of `delegation`'s progress notes only the first is compared: a second one is due by the clock.
A delegate's own memory differs by the same two omissions as the daemon's (W5-MEM1, W4-RET1).
Where a run writes a note of what it did into the knowledge vault, the note's name and content
hashes, chunk ids and text-index segments hang on random ids and are masked; the text itself is
compared. `project` sends its message only after the three vaults are indexed and the
framework's section has been trimmed into the prompt: before that wait it failed 2 of 2 loaded
runs, the original having composed its first prompt before its sync ended. A port given as bare
digits is masked only where no hexadecimal digit stands beside it (a token hash held the web
port's digits once). The first answer of a run is held for 3 s, so
both sides send the progress note once (it is compared); a second note within the 4 s throttle
would differ, and has not been seen.

### Differences that stay (`tests/w10_cmp1/expected.rs`)

- Tables and indexes the port leaves out on purpose, each with its proof in the record of the unit
  that left it out: `solutions`, `error_patterns_fts` and `evolution_proposals` (W5-LRN1),
  `patterns` (W5-MEM1), `digest_state` (W4-REC1). On a home the original wrote, the tables are
  there already and nothing differs.
- The vector index is the exact one, not hnswlib's graph (W4-RET1): `hnsw.index` and
  `indexFormat` in `metadata.json`.
- `Preparing Strada build...`: the original is started without its launcher.
- `quantizedVectors` is not in the port's `metadata.json` (W4-05).

An expected entry excuses exactly one line. `tests/w10_cmp1/rules.rs` checks the comparison
itself: request headers and cut-short requests, binary files whole, row text after a NUL, two
files whose normalised names repeat, times in another form, the last newline.

### What is compared less strictly, and why

- Log lines of detached work are compared strand by strand: the framework sync, the providers
  (as `w10_boot2_boot` does) and the re-embedding pass. Their order within the strand is
  compared, their place among the other lines is not. `Provider ready: ollama` is said again
  later in a run; those lines are in the provider strand too.
- The lines each vault writes while it indexes are compared only for being there.
- Table rows are compared sorted: the order of insertion is not checked.
- Two runs of the original alone differ in these same places (order of detached lines; the
  progress note). That was checked by hand with the port's side
  replaced by the original, quiet and loaded; it is not a committed test.
- The driver takes a daemon to be at rest after 3 s without output or a provider request, and
  reads frames until 500 ms pass without one. These are fixed times, not a named state.

## Porting errors found and repaired

| unit | what differed | repair |
|---|---|---|
| W9 vault (`sb-retrieval`) | indexing never gave the loop a turn: the port answered only after it | `file_reindexer.rs`: a turn where the original awaits the file |
| W9 vault (`sb-retrieval`) | the vault's `mkdir` was no turn | `vault_lifecycle.rs` |
| W10-BOOT2 (`sb-app`) | the knowledge vault's `mkdir` was no turn | `core/bootstrap/compose/vaults.rs` |
| W6 framework (`sb-codeintel`) | the framework sync ran to its end without a turn, long before the original logs it | `framework_extractor_csharp.rs`, `framework_extractor_mcp.rs` |
| W10-WEB2 monitor (`sb-web`), with `sb-contracts`, `sb-agent`, `sb-engine`, `sb-tasks` | half a surrogate pair in a request became U+FFFD in `monitor:dag_init` | the request text is a `JsString` up to the card (`sb-contracts/src/traits.rs`); tests of those crates take the new type |

Found and **not repaired**:

- W6 framework / W9 vault: on a small Strada project the original logs `Framework knowledge
  section trimmed to fit the prompt budget` twice, the port once (3 of 3 runs; two runs of the
  original agree). The port's vault index ends before its framework sync does, so the prompt is
  not built again at the first turn. The 400-file script does not meet this race.
- The port's `async init complete` lines come after the boot's log lines, the original's among
  them. Not reported by the comparison (see below).

The directory walks (`discovery.rs`, `self_vault.rs`) still await with microtasks where the
original awaits real file calls. `vault_discovery_test` counts those microtasks; they were left.

Changes to other tests:

- `w10_boot2_boot.rs`: in the failure run, `Framework sync failed for ...` is set aside with
  the sync's other lines. The original's teardown waits about 0.9 s for a generic vault that
  indexes the whole checkout, and its sync ends in that time; the port's teardown is shorter, so
  the sync finds its store closed. The code that logs the line is the same on both sides.

Test and harness code added to `sb-replay`: `shadow/live.rs` (drive a running daemon, snapshot
and restore; `drive_here` takes a `Crash`, for W10-BACK1), `shadow/ws.rs`, `Sink::peek`, a
loopback allowance in `node/fence.mjs` and `node/shadow.mjs`.

## Await points

No `async fn` was added. Added turns (`set_immediate().await`):

- `file_reindexer`: after the file's information, after its text.
- `vault_lifecycle::prepare`: after the directory is made.
- `register_knowledge`: after the directory is made (in place of one `yield_now`).
- `CSharpExtractor::extract`, `McpExtractor::extract`: after `real_path`, after the glob, after
  each file is read.

## Checker

Held-out scripts (not committed): hostile text, 31 malformed web frames, 37 commands, two chats
taking turns, slow answers, small and 400-file Strada projects, a daemon with and without
triggers. Equal, or differing only as two runs of the original do, except: the surrogate half
(repaired), the small project (above), two warnings only the original logs for `canvas:save` and
`code:accept_diff` (W10-11 leaves them out). With triggers that fire, both did the same work but
the firing fell differently against the 10 s tick and the original made one more reasoning
request.

## Gates

The changes to `tests/w10_cmp1*` made after these runs were checked with the shadow test and
`cargo clippy -p sb-app --all-targets` only.

On the merge of `feat/rust-next` at `3b1d454f`: `cargo fmt --check` and `cargo clippy
--all-targets -- -D warnings` pass; `ci/shard.py` parts 0, 2, 3 pass, part 1 fails only in
`xtask --test fix_guarded_rewrite_test` (3 tests, git older than 2.44, as `src/tests/fix-guarded.test.ts`
3 of 20); `src/tests/provider-key-literals.test.ts` passes.

## Boot time

Measured before the merge and before the checker's repair (code of `542d5916`).

`fixtures/sb-app/W10-CMP1/boot-time.mjs`, release build, binary inside a clean copy of the
install, 4 cores, three runs each. `history`: a home the original wrote with three turns.
"Slowest /health" is the longest answer of `/health` asked every 50 ms, from the port opening to
20 s after the first answer; it stands for the late 50 ms timer.

| home | side | port answers | first answer | slowest /health |
|---|---|---|---|---|
| empty | Node | 1.14-1.23 s | 1.69-1.80 s | 391-440 ms |
| empty | Rust | 0.21-0.23 s | 0.72-0.74 s | 382-1281 ms |
| vault | Node | 1.10-1.16 s | 1.67-1.75 s | 712-753 ms |
| vault | Rust | 0.25-0.27 s | 0.97-1.03 s | 622-641 ms |
| history | Node | 1.06-1.14 s | 1.61-1.69 s | 341-466 ms |
| history | Rust | 0.20-0.21 s | 0.71-0.72 s | 415-461 ms |

Whole index (`SB_BOOT_INDEX=1`, one run each):

| home | side | index built | slowest /health |
|---|---|---|---|
| vault | Node | 191.3 s | 2.33 s |
| vault | Rust | 186.1 s | 2.38 s |
| empty | Node | 278.1 s | 3.23 s |
| empty | Rust | 307.7 s | 3.82 s |

The first table's rows were measured after the last change to the code; of the second, the
`empty` rows were, the `vault` rows were measured before the `mkdir` and framework turns.

- Before the reindexer repair the Rust port answered after 2.04 s (Node 1.26 s).
- Open: on an empty home a Rust run can have a `/health` answer of about 1.2 s in the first 20 s,
  three times Node's. It was seen while the indexer was at very large test files. Over the whole
  index the ratio is 1.18. The cause inside the file's processing was not profiled, and it is
  **not repaired**.
- The 210 s of the task was a debug build.
- The binary takes its install from where it lies: run from `rust/target/release` it indexes the
  whole repository, build folder included.

## Not done

- The two items under "not repaired", and the `/health` answer under "Boot time".
- Scripts: a goal with supervisor, a campaign to delivery, a heartbeat tick with a trigger.
- The start home with a task, a campaign and an approval in flight, a pending question and a
  budget wait.
- Timers on an injected clock: none of budget wait, automatic resume, campaign revival, approval
  expiry, digest, update check, consolidation, rolling checkpoint, cron trigger is fired. It needs
  a hook in `sb-rt` and one in the original's driver.
- Slack, Discord and Telegram against local fakes.
- Recorded cases of the original under `fixtures/sb-app/W10-CMP1/`.
- The runs on macOS and Windows. The test does nothing on Windows.
