# W12-DATA1: stores, goals, learning, retrieval and workspace

- Start: Sat Jan  2 11:40:25 UTC 2027

Paths below are under `rust/`; fixtures named without a folder are in `fixtures/sb-goals/W12-DATA1/`.
Recorded with Node 26.15.0.

## Items

| id | how it ended | proof |
| --- | --- | --- |
| W4-RET1.6 | repaired: the exact index keeps the k best in a heap, as the original's cost | `crates/sb-retrieval/src/rag/hnsw/hnsw_vector_store/exact_index_tests.rs`; bench below |
| F212.1 | repaired: a stored review status outside the set is kept as it is | `crates/sb-goals/tests/w12_data1_review.rs`, `review.json` |
| F455.1, W10-BOOT2.1 | repaired: a failing knowledge section fails the decomposition | `crates/sb-app/src/core/bootstrap/compose/intelligence_knowledge_tests.rs`, `knowledge.json` |
| F381.1, W10-CLI1.6 | repaired: the ledger reads stored credit and scope values as the original does (this also closes the "Not done" bullet of `RECORD-W10-CLI1.md`) | `crates/sb-app/tests/w12_data1_ledger.rs`, `ledger.json.zst` |
| F247.4 | repaired: a progress sink that refuses fails the submission | `crates/sb-tasks/tests/w12_data1_progress.rs`, `progress.json` |
| F136.2 | test: the git tool and lease tests start git with no global or system configuration | `crates/sb-tools/tests/w6t2_git_support/real.rs`; checked with a logging `git` first on `PATH` |
| W3-CI2.5 | test: the refusal of an unreadable folder below the framework (skips as root; run as another user) | `crates/sb-codeintel/src/intelligence/framework/framework_files_tests.rs` |
| F3.22 | test: the command detector's parse is what gets classified | `crates/sb-security/tests/w2_sec2_instance_access.rs::classifies_what_the_detector_actually_parses_out_of_a_typed_line` |
| W10-BOOT1.4 | repaired: a file with more than one name is watched as chokidar watches it | `crates/sb-retrieval/tests/w12_data1_hardlink.rs`, `hardlink.json`; `crates/sb-retrieval/tests/w12_data1_linked_steps.rs`, `linked-steps.json` (Linux) |
| F69.3 | test: a watcher the system refuses (ENOSPC, EMFILE) warns once, and the vault still indexes what it is told of | `crates/sb-retrieval/tests/w12_data1_watch_refused.rs` |
| W4-RET3.7 | test: a folder that may not be watched (Linux; skips as root) | `crates/sb-retrieval/tests/w12_data1_locked.rs`, `locked.json` |
| F97.2 | test: an extractor that throws, in the Unity and the Obsidian index | `crates/sb-retrieval/tests/w12_data1_extractor.rs`, `extractor.json` |
| F157.2 | test: the original's own hash inputs | `crates/sb-retrieval/tests/w12_data1_hash.rs` |
| W5-LRN2.11 | test: a reaction reaches the learning pipeline with the message's own run | `crates/sb-learning/tests/w12_data1_reaction.rs` |
| F61.4 | repaired (test code): a reclaim marker made with no age kept the file system's real time, so under the virtual clock it was the younger the longer the run took. 200 runs beside busy loops: 1 failure before, 0 after | `crates/sb-rt/tests/w1_files/mod.rs` |
| F100.3 | the three cases recorded; one difference repaired (a socket or FIFO inside a copied folder is refused, where the port hung or copied) | `crates/sb-workspace/src/agents/multi/cp_sync_tests.rs`, `special-files.json`; `crates/sb-log/tests/w12_data1_copy_owner.rs` (root, Linux), `copy-owner.json`; `crates/sb-workspace/tests/w12_data1_index_wait.rs`, `index-wait.json` |
| F71.1 | repaired: a code point Node's Unicode does not assign stays as it is. All code points, alone and in a combining context, four forms: no difference left | `crates/sb-js/tests/w12_data1_normalize.rs`, `normalize.json` |
| F277.5 | done: a test clock drives the logger's stamp; delegations with a history and a refusal recorded (the note in `RECORD-W8-DEL1.md` that none can be is no longer true) | `crates/sb-orchestrate/tests/replay_delegation.rs`, `fixtures/sb-orchestrate/W8-DEL1/providers.json.zst` (2 new cases, the other 91 unchanged) |
| F129.2 | test: two processes of the test program over one home and a token endpoint | `crates/sb-unity/tests/w12_data1_rotation_processes.rs` (what they do is held to `rotation.json`) |
| W7-UNI3.4 | test: two and three clients over one link file, against the original | `crates/sb-unity/tests/w12_data1_rotation.rs`, `rotation.json` |
| W7-UNI3.5 | repaired: `validate_path` (sb-security) takes a turn of the loop for each disk call. 32 overlapping cases recorded; 18 failed before | `crates/sb-unity/tests/replay_w7_uni3.rs` (op `overlap`), `fixtures/sb-unity/W7-UNI3/cases.json.zst` (the other 431 cases unchanged); `crates/sb-browser/src/agents/tools/browser_automation/actions_tests.rs` (the download's check added a turn of its own) |
| W7-UNI3.6 | test: no frames for thirty virtual minutes | `crates/sb-unity/tests/unity_prerender.rs::a_render_with_no_frames_is_given_up_after_thirty_minutes_and_reaped` |
| F3.16 | ported: the reader of Core's surface, its three checks (framework block and code conventions, learning seeds, command buffer playback) and the cases that check the reader itself. With no Strada.Core checkout they run against a stand-in that declares what the texts name, so they hold the reader and the texts to each other, not to Core | `crates/sb-unity/tests/strada_core_api_fidelity.rs` |

## Bench (W4-RET1.6)

`cargo test --release -p sb-retrieval --test bench -- --ignored --nocapture`, milliseconds.

| dimensions | median before / after | p95 before / after |
| --- | --- | --- |
| 384 | 89.13 / 40.80 | 121.91 / 46.33 |
| 1536 | 290.00 / 130.78 | 388.83 / 142.15 |

## Recordings

Each recording of this unit was made once more beside busy loops. All agreed with the committed
cases; `ledger.json.zst` differs only in the time of the run and ages counted from it, which its replay allows for.

## Independent check

Compared with the original on other inputs and found equal: `strada learning` over 78 more cases of
hexadecimal, infinite, fractional, negative and mixed times; `normalize` of 60,000 drawn texts in four
forms; `cpSync` of a FIFO over an existing target, below a second folder, behind a link and filtered
out. The two cases that root skips were run as another user.

## Cases that depend on the system

- `hardlink.json`, `linked-steps.json`, `locked.json`: Linux only (`locked.json` recorded as a user other than root).
- `crates/sb-log/tests/w12_data1_copy_owner.rs`: Linux, and runs only as root.

## Not done, not covered

- W10-BOOT1.4: a second name made outside the watched folder for a file that is already tracked is
  not noticed until the folder is read again: a file is watched itself only once it has more than one
  name, and its folder's watch does not hear of the new one. Until then an edit through that name is
  missed; the original, which watches every file, reports a `change` for the linking and for the edit.
  Windows is not covered.
- W7-UNI3.5: of the overlapping cases only those whose order the original itself repeats are
  recorded; calls with equal disk work finish in the order Node's thread pool picks.

## Failures that are not from this unit

- `xtask --test fix_guarded_rewrite_test` (3) and `src/tests/fix-guarded.test.ts` (3 of 20): this
  machine's git is older than 2.44.
- `cargo test -p sb-app --test w10_back1` (campaign id numbering) and `--test w10_cmp2_shadow`
  (212 differences): both fail the same way on the base 71ef97b1 without these changes.
