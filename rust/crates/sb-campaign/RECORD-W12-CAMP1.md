# RECORD W12-CAMP1

- Start: Sat Jan  2 11:42:39 UTC 2027

The campaign manager: its missing cases and its two differences.

## Items

| id | ended | proof |
|---|---|---|
| F238.3 | repaired | `Attachment.name` is a `JsString` (`sb-contracts`). `W12-CAMP1/names.json`, replayed by `sb-campaign/tests/replay_attachment_names.rs` (intake, also-offered names) and `sb-records/tests/w12_attachment_names.rs` (stored and loaded rows). Both failed with a lossy name put back. |
| F308.1 | repaired | A stored milestone is kept on the milestone it was read from (`StoredEntry`), and lookups by id take the current milestone if it matches, else the first. `W12-CAMP1/damaged.json` (108 cases, `sb-acceptance/tests/w12_damaged_rows.rs`; 5 differed before) and `twins.json` (`tests_w12_twins.rs`; the result went to the other twin before). |
| F171.3 | test added | The 40 cases over the whole manager: `campaign_manager/tests_w12_scope_settle/`, listed in `W9-CAM2/ported-tests.txt`. |
| F282.6 | test added | The same 40 cases; also listed in `W9-CAMT4/ported-tests.txt`. |
| W9-CAM1.8 | test added | The same 40 cases, the billing scope included (`timebox.rs`, the last case); listed in `W9-CAM4/ported-tests.txt`. |
| F238.2 | test added | `W9-CAM1/planner.json` holds the original's log lines beside each case; `replay_planner.rs` compares them (335 cases, five of them new for the two carried-evidence lines). Failed with one message changed. |
| F282.3 | test added | Log lines: `W9-CAM2/manager.json` (112 scenarios, `tests_manager.rs`, in a process of its own) and the planner's (F238.2). Task adapter: `W12-CAMP1/tasks.json`, `tests/replay_task_adapter.rs` over the real `TaskManager`; failed with the failed event's text dropped. Clock text, waiver dates and probes across `dispose`: `outputs.json`, `tests_w12_outputs.rs`; clock and probe cases failed with the zone and the wait broken. |
| F304.3 | test added | `W12-CAMP1/order.json`, `tests_w12_order.rs`: one final settle (suite, compile, build, player run, audit, report) with a second campaign settling beside it, over the real tickets and git. Failed with the ticket issued after the run. The order of the git probes and digests inside a ticket is not seen. |
| F395.2 | test added | Each branch was broken in turn. Already caught: the outdated queued stop, the ledger note at settle, the parked milestone counted as settled and its delivery proofs, the refused delivery, the catch around the red-run check, the blocking git probe. Nothing caught a throwing look check, a parked last sprint stored green, or the catches around the test verdict and `getStatus`: `W12-CAMP1/branches.json`, `tests_w12_branches.rs`. The catch around the run-record read on the scope path has no Rust arm, as the read cannot fail; no case. |
| F139.2 | test added | The copied pattern is gone from `sb-acceptance/tests/scope_settle.rs`; `tests_manager::ported::the_proofs_the_settle_writes_are_classified_as_the_check_fault_wording` asserts the real one on the real proofs. |
| W6-ACC3.4 | test added | The same change. |
| F156.6 | test added | `discord_bot_attachments_test.rs` asserts `detect_campaign_intent` on the PDF case (`sb-campaign` as a dev-dependency). Failed with attachment intake returning nothing. |
| F429.1 | repaired | `tests_support::bare_options` builds the options for `H`, `Fx` and `Harness`; camt1 still sets no `TZ`, camt2's messenger-down is still a substring match, camt3 still records no target. The same 566 library tests before and after. |

## Differences that remain

- A hand-damaged milestone row whose value has another type is read as absent, where the original
  goes on with the value: counters (`"2" + 1` is `"21"`; absent, `NaN`), `taskIds` as text (walked by
  character), times, verdicts and proof lists as text, a flag as text, a prompt that is no text (the original
  submits nothing). Notes and verdicts that are numbers are left out of the history payload. A title
  that is a number goes to the delivery package and the coverage audit as text (`"5"`); an absent one
  goes to the audit as `"undefined"`.
- The Discord library's attachment name is a `String`: a name with a lone surrogate is rejected
  there, before it reaches the campaign.
- `timeBoxSplitFrom` is not stored on a split sprint ([W6-22], decided before this unit; nothing
  reads it). The ported split case asserts the moved row's ownership instead.

## Notes on the tests

- The manager's log comparison leaves out the day of masked times (the Rust virtual clock starts
  today) and the one line a replaced manager's revival timer writes after a `restart` step, which
  the recorder avoids by clearing its timers.
- The planner replay's scripted provider now reports the usage the recorder's does.
- Two tasks of one millisecond have no order of their own; the adapter case orders a task list by
  the order the ids were first seen.

## Checker

The unit's damaged, name and twin recordings were made again (the same bytes), and ten scope-settle
cases read against the original's assertions (none missing). 168 campaigns damaged while a sprint ran
were compared: 85 differed, 62 after the first repairs, all of the kinds listed above or of a row only
the damage made. Repaired: sprints of one id confused after the ladder moved on and in the coverage
closure; assignments that left a stored value of another type; a missing or numeric title told as an
empty one. Each fails `a_damaged_ladder_is_acted_on_as_the_original_acts_on_it` when put back
(`W12-CAMP1/damaged-manager.json`, 88 cases). Also repaired, with 48 recorded cases
(`W3-CH1/names.json`, `replays_the_recorded_channels`): the hub's fallback line and Telegram's photo,
video and audio names lost half a surrogate pair, and a Telegram file path that is no text was
downloaded. `codec_w6.rs` now expects the printed title of a row without one. Names in the web
channel, Slack, speech and the agent's notes were compared by reading only.
