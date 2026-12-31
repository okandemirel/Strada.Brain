# Port record: W8-AGT3, orchestrator tests about gates and tool execution

- Start: Wed Dec 30 19:53:09 UTC 2026

The case list is `rust/fixtures/sb-agent/W8-AGT3/ported-tests.txt` (14 files, 105 cases).

## State found on the base

W8-AG1 (`ported_surfaces`: media, tool offer) and W8-AG2 (`ported_ag2_gates`,
`ported_ag2_gates_run`, `ported_ag2_turns_interactive`, `ported_ag2_turns_learning`) had
already ported every case of the 13 `src/agents/orchestrator-*` files. This unit did not
write them a second time: it read each against its original and checked that the named
test exists and passes.

## Result

| Cases | State |
| --- | --- |
| 101 | ported |
| 4 | `tests/vault/orchestrator-write-hook.test.ts`, left (W8-14) |

W8-14 proof: `grep -rn applyWriteHookToToolResult src scripts tests` finds the definition
(`src/agents/orchestrator-free-helpers.ts:6`) and that test only. The product's write hook
is `Orchestrator.maybeFireVaultWriteHook`, in Rust `maybe_fire_vault_write_hook`
(`agents/orchestrator/shell_turn.rs`).

The rows W8-AG1 marked `left: ... (W8-AG2)` for these files are closed by W8-AG2's ports,
listed here; no other list leaves a case of these files.

No new recording: no case needs more from the original than its own assertions.

## Where the port differs from the original's mocks

- `dmPolicyConfig.defaultLevel` (composite gate): the orchestrator only asks
  `isAutonomousActive`, and the ported `DMPolicy` has no level, so the Rust cases set none.
- composite gate, hot-loaded skill: a stand-in `create_skill`, as `sb-extensions` is not a
  dependency allowed to this unit, so `CreateSkillTool` itself does not run in the three
  hot-load cases; the line "hot-loaded and is available" is the stand-in's.
- phase write gate: where a case reads a step's summary, the original stubs error recovery
  and the port composes the turn from its parts (`record_without_advice`).
- interactive v2: the port takes no flag set, so the deprecated-id case runs the only driver.
- media and tool offer: invented file names and contents differ from the original's.

## Files

| File | Lines | Change |
| --- | --- | --- |
| `rust/crates/sb-agent/RECORD-W8-AGT3.md` | this file | new |
| `rust/fixtures/sb-agent/W8-AGT3/ported-tests.txt` | 149 | new |
| `rust/crates/sb-agent/src/agents/orchestrator/interactive_driver.rs` | 830 | `fields_read`, used in the reviews and the progress signal |
| `rust/crates/sb-agent/src/agents/orchestrator/dependency_setup.rs` | 667 | clarification review uses it |
| `rust/crates/sb-agent/src/agents/orchestrator/tool_execution.rs` | 1171 | vault-first read uses it |
| `rust/crates/sb-agent/src/agents/orchestrator/test_access.rs` | 255 | `batch_progress_for_tests` (test hooks only) |
| `rust/crates/sb-agent/tests/ported_agt3_null_input.rs` | 114 | new |

No lower crate changed.

## Await points

No await was added, removed or moved. `fields_read` is synchronous and returns through `?`
in `review_self_managed_write_operation`, `resolve_ask_user_clarification_intervention`,
the interaction review and `execute_single_tool_call`, ahead of the awaits that already
followed the reads it replaces. The new tests await `execute_tool_calls_for_tests` as the
original's cases await `executeToolCalls`.

## Check

Done by a second reader, with throwaway drivers on both sides (not committed) that ran the same
inputs and compared the whole results.

The 105 rows are 107 cases when run: `is refused in ${phase}` is three. Each row names a test
that exists, and the bodies hold the originals' assertions.

| Held-out inputs | Count | Differ |
| --- | --- | --- |
| `executeToolCalls`: 56 path spellings (write, create, edit under a lease, rename, batch under a project override), odd argument values, batches and chains with several faults, 31 tool names in all six phases, read-only mode, prompts and answers, `show_plan`, parallel groups with failing, unavailable, unknown and cancelling calls | 2075 | 22 |
| `buildUserContent` | 192 | 0 |
| vault-first `file_read`: vault at, above and inside the project and at an alias, symbols, offsets, limits | 396 | 18 |

Compared per call: id, content, `isError`, metadata, the tools run in order with input and
context, every confirmation (chat, user, question, options, details), and how many ran at once.

- The 22: a call whose whole input is `null`, a list or a scalar. `parse_tool_arguments`
  (`sb-providers`) passes on what `JSON.parse` gives, as the original does, so these arrive
  (the note in `sb-providers/RECORD-W3-PRV2.md` that they become `{_rawArguments}` is out of date).
  - Repaired, 7: for `null` the original fails at the first field read (`Tool execution failed:
    Cannot read properties of null (reading 'path')`); the port read an empty object and gave a
    review refusal. Now `fields_read` (`interactive_driver.rs`) gives that error in the write
    review, the batch, `show_plan` and `ask_user` reviews, the clarification review, the
    vault-first read and the progress signal.
  - Open, 1: `null` for a writing tool without a review case (`patch_thing`). The original fails
    in the judge of a chat's writes; the port asks the person and then runs the tool with `{}`.
    `ChatWriteCall.input` in `sb-turn` is an `Object`; it would have to be a `Value`.
  - Open, 14: the tool itself is given `{}`, as `ITool::execute` takes an `Object`. A tool that
    reads a field of a list or a scalar finds none either way; for `null` the original's tool
    throws at its first read.
  - Read, not run: a synthesized chain with a mapping from the user's input throws on `null` and
    on a scalar in the original (`in` operator, `mapStepInput`); `planned_operations` in
    `sb-learning` takes an `Object`.
