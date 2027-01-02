- Start: Sat Jan  2 11:43:55 UTC 2027

# W12-APP2: what is built and never used, terminal wizard, wiring tests of sb-app

## Items

| Id | Ended | Proof |
|---|---|---|
| F457.1 | repaired: watcher gone, with the watch events, the debounced flush, `sync_package`, the store's `delete_source` | removed cases named in `fixtures/sb-codeintel/W3-CI2/ported-tests.txt`; recordings made again from the original |
| W10-BOOT3.5 | repaired: `set_tier_router` and the pass-through gone | `w10_itg1_bootstrap_stages_agents.rs` asks the `TierRouter` |
| F445.1 | repaired: the ITG1 set stays, the two BOOT2 stage files are gone | `fixtures/sb-app/W10-BOOT2/ported-tests.txt` |
| F438.1 | repaired: a shipped skill is its folder; the seven `index.ts` are gone. Trust and approval only see workspace skills (`skill_manager.rs`, `tier == Workspace`; `sb-app/src/skills/skill_cli.rs` refuses the others): unchanged | `sb-nodehost/tests/w12_app2_shipped_test.rs` |
| W10-BOOT2.8 | test added | `w10_boot2_project_vault.rs::the_skill_load_gives_up_one_turn_for_each_await_of_the_original` (seen to fail with one and with two more awaits) |
| M12.1 | repaired, `sb-grammars` included | `sb-app/tests/w12_app2_console_writes.rs`, `sb-rt/tests/w12_app2_closed_pipe_test.rs` (both seen to fail before) |
| F220.3 | repaired (Unix); Windows keeps the console's own editing | `core/terminal_wizard/line_editor.rs` is Node 26.15.0's `readline` for a terminal output; `tests/w12_app2_line_editor.rs` replays 92 recorded cases (`fixtures/sb-app/W12-APP2/editor.json`; seeds 1, 99, 12345 and 777777 of the random ones passed too); `tests/w12_app2_terminal_test.rs` drives raw mode, the keys, typing while a program runs and the restored modes on a pseudo-terminal (the middle one seen to fail without `hold_input`). |
| F82.5 | already closed: nothing to remove | Narrowing every `pub` of `sb-unity/src/agents/tools/strada` to `pub(crate)` and building the lib (re-exports and what other crates name kept `pub`) leaves one dead-code report: the field `ModuleSourceTemplates::file`, which mirrors the original's exported `file` (unread there too) and is the second argument of the exported `parse_module_source_templates`. The rest of the size is the C# subset reader and the spelled-out coercions, as `sb-unity/RECORD-W7-UNI1.md` says. Nothing changed, so its replays stand. |
| F197.4 | test added | `sb-app/tests/w12_app2_adapters.rs`: the author picks and asks a writer through `ProviderManager` (`task_runtime::writer_source`, a test hook); a reservation left in the table without `owner_generation` is reconciled over the real `DaemonStorage` file (its unbilled part is booked as an estimate); `sb-verify`'s `run_evidence` gives what `W3-PRV4/run-evidence.json` holds, the two asserted cases included. Each seen to fail with its code broken. The `left` lines of the ported-tests are brought up to date. |
| F362.3 | test added | `sb-app/tests/w12_app2_agent_core_adapters.rs`: one tick of `AgentCore` over the real `ProviderManager` (with its router), `BudgetTracker` over `DaemonStorage` and `TriggerRegistry`: the model request names the fired trigger and its description; with the day's budget spent nothing is sent. Seen to fail with each of the three adapters broken. |
| W10-BOOT2.4 | test added | `sb-app/tests/w10_boot2_initializers.rs` `learning_opens_on_a_fresh_project_without_an_embedder`: one tool error offered and then repaired through the returned hooks stores an observation. Fails without `hooks.enable()` (initializers.rs). |
| W10-BOOT2.5 | test added | `sb-app/src/core/bootstrap/compose/daemon_tests.rs`: each agent of the factory runs on its own orchestrator, a stranger on the root's. Fails when the runner always takes the root. |
| W10-BOOT2.6 | test added | `sb-app/tests/w12_app2_task_feed.rs`: the six events with their fields, pause and status not forwarded, every button true for a task and false without one. Seen to fail with an event unforwarded and an action pointed at no task. |
| W10-BOOT2.7 | test added | `sb-goals/tests/w12_app2_close_twice_test.rs`, `sb-records/tests/w12_app2_close_twice_test.rs`. Both fail when `Db::close` refuses a closed handle (sb-sqlite/src/thread.rs). |
| W10-ITG2.4 | repaired | The five cases are `#[ignore]`d with the reason and have no early return (`file_build_flow.rs`, `strada_unity_fixture.rs`); the suite reports `5 ignored`. RECORD-W10-ITG2.md held no command for running them: the two are now written there. Not run with `--ignored`: no .NET SDK or Unity here. |
| F204.3 | repaired | `sb-unity/tests/style_analysis_usage.rs` and the two of sb-acceptance use `install_usage_ledger_harness`; their own ledgers are gone, and the counters now include the daily total. The `Ledger` of `sb-budget/tests/replay.rs` stays, as the item says (`fails_at`). |
| F115.1 | repaired | `sb-learning/tests/lrn4_chain_synthesizer_usage_test.rs` uses the harness (dev-dependency on sb-testkit). |
| F84.3 | repaired | `sb-acceptance/tests/visual_conformance_usage.rs` and `acceptance_author_usage.rs` over the harness, asserting input, output and daily tokens and each cost row as the originals do; dev-dependency on sb-testkit. `replay_view.rs` keeps its own. With the ledger's daily count removed (accounting.rs) all four billing suites fail. |
| W6-ACC2.3 | repaired | The same work as F84.3. |
| F57.1 | repaired | Both tests import `DEFAULT_TASK_INACTIVITY_TIMEOUT_MS` from sb-config (`config_types/defaults.rs`). |
| F57.2 | test added | `sb-app/tests/w12_app2_phase_write_readers.rs`, the three cases over sb-engine, sb-turn and every product source; seen to fail with a raw read and a count over the made calls added. The original counts two `tool.started` sites; the port has one, both of its turns going through `tool_turn`. Rows of `fixtures/sb-kernel/W5-KRN1/ported-tests.txt` updated. |
| F324.3 | repaired | `sb_replay::tool_failure_env` (a folder per process under the temp folder) in the support code of sb-agent and sb-orchestrate tests; `.cargo/config.toml` is untouched. With `HOME` an empty folder, the tests of sb-agent, sb-app and sb-orchestrate left 13 files in its `.strada/tool-failures` before, all from sb-agent and sb-orchestrate; those two leave none now. |

