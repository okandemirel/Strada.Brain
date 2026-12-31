# W11-FIX1: the test data and test code of the port, made small

- Start: Thu Dec 31 04:54:08 UTC 2026

## Part 1: recorded cases are stored compressed

- A `.json` under `rust/fixtures` over 100 KB (102,400 bytes) lies there as `<name>.json.zst`
  (zstd level 19). 334 files were packed (337 after the merge). Smaller ones, and the `.txt` and `.db` files over the
  limit, are unchanged.
- One command: `node rust/crates/sb-replay/node/pack.mjs` brings every fixture into its form
  (run it again after another unit adds fixtures), `--unpack <file>` writes one file's text to
  stdout, `--list` gives hash and case count of every file's unpacked bytes. Node is the only
  packer; Rust only reads.
- `sb_replay::load`, `load_here` and the new `read`, `read_to_string`, `exists`, `list` and
  `fixture_str!` find either form. Both forms at once is an error. `load_here` now also looks for
  `<name>.windows.json` on Windows (there is none yet).
- The decompressor is behind the `fixtures` feature of `sb-replay`. The two normal dependents
  (`sb-app` test-hooks, `sb-devtools`) take the crate without it.
- Readers changed: the `include_str!` and `fs::read` sites of fixtures, every `.exists()` on a
  held-out fixture (it would have skipped the cases without a word), one folder scan
  (`sb-app/tests/w10_set2_replay.rs`), and the recorder scripts that read a sibling `.json`.
  `W9-CAMT3/record-held-out.ts` patched `fs.readFileSync` to hand W9-CAM3's recorder its own
  scenarios; it now passes the path in `globalThis.cam3Scenarios`.
- `provider-key-literals` and `universality` read `.zst` files through
  `src/tests/helpers/publishable-files.ts`; a made-up key in a packed file is found. A Node
  without zstd (older than 22.15) fails these two guards instead of passing unseen.
  `no-tracked-secrets` already leaves `/fixtures/` out. The xtask gates read no fixture
  themselves: they run the detectors above.
- `.gitattributes`: `*.json.zst binary`.
- No behaviour case was recorded again: the committed bytes were packed as they were. The one file
  recorded again is `sb-grammars/grammars.json` (file hashes, see the check below), so there was no
  recording to replay under load.

### Sizes

| | before | after |
|---|---|---|
| `rust/fixtures`, bytes in files | 631,098,509 | 37,528,748 (337 files packed, after the merge) |
| `rust/fixtures`, `du -sh` | 605 MB | 39 MB |

The history of the port branch still holds the unpacked files. They reach the main branch only if
it is merged with that history; a squash merge does not carry them.

### Cases before and after

`W11-FIX1-fixtures.txt` holds, for all 1,118 files before the change, the sha256 of the bytes,
the case count and the path (474,531 cases in 402 files that have a `cases` array).
`pack.mjs --list` after the change differs only in the recorder scripts edited above; every
`.json` line is the same.

## Part 2: one support module for the campaign manager's tests

All under `rust/crates/sb-campaign/src/campaign/campaign_manager/`. No product behaviour changed.

### What was merged
New `tests_support/` (`mod.rs`, `tasks.rs`, `planner.rs`):
- one `FakeTasks`, one `FakePlanner`, one `FakeVision`;
- one set of helpers: write, mtime, JSON, waiting, git, storage opening, ctx, blank task, green compile and
  build answers, `LADDER`/`planned`, play-through and player verdict writers, run-record writer.

The four fixtures (`H`, `Fx`, `Harness`, `Rig`) stay in their old files, **not merged**. `H`, `Fx` and `Harness`
port the same `beforeEach` and still each have their own options literal, messenger/suite/compile/builder/player
closures and (H, Fx, Harness) knob structs; one options builder was not written. Differences a merge must keep
explicit: camt1 sets no `TZ`, camt2's messenger-down is a substring match, camt3's builder records no target.
`Rig` is a different, smaller world.

