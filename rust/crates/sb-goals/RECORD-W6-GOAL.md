- Start: Sat Dec 26 06:39:31 UTC 2026

## Files and line counts

| Original | lines |
| --- | ---: |
| src/goals/decomposition-failure-archive.ts | 42 |
| src/goals/decomposition-usage.ts | 25 |
| src/goals/goal-decomposer.ts | 805 |
| src/goals/goal-feedback.ts | 188 |
| src/goals/goal-progress.ts | 74 |
| src/goals/goal-renderer.ts | 231 |
| src/goals/goal-resume.ts | 172 |
| src/goals/goal-storage.ts | 477 |
| src/goals/index.ts | 53 |
| src/supervisor/supervisor-types.ts | 228 |
| src/supervisor/supervisor-feedback.ts | 576 |
| src/tasks/checkpoint-replay.ts | 234 |
| src/tasks/command-detector.ts | 143 |
| src/tasks/message-bursting.ts | 49 |
| src/tasks/progress-signals.ts | 235 |
| src/visualization/mermaid-renderer.ts | 127 |
| total | 3659 |

| Port, rust/crates/sb-goals/src | lines |
| --- | ---: |
| goals/decompose/decomposer.rs | 393 |
| goals/decompose/llm_call.rs | 255 |
| goals/decompose/mod.rs | 6 |
| goals/decompose/prompt.rs | 95 |
| goals/decompose/prompt_text.rs | 62 |
| goals/decompose/reply.rs | 132 |
| goals/decompose/tree_builder.rs | 89 |
| goals/decomposition_failure_archive.rs | 86 |
| goals/decomposition_usage.rs | 8 |
| goals/goal_decomposer.rs | 6 |
| goals/goal_feedback.rs | 322 |
| goals/goal_progress.rs | 88 |
| goals/goal_renderer.rs | 246 |
| goals/goal_resume.rs | 170 |
| goals/goal_storage.rs | 515 |
| goals/goal_storage/sql.rs | 171 |
| goals/mod.rs | 9 |
| lib.rs | 7 |
| supervisor/mod.rs | 2 |
| supervisor/supervisor_feedback.rs | 772 |
| supervisor/supervisor_types.rs | 132 |
| tasks/checkpoint_replay.rs | 422 |
| tasks/command_detector.rs | 229 |
| tasks/message_bursting.rs | 81 |
| tasks/mod.rs | 4 |
| tasks/progress_signals.rs | 269 |
| text.rs | 123 |
| visualization/mermaid_renderer.rs | 185 |
| visualization/mod.rs | 1 |
| total | 4880 |

## Recorded and replayed

Recorders are in rust/fixtures/sb-goals/W6-GOAL (Node 26.15.0, `record.mjs`; `SB_SEED` draws held-out inputs).

| Fixture | cases | what is compared |
| --- | ---: | --- |
| pure.json | 2591 | rendered text, prompts, feedback, progress, resume, mermaid, commands, notices |
| pure-edges.json | 4991 | the same surface over odd numbers, cycles, halves of surrogate pairs at a cut, case folding and word edges |
| storage.json, storage-heldout.json | 75 each | each call's answer, then the whole goals.db: schema text, journal mode, every row with its type; one case reads a file the original wrote |
| decomposer.json, decomposer-heldout.json | 411, 111 | provider calls (prompts, options), log lines and billed usage in order, the tree or error |
| checkpoint.json, checkpoint-heldout.json | 600 each | each call on the manager and store with the microtask turn it happened in |

pure, storage and decomposer were also run with seeds 101, 202 and 303 without committing them: all equal.
The other direction of goals.db was run once by hand: the original opened the 75 files the port wrote;
74 read and passed `integrity_check`, the one that threw holds the scenario's deliberately broken row.

## Left out, with the proof

- `GoalStorage.saveTree` with `insertTree`/`insertNode`: `grep -rn "saveTree\b" src` outside tests finds only its definition. Their SQL is still prepared: over a table that misses a column it is what fails first.
- The decomposer's `contextWindow` and `remainingBudgetUsd`: nothing outside goal-decomposer.ts sets them for it (stage-supervisor.ts has a variable of the same name that the decomposer never receives).
- `buildSingleNodeTree` is not a function of its own: the tree-from-block builder takes the plan summary "Fallback single-step execution".
- goals/index.ts: a barrel, no counterpart.

## Differences that remain

