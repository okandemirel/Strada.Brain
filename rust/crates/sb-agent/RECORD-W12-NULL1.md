# Port record: W12-NULL1, tool calls with a null or malformed input, and the tests of sb-agent

- Start: Sat Jan  2 11:40:53 UTC 2027

## Items

| Id | End | Proof |
|---|---|---|
| F403.3 / W8-AGT3.3 | repaired | `sb-browser/tests/w12_null1_null_input_test.rs`; `FIRST_FIELD_READ` no longer names `browser_automation` |
| W8-AGT3.2 | repaired | `sb-nodehost/tests/w12_null1_raw_input_test.rs`; cases in `fixtures/sb-agent/W12-NULL1/tools.json` |
| F318.3 | repaired | same test and `sb-app/tests/w12_null1_held_input_test.rs`, `sb-orchestrate/tests/w12_null1_delegation_null_test.rs`, `sb-tools/tests/w12_null1_limited_null_test.rs`; `ITool::execute_raw` |
| W8-AGT3.8 | repaired | `sb-agent/tests/w12_null1_built_in_null.rs` replaying `builtins.json` |
| F3.2 | repaired | `sb-turn/tests/w12_null1_tracking_test.rs` replaying `tracking.json` (without the check, 28 cases differ) |
| F92.2 | repaired | `ask-context.json`; `sb-tools/tests/w12_null1_list_context_test.rs`, `sb-channels/tests/w12_null1_list_details_test.rs`, `sb-web/tests/w12_null1_list_details_test.rs` |
| F197.3 / F3.3 | repaired | `sb-providers/tests/f3_diff_tool_calls.rs` (924 cases), `sb-records` and `sb-session` `tests/w12_null1_nameless_call_test.rs` |
| F199.1 / F233.2 | repaired | `sb-engine/tests/w12_null1_call_id_test.rs`, `sb-app/tests/w12_null1_node_call_id_test.rs` |
| W7-27.1 | repaired | `dependency_setup.rs` reads through `read_ask_user_input`; the sb-agent replays cover the draft |
| W10-ENV1.4 | repaired | `sb-nodehost` and `sb-browser` `tests/w12_null1_node_options_test.rs` |
| F291.2 | repaired | `fixtures/sb-agent/W12-NULL1/commands`, replayed by `sb-tasks/tests/w12_null1_lone_surrogate_test.rs`; `fixtures/sb-goals/W6-GOAL/pure-edges.json` re-recorded with the arguments as the original holds them |
| F267.2 | test added | `turn-cancel-1.json` to `-3.json` (1,015 cancel points), `sb-agent/tests/w12_null1_turn_cancel_1.rs` to `_3.rs` |
| F267.3 | test added | installs: `install.json`, `sb-agent/tests/w12_null1_install.rs`; registry calls: the W8-AG2.4 row |
| W8-AG2.3 | test added | `install.json`: both installed, Modules refused, either install failing, Core refused |
| W8-AG2.4 | test added | `capability.json`, `sb-agent/tests/w12_null1_capability.rs` (fails when `requires_bridge` is dropped) |
| W5-LRN2.14 | test added | `sb-agent/tests/w12_null1_route_owner_test.rs` (fails when the planner drops the user) |
| W8-TSK2.12 | test added | `sb-agent/tests/w12_null1_usage_record_fails.rs`, both entry points |
| W5-LRN2.13 | test added | `sb-prompt/tests/w12_null1_replay_scope_test.rs` (fails when the builder asks for another user); the stand-in `replay_layer` of sb-learning is removed |
| F315.1 | test added | surrogates: F291.2; `thrown/` (82 scenarios), `sb-tasks/tests/w12_null1_thrown_test.rs`; `w12_null1_no_logger_test.rs`; real manager and storage: `real-tasks.json`, `w12_null1_real_tasks_test.rs` |
| F72.3 | test added | `sb-agent/tests/w12_null1_unverifiable_test.rs`: the 85 cases over the real loop step and `file_write` |
| F77.2 | repaired | `overlap.json`, `sb-extensions/tests/w12_null1_overlap_test.rs`: `load_single` did not wait for its read of `SKILL.md`, so a hot load made during a full load registered its tools twice |

## What differs, found on the way

- A step that does not change: a list or scalar given to a built-in tool reads no field, as `{}`
  does. The recording shows a difference only in `file_edit` and `file_write`, where the write
  review refuses first, so `IToolBase::execute` keeps its object argument.
- `tool.started` and `tool.finished` name a call that had no name as the text `undefined`; the
  original leaves `toolName` out.
- W10-ENV1.4: the driver's Node gets the start-time variables and no `.env` value. The helper's
  Node gets the start-time ones while it starts and then the `.env` values in `process.env`
  (`host.mjs`), which plugins read.

- F291.2: the services a command looks a name up in (`task_status`, `is_available`, a vault id,
  `delete_profile`) take UTF-8, so a lone surrogate reaches the lookup as U+FFFD. No stored name
  holds one, so the answer is "not found" on both sides and echoes the words as typed.
- F315.1: a service of the port can only fail with an `Error`. Where the original writes
  `String(value)` of a thrown value into a log field or the uncaught listener, a thrown text has no
  `Error: ` before it. Nothing in the product throws a text.

## Closes lines of other records

- `sb-agent/RECORD-W8-AG2.md`: cancel at the later calls, the installs, the capability registry.
- `sb-orchestrate/RECORD-W8-DEL2.md`: the lone surrogate of a prefix command.
- `sb-engine/RECORD-W7-ENG1.md`: tool calls that had no name or id.
- `sb-verify/RECORD-W4-VER3.md`: the stand-ins of the unverifiable-failure tests.
- `sb-extensions/RECORD-W7-EXT1.md`: concurrent loads and names that are not UTF-8.

## Recordings

- Node 26.15.0. `turn-cancel.ts` is run once for each third, named by the output file: the
  original's nineteenth chat message changes after about 926 runs in one process.
- `overlap.ts`: two full loads made side by side end either of two ways in the original, as the
  file system has it, so the second is made from inside the first one's registrar call.
- The walk over names that are no UTF-8 runs on Linux only (APFS refuses such names).

## Checker

Recordings of the checker's own inputs are in `fixtures/sb-agent/W12-NULL1/checker/`, replayed by
the `w12_null1_checker_*` tests. Repaired:

- Missing arguments (`undefined`) were read as `{}` by the built-in tools, the delegation tools,
  the strada tools and the trackers, and sent as `null` to an MCP server, which got a refusal.
- A list or text input reached the planner's trajectory step, the `tool:result` event and the
  learning store as `{}`; an emission that throws in the original did not throw.
- A printed list was set in columns by UTF-16 units, not by display width; a text over 10,000
  units was not cut; `__proto__` was not written as a name of its own.
- A refused chat command and Telegram's joined list lost their lone surrogates.

Left: the 1,021 code points that Unicode 17 does not assign and `icu_properties` does are measured
by the newer data.