| lines | before | after |
|---|---|---|
| tests_camt1_support.rs | 1253 | 508 |
| tests_camt2/support.rs | 1414 | 646 |
| tests_camt3_support.rs | 1156 | 517 |
| tests_camt4/mod.rs | 566 | 253 |
| tests_support/ | 0 | 1178 |
| the five together | 4389 | 3102 |
| all test files of the folder | 33668 | 31676 |

Differences between the old fakes:
- Kept as explicit options: `FakeTasks::stub()` and `FakePlanner::probe()` for W9-CAMT4, whose cases come from
  other original files with smaller mocks (`emit` changes no status, `cancel` and the lists answer nothing, no
  root for a task without a parent, a ladder of 1 to 20 sprints, a `complete` that says nothing).
- Waiting intervals stay per suite (50, 2, 50, 5 ms), as thin wrappers over `wait_until`.
- Settled to `campaign-manager.test.ts`'s FakeTaskManager where the three ports of it differed: `submit` returns
  a row without times; `list_tasks(.., 0)` takes all; live lineage rows carry their status; an event the fake
  does not know changes no status; a retry inherits only a non-empty prompt. No case depended on the difference.

Smaller behaviour differences of the old fakes, now gone (no case depended on them):
- W9-CAMT2's `cancel` answered true for a row already ended; the one fake answers as the original's does.
- W9-CAMT2's `write` made no parent folders; `write` now makes them.
- `set_mtime` now sets access and modification times, to the microsecond, everywhere.
- The error text of W9-CAMT4's planner when no resolver is scripted is the shared one.

Not merged: `LifeTasks`/`LifePlanner` in `tests_camt4/ledger_lifecycle.rs` and the fakes of `tests_manager.rs`,
`tests_part3.rs`, `tests_ported.rs` and `delivery/tests*.rs`. They are not among the four support files.
`tests_camt1_d.rs::git_with` (takes environment variables) and `tests_part3.rs::git` (returns failure) stay.

### Cases ported twice: 13 test functions removed, and 8 of the 11 envelope layouts

| removed | stays | what moved / why nothing had to |
|---|---|---|
| tests_part3::the_fingerprint_sees_content_and_walks_a_cycle_once | tests_camt2::coverage::the_fingerprint_sees_a_same_length_rewrite_... | it already checked all of it |
| tests_part3::a_held_write_lock_commits_nothing | tests_camt2::players::the_envelope_does_not_commit_without_the_project_write_lock | the token-only owner file, tried before the original's whole owner |
| tests_part3::a_settled_tree_is_not_read | tests_camt4::coarse_clock::a_tree_that_settled_before_the_walk_... | a second tree on real stamps, clock an hour on, nothing hashed by bytes (checked: fails without the hour) |
| tests_ported::dispose_detaches_from_task_events_and_closes_its_store (W9-CAM2) | tests_camt4::dispose::detaches_from_task_events_and_closes_its_store | four listeners in all, none after; both disposals awaited; the stayer's own lines kept |
| tests_camt2::report::a_requirement_is_not_its_diagnostics | W9-CAM2 `tests-*.json` replay | all ten inputs are recorded requirementKey calls |
| tests_camt2::players::proofs_that_span_two_revisions_are_not_a_verdict | W9-CAM2 replay | all five calls recorded |
| tests_camt2::catalogue::a_13_level_game_... | part3.json "a 13-level game asks for session 13 itself..." | verdict, sessions asked, coverage are in the recorded row and log |
| tests_camt2::catalogue::a_red_round_... | part3.json "a red round feeds no coverage..." | same, plus worst timing |
| tests_camt2::catalogue::a_secondary_target_walks_... | part3.json "a secondary target walks its own catalogue" | same, plus the artifact named per target |
| tests_camt2::catalogue::guard_two_targets_... | part3.json "two targets keep their own coverage" | same |
| tests_camt2::players::a_run_that_wrote_a_green_... | part3.json "a green verdict after a reported failure" (its guard, an honest green run feeding the coverage: "a 13-level game asks for session 13 itself") | listed for this original case in W9-CAM4 ported-tests.txt; the replay throws the shorter "adapter timeout" where the original throws "the player adapter timed out after 30000ms" |
| tests_camt2::players::a_red_verdict_after_... | part3.json "a red verdict after a failure is not remembered..." | same |

