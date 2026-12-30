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
  dependency of this crate.

## Files

| File | Lines | Change |
| --- | --- | --- |
| `rust/crates/sb-agent/RECORD-W8-AGT3.md` | | new |
| `rust/fixtures/sb-agent/W8-AGT3/ported-tests.txt` | | new |
| `src/agents/orchestrator/{interactive_driver,dependency_setup,tool_execution}.rs` | | `null` input (Check) |
| `src/agents/orchestrator/test_access.rs` | | `batch_progress_for_tests` |
| `tests/ported_agt3_null_input.rs` | | new |

## Await points

No product or test function was added.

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
