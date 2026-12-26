# F3-DIFF: differences between port and original

- Start: Sat Dec 26 14:13:48 UTC 2026

Base: `feat/rust-next` at c8db7d7b, last merged at c13b8a09. Recorded under Node 26.15.0.

## 1. Tool calls without `id`, arguments that are no object: open on the base, repaired

Recorded first: `rust/fixtures/sb-providers/F3-DIFF/record.ts` (688 cases, 15 client kinds: each
sends fixed odd histories, reads odd replies whole and streamed, and sends what it read back).
`sb-providers/tests/f3_diff_tool_calls.rs` compares the request bytes, the calls read and the
errors; it cannot compile against the old type, and the old type wrote `"id":""`.

The recordings showed that a `null` or numeric `id` is sent back as it is and that a missing
`input` is left out, so both fields are a `sb_js` value and `Value::Undefined` says "not there":

- `ToolCall.id`, `ToolCall.input`, `ToolResult.tool_call_id`, `MessageContent::ToolUse.{id,input}`,
  `MessageContent::ToolResult.tool_use_id`. `Value::default()` is `null`, not absent.
- sb-providers: replies are read as they are (no `_rawArguments` for Claude and Ollama, no
  text made of an id); `JSON.parse` of arguments that are no text reads `String(arguments)`;
  `toClaudeToolId` and `toMistralToolId` leave an id that already reads as legal and throw
  Node's TypeError for another value that is no text (`adapt_messages` returns a `Result`).
- sb-records, sb-session: stored and session messages keep the values.
- sb-kernel: `phase_write_refusal_result` and `PhaseCallSplit::refusal` take `&Value`.
- sb-turn (only what the type forced): `model_facing_result` takes `&Value`; the step, log,
  trace and tracker calls read the arguments through `input_fields`.
- sb-verify, sb-devtools: the one constructor and the one stringify each.

Tests changed because they stated the old difference: `contract_inputs` in
`w3_prv2_wire.rs` (which turned recorded inputs into `_rawArguments`) is gone; the recorded
values are now compared as they are.

Left: where the original reads a member of an `input` that is `null` or absent inside the engine
(planner, verification, conformance) it throws; the port reads no member (`input_fields`), and
those collaborators stringify `{}` for another non-object. That is the engine's typed interface
(`&Object`), not what is sent. A call without a `name` is still sent with `"name":""`.

After the base was merged again: the engine code that had arrived with it (`orchestrator_loop_shared`,
loop recovery's delegation) was adapted the same way, and `OriginalToolCall.input` is a value too, so the
consensus review shows the reviewer any arguments as the original does, and fails as it does when there
are none. Guard: `sb-kernel/tests/f3_diff_consensus.rs` (9 cases, `fixtures/sb-kernel/F3-DIFF/record.ts`).

## 2. `log10` of the provider scoring: open on the base, repaired

The two were not equal: of about 50 million inputs 34005 differed; against Node on 3,490,847 inputs
`sb_js::log10` differed on none and the provider's own on 1747 (4591, 5268, 5427, 5888 among them), which
moved scores for windows such as 21298 and 44000. The provider's function is removed and
`normalize_context_window` uses `sb_js::log10`.
Guard: `sb-providers/tests/f3_diff_context_score.rs` (30 cases, `fixtures/sb-providers/F3-DIFF/record-score.ts`);
it failed before the change.

## 3. Trajectory retriever against the real store: tests added, no difference found

RECORD-W4-RET2.md names no trajectory retriever and `sb-retrieval` holds none. Two exist: the replay
retriever of `sb-learning`, whose tests already use the real `LearningStorage`, and the phase-signal
retriever of `sb-kernel` (RECORD-W5-KRN2.md), whose tests use a stand-in. The new test is for the second,
in `sb-session`, the crate below `sb-turn` that sees both `sb-kernel` and `sb-learning`. No product code
implements `ReplayStorage` for `LearningStorage` yet (the unit that wires the router has to); the test
does it with a wrapper. The port's signal has no `successCount` / `failureCount` (nothing in `src` reads
them), so they are not compared.
Test: `sb-session/tests/f3_diff_trajectory_store.rs` (30 worlds, `fixtures/sb-session/F3-DIFF/record.ts`).