Known difference of the six play-through pairs: the replay's playthrough tickets are answered by the part 3
stand-ins, where the removed cases ran those calls for real (no case asserted on them). The replay comparison
sorts object keys inside evidence and keeps every array's order.

`ported-tests.txt` of W9-CAM4, CAM5, CAMT2 and CAMT4 still names removed functions (fixtures were not mine to
edit). No test or guard of sb-campaign reads those files.

#### Second pass: checks moved into replay runners

Envelope commit: each of the 11 hand-ported layouts of
`tests_camt1_d::commits_the_sprints_work_whatever_the_project_ignores` has a recorded case in
`W9-CAM4/part3.json` with the same ignore patterns, exclude file, sprint writes and earlier commit. The starting
project differs: the hand port's holds `Recordings/playthrough/playthrough-verdict.json`, the recorded one holds
no capture. Checked by printing `git ls-files -- .strada Recordings` after each seed commit: in three layouts the
seed tracks that verdict and the envelope has to untrack it, which no recorded case of that layout does. Those
three **stay** (function kept, down to three layouts, with an assert that the seed does track it). The other
eight are removed (empty at seed, or "tracked before", whose recorded twin tracks captures at seed).

| hand-ported layout | recorded twin ("git: test: the envelope commit, ...") |
|---|---|
| .strada/ ignored, no Recordings/ | same name |
| .strada/ ignored, Recordings/ not | same name (**hand port kept too**) |
| both ignored | same name |
| only Recordings/ ignored | same name |
| Recordings/ ignored by a bracketed, anchored pattern | a bracketed, anchored pattern |
| both ignored by anchored patterns without a slash | anchored patterns without a slash |
| .strada/ ignored through .git/info/exclude, not .gitignore | ignored through .git/info/exclude (**hand port kept too**) |
| their contents ignored, not the folders | their contents ignored |
| nothing ignored | nothing ignored (**hand port kept too**) |
| both ignored, the sprint wrote to neither | both ignored, neither written |
| both ignored after an earlier envelope tracked them | both ignored after an earlier commit tracked them |

`tests_part3::envelope_leaves` adds, for these cases only: nothing under `.strada`/`Recordings` tracked; the
milestone's commits are exactly HEAD; the frame (where the steps wrote it) is not in the object store; ledger and
old frame (where the steps wrote an old frame) are on disk. `part_three_does_as_the_original` also asserts there
are 11 such cases. No fixture changed. `commit_milestone_work` (repo.rs) calls none of the part 3 stand-ins, so both sides run the same commit. Broken on purpose, each failed: frame hashed with `-w` ("the frame is in
the object store"); ledger removed, old frame removed ("... left the disk"); captures force-added (`ls-files` not
empty); HEAD~1 expected in place of HEAD.

`delivery/tests_ported::keys_on_the_lineage_and_this_wordings_content_deterministically` is removed: its calls are
recorded in W9-CAM2 `tests-requirement-identity-wiring.json`. `tests_modules` now asserts, for every recorded
`requirementKey` of an identified requirement, that the key is `req:<lineage>#<content fingerprint>` and that
`encode_requirement` writes the recorded string (identity decoded from that string, nothing invented). Broken on
purpose (encode, lineage, wording), each failed.

Kept, the extra checks needing inputs no recorded case has:
- player run allowance: other catalogue sizes, cursors and histories.
- two-platform GDD: altered and pre-field verdicts, and a campaign flow to the missing proof.
- hasUnmeasurableProof: eight single messages that no recorded call passes.
- `keys_scheduling_and_the_repair_budget_on_the_id_not_the_wording` (W9-CAM5): runs `identify_requirements` over
  two documents and a previous identity; the W9-CAM2 replay holds only the resulting `requirementKey` calls.
- `an_ownership_ledger_keeps_the_earliest_roots_...` (W9-CAMT4): the replay holds 60 `rememberOwnedTask` calls
  (at most 59 ids held), none near the limit of 500 and so no check of the bound.