- `GoalNode.review_status` is an enum of sb-contracts: a stored string outside it reads as absent and a later upsert writes "none"; the original keeps the string.
- A stored `depends_on` that is not an array of strings keeps only its strings, and a lone surrogate in one becomes U+FFFD.
- `detect_command` answers `Detection::ObjectMember` where the original's object lookup finds an inherited member.
- Replay holds live on the task manager (`ReplayTasks::replay_holds`), not in a WeakMap.
- The decomposer is given the health registry and the environment; the original reads the process's.
- A usage sink cannot throw here; in the original it can.
- An abort timer that falls due in the same millisecond as a reply may be served in the other order.
- `ParsedCommand` arguments are `String`: a lone surrogate becomes U+FFFD.
- `await import(...)` of a loaded module takes several microtask turns in Node (6 measured, 7 under tsx) and one here: two runs on one decomposer whose provider answers without any delay can interleave their calls and log lines in another order.
- A tree deeper than Node's stack fails with the same RangeError here at 4,000 levels; in Node the depth moves with the JIT (about 2,600 to over 6,000 measured).

## Lower crates

No product code changed. One entry added to the allowlist of sb-budget's billed-call tripwire
(`tests/billed_call_tripwire_test.rs`): `sb-goals/src/goals/decompose/llm_call.rs`, 1 call, as the original's
tripwire allows `goals/goal-decomposer.ts`.

## Await table

| function | turns of the queue it takes, in order |
| --- | --- |
| decompose_proactive | the provider-outage import; when cooling, the logger import; each call of the plan call (`start`); in the depth-2 loop, the logger import before each warning |
| call_llm_for_decomposition | per round: the backoff sleep when it is above 0, then `start(stream_or_chat_text)`; after a throw: the logger on a dropped stream, the fetch-with-retry import, the provider-outage import, one logger; then the unmeasured-usage, reply and failure loggers |
| decompose_reactive | one plan call |
| replayable_checkpoint | `start(load_latest)`, `start(clear)`, per round |
| replay_by_hand | `start(start_replay)`; detached: the carried result, then one turn each for then, catch and finally |
| observe_replay | `start` of the run inside its own ambient |
| restore_failed_replay | `start(load_latest)`, `start(save)`, `start(clear)` |
| forget_finished_checkpoints | each `clear_run` detached |

The store and the pure functions are synchronous.

## Test counterparts

rust/fixtures/sb-goals/W6-GOAL/ported-tests.txt has one row per case. Rows per file (it.each expanded):

| test file | rows |
| --- | ---: |
| src/goals/decomposition-failure-archive.test.ts | 3 |
| src/goals/gate-askers.test.ts | 4 |
| src/goals/goal-decomposer-node-cap.test.ts | 9 |
| src/goals/goal-decomposer-usage.test.ts | 12 |
| src/goals/goal-decomposer.test.ts | 32 |
| src/goals/decomposer-game-rules.test.ts | 22 |
| src/goals/goal-feedback.test.ts | 3 |
| src/goals/goal-progress.test.ts | 12 |
| src/goals/goal-renderer.test.ts | 14 |
| src/goals/goal-resume.test.ts | 14 |
| src/goals/goal-storage.test.ts | 19 |
| supervisor-types.test.ts | 4 |
| supervisor-feedback.test.ts | 47 |
| src/tasks/checkpoint-replay.test.ts | 27 |
| src/tasks/command-detector.test.ts | 93 |

Rows without a Rust counterpart:

- Dropped: the `saveTree()` case of goal-storage (only its own tests call `saveTree`).
- Cannot close until W10: the game-rules case on what bootstrap supplies.
- Cannot close until W8: nine checkpoint-replay rows that turn on the command handler (`parseRecoveryIntent`, routing a command or a sentence). The "No pending checkpoint" reply, and which blocked task `/retry` picks, are also open until W8: the test stands in for the handler there.

## Independent review

One checker on another model, with inputs of its own: about 6,600 text cases and 289 store scenarios per seed, 23 failure-archive writes, about 2,900 decomposer runs, 2,400 checkpoint-replay scripts, and a read of every file in scope. Three defects, each repaired with a test that failed before:

1. `render_progress_bar`: the count named in the error, and the message for an over-long bar.
2. `GoalStorage::initialize` did not prepare `insertTree` and `insertNode`, so a table that misses a column failed later with other text. This departs from the W6-06 leave-out: the two statements are prepared again, `saveTree` stays out.
3. An empty `HOME` fell back to the password file.

It also removed the value lists of `supervisor_types.rs` that only a test read, and decided the test drops above.
It did not test a locked database.

## Gates

Merged origin/feat/rust-port at 0e4b1f7e1. The workspace runs with `CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0` (the debug build does not fit the session's disk), with fake `claude`, `codex` and `gh` first on PATH.

| command | result |
| --- | --- |
| `cargo fmt --all --check` | exit 0 |
| `cargo clippy --workspace --all-targets -- -D warnings` | exit 0 |
| `cargo test -q --workspace --no-fail-fast` | exit 0: 11179 passed, 0 failed, 12 ignored |
| `npx vitest run src/tests/provider-key-literals.test.ts` | 3 passed |

## Not done

- No run on macOS.
- The Rust-written goals.db was read by the original once by hand, not by a test.
- The W8 and W10 rows above.
- End: Sat Dec 26 08:53:57 UTC 2026