## F220.3: what remains

- Windows: Node puts the console in raw mode and edits the line there too. The port leaves the
  console's line editing in place, which has cursor keys and history of its own; Ctrl+D on a line
  with text does not delete, and what is typed while `npm` runs may be read by this process
  instead. Closing it needs a Windows machine to record and run on
  (`node rust/crates/sb-replay/node/record.mjs` and `cargo test -p sb-app --test w12_app2_terminal_test`
  with a ConPTY driver).
- Unix: the pseudo-terminal test was run on Linux only.

## Independent check (a writer that did not port)

Compared with the original on inputs of its own; each repair has a test that fails without it.

| Item | Repaired | Test |
|---|---|---|
| F220.3 | widths of U+009B and OSC sequences and of musical notes NFC takes apart (`a881a4f1`) | `w12_app2c_line_editor` |
| F220.3 | Ctrl+Z restores the terminal and, after `fg`, redraws and ends as the original; SIGWINCH with no new size is silent; ONLCR in raw mode; no extra newline from the launcher's Ctrl+D into a pipe (`4ad2880d`) | `w12_app2c_terminal_test` |
| M12.1 | console lines of six more places wait for room (`2aa5282e`; its message says seven) | `w12_app2c_console_full` |
| F445.1 | four checks that only the removed stage tests made: where `goals.db` is, the streaming decomposer, the root agent's delegation tools, the dashboard's own router (`31012c07`) | `w12_app2c_stage_parts` |
| F445.1, F457.1 | `layer_for_tests` and `tool_registry_without_strada_mcp`, used by nothing any more, removed (`1f05c171`) | none (removal) |

The original's line editor was compared again over 5,600 random cases after the repair: none differed.

## Differences that remain

- Code points newer than Unicode 17, U+2028, U+2029, U+1D127, U+1D128, U+1D25B and U+1D25C may get
  another width than Node gives them: on such input the wizard's redrawn line can be off by columns.
- A child's stderr is still passed on with a plain write in `acceptance_checkout.rs` and
  `campaign_manager/git_run.rs` (not among the places M12.1 names): on a stream that does not block
  and is full, part of it is lost.
- Two checks of the removed stage tests are not restored: the shared autonomous hours reaching the
  delegation manager, and the text of `agent_status`.