Searched by joining the titles of every `fixtures/sb-campaign/*/ported-tests.txt` and by test function names.

### Hooks
Now one set, `CampaignManager::hooks` (`TestHooks`, `cfg(any(test, feature = "test-hooks"))`): `OtherParts`,
`Part3Others`, `Cam4Parts`, the placeholder-art and structure probes. The part 3 and part 4 thread-locals are
gone; their setters are methods of the manager, set after it is built. A test that builds a second manager
sets the stand-in on that one too (`ledger_closure.rs`, one place).

Left as they are:
- `delivery/ticket.rs` `RUN_IDS`: read in a free function; moving it needs a new parameter in product code.
- `#[cfg(test)]` statics: `ledger_pass.rs` `READ_FAULT`/`PASS_FAULT`, `fingerprint.rs`
  `PINNED_STAMPS`/`OPENED`/`HASHED`, `repo.rs` `GIT_ON_THE_SPOT`. They are fault switches and counters, not
  stand-ins, and several are read where no manager is in hand.

### Counts (campaign crate)
`cargo test -p sb-campaign -- --list`: 570 before, 557 after. The 13 names gone are the ones above; none renamed.
Before: 555 lib + 15 integration passed. After: 542 lib + 15 integration passed, 0 failed, 0 ignored.
The check below added one test function (`--list` 558, 543 lib).
`cargo clippy -p sb-campaign --all-targets -- -D warnings`, `cargo fmt --check -p sb-campaign` and
`cargo check -p sb-campaign --lib` are clean.

Assert-macro counts that changed, per file: players 100->81 and catalogue 20->file deleted (removed cases); report 12->5 (removed
case); tests_part3 19->11 (three removed, envelope checks added); tests_modules 1->4 (identity checks added); camt1_d 142->141 and delivery/tests_ported 46->43 (second pass); tests_ported 27->23 (one removed); coarse_clock +3 and dispose +3
(taken over); camt2/support 3->1, camt3_d 112->111, prose_only 24->23 (helper asserts now in tests_support).

Commits: dd8d2a8a0, 5743e8990, c911011e0, d15f9cbb9, 415fcc804, 20f9cb3ba (the emptied catalogue.rs deleted), 10219bb73. Second pass: 2cf8139fd, c08f9d434. In 5743e8990 the `Test-Weakened:` line is not in the
last paragraph, so git does not read it as a trailer (not amended; the later commits have it right).

### The same pattern in other crates' tests: listed, not changed

Top-level items of 12 lines or more that are the same word for word (comments and `pub` aside) in two
or more places of one crate's `tests/`: 1,037 lines could go. The largest:

| crate | lines saved | what |
|---|---|---|
| sb-orchestrate | 250 | `tagged` ×3 (36 lines), `BodyStream for Once` ×5, `MonitorSink for NoMonitor` ×2 (45), `ErrorLessons for Lessons` ×2, `node` ×2 |
| sb-agent | 139 | `IRAGPipeline for Rag` ×2 (38), two `WorkspaceLease for Lease` pairs (32), `IChannelSender` ×2, `hear` ×2 |
| sb-web | 137 | `context` ×2 (65), `Host for FakeNpm` ×2 (30), `SupervisorDecomposer for Planned` ×2, two `InstanceIdentityStoreView` pairs |
| sb-app | 83 | `VerifierProviders` ×2 (25), `Fetch for Health` ×2, three small stand-ins ×2 |
| sb-memory | 79 | `new_entry` ×2 (34), `shifted` ×3, `lines_since` ×2 |
| sb-tasks, sb-providers, sb-engine, sb-daemon, sb-codeintel, sb-kernel, sb-security | 24 to 60 each | small stand-ins and helpers |

They were left: each item leans on its own program's helpers and constants, so sharing one means a
new module, `mod` lines and imports in every program, for about 0.3% of the test code.

## Check (a second session)

- All 334 packed files unpack to the exact git blobs of `c4384a28`.
- Repaired: recording a packed fixture again stopped with "both forms are there"; `pack.mjs`
  called through a link did nothing and answered 0 (`tests/stored.rs`).