## 4. Unused dependencies: closed

Removed: `sb-proc` from `sb-acceptance`, `libm` from `sb-providers`, `sb-config` from `sb-goals`.
`async-trait` moved to the dev-dependencies of `sb-prompt` and `sb-session`. Kept: `libsqlite3-sys` in
`sb-sqlite` (the direct entry is the version pin, see the comment in `rust/Cargo.toml`). Left: `serde_json`
in `sb-turn`'s dev-dependencies is unused; only item 1 may change that crate.
Guard: `cargo check --workspace --all-targets` and the workspace tests.

## 5. Play-through `scenarios` on the typed milestone: closed

Was open on the base (RECORD-W6-ACC5.md, "Differences that remain"). `PlaythroughEvidence` now
carries `scenarios` (the stored rows verbatim), the reader fills it in the original's key order,
the codec reads and writes it after `reasons`, and the status text reads the field. A changed
`playthroughVerdict` / `playerPlaythrough` is now written whole over the stored one (the original
assigns a new verdict, it never writes into one), so no key of the old verdict stays.
Guard: `sb-acceptance/tests/f3_diff_scenarios.rs` (28 cases,
`fixtures/sb-acceptance/F3-DIFF/record-scenarios.ts`).

## 6. Key order of a ledger row: closed

Was open on the base (RECORD-W6-ACC4.md, "Differences"). `RequirementRow` now has `stored`, the value the
row was read from (it takes no part in equality). A row is written as that object with the changes written
into it, so both `requirements_json` and a verdict's `input_json` / `input_sha256` follow the row's history:
a key deleted and assigned again goes last (`reown`, the review's dropped `last`), and a row carried over a
reread keeps the old row's objects and the original's `waiver`-before-`last` order. The ledger's `rows` are
saved as written, not merged back into the stored order.
Keys assigned to one row within one process follow the order of assignment (`keep_order`, called where the
port assigns `owner`, `excludedBecause` and `waiver`). Code that assigns `last` itself needs no call: those
places keep the order before `owner` and `excludedBecause` are set too, and `waiver` goes behind `last` anyway.
Guard: `sb-acceptance/tests/f3_diff_ledger_order.rs` (40 and 70 cases,
`fixtures/sb-acceptance/F3-DIFF/record-ledger.ts` and `record-ledger-steps.ts`).

## 7. ported-tests.txt: partly open

Cases the lists under `rust/fixtures` gave as left, or as covered only in part, because another unit's code
was missing, taken up where that code exists now. Lists of `sb-turn` and `sb-security` were not edited.

- Left rows ported: about 115 now point at a test written or extended for them.
- Left rows already covered: about 135 now point at a case a later unit had ported.
- Partial counterparts completed: 36 rows that ran a stand-in now run the real code (OpenCode provider,
  fallback chain, model intelligence service, served catalog, seat identity, static catalog, style
  analysis, the script ports, the two marked-turn rows of `sb-session`, the recovery-correlation rows over the
  real learning hooks). Two more rows that used a stand-in of a value check now call the function.
- About 50 more rows: reason or note corrected only.
- Product behaviour fixes: none; no ported case failed on a difference from the original. The one change
  under `src` is test-only: a `test-hooks` observer, `SelfVerification::test_run_debts`, and a
  `#[cfg(test)]` module in `sb-learning`'s `knowledge_notes.rs`.
- New dev-dependencies: `sb-session` on `sb-net` and `sb-providers`, `sb-nodehost` on `sb-records` and
  `sb-verify`, `sb-unity` on `sb-prompt`, `sb-learning` on `sb-verify` with `test-hooks`.

What is still left, by reason (approximate: rows of the lists that name no test, sorted by a text match on
the reason, the two excluded crates not counted; the reason of a row in the first line was not checked one by one):

| Reason | Rows |
|---|---|
| Deliberately not ported (no production caller, dead members, dropped) | 284 |
| Campaign manager, campaign planner, daemon approval queue | 89 |
| Scripts, live checks, a real Strada.Core checkout, real external programs | 31 |
| Engine (`sb-turn`) | 43 |
| Reads source text, or the boot wiring | 22 |
| Task system, delegation, daemon | 12 |
| Other (Windows only, types or module structure only, the test file's own readers) | 46 |

Open although the named code exists (`left` rows and `partial` notes):

- `claude-seat-review.test.ts` (26 rows): needs the consensus review (engine) or the supervisor node
  verifier, which no crate has.
- "takes the production provider manager as its source" (`sb-acceptance`): nothing implements
  `WriterProviderSource` for `ProviderManager`; that is the wiring of whatever builds the author.
- Rows that book to a stand-in of the process ledger (`sb-acceptance`, `sb-providers` chain probes, usage
  cases of `sb-unity`): no crate implements `ProviderUsageLedger`.
- The legacy budget-owner row (`sb-budget`): `DaemonStorage` does not implement `BudgetStorage`.
- `strada-core-api-fidelity.test.ts`, the framework block, seed and playback cases (`sb-unity`): the
  original skips them without a Strada.Core checkout, and its reader of Core's surface is not ported.
- The direct-agent case of `daemon-dashboard-client.test.ts` (`sb-instance`): the port has no default
  transport and no crate wires one.
- The entry-guard rows (`sb-launcher`): restore, database backup and backup roots are library code in
  `sb-backup` that no binary calls; the eval, repo-map, publish-lock and package scripts are not ported.
- The `runEvidence` cases of `model-verdicts.test.ts` still read recorded evidence: the real function is in
  `sb-verify`, which depends on `sb-providers`.

## Independent check

Inputs of the check's own, run through Node and the port (throwaway unless a file is named):

- Item 6: every sequence of up to three of twelve changes (waive, carry waivers, measure, review, assign
  owners and own again, each with and without an exclusion, reread with the same, reworded, cosmetically changed
  and moved text) on five stored ledgers: 9420 cases, hash and saved ledger equal after the repair
  (`SB_SEED=1` with `record-ledger-steps.ts` records them; 70 are kept). The milestones of `record-ledger.ts`
  claim no row, so only the new cases drop an owner and assign one again.
- Item 5: 48 cases of odd stored verdicts (stale, unknown status, `null` and empty rows, other key order) and
  odd new files: equal.
- Item 1: 1646 cases over the 15 client kinds (list, object, boolean, fractional and non-ASCII ids; nested,
  empty and number-keyed inputs; streams whose id is late, changes, or is `null`): equal. The same histories
  read back from their JSON: 56 differ, see below.
- Item 7: 48 of 294 rows with a new test name read against the original case: each asserts what the case does,
  except that the row of `agentdb_gate_test` has no counterpart of `isExactSearch()` (the port has only the
  exact index). Every named test was looked up.
- Items 2 and 4: no second `log10` under `src`. A text search of every crate's sources for its dependencies
  leaves `libsqlite3-sys` in `sb-sqlite`, which pins the version, and `serde_json` in `sb-turn`'s
  dev-dependencies, unused before this work and not removed because only item 1 may change that crate.

Repaired:

- Keys first assigned to a read row in one process were written in a fixed order, so waived and then measured
  gave another hash than Node's.
- A check retired by a review lost its own key order and the keys nothing reads.
- One test name in `sb-unity/W7-UNI3/ported-tests.txt` was cut short.

Left:

- A call whose `id` is a list or an object, in a history parsed from stored JSON: the original pairs a call and
  its result by identity, so the two parsed values do not match and the result is sent as text; the port
  compares by value and pairs them. Within one process both pair them.
- A stored row whose `owner`, `waiver` or `last` is `null` (11 of 42 cases differ after a change; unchanged rows
  are written as stored). The port reads `null` as absent. No code of the original writes such a row.
- The other rows of item 7 were not read case by case.

## Gates

Linux, Node 26.15.0, `npm ci`, on the merged base:

| command | result |
|---|---|
| `cargo fmt --all --check` | clean |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `cargo test --workspace --no-fail-fast` | 12613 passed, 0 failed, 13 ignored |
| `npx vitest run src/tests/provider-key-literals.test.ts` | 3 passed |

`sb-turn --test replay_gate the_recorded_worlds_replay_equal` passed in this run, but it was seen to fail
now and then on the untouched base (3 of 5 runs). Nothing was run on macOS.
