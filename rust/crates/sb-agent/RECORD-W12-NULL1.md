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

## What differs, found on the way

- A step that does not change: a list or scalar given to a built-in tool reads no field, as `{}`
  does. The recording shows a difference only in `file_edit` and `file_write`, where the write
  review refuses first, so `IToolBase::execute` keeps its object argument.
- `tool.started` and `tool.finished` name a call that had no name as the text `undefined`; the
  original leaves `toolName` out.
- W10-ENV1.4: the driver's Node gets the start-time variables and no `.env` value. The helper's
  Node gets the start-time ones while it starts and then the `.env` values in `process.env`
  (`host.mjs`), which plugins read.
