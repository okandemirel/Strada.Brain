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

Two scripts:

| script | start | steps |
|---|---|---|
| `chat` | a fresh home | one web message and its answer |
| `written` | a home the original wrote (one turn), copied for each side | one more message and its answer |

Both compare equal, quiet and with 40 busy processes on 4 cores, apart from what follows.

### Differences that stay (`tests/w10_cmp1/expected.rs`)

- Tables and indexes the port leaves out on purpose, each with its proof in the record of the unit
  that left it out: `solutions`, `error_patterns_fts` and `evolution_proposals` (W5-LRN1),
  `patterns` (W5-MEM1), `digest_state` (W4-REC1). On a home the original wrote, the tables are
  there already and nothing differs.
- The vector index is the exact one, not hnswlib's graph (W4-RET1): `hnsw.index` and
  `indexFormat` in `metadata.json`.
- `Preparing Strada build...`: the original is started without its launcher.

### What is compared less strictly, and why

- Log lines of detached work are compared strand by strand: the framework sync, the providers
  (as `w10_boot2_boot` does) and the re-embedding pass. Their order within the strand is
  compared, their place among the other lines is not. `Provider ready: ollama` is said again
  later in a run; those lines are in the provider strand too.
- The lines each vault writes while it indexes are compared only for being there.
- The progress note of a slow turn (a stream whose update starts with `Stage: `) is sent by the
  clock and is dropped from both sides.
- Two runs of the original alone differ in these same places (order of detached lines; the
  progress note and the ids numbered after it). That was checked by hand with the port's side
  replaced by the original, quiet and loaded; it is not a committed test.
- The driver takes a daemon to be at rest after 3 s without output or a provider request, and
  reads frames until 500 ms pass without one. These are fixed times, not a named state.

## Porting errors found and repaired (changes to lower crates are order only)

| unit | what differed | repair |
|---|---|---|
| W9 vault (`sb-retrieval`) | indexing never gave the loop a turn: the port answered only after it | `file_reindexer.rs`: a turn where the original awaits the file |
| W9 vault (`sb-retrieval`) | the vault's `mkdir` was no turn | `vault_lifecycle.rs` |
| W10-BOOT2 (`sb-app`) | the knowledge vault's `mkdir` was no turn | `core/bootstrap/compose/vaults.rs` |
| W6 framework (`sb-codeintel`) | the framework sync ran to its end without a turn, long before the original logs it | `framework_extractor_csharp.rs`, `framework_extractor_mcp.rs` |

The directory walks (`discovery.rs`, `self_vault.rs`) still await with microtasks where the
original awaits real file calls. `vault_discovery_test` counts those microtasks; they were left.

Changes to other tests:

- `w10_boot2_boot.rs`: in the failure run, `Framework sync failed for ...` belongs to the sync
  the teardown does not wait for, and is set aside with its other lines.
- `w10_env1_reads.rs`: `sb-app/src/index/mod.rs` is listed with its reason. This gate was
  already red on the base.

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

## Boot time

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

- Scripts: a goal with supervisor, a background task with cancel, a delegation, a campaign to
  delivery, a heartbeat tick with a trigger.
- The start home with a task, a campaign and an approval in flight, a pending question and a
  budget wait.
- Timers on an injected clock: none of budget wait, automatic resume, campaign revival, approval
  expiry, digest, update check, consolidation, rolling checkpoint, cron trigger is fired. It needs
  a hook in `sb-rt` and one in the original's driver.
- Slack, Discord and Telegram against local fakes.
- Recorded cases of the original under `fixtures/sb-app/W10-CMP1/`.
- The runs on macOS and Windows. The test does nothing on Windows.
