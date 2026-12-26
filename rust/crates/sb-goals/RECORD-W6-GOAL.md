- Start: Sat Dec 26 06:39:31 UTC 2026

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
- `ParsedCommand` arguments are `String`: a lone surrogate becomes U+FFFD.
- `await import(...)` of a loaded module takes several microtask turns in Node (6 measured, 7 under tsx) and one here: two runs on one decomposer whose provider answers without any delay can interleave their calls and log lines in another order.
- A tree deeper than Node's stack fails with the same RangeError here at 4,000 levels; in Node the depth moves with the JIT (about 2,600 to over 6,000 measured).

## Lower crates

No product code changed. One entry added to the allowlist of sb-budget's billed-call tripwire
(`tests/billed_call_tripwire_test.rs`): `sb-goals/src/goals/decompose/llm_call.rs`, 1 call, as the original's
tripwire allows `goals/goal-decomposer.ts`.