- The six play-through cases that part 2 removed ran under the manager's own tickets; their
  recorded twins do not. A ticket that refuses the second round of a catalogue walk failed no
  test any more. `tests_part3` now replays those six under the manager's own tickets too.
- Repaired: `sb-providers/tests/w3_prv2_wire.rs` skipped a fixture it could not read, so packing
  had taken its 2137 cases out of the run without a word. It now counts what it played.
- Repaired: `sb-grammars/grammars.json` holds the hash of every TypeScript file of the
  repository, and part 1 changed two (`publishable-files.ts`, `provider-key-literals.test.ts`).
  Recorded again; of 4,758 cases only those two differ.

## Proof

Linux, Node 26.15.0, no debug info, no incremental data. Base tested: `origin/feat/rust-next` at
`bde3a35a2`, merged in `76c690d4b`; code head `1db4749cb`. `feat/rust-next` moved afterwards (W10-NODE1 and
a speech test). It merges without conflict, adds no unpacked `.json` over the limit, and was not tested here.

- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`: clean.
- Four parts: 4,383, 4,279, 4,411 and 4,201 tests passed. The one program that failed is
  `xtask --test fix_guarded_rewrite_test` (3 tests, git older than 2.44, known).
- Key test and universality guard: 37 passed, 2 skipped. `src/tests/fix-guarded.test.ts` (3 of 20 known
  to fail here) was not run. `tsc --noEmit`: clean.
- Per test program, before (`c4384a28`) and after: 17,151 passed and 13 ignored in 1,420 programs; 17,268
  passed and 13 ignored in 1,437. The part totals are 6 higher on both sides (17,157 and 17,274): they count
  six result lines that the per-program count does not. The differences: the W10-BOOT3 programs that came with
  the merge, one W10-BOOT3 test in `sb-orchestrate` `ported_delegation_manager` (72 to 73, `c631377ca`),
  `sb-campaign` lib 555 to 543 (13 functions removed, one added by the check), and the new
  `sb-replay/tests/stored.rs`.
- Fixtures opened: all 532 files the tests read before the change are read after it, by access time in runs
  made after the gate run (in the gate run nearly every file showed as read, so it proves nothing). 521 are
  from parts 0 to 2, part 3 without `sb-replay` and `xtask`, and `sb-app --test w10_set2_replay`; the other 11
  from the `sb-replay` test programs and `xtask --test replay_test`, run one at a time.
- One rerun of the parts was started with `&` in a script, and `sb-app --test w10_set2_replay` failed there
  ("waited too long for the end"): a background shell job ignores the SIGINT the case sends. It fails the
  same way under `trap '' INT`, and passed in the gate run and twice alone in the foreground.

### Three slowest programs, alone, two runs each

| program | before, s | after, s |
|---|---|---|
| `sb-app --test preset_replay` | 131.77 / 131.76 | 131.71 / 131.78 |
| `sb-providers --test w3_prv2_wire` | 129.96 / 129.88 | 129.73 / 129.73 |
| `sb-channels --test wire_w3_ch2` | 113.41 / 113.11 | 113.03 / 112.92 |

## Not done, and to watch

- The four campaign harnesses (`H`, `Fx`, `Harness`, `Rig`) are not merged; 3 envelope layouts and 5 other
  pairs stay, because they need inputs no recorded case has; repeated stand-ins in other crates are only listed.
- A new fixture over the limit fails the size test until `pack.mjs` runs. A recording that fails can leave both
  forms; look at `git diff` before packing. Recorders that are not `record.mjs` need `pack.mjs` afterwards.
- The key and universality guards now need Node 22.15 or newer; `package.json` allows 20.19 and 22.12.
- `grammars.json` hashes every TypeScript file, so any TypeScript change needs it recorded again.
- macOS and Windows were not run. No `.windows.json` fixture exists, so that branch of `load_here` is untested.
  This unit added no case whose result depends on the system.
- The history of the branch still holds the unpacked files (see Sizes).

- End: Thu Dec 31 09:49:50 UTC 2026