- The 18, open: an `offset` or `limit` that is not a number (`"abc"`, `{}`). The original shows
  `NaN` as the last line and no lines; the port shows the file. The cause is two `f64::min` in
  `vault_file_read` (`sb-tools/src/agents/tools/file_read.rs`), where `Math.min` gives `NaN`. With
  `sb_js::number::js_min` in both places all 396 agree (tried, not kept: it changes a lower
  crate's line, which this unit may not).

Vacuity: the product code was changed in 16 places, one at a time (phase gate, .NET serial rule,
both vault guards, held-tools check, nested chains, path resolution, wall, twin root, batch
refusal, write ruling, parallel group, run signal, parent run, authorized paths, log level). Each
change made at least one case about it fail; all were reverted.

Commands, from `rust/`: `cargo test -p sb-agent` (all pass); from the root: `npx vitest run` with
the 14 files (107 pass).

Repair tests: `tests/ported_agt3_null_input.rs` (6; with `fields_read` answering an empty object
for `null`, 5 fail, and the sixth holds what must not change). Nothing of this unit's additions
was found to remove.

Not covered by held-out inputs: tool offer, interactive v2 and the write hook. The
clarification site of the repair follows `orchestrator.ts` `toolCall.input["question"]` by
reading: a Rust test covers it, no driver ran it on the original.

## Gates on the final tree (Linux, Node 26.15.0, `npm ci` under it)

Base tested: `origin/feat/rust-next` at `39095d39a`.

| Command | Result |
| --- | --- |
| `cargo fmt --check` | clean |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `cargo test --workspace --no-fail-fast` (`CARGO_INCREMENTAL=0`, dev and test debug 0) | 15036 passed, 0 failed, 13 ignored |
| `npx vitest run src/tests/provider-key-literals.test.ts` | 3 passed |

Not run: macOS. No recording was made, so none was replayed under load.

- End: Wed Dec 30 22:55:02 UTC 2026

## Follow-up

The four differences listed above as open, with the lower crates allowed to change. Recorded from
the original first (`fixtures/sb-agent/W8-AGT3/follow-up.{ts,json}`, 651 cases: the judged write,
a synthesized chain's plan and run, the chain through `executeToolCalls`, the vault-served read)
and replayed by `tests/ported_agt3_follow_up.rs`. Before the repair 87 of the 291 cases through
`executeToolCalls` differed. The plan and run cases were added to the replay after it, as the old
signatures could not take them; with `in` made never to throw, 116 of the 651 differ.

1. Repaired: `null` to a writing tool with no review case. `ChatWriteCall.input` (`sb-turn`),
   `Operation.input` (`sb-verify`) and `request_write_confirmation` now take the value as sent.
   The judge and the prompt throw the original's `TypeError` at the first field they read, and the
   tool does not run. Tools neither reads for (`git_reset`, `rag_index`, background calls) run as
   before.
2. Repaired: the two `f64::min` in `vault_file_read` are `js_min`.
3. **Still open, not started: tools are given an object.** `IToolBase::execute` takes `Object`.
   Changing it is wide: 79 production implementations in 60 files and 28 test implementations in
   26 files. A second, defaulted method would not make it narrow, since each tool that reads its
   input needs its own first-read error for `null`. So a tool handed `null`, a list or a scalar
   still gets `{}` (the replay says so in `as_given_to_a_tool`).
4. Repaired: synthesized chains get the value the model sent. `planned_operations` takes a
   `&Value` and returns a `Result` (one trait, one implementation); `execute_tool`
   (`tool_execution.rs`) hands a chain the value through `CompositeTool::execute_given`, so
   `ITool` is unchanged. A `userInput` mapping reads it as `key in userInput` does: it throws on
   what is no object, at the step that maps it (in a parallel chain that rejects the one branch),
   and reads indices, `length` and prototype members of a list.

Also: the sentence in `sb-providers/RECORD-W3-PRV2.md` about `{_rawArguments}` is removed (the
OpenAI, Claude and Ollama readers pass the parsed value on). Tests of `sb-turn`, `sb-verify` and
`sb-learning` changed only to wrap or unwrap the new types.

### Gates (Linux, Node 26.15.0)

Base tested: `origin/feat/rust-next` at `7e4a4fb7c`, merged once at the start; it has moved since
and was not merged again. Code tested at `12d20ae66`. macOS not run.

| Command | Result |
| --- | --- |
| `cargo fmt --check` | clean |
| `cargo clippy --workspace --all-targets -- -D warnings` | clean |
| `python3 ci/shard.py 0 4` to `3 4` (`CARGO_INCREMENTAL=0`, dev and test debug 0) | 15169 passed, 0 failed, 13 ignored |
| `npx vitest run src/tests/provider-key-literals.test.ts` | 3 passed |

Follow-up end: Thu Dec 31 00:58:39 UTC 2026
